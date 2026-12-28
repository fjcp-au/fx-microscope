//! The terminal's subset of markdown, for an answer or a question: links,
//! bare URLs, `**bold**`, `` `code` `` and `# heading` lines. Everything else
//! (lists, quotes, fences, tables) reads fine as written; tables are `align`'s.
//!
//! A small hand-written scanner, line by line, outside fenced code blocks.
//! The text is drawn inside `{ANSWER_COLOR}…{RESET}`, so no style here ends
//! with a reset: each puts `ANSWER_COLOR` back, never `RESET`.

use crate::osc::hyperlink;
use crate::style::{ANSWER_COLOR, BOLD, BOLD_OFF, CODE_COLOR};

/// the marker (`` ` `` or `~`) of a line that opens or closes a fenced code block
pub fn fence_marker(line: &str) -> Option<char> {
    let line = line.trim_start();
    if line.starts_with("```") {
        Some('`')
    } else if line.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

/// where a span sits: already bold (a heading, a bold span: nested bold marks
/// are dropped), inside a link's own text (no bare URL there), and whether
/// links are drawn as OSC 8 at all
#[derive(Clone, Copy)]
struct Ctx {
    bold: bool,
    link: bool,
    osc8: bool,
}

/// `text` with its inline markdown drawn (see the module doc); the lines come
/// back joined by `\n`, as `align::align_markdown_tables` does. `osc8`: links
/// are OSC 8 links (a live terminal); off, a link is plain `text (url)` and a
/// bare URL is left as it is, so piped or captured text carries no escape
pub fn inline(text: &str, osc8: bool) -> String {
    let ctx = Ctx {
        bold: false,
        link: false,
        osc8,
    };
    let mut fence: Option<char> = None;
    microprotocol_util::pyfmt::splitlines(text)
        .into_iter()
        .map(|line| {
            // only the marker that opened a fence closes it
            if let Some(marker) = fence_marker(line) {
                if fence.is_none() {
                    fence = Some(marker);
                    return line.to_string();
                } else if fence == Some(marker) {
                    fence = None;
                    return line.to_string();
                }
            }
            if fence.is_some() {
                return line.to_string();
            }
            match heading_text(line) {
                Some(rest) => {
                    let ctx = Ctx { bold: true, ..ctx };
                    format!("{BOLD}{}{BOLD_OFF}{ANSWER_COLOR}", spans(rest, ctx))
                }
                None => spans(line, ctx),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// the words of an ATX heading line (`# words`, up to six hashes, up to three
/// spaces in), hashes dropped
fn heading_text(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with([' ', '\t']) || rest.trim().is_empty() {
        return None;
    }
    Some(rest.trim())
}

/// one line's (or span's) text with its spans drawn
fn spans(s: &str, ctx: Ctx) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let step = if rest.starts_with('`') {
            // an unmatched run of backticks stays as written, whole
            code_span(rest).or_else(|| {
                let run = rest.bytes().take_while(|b| *b == b'`').count();
                Some((rest[..run].to_string(), run))
            })
        } else if rest.starts_with("**") {
            bold_span(rest).map(|(inner, used)| {
                let inner = spans(inner, Ctx { bold: true, ..ctx });
                if ctx.bold {
                    (inner, used)
                } else {
                    (format!("{BOLD}{inner}{BOLD_OFF}{ANSWER_COLOR}"), used)
                }
            })
        } else if rest.starts_with('[') {
            link(rest).map(|(text, url, used)| {
                let text = spans(text, Ctx { link: true, ..ctx });
                let text = if ctx.osc8 {
                    hyperlink(url, &text)
                } else {
                    text
                };
                (format!("{text} ({url})"), used)
            })
        } else if rest.starts_with("![") {
            // an image stays as written
            link(&rest[1..]).map(|(_, _, used)| (rest[..used + 1].to_string(), used + 1))
        } else if ctx.osc8 && !ctx.link && starts_url(rest) && url_may_start_after(&s[..i]) {
            bare_url(rest).map(|url| (hyperlink(url, url), url.len()))
        } else {
            None
        };
        match step {
            Some((drawn, used)) => {
                out.push_str(&drawn);
                i += used;
            }
            None => {
                let ch = rest.chars().next().expect("a char: i is inside s");
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// `` `code` `` (a run of backticks closed by a run of the same length): the
/// code colour, the backticks dropped; with the bytes used
fn code_span(rest: &str) -> Option<(String, usize)> {
    let ticks = rest.bytes().take_while(|b| *b == b'`').count();
    let fence = "`".repeat(ticks);
    let body = &rest[ticks..];
    let mut from = 0;
    while let Some(at) = body[from..].find(&fence) {
        let at = from + at;
        let run = body[at..].bytes().take_while(|b| *b == b'`').count();
        if run == ticks {
            let code = &body[..at];
            if code.is_empty() {
                return None;
            }
            return Some((format!("{CODE_COLOR}{code}{ANSWER_COLOR}"), ticks * 2 + at));
        }
        from = at + run;
    }
    None
}

/// `**bold**`: what is between the marks, and the bytes used, when the
/// opening mark is followed by a non-space and the closing one follows one
fn bold_span(rest: &str) -> Option<(&str, usize)> {
    let body = &rest[2..];
    if body.starts_with(char::is_whitespace) {
        return None;
    }
    let mut from = 0;
    while let Some(at) = body[from..].find("**") {
        let at = from + at;
        let inner = &body[..at];
        if !inner.is_empty() && !inner.ends_with(char::is_whitespace) {
            return Some((inner, at + 4));
        }
        from = at + 2;
    }
    None
}

/// `[text](url)`, the url balanced in its parentheses, its optional title
/// dropped: the text, the url and the bytes used
fn link(rest: &str) -> Option<(&str, &str, usize)> {
    let close = rest.find(']')?;
    let text = &rest[1..close];
    // a control character (an escape sequence) in the text could retarget the link
    if text.is_empty()
        || text.contains('[')
        || text.chars().any(char::is_control)
        || !rest[close + 1..].starts_with('(')
    {
        return None;
    }
    let target = &rest[close + 2..];
    let mut depth = 0usize;
    let mut end = None;
    for (at, ch) in target.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' if depth == 0 => {
                end = Some(at);
                break;
            }
            ')' => depth -= 1,
            _ => {}
        }
    }
    let end = end?;
    let url = target[..end].split_whitespace().next()?;
    let url = url
        .strip_prefix('<')
        .and_then(|u| u.strip_suffix('>'))
        .unwrap_or(url);
    // a control character (an escape sequence) never goes into a link
    if url.is_empty() || url.chars().any(char::is_control) {
        return None;
    }
    Some((text, url, close + 2 + end + 1))
}

fn starts_url(rest: &str) -> bool {
    rest.starts_with("http://") || rest.starts_with("https://")
}

/// GFM: a bare URL starts at the line's start, after whitespace or after one
/// of `*_~("'<`
fn url_may_start_after(before: &str) -> bool {
    match before.chars().next_back() {
        None => true,
        Some(ch) => ch.is_whitespace() || matches!(ch, '*' | '_' | '~' | '(' | '"' | '\'' | '<'),
    }
}

/// a bare URL at the start of `rest`, GFM's trailing punctuation left out:
/// `?!.,:;*_~'"`, and a `)` the URL has no `(` for
fn bare_url(rest: &str) -> Option<&str> {
    let mut end = rest
        .find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>'))
        .unwrap_or(rest.len());
    loop {
        let url = &rest[..end];
        let last = url.chars().next_back()?;
        let drop = match last {
            '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' | '"' => true,
            ')' => url.matches(')').count() > url.matches('(').count(),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= last.len_utf8();
    }
    let url = &rest[..end];
    let host = url.split_once("://")?.1;
    host.chars().next().filter(|c| c.is_alphanumeric())?;
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK_END: &str = "\x1b]8;;\x1b\\";

    /// with OSC 8 links, as a live terminal gets them
    fn inline(text: &str) -> String {
        super::inline(text, true)
    }

    #[test]
    fn without_osc_8_a_link_is_plain_text_and_its_url_and_a_bare_url_is_left_alone() {
        let plain = |t: &str| super::inline(t, false);
        assert_eq!(
            plain("see [docs](https://a.b/c) now"),
            "see docs (https://a.b/c) now"
        );
        assert_eq!(plain("go to https://a.b/c."), "go to https://a.b/c.");
        assert_eq!(
            plain("**b** `c`"),
            format!("{BOLD}b{BOLD_OFF}{ANSWER_COLOR} {CODE_COLOR}c{ANSWER_COLOR}")
        );
        assert!(!plain("[a](https://x.y) https://z.w").contains("\x1b]8"));
    }

    #[test]
    fn a_control_character_in_a_links_text_or_after_a_bare_url_is_not_linked() {
        // not a link: it stays as written (its URL, in parentheses, is a bare one)
        let drawn = inline("[x\x1b]8;;e\x1b\\y](https://a.b)");
        assert!(drawn.starts_with("[x\x1b"), "{drawn:?}");
        assert!(!drawn.contains(" (https://a.b)"), "{drawn:?}");
        // a bare URL stops at the escape: only the URL part is a link
        assert_eq!(
            inline("https://a.b/c\x1b[31m red"),
            format!("{}\x1b[31m red", link_to("https://a.b/c", "https://a.b/c"))
        );
    }

    #[test]
    fn a_tilde_fence_is_a_fence_and_only_its_own_marker_closes_it() {
        let text = "~~~\n**a**\n```\n**b**\n~~~\n**c**";
        assert_eq!(
            inline(text),
            format!("~~~\n**a**\n```\n**b**\n~~~\n{BOLD}c{BOLD_OFF}{ANSWER_COLOR}")
        );
    }

    fn link_to(url: &str, text: &str) -> String {
        format!("\x1b]8;;{url}\x1b\\{text}{LINK_END}")
    }

    #[test]
    fn text_without_markdown_is_unchanged() {
        let text = "plain words\n- a list\n> a quote\n1. one * two";
        assert_eq!(inline(text), text);
    }

    #[test]
    fn a_link_shows_its_text_as_a_link_then_its_url() {
        assert_eq!(
            inline("see [the docs](https://a.b/c) now"),
            format!(
                "see {} (https://a.b/c) now",
                link_to("https://a.b/c", "the docs")
            )
        );
    }

    #[test]
    fn a_links_url_may_hold_parentheses_and_a_title_is_dropped() {
        let url = "https://en.wikipedia.org/wiki/Rust_(language)";
        assert_eq!(
            inline(&format!("[Rust]({url})")),
            format!("{} ({url})", link_to(url, "Rust"))
        );
        assert_eq!(
            inline("[a](https://x.y \"a title\")"),
            format!("{} (https://x.y)", link_to("https://x.y", "a"))
        );
    }

    #[test]
    fn a_broken_link_and_an_image_stay_as_written() {
        for text in ["[no url]", "[a] (b)", "[a](", "![alt](https://x.y/i.png)"] {
            assert_eq!(inline(text), text, "{text}");
        }
        // an escape sequence never goes into a link's url
        let drawn = inline("[a](https://x.y/\x1b]0;t\x07)");
        assert!(drawn.starts_with("[a]("), "{drawn:?}");
        assert!(!drawn.contains("\x1b]8;;https://x.y/\x1b]0"), "{drawn:?}");
    }

    #[test]
    fn a_bare_url_is_a_link_of_itself() {
        assert_eq!(
            inline("go to https://a.b/c/d?e=1 please"),
            format!(
                "go to {} please",
                link_to("https://a.b/c/d?e=1", "https://a.b/c/d?e=1")
            )
        );
        assert_eq!(
            inline("http://localhost:8080/x"),
            link_to("http://localhost:8080/x", "http://localhost:8080/x")
        );
    }

    #[test]
    fn a_bare_url_ending_a_sentence_leaves_the_punctuation_out() {
        for tail in [".", ",", ":", ";", "!", "?", "?!"] {
            assert_eq!(
                inline(&format!("see https://a.b/c{tail}")),
                format!("see {}{tail}", link_to("https://a.b/c", "https://a.b/c")),
                "{tail}"
            );
        }
    }

    #[test]
    fn a_bare_url_in_parentheses_leaves_the_closing_one_out_but_keeps_a_matched_pair() {
        assert_eq!(
            inline("(see https://a.b/c)"),
            format!("(see {})", link_to("https://a.b/c", "https://a.b/c"))
        );
        assert_eq!(
            inline("https://a.b/Rust_(language)"),
            link_to("https://a.b/Rust_(language)", "https://a.b/Rust_(language)")
        );
        assert_eq!(
            inline("(https://a.b/c)."),
            format!("({}).", link_to("https://a.b/c", "https://a.b/c"))
        );
    }

    #[test]
    fn a_bare_url_needs_a_host_and_a_boundary_before_it() {
        assert_eq!(inline("https://"), "https://");
        assert_eq!(inline("xhttps://a.b"), "xhttps://a.b");
    }

    #[test]
    fn a_link_texts_own_url_is_not_linked_twice() {
        assert_eq!(
            inline("[https://a.b](https://a.b)"),
            format!("{} (https://a.b)", link_to("https://a.b", "https://a.b"))
        );
    }

    #[test]
    fn bold_is_bold_and_the_answer_colour_comes_back() {
        assert_eq!(
            inline("a **b c** d"),
            format!("a {BOLD}b c{BOLD_OFF}{ANSWER_COLOR} d")
        );
        for text in ["**", "** a**", "**a **", "a ** b ** c", "**a"] {
            assert_eq!(inline(text), text, "{text}");
        }
    }

    #[test]
    fn code_has_its_colour_the_ticks_dropped_and_the_answer_colour_back() {
        assert_eq!(
            inline("run `cargo test` now"),
            format!("run {CODE_COLOR}cargo test{ANSWER_COLOR} now")
        );
        assert_eq!(
            inline("a ``b ` c`` d"),
            format!("a {CODE_COLOR}b ` c{ANSWER_COLOR} d")
        );
        for text in ["a ` b", "``", "a `` b `"] {
            assert_eq!(inline(text), text, "{text}");
        }
    }

    #[test]
    fn nothing_inside_inline_code_is_touched() {
        assert_eq!(
            inline("`**not bold** https://a.b [x](y)`"),
            format!("{CODE_COLOR}**not bold** https://a.b [x](y){ANSWER_COLOR}")
        );
    }

    #[test]
    fn a_heading_line_is_bold_with_its_hashes_dropped() {
        assert_eq!(
            inline("# Title"),
            format!("{BOLD}Title{BOLD_OFF}{ANSWER_COLOR}")
        );
        assert_eq!(
            inline("### A `b` c"),
            format!("{BOLD}A {CODE_COLOR}b{ANSWER_COLOR} c{BOLD_OFF}{ANSWER_COLOR}")
        );
        for text in [
            "#nospace",
            "####### seven",
            "    # indented four",
            "#",
            "# ",
        ] {
            assert_eq!(inline(text), text, "{text}");
        }
    }

    #[test]
    fn bold_inside_a_heading_does_not_turn_the_heading_off() {
        assert_eq!(
            inline("# a **b** c"),
            format!("{BOLD}a b c{BOLD_OFF}{ANSWER_COLOR}")
        );
    }

    #[test]
    fn nothing_inside_a_fence_is_touched() {
        let text = "```\n# not a heading\n**no** `no` https://a.b [x](y)\n```\n**yes**";
        assert_eq!(
            inline(text),
            format!(
                "```\n# not a heading\n**no** `no` https://a.b [x](y)\n```\n{BOLD}yes{BOLD_OFF}{ANSWER_COLOR}"
            )
        );
    }

    #[test]
    fn a_link_may_hold_bold_and_code() {
        assert_eq!(
            inline("[**b** `c`](https://x.y)"),
            format!(
                "{} (https://x.y)",
                link_to(
                    "https://x.y",
                    &format!("{BOLD}b{BOLD_OFF}{ANSWER_COLOR} {CODE_COLOR}c{ANSWER_COLOR}")
                )
            )
        );
    }

    #[test]
    fn no_style_ends_with_a_reset() {
        let drawn = inline("# h **b** `c` [l](https://a.b) https://c.d");
        assert!(!drawn.contains("\x1b[0m"), "{drawn:?}");
    }

    #[test]
    fn text_in_other_scripts_passes_through() {
        assert_eq!(
            inline("héllo **wörld** 日本語"),
            format!("héllo {BOLD}wörld{BOLD_OFF}{ANSWER_COLOR} 日本語")
        );
    }
}
