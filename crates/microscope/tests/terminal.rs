//! The genuinely-terminal tests: the prompt's echo over a pty, ^D/^C at the
//! gates, and the OSC 2 tab-title activity feed. These need a real
//! pseudo-terminal because the answer is the line editor's, not the wire's. The core is the testkit's found binary; the drawing front end is
//! this crate's `microscope` binary, spawned as `MICROSCOPE_CORE`'s child.

use std::path::Path;
use std::time::Duration;

use microscope_testkit::{core_bin, screen, typed_content, Env, Pty, PTY_ROWS};
use serde_json::{json, Value};

/// the drawing front end under test, its core pinned to the found one
fn pty(env: &Env, args: &[&str]) -> Pty {
    let mut cmd = env.command(env!("CARGO_BIN_EXE_microscope"));
    cmd.args(args)
        .env("TERM", "xterm")
        .env("MICROSCOPE_CORE", core_bin());
    Pty::spawn(cmd)
}

/// the activity of every OSC 2 title the session painted
fn titles(output: &str) -> Vec<&'static str> {
    let re =
        regex::Regex::new("\x1b\\]2;(\u{2753}|\u{1f319}|\u{23f8}\u{fe0f}|\u{23f3}|\u{1f6d1}) ")
            .unwrap();
    re.captures_iter(output)
        .map(|c| match &c[1] {
            "\u{2753}" => "idle",
            // the core's asleep icon: a moon now, a pause button before
            "\u{1f319}" | "\u{23f8}\u{fe0f}" => "away",
            "\u{23f3}" => "working",
            _ => "approval",
        })
        .collect()
}

/// drive a pty session through `inputs` (each answered by a prompt), then ^D
fn title_session(env: &Env, inputs: &[&str]) -> String {
    let mut t = pty(env, &[]);
    let mut seen = t.expect(r"ms \[fake[^\n]*\] > ");
    for input in inputs {
        t.send(&format!("{input}\r"));
        seen += &t.expect(r"ms \[fake[^\n]*\] > ");
    }
    t.send("\x04");
    seen += &t.expect("Bye");
    assert_eq!(t.wait(), 0);
    seen
}

#[test]
fn ctrl_d_at_the_gate_quits() {
    let env = Env::new();
    let mut t = pty(&env, &[]);
    t.expect(r"ms \[fake");
    t.send("\x04");
    t.expect("Bye");
    assert_eq!(t.wait(), 0);
}

/// the default prompt: the conversation's start time, its `agent-` name
/// (newer cores), or `new-agent` (a fresh conversation of core 3.86 and
/// later), then the context use
const PROMPT: &str = r"ms \[fake ((agent-)?\d{6}|new-agent) @ \d+%\] > ";

#[test]
fn multi_line_prompt_shows_marker() {
    // continuation lines are prompted with the '>>' marker, then the normal prompt returns
    let env = Env::new();
    env.model.script(json!([{"text": "got it"}]));
    let mut t = pty(&env, &[]);
    t.expect(PROMPT);
    t.send(">>x\r");
    t.expect(">>\x1b\\[0m "); // the block's marker prompt (the echo of '>>x' carries no reset)
    t.send("EOF\r");
    t.expect("got it");
    t.expect(PROMPT);
    t.send("\x04");
    assert_eq!(t.wait(), 0);
}

#[test]
fn prompt_shows_the_conversation_name() {
    // a resumed conversation's ID names its start time; the prompt template
    // renders it (the template's token the core substitutes) — here just the
    // fresh-conversation shape the template draws
    let env = Env::new();
    let mut t = pty(&env, &[]);
    t.expect(PROMPT);
    t.send("\x04");
    assert_eq!(t.wait(), 0);
}

#[test]
fn bye_on_keyboard_interrupt() {
    // ^C at the prompt ends the session with the same Bye
    let env = Env::new();
    let mut t = pty(&env, &[]);
    t.expect(r"ms \[fake");
    t.send("\x03");
    t.expect("Bye");
    assert_eq!(t.wait(), 0);
}

#[test]
fn tab_title_tracks_idle_and_working() {
    let env = Env::new();
    env.model.script(json!([{"text": "hello!"}]));
    let out = title_session(&env, &["hi"]);
    assert_eq!(titles(&out), ["idle", "idle", "working", "idle"]); // the extra idle: the startup id repaint
}

#[test]
fn tab_title_goes_away_after_three_blank_enters() {
    let env = Env::new();
    env.model.script(json!([{"text": "hello!"}]));
    let out = title_session(&env, &["", "", "", "", "hi"]);
    assert_eq!(
        titles(&out),
        ["idle", "idle", "idle", "idle", "away", "away", "working", "idle"]
    );
}

#[test]
fn tab_title_away_resets_on_slash_command() {
    let env = Env::new();
    let out = title_session(&env, &["", "", "", "/version"]);
    assert_eq!(titles(&out).last(), Some(&"idle"));
    assert!(titles(&out).contains(&"away"));
}

#[test]
fn blank_enter_with_pending_resend_breaks_the_idle() {
    let env = Env::new();
    env.model
        .script(json!([{"status": 500}, {"status": 500}, {"status": 500}]));
    let out = title_session(&env, &["hi", "", ""]);
    let t = titles(&out);
    assert_eq!(t.iter().filter(|a| **a == "working").count(), 3, "{t:?}");
    assert!(!t.contains(&"away"));
}

// --- the full human-at-the-terminal flows (the harness suite's interactive.rs) ---

#[test]
fn a_human_at_the_terminal() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "w1", "name": "write-file", "args": {"unsandboxed": true, "path": "new.txt", "content": "made by the model\n"}}]},
        {"text": "written"},
        {"text": "got your block"},
        {"tools": [{"id": "a1", "name": "ask-human", "args": {"request": "what colour?"}}]},
        {"text": "thanks"},
        {"sleep": 30, "text": "too late"},
        {"tools": [{"id": "s1", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo first"}}]},
        {"tools": [{"id": "s2", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo second"}}]},
        {"text": "both ran"},
    ]));
    let mut t = pty(&env, &[]);

    t.expect(r"ms \[fake");
    t.send("/version\r");
    t.expect(r"fx-microharness v\d+\.\d+\.\d+");

    // an approval gate; `show` re-asks with the full call
    t.send("write it\r");
    t.expect("WRITE FILE");
    t.expect(r"Approve\? \[y\]es / \[n\]o / \[5\] minutes / \[s\]how");
    t.send("show\r");
    t.expect("full call the gate is asking about");
    t.expect("made by the model");
    t.expect(r"Approve\?");
    t.send("y\r");
    t.expect("written");
    assert_eq!(
        std::fs::read_to_string(env.ms().join("new.txt")).unwrap(),
        "made by the model\n"
    );

    // a multi-line block keeps its indentation
    t.send(">>\r");
    t.expect(">>");
    t.send("line one\r");
    t.send("  indented\r");
    t.send("EOF\r");
    t.expect("got your block");
    let reqs = env.model.requests();
    let block = reqs.last().unwrap()["body"]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(block["role"], "user");
    assert_eq!(typed_content(&block), "\nline one\n  indented");

    // ask-human: the reply becomes the tool result
    t.send("ask me\r");
    t.expect("ASK:");
    t.expect("your reply becomes the tool result");
    t.send("blue\r");
    t.send("EOF\r");
    t.expect("thanks");
    let reqs = env.model.requests();
    assert_eq!(
        reqs.last().unwrap()["body"]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["content"],
        "blue"
    );

    // ctrl-C interrupts a stalled request
    t.send("slow one\r");
    std::thread::sleep(Duration::from_secs(1));
    t.send("\x03");
    t.expect(r"\[interrupted\]");

    // bare Enter resends; the 5-minute pass skips the second gate
    t.send("\r");
    t.expect("RUN SHELL");
    t.expect(r"Approve\?");
    t.send("5: go ahead\r");
    let seen = t.expect("both ran");
    assert!(!seen.contains("Approve?"), "a second gate appeared: {seen}");

    // ctrl-D quits cleanly and the history is saved
    // ^D typed before the editor is up meets the cooked tty, which takes it as
    // end-of-file and never delivers it: wait for the prompt
    t.expect(r"\] > ");
    t.send("\x04");
    t.expect("Bye");
    assert_eq!(t.wait(), 0);
    let history = std::fs::read_to_string(env.state_dir().join("readline-history")).unwrap();
    assert!(history.contains("write it"));
}

/// the history carries across sessions: a line typed in one session is the
/// next session's first Up arrow (the regression: the history was loaded
/// before the core's hello named its file, so it never loaded)
#[test]
fn the_next_session_recalls_the_last_ones_lines() {
    let env = Env::new();
    let mut t = pty(&env, &[]);
    t.expect(r"ms \[fake[^\n]*\] > ");
    t.send("/version\r");
    t.expect(r"fx-microharness v\d+\.\d+\.\d+");
    t.expect(r"ms \[fake[^\n]*\] > ");
    t.send("\x04");
    t.expect("Bye");
    assert_eq!(t.wait(), 0);

    let mut t = pty(&env, &[]);
    t.expect(r"ms \[fake[^\n]*\] > ");
    t.send("\x1b[A");
    t.expect("/version");
    t.send("\r");
    t.expect(r"fx-microharness v\d+\.\d+\.\d+");
    t.expect(r"ms \[fake[^\n]*\] > ");
    t.send("\x04");
    t.expect("Bye");
    assert_eq!(t.wait(), 0);
    assert!(env.model.requests().is_empty());
}

/// lines that reach the terminal together (typed ahead, or pasted) are all
/// kept: the line editor's read-ahead carries over to the next prompt
#[test]
fn typed_ahead_lines_are_not_lost() {
    let env = Env::new();
    env.model
        .script(json!([{"text": "got the block"}, {"text": "and the next"}]));
    let mut t = pty(&env, &[]);
    t.expect(r"\] > ");
    // one write: every line arrives in the same read
    t.send(">>\rline one\r  indented\rEOF\rafter the block\r");
    t.expect("got the block");
    t.expect("and the next");
    let messages = env.model.requests();
    assert_eq!(
        typed_content(
            messages[0]["body"]["messages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
        ),
        "\nline one\n  indented"
    );
    assert_eq!(
        typed_content(
            messages[1]["body"]["messages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
        ),
        "after the block"
    );
    t.expect(r"\] > ");
    t.send("\x04");
    assert_eq!(t.wait(), 0);
}

/// paste `lines` into a `>>` block as the terminal would: wrapped in the
/// bracketed-paste markers when the session last turned that mode on, as
/// plain lines when it last turned it off; then EOF. What the screen shows
/// once the answer is in, and what the model was sent
fn paste_into_a_block(lines: &[String]) -> (Vec<String>, String) {
    let env = Env::new();
    env.model.script(json!([{"text": "got the paste"}]));
    let mut t = pty(&env, &[]);
    let mut seen = t.expect(r"\] > ");
    t.send(">>\r");
    seen += &t.expect(">>\x1b\\[0m ");
    let bracketed = seen
        .rfind("\x1b[?2004h")
        .map(|on| seen.rfind("\x1b[?2004l").is_none_or(|off| on > off))
        .unwrap_or(false);
    let paste = lines.join("\r");
    if bracketed {
        t.send(&format!("\x1b[200~{paste}\x1b[201~\rEOF\r"));
    } else {
        t.send(&format!("{paste}\rEOF\r"));
    }
    seen += &t.expect("got the paste");
    seen += &t.expect(r"\] > ");
    t.send("\x04");
    assert_eq!(t.wait(), 0);
    let messages = env.model.requests();
    let sent = typed_content(
        messages[0]["body"]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
    )
    .to_string();
    (screen(&seen), sent)
}

/// each pasted line shows exactly once on the screen (scrolled-off rows
/// included), on its own `>>` row, and the block is sent once, unchanged
fn assert_pasted_once(count: usize) {
    let lines: Vec<String> = (1..=count).map(|n| format!("pasted line {n:03}")).collect();
    let (shown, sent) = paste_into_a_block(&lines);
    assert_eq!(sent, format!("\n{}", lines.join("\n")));
    for line in &lines {
        let rows: Vec<&String> = shown
            .iter()
            .filter(|row| row.contains(line.as_str()))
            .collect();
        assert_eq!(
            rows.len(),
            1,
            "{line:?} is shown {} times:\n{}",
            rows.len(),
            shown.join("\n")
        );
        assert_eq!(rows[0], &format!(">> {line}"), "{}", shown.join("\n"));
    }
}

/// a few lines pasted into `>>` mode show once and are sent once
#[test]
fn a_short_paste_into_a_block_shows_once() {
    assert_pasted_once(3);
}

/// a paste taller than the window too: as one editor buffer it would be
/// repainted from the window's top row, its first rows already scrolled off,
/// so drawn twice
#[test]
fn a_paste_taller_than_the_window_into_a_block_shows_once() {
    assert_pasted_once(PTY_ROWS + 20);
}

/// ...but a keystroke typed before an approval gate was on screen never
/// answers it, even one the line editor had already read ahead
#[test]
fn typed_ahead_y_never_answers_an_approval_gate() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "s1", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo ran"}}]},
        {"text": "ok"},
    ]));
    let mut t = pty(&env, &[]);
    t.expect(r"\] > ");
    t.send("go\ry\r");
    t.expect(r"Approve\? \[y\]es / \[n\]o / \[5\] minutes / \[s\]how");
    std::thread::sleep(Duration::from_millis(500));
    let seen = t.drain(Duration::from_millis(300));
    assert!(
        !seen.contains("ran"),
        "the stale y approved the call: {seen}"
    );
    t.send("n\r");
    t.expect("ok");
    t.expect(r"\] > ");
    t.send("\x04");
    assert_eq!(t.wait(), 0);
}

// --- what a session writes to its log ---

/// a test that can't run here skips with a note; under CI (GitHub sets `CI`) a skip is a failure
fn skip(why: &str) {
    assert!(
        std::env::var_os("CI").is_none(),
        "a test must not skip under CI: {why}"
    );
    eprintln!("skipped: {why}");
}

/// every session-log event in the state dir: the harness writes them as
/// `event: <kind> {json}` lines of its plain logs (debug level), each read back
/// as its fields plus an `event` name
fn records(state_dir: &Path) -> Vec<Value> {
    let mut files: Vec<_> = std::fs::read_dir(state_dir.join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "log")
                && p.file_name().is_some_and(|n| n != "current.log")
        })
        .collect();
    files.sort(); // a file's name is the time of its first line
    let mut rows = Vec::new();
    for p in files {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        for line in text.lines() {
            let Some((_, rest)) = line.split_once("event: ") else {
                continue;
            };
            let (kind, json) = rest.split_once(' ').unwrap_or((rest, "{}"));
            let mut row: Value = serde_json::from_str(json).unwrap_or_else(|_| json!({}));
            row["event"] = json!(kind);
            rows.push(row);
        }
    }
    rows
}

fn of<'a>(rows: &'a [Value], event: &str) -> Vec<&'a Value> {
    rows.iter().filter(|r| r["event"] == event).collect()
}

#[test]
fn human_input_and_decisions_are_logged() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "s1", "name": "run-shell", "args": {"unsandboxed": true, "command": "rm -rf /"}}]},
        {"tools": [{"id": "a1", "name": "ask-human", "args": {"request": "why?"}}]},
        {"text": "thanks"},
    ]));
    let mut t = pty(&env, &[]);
    t.expect(r"ms \[fake");
    t.send("fix the bug\r");
    t.expect(r"Approve\? \[y\]es / \[n\]o / \[5\] minutes / \[s\]how");
    t.send("n\r");
    t.expect("your reply becomes the tool result");
    t.send("because tests\r");
    t.send("EOF\r");
    t.expect("thanks");
    t.send("/quit\r");
    assert_eq!(t.wait(), 0);
    let rows = records(&env.state_dir());
    let decisions = of(&rows, "human-decision");
    assert_eq!(decisions.len(), 2);
    assert_eq!(
        (&decisions[0]["gate"], &decisions[0]["answer"]),
        (&json!("approve"), &json!("n"))
    );
    assert!(
        decisions[0]["subject"]
            .as_str()
            .unwrap()
            .contains("rm -rf /"),
        "{:?}",
        decisions[0]
    );
    // a question's text and answer are conversation, not log: only the gate is named
    assert_eq!(decisions[1]["gate"], "question", "{:?}", decisions[1]);
}

#[test]
fn user_prompt_text_is_logged_by_the_repl() {
    let env = Env::new();
    env.model.script(json!([{"text": "ok"}]));
    let mut t = pty(&env, &[]);
    t.expect(r"ms \[fake");
    t.send("do the thing\r");
    t.expect("ok");
    t.expect(r"ms \[fake");
    t.send("/quit\r");
    assert_eq!(t.wait(), 0);
    let rows = records(&env.state_dir());
    // the log keeps each line's size, never its text
    let typed: Vec<u64> = of(&rows, "human-input")
        .iter()
        .map(|r| r["bytes"].as_u64().unwrap())
        .collect();
    assert_eq!(typed, ["do the thing".len() as u64, "/quit".len() as u64]); // everything typed, quit included
}

/// the prompt and tab-title templates' every token renders (no `{TOKEN}` leaks
/// through), and the config that names them draws no unknown-token warning
#[test]
fn prompt_and_tab_title_tokens_parity_with_the_renderers() {
    let env = Env::new();
    let prompt_tokens: Vec<&str> = microscope::ask::substitutions(0, "", "", None)
        .iter()
        .map(|(t, _)| *t)
        .collect();
    let config = env
        .default_global_config()
        .replace(
            "prompt = \"{CWD-NAME} [{PROVIDER} {CONVO-TIME} @ {CONTEXT-USED}] > \"",
            &format!(
                "prompt = \"P<{}>P \"",
                prompt_tokens
                    .iter()
                    .map(|t| format!("{{{t}}}"))
                    .collect::<Vec<_>>()
                    .join("|")
            ),
        )
        .replace(
            "template = \"{ACTIVITY} {PROVIDER} -> {CONVO-ID}\"",
            "template = \"T<{ACTIVITY} {PROVIDER} -> {CONVO-ID}>T\"",
        );
    assert!(
        config.contains("P<{APP}|") && config.contains("T<"),
        "{config}"
    );
    env.write_global_config(&config);
    let mut t = pty(&env, &[]);
    let seen = t.expect(r">P ");
    // no startup warning about unknown tokens: the config knows every token it is given
    assert!(!seen.contains("unknown"), "{seen}");
    let prompt = between(&seen, "P<", ">P");
    assert!(
        !prompt.contains('{'),
        "an unrendered prompt token: {prompt:?}"
    );
    // {APP} is the pinned microprotocol's APP_NAME, rendered on this side
    assert!(
        prompt.contains(&format!("{}|mica|v", microprotocol::APP_NAME))
            && prompt.contains("|fake|"),
        "{prompt:?}"
    );
    let title = between(&seen, "\x1b]2;T<", ">T");
    assert!(!title.contains('{'), "an unrendered title token: {title:?}");
    // the title table is private: the parity is that its tokens render (the
    // idle icon, the provider) with no `{TOKEN}` leak and no unknown warning
    assert!(title.contains("❓") && title.contains("fake"), "{title:?}");
    t.send("\x04");
    t.drain(Duration::from_millis(300));
}

/// the text between `open` and `close` in `seen`
fn between<'a>(seen: &'a str, open: &str, close: &str) -> &'a str {
    let start = seen.split(open).nth(1).unwrap_or("");
    start.split(close).next().unwrap_or("")
}

// --- the terminal's tool gates ---

/// a session at the prompt, ready to type
fn interactive(env: &Env) -> Pty {
    let mut t = pty(env, &[]);
    t.expect(r"ms \[fake");
    t
}

/// Ctrl-D at the prompt: a clean exit
fn quit(t: &mut Pty) {
    t.expect(r"ms \[fake");
    t.send("\x04");
    t.expect("Bye");
    assert_eq!(t.wait(), 0);
}

/// every tool message of the last conversation, in order
fn tool_results(env: &Env) -> Vec<String> {
    let convos = env.conversations();
    let last = convos.last().expect("a conversation");
    last.as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap().to_string())
        .collect()
}

/// an unsandboxed run-shell approved, declined, and declined by Enter: the
/// real y/N at the terminal
#[test]
fn unsandboxed_run_shell_at_the_terminal() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "s1", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo approved-ran"}}]},
        {"tools": [{"id": "s2", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo nope"}}]},
        {"tools": [{"id": "s3", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo enter"}}]},
        {"text": "all asked"},
    ]));
    let mut t = interactive(&env);
    t.send("go\r");
    t.expect(r"Approve\? \[y\]es / \[n\]o / \[5\] minutes / \[s\]how");
    t.send("y\r");
    t.expect(r"Approve\?");
    t.send("n\r");
    t.expect(r"Approve\?");
    t.send("\r"); // [y/N]: Enter = no
    t.expect("all asked");
    quit(&mut t);
    let results = tool_results(&env);
    assert!(results[0].contains("approved-ran"), "{results:?}");
    assert_eq!(
        results[1..],
        [
            "user declined to run this command",
            "user declined to run this command"
        ]
    );
}

/// Ctrl-C at the y/N cuts the call short: the model hears it was aborted
#[test]
fn ctrl_c_at_the_gate_aborts_the_call() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "s1", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo never"}}]},
        {"text": "understood"},
    ]));
    let mut t = interactive(&env);
    t.send("go\r");
    t.expect(r"Approve\?");
    t.send("\x03");
    t.expect("understood");
    quit(&mut t);
    assert_eq!(tool_results(&env), ["aborted by user (CTRL-C)"]);
}

/// ask-human collects lines until EOF; an immediate ^D is the empty answer
#[test]
fn ask_human_reads_lines_until_eof() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "a1", "name": "ask-human", "args": {"request": "why?"}}]},
        {"text": "thanks"},
        {"tools": [{"id": "a2", "name": "ask-human", "args": {"request": "why again?"}}]},
        {"text": "fine"},
        {"tools": [{"id": "a3", "name": "ask-human", "args": {}}]},
        {"text": "noted"},
    ]));
    let mut t = interactive(&env);
    t.send("ask\r");
    t.expect("ASK:");
    t.expect("your reply becomes the tool result");
    t.send("first\r");
    t.send("second\r");
    t.send("EOF\r");
    t.expect("thanks");
    t.send("ask again\r");
    t.expect("your reply becomes the tool result");
    t.send("\x04"); // an immediate EOF: the empty reply
    t.expect("fine");
    t.send("ask with nothing\r");
    t.expect(r"\(no request given\)");
    t.send("EOF\r");
    t.expect("noted");
    quit(&mut t);
    let convos = env.conversations();
    let results: Vec<String> = convos
        .iter()
        .flat_map(|c| c.as_array().unwrap().clone())
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(results, ["first\nsecond", "", ""]);
}

/// a `5` answer opens the pass; the next
/// unsandboxed file tool runs with no y/N
#[test]
fn the_five_minute_pass_skips_the_file_tool_gate() {
    let env = Env::new();
    env.write("ms/note.txt", "one line\n");
    env.model.script(json!([
        {"tools": [{"id": "r1", "name": "read-file", "args": {"unsandboxed": true, "path": "note.txt"}}]},
        {"tools": [{"id": "r2", "name": "read-file", "args": {"unsandboxed": true, "path": "note.txt", "force": true}}]},
        {"text": "both read"},
    ]));
    let mut t = interactive(&env);
    t.send("read twice\r");
    t.expect("READ FILE");
    t.expect(r"Approve\?");
    t.send("5\r");
    let seen = t.expect("both read");
    assert!(!seen.contains("Approve?"), "a second gate appeared: {seen}");
    quit(&mut t);
    let results = tool_results(&env);
    assert!(
        results.len() == 2 && results.iter().all(|r| r.contains("one line")),
        "{results:?}"
    );
}

/// on a terminal: a `$` command takes the terminal's foreground for a group of its own and
/// dies with it; the harness takes the foreground back and keeps reading the
/// terminal (without the reclaim, its next read would stop it with SIGTTIN)
#[test]
fn the_terminal_foreground_is_reclaimed_from_a_dead_shell() {
    if !microscope_testkit::have("zsh") || !microscope_testkit::have("python3") {
        skip("no zsh or python3");
        return;
    }
    let env = Env::new();
    env.write("ms/steal.py", "import os, signal\nsignal.signal(signal.SIGTTOU, signal.SIG_IGN)\nos.setpgid(0, 0)\n\
                             os.tcsetpgrp(0, os.getpgrp())\nprint('escaped-out', os.tcgetpgrp(0) == os.getpgrp())\n");
    env.model.script(json!([{"text": "seen it"}]));
    let mut t = interactive(&env);
    t.send("$ python3 steal.py\r");
    t.expect("escaped-out True"); // it really held the foreground
    t.expect(r"ms \[fake");
    t.send("/version\r");
    t.expect(r"fx-microharness v\d");
    // `$$` keeps the transcript: it becomes the next message
    t.send("$$ echo kept-out; exit 4\r");
    t.expect("kept-out");
    t.expect(r"ms \[fake");
    t.send("look\r");
    t.expect("seen it");
    quit(&mut t);
    let first = env.model.requests()[0]["body"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect::<Vec<_>>();
    assert!(
        first
            .iter()
            .any(|m| m.starts_with("$ echo kept-out; exit 4\nkept-out")
                && m.contains("[exit code 4]")),
        "{first:?}"
    );
}

// --- ^D, everywhere: "end of input here", as in a shell (README, "^D") ---
// (^D on the main prompt's empty line, which quits: `ctrl_d_at_the_gate_quits`)

/// the last message the model was sent, as typed
fn last_typed(env: &Env) -> String {
    let reqs = env.model.requests();
    typed_content(
        reqs.last().unwrap()["body"]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
    )
    .to_string()
}

/// ^D with text on the main prompt's line deletes forward: no quit, no lost draft
#[test]
fn ctrl_d_with_text_at_the_prompt_keeps_the_draft() {
    let env = Env::new();
    env.model.script(json!([{"text": "got the draft"}]));
    let mut t = interactive(&env);
    t.send("xdraft");
    t.send("\x01"); // to the line's start
    t.send("\x04"); // deletes the x
    t.send("\r");
    t.expect("got the draft");
    quit(&mut t);
    assert_eq!(last_typed(&env), "draft");
}

/// ^D on a `>>` block's empty line ends the block, as `EOF` does
#[test]
fn ctrl_d_on_an_empty_block_line_ends_the_block() {
    let env = Env::new();
    env.model.script(json!([{"text": "got the block"}]));
    let mut t = interactive(&env);
    t.send(">>\r");
    t.expect(">>\x1b\\[0m ");
    t.send("one\r");
    t.expect(">>\x1b\\[0m ");
    t.send("\x04");
    t.expect("got the block");
    quit(&mut t);
    assert_eq!(last_typed(&env), "\none");
}

/// ^D with text on a block's line ends that line, then the block
#[test]
fn ctrl_d_with_text_on_a_block_line_ends_the_line_then_the_block() {
    let env = Env::new();
    env.model.script(json!([{"text": "got the block"}]));
    let mut t = interactive(&env);
    t.send(">>\r");
    t.expect(">>\x1b\\[0m ");
    t.send("one\r");
    t.expect(">>\x1b\\[0m ");
    t.send("two");
    t.send("\x04");
    t.expect("got the block");
    quit(&mut t);
    assert_eq!(last_typed(&env), "\none\ntwo");
}

/// ^D at an approval denies (the safe answer): never approves, never quits
#[test]
fn ctrl_d_at_an_approval_denies() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "s1", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo never-ran"}}]},
        {"text": "denied, then"},
    ]));
    let mut t = interactive(&env);
    t.send("go\r");
    t.expect(r"Approve\? \[y\]es / \[n\]o / \[5\] minutes / \[s\]how");
    t.send("\x04");
    let seen = t.expect("denied, then");
    assert!(!seen.contains("Bye"), "the ^D quit: {seen}");
    quit(&mut t);
    assert_eq!(tool_results(&env), ["user declined to run this command"]);
}

/// ^D with text in an ask-human answer ends that line, then the answer
/// (on an empty line, the answer as it stands: `ask_human_reads_lines_until_eof`)
#[test]
fn ctrl_d_with_text_ends_an_ask_human_answer() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "a1", "name": "ask-human", "args": {"request": "why?"}}]},
        {"text": "thanks"},
    ]));
    let mut t = interactive(&env);
    t.send("ask\r");
    t.expect("your reply becomes the tool result");
    t.send("first\r");
    t.send("second");
    t.send("\x04");
    let seen = t.expect("thanks");
    assert!(!seen.contains("Bye"), "the ^D quit: {seen}");
    quit(&mut t);
    assert_eq!(tool_results(&env), ["first\nsecond"]);
}

/// ^D while a turn runs doesn't cut it short (^C is the interrupt) or send
/// anything; it waits with the other typed-ahead keys, and at the next empty
/// prompt it is that prompt's ^D, the quit (the second ^D below quits if it hasn't)
#[test]
fn ctrl_d_while_a_turn_runs_waits_for_the_prompt() {
    let env = Env::new();
    env.model
        .script(json!([{"sleep": 1.5, "text": "the turn finished"}]));
    let mut t = interactive(&env);
    t.send("slow\r");
    t.send("\x04");
    t.expect("the turn finished");
    let after = t.drain(Duration::from_millis(800));
    if !after.contains("Bye") {
        t.send("\x04"); // the queued ^D was dropped: this prompt's own
        t.expect("Bye");
    }
    assert_eq!(t.wait(), 0);
    assert_eq!(env.model.requests().len(), 1);
}

/// a core that re-executes itself (`/restart` without a `restart-requested`
/// harness line) sends its startup lines again mid-stream. The second hello
/// is no protocol error and no end of session; the transcript carries on;
/// nothing goes down the pipe but the answers to gates; the new hello's
/// version and the next prompt's provider show
#[test]
fn a_second_hello_mid_stream_is_a_restart_not_the_end() {
    let env = Env::new();
    let log = env.root.join("received.log");
    let script = env.root.join("fake-core.sh");
    let (ms, history) = (
        env.ms().display().to_string(),
        env.root.join("history").display().to_string(),
    );
    let ui = format!(
        r#"{{"prompt_template":"{{VERSION}} [{{PROVIDER}}] > ","tab_title_template":"","alert_sound":"","microspace":"{ms}","history_file":"{history}","completions":[]}}"#
    );
    let hello = |v: &str| format!(r#"{{"type":"hello","protocol":2,"version":"{v}","ui":{ui}}}"#);
    let prompt = |p: &str| {
        format!(
            r#"{{"type":"prompt","percent":9,"provider":"{p}","conversation":"c","cache_expires_at":null}}"#
        )
    };
    let notice = |t: &str| {
        format!(r#"{{"type":"notice","text":"{t}","voice":"harness","blank_after":true}}"#)
    };
    let body = format!(
        "#!/bin/sh\nlog='{log}'\nsay() {{ printf '%s\\n' \"$1\"; }}\n\
         say '{h1}'\nsay '{n1}'\nsay '{p1}'\nread a; echo \"$a\" >> \"$log\"\n\
         say '{h2}'\nsay '{n2}'\nsay '{p2}'\nread b; echo \"$b\" >> \"$log\"\n",
        log = log.display(),
        h1 = hello("1.97.0"),
        n1 = notice("before the restart"),
        p1 = prompt("prov-one"),
        h2 = hello("1.98.1"),
        n2 = notice("MICA restarted: new release"),
        p2 = prompt("prov-two"),
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let mut cmd = env.command(env!("CARGO_BIN_EXE_microscope"));
    cmd.env("TERM", "xterm").env("MICROSCOPE_CORE", &script);
    let mut t = Pty::spawn(cmd);
    let mut seen = t.expect(r"prov-one");
    assert!(seen.contains("v1.97.0"), "{seen}");
    t.send("/restart new release\r");
    seen = t.expect(r"prov-two");
    assert!(
        seen.contains("MICA restarted: new release") && seen.contains("v1.98.1"),
        "{seen}"
    );
    t.send("carry on\r");
    assert_eq!(t.wait(), 0, "{seen}");
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            r#"{"type":"line","text":"/restart new release"}"#,
            r#"{"type":"line","text":"carry on"}"#
        ]
    );
}

/// a core that says `switch-requested` and exits is followed by a second
/// spawn: the target's stamp as the `NAME`, the old `NAME` and the agent flags
/// gone, the other arguments kept; the first core was told it may switch
/// (`MICA_SWITCH_REQUESTED=1`) and the window shows the second core's session
#[test]
fn a_switch_requested_starts_a_new_core_on_the_target() {
    let env = Env::new();
    let log = env.root.join("spawns.log");
    let script = env.root.join("fake-core.sh");
    let (ms, history) = (
        env.ms().display().to_string(),
        env.root.join("history").display().to_string(),
    );
    let ui = format!(
        r#"{{"prompt_template":"{{PROVIDER}} > ","tab_title_template":"","alert_sound":"","microspace":"{ms}","history_file":"{history}","completions":[]}}"#
    );
    let hello = format!(r#"{{"type":"hello","protocol":2,"version":"1.0.0","ui":{ui}}}"#);
    let prompt = |p: &str| {
        format!(
            r#"{{"type":"prompt","percent":9,"provider":"{p}","conversation":"c","cache_expires_at":null}}"#
        )
    };
    let switch = r#"{"type":"switch-requested","agent":"2026-12-03-140112+0800"}"#;
    let body = format!(
        "#!/bin/sh\necho \"env=$MICA_SWITCH_REQUESTED args=$*\" >> '{log}'\n\
         printf '%s\\n' '{hello}'\n\
         if [ \"$1\" = 2026-12-03-140112+0800 ] || [ \"$2\" = 2026-12-03-140112+0800 ]; then\n\
           printf '%s\\n' '{p2}'; read b; exit 0\n\
         fi\n\
         printf '%s\\n' '{p1}'; read a\n\
         printf '%s\\n' '{switch}'\n",
        log = log.display(),
        p1 = prompt("prov-one"),
        p2 = prompt("prov-two"),
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let mut cmd = env.command(env!("CARGO_BIN_EXE_microscope"));
    cmd.env("TERM", "xterm")
        .env("MICROSCOPE_CORE", &script)
        .args(["--verbose", "--scratch", "old-agent"]);
    let mut t = Pty::spawn(cmd);
    t.expect(r"prov-one");
    t.send("/agent new\r");
    let seen = t.expect(r"prov-two");
    let divider = seen.find("Conversation 2026-12-03-140112+0800");
    assert!(
        divider.is_some_and(|at| at < seen.rfind("prov-two").unwrap()),
        "the divider names the new agent before its prompt: {seen}"
    );
    t.send("bye\r");
    assert_eq!(t.wait(), 0, "{seen}");
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "env=1 args=--verbose --scratch old-agent",
            "env=1 args=--verbose 2026-12-03-140112+0800"
        ]
    );
}
