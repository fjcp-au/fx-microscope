//! The colours and glyphs, in one place: every escape the drawing uses comes
//! from here. They follow FXMacroscope's meanings where a terminal can show
//! them (its transcript rows, `NoticeStyle`, `ToolRow`'s attention colours),
//! so the two front ends read as one product:
//!
//! - **secondary** grey: routine detail (the stats line, the omitted note,
//!   the dividers, a tool call's later argument lines)
//! - **problem** red: a warning or an error notice, a failed tool call, a
//!   non-zero exit code, a denied approval
//! - **stop** yellow: a tool call to stop and look at (unsandboxed or gated),
//!   and an approved decision's tick
//! - **noted** green: an ungated unsandboxed runner (noted, not alarming)
//! - **asks** blue: MICA's question to the human
//! - **stderr** muted rose: a running call's stderr in its live tail (its
//!   stdout is grey), distinct without the alarm of red
//!
//! The terminal's own voices stay its own: the harness's bright green, the
//! answer's blue italic, the thinking dots (README, "Looking like FXMacroscope").

/// every attribute off
pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
/// bold off only: a row's colour carries on after it
pub const BOLD_OFF: &str = "\x1b[22m";
pub const ITALIC: &str = "\x1b[3m";

/// the harness voice: bright green, for status lines and MICA's notes
pub const HARNESS_COLOR: &str = "\x1b[92m";
/// the model's answer: blue italic
pub const ANSWER_COLOR: &str = "\x1b[3;38;5;75m";
/// inline code in an answer: upright, tan (italic off only, so a bold heading
/// stays bold; `ANSWER_COLOR` follows it)
pub const CODE_COLOR: &str = "\x1b[23;38;5;180m";
/// the thinking dots: bold blue
pub const THINKING_COLOR: &str = "\x1b[1;38;5;75m";

/// routine detail: grey (FXMacroscope's secondary)
pub const SECONDARY_COLOR: &str = "\x1b[90m";
/// a problem: red (FXMacroscope's red)
pub const PROBLEM_COLOR: &str = "\x1b[91m";
/// a tool call to stop and look at, and an approval's tick: yellow
pub const STOP_COLOR: &str = "\x1b[93m";
/// an ungated unsandboxed runner: green, a success colour
pub const NOTED_COLOR: &str = "\x1b[32m";
/// a running call's stderr, in its live tail: muted rose
pub const STDERR_COLOR: &str = "\x1b[38;5;174m";
/// MICA's question: bold blue (FXMacroscope's tint)
pub const ASKS_COLOR: &str = "\x1b[1;38;5;75m";

/// an approved decision's glyph (FXMacroscope's `checkmark.circle`)
pub const APPROVED_GLYPH: &str = "✓";
/// a denied decision's glyph (FXMacroscope's `xmark.circle`)
pub const DENIED_GLYPH: &str = "✗";
/// the rule either side of a divider's label
pub const RULE: &str = "────────";
/// between the items of the stats line
pub const DOT: &str = " · ";

/// the gates' colours, wrapped in readline's `\x01..\x02` non-printing
/// markers (a prompt's escapes must not count toward its width)
pub mod marked {
    pub const RED: &str = "\x01\x1b[91m\x02";
    /// truecolor red, a touch below pure: the approve gate must be unmissable
    pub const BOLD_RED: &str = "\x01\x1b[1;38;2;200;40;40m\x02";
    pub const GREEN: &str = "\x01\x1b[1;38;5;83m\x02";
    pub const UNDERLINE: &str = "\x01\x1b[4m\x02";
    /// underline off only --- the green carries on after it
    pub const UNDERLINE_OFF: &str = "\x01\x1b[24m\x02";
    pub const YELLOW: &str = "\x01\x1b[33m\x02";
    /// amber: the cache countdown in its last minute
    pub const AMBER: &str = "\x01\x1b[38;5;214m\x02";
    /// dimmed (bold off, grey): the cache gone cold; the prompt's green after
    pub const DIM: &str = "\x01\x1b[22;90m\x02";
    pub const RESET: &str = "\x01\x1b[0m\x02";
}

/// is this notice a problem (red)? MICA's stated severity decides when it
/// states one; a replayed notice states none, so its text decides: MICA's own
/// `[WARNING: ...]` and `[ERROR: ...]` forms, or a line starting `warn...` or
/// naming a ` warning` (FXMacroscope's `NoticeStyle.isProblem`)
pub fn is_problem(text: &str, severity: Option<microprotocol::ui_events::Severity>) -> bool {
    use microprotocol::ui_events::Severity;
    match severity {
        Some(Severity::Warning | Severity::Error) => true,
        Some(Severity::Info) => false,
        None => {
            let lowered = text.to_lowercase();
            let net = net_line(text).is_some_and(|line| {
                line.starts_with("net: DENIED") || line.starts_with("net: proxy:")
            });
            net || text.starts_with("[WARNING")
                || text.starts_with("[ERROR")
                || lowered.starts_with("warn")
                || lowered.contains(" warning")
        }
    }
}

/// a session proxy's `net:` report without its brackets, if `text` is one
/// (FXMacroscope's `NetNotice`)
fn net_line(text: &str) -> Option<&str> {
    let line = text.trim();
    let line = line
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(line);
    line.starts_with("net: ").then_some(line)
}

/// is this notice a `net:` report? Drawn as a quiet grey line, red when a problem
pub fn is_net(text: &str) -> bool {
    net_line(text).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use microprotocol::ui_events::Severity;

    #[test]
    fn a_notice_is_a_problem_by_its_severity_else_by_its_text() {
        assert!(is_problem("anything", Some(Severity::Warning)));
        assert!(is_problem("anything", Some(Severity::Error)));
        assert!(!is_problem("switched to tabs", Some(Severity::Info)));
        assert!(!is_problem("[WARNING: careful]", Some(Severity::Info))); // a stated severity is believed
                                                                          // stated none (a replay): the text decides
        assert!(is_problem("[ERROR: gone]", None));
        assert!(is_problem("Warning: .git is writable", None));
        assert!(is_problem("the sandbox gave a warning", None));
        assert!(!is_problem("[resumed]", None));
        // a replayed `net:` report: a denial or a proxy failure is, an allowance is not
        assert!(is_problem("net: DENIED example.com:443 --- no rule", None));
        assert!(is_problem("[net: proxy: failed to start]", None));
        assert!(!is_problem("net: allowed example.com:443", None));
    }

    #[test]
    fn a_net_report_is_told_by_its_prefix_bracketed_or_not() {
        assert!(is_net("net: allowed example.com:443 × 3"));
        assert!(is_net("  [net: DENIED example.com:443 --- why]\n"));
        assert!(!is_net("network is down"));
        assert!(!is_net("[resumed]"));
    }

    /// every escape opens with ESC and the marked ones are wrapped, so none
    /// counts toward a readline prompt's width
    #[test]
    fn the_palette_is_escapes_and_the_marked_ones_are_wrapped() {
        for code in [
            RESET,
            BOLD,
            BOLD_OFF,
            ITALIC,
            HARNESS_COLOR,
            ANSWER_COLOR,
            THINKING_COLOR,
            SECONDARY_COLOR,
            PROBLEM_COLOR,
            STOP_COLOR,
            NOTED_COLOR,
            STDERR_COLOR,
            ASKS_COLOR,
        ] {
            assert!(code.starts_with("\x1b[") && code.ends_with('m'), "{code:?}");
        }
        for code in [
            marked::RED,
            marked::BOLD_RED,
            marked::GREEN,
            marked::UNDERLINE,
            marked::UNDERLINE_OFF,
            marked::YELLOW,
            marked::RESET,
        ] {
            assert!(
                code.starts_with("\x01\x1b[") && code.ends_with("m\x02"),
                "{code:?}"
            );
        }
    }
}
