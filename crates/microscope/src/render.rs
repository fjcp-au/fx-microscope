//! The drawing: each event, as `route` (or `replay`, for an entry it shows
//! as the live event) hands it over, onto the terminal through `output`:
//! answers (their tables aligned by `align`), notices, thinking dots, tool
//! rows, progress, titles and the turn's stats line. The gates' own blocks (`ask`), the human's own escapes' notes
//! (`shell`) and what only a replay shows (`replay`, via `replayed`) draw here
//! too, so `render` is the one logic module that prints. The colours and
//! glyphs are `style`'s, in FXMacroscope's meanings.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use std::collections::BTreeMap;

use microprotocol::ui_events::{Activity, Attention, Event, Show, ShowFormat, Voice};
use serde_json::{Map, Value};

use crate::output::{
    self, blank_line, emit, ended_with_blank, harness, note, problem, say, separate, state,
    wrote_line, wrote_partial, ScreenState, SHELL_USAGE,
};
use crate::style::{
    is_net, is_problem, ANSWER_COLOR, APPROVED_GLYPH, ASKS_COLOR, BOLD, BOLD_OFF, DENIED_GLYPH,
    DOT, HARNESS_COLOR, ITALIC, NOTED_COLOR, PROBLEM_COLOR, RESET, RULE, SECONDARY_COLOR,
    STOP_COLOR, THINKING_COLOR,
};
use crate::clean::{self, Cleaned, Mode};
use crate::{align, outln};

/// the names the prompt and the titles show
pub use crate::output::{hostname, microspace_name};
/// the gates' colours (readline-marked), for `ask`
pub use crate::style::marked;

/// a shown marker (`[U+202E]`) is in reverse video on a live terminal, so it
/// stands out of the text; reverse off leaves the row's own colour going on
pub(crate) const MARKER_ON: &str = "\x1b[7m";
pub(crate) const MARKER_OFF: &str = "\x1b[27m";

/// a cleaned string with its markers in their style (plain when no terminal
/// is drawn on)
fn styled(cleaned: &Cleaned) -> String {
    if output::live_terminal() {
        cleaned.styled(MARKER_ON, MARKER_OFF)
    } else {
        cleaned.text.clone()
    }
}

/// model text for a place that takes lines (newlines and tabs kept), where a
/// human reads it: invisible characters shown as markers
pub(crate) fn shown_block(text: &str) -> String {
    styled(&clean::block(text, Mode::Show))
}

/// model text for one line, invisible characters shown as markers
pub(crate) fn shown_line(text: &str) -> String {
    styled(&clean::line(text, Mode::Show))
}

/// model text for one line, invisible characters dropped (where a marker
/// would only clutter: progress)
fn dropped_line(text: &str) -> String {
    clean::line(text, Mode::Drop).text
}

/// the last thing drawn was a tool row: its failure note goes right under it
pub(crate) static TOOL_ROW_OPEN: AtomicBool = AtomicBool::new(false);

/// the last thing drawn is a tool row (a running call's live tail goes right
/// under it, `live`)
pub(crate) fn tool_row_open() -> bool {
    TOOL_ROW_OPEN.load(Ordering::SeqCst)
}

/// what only a replay shows (live, the human's line is the prompt's own
/// echo, and no escape's typed line is drawn), and the replay's notes: the
/// entries left out, the line under the replayed past, a switch's divider
pub mod replayed {
    use super::*;

    /// the human's message, as the prompt showed it: the prompt's own `> `,
    /// the later lines of a block indented under the first
    pub fn user(text: &str) {
        closes_tool_row();
        separate();
        outln!("{HARNESS_COLOR}>{RESET} {}", text.replace('\n', "\n  "));
        wrote_line();
    }

    /// a line the harness sent itself (its `origin`, e.g. `mail`), marked as
    /// the harness's in its own colour, not as the human's typing
    pub fn harness_line(origin: &str, text: &str) {
        closes_tool_row();
        separate();
        // a harness line with no words of its own (its notes, if any, follow) is the marker alone
        let sep = if text.is_empty() { "" } else { " " };
        outln!(
            "{HARNESS_COLOR}[{}]{RESET}{sep}{}",
            shown_line(origin),
            shown_block(text).replace('\n', "\n  ")
        );
        wrote_line();
    }

    /// a note the harness gave the agent with a message (`[resumed: ...]`,
    /// `[restart: ...]`), as a small harness row: right under the message's row
    /// (`under_row`), else set off as a row of its own
    pub fn context_note(note: &str, under_row: bool) {
        closes_tool_row();
        if !under_row {
            separate();
        }
        outln!("  {HARNESS_COLOR}{}{RESET}", shown_line(note));
        wrote_line();
    }

    /// a tool call's result, as the live `tool-result` draws it: a failure
    /// notes its first line under the tool row; a success adds nothing. The
    /// call is over: no output comes for it. A `show` is drawn as a card
    pub fn tool_result(call: &str, ok: bool, content: &str, show: Option<&Show>) {
        crate::live::closed(call);
        // the call is over: its label goes whether or not a card follows
        let label = CARD_LABELS.lock().expect("labels lock").remove(call);
        if !ok {
            failed(content);
        }
        if let Some(show) = show {
            show_card(label.as_deref().unwrap_or("Output"), show);
        }
    }

    /// the human's answer to an approval: ✓ Approved (or Approved for 5
    /// minutes), ✗ Denied, then any comment
    pub fn approval(answer: &str, approved: bool) {
        closes_tool_row();
        let (glyph, colour) = if approved {
            (APPROVED_GLYPH, STOP_COLOR)
        } else {
            (DENIED_GLYPH, PROBLEM_COLOR)
        };
        separate();
        outln!(
            "{colour}{glyph}{RESET} {}",
            decision_label(answer, approved)
        );
        wrote_line();
    }

    /// a `$`/`$$` run, as it was typed at the prompt, then its output and (as
    /// the live run notes it) a failing exit code
    pub fn shell(command: &str, output: &str, code: i64, shared: bool) {
        closes_tool_row();
        let sigil = if shared { "$$" } else { "$" };
        separate();
        outln!("{HARNESS_COLOR}>{RESET} {sigil}{command}");
        let output = shown_block(output);
        let output = output.as_str();
        emit(output);
        if !output.is_empty() && !output.ends_with('\n') {
            emit("\n");
        }
        if code != 0 {
            problem(&exit_code(code));
        }
        wrote_line();
    }

    /// a compaction: its heading in the harness voice, the summary as an answer
    pub fn compaction(summary: &str) {
        closes_tool_row();
        say(COMPACTION_HEADING);
        draw(Event::Answer {
            text: summary.to_string(),
        });
    }

    /// a notice as recorded: no severity is stated, so its text decides
    pub fn notice(text: &str, voice: Voice) {
        super::notice(text, voice, false, true, is_problem(text, None));
    }

    /// `history-done`'s note of the entries left out, above the tail
    pub fn omitted(omitted: u64) {
        closes_tool_row();
        separate();
        outln!("{SECONDARY_COLOR}{ITALIC}{}{RESET}", omitted_note(omitted));
        wrote_line();
    }

    /// the line under a replayed past, above the live session
    pub fn history_end() {
        rule("Earlier in this conversation");
    }

    /// `conversation-divider`: the conversation by its short ID (its slug, or
    /// its stamp's time), shown as the core sends it
    pub fn divider(id: &str, fresh: bool) {
        rule(&divider_label(id, fresh));
    }
}

/// the heading over a compaction's summary (FXMacroscope's words)
pub const COMPACTION_HEADING: &str = "Summary of the earlier conversation";

/// `N earlier entries not shown`
pub fn omitted_note(omitted: u64) -> String {
    format!(
        "{omitted} earlier {} not shown",
        if omitted == 1 { "entry" } else { "entries" }
    )
}

/// a divider's words: `Conversation tabs`, `Conversation 093512 (new)`
pub fn divider_label(id: &str, fresh: bool) -> String {
    format!("Conversation {id}{}", if fresh { " (new)" } else { "" })
}

/// an approval's words from the answer as sent (`y`, `5`, `n`, any of them
/// with `: comment`): `Approved`, `Approved for 5 minutes` or `Denied`, then
/// the comment
pub fn decision_label(answer: &str, approved: bool) -> String {
    let (head, comment) = answer.split_once(':').unwrap_or((answer, ""));
    let (head, comment) = (head.trim(), comment.trim());
    let label = if !approved {
        "Denied"
    } else if head == "5" {
        "Approved for 5 minutes"
    } else {
        "Approved"
    };
    if comment.is_empty() {
        label.to_string()
    } else {
        format!("{label}: {comment}")
    }
}

/// `exit code N`, as a run's end notes a failure
pub fn exit_code(code: impl std::fmt::Display) -> String {
    format!("exit code {code}")
}

/// the note under a failed tool call: `failed: ` and the result's first
/// non-blank line, or a bare `failed`
pub fn failure_note(text: &str) -> String {
    match text.lines().map(str::trim).find(|line| !line.is_empty()) {
        Some(line) => format!("failed: {line}"),
        None => "failed".to_string(),
    }
}

/// a tool call's failure, red: right under its row when that was the last
/// thing drawn, else on its own
fn failed(content: &str) {
    if !TOOL_ROW_OPEN.swap(false, Ordering::SeqCst) {
        separate();
    }
    problem(&format!("  {}", shown_line(&failure_note(content))));
    wrote_line();
}

fn closes_tool_row() {
    TOOL_ROW_OPEN.store(false, Ordering::SeqCst);
}

/// the cards' labels by call, kept from an `output-show` call's row to its result
static CARD_LABELS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// note an `output-show` call's label (`Output of <command>`, or the path), for
/// the card its result draws; any other tool is left alone
pub(crate) fn remember_call(call: &str, tool: &str, arguments: &Map<String, Value>) {
    if tool != "output-show" {
        return;
    }
    let text = |key: &str| arguments.get(key).and_then(Value::as_str);
    let label = match (text("command"), text("path")) {
        (Some(command), _) => format!("Output of {command}"),
        (None, Some(path)) => path.to_string(),
        (None, None) => return,
    };
    CARD_LABELS
        .lock()
        .expect("labels lock")
        .insert(call.to_string(), label);
}

/// a result's `show`, as a card under the call's row: its label between rules,
/// the text (markdown, or as written for `text`), a closing rule, a blank line
fn show_card(label: &str, show: &Show) {
    closes_tool_row();
    separate();
    outln!(
        "{SECONDARY_COLOR}{RULE} {}{RESET}",
        shown_line(label)
    );
    let text = show.text.trim_end_matches('\n');
    match show.format {
        ShowFormat::Markdown => outln!("{ANSWER_COLOR}{}{RESET}", answer_text(text)),
        _ => outln!("{}", shown_block(text)),
    }
    outln!("{SECONDARY_COLOR}{RULE}{RESET}");
    blank_line();
}

/// a grey rule with its label in the middle
fn rule(label: &str) {
    closes_tool_row();
    note(&format!("{RULE} {} {RULE}", shown_line(label)));
}

/// the tool row's label: an unsandboxed shell says so (the core banners both
/// shells `RUN SHELL`, the attention carries the difference); every other
/// name as sent
pub fn display_name(name: &str, attention: Attention) -> String {
    if attention == Attention::Stop && name.to_lowercase().replace(' ', "-") == "run-shell" {
        format!("{name} UNSANDBOXED")
    } else {
        name.to_string()
    }
}

/// a tool call's row: `NAME: ` and the arguments' first line, coloured by its
/// attention (plain the text colour, stop yellow, warn green), the later lines
/// grey and indented below
fn tool_row(name: &str, args: &str, attention: Attention) {
    separate();
    for line in tool_row_lines(name, args, attention) {
        outln!("{line}");
    }
    TOOL_ROW_OPEN.store(true, Ordering::SeqCst);
}

/// a tool row's lines, as drawn: the name and the arguments are model text,
/// cleaned, a shown marker in its style inside the row's colour
fn tool_row_lines(name: &str, args: &str, attention: Attention) -> Vec<String> {
    let colour = match attention {
        Attention::Plain => "",
        Attention::Stop => STOP_COLOR,
        Attention::Warn => NOTED_COLOR,
    };
    let args = shown_block(args);
    let (first, rest) = args.split_once('\n').unwrap_or((&args, ""));
    let gap = if first.is_empty() { "" } else { " " };
    let mut lines = vec![format!(
        "{colour}{BOLD}{}:{BOLD_OFF}{gap}{first}{RESET}",
        shown_line(&display_name(name, attention))
    )];
    lines.extend(
        rest.lines()
            .map(|line| format!("  {SECONDARY_COLOR}{line}{RESET}")),
    );
    lines
}

/// the notices that a file opened in a viewer or an editor (the core's words)
const OPENED_PREFIXES: [&str; 2] = ["Opened a viewer: ", "Opened an editor: "];

/// `text`, when it says a file opened in a viewer or an editor, with the path
/// made an OSC 8 `file://` link (the visible text unchanged); the path is
/// the microspace's own, so a relative one is read from `root`. Any other
/// text comes back as it was
pub fn with_file_link(text: &str, root: &std::path::Path) -> String {
    let Some(prefix) = OPENED_PREFIXES.iter().find(|p| text.starts_with(**p)) else {
        return text.to_string();
    };
    let path = &text[prefix.len()..];
    if path.is_empty() || path.contains('\n') {
        return text.to_string();
    }
    let absolute = root.join(path); // an absolute path replaces the root
    let url = crate::osc::file_url(&absolute.to_string_lossy());
    format!("{prefix}{}", crate::osc::hyperlink(&url, path))
}

/// a notice's text as it is drawn: cleaned, its invisible characters shown;
/// a file-opened path is a link where a terminal is drawn on (not captured,
/// not piped, not `-c`'s stderr), but only when the text needed no cleaning:
/// a path that did is drawn cleaned, with no link
fn linked(text: &str) -> String {
    let cleaned = clean::block(text, Mode::Show);
    if cleaned.text != text {
        return styled(&cleaned);
    }
    match crate::settings::settings() {
        Some(settings) if output::live_terminal() => with_file_link(text, &settings.microspace),
        _ => text.to_string(),
    }
}

/// a notice: separated and blanked as the core asks, in its voice, red when
/// it is a problem; a `net:` report is a quiet grey line instead (FXMacroscope's
/// `NetNotice`)
fn notice(text: &str, voice: Voice, blank_after: bool, separated: bool, is_problem: bool) {
    closes_tool_row();
    if separated {
        separate();
    }
    let text = &linked(text);
    match voice {
        _ if is_problem => problem(text),
        _ if is_net(text) => outln!("{SECONDARY_COLOR}{text}{RESET}"),
        Voice::Harness => harness(text),
        Voice::Plain => outln!("{text}"),
    }
    if blank_after {
        emit("\n");
        ended_with_blank();
    } else if separated {
        wrote_line();
    }
}

/// the turn's token use so far, from its `usage` events (one per model request)
static TURN: Mutex<Option<TurnUsage>> = Mutex::new(None);

/// a turn's token cost and speed, added up from its `usage` events; every
/// count is optional, as on the wire (FXMacroscope's `TurnUsage`)
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TurnUsage {
    pub requests: u64,
    pub input: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_created: Option<i64>,
    pub cached: Option<i64>,
    pub output: Option<i64>,
    /// the first request's time to first token
    pub first_token_ms: Option<i64>,
    /// output tokens and streaming time (latency less the wait for the first
    /// token) over the requests that reported all three, for the rate
    pub streamed_tokens: i64,
    pub streaming_ms: i64,
}

impl TurnUsage {
    /// this turn with one more request's usage in it
    pub fn add(&mut self, event: &Event) {
        let Event::Usage {
            input,
            cache_read,
            cache_created,
            cached,
            output,
            latency_ms,
            ttft_ms,
            ..
        } = event
        else {
            return;
        };
        let sum = |a: Option<i64>, b: Option<i64>| {
            if a.is_none() && b.is_none() {
                None
            } else {
                Some(a.unwrap_or(0) + b.unwrap_or(0))
            }
        };
        if self.requests == 0 {
            self.first_token_ms = *ttft_ms;
        }
        self.requests += 1;
        self.input = sum(self.input, *input);
        self.cache_read = sum(self.cache_read, *cache_read);
        self.cache_created = sum(self.cache_created, *cache_created);
        self.cached = sum(self.cached, *cached);
        self.output = sum(self.output, *output);
        if let (Some(out), Some(latency), Some(ttft)) = (output, latency_ms, ttft_ms) {
            if latency > ttft {
                self.streamed_tokens += out;
                self.streaming_ms += latency - ttft;
            }
        }
    }

    /// the line under a turn, from whatever is present, ending with when it
    /// ended: `3 requests · 12k in (40 cached) · 789 out · 42 tok/s · first
    /// token 0.4 s · 2026-11-09 17:15:42+11:00`
    pub fn summary(&self, ended: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.requests > 1 {
            parts.push(format!("{} requests", self.requests));
        }
        if let Some(input) = self.input {
            let mut cache = Vec::new();
            if let Some(hits) = self.cache_read.or(self.cached).filter(|n| *n > 0) {
                cache.push(format!("{} cached", count(hits)));
            }
            if let Some(writes) = self.cache_created.filter(|n| *n > 0) {
                cache.push(format!("{} written", count(writes)));
            }
            let cache = if cache.is_empty() {
                String::new()
            } else {
                format!(" ({})", cache.join(", "))
            };
            parts.push(format!("{} in{cache}", count(input)));
        }
        if let Some(output) = self.output {
            parts.push(format!("{} out", count(output)));
        }
        if self.streaming_ms > 0 {
            parts.push(format!(
                "{:.0} tok/s",
                self.streamed_tokens as f64 * 1000.0 / self.streaming_ms as f64
            ));
        }
        if let Some(ms) = self.first_token_ms {
            parts.push(format!("first token {:.1} s", ms as f64 / 1000.0));
        }
        if !ended.is_empty() {
            parts.push(ended.to_string());
        }
        parts.join(DOT)
    }
}

/// a token count, short: `789`, `1.3k`, `12k`, `1.2M` (as the Mac app rounds them)
pub fn count(n: i64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 9_950 {
        let tenths = (n + 50) / 100;
        format!("{}.{}k", tenths / 10, tenths % 10)
    } else if n < 999_500 {
        format!("{}k", (n + 500) / 1_000)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// a date-time as the stats line shows it: to the second, with the offset in
/// force then (`2026-11-09 17:15:42+11:00`, never `Z`)
pub fn stamp(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    offset_seconds: i64,
) -> String {
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let offset = offset_seconds.abs() / 60;
    format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}{sign}{:02}:{:02}",
        offset / 60,
        offset % 60
    )
}

/// now, in this Mac's own time zone, as `stamp` writes it
pub fn now_stamp() -> String {
    // SAFETY: time and localtime_r with a zeroed tm filled in by localtime_r
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return String::new();
        }
        stamp(
            i64::from(tm.tm_year) + 1900,
            i64::from(tm.tm_mon) + 1,
            i64::from(tm.tm_mday),
            i64::from(tm.tm_hour),
            i64::from(tm.tm_min),
            i64::from(tm.tm_sec),
            tm.tm_gmtoff,
        )
    }
}

/// the turn is over (the next prompt): its stats line, grey, when it made any
/// model request, and right under it the account's usage limits, when known
pub fn turn_ended() {
    let Some(usage) = TURN.lock().expect("turn lock").take() else {
        return;
    };
    closes_tool_row();
    note(&usage.summary(&now_stamp()));
    for line in crate::limits::lines() {
        outln!("{line}");
        wrote_line();
    }
}

/// the tab title, for the gates and the escapes
pub fn set_title(activity: Activity) {
    output::set_title(activity);
}

/// a desktop notification, for the gates
pub fn notify(body: &str) {
    output::notify(body);
}

/// an approval the core declined without asking (a one-shot run, no terminal)
pub fn approval_declined(command: &str) {
    closes_tool_row();
    separate();
    outln!(
        "{}[approval declined --- no terminal to ask on: {}]{}",
        marked::RED,
        shown_block(command),
        marked::RESET
    );
    wrote_line();
}

/// `show` at the approval gate: the full call it is asking about
pub fn full_call(detail: &str) {
    separate();
    outln!(
        "{}--- full call the gate is asking about ---{}",
        marked::YELLOW,
        marked::RESET
    );
    outln!("{}", shown_block(detail));
    wrote_line();
}

/// the reason a gate with choices asks (the gate's `detail`), shown before the choices
pub fn gate_reason(detail: &str) {
    separate();
    outln!("{}", shown_block(detail));
    wrote_line();
}

/// a bare `$`: the escapes' usage note
pub fn shell_usage() {
    harness(SHELL_USAGE);
    wrote_line();
}

/// zsh itself would not start
pub fn shell_failed(error: &std::io::Error) {
    problem(&format!("[could not run zsh: {error}]"));
}

/// a note about where a `$`/`$$` line runs, before it does
pub fn shell_note(text: &str) {
    harness(text);
}

/// a `$` run's end: its exit code when it failed, then the line is closed
pub fn shell_ended(code: i32) {
    if code != 0 {
        problem(&exit_code(code));
    }
    wrote_line();
}

/// a `$$` run's output, echoed as it arrives: raw, as the terminal shows it
pub fn raw(text: &str) {
    emit(text);
}

/// the ask-human gate's banner, above the reply's lines: `MICA asks`, then how
/// to answer
pub fn reply_banner() {
    closes_tool_row();
    separate();
    outln!("{ASKS_COLOR}MICA asks{RESET} {SECONDARY_COLOR}(your reply becomes the tool result; end with a line containing only 'EOF'){RESET}");
    wrote_line();
}

/// an answer's (or a question's) text as drawn: its inline markdown first
/// (`markdown`; its links are OSC 8 only on a live terminal, as a notice's
/// file link is), then its tables aligned on what shows (`align`)
fn answer_text(text: &str) -> String {
    // an escape sequence in an answer could set the terminal's title or forge a
    // link, and a bidi override could reorder it; the styles the markdown
    // subset adds come after this
    let text = clean::block(text, Mode::Drop).text;
    align::align_markdown_tables(&crate::markdown::inline(&text, output::live_terminal()))
}

/// an answer, in the answer colour, then a blank line
fn answer_block(text: &str) {
    closes_tool_row();
    separate();
    outln!("{ANSWER_COLOR}{}{RESET}", answer_text(text));
    blank_line();
}

/// the ask-human gate's question, drawn like an answer: it is markdown too
/// (nothing is drawn for an empty one)
pub fn question(text: &str) {
    if !text.trim().is_empty() {
        answer_block(text);
    }
}

/// draw one event (`route` hands over every event but the replay's own)
pub(crate) fn draw(event: Event) {
    match event {
        Event::Answer { text } => answer_block(&text),
        Event::Notice {
            text,
            voice,
            blank_after,
            separate: separated,
            severity,
            ..
        } => {
            let is_problem = is_problem(&text, Some(severity));
            notice(&text, voice, blank_after, separated, is_problem)
        }
        Event::ThinkingDot => {
            closes_tool_row();
            if state() != ScreenState::Partial {
                separate();
            }
            emit(&format!("{THINKING_COLOR}.{RESET}"));
            wrote_partial();
        }
        Event::ToolBanner {
            name,
            args,
            attention,
            call,
            tool,
            arguments,
            ..
        } => {
            if let Some(Value::Object(arguments)) = &arguments {
                remember_call(&call, &tool, arguments);
            }
            tool_row(&name, &args, attention);
            crate::live::opened(&call);
        }
        // a running call's output: its live tail, under the row (`live`)
        Event::ToolOutput {
            call,
            stream,
            text,
            dropped,
            tail,
        } => crate::live::output(&call, stream, &text, dropped.unwrap_or(0), tail),
        // the one-line summary of a call's result: the live tail gives way,
        // then a failure is noted under its row, a success adds nothing (the
        // row stands for the call)
        Event::ToolResult {
            ok,
            summary,
            call,
            show,
            ..
        } => replayed::tool_result(&call, ok, &summary, show.as_ref()),
        Event::Progress { text } => {
            closes_tool_row();
            separate();
            emit(&format!("{HARNESS_COLOR}{}", dropped_line(&text)));
            wrote_partial();
        }
        Event::ProgressDone { text, blank_after } => {
            if state() != ScreenState::Partial {
                separate();
            }
            harness(&dropped_line(&text));
            if blank_after {
                emit("\n");
                ended_with_blank();
            } else {
                wrote_line();
            }
        }
        Event::Usage { .. } => TURN
            .lock()
            .expect("turn lock")
            .get_or_insert_with(TurnUsage::default)
            .add(&event),
        Event::Title { activity, .. } => output::set_title(activity),
        Event::BlankLine => blank_line(),
        // the short ID, as the terminal shows it (the stamp is for a client
        // that saves the conversation to reopen it)
        Event::ConversationChanged { id, .. } => output::set_conversation_id(&id),
        // drawn by nothing now: the next prompt's {CONVO-CWD} shows it
        Event::CwdChanged { cwd, .. } => output::set_cwd(&cwd),
        Event::ProviderChanged {
            name, usage_limits, ..
        } => {
            output::set_provider(&name);
            crate::limits::set_reports(usage_limits);
        }
        // a usage limit began, changed or lifted: one notice per change, red while it holds
        Event::Limit { limit } => {
            let limited = limit.is_some();
            if let Some(text) = crate::limits::observe_limit(limit) {
                notice(&text, Voice::Harness, false, true, limited);
            }
        }
        Event::ApprovalDeclined { command } => approval_declined(&command),
        // an entry just filed: the human's own line is the prompt's echo already, so only
        // its harness notes draw (a resumed turn's `[resumed: ...]`), and the row of a line
        // the harness sent itself
        Event::Entry { entry } => crate::replay::live_entry(&entry),
        // nothing else draws: `activity-event` (this UI keeps no activity feed), the
        // replay's own lines never get here (`route` hands them to `replay`), `history-begin` only opens a replay,
        // the deltas are optional (the whole `answer` follows), and a type this
        // build doesn't draw is skipped
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::CODE_COLOR;
    use microprotocol::ui_events::Severity;
    use microscope_testkit::serial;

    const RED: &str = "\x01\x1b[91m\x02";
    const RED_RESET: &str = "\x01\x1b[0m\x02";

    /// a fresh screen; what `f` drew
    fn drawn(event: &Event) -> String {
        drawn_all(std::slice::from_ref(event))
    }

    fn drawn_all(events: &[Event]) -> String {
        let _g = serial();
        output::reset();
        closes_tool_row();
        output::capture(|| events.iter().for_each(|e| draw(e.clone()))).1
    }

    fn notice(text: &str, voice: Voice, blank_after: bool, separate: bool) -> Event {
        Event::Notice {
            text: text.into(),
            voice,
            blank_after,
            separate,
            severity: Default::default(),
            net: None,
        }
    }

    fn banner(name: &str, args: &str, attention: Attention) -> Event {
        Event::ToolBanner {
            name: name.into(),
            args: args.into(),
            attention,
            tool: String::new(),
            arguments: None,
            source: None,
            sandboxed: None,
            call: String::new(),
        }
    }

    /// drawn captured, an answer's links are plain: `text (url)` and the URL as is
    #[test]
    fn an_answers_markdown_is_drawn_inside_the_answer_colour() {
        let out = drawn(&Event::Answer {
            text: "# Hi\nsee **this**, `that` and [there](https://a.b) or https://c.d.".into(),
        });
        assert_eq!(
            out,
            format!(
                "{ANSWER_COLOR}{BOLD}Hi{BOLD_OFF}{ANSWER_COLOR}\nsee {BOLD}this{BOLD_OFF}{ANSWER_COLOR}, {CODE_COLOR}that{ANSWER_COLOR} and there (https://a.b) or https://c.d.{RESET}\n\n"
            )
        );
        assert!(!out.contains("\x1b]8"), "{out:?}");
    }

    #[test]
    fn control_characters_in_an_answer_are_stripped_but_newlines_and_tabs_stay() {
        let out = drawn(&Event::Answer {
            text: "a\x1b]0;pwned\x07b\tc\r\nd\u{9b}31me \x1b]8;;http://evil\x1b\\x".into(),
        });
        assert_eq!(
            out,
            format!("{ANSWER_COLOR}ab\tc\nd31me x{RESET}\n\n")
        );
    }

    /// the bidi controls and zero-width characters of an answer are dropped,
    /// but the joiners stay
    #[test]
    fn invisible_characters_in_an_answer_are_dropped_but_the_joiners_stay() {
        let out = drawn(&Event::Answer {
            text: "a\u{202e}b\u{200b}c\u{200d}d\u{e0041}".into(),
        });
        assert_eq!(out, format!("{ANSWER_COLOR}abc\u{200d}d{RESET}\n\n"));
    }

    #[test]
    fn control_characters_in_a_question_are_stripped_too() {
        let (_, out) = {
            let _g = serial();
            output::reset();
            closes_tool_row();
            output::capture(|| question("is \x1b[2Jthis\x07 ok?"))
        };
        assert_eq!(out, format!("{ANSWER_COLOR}is this ok?{RESET}\n\n"));
    }

    /// what a human reads to decide (a tool row, a failure, a declined
    /// approval, the full call, a gate's reason, a notice, a replayed harness
    /// line, note and shell output) shows an invisible character as its marker
    /// and keeps no control character; the progress lines drop it
    #[test]
    fn what_a_human_reads_shows_invisible_characters_as_markers() {
        let bidi = "rm \x1b[2Jfile\u{202e}txt.sh\x07";
        let shown = "rm file[U+202E]txt.sh";
        let out = drawn(&banner("RUN \u{200b}SHELL", bidi, Attention::Stop));
        assert!(out.contains(&format!("RUN [U+200B]SHELL:{BOLD_OFF} {shown}")), "{out:?}");
        let out = drawn(&banner("X", &format!("one\n{bidi}"), Attention::Plain));
        assert!(out.contains(&format!("  {SECONDARY_COLOR}{shown}{RESET}")), "{out:?}");
        let result = Event::ToolResult {
            ok: false,
            summary: bidi.into(),
            call: String::new(),
            output: String::new(),
            output_bytes: None,
            show: None,
            tool: String::new(),
        };
        let out = drawn(&result);
        assert!(out.contains(&format!("failed: {shown}")), "{out:?}");
        let out = drawn(&Event::ApprovalDeclined {
            command: bidi.into(),
        });
        assert!(out.contains(&format!("no terminal to ask on: {shown}]")), "{out:?}");
        let out = output::capture(|| full_call(bidi)).1;
        assert!(out.contains(&format!("{shown}\n")), "{out:?}");
        let out = output::capture(|| gate_reason(bidi)).1;
        assert!(out.contains(&format!("{shown}\n")), "{out:?}");
        let out = drawn(&notice(bidi, Voice::Plain, false, true));
        assert_eq!(out, format!("{shown}\n"));
        let out = output::capture(|| replayed::harness_line(bidi, bidi)).1;
        assert!(out.contains(&format!("[{shown}]{RESET} {shown}")), "{out:?}");
        let out = output::capture(|| replayed::context_note(bidi, true)).1;
        assert!(out.contains(shown), "{out:?}");
        let out = output::capture(|| replayed::shell("ls", bidi, 0, false)).1;
        assert!(out.contains(&format!("{shown}\n")), "{out:?}");
        let out = drawn(&Event::ProgressDone {
            text: bidi.into(),
            blank_after: false,
        });
        assert!(out.contains("rm filetxt.sh"), "{out:?}");
    }

    /// on a live terminal a marker is in reverse video, and reverse off
    /// leaves the row's colour going on after it; not live, it is plain
    #[test]
    fn a_marker_in_a_stop_row_keeps_the_rows_colour_on_a_live_terminal() {
        let _g = serial();
        let plain = tool_row_lines("RUN SHELL", "a\u{202e}b", Attention::Stop);
        let live = crate::osc::test_sink::collect(|| {
            assert!(output::live_terminal());
            let lines = tool_row_lines("RUN SHELL", "a\u{202e}b", Attention::Stop);
            assert_eq!(
                lines,
                [format!(
                    "{STOP_COLOR}{BOLD}RUN SHELL UNSANDBOXED:{BOLD_OFF} a{MARKER_ON}[U+202E]{MARKER_OFF}b{RESET}"
                )]
            );
        });
        assert_eq!(live, "");
        assert_eq!(
            plain,
            [format!("{STOP_COLOR}{BOLD}RUN SHELL UNSANDBOXED:{BOLD_OFF} a[U+202E]b{RESET}")]
        );
    }

    /// a notice's file path that needed cleaning is drawn cleaned, with no link
    #[test]
    fn a_notice_path_that_needed_cleaning_has_no_link() {
        let _g = serial();
        let text = "Opened a viewer: a\u{202e}b\x1b[2J.md";
        let drawn_live = crate::osc::test_sink::collect(|| {
            assert_eq!(linked(text), format!("Opened a viewer: a{MARKER_ON}[U+202E]{MARKER_OFF}b.md"));
        });
        assert_eq!(drawn_live, "");
    }

    #[test]
    fn an_answers_table_with_links_and_bold_stays_aligned() {
        let out = drawn(&Event::Answer {
            text: "| a | b |\n|---|---|\n| **x** | [y](https://a.b) |".into(),
        });
        let rows: Vec<&str> = out.lines().filter(|l| l.contains('|')).collect();
        assert_eq!(rows.len(), 3, "{out:?}");
        // the visible width of every row is the same
        let widths: Vec<usize> = rows
            .iter()
            .map(|r| crate::align::visible_width(r))
            .collect();
        assert!(
            widths.windows(2).all(|w| w[0] == w[1]),
            "{widths:?} {out:?}"
        );
    }

    #[test]
    fn a_question_is_drawn_like_an_answer_and_an_empty_one_not_at_all() {
        let (_, out) = {
            let _g = serial();
            output::reset();
            closes_tool_row();
            output::capture(|| question("which `file`?"))
        };
        assert_eq!(
            out,
            format!("{ANSWER_COLOR}which {CODE_COLOR}file{ANSWER_COLOR}?{RESET}\n\n")
        );
        let (_, out) = {
            let _g = serial();
            output::reset();
            closes_tool_row();
            output::capture(|| question("  \n"))
        };
        assert_eq!(out, "");
    }

    #[test]
    fn progress_opens_a_partial_harness_line() {
        let out = drawn(&Event::Progress {
            text: "Compacting... ".into(),
        });
        assert_eq!(out, format!("{HARNESS_COLOR}Compacting... "));
        // progress-done completes the same line: no separator, the text appended
        let out = drawn_all(&[
            Event::Progress {
                text: "Compacting... ".into(),
            },
            Event::ProgressDone {
                text: "done.".into(),
                blank_after: false,
            },
        ]);
        assert_eq!(
            out,
            format!("{HARNESS_COLOR}Compacting... {HARNESS_COLOR}done.{RESET}\n")
        );
    }

    #[test]
    fn progress_done_from_a_fresh_screen_separates_and_blanks() {
        let out = drawn(&Event::ProgressDone {
            text: "done.".into(),
            blank_after: true,
        });
        assert_eq!(out, format!("{HARNESS_COLOR}done.{RESET}\n\n"));
    }

    /// FXMacroscope's tool row: the name and a colon, bold, then the
    /// headline; plain wears the text colour, stop yellow, warn green
    #[test]
    fn tool_rows_take_their_colour_from_the_attention() {
        assert_eq!(
            drawn(&banner("READ FILE", "a.txt", Attention::Plain)),
            format!("{BOLD}READ FILE:{BOLD_OFF} a.txt{RESET}\n")
        );
        assert_eq!(
            drawn(&banner("RUN SAFE SCRIPT", "git-commit", Attention::Warn)),
            format!("{NOTED_COLOR}{BOLD}RUN SAFE SCRIPT:{BOLD_OFF} git-commit{RESET}\n")
        );
        assert_eq!(
            drawn(&banner("LIST", "", Attention::Plain)),
            format!("{BOLD}LIST:{BOLD_OFF}{RESET}\n")
        );
    }

    /// the core banners both shells `RUN SHELL`: the stop one says it is the
    /// unsandboxed tool, and a name that says so already is not doubled
    #[test]
    fn an_unsandboxed_shell_row_says_so() {
        assert_eq!(
            drawn(&banner("RUN SHELL", "cargo test", Attention::Stop)),
            format!("{STOP_COLOR}{BOLD}RUN SHELL UNSANDBOXED:{BOLD_OFF} cargo test{RESET}\n")
        );
        assert_eq!(
            display_name("RUN SHELL UNSANDBOXED", Attention::Stop),
            "RUN SHELL UNSANDBOXED"
        );
        assert_eq!(display_name("RUN SHELL", Attention::Plain), "RUN SHELL");
        assert_eq!(display_name("WRITE FILE", Attention::Stop), "WRITE FILE");
    }

    #[test]
    fn a_multi_line_row_shows_the_first_line_then_the_rest_grey_below() {
        let out = drawn(&banner(
            "WRITE FILE",
            "note.txt\nfirst line\nsecond",
            Attention::Plain,
        ));
        assert_eq!(
            out,
            format!("{BOLD}WRITE FILE:{BOLD_OFF} note.txt{RESET}\n  {SECONDARY_COLOR}first line{RESET}\n  {SECONDARY_COLOR}second{RESET}\n")
        );
    }

    /// a live result's `show` is a card under the call's row, labelled from the
    /// banner's arguments
    #[test]
    fn a_live_shown_result_draws_a_card() {
        let mut row = banner("OUTPUT SHOW", "ls", Attention::Plain);
        if let Event::ToolBanner {
            tool,
            arguments,
            call,
            ..
        } = &mut row
        {
            *tool = "output-show".into();
            *arguments = Some(serde_json::json!({"command": "ls"}));
            *call = "c9".into();
        }
        let result = Event::ToolResult {
            tool: "output-show".into(),
            ok: true,
            summary: "exit code 0".into(),
            call: "c9".into(),
            output: String::new(),
            output_bytes: None,
            show: Some(Show {
                format: ShowFormat::Text,
                text: "a\nb\n".into(),
                base: None,
            }),
        };
        let out = drawn_all(&[row, result]);
        assert!(
            out.ends_with(&format!(
                "{SECONDARY_COLOR}{RULE} Output of ls{RESET}\na\nb\n{SECONDARY_COLOR}{RULE}{RESET}\n\n"
            )),
            "{out:?}"
        );
    }

    /// a failed call's note goes right under its row; a success adds nothing;
    /// a failure with something else drawn in between stands on its own
    #[test]
    fn a_failed_tool_result_is_noted_under_its_row() {
        let failed = |summary: &str| Event::ToolResult {
            tool: "run-shell".into(),
            ok: false,
            summary: summary.into(),
            call: String::new(),
            output: String::new(),
            output_bytes: None,
            show: None,
        };
        let ok = Event::ToolResult {
            tool: "run-shell".into(),
            ok: true,
            summary: "fine".into(),
            call: String::new(),
            output: String::new(),
            output_bytes: None,
            show: None,
        };
        let row = format!("{BOLD}RUN SHELL:{BOLD_OFF} false{RESET}\n");
        assert_eq!(
            drawn_all(&[banner("RUN SHELL", "false", Attention::Plain), ok]),
            row
        );
        assert_eq!(
            drawn_all(&[
                banner("RUN SHELL", "false", Attention::Plain),
                failed("\n exit code 1 \nmore")
            ]),
            format!("{row}{PROBLEM_COLOR}  failed: exit code 1{RESET}\n")
        );
        assert_eq!(
            drawn_all(&[
                banner("RUN SHELL", "false", Attention::Plain),
                notice("[x]", Voice::Plain, false, true),
                failed("")
            ]),
            format!("{row}\n[x]\n\n{PROBLEM_COLOR}  failed{RESET}\n")
        );
    }

    #[test]
    fn approval_declined_draws_the_no_terminal_note() {
        let out = drawn(&Event::ApprovalDeclined {
            command: "brew upgrade".into(),
        });
        assert_eq!(
            out,
            format!(
                "{RED}[approval declined --- no terminal to ask on: brew upgrade]{RED_RESET}\n"
            )
        );
    }

    #[test]
    fn a_runs_end_notes_only_a_non_zero_exit() {
        let _g = serial();
        output::reset();
        let out = output::capture(|| {
            shell_ended(4);
            shell_ended(0);
        })
        .1;
        assert_eq!(out, format!("{PROBLEM_COLOR}exit code 4{RESET}\n"));
    }

    #[test]
    fn a_notice_separates_blanks_and_voices_as_asked() {
        let out = drawn(&notice("careful", Voice::Harness, false, true));
        assert_eq!(out, format!("{HARNESS_COLOR}careful{RESET}\n"));
        let out = drawn(&notice("plain text", Voice::Plain, true, false));
        assert_eq!(out, "plain text\n\n");
        let out = drawn(&notice("kept partial", Voice::Plain, false, false));
        assert_eq!(out, "kept partial\n");
    }

    /// a file-opened notice's path is an OSC 8 link, its visible text as it was
    #[test]
    fn an_opened_file_notice_links_its_path() {
        let root = std::path::Path::new("/Users/example/my space");
        let url = "file:///Users/example/my%20space/docs/a%20b.md";
        assert_eq!(
            with_file_link("Opened a viewer: docs/a b.md", root),
            format!("Opened a viewer: \x1b]8;;{url}\x1b\\docs/a b.md\x1b]8;;\x1b\\")
        );
        assert_eq!(
            with_file_link("Opened an editor: /tmp/n.md", root),
            "Opened an editor: \x1b]8;;file:///tmp/n.md\x1b\\/tmp/n.md\x1b]8;;\x1b\\"
        );
        for plain in [
            "Opened a viewer: ",
            "Opened a viewer: a\nb",
            "Resumed 5 entries",
            "net: allowed",
        ] {
            assert_eq!(with_file_link(plain, root), plain);
        }
    }

    /// captured output (as every other test's) carries no escape codes
    #[test]
    fn a_captured_notice_has_no_link() {
        let notice = Event::Notice {
            text: "Opened a viewer: a.md".into(),
            voice: Voice::Harness,
            blank_after: false,
            separate: true,
            severity: Default::default(),
            net: None,
        };
        assert_eq!(
            drawn(&notice),
            format!("{HARNESS_COLOR}Opened a viewer: a.md{RESET}\n")
        );
    }

    /// a `net:` report is a quiet grey line; a denial (by severity) stays red
    #[test]
    fn a_net_notice_is_grey_unless_a_problem() {
        let with = |text: &str, severity| Event::Notice {
            text: text.into(),
            voice: Voice::Harness,
            blank_after: false,
            separate: true,
            severity,
            net: None,
        };
        assert_eq!(
            drawn(&with("net: allowed example.com:443", Severity::Info)),
            format!("{SECONDARY_COLOR}net: allowed example.com:443{RESET}\n")
        );
        assert_eq!(
            drawn(&with(
                "net: DENIED example.com:443 --- why",
                Severity::Warning
            )),
            format!("{PROBLEM_COLOR}net: DENIED example.com:443 --- why{RESET}\n")
        );
    }

    /// a warning or an error is red, in either voice; live, the stated
    /// severity decides, never the text
    #[test]
    fn a_problem_notice_is_red() {
        let with = |text: &str, voice, severity| Event::Notice {
            text: text.into(),
            voice,
            blank_after: false,
            separate: true,
            severity,
            net: None,
        };
        assert_eq!(
            drawn(&with("careful", Voice::Harness, Severity::Warning)),
            format!("{PROBLEM_COLOR}careful{RESET}\n")
        );
        assert_eq!(
            drawn(&with("broke", Voice::Plain, Severity::Error)),
            format!("{PROBLEM_COLOR}broke{RESET}\n")
        );
        assert_eq!(
            drawn(&with("[ERROR: gone]", Voice::Harness, Severity::Info)),
            format!("{HARNESS_COLOR}[ERROR: gone]{RESET}\n")
        );
    }

    #[test]
    fn the_gate_blocks_draw_on_their_own_lines() {
        let _g = serial();
        output::reset();
        let out = output::capture(|| full_call("brew upgrade --verbose")).1;
        assert_eq!(
            out,
            format!(
                "{}--- full call the gate is asking about ---{}\nbrew upgrade --verbose\n",
                marked::YELLOW,
                marked::RESET
            )
        );
        output::reset();
        let out = output::capture(reply_banner).1;
        assert_eq!(
            out,
            format!("{ASKS_COLOR}MICA asks{RESET} {SECONDARY_COLOR}(your reply becomes the tool result; end with a line containing only 'EOF'){RESET}\n")
        );
    }

    #[test]
    fn an_unknown_line_is_skipped_never_fatal() {
        assert_eq!(drawn(&Event::Unknown), "");
    }

    /// microscope never offers `restart-requested`, so the core re-executes
    /// itself instead and never sends it; were one to arrive, nothing draws
    #[test]
    fn a_restart_requested_is_skipped() {
        assert_eq!(
            drawn(&Event::RestartRequested {
                reason: Some("new release".into()),
                mid_turn: false,
            }),
            ""
        );
    }

    fn usage(input: i64, output: i64, latency: i64, ttft: i64) -> Event {
        Event::Usage {
            input: Some(input),
            cache_read: Some(40),
            cache_created: None,
            cached: None,
            output: Some(output),
            reasoning: None,
            latency_ms: Some(latency),
            ttft_ms: Some(ttft),
        }
    }

    /// FXMacroscope's stats line: requests, in (cached), out, rate, first
    /// token, then when the turn ended
    #[test]
    fn the_stats_line_sums_the_turns_requests() {
        let mut turn = TurnUsage::default();
        turn.add(&usage(12_000, 400, 10_400, 400));
        turn.add(&usage(300, 389, 9_000, 100));
        assert_eq!(turn.summary("2026-11-09 17:15:42+11:00"), "2 requests · 12k in (80 cached) · 789 out · 42 tok/s · first token 0.4 s · 2026-11-09 17:15:42+11:00");
        let mut one = TurnUsage::default();
        one.add(&Event::Usage {
            input: Some(5),
            cache_read: None,
            cache_created: Some(7),
            cached: None,
            output: None,
            reasoning: None,
            latency_ms: None,
            ttft_ms: None,
        });
        assert_eq!(one.summary(""), "5 in (7 written)");
        assert_eq!(
            (count(999), count(1_250), count(2_500_000)),
            ("999".into(), "1.3k".into(), "2.5M".into())
        );
    }

    #[test]
    fn the_stats_line_stamps_with_the_offset() {
        assert_eq!(
            stamp(2026, 11, 9, 17, 15, 42, 11 * 3600),
            "2026-11-09 17:15:42+11:00"
        );
        assert_eq!(
            stamp(2026, 6, 1, 8, 5, 0, -(9 * 3600 + 30 * 60)),
            "2026-06-01 08:05:00-09:30"
        );
        assert!(
            regex::Regex::new(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d[+-]\d\d:\d\d$")
                .unwrap()
                .is_match(&now_stamp())
        );
    }

    /// the line draws grey at the turn's end, once, and only after a request
    #[test]
    fn the_stats_line_draws_once_at_the_turns_end() {
        let _g = serial();
        output::reset();
        *TURN.lock().unwrap() = None;
        let out = output::capture(|| {
            turn_ended(); // no request: nothing
            draw(usage(10, 2, 0, 0));
            turn_ended();
            turn_ended();
        })
        .1;
        assert!(
            out.starts_with(&format!(
                "{SECONDARY_COLOR}10 in (40 cached) · 2 out · first token 0.0 s · 20"
            )),
            "{out:?}"
        );
        assert_eq!(out.matches(" in ").count(), 1, "{out:?}");
    }

    #[test]
    fn the_words_are_fxmacroscopes() {
        assert_eq!(decision_label("y", true), "Approved");
        assert_eq!(decision_label("5", true), "Approved for 5 minutes");
        assert_eq!(decision_label("n: not now", false), "Denied: not now");
        assert_eq!(decision_label("y : go ahead", true), "Approved: go ahead");
        assert_eq!(divider_label("tabs", false), "Conversation tabs");
        assert_eq!(divider_label("093512", true), "Conversation 093512 (new)");
        assert_eq!(
            (omitted_note(1), omitted_note(14)),
            (
                "1 earlier entry not shown".into(),
                "14 earlier entries not shown".into()
            )
        );
        assert_eq!(failure_note("  \n"), "failed");
    }
}
