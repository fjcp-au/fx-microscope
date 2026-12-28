//! A running tool call's output, live (`tool-output`, fx-microprotocol's
//! docs/tool-output.md): a bounded tail drawn just under the call's row while
//! the call runs, redrawn in place as output arrives, and erased at the
//! call's result, so the scrollback keeps the row exactly as it was before.
//!
//! The tail is an overlay at the bottom of the screen: anything else about to
//! draw erases it first (`settle`, from `output::emit` and before every gate),
//! and the call's next output draws it again under whatever came since. Each
//! of its lines takes one terminal row (clipped to the width), so erasing is
//! moving up that many rows and clearing to the end of the screen.
//!
//! A terminal row has no expand and collapse here: every tool row shows its
//! whole call (README, "Looking like FXMacroscope"), so a running call's row
//! counts as expanded. Nothing draws when stdout is not a terminal, while
//! something captures the output, or under `-c` (its drawing goes to stderr).

use std::collections::{BTreeSet, VecDeque};
use std::io::Write;
use std::sync::Mutex;

use microprotocol_util::spawn::OutputStream;

use crate::clean::{self, Mode};
use crate::output::{self, ScreenState};
use crate::render::{MARKER_OFF, MARKER_ON};
use crate::style::{ITALIC, RESET, SECONDARY_COLOR, STDERR_COLOR};

/// the most output lines the tail shows (fewer on a short window)
pub const MAX_LINES: usize = 20;
/// the tail's lines sit indented under the row, as its later argument lines do
const INDENT: &str = "  ";
/// a line still waiting for its end longer than this keeps only its end
const MAX_PENDING_CHARS: usize = 4096;

/// a stream's unfinished line: its text, and whether a `\r` returned to its
/// start (the next character starts the line over)
struct Pending {
    text: String,
    returned: bool,
}

impl Pending {
    const fn new() -> Self {
        Pending {
            text: String::new(),
            returned: false,
        }
    }
}

struct Live {
    /// calls with a banner and no result yet: output for any other is ignored
    open: BTreeSet<String>,
    /// the call whose output is held
    call: String,
    /// its finished lines, newest last, at most `MAX_LINES`
    lines: VecDeque<(OutputStream, String)>,
    /// each stream's unfinished line (stdout, stderr)
    pending: [Pending; 2],
    /// bytes the core's throttle skipped
    dropped: u64,
    /// terminal rows the drawn tail takes now (0: not on screen)
    rows: usize,
}

static LIVE: Mutex<Live> = Mutex::new(Live::new());

impl Live {
    const fn new() -> Self {
        Live {
            open: BTreeSet::new(),
            call: String::new(),
            lines: VecDeque::new(),
            pending: [Pending::new(), Pending::new()],
            dropped: 0,
            rows: 0,
        }
    }

    /// forget the held output (the screen is the caller's to erase)
    fn clear(&mut self) {
        self.lines.clear();
        self.pending = [Pending::new(), Pending::new()];
        self.dropped = 0;
    }

    /// the escapes that erase the drawn tail; none is drawn after them
    fn erase(&mut self) -> String {
        let rows = std::mem::take(&mut self.rows);
        if rows == 0 {
            String::new()
        } else {
            format!("\x1b[{rows}A\r\x1b[J")
        }
    }

    /// take in a piece of one stream's output: `\n` ends a line, `\r`
    /// returns to its start
    fn feed(&mut self, stream: OutputStream, text: &str) {
        let index = stream_index(stream);
        for ch in text.chars() {
            let pending = &mut self.pending[index];
            match ch {
                '\n' => {
                    let line = std::mem::take(&mut pending.text);
                    pending.returned = false;
                    self.lines.push_back((stream, line));
                    while self.lines.len() > MAX_LINES {
                        self.lines.pop_front();
                    }
                }
                '\r' => pending.returned = true,
                ch => {
                    if pending.returned {
                        pending.text.clear();
                        pending.returned = false;
                    }
                    pending.text.push(ch);
                    if pending.text.len() > MAX_PENDING_CHARS {
                        let cut = pending
                            .text
                            .char_indices()
                            .map(|(at, _)| at)
                            .find(|at| pending.text.len() - at <= MAX_PENDING_CHARS / 2)
                            .unwrap_or(0);
                        pending.text.drain(..cut);
                    }
                }
            }
        }
    }

    /// the tail as drawn on a window `width` × `height`: a note of skipped
    /// output, then the newest lines (an unfinished line counts), each on one
    /// row; empty when there is nothing to show
    fn frame(&self, width: usize, height: usize) -> Vec<String> {
        let unfinished = [OutputStream::Stdout, OutputStream::Stderr]
            .into_iter()
            .filter(|stream| !self.pending[stream_index(*stream)].text.is_empty())
            .map(|stream| (stream, self.pending[stream_index(stream)].text.as_str()));
        let all: Vec<(OutputStream, &str)> = self
            .lines
            .iter()
            .map(|(stream, line)| (*stream, line.as_str()))
            .chain(unfinished)
            .collect();
        if all.is_empty() && self.dropped == 0 {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let mut room = MAX_LINES.min(height.saturating_sub(4)).max(1);
        if self.dropped > 0 {
            rows.push(format!(
                "{INDENT}{SECONDARY_COLOR}{ITALIC}… {} skipped{RESET}",
                size(self.dropped)
            ));
            room = room.saturating_sub(1).max(1);
        }
        let columns = width.saturating_sub(INDENT.len() + 1).max(1);
        for (stream, line) in &all[all.len().saturating_sub(room)..] {
            let colour = match stream {
                OutputStream::Stdout => SECONDARY_COLOR,
                OutputStream::Stderr => STDERR_COLOR,
            };
            rows.push(format!("{INDENT}{colour}{}{RESET}", clip(line, columns)));
        }
        rows
    }

    /// erase what is drawn and draw the tail again, when the screen allows:
    /// the escapes and lines to write
    fn redraw(&mut self) -> String {
        let mut out = self.erase();
        if !drawable() {
            return out;
        }
        let (width, height) = window();
        let rows = self.frame(width, height);
        // under its own row the tail follows it at once; under anything else
        // (a replay's rule, say) it keeps the screen's one blank line
        let blank = !crate::render::tool_row_open()
            && output::state() == ScreenState::Due
            && !rows.is_empty();
        if blank {
            out.push('\n');
        }
        for row in &rows {
            out.push_str(row);
            out.push('\n');
        }
        self.rows = rows.len() + usize::from(blank);
        out
    }
}

fn stream_index(stream: OutputStream) -> usize {
    match stream {
        OutputStream::Stdout => 0,
        OutputStream::Stderr => 1,
    }
}

/// a byte count, short: `512 bytes`, `20.0 KiB`, `1.5 MiB`
fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// how many columns a character takes: two for the wide East Asian and emoji
/// blocks, one for the rest
fn columns_of(ch: char) -> usize {
    let wide = matches!(u32::from(ch),
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD);
    if wide {
        2
    } else {
        1
    }
}

/// a line that fits in `columns`: cleaned (`clean`: whole escape sequences
/// and control characters dropped, a command's own colours with them, and each
/// invisible character shown as a `[U+XXXX]` marker, in the marker's style, and
/// counted at its own columns), tabs to spaces, and a longer line cut, ending
/// in `…`
fn clip(line: &str, columns: usize) -> String {
    // U+2028 and U+2029 are line breaks to some terminals: a space, as `line` has them
    let line = line.replace(['\u{2028}', '\u{2029}'], " ");
    let cleaned = clean::block(&line, Mode::Show);
    // each cell: what to draw, and its columns
    let mut cells: Vec<(String, usize)> = Vec::new();
    let mut used = 0;
    let mut marks = cleaned.marks.iter();
    let mut next_mark = marks.next();
    let mut chars = cleaned.text.char_indices();
    while let Some((at, ch)) = chars.next() {
        if let Some(mark) = next_mark.filter(|m| m.start == at) {
            // a marker is one cell, never cut in two
            let text = &cleaned.text[mark.clone()];
            cells.push((format!("{MARKER_ON}{text}{MARKER_OFF}"), text.len()));
            used += text.len();
            next_mark = marks.next();
            while chars.clone().next().is_some_and(|(next, _)| next < mark.end) {
                chars.next();
            }
        } else if ch == '\t' {
            let spaces = 8 - used % 8;
            cells.extend(std::iter::repeat_n((" ".to_string(), 1), spaces));
            used += spaces;
        } else {
            let width = columns_of(ch);
            cells.push((ch.to_string(), width));
            used += width;
        }
    }
    if used <= columns {
        return cells.into_iter().map(|(text, _)| text).collect();
    }
    let mut out = String::new();
    let mut taken = 0;
    for (text, width) in cells {
        if taken + width > columns.saturating_sub(1) {
            break;
        }
        out.push_str(&text);
        taken += width;
    }
    out.push('…');
    out
}

/// the screen can take the tail: the terminal is drawn on, and the cursor is
/// at the start of a line
fn drawable() -> bool {
    #[cfg(test)]
    if SCREEN.lock().expect("screen lock").is_some() {
        return output::state() != ScreenState::Partial;
    }
    output::live_terminal() && output::state() != ScreenState::Partial
}

/// the window's columns and rows (80 × 24 when it won't say)
fn window() -> (usize, usize) {
    #[cfg(test)]
    if SCREEN.lock().expect("screen lock").is_some() {
        return *WINDOW.lock().expect("window lock");
    }
    // SAFETY: TIOCGWINSZ fills in the zeroed winsize, or fails and leaves it
    unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) == 0
            && size.ws_col > 0
            && size.ws_row > 0
        {
            (usize::from(size.ws_col), usize::from(size.ws_row))
        } else {
            (80, 24)
        }
    }
}

/// write straight to the terminal: the tail is not part of the drawing
/// `emit` keeps (and `emit` erases it)
fn write(text: &str) {
    if text.is_empty() {
        return;
    }
    #[cfg(test)]
    if let Some(screen) = SCREEN.lock().expect("screen lock").as_mut() {
        screen.push_str(text);
        return;
    }
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

/// a tool row was drawn: output for its call may come
pub fn opened(call: &str) {
    if !call.is_empty() {
        LIVE.lock()
            .expect("live lock")
            .open
            .insert(call.to_string());
    }
}

/// a call's result: its tail gives way to the row's usual result view (a
/// result without a call ends whatever is held, as it pairs with the last row)
pub fn closed(call: &str) {
    let mut live = LIVE.lock().expect("live lock");
    live.open.remove(call);
    if call.is_empty() || call == live.call {
        let out = live.erase();
        live.clear();
        live.call.clear();
        write(&out);
    }
}

/// a piece of a running call's output: held, and the tail drawn again. A
/// call without a row is ignored; `tail` replaces what is held for the call
pub fn output(call: &str, stream: OutputStream, text: &str, dropped: u64, tail: bool) {
    let mut live = LIVE.lock().expect("live lock");
    if !live.open.contains(call) {
        return;
    }
    if live.call != call || tail {
        live.clear();
        live.call = call.to_string();
    }
    live.dropped += dropped;
    live.feed(stream, text);
    let out = live.redraw();
    write(&out);
}

/// something else is about to draw: erase the tail (the call's next output
/// draws it again, below)
pub fn settle() {
    let Ok(mut live) = LIVE.try_lock() else {
        return;
    };
    let out = live.erase();
    drop(live);
    write(&out);
}

/// the turn is over: erase the tail and forget every call
pub fn reset() {
    let mut live = LIVE.lock().expect("live lock");
    let out = live.erase();
    *live = Live::new();
    write(&out);
}

/// test-only: what the tail wrote, standing in for the terminal
#[cfg(test)]
static SCREEN: Mutex<Option<String>> = Mutex::new(None);
#[cfg(test)]
static WINDOW: Mutex<(usize, usize)> = Mutex::new((40, 30));

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::STDERR_COLOR;
    use microscope_testkit::serial;
    use OutputStream::{Stderr, Stdout};

    /// a fresh tail on a `width` × `height` stand-in terminal, after a row
    /// for call `c1`; what `f` wrote to it
    fn screen(width: usize, height: usize, f: impl FnOnce()) -> String {
        let _g = serial();
        output::reset();
        *LIVE.lock().unwrap() = Live::new();
        *WINDOW.lock().unwrap() = (width, height);
        *SCREEN.lock().unwrap() = Some(String::new());
        crate::render::TOOL_ROW_OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
        opened("c1");
        f();
        crate::render::TOOL_ROW_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
        let written = SCREEN.lock().unwrap().take().unwrap_or_default();
        *LIVE.lock().unwrap() = Live::new();
        written
    }

    fn grey(text: &str) -> String {
        format!("{INDENT}{SECONDARY_COLOR}{text}{RESET}\n")
    }

    #[test]
    fn output_draws_under_the_row_and_redraws_in_place() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "one\ntwo", 0, false);
            output("c1", Stdout, "\n", 0, false);
        });
        let first = format!("{}{}", grey("one"), grey("two"));
        assert_eq!(out, format!("{first}\x1b[2A\r\x1b[J{first}"));
    }

    #[test]
    fn stderr_has_its_own_colour() {
        let out = screen(40, 30, || output("c1", Stderr, "warning\n", 0, false));
        assert_eq!(out, format!("{INDENT}{STDERR_COLOR}warning{RESET}\n"));
    }

    #[test]
    fn a_carriage_return_starts_the_line_over() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "10%\r50%\r100%\r\ndone", 0, false)
        });
        assert_eq!(out, format!("{}{}", grey("100%"), grey("done")));
    }

    #[test]
    fn the_tail_keeps_the_newest_lines() {
        let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let out = screen(40, 60, || output("c1", Stdout, &text, 0, false));
        assert_eq!(out.lines().count(), MAX_LINES);
        assert!(out.starts_with(&grey("line 11")), "{out:?}");
        assert!(out.ends_with(&grey("line 30")), "{out:?}");
        // a short window keeps fewer
        let out = screen(40, 10, || output("c1", Stdout, &text, 0, false));
        assert_eq!(out.lines().count(), 6);
    }

    #[test]
    fn skipped_output_is_noted_above_the_lines() {
        let out = screen(40, 30, || output("c1", Stdout, "later\n", 20480, false));
        assert_eq!(
            out,
            format!(
                "{INDENT}{SECONDARY_COLOR}{ITALIC}… 20.0 KiB skipped{RESET}\n{}",
                grey("later")
            )
        );
    }

    #[test]
    fn a_tail_replaces_what_is_held() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "old\n", 0, false);
            output("c1", Stdout, "new\n", 0, true);
        });
        assert_eq!(
            out,
            format!("{}\x1b[1A\r\x1b[J{}", grey("old"), grey("new"))
        );
    }

    #[test]
    fn a_call_without_a_row_is_ignored() {
        let out = screen(40, 30, || output("c9", Stdout, "stray\n", 0, false));
        assert_eq!(out, "");
    }

    #[test]
    fn the_result_erases_the_tail_and_ends_the_call() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "one\n", 0, false);
            closed("c1");
            output("c1", Stdout, "late\n", 0, false);
        });
        assert_eq!(out, format!("{}\x1b[1A\r\x1b[J", grey("one")));
    }

    #[test]
    fn something_else_drawing_erases_the_tail_and_the_next_output_draws_it_below() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "one\n", 0, false);
            settle();
            settle();
            write("NOTICE\n");
            output("c1", Stdout, "two\n", 0, false);
        });
        assert_eq!(
            out,
            format!(
                "{}\x1b[1A\r\x1b[JNOTICE\n{}{}",
                grey("one"),
                grey("one"),
                grey("two")
            )
        );
    }

    #[test]
    fn under_anything_but_its_row_the_tail_keeps_a_blank_line() {
        let out = screen(40, 30, || {
            crate::render::TOOL_ROW_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
            output::wrote_line();
            output("c1", Stdout, "one\n", 0, false);
        });
        assert_eq!(out, format!("\n{}", grey("one")));
    }

    #[test]
    fn mid_line_nothing_draws_until_a_line_is_free() {
        let out = screen(40, 30, || {
            output::wrote_partial();
            output("c1", Stdout, "one\n", 0, false);
        });
        assert_eq!(out, "");
    }

    #[test]
    fn the_turns_end_forgets_every_call() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "one\n", 0, false);
            reset();
            output("c1", Stdout, "two\n", 0, false);
        });
        assert_eq!(out, format!("{}\x1b[1A\r\x1b[J", grey("one")));
    }

    #[test]
    fn long_lines_are_clipped_to_the_window() {
        assert_eq!(clip("abcdef", 6), "abcdef");
        assert_eq!(clip("abcdefg", 6), "abcde…");
        assert_eq!(clip("a\tb", 20), "a       b");
        assert_eq!(clip("a\x07b", 20), "ab");
        assert_eq!(clip("日本語です", 6), "日本…");
        let out = screen(10, 30, || output("c1", Stdout, "0123456789abc\n", 0, false));
        assert_eq!(out, grey("012345…"));
    }

    #[test]
    fn a_commands_escape_sequences_and_bidi_overrides_are_cleaned_in_the_tail() {
        // a command's colours go, and its text stays
        assert_eq!(clip("\x1b[31mred \x1b[0m", 20), "red ");
        assert_eq!(clip("\x1b]0;title\x07ok", 20), "ok");
        // a Unicode line break is a space
        assert_eq!(clip("a\u{2028}b\u{2029}c", 20), "a b c");
        // a bidi override shows as its marker, in the marker's style
        let marker = format!("{MARKER_ON}[U+202E]{MARKER_OFF}");
        assert_eq!(clip("a\u{202e}b", 20), format!("a{marker}b"));
        // the marker counts its own columns (8), and is never cut in two
        assert_eq!(clip("ab\u{202e}cd", 12), format!("ab{marker}cd"));
        assert_eq!(clip("ab\u{202e}cd", 10), "ab…");
        let out = screen(12, 30, || {
            output("c1", Stdout, "\x1b[31mab\u{202e}cdefghij\n", 0, false)
        });
        assert_eq!(out, grey("ab…"));
    }

    #[test]
    fn sizes_read_short() {
        assert_eq!(size(512), "512 bytes");
        assert_eq!(size(20480), "20.0 KiB");
        assert_eq!(size(3 * 1024 * 1024 / 2), "1.5 MiB");
    }

    #[test]
    fn a_long_unfinished_line_keeps_its_end() {
        let mut live = Live::new();
        live.feed(Stdout, &"x".repeat(MAX_PENDING_CHARS + 1));
        assert!(live.pending[0].text.len() <= MAX_PENDING_CHARS);
    }

    #[test]
    fn a_result_without_a_call_ends_what_is_held() {
        let out = screen(40, 30, || {
            output("c1", Stdout, "one\n", 0, false);
            closed("");
        });
        assert_eq!(out, format!("{}\x1b[1A\r\x1b[J", grey("one")));
    }

    #[test]
    fn off_the_terminal_nothing_draws() {
        let _g = serial();
        *LIVE.lock().unwrap() = Live::new();
        output::reset();
        opened("c1");
        // stdout is no terminal under the test runner: held, never drawn
        let (_, captured) = output::capture(|| output("c1", Stdout, "one\n", 0, false));
        assert_eq!(captured, "");
        assert_eq!(LIVE.lock().unwrap().rows, 0);
        assert!(window().0 > 0);
        *LIVE.lock().unwrap() = Live::new();
    }
}
