//! Cleaning a model-sourced string before it is drawn: its control
//! characters and escape sequences go, and its invisible characters (the
//! bidi overrides and isolates, the zero-width and tag characters) are shown
//! as `[U+XXXX]` or dropped, by `Mode`.
//!
//! A leaf, using no other module and no config (as `osc` is, for
//! `--set-title`'s fast exit, which uses `clean` through `osc::clean`): it
//! knows nothing of the terminal, so the style of a shown marker is the
//! caller's, from the positions `Cleaned` returns.

use std::ops::Range;

/// what to do with an invisible character
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// each one as `[U+XXXX]`: where a human reads a command before approving it
    Show,
    /// each one dropped, but the joiners (U+200C, U+200D) that emoji and some scripts need
    Drop,
}

/// a cleaned string, and where its shown markers are in it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub text: String,
    /// the byte range in `text` of each `[U+XXXX]` marker, in order
    pub marks: Vec<Range<usize>>,
}

impl Cleaned {
    /// the text with `on` before and `off` after each marker
    pub fn styled(&self, on: &str, off: &str) -> String {
        let mut out = String::with_capacity(self.text.len());
        let mut at = 0;
        for mark in &self.marks {
            out.push_str(&self.text[at..mark.start]);
            out.push_str(on);
            out.push_str(&self.text[mark.clone()]);
            out.push_str(off);
            at = mark.end;
        }
        out.push_str(&self.text[at..]);
        out
    }
}

/// `text` for a place that takes lines: its newlines and tabs kept, every
/// other control character and every escape sequence (CSI, OSC, and a
/// two-character `ESC x`) dropped
pub fn block(text: &str, mode: Mode) -> Cleaned {
    clean(text, mode, false)
}

/// `text` for a place that takes one line (the title, a notification, a
/// tail's line, the prompt): as `block`, and newlines, tabs, U+2028 and
/// U+2029 each become a space
pub fn line(text: &str, mode: Mode) -> Cleaned {
    clean(text, mode, true)
}

/// the invisible characters: the bidi controls, the zero-width and format
/// characters and the tag characters (which can hide ASCII text)
fn invisible(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x061C | 0x180E
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x2064
        | 0x2066..=0x2069
        | 0xFEFF
        | 0xFFF9..=0xFFFB
        | 0xE0000..=0xE007F)
}

fn clean(text: &str, mode: Mode, flatten: bool) -> Cleaned {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Cleaned {
        text: String::with_capacity(text.len()),
        marks: Vec::new(),
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\x1b' => {
                i = after_escape(&chars, i);
                continue;
            }
            '\n' | '\t' => out.text.push(if flatten { ' ' } else { c }),
            '\u{2028}' | '\u{2029}' if flatten => out.text.push(' '),
            c if c.is_control() => {}
            c if invisible(c) => match mode {
                Mode::Show => {
                    let start = out.text.len();
                    out.text.push_str(&format!("[U+{:04X}]", u32::from(c)));
                    out.marks.push(start..out.text.len());
                }
                Mode::Drop => {
                    if matches!(c, '\u{200C}' | '\u{200D}') {
                        out.text.push(c);
                    }
                }
            },
            c => out.text.push(c),
        }
        i += 1;
    }
    out
}

/// the index after the escape sequence starting at `chars[at]` (an ESC): a
/// whole CSI or OSC sequence, or `ESC x`; a CSI or OSC with no end drops only
/// its introducer, so the text after it stays, and a second ESC starts its own
fn after_escape(chars: &[char], at: usize) -> usize {
    match chars.get(at + 1) {
        None => at + 1,
        Some('\x1b') => at + 1,
        Some('[') => {
            // parameters and intermediates, then the final byte
            let mut j = at + 2;
            while j < chars.len() && ('\u{20}'..='\u{3F}').contains(&chars[j]) {
                j += 1;
            }
            if j < chars.len() && ('\u{40}'..='\u{7E}').contains(&chars[j]) {
                j + 1
            } else {
                at + 2
            }
        }
        Some(']') => {
            // up to its BEL or ST (`ESC \`)
            let mut j = at + 2;
            while j < chars.len() {
                if chars[j] == '\x07' {
                    return j + 1;
                }
                if chars[j] == '\x1b' && chars.get(j + 1) == Some(&'\\') {
                    return j + 2;
                }
                j += 1;
            }
            at + 2
        }
        Some(_) => at + 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dropped(text: &str) -> String {
        block(text, Mode::Drop).text
    }

    fn shown(text: &str) -> String {
        block(text, Mode::Show).text
    }

    #[test]
    fn plain_text_comes_back_as_it_was() {
        let text = "héllo 日本語 🙂\nsecond\tline";
        assert_eq!(block(text, Mode::Show).text, text);
        assert_eq!(block(text, Mode::Drop).text, text);
        assert!(block(text, Mode::Show).marks.is_empty());
    }

    #[test]
    fn c0_del_and_c1_controls_go_but_newline_and_tab_stay() {
        assert_eq!(dropped("a\x00b\x07c\rd\x08e\x7ff\u{80}g\u{9b}h\ni\tj"), "abcdefgh\ni\tj");
    }

    #[test]
    fn a_csi_sequence_goes_whole() {
        assert_eq!(dropped("a\x1b[31mred\x1b[0m b\x1b[2;5Hc\x1b[?25l"), "ared bc");
    }

    #[test]
    fn an_osc_sequence_goes_whole_to_its_bel_or_st() {
        assert_eq!(dropped("a\x1b]0;evil title\x07b"), "ab");
        assert_eq!(dropped("a\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\b"), "alinkb");
        assert_eq!(dropped("a\x1b]2;t\x1b\\b"), "ab");
    }

    #[test]
    fn a_two_character_escape_goes() {
        assert_eq!(dropped("a\x1bcb\x1b7c\x1b="), "abc");
    }

    #[test]
    fn an_unfinished_sequence_drops_only_its_introducer() {
        assert_eq!(dropped("keep\x1b[31"), "keep31");
        assert_eq!(dropped("keep\x1b[31 \u{e9}x"), "keep31 \u{e9}x");
        assert_eq!(dropped("keep\x1b]0;the answer"), "keep0;the answer");
        assert_eq!(dropped("keep\x1b"), "keep");
        // a stray introducer never hides what follows it
        assert_eq!(dropped("a\x1b]b\nc"), "ab\nc");
    }

    #[test]
    fn a_second_escape_starts_its_own_sequence() {
        assert_eq!(dropped("a\x1b\x1b[31mb"), "ab");
    }

    #[test]
    fn every_invisible_range_is_shown_as_its_code_point() {
        for (c, shown_as) in [
            ('\u{00AD}', "[U+00AD]"),
            ('\u{061C}', "[U+061C]"),
            ('\u{180E}', "[U+180E]"),
            ('\u{200B}', "[U+200B]"),
            ('\u{200C}', "[U+200C]"),
            ('\u{200D}', "[U+200D]"),
            ('\u{200E}', "[U+200E]"),
            ('\u{200F}', "[U+200F]"),
            ('\u{202A}', "[U+202A]"),
            ('\u{202E}', "[U+202E]"),
            ('\u{2060}', "[U+2060]"),
            ('\u{2064}', "[U+2064]"),
            ('\u{2066}', "[U+2066]"),
            ('\u{2069}', "[U+2069]"),
            ('\u{FEFF}', "[U+FEFF]"),
            ('\u{FFF9}', "[U+FFF9]"),
            ('\u{FFFB}', "[U+FFFB]"),
            ('\u{E0000}', "[U+E0000]"),
            ('\u{E0041}', "[U+E0041]"),
            ('\u{E007F}', "[U+E007F]"),
        ] {
            assert_eq!(shown(&format!("a{c}b")), format!("a{shown_as}b"));
        }
    }

    #[test]
    fn the_characters_next_to_the_ranges_are_left_alone() {
        for c in ['\u{2065}', '\u{206A}', '\u{2029}', '\u{FFFC}', '\u{E0080}', '\u{2010}'] {
            assert!(!invisible(c), "{c:?}");
        }
    }

    #[test]
    fn drop_removes_them_but_keeps_the_joiners() {
        assert_eq!(dropped("a\u{202E}b\u{200B}c\u{FEFF}d\u{E0041}e\u{200E}f"), "abcdef");
        assert_eq!(dropped("👩\u{200D}👩\u{200C}x"), "👩\u{200D}👩\u{200C}x");
    }

    #[test]
    fn a_tag_character_run_is_shown_one_marker_each() {
        let tags: String = "evil".chars().map(|c| char::from_u32(0xE0000 + u32::from(c)).unwrap()).collect();
        let got = block(&format!("🏴{tags}"), Mode::Show);
        assert_eq!(got.text, "🏴[U+E0065][U+E0076][U+E0069][U+E006C]");
        assert_eq!(got.marks.len(), 4);
        assert_eq!(block(&format!("🏴{tags}"), Mode::Drop).text, "🏴");
    }

    #[test]
    fn line_flattens_newlines_tabs_and_the_unicode_line_breaks() {
        assert_eq!(line("a\nb\tc\u{2028}d\u{2029}e", Mode::Drop).text, "a b c d e");
        assert_eq!(block("a\u{2028}b", Mode::Drop).text, "a\u{2028}b");
    }

    #[test]
    fn marks_give_the_byte_range_of_each_marker() {
        let got = block("é\u{202E}x\u{200B}", Mode::Show);
        assert_eq!(got.text, "é[U+202E]x[U+200B]");
        let found: Vec<&str> = got.marks.iter().map(|m| &got.text[m.clone()]).collect();
        assert_eq!(found, ["[U+202E]", "[U+200B]"]);
        assert_eq!(got.styled("<", ">"), "é<[U+202E]>x<[U+200B]>");
        assert_eq!(block("plain", Mode::Show).styled("<", ">"), "plain");
    }
}
