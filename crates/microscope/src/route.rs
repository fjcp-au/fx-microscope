//! The router: each of the core's lines, as `host` or `oneshot` hands it over,
//! goes where it belongs. A gate request is asked of the human (`ask`, or
//! the `$`/`$$` escape) and answered with one reply line; an event line
//! applies the hello's settings, hands the replay's own lines to `replay`,
//! and draws the rest. `replay` gets its lines here, before anything draws,
//! so drawing never calls back into it; `finish` flushes a replay the core
//! never ended, once the child is gone.

use microprotocol::ui_events::{Event, GateReply, GateRequest};

use crate::ask::{self, End};
use crate::render::{self, draw};
use crate::{replay, settings, shell};

/// is this inbound line a gate request (which blocks the core until this
/// side answers)? A real parse, not a substring check: a notice whose text
/// quotes the word "prompt" must stay a draw, and a line that is neither a
/// gate nor an event parses as nothing (drawn as skipped, per protocol)
pub fn is_gate(line: &str) -> bool {
    serde_json::from_str::<GateRequest>(line).is_ok()
}

/// is this a line the core sent as a gate (a known gate `type`) that this
/// build cannot decode? Skipping it would deadlock, the core waiting on a
/// reply that never comes: a protocol skew, to be reported, not skipped
pub fn is_undecodable_gate(line: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return false;
    };
    let known = matches!(
        value.get("type").and_then(|t| t.as_str()),
        Some("prompt" | "approve" | "reply" | "shell")
    );
    known && !is_gate(line)
}

/// the message for an undecodable gate: names the skew
pub fn undecodable_gate_message(line: &str) -> String {
    format!(
        "microscope: the core sent a gate request this build cannot decode (protocol skew between microscope and the core; reinstall both from the same release): {line}"
    )
}

/// route one event line; an unknown type (or a gate request riding the same
/// lines) is skipped, never fatal. A `hello` carrying `ui` settings applies
/// them first (the settings handover crosses the wire), so the
/// lines after it draw against the host's config. Any line but the replay's
/// own draws the replayed entries still held first (`replay`)
pub fn event_line(line: &str) {
    let Ok(event) = serde_json::from_str::<Event>(line) else {
        replay::flush();
        return;
    };
    if !matches!(
        event,
        Event::History { .. }
            | Event::HistoryDone { .. }
            | Event::UsageLimits(_)
            | Event::UsageSpend(_)
    ) {
        replay::flush();
    }
    if let Event::Hello {
        version,
        ui,
        features,
        ..
    } = &event
    {
        crate::output::set_core_version(version);
        crate::output::set_features(features);
        if let Some(settings) = ui {
            settings::apply_wire(settings);
        }
    }
    match event {
        Event::History { entry } => replay::hold(&entry),
        Event::HistoryDone { omitted } => replay::done(omitted),
        Event::ConversationDivider { id, fresh } => replay::divider(&id, fresh),
        // the account's usage limits: kept, and drawn at the turn's end
        Event::UsageLimits(limits) => crate::limits::observe(limits),
        // the account's extra usage: kept, and drawn under the usage line
        Event::UsageSpend(spend) => crate::limits::observe_spend(spend),
        // the context moved mid-turn: kept, and shown in the tab title
        Event::ContextStatus {
            percent,
            cache_expires_at,
            ..
        } => {
            crate::cache::observe(percent, cache_expires_at);
            crate::output::refresh_title();
        }
        event => draw(event),
    }
}

/// the line that pauses at the prompt gate (a `pause` reply), when the core offers it
pub const PAUSE_LINE: &str = "/pause";

/// answer one gate request line with one reply line
pub fn gate_line(line: &str) -> String {
    replay::flush(); // a replay the core never ended draws before its prompt
    crate::live::settle(); // a running call's tail is erased before any gate draws
    let reply = match serde_json::from_str::<GateRequest>(line) {
        Ok(GateRequest::Prompt {
            percent,
            provider,
            conversation,
            cache_expires_at,
            ..
        }) => {
            crate::live::reset(); // the turn is over: no call runs on
            crate::cache::set(percent, cache_expires_at.as_deref()); // the prompt overrides what context-status gave
            render::turn_ended(); // the turn's stats line, above the prompt that ends it
            match ask::prompt(
                percent,
                &conversation,
                &provider,
                cache_expires_at.as_deref(),
            ) {
                // the pause control: a typed `/pause`, offered only to a core that named the feature
                Ok(Some(text)) if text == PAUSE_LINE && crate::output::pause_offered() => {
                    GateReply::Pause
                }
                Ok(Some(text)) => GateReply::Line {
                    text: block(text),
                    editor_context: None,
                    shell: None,
                    origin: None,
                    reminder: None,
                    by: None,
                    mail_ids: Vec::new(),
                },
                Ok(None) => GateReply::Quit,
                Err(end) => ended(end),
            }
        }
        Ok(GateRequest::Approve {
            command,
            detail,
            choices,
            default,
            ..
        }) => match ask::approve_choosing(&command, &detail, &choices, default.as_deref()) {
            Ok(answer) => GateReply::Decision { answer },
            Err(end) => ended(end),
        },
        Ok(GateRequest::Reply { request, .. }) => match ask::reply(&request) {
            Ok(text) => GateReply::Answer { text },
            Err(end) => ended(end),
        },
        Ok(GateRequest::Shell {
            command,
            shared,
            cwd,
        }) => shell::gate(&command, shared, &cwd),
        Err(_) => GateReply::Eof, // a request this build cannot read: nothing to ask
    };
    serde_json::to_string(&reply).expect("gate reply serialises")
}

/// the child is gone: a replay it never ended still draws
pub fn finish() {
    replay::flush();
    crate::live::reset();
}

/// a line opening with `>>` starts a multi-line block, read here and
/// submitted whole: it ends at a line reading exactly EOF, or at ^D (which
/// submits it as it stands, with the line's text when it has any); its lines
/// keep their indentation. Lines that
/// arrive in one read (a paste the main prompt took whole) count one by one,
/// as typed ones do, so an EOF among them ends the block. The terminal's echo
/// is off while the block reads (`input::EchoOff`), so a pasted line shows once
fn block(line: String) -> String {
    let line = if line.split_whitespace().collect::<String>() == ">>" {
        ">>".to_string()
    } else {
        line
    };
    let Some(first) = line.strip_prefix(">>") else {
        return line;
    };
    let mut pieces = first.split('\n');
    let head = pieces.next().unwrap_or_default().trim_start().to_string();
    let mut tail: Vec<String> = Vec::new();
    if !take_lines(&mut tail, pieces) {
        let _echo = crate::input::EchoOff::new();
        loop {
            match ask::block_line() {
                Ok(Some(next)) if take_lines(&mut tail, next.split('\n')) => break,
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
    }
    format!("{head}\n{}", tail.join("\n"))
}

/// add `lines` to the block until one reads EOF: whether one did
fn take_lines<'a>(tail: &mut Vec<String>, lines: impl Iterator<Item = &'a str>) -> bool {
    for line in lines {
        if line.trim() == "EOF" {
            return true;
        }
        tail.push(line.to_string());
    }
    false
}

fn ended(end: End) -> GateReply {
    match end {
        End::Interrupted => GateReply::Interrupted,
        End::Eof => GateReply::Eof,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::output::{self, HARNESS_COLOR, RESET, SHELL_USAGE};
    use microscope_testkit::serial;

    #[test]
    fn a_known_gate_that_does_not_decode_is_flagged() {
        assert!(is_undecodable_gate(
            "{\"type\":\"prompt\",\"percent\":\"x\"}"
        ));
        assert!(!is_undecodable_gate("{\"type\":\"prompt\",\"percent\":0,\"provider\":\"p\",\"conversation\":\"c\",\"cache_expires_at\":null}"));
        assert!(!is_undecodable_gate("{\"type\":\"answer\",\"text\":\"a\"}"));
        assert!(!is_undecodable_gate("not json"));
        assert!(undecodable_gate_message("x").contains("skew"));
    }

    #[test]
    fn usage_limits_draw_under_the_turns_stats_line() {
        let _g = serial();
        output::reset();
        crate::limits::reset();
        let out = output::capture(|| {
            event_line(r#"{"type":"usage-limits","source":"claude-subscription","observed_at":1,"windows":[{"name":"five_hour","utilization":0.24}]}"#);
            event_line(r#"{"type":"usage","input":10,"output":2}"#);
            render::turn_ended();
        })
        .1;
        crate::limits::reset();
        let grey = crate::style::SECONDARY_COLOR;
        assert!(
            out.contains(&format!("{RESET}\n{grey}5-hour 24%{RESET}\n")),
            "{out:?}"
        );
    }

    /// `provider-changed` carries whether the provider reports usage figures
    #[test]
    fn a_provider_that_reports_none_words_the_placeholder_so() {
        let _g = serial();
        output::reset();
        crate::limits::reset();
        let placeholder = |line: &str| {
            let _ = output::capture(|| event_line(line));
            crate::limits::lines().concat()
        };
        assert!(
            placeholder(r#"{"type":"provider-changed","name":"api","usage_limits":false}"#)
                .contains(crate::limits::PLACEHOLDER_NONE)
        );
        assert!(
            placeholder(r#"{"type":"provider-changed","name":"sub","usage_limits":true}"#)
                .contains(crate::limits::PLACEHOLDER)
        );
        assert!(
            placeholder(r#"{"type":"provider-changed","name":"api","usage_limits":false}"#)
                .contains(crate::limits::PLACEHOLDER_NONE)
        );
        // absent: unknown, today's placeholder
        assert!(placeholder(r#"{"type":"provider-changed","name":"old"}"#)
            .contains(crate::limits::PLACEHOLDER));
        crate::limits::reset();
    }

    #[test]
    fn gate_lines_are_told_from_event_lines() {
        assert!(is_gate("{\"type\":\"prompt\",\"percent\":0,\"provider\":\"p\",\"conversation\":\"c\",\"cache_expires_at\":null}"));
        assert!(is_gate(
            "{\"type\":\"approve\",\"command\":\"ls\",\"detail\":\"\"}"
        ));
        assert!(is_gate("{\"type\":\"reply\",\"request\":\"?\"}"));
        assert!(is_gate(
            "{\"type\":\"shell\",\"command\":\"ls\",\"shared\":false,\"cwd\":\".\"}"
        ));
        assert!(!is_gate(
            "{\"type\":\"answer\",\"text\":\"a \\\"quoted\\\" word\"}"
        ));
        assert!(!is_gate("{\"type\":\"notice\",\"text\":\"[WARNING: careful]\",\"voice\":\"harness\",\"blank_after\":false}"));
        // the case the substring check would have misrouted: a notice whose
        // text quotes a gate's name
        assert!(!is_gate("{\"type\":\"notice\",\"text\":\"the word is \\\"prompt\"\",\"voice\":\"plain\",\"blank_after\":false}"));
    }

    /// agent-starting lines are for a macro harness: microscope never sends
    /// `harness`, so a core never offers `start-agent` here, and a line of the
    /// kind (decoded now) draws nothing, is no gate, and needs no answer
    #[test]
    fn agent_starting_lines_draw_nothing_and_are_no_gate() {
        let _g = serial();
        output::reset();
        let lines = [
            r#"{"type":"start-agent","req":"t1","name":"n","provider":"anthropic","model":"sonnet","role":"review","task":"look"}"#,
            r#"{"type":"list-agents","req":"t2"}"#,
            r#"{"type":"agent-progress","progress":{"done":1,"total":2,"label":"x","at":"2026-11-22 13:20:00+08:00"}}"#,
        ];
        for line in lines {
            assert!(!is_gate(line), "{line}");
            assert!(!is_undecodable_gate(line), "{line}");
            assert!(serde_json::from_str::<Event>(line).is_ok(), "{line}");
        }
        let out = output::capture(|| lines.iter().for_each(|l| event_line(l))).1;
        assert_eq!(out, "");
    }

    /// `{VERSION}` is the core's release from its hello, not the protocol
    /// crate's, and a later hello replaces it
    #[test]
    fn the_hello_names_the_cores_version() {
        let _g = serial();
        output::reset_all();
        event_line(r#"{"type":"hello","protocol":2,"version":"1.60.0"}"#);
        assert_eq!(output::version_token(), "v1.60.0");
        event_line(r#"{"type":"hello","protocol":2,"version":"1.61.0"}"#);
        assert_eq!(output::version_token(), "v1.61.0");
        output::reset_all();
    }

    /// a replay the core never ended draws at `finish`, and only once
    #[test]
    fn finish_draws_a_replay_never_ended() {
        let _g = serial();
        let _ = output::capture(finish); // nothing left held by an earlier test
        output::reset();
        let out = output::capture(|| {
            event_line(r#"{"type":"history","entry":{"kind":"user","text":"hi"}}"#);
            finish();
            finish();
        })
        .1;
        assert_eq!(out, format!("{HARNESS_COLOR}>{RESET} hi\n"));
    }

    /// a bare `$` is a usage note, answered with an empty run (nothing to file)
    #[test]
    fn an_empty_shell_line_answers_with_the_usage_note() {
        let _g = serial();
        output::reset();
        let (reply, printed) = output::capture(|| {
            gate_line("{\"type\":\"shell\",\"command\":\"\",\"shared\":false,\"cwd\":\".\"}")
        });
        assert_eq!(
            reply,
            "{\"type\":\"shell\",\"command\":\"\",\"output\":\"\",\"code\":0}"
        );
        assert_eq!(printed, format!("{HARNESS_COLOR}{SHELL_USAGE}{RESET}\n"));
    }

    /// a request this build cannot read: nothing to ask, EOF answers the core
    #[test]
    fn an_unparseable_gate_request_answers_eof() {
        let _g = serial();
        assert_eq!(
            gate_line("{\"type\":\"time-travel\",\"when\":\"yesterday\"}"),
            "{\"type\":\"eof\"}"
        );
    }

    /// `/pause` at the prompt is a `pause` reply, only for a core whose hello
    /// named the feature; for any other core it is an ordinary line
    #[test]
    fn a_typed_pause_is_offered_only_to_a_core_that_named_it() {
        let _g = serial();
        let prompt = r#"{"type":"prompt","percent":0,"provider":"p","conversation":"c","cache_expires_at":null}"#;
        let answer = |hello: &str| {
            output::reset();
            ask::seam::clear();
            *ask::seam::READLINE.lock().unwrap() =
                Some([Input::Line("/pause".into())].into_iter().collect());
            let (reply, _) = output::capture(|| {
                event_line(hello);
                gate_line(prompt)
            });
            ask::seam::clear();
            reply
        };
        assert_eq!(
            answer(r#"{"type":"hello","protocol":2,"version":"1.60.0","features":["pause"]}"#),
            r#"{"type":"pause"}"#
        );
        assert_eq!(
            answer(
                r#"{"type":"hello","protocol":2,"version":"1.60.0","features":["editor-context"]}"#
            ),
            r#"{"type":"line","text":"/pause"}"#
        );
        // a restart's second hello re-decides
        assert_eq!(
            answer(r#"{"type":"hello","protocol":2,"version":"1.60.0"}"#),
            r#"{"type":"line","text":"/pause"}"#
        );
    }

    /// the ask id on an approval or a question is read and ignored (a watcher's)
    #[test]
    fn an_ask_id_on_a_gate_is_ignored() {
        let _g = serial();
        output::reset();
        ask::seam::clear();
        *ask::seam::READLINE.lock().unwrap() =
            Some([Input::Line("y".into())].into_iter().collect());
        let (reply, _) = output::capture(|| {
            gate_line(r#"{"type":"approve","command":"ls","detail":"","ask":"17"}"#)
        });
        ask::seam::clear();
        assert!(reply.starts_with(r#"{"type":"decision""#), "{reply}");
    }

    /// an approval with choices is answered with the chosen id; one without is y/N as ever
    #[test]
    fn an_approval_with_choices_answers_the_chosen_id() {
        let _g = serial();
        output::reset();
        ask::seam::clear();
        let gate = r#"{"type":"approve","command":"resume on a cold cache","detail":"182k tokens","choices":[{"id":"send","label":"Send"},{"id":"cancel","label":"Cancel"}],"default":"cancel"}"#;
        let answered = |typed: &str| {
            *ask::seam::READLINE.lock().unwrap() =
                Some([Input::Line(typed.into())].into_iter().collect());
            output::capture(|| gate_line(gate)).0
        };
        assert_eq!(
            answered("1"),
            r#"{"type":"decision","answer":"send"}"#,
            "a number picks its choice"
        );
        assert_eq!(
            answered(""),
            r#"{"type":"decision","answer":"cancel"}"#,
            "Enter takes the default"
        );
        assert_eq!(answered("n"), r#"{"type":"decision","answer":"n"}"#);
        ask::seam::clear();
    }

    /// the `limit` event draws one notice per change, red while it holds, and a bare one lifts it
    #[test]
    fn a_limit_event_draws_its_notice_once_and_lifts() {
        let _g = serial();
        output::reset();
        crate::limits::reset();
        let limited = r#"{"type":"limit","limit":{"kind":"credit","topup":true}}"#;
        let first = output::capture(|| event_line(limited)).1;
        assert!(first.contains("Limited"), "{first:?}");
        assert!(first.contains("out of credit"), "{first:?}");
        assert!(first.contains(&crate::style::PROBLEM_COLOR.to_string()), "{first:?}");
        let again = output::capture(|| event_line(limited)).1;
        assert_eq!(again, "", "a repeat draws nothing");
        let lifted = output::capture(|| event_line(r#"{"type":"limit"}"#)).1;
        assert!(lifted.contains(crate::limits::LIFTED), "{lifted:?}");
        let bare = output::capture(|| event_line(r#"{"type":"limit"}"#)).1;
        assert_eq!(bare, "", "nothing held, nothing lifted");
        crate::limits::reset();
    }

    /// `usage-spend` is kept and drawn under the turn's usage line
    #[test]
    fn usage_spend_draws_under_the_usage_line() {
        let _g = serial();
        output::reset();
        crate::limits::reset();
        let out = output::capture(|| {
            event_line(r#"{"type":"usage-limits","source":"claude-subscription","observed_at":1,"windows":[{"name":"five_hour","utilization":0.24}]}"#);
            event_line(r#"{"type":"usage-spend","source":"claude-subscription","fetched_at":1,"used":{"amount_minor":541,"currency":"USD","exponent":2}}"#);
            event_line(r#"{"type":"usage","input":10,"output":2}"#);
            render::turn_ended();
        })
        .1;
        crate::limits::reset();
        let grey = crate::style::SECONDARY_COLOR;
        assert!(
            out.contains(&format!("{grey}5-hour 24%{RESET}\n{grey}Extra usage US$5.41{RESET}\n")),
            "{out:?}"
        );
    }

    /// a `>>` block abandoned with ^C at its read: what was typed stands
    #[test]
    fn a_block_interrupted_keeps_what_was_typed() {
        let _g = serial();
        ask::seam::clear();
        *ask::seam::READLINE.lock().unwrap() = Some(
            [
                Input::Line(">> two lines".into()),
                Input::Line("first".into()),
                Input::Interrupted,
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(
            block(">> two lines".into()),
            "two lines\n>> two lines\nfirst"
        ); // the first line keeps its marker, stripped at the front only
        ask::seam::clear();
    }

    /// a paste the main prompt took whole (bracketed, so one read) is the
    /// block it holds: its EOF ends it, with no further read
    #[test]
    fn a_block_pasted_whole_at_the_prompt_ends_at_its_eof() {
        let _g = serial();
        ask::seam::clear();
        *ask::seam::READLINE.lock().unwrap() =
            Some([Input::Line("never read".into())].into_iter().collect());
        assert_eq!(
            block(">> first\n  second\nEOF\nafter".into()),
            "first\n  second"
        );
        assert!(
            ask::seam::PROMPTS.lock().unwrap().is_empty(),
            "no >> read: the paste held the EOF"
        );
        ask::seam::clear();
    }

    /// pasted lines read together at a `>>` prompt (a terminal that sends
    /// them as one paste) count one by one: the EOF among them ends the block
    /// and each is submitted once, unchanged, at the `>>` marker's reads
    #[test]
    fn a_paste_at_a_block_line_counts_its_lines_one_by_one() {
        let _g = serial();
        ask::seam::clear();
        *ask::seam::READLINE.lock().unwrap() = Some(
            [
                Input::Line("one".into()),
                Input::Line("two\n  three\nEOF".into()),
                Input::Line("never read".into()),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(block(">>".into()), "\none\ntwo\n  three");
        let prompts = ask::seam::PROMPTS.lock().unwrap().clone();
        assert_eq!(prompts.len(), 2, "{prompts:?}");
        assert!(prompts.iter().all(|p| p.contains(">>")), "{prompts:?}");
        ask::seam::clear();
    }

    /// ctrl-D in a block: on an empty line it ends the block; with text it
    /// ends that line, then the block, with no further read
    #[test]
    fn ctrl_d_ends_a_block_with_or_without_text_on_the_line() {
        let _g = serial();
        ask::seam::clear();
        *ask::seam::READLINE.lock().unwrap() = Some(
            [
                Input::Line("one".into()),
                Input::LastLine("two".into()),
                Input::Line("never read".into()),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(block(">>".into()), "\none\ntwo");
        assert_eq!(ask::seam::PROMPTS.lock().unwrap().len(), 2);
        *ask::seam::READLINE.lock().unwrap() = Some(
            [Input::Line("one".into()), Input::Eof]
                .into_iter()
                .collect(),
        );
        assert_eq!(block(">> head".into()), "head\none");
        ask::seam::clear();
    }

    /// the gate replies route the gate's own endings: an Interrupted read
    /// becomes the Interrupted reply, a no-terminal approval's EOF its Eof
    /// (the core reads that as a decline)
    #[test]
    fn gate_endings_map_to_their_replies() {
        let _g = serial();
        assert_eq!(ended(End::Interrupted), GateReply::Interrupted);
        assert_eq!(ended(End::Eof), GateReply::Eof);
        assert_eq!(
            serde_json::to_string(&GateReply::Interrupted).unwrap(),
            "{\"type\":\"interrupted\"}"
        );
        assert_eq!(
            serde_json::to_string(&GateReply::Eof).unwrap(),
            "{\"type\":\"eof\"}"
        );
    }
}
