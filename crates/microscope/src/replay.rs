//! Protocol 2's replay of the conversation record: the `history{entry}` lines
//! at session start, the `history-done{omitted}` that ends them, and the
//! `conversation-divider` of a mid-session switch (fx-microharness's
//! docs/protocol.md, and fx-microprotocol's docs/segment-format.md). MICA has
//! already chosen the segment, the entries and the cuts; this side draws what arrives, with the
//! live screen's own banners, answers and notices, and `render`'s `replayed`
//! drawing for what only a replay shows.
//!
//! The entries are held until `history-done`, so its "earlier entries not
//! shown" note draws above the tail it belongs to, and FXMacroscope's
//! "Earlier in this conversation" rule below it; any other line flushes them
//! first (`route`'s `event_line`), so a replay the core never ends still draws.

use std::sync::Mutex;

use microprotocol::context;
use microprotocol::entry::{Body, Entry};
use microprotocol::ui_events::{Attention, Event, Voice};
use serde_json::{Map, Value};

use crate::render::{self, replayed};

/// the arguments a tool call's banner leads with, in order of preference
const HEADLINE_ARGUMENTS: [&str; 4] = ["command", "path", "url", "query"];

/// a held entry: its body, the `origin` of a line the harness sent itself, and the
/// `context` (the harness's lines about the turn) of a `user` entry
struct Held {
    body: Body,
    origin: Option<String>,
    context: Option<String>,
}

static PENDING: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// a `history` entry: held for `history-done`. Fields this side does not draw
/// (`seq`, `at`, `kept`, `truncated`, `original_lengths`, ...) are ignored: a
/// cut field already carries its `[... N bytes left out ...]`
pub fn hold(entry: &Entry) {
    PENDING.lock().expect("replay lock").push(Held {
        body: entry.body(),
        origin: entry.origin().map(str::to_string),
        context: entry.context().map(str::to_string),
    });
}

/// `history-done`: the note of the entries left out, the tail, then the rule
/// between the past and the live session (when there was a past to show)
pub fn done(omitted: u64) {
    if omitted > 0 {
        replayed::omitted(omitted);
    }
    let replayed_any = !PENDING.lock().expect("replay lock").is_empty();
    flush();
    if omitted > 0 || replayed_any {
        replayed::history_end();
    }
}

/// `conversation-divider`: the conversation by its short ID (its slug, or its
/// stamp's time), shown as the core sends it
pub fn divider(id: &str, fresh: bool) {
    flush();
    replayed::divider(id, fresh);
}

/// draw the entries still held, in the order they arrived
pub fn flush() {
    let pending = std::mem::take(&mut *PENDING.lock().expect("replay lock"));
    pending
        .iter()
        .for_each(|held| draw(&held.body, held.origin.as_deref(), held.context.as_deref()));
}

/// a `user` entry: the words, then the harness's notes under them. A current entry's
/// `text` is the words alone and its `context` the harness's lines; a pre-4.3.0 entry has
/// the lines inside `text`, which `context::split_legacy` takes off. Of those lines only
/// the `[resumed: ...]` and `[restart: ...]` notes are shown, as a harness row
/// (`context::notes`); `now`, `cwd`, `session` and `started by` stay hidden.
/// `echoed`: a line the human typed is already on the screen (the live prompt's own
/// echo), so only its notes are drawn
fn user_entry(text: &str, origin: Option<&str>, context: Option<&str>, echoed: bool) {
    let (words, legacy) = match context {
        Some(_) => (text.to_string(), None),
        None => context::split_legacy(text),
    };
    let lines = context.or(legacy.as_deref()).unwrap_or("");
    let notes = context::notes(lines);
    let row = match origin {
        // a line with an `origin` was the harness's, not typed (docs/line-origin.md)
        Some(origin) => {
            replayed::harness_line(origin, words.trim_end());
            true
        }
        // typed just now: the prompt's echo is the row, so a note goes straight under
        // it (the cursor is at column 0 after Enter; `blank-line` follows the `entry`)
        None if echoed => true,
        // nothing typed (a line of notes alone): no empty prompt row
        None if words.trim().is_empty() && !notes.is_empty() => false,
        None => {
            replayed::user(&words);
            true
        }
    };
    notes
        .iter()
        .enumerate()
        .for_each(|(i, note)| replayed::context_note(note, row || i > 0));
}

/// a live `entry` (an entry just filed into the conversation): a `user` entry's harness
/// notes, and the row of a line the harness sent itself; the human's own line is the
/// prompt's echo already. `shell` and `retract` entries draw nothing, as before
pub fn live_entry(entry: &Entry) {
    if let Body::User { text } = entry.body() {
        user_entry(&text, entry.origin(), entry.context(), true);
    }
}

fn draw(body: &Body, origin: Option<&str>, context: Option<&str>) {
    match body {
        Body::User { text } => user_entry(text, origin, context, false),
        Body::Assistant { text, .. } if !text.trim().is_empty() => {
            render::draw(Event::Answer { text: text.clone() })
        }
        Body::ToolCall {
            call_id,
            tool,
            arguments,
        } => render::draw(Event::ToolBanner {
            name: tool.replace('-', " ").to_uppercase(),
            args: banner_args(arguments),
            attention: if tool.ends_with("-unsandboxed") {
                Attention::Stop
            } else {
                Attention::Plain
            },
            tool: tool.clone(),
            arguments: Some(Value::Object(arguments.clone())),
            source: None,
            sandboxed: None,
            call: call_id.clone(),
        }),
        Body::ToolResult {
            call_id,
            ok,
            content,
            show,
            ..
        } => replayed::tool_result(call_id, *ok, content, show.as_ref()),
        Body::Approval {
            answer, approved, ..
        } => replayed::approval(answer, *approved),
        Body::Shell {
            command,
            output,
            code,
            shared,
        } => replayed::shell(command, output, *code, *shared),
        Body::Notice { text, voice, .. } => replayed::notice(
            text,
            if voice == "plain" {
                Voice::Plain
            } else {
                Voice::Harness
            },
        ),
        Body::Compaction { summary, .. } => replayed::compaction(summary),
        // a retract withdraws an earlier entry from the model's context; the
        // record, and so the screen, keeps that entry as it was
        // the emergency provider's marks and context changes draw nothing yet
        Body::Assistant { .. }
        | Body::Session { .. }
        | Body::Retract { .. }
        | Body::Emergency { .. }
        | Body::EmergencyCompaction { .. }
        | Body::EmergencyClear { .. }
        | Body::Unknown => {}
    }
}

/// the call's leading argument on the banner line, every other one below it
fn banner_args(arguments: &Map<String, Value>) -> String {
    let headline = HEADLINE_ARGUMENTS
        .into_iter()
        .find(|key| arguments.get(*key).is_some_and(Value::is_string));
    let lead = headline
        .and_then(|key| arguments[key].as_str())
        .map(String::from);
    let rest = arguments
        .iter()
        .filter(|(key, _)| Some(key.as_str()) != headline)
        .map(|(key, value)| {
            format!(
                "{key}: {}",
                value
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| value.to_string())
            )
        });
    lead.into_iter().chain(rest).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{self, ANSWER_COLOR, HARNESS_COLOR, RESET};
    use crate::route::event_line;
    use crate::style::{BOLD, BOLD_OFF, ITALIC, PROBLEM_COLOR, SECONDARY_COLOR, STOP_COLOR};
    use microscope_testkit::serial;

    /// a fresh screen and an empty replay; what the lines drew
    fn drawn(lines: &[&str]) -> String {
        let _g = serial();
        output::reset();
        PENDING.lock().unwrap().clear();
        output::capture(|| {
            lines.iter().for_each(|line| event_line(line));
            flush();
        })
        .1
    }

    fn history(entry: &str) -> String {
        format!("{{\"type\":\"history\",\"entry\":{entry}}}")
    }

    fn one(entry: &str) -> String {
        drawn(&[&history(entry)])
    }

    #[test]
    fn a_user_entry_draws_as_the_prompt_showed_it() {
        assert_eq!(
            one(r#"{"kind":"user","seq":2,"text":"Which tests?"}"#),
            format!("{HARNESS_COLOR}>{RESET} Which tests?\n")
        );
        assert_eq!(
            one(r#"{"kind":"user","text":"two\nlines"}"#),
            format!("{HARNESS_COLOR}>{RESET} two\n  lines\n")
        );
    }

    /// a user entry with an `origin` was the harness's line, not typed: marked
    /// by its origin, in the harness's colour (docs/line-origin.md)
    #[test]
    fn a_user_entry_with_an_origin_is_marked_as_the_harnesss() {
        assert_eq!(
            one(r#"{"kind":"user","text":"check your macromail\n\n[cwd: $/]","origin":"mail"}"#),
            format!("{HARNESS_COLOR}[mail]{RESET} check your macromail\n")
        );
        // an origin this build doesn't know is marked the same
        assert_eq!(
            one(r#"{"kind":"user","text":"hi","origin":"timer"}"#),
            format!("{HARNESS_COLOR}[timer]{RESET} hi\n")
        );
    }

    /// the harness's per-turn `[cwd: ...]` line is the model's, not the human's
    #[test]
    fn a_user_entrys_cwd_line_is_left_out() {
        let shown = format!("{HARNESS_COLOR}>{RESET} Which tests?\n");
        assert_eq!(
            one(r#"{"kind":"user","text":"Which tests?\n\n[cwd: $/docs/]"}"#),
            shown
        );
        assert_eq!(
            one(r#"{"kind":"user","text":"Which tests?\n\n[cwd: $/]"}"#),
            shown
        );
        // only a last line in that shape: the human's own text stays whole
        assert_eq!(
            one(r#"{"kind":"user","text":"[cwd: $/]\n\nkeep\n\n[cwd: $/x/] and more"}"#),
            format!("{HARNESS_COLOR}>{RESET} [cwd: $/]\n  \n  keep\n  \n  [cwd: $/x/] and more\n")
        );
        assert_eq!(
            one(r#"{"kind":"user","text":"two\n\n[cwd: $/a/]\nlines"}"#),
            format!("{HARNESS_COLOR}>{RESET} two\n  \n  [cwd: $/a/]\n  lines\n")
        );
    }

    /// a current entry's `text` is the words alone and its `context` the harness's lines:
    /// the routine ones (`now`, `cwd`, `session`, `started by`) are never shown
    #[test]
    fn a_user_entrys_context_is_hidden_but_for_its_notes() {
        let words = format!("{HARNESS_COLOR}>{RESET} Which tests?\n");
        assert_eq!(
            one(
                r#"{"kind":"user","text":"Which tests?","context":"[session: v3 (m)]\n[started by: arch/manager, role: coding]\n[now: 2026-11-23 20:09:00+08:00 (Mon)]\n[cwd: $/]"}"#
            ),
            words
        );
        // a `[resumed: ...]` or `[restart: ...]` note is a small harness row under the message
        let note = |n: &str| format!("  {HARNESS_COLOR}{n}{RESET}\n");
        assert_eq!(
            one(
                r#"{"kind":"user","text":"Which tests?","context":"[resumed: cut off by a relaunch]\n[now: x]\n[cwd: $/]"}"#
            ),
            format!("{words}{}", note("[resumed: cut off by a relaunch]"))
        );
        assert_eq!(
            one(
                r#"{"kind":"user","text":"Which tests?","context":"[restart: MICA restarted]\n[cwd: $/]"}"#
            ),
            format!("{words}{}", note("[restart: MICA restarted]"))
        );
    }

    /// a harness-origin entry: the harness's own row (never an empty human message), its
    /// note under it; the record's text is still there, and an empty one leaves the marker alone
    #[test]
    fn a_harness_origin_entry_is_the_harnesss_row_with_its_notes() {
        let out = one(
            r#"{"kind":"user","text":"Carry on with what you were doing.","origin":"harness","context":"[resumed: cut off by a relaunch]\n[cwd: $/]"}"#,
        );
        assert_eq!(
            out,
            format!(
                "{HARNESS_COLOR}[harness]{RESET} Carry on with what you were doing.\n  {HARNESS_COLOR}[resumed: cut off by a relaunch]{RESET}\n"
            )
        );
        assert_eq!(
            one(r#"{"kind":"user","text":"","origin":"mail","context":"[now: x]"}"#),
            format!("{HARNESS_COLOR}[mail]{RESET}\n")
        );
    }

    /// no words and only a note: a row of the note, with no empty `>` prompt
    #[test]
    fn a_note_with_no_words_draws_no_empty_prompt() {
        assert_eq!(
            one(r#"{"kind":"user","text":"","context":"[restart: MICA restarted]"}"#),
            format!("  {HARNESS_COLOR}[restart: MICA restarted]{RESET}\n")
        );
        assert_eq!(
            one(r#"{"kind":"user","text":"","context":"[now: x]"}"#),
            format!("{HARNESS_COLOR}>{RESET} \n")
        );
    }

    /// a pre-4.3.0 entry has the harness's lines inside `text`: `split_legacy` takes them off,
    /// and a note among them is shown as for a current one
    #[test]
    fn a_legacy_entrys_trailing_lines_are_split_off() {
        let words = format!("{HARNESS_COLOR}>{RESET} check\n");
        assert_eq!(
            one(
                r#"{"kind":"user","text":"check\n\n[session: v2 (m)]\n[now: 2026-11-19 09:00:00+11:00 (Thu)]\n[cwd: $/]"}"#
            ),
            words
        );
        assert_eq!(
            one(r#"{"kind":"user","text":"check\n\n[resumed: cut off]\n[cwd: $/]"}"#),
            format!("{words}  {HARNESS_COLOR}[resumed: cut off]{RESET}\n")
        );
    }

    /// a live `entry` for the human's own line: the prompt echoed it, so only its notes draw
    #[test]
    fn a_live_entry_draws_a_typed_lines_notes_only() {
        let entry = |e: &str| drawn(&[&format!("{{\"type\":\"entry\",\"entry\":{e}}}")]);
        assert_eq!(
            entry(
                r#"{"kind":"user","text":"Which tests?","context":"[resumed: cut off]\n[now: x]\n[cwd: $/]"}"#
            ),
            format!("  {HARNESS_COLOR}[resumed: cut off]{RESET}\n")
        );
        // no note: nothing
        assert_eq!(
            entry(r#"{"kind":"user","text":"Which tests?","context":"[now: x]\n[cwd: $/]"}"#),
            ""
        );
        // a shell entry and a retract draw nothing, as before
        assert_eq!(
            entry(r#"{"kind":"shell","command":"ls","output":"a","code":0,"shared":true}"#),
            ""
        );
        assert_eq!(entry(r#"{"kind":"retract","seq":3}"#), "");
    }

    /// the screen is `Due` a blank line after a turn's stats, and the prompt's echo is a row
    /// the note goes straight under, whatever came before it
    #[test]
    fn a_live_note_goes_straight_under_the_echo_whatever_the_screen_state() {
        let _g = serial();
        output::reset();
        PENDING.lock().unwrap().clear();
        let (_, out) = output::capture(|| {
            output::wrote_line();
            event_line(
                r#"{"type":"entry","entry":{"kind":"user","text":"go","context":"[restart: MICA restarted]"}}"#,
            );
        });
        assert_eq!(
            out,
            format!("  {HARNESS_COLOR}[restart: MICA restarted]{RESET}\n")
        );
    }

    /// a live `entry` for a line the harness sent: its row, and its notes under it
    #[test]
    fn a_live_entry_draws_a_harness_lines_row_and_notes() {
        let out = drawn(&[
            r#"{"type":"entry","entry":{"kind":"user","text":"Carry on with what you were doing.","origin":"harness","context":"[resumed: cut off by a relaunch]\n[cwd: $/]"}}"#,
        ]);
        assert_eq!(
            out,
            format!(
                "{HARNESS_COLOR}[harness]{RESET} Carry on with what you were doing.\n  {HARNESS_COLOR}[resumed: cut off by a relaunch]{RESET}\n"
            )
        );
    }

    /// a legacy entry with an origin: the lines are taken off its text
    #[test]
    fn a_legacy_harness_origin_entry_loses_its_lines() {
        assert_eq!(
            one(
                r#"{"kind":"user","origin":"mail","text":"check your macromail\n\n[now: x]\n[cwd: $/]"}"#
            ),
            format!("{HARNESS_COLOR}[mail]{RESET} check your macromail\n")
        );
    }

    /// an entry with a `context` is never split: a typed line that looks like a harness's
    /// is drawn as typed
    #[test]
    fn a_current_entrys_look_alike_lines_are_drawn_whole() {
        assert_eq!(
            one(r#"{"kind":"user","text":"see\n\n[resumed: x]\n[cwd: $/]","context":"[now: y]"}"#),
            format!("{HARNESS_COLOR}>{RESET} see\n  \n  [resumed: x]\n  [cwd: $/]\n")
        );
    }

    #[test]
    fn a_cwd_change_draws_nothing() {
        let out = drawn(&[r#"{"type":"cwd-changed","cwd":"docs"}"#]);
        {
            // under the lock: another test may be capturing
            let _g = serial();
            output::set_cwd("");
        }
        assert_eq!(out, "");
    }

    #[test]
    fn an_assistant_entry_draws_as_the_answer_and_an_empty_one_draws_nothing() {
        assert_eq!(
            one(r#"{"kind":"assistant","text":"Done."}"#),
            format!("{ANSWER_COLOR}Done.\x1b[0m\n\n")
        );
        assert_eq!(one(r#"{"kind":"assistant","text":"","calls":1}"#), "");
    }

    /// FXMacroscope's row: `NAME: headline`, the lead argument first, the
    /// rest grey below; an unsandboxed tool wears the stop colour
    #[test]
    fn a_tool_call_draws_its_row_with_the_lead_argument_first() {
        let out = one(
            r#"{"kind":"tool_call","call_id":"c","tool":"run-shell","arguments":{"command":"ls"}}"#,
        );
        assert_eq!(out, format!("{BOLD}RUN SHELL:{BOLD_OFF} ls{RESET}\n"));
        let unsandboxed = r#"{"kind":"tool_call","call_id":"c","tool":"run-shell-unsandboxed","arguments":{"timeout":300,"command":"cargo test"}}"#;
        assert_eq!(
            one(unsandboxed),
            format!("{STOP_COLOR}{BOLD}RUN SHELL UNSANDBOXED:{BOLD_OFF} cargo test{RESET}\n  {SECONDARY_COLOR}timeout: 300{RESET}\n")
        );
        let out = one(
            r#"{"kind":"tool_call","call_id":"c","tool":"ask-human","arguments":{"request":"which?"}}"#,
        );
        assert_eq!(
            out,
            format!("{BOLD}ASK HUMAN:{BOLD_OFF} request: which?{RESET}\n")
        );
        let out = one(r#"{"kind":"tool_call","call_id":"c","tool":"list","arguments":{}}"#);
        assert_eq!(out, format!("{BOLD}LIST:{BOLD_OFF}{RESET}\n"));
    }

    /// an `output-show` call's result carries `show`: a card under the call's row,
    /// labelled by the call's command or path, markdown drawn or text as written
    #[test]
    fn a_shown_result_draws_a_card_under_its_row() {
        let call = |arguments: &str| {
            history(&format!(
                r#"{{"kind":"tool_call","call_id":"c","tool":"output-show","arguments":{arguments}}}"#
            ))
        };
        let result = |format: &str, text: &str| {
            history(&format!(
                r#"{{"kind":"tool_result","call_id":"c","tool":"output-show","ok":true,"content":"x","show":{{"format":"{format}","text":{text:?},"base":"$/"}}}}"#
            ))
        };
        let rule = crate::style::RULE;
        let card = drawn(&[
            &call(r#"{"command":"ls"}"#),
            &result("text", "a *b*\nc\n"),
        ]);
        assert!(
            card.ends_with(&format!(
                "{SECONDARY_COLOR}{rule} Output of ls{RESET}\na *b*\nc\n{SECONDARY_COLOR}{rule}{RESET}\n\n"
            )),
            "{card:?}"
        );
        let card = drawn(&[
            &call(r#"{"path":"$/a.md"}"#),
            &result("markdown", "# Hi\n"),
        ]);
        assert!(card.contains(&format!("{rule} $/a.md{RESET}\n")), "{card:?}");
        assert!(card.contains("Hi") && !card.contains("# Hi"), "{card:?}");
        // an older entry has no show: the row alone, as before
        let plain = drawn(&[&call(r#"{"command":"ls"}"#)]);
        let none = history(r#"{"kind":"tool_result","call_id":"c","tool":"output-show","ok":true,"content":"x"}"#);
        assert_eq!(drawn(&[&call(r#"{"command":"ls"}"#), &none]), plain);
        // a result with no show still ends the call's label: a later show for
        // the same id is `Output`, not the stale label
        let later = drawn(&[
            &call(r#"{"command":"ls"}"#),
            &none,
            &result("text", "x\n"),
        ]);
        assert!(later.contains(&format!("{rule} Output{RESET}\n")), "{later:?}");
        assert!(!later.contains("Output of ls"), "{later:?}");
    }

    /// a success adds nothing to its row; a failure notes its first line
    /// right under it
    #[test]
    fn a_tool_result_draws_only_a_failure() {
        let result = |ok: bool, content: &str, attachments: &str| {
            format!(
                r#"{{"kind":"tool_result","call_id":"c","tool":"t","ok":{ok},"content":{content:?},"attachments":[{attachments}]}}"#
            )
        };
        assert_eq!(one(&result(true, "fine\n", "")), "");
        assert_eq!(one(&result(true, "", r#""a.png","b.pdf""#)), "");
        assert_eq!(
            one(&result(false, "exit code 1\nmore", "")),
            format!("{PROBLEM_COLOR}  failed: exit code 1{RESET}\n")
        );
        let call = history(
            r#"{"kind":"tool_call","call_id":"c","tool":"run-shell","arguments":{"command":"false"}}"#,
        );
        assert_eq!(
            drawn(&[&call, &history(&result(false, "", ""))]),
            format!("{BOLD}RUN SHELL:{BOLD_OFF} false{RESET}\n{PROBLEM_COLOR}  failed{RESET}\n")
        );
    }

    #[test]
    fn an_approval_draws_the_decision_with_its_glyph() {
        let approval = |answer: &str, approved: bool| {
            one(&format!(
                r#"{{"kind":"approval","call_id":"t","subject":"s","answer":{answer:?},"approved":{approved}}}"#
            ))
        };
        assert_eq!(
            approval("y", true),
            format!("{STOP_COLOR}✓{RESET} Approved\n")
        );
        assert_eq!(
            approval("5", true),
            format!("{STOP_COLOR}✓{RESET} Approved for 5 minutes\n")
        );
        assert_eq!(
            approval("n: not now", false),
            format!("{PROBLEM_COLOR}✗{RESET} Denied: not now\n")
        );
    }

    #[test]
    fn a_shell_entry_draws_as_typed_then_its_output_and_a_failing_code() {
        let shared = r#"{"kind":"shell","command":"git log -1","output":"4f2a9c1 x\n","code":0,"shared":true}"#;
        assert_eq!(
            one(shared),
            format!("{HARNESS_COLOR}>{RESET} $$git log -1\n4f2a9c1 x\n")
        );
        let failed = r#"{"kind":"shell","command":"false","output":"no newline","code":1}"#;
        assert_eq!(
            one(failed),
            format!(
                "{HARNESS_COLOR}>{RESET} $false\nno newline\n{PROBLEM_COLOR}exit code 1{RESET}\n"
            )
        );
        let silent = r#"{"kind":"shell","command":"true","output":"","code":0}"#;
        assert_eq!(one(silent), format!("{HARNESS_COLOR}>{RESET} $true\n"));
    }

    /// in its voice; a recorded warning or error (by its text: the record
    /// keeps no severity) red
    #[test]
    fn a_notice_entry_draws_in_its_voice_or_red() {
        assert_eq!(
            one(r#"{"kind":"notice","text":"[compacted]","voice":"harness"}"#),
            format!("{HARNESS_COLOR}[compacted]{RESET}\n")
        );
        assert_eq!(
            one(r#"{"kind":"notice","text":"no content","voice":"plain"}"#),
            "no content\n"
        );
        assert_eq!(
            one(r#"{"kind":"notice","text":"[WARNING: low]","voice":"harness"}"#),
            format!("{PROBLEM_COLOR}[WARNING: low]{RESET}\n")
        );
    }

    #[test]
    fn the_compaction_summary_draws_under_its_heading() {
        let out =
            one(r#"{"kind":"compaction","summary":"Earlier: tests.","core":"micro","kept":0}"#);
        assert_eq!(out, format!("{HARNESS_COLOR}Summary of the earlier conversation{RESET}\n\n{ANSWER_COLOR}Earlier: tests.\x1b[0m\n\n"));
    }

    #[test]
    fn sessions_retracts_unknown_kinds_and_unreadable_entries_draw_nothing() {
        assert_eq!(
            one(r#"{"kind":"session","mica":"1.57.0","core":"micro","provider":"p"}"#),
            ""
        );
        assert_eq!(one(r#"{"kind":"retract","of":7,"reason":"empty"}"#), "");
        assert_eq!(one(r#"{"kind":"hologram","beam":3}"#), "");
        assert_eq!(one(r#"{"kind":"user"}"#), ""); // a known kind missing its field
        assert_eq!(one(r#""not an object""#), "");
    }

    #[test]
    fn entries_are_separated_by_one_blank_line() {
        let out = drawn(&[
            &history(r#"{"kind":"user","text":"hi"}"#),
            &history(r#"{"kind":"notice","text":"[x]","voice":"plain"}"#),
        ]);
        assert_eq!(out, format!("{HARNESS_COLOR}>{RESET} hi\n\n[x]\n"));
    }

    /// the omitted note above the tail, the rule below it; nothing at all for
    /// an empty past
    #[test]
    fn the_omitted_note_and_the_rule_frame_the_replayed_tail() {
        let end =
            format!("{SECONDARY_COLOR}──────── Earlier in this conversation ────────{RESET}\n");
        let out = drawn(&[
            &history(r#"{"kind":"user","text":"hi"}"#),
            r#"{"type":"history-done","omitted":14}"#,
        ]);
        assert_eq!(out, format!("{SECONDARY_COLOR}{ITALIC}14 earlier entries not shown{RESET}\n\n{HARNESS_COLOR}>{RESET} hi\n\n{end}"));
        let out = drawn(&[r#"{"type":"history-done","omitted":1}"#]);
        assert_eq!(
            out,
            format!("{SECONDARY_COLOR}{ITALIC}1 earlier entry not shown{RESET}\n\n{end}")
        );
        let out = drawn(&[
            &history(r#"{"kind":"user","text":"hi"}"#),
            r#"{"type":"history-done","omitted":0}"#,
        ]);
        assert_eq!(out, format!("{HARNESS_COLOR}>{RESET} hi\n\n{end}"));
        assert_eq!(drawn(&[r#"{"type":"history-done","omitted":0}"#]), "");
    }

    #[test]
    fn any_other_line_draws_the_held_entries_first() {
        let _g = serial();
        output::reset();
        PENDING.lock().unwrap().clear();
        let out = output::capture(|| {
            event_line(&history(r#"{"kind":"user","text":"hi"}"#));
            assert_eq!(PENDING.lock().unwrap().len(), 1);
            event_line("not json");
            assert!(PENDING.lock().unwrap().is_empty());
            event_line(&history(r#"{"kind":"user","text":"again"}"#));
            event_line(r#"{"type":"answer","text":"ok"}"#);
        })
        .1;
        assert_eq!(out, format!("{HARNESS_COLOR}>{RESET} hi\n\n{HARNESS_COLOR}>{RESET} again\n\n{ANSWER_COLOR}ok\x1b[0m\n\n"));
    }

    #[test]
    fn the_divider_names_the_conversation_and_marks_a_fresh_one() {
        let out = drawn(&[r#"{"type":"conversation-divider","id":"tabs"}"#]);
        assert_eq!(
            out,
            format!("{SECONDARY_COLOR}──────── Conversation tabs ────────{RESET}\n")
        );
        let out = drawn(&[r#"{"type":"conversation-divider","id":"093512","fresh":true}"#]);
        assert_eq!(
            out,
            format!("{SECONDARY_COLOR}──────── Conversation 093512 (new) ────────{RESET}\n")
        );
    }
}
