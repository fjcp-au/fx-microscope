//! One-shot mode (`microscope -c TEXT`): a session on pipes with a single
//! turn. The core is spawned with no flags --- protocol-only, since the core's
//! 1.46.0 --- the text is sent as one `line` reply at the first prompt, the
//! events pump to stderr until the turn's final event, and closing the pipe is
//! the exit: no quit reply is ever sent. The turn's outcome, read from the
//! events (the core's own exit is its health, not the turn's), becomes this
//! process's exit code.
//!
//! The gates stay answerable: from a real terminal the human answers them
//!; from a pipe
//! every gate reads as EOF, whose fail-closed answers are the core's own ---
//! an approval declines (drawing the same note it always drew), anything else
//! cuts the turn short.

use std::io::{BufRead, BufReader, Write};
use std::process::Child;

use microprotocol::ui_events::{Event, GateReply, GateRequest};

use crate::child_utils::{
    core_path, install_sigint_forwarding, mismatch, no_core_found, spawn, speaks_our_protocol,
    store_pid,
};
use crate::route::{event_line, gate_line, is_gate};

/// one-shot mode: the session of one turn. `text` is what a human typed; the
/// rest of the argv rides along (a conversation NAME, `-p`). A bare core
/// launch resumes the most recently active conversation no live session
/// holds, and one turn asked from a shell should not land in whatever was
/// last worked on --- so a nameless one-shot means a fresh conversation: `-`
/// is prepended, the core's own new-conversation shorthand.
pub fn launch(argv: &[String], text: &str) -> i32 {
    // a DIRECTED SIGINT must reach the core (the test harness's interrupt, a
    // group ^C reaches this process too): the forwarder, as in draw mode
    install_sigint_forwarding();
    let Some(core) = core_path() else {
        eprintln!("{}", no_core_found());
        microprotocol_log::critical!("no core found");
        return 127;
    };
    let mut child = match spawn(&core, argv) {
        Ok(child) => child,
        // the core could not even start: its stderr went straight through
        Err(e) => {
            microprotocol_log::critical!(error = %e, "the core could not be started");
            return 127;
        }
    };
    store_pid(child.id());
    tracing::info!(pid = child.id(), "connected to the core");
    let outcome = pump(&mut child, text);
    let _ = child.stdin.take(); // whatever the pump left open closes here
    store_pid(0);
    let health = child.wait().map(|s| s.code()).ok().flatten().unwrap_or(1);
    if health != 0 {
        tracing::error!(code = health, "the core ended with a failure");
    } else {
        tracing::info!("lost the core");
    }
    match outcome {
        // the turn's final event was seen: its mapped code is the answer
        Some(code) => code,
        // the pipe ended before the turn settled --- a usage error (nothing on
        // stdout), a crash, a mismatched pair: the child's own status is all
        // the outcome there is, and 0 would lie about a failed run
        None => {
            if health == 0 {
                1
            } else {
                health
            }
        }
    }
}

/// the one-turn pump: wait for the first prompt, send the text as one line,
/// then pump events to stderr (`main` switched `output`'s sink there) and
/// answer the gates until the turn's final event --- the session's `Bye`, or
/// the core back at its prompt (this side never submits again). At that final
/// event the pipe closes (the exit signal, wherever the core is blocked) and
/// the rest of the wire drains: the core answers the hang-up (a blocked gate
/// reads EOF, the session ends), says its `Bye` and exits. `Some(code)` is
/// the turn's outcome; `None` says the pipe ended first
fn pump(child: &mut Child, text: &str) -> Option<i32> {
    let mut stdin = Some(child.stdin.take().expect("child stdin, just piped"));
    let stdout = BufReader::new(child.stdout.take().expect("child stdout, just piped")).lines();
    let mut first = true;
    let mut sent = false;
    let mut outcome = Outcome::default();
    for line in stdout {
        let Ok(line) = line else { break }; // the pipe died; the outcome stands
        if first {
            first = false;
            // the pair must speak the same protocol; a mismatched pair (an
            // old child under a new parent, say) fails loudly instead of
            // drawing garbage
            if !speaks_our_protocol(&line) {
                eprintln!("{}", mismatch(&line));
                tracing::error!("the core does not speak our protocol");
                return None;
            }
            continue;
        }
        if !sent {
            // the submission waits for the core to ask; the reply is the text
            // as one protocol line, whatever a human would have typed
            if serde_json::from_str::<GateRequest>(&line)
                .is_ok_and(|g| matches!(g, GateRequest::Prompt { .. }))
            {
                sent = true;
                let reply = serde_json::to_string(&GateReply::Line {
                    text: text.to_string(),
                    editor_context: None,
                    shell: None,
                    origin: None,
                    reminder: None,
                    by: None,
                    mail_ids: Vec::new(),
                })
                .expect("line reply serialises");
                let _ = writeln!(stdin.as_mut().expect("live until the end"), "{reply}");
                let _ = stdin.as_mut().expect("live until the end").flush();
            }
            continue;
        }
        if outcome.observe(&line) {
            // the turn is over: the pipe close is the exit --- no quit reply
            stdin = None;
        }
        match (&stdin, is_gate(&line)) {
            // a gate needs an answer before the core moves; anything else
            // draws. Unknown types are skipped inside the TUI, per protocol
            (Some(_), true) => {
                let reply = gate_line(&line);
                let _ = writeln!(stdin.as_mut().expect("live until the end"), "{reply}");
                let _ = stdin.as_mut().expect("live until the end").flush();
            }
            (Some(_), false) => event_line(&line),
            // past the turn: draw what the hang-up's own ending sends (the
            // `Bye`), answer nothing
            (None, _) => event_line(&line),
        }
    }
    outcome.done_then()
}

/// the turn's outcome, read off the events as they pass: the last of them that
/// says anything wins --- an `answer` means 0 (it clears an earlier gate
/// decline's note), a failure notice means 1, `[interrupted]` means 130. A
/// shell escape is not a turn: this side runs it at the `shell` gate, draws
/// its exit-code note and moves nothing. The turn's final event is the session's `Bye`, or the core
/// back at its prompt: this side never submits a second time, so a re-prompt
/// means the turn ended without announcing itself (`$exit N`, `/quit`)
#[derive(Default)]
struct Outcome {
    code: i32,
    over: bool,
}

impl Outcome {
    /// observe one line; true when the turn's final event has passed
    fn observe(&mut self, line: &str) -> bool {
        if self.over {
            return true;
        }
        let Ok(event) = serde_json::from_str::<Event>(line) else {
            return false;
        };
        match event {
            Event::Answer { .. } => self.code = 0,
            Event::Notice { text, .. } => {
                if text == "Bye" {
                    self.over = true;
                } else if text == "[interrupted]" {
                    self.code = 130;
                } else if is_failure(&text) {
                    self.code = 1;
                }
            }
            _ => {
                if serde_json::from_str::<GateRequest>(line)
                    .is_ok_and(|g| matches!(g, GateRequest::Prompt { .. }))
                {
                    self.over = true;
                }
            }
        }
        self.over
    }

    /// the turn's outcome once the drained pipe has ended it: `None` when the
    /// final event never came (the child's health decides at the caller)
    fn done_then(&self) -> Option<i32> {
        self.over.then_some(self.code)
    }
}

/// the failure reports of a turn, as the core spells them (model/turn.rs): an
/// api error, a refusal's no-content, a stream cut off --- full stop or
/// mid-tool-call
fn is_failure(text: &str) -> bool {
    text.starts_with("[api error: ")
        || text.starts_with("[the model produced no content: ")
        || text.starts_with("[the model's reply was ")
}

/// one-shot mode's own flag in the user's argv: `Some((rest, text))` with the
/// flag and its value consumed and the rest of the argv kept in order, or a
/// usage message and `None` when the flag names no text. Only the two exact
/// spellings and `--command=TEXT` count; the bundled `-cTEXT` does not (it
/// stays the core's or a future flag's shape)
pub fn take_flag(argv: &[String]) -> Result<Option<(Vec<String>, String)>, String> {
    let mut rest: Vec<String> = Vec::with_capacity(argv.len());
    let mut it = argv.iter().peekable();
    while let Some(a) = it.next() {
        let text = match a.as_str() {
            "-c" | "--command" => match it.peek().map(|a| a.as_str()) {
                Some(text) => {
                    it.next();
                    text
                }
                None => {
                    return Err(format!(
                        "microscope: usage: microscope -c TEXT --- {a} names no text"
                    ))
                }
            },
            a if a.starts_with("--command=") => &a["--command=".len()..],
            _ => {
                rest.push(a.clone());
                continue;
            }
        };
        for kept in it {
            rest.push(kept.clone());
        }
        return Ok(Some((rest, text.to_string())));
    }
    Ok(None)
}

/// a one-shot argv without a conversation NAME gets `-`: see the module docs
/// for why a nameless one-shot starts fresh. Microscope's grammar for the
/// one-shot is NAME-first (stated in the help line): the first token is the
/// NAME when it is not flag-shaped; anything after the `-c` flag is the
/// flag's own business. `-` itself already means a new conversation
pub fn with_default_name(rest: &[String]) -> Vec<String> {
    let named = rest.first().is_some_and(|a| {
        let b = a.as_bytes();
        !(b.len() > 1 && b[0] == b'-')
    });
    if named {
        rest.to_vec()
    } else {
        let mut full = vec!["-".to_string()];
        rest.iter().for_each(|a| full.push(a.clone()));
        full
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_once_flag_consumes_its_value_and_keeps_the_rest() {
        let (rest, text) = take_flag(&argv(&["-c", "hello", "my-convo"]))
            .unwrap()
            .unwrap();
        assert_eq!(text, "hello");
        assert_eq!(rest, ["my-convo"]);
        let (rest, text) = take_flag(&argv(&["my-convo", "--command", "go"]))
            .unwrap()
            .unwrap();
        assert_eq!(text, "go");
        assert_eq!(rest, ["my-convo"]);
        let (rest, text) = take_flag(&argv(&["--command=inline"])).unwrap().unwrap();
        assert_eq!(text, "inline");
        assert!(rest.is_empty());
        assert!(take_flag(&argv(&["my-convo"])).unwrap().is_none());
    }

    #[test]
    fn a_nameless_once_gets_a_fresh_conversation() {
        assert_eq!(with_default_name(&argv(&[])), argv(&["-"]));
        assert_eq!(
            with_default_name(&argv(&["-p", "x"])),
            argv(&["-", "-p", "x"])
        );
        assert_eq!(with_default_name(&argv(&["my-convo"])), argv(&["my-convo"]));
        assert_eq!(with_default_name(&argv(&["-"])), argv(&["-"]));
        assert_eq!(
            with_default_name(&argv(&["2026-10-21"])),
            argv(&["2026-10-21"])
        );
    }

    #[test]
    fn a_once_flag_without_its_text_is_a_usage_error() {
        assert!(take_flag(&argv(&["-c"])).is_err());
        assert!(take_flag(&argv(&["--command"])).is_err());
    }

    /// the outcome mapping, straight off the wire lines
    #[test]
    fn the_turn_outcome_maps_from_the_events() {
        let mut o = Outcome::default();
        assert!(!o.observe(
            r#"{"type":"tool-banner","name":"RUN SHELL","args":"x","attention":"plain"}"#
        ));
        o.observe(r#"{"type":"approval-declined","command":"brew upgrade"}"#); // a decline alone is not the end
        o.observe(r#"{"type":"answer","text":"fine"}"#);
        assert_eq!(o.code, 0);
    }

    #[test]
    fn failure_and_interrupt_notices_map_their_codes() {
        let mut o = Outcome::default();
        o.observe(r#"{"type":"notice","text":"[api error: overloaded]","voice":"plain","blank_after":false,"separate":true}"#);
        assert_eq!(o.code, 1);
        let mut o = Outcome::default();
        o.observe(r#"{"type":"notice","text":"[the model produced no content: refusal]","voice":"plain","blank_after":false,"separate":true}"#);
        assert_eq!(o.code, 1);
        let mut o = Outcome::default();
        o.observe(r#"{"type":"notice","text":"[the model's reply was cut off mid-stream, retry]","voice":"plain","blank_after":false,"separate":true}"#);
        assert_eq!(o.code, 1);
        let mut o = Outcome::default();
        o.observe(r#"{"type":"notice","text":"[interrupted]","voice":"plain","blank_after":false,"separate":true}"#);
        assert_eq!(o.code, 130);
        // an ordinary notice moves nothing
        let mut o = Outcome::default();
        o.observe(r#"{"type":"notice","text":"[exit code 4]","voice":"harness","blank_after":false,"separate":true}"#);
        assert_eq!(o.code, 0);
    }

    #[test]
    fn the_final_event_is_bye_or_a_fresh_prompt() {
        let mut o = Outcome::default();
        o.observe(r#"{"type":"answer","text":"x"}"#);
        assert!(o.observe(r#"{"type":"notice","text":"Bye","voice":"harness","blank_after":false,"separate":true}"#));
        // a fresh prompt after the submission is final too (an unannounced end)
        let mut o = Outcome::default();
        assert!(!o.observe(r#"{"type":"answer","text":"x"}"#));
        assert!(o.observe(r#"{"type":"prompt","percent":0,"provider":"p","conversation":"c","cache_expires_at":null}"#));
        // a non-prompt gate is not the end: it is answered and the turn goes on
        let mut o = Outcome::default();
        assert!(!o.observe(r#"{"type":"approve","command":"ls","detail":""}"#));
    }
}
