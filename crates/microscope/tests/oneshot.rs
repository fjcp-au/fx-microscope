//! One-shot mode (`microscope -c TEXT`). The harness is this crate's `microscope` binary; the core is the testkit's
//! found one, pinned as `MICROSCOPE_CORE`. The run is always piped here (a
//! test has no terminal), so every gate but `shell` reads as EOF --- the
//! fail-closed policy a real terminal's `-c` only improves on; a `$`/`$$`
//! line runs here, at the `shell` gate (the core never runs one).

use std::io::Write;
use std::process::Stdio;

use microscope_testkit::{core_bin, typed_content, Env};
use serde_json::{json, Value};

/// the terminal's SGR sequences, for asserts on plain text
fn strip_sgr(text: &str) -> String {
    regex::Regex::new("\\x1b\\[[0-9;]*m")
        .unwrap()
        .replace_all(text, "")
        .into_owned()
}

/// the harness under test: `microscope -c TEXT` in the test microspace, its
/// core pinned, stdin a pipe (closed after whatever `input` was given)
fn oneshot(env: &Env, args: &[&str], input: &str) -> Run {
    let mut cmd = env.command(env!("CARGO_BIN_EXE_microscope"));
    cmd.args(args)
        .env("MICROSCOPE_CORE", core_bin())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn microscope");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap(); // dropped: the pipe closes
    let out = child.wait_with_output().expect("wait");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    /// stdout is protocol-free in one-shot mode; the transcript is stderr,
    /// SGR-stripped and normalised for asserts
    fn drawn(&self, env: &Env) -> String {
        env.norm(&strip_sgr(&self.stderr))
    }
}

/// the model requests' last message, per request (the request bodies in order)
fn last_message(bodies: &[Value]) -> Vec<Value> {
    bodies
        .iter()
        .map(|b| {
            b["messages"]
                .as_array()
                .and_then(|m| m.last().cloned())
                .unwrap_or(Value::Null)
        })
        .collect()
}

#[test]
fn one_shot_runs_one_turn_and_exits() {
    let env = Env::new();
    env.model.script(json!([
        {"tools": [{"id": "t1", "name": "read-file", "args": {"path": "x.txt"}},
                   {"id": "t2", "name": "run-shell", "args": {"unsandboxed": true, "command": "echo hi"}}]},
        {"text": "fine"},
    ]));
    let r = oneshot(&env, &["-c", "hello, how are you"], "");
    assert_eq!(r.code, 0, "\nSTDOUT<{}>\nSTDERR<{}>", r.stdout, r.stderr);
    // stdout carried no protocol and no drawing: it is a clean pipe
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    let drawn = r.drawn(&env);
    assert!(drawn.contains("fine"), "{drawn}");
    assert!(
        drawn.contains("[approval declined --- no terminal to ask on: "),
        "{drawn}"
    );
    assert!(drawn.contains("Bye"), "{drawn}");
    // the whole run went to the model, tool calls included, the text as typed
    let b = last_message(
        &env.model
            .requests()
            .iter()
            .map(|q| q["body"].clone())
            .collect::<Vec<_>>(),
    );
    assert_eq!(b[0]["role"], "user");
    assert_eq!(typed_content(&b[0]), "hello, how are you");
    assert_eq!(b.len(), 2); // the second request carries the tool results' turn
    assert!(env.log_events().iter().any(|e| e == "human-input"));
}

#[test]
fn one_shot_exit_code_reflects_the_turn() {
    // a failed turn (the model's stream errors) maps to 1
    let env = Env::new();
    env.model.script(json!([{"status": 500}]));
    let r = oneshot(&env, &["--command", "go"], "");
    assert_eq!(r.code, 1, "{}", r.drawn(&env));
    assert!(r.drawn(&env).contains("[api error"), "{}", r.drawn(&env));

    // an interrupt cuts the request: the turn ends interrupted, 130
    let env = Env::new();
    env.model.script(json!([{"sleep": 30, "text": "too late"}]));
    let mut cmd = env.command(env!("CARGO_BIN_EXE_microscope"));
    cmd.args(["-c", "go"])
        .env("MICROSCOPE_CORE", core_bin())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn microscope");
    child.stdin.take().unwrap().write_all(b"").unwrap();
    // the request is out; SIGINT reaches the harness, which forwards it
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while env.model.requests().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the request never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let out = child.wait_with_output().expect("wait");
    assert_eq!(
        out.status.code(),
        Some(130),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let drawn = env.norm(&strip_sgr(&String::from_utf8_lossy(&out.stderr)));
    assert!(drawn.contains("[interrupted]"), "{drawn}");
}

#[test]
fn one_shot_takes_slash_and_shell_lines() {
    // /version is a notice on the wire; the turn's outcome is still none
    let env = Env::new();
    let r = oneshot(&env, &["-c", "/version"], "");
    assert!(
        r.drawn(&env).contains("fx-microharness v"),
        "{}",
        r.drawn(&env)
    );
    assert_eq!(r.code, 0);

    // the `$` escape crosses the shell gate and runs here: its exit code
    // draws, but a shell escape is not a turn --- no exit-code mapping (the
    // run ends at the re-prompt, unannounced)
    let r = oneshot(&env, &["-c", "$exit 7"], "");
    assert_eq!(r.code, 0, "{}", r.drawn(&env));
    assert!(
        r.drawn(&env).contains("exit code 7") && !r.drawn(&env).contains("[exit code"),
        "{}",
        r.drawn(&env)
    );

    // /quit before any turn: nothing goes to the model
    let env = Env::new();
    let r = oneshot(&env, &["-c", "/quit"], "");
    assert_eq!(r.code, 0);
    assert!(env.model.requests().is_empty());
}

#[test]
fn one_shot_double_dollar_runs_here_and_ends() {
    // the $$ escape runs here, at the shell gate, and its transcript goes
    // back to the core to file; the run ends at the re-prompt
    let env = Env::new();
    let r = oneshot(&env, &["-c", "$$echo hi"], "");
    assert_eq!(r.code, 0, "{}", r.drawn(&env));
    let drawn = r.drawn(&env);
    assert!(drawn.contains("hi"), "{drawn}");
    // the core's words: "added to the conversation" (older), "added to the agent's conversation"
    assert!(drawn.contains("conversation"), "{drawn}");
    assert!(drawn.contains("added to the"), "{drawn}");
    assert!(env.model.requests().is_empty());
}

#[test]
fn one_shot_argv_rides_along() {
    // the rest of the argv reaches the core: a named conversation is created
    // and the -c text lands in it
    let env = Env::new();
    env.model.script(json!([{"text": "ok"}]));
    let r = oneshot(&env, &["-c", "remember this", "-"], "");
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let convo = env
        .conversations()
        .into_iter()
        .last()
        .expect("a conversation was made");
    assert!(convo
        .as_array()
        .expect("messages")
        .iter()
        .any(|m| m["role"] == "user" && typed_content(m) == "remember this"));
}

#[test]
fn one_shot_without_a_name_starts_a_fresh_conversation() {
    // a bare core launch would resume the most recently active
    // conversation; a nameless one-shot gets `-`, a fresh one, instead
    let env = Env::new();
    env.model.script(json!([{"text": "ok"}]));
    let r = oneshot(&env, &["-c", "no name given"], "");
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let convo = env
        .conversations()
        .into_iter()
        .last()
        .expect("a conversation was made");
    assert!(convo
        .as_array()
        .expect("messages")
        .iter()
        .any(|m| m["role"] == "user" && typed_content(m) == "no name given"));
}
