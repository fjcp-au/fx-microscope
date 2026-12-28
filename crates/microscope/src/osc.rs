//! OSC escape-sequence writers: the tab title and desktop notifications.
//!
//! A config-free leaf, using only `clean`, itself a leaf: the --set-title
//! fast exit must work before --- and without --- config, from any directory. Whether an
//! escape may go out at all is the caller's call (`output::terminal_out`);
//! this module only builds and writes them.

use std::io::{IsTerminal, Write};

/// the tab title set to literal text --- the whole job of `--set-title`
pub fn set_title_text(title: &str) {
    if terminal() {
        osc(&format!("2;{title}"));
    }
}

/// stdout is a terminal (in unit tests, an open OSC sink stands in for one)
pub fn terminal() -> bool {
    #[cfg(test)]
    if test_sink::active() {
        return true;
    }
    std::io::stdout().is_terminal()
}

/// write an OSC sequence (`ESC ] payload BEL`), unconditionally: the caller
/// has checked that stdout is a terminal (and not captured), since piped
/// output must not carry escape codes
pub fn osc(payload: &str) {
    let sequence = format!("\x1b]{}\x07", clean(payload));
    #[cfg(test)]
    if test_sink::write(&sequence) {
        return;
    }
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(sequence.as_bytes());
    let _ = stdout.flush();
}

/// unit tests stand a buffer in for the terminal: while a sink is open on this thread, OSC writes land in it.
#[cfg(test)]
pub(crate) mod test_sink {
    use std::cell::RefCell;

    thread_local! {
        static SINK: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(crate) fn active() -> bool {
        SINK.with(|s| s.borrow().is_some())
    }

    pub(crate) fn write(text: &str) -> bool {
        SINK.with(|s| s.borrow_mut().as_mut().map(|b| b.push_str(text)).is_some())
    }

    /// run `f` with a sink open; what it wrote
    pub(crate) fn collect(f: impl FnOnce()) -> String {
        SINK.with(|s| *s.borrow_mut() = Some(String::new()));
        f();
        SINK.with(|s| s.borrow_mut().take().unwrap_or_default())
    }
}

/// `text` as an OSC 8 hyperlink to `url`: the text stays as it is, a terminal
/// that knows OSC 8 makes it clickable, and one that doesn't shows it plain.
/// Built into the text (not written), so it travels with the line it is in;
/// the caller has checked that a terminal is being drawn on
pub fn hyperlink(url: &str, text: &str) -> String {
    format!("\x1b]8;;{url}\x1b\\{text}\x1b]8;;\x1b\\")
}

/// the `file://` URL of an absolute path, percent-encoded: everything but
/// letters, digits, `-._~` and the `/` between the parts becomes `%XX`
pub fn file_url(path: &str) -> String {
    let mut url = String::from("file://");
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                url.push(byte as char)
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// `text` as one line fit for an OSC payload (`clean::line`, invisible
/// characters dropped): a stray BEL or ESC would end the sequence early and
/// spill the rest onto the screen, and a C1 or bidi character would still
/// reach the title or the notification
pub fn clean(text: &str) -> String {
    crate::clean::line(text, crate::clean::Mode::Drop)
        .text
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleans() {
        // an escape sequence goes whole, a newline becomes a space
        assert_eq!(super::clean("a\x1b\x07b\nc "), "ab c");
        assert_eq!(super::clean("a\u{9b}b\u{202E}c\u{200D}"), "abc\u{200D}");
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn set_title_text_writes_osc_2_with_the_literal_text() {
        let got = test_sink::collect(|| set_title_text("deploy watch ⌚"));
        assert_eq!(got, "\x1b]2;deploy watch ⌚\x07");
    }

    #[test]
    fn osc_collapses_control_characters_in_the_payload() {
        let got = test_sink::collect(|| osc("2;a\x07b\x1bc\nd"));
        assert_eq!(got, "\x1b]2;ab d\x07"); // a BEL or ESC must not end the sequence early
    }

    #[test]
    fn osc_is_silent_when_stdout_is_not_a_tty() {
        // no sink: the test harness's stdout is not a terminal (or is captured)
        if std::io::stdout().is_terminal() {
            return;
        }
        assert!(!terminal());
        set_title_text("piped"); // writes nothing (and must not panic)
    }

    #[test]
    fn clean_strips_and_flattens_control_characters() {
        assert_eq!(clean("  a\x07b\x1fc "), "abc");
        assert_eq!(clean("a\x7f\x7fb"), "ab"); // DEL is a control character too
        assert_eq!(clean("a\tb\nc"), "a b c");
    }

    /// OSC 8: `ESC ] 8 ; ; URL ST text ESC ] 8 ; ; ST`, the text untouched
    #[test]
    fn a_hyperlink_wraps_the_text_in_osc_8() {
        assert_eq!(
            hyperlink("file:///a/b.md", "docs/b.md"),
            "\x1b]8;;file:///a/b.md\x1b\\docs/b.md\x1b]8;;\x1b\\"
        );
    }

    #[test]
    fn a_file_url_is_percent_encoded() {
        assert_eq!(
            file_url("/Users/example/docs/a.md"),
            "file:///Users/example/docs/a.md"
        );
        assert_eq!(
            file_url("/Users/example/my docs/a b.md"),
            "file:///Users/example/my%20docs/a%20b.md"
        );
        assert_eq!(
            file_url("/x/100%/é#?.md"),
            "file:///x/100%25/%C3%A9%23%3F.md"
        );
    }

    #[test]
    fn terminal_is_stdout() {
        assert_eq!(terminal(), std::io::stdout().is_terminal());
        assert!(test_sink::collect(|| assert!(terminal())).is_empty()); // a sink stands in for a tty
    }
}
