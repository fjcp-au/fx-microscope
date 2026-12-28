//
// Markdown formatting
//

type Line = String;
type Cell = String;
type Row = Vec<Cell>;

// Align the pipe columns of every markdown table in a string:
// - table rows are detected outside code fences
// - everything else passes through untouched

pub fn align_markdown_tables(md_text: &str) -> String {
    let mut out_lines: Vec<Line> = Vec::new();
    let mut cur_rows: Vec<Row> = Vec::new();
    let mut fence: Option<char> = None;

    for line in microprotocol_util::pyfmt::splitlines(md_text) {
        // a fence is opened by ``` or ~~~, and closed by the same marker
        if let Some(marker) = crate::markdown::fence_marker(line) {
            if fence.is_none() {
                fence = Some(marker);
            } else if fence == Some(marker) {
                fence = None;
            }
        }

        if fence.is_some() || !line_is_table_row(line) {
            // We've hit a non-row => format any remembered rows, append them, and forget them
            if !cur_rows.is_empty() {
                out_lines.extend(rows_to_lines(&cur_rows));
                cur_rows.clear();
            }
            out_lines.push(line.to_string());
        } else {
            // We've hit a row => remember it
            cur_rows.push(line_to_row(line));
        }
    }

    // Format any remaining rows and append them
    if !cur_rows.is_empty() {
        out_lines.extend(rows_to_lines(&cur_rows));
    }

    out_lines.join("\n")
}

fn line_is_table_row(line: &str) -> bool {
    let line = line.trim();
    line.starts_with('|') && line.ends_with('|') && line.matches('|').count() >= 2
}

fn line_to_row(line: &str) -> Row {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

fn rows_to_lines(rows: &[Row]) -> Vec<Line> {
    let rows_is_sep: Vec<bool> = rows.iter().map(is_separator).collect();
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);

    // Pad each row to have the same number of cols
    let rows: Vec<Row> = rows
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.resize(max_cols, String::new());
            row
        })
        .collect();

    let non_sep_rows: Vec<&Row> = rows
        .iter()
        .zip(&rows_is_sep)
        .filter(|&(_, &is_sep)| !is_sep)
        .map(|(row, _)| row)
        .collect();

    let sep_rows: Vec<&Row> = rows
        .iter()
        .zip(&rows_is_sep)
        .filter(|&(_, &is_sep)| is_sep)
        .map(|(row, _)| row)
        .collect();

    let content_rows: Vec<&Row> = if non_sep_rows.is_empty() {
        rows.iter().collect()
    } else {
        non_sep_rows
    };

    // Get the max cell width for each col
    let col_widths: Vec<usize> = (0..max_cols)
        .map(|c| {
            content_rows
                .iter()
                .map(|row| visible_width(&row[c]))
                .max()
                .unwrap_or(0)
        })
        .collect();

    let aligns = alignments(&sep_rows, max_cols);

    // Render the rows
    rows.iter()
        .zip(&rows_is_sep)
        .map(|(row, &is_sep)| render_row(row, &col_widths, &aligns, is_sep))
        .collect()
}

fn is_separator(row: &Row) -> bool {
    !row.is_empty() && row.iter().all(|cell| is_separator_cell(cell))
}

fn is_separator_cell(cell: &str) -> bool {
    !cell.is_empty() && cell.chars().all(|ch| matches!(ch, ':' | '-'))
}

/// a cell's width as drawn: its characters, less any escape sequences (SGR
/// colours, OSC 8 links), which take no room
pub fn visible_width(s: &str) -> usize {
    let mut width = 0;
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            width += 1;
            continue;
        }
        match chars.next() {
            // CSI: parameters, then a final byte in `@`..=`~`
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or the string terminator `ESC \`
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            // any other escape: the one character after it
            _ => {}
        }
    }
    width
}

fn alignments(seps: &[&Row], ncols: usize) -> Vec<&'static str> {
    let Some(first) = seps.first() else {
        return vec!["left"; ncols];
    };
    let mut sep = (*first).clone();
    sep.resize(ncols, String::new());
    sep.iter()
        .map(|cell| {
            if cell.starts_with(':') && cell.ends_with(':') && cell.len() > 1 {
                "center"
            } else if cell.ends_with(':') {
                "right"
            } else {
                "left"
            }
        })
        .collect()
}

fn separator_cell(cell: &str, width: usize) -> String {
    let lead = usize::from(cell.starts_with(':'));
    let tail = usize::from(cell.ends_with(':') && cell.len() > 1);
    format!(
        "{}{}{}",
        ":".repeat(lead),
        "-".repeat(width.saturating_sub(lead + tail)),
        ":".repeat(tail)
    )
}

/// a centred cell: an odd padding's extra space goes left when the width is
/// odd, right when it is even (left = pad/2 + (pad & width & 1))
fn center(cell: &str, w: usize) -> String {
    let len = visible_width(cell);
    if w <= len {
        return cell.to_string();
    }
    let pad = w - len;
    let left = pad / 2 + (pad & w & 1);
    format!("{}{cell}{}", " ".repeat(left), " ".repeat(pad - left))
}

fn render_row(row: &Row, widths: &[usize], aligns: &[&str], sep: bool) -> String {
    if sep {
        let cells: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, w)| separator_cell(cell, w + 2))
            .collect();
        return format!("|{}|", cells.join("|"));
    }
    let cells: Vec<String> = row
        .iter()
        .zip(widths)
        .zip(aligns)
        .map(|((cell, w), a)| {
            let pad = w.saturating_sub(visible_width(cell));
            let padded = match *a {
                "right" => format!("{}{cell}", " ".repeat(pad)),
                "center" => center(cell, *w),
                _ => format!("{cell}{}", " ".repeat(pad)),
            };
            format!(" {padded} ")
        })
        .collect();
    format!("|{}|", cells.join("|"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_tables() {
        let md = "intro\n| a | bbb |\n|:-|-:|\n| cc | d |\n```\n|x|y|\n```";
        assert_eq!(
            align_markdown_tables(md),
            "intro\n| a  | bbb |\n|:---|----:|\n| cc |   d |\n```\n|x|y|\n```"
        );
        assert_eq!(align_markdown_tables("no tables\n"), "no tables");
        assert_eq!(center("ab", 5), "  ab ");
        assert_eq!(center("a", 4), " a  ");
    }
}

#[cfg(test)]
mod table_tests {
    use super::align_markdown_tables;

    #[test]
    fn no_tables_passes_through_unchanged() {
        let text = "just prose\n\nand a list:\n\n- one\n- two\n";
        assert_eq!(align_markdown_tables(text), text.trim_end_matches('\n'));
    }

    #[test]
    fn tables_pass_through_unchanged_when_already_aligned() {
        let text = "| a | b |\n|---|---|\n| 1 | 2 |";
        assert_eq!(align_markdown_tables(text), text);
    }

    #[test]
    fn columns_pad_to_the_widest_cell() {
        assert_eq!(
            align_markdown_tables("|a|b|\n|-|-|\n|x|y|"),
            "| a | b |\n|---|---|\n| x | y |"
        );
    }

    #[test]
    fn separator_row_never_widens_the_columns() {
        assert_eq!(
            align_markdown_tables("|aaaa|b|\n|--|\n|x|y|"),
            "| aaaa | b |\n|------|---|\n| x    | y |"
        );
    }

    #[test]
    fn alignment_markers_are_kept() {
        assert_eq!(
            align_markdown_tables("|abccc|b|c|\n|:-|--:|:-:|\n|x|y|z|"),
            "| abccc | b | c |\n|:------|--:|:-:|\n| x     | y | z |"
        );
    }

    #[test]
    fn ragged_rows_are_padded_to_the_column_count() {
        assert_eq!(
            align_markdown_tables("|abc|b|c|\n|-|-|-|\n|x|"),
            "| abc | b | c |\n|-----|---|---|\n| x   |   |   |"
        );
    }

    #[test]
    fn a_blank_line_closes_a_table() {
        assert_eq!(
            align_markdown_tables("|ab|b|\n|-|-|\n\nafter"),
            "| ab | b |\n|----|---|\n\nafter"
        );
    }

    #[test]
    fn code_fences_are_left_alone() {
        let text = "|a|b|\n```\n|not|a|table|row\n|----|\n```\n|cd|d|\n|-|";
        let out_text = align_markdown_tables(text);
        assert!(out_text.contains("|not|a|table|row"));
        assert!(out_text.ends_with("| cd | d |\n|----|---|"), "{out_text}");
    }

    #[test]
    fn a_table_row_needs_two_pipes() {
        let text = "| just one pipe\nno pipes at all";
        assert_eq!(align_markdown_tables(text), text);
    }

    #[test]
    fn a_table_closed_by_end_of_input() {
        assert_eq!(
            align_markdown_tables("|ab|b|\n|-|-|"),
            "| ab | b |\n|----|---|"
        );
    }

    #[test]
    fn a_blank_row_inside_a_table_closes_then_reopens() {
        assert_eq!(
            align_markdown_tables("|ab|b|\n|-|-|\n   \n|cd|d|\n|-|-|"),
            "| ab | b |\n|----|---|\n   \n| cd | d |\n|----|---|"
        );
    }

    #[test]
    fn a_separator_only_table_sizes_from_its_own_cells() {
        // no data rows: the separators set the widths
        assert_eq!(align_markdown_tables("|:-:|---:|"), "|:---:|-----:|");
    }

    #[test]
    fn centered_cells_put_an_odd_paddings_extra_space_by_the_widths_parity() {
        assert_eq!(
            align_markdown_tables("|abcd|x|\n|:-:|-|\n|a|y|"),
            "| abcd | x |\n|:----:|---|\n|  a   | y |"
        );
        assert_eq!(
            align_markdown_tables("|abc|\n|:-:|\n|ab|"),
            "| abc |\n|:---:|\n|  ab |"
        );
    }
}

#[cfg(test)]
mod visible_width_tests {
    use super::{align_markdown_tables, visible_width};
    use crate::style::{ANSWER_COLOR, BOLD, BOLD_OFF};

    #[test]
    fn escape_sequences_take_no_width() {
        assert_eq!(visible_width("abc"), 3);
        assert_eq!(
            visible_width(&format!("{BOLD}abc{BOLD_OFF}{ANSWER_COLOR}")),
            3
        );
        assert_eq!(
            visible_width("\x1b]8;;https://a.b\x1b\\abc\x1b]8;;\x1b\\"),
            3
        );
        assert_eq!(visible_width("\x1b]8;;https://a.b\x07abc\x1b]8;;\x07"), 3);
        assert_eq!(visible_width("héllo"), 5);
        assert_eq!(visible_width("\x1b"), 0);
    }

    #[test]
    fn a_table_with_a_link_and_bold_in_its_cells_stays_aligned() {
        let link = "\x1b]8;;https://a.b\x1b\\docs\x1b]8;;\x1b\\ (https://a.b)";
        let bold = format!("{BOLD}hi{BOLD_OFF}{ANSWER_COLOR}");
        let md = format!("| name | what |\n|---|---|\n| a | {link} |\n| {bold} | x |");
        let drawn = align_markdown_tables(&md);
        let lines: Vec<&str> = drawn.lines().collect();
        // the plain cell pads to the widest cell's visible width ("docs (https://a.b)", 18)
        assert_eq!(lines[0], format!("| name | {:<18} |", "what"));
        assert_eq!(lines[1], format!("|{}|{}|", "-".repeat(6), "-".repeat(20)));
        assert_eq!(lines[2], format!("| {:<4} | {link} |", "a"));
        assert_eq!(
            lines[3],
            format!("| {bold}{} | {:<18} |", " ".repeat(2), "x")
        );
    }
}
