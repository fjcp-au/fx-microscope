//! Test-only fixtures shared by this workspace's integration and unit tests:
//!
//! - [`Env`]: a throwaway HOME / XDG / microspace, laid out the way the parity
//!   suite's `setup_env.sh` lays it out, wired to a [`FakeModel`].
//! - [`FakeModel`]: a scripted model server speaking both streaming protocols
//!   (`/openai` chat-completions SSE, `/anthropic` messages SSE); every request
//!   it receives is recorded.
//! - [`Pty`]: drive a binary through a pseudo-terminal, expect-style.
//! - [`core_bin`]: the MICA core binary under test (`fx-microharness`), found
//!   above this test binary, in the fx-microharness checkout's dev build, in
//!   ~/.cargo/bin, or at `MICA_CORE_BIN`.
//! - [`core_fixtures`]: the protocol's fixtures, from the fx-microprotocol
//!   checkout or `MICA_FIXTURES_DIR`; [`protocol_catalog`] and
//!   [`protocol_session`] the wire-line files, each from its owner's checkout
//!   (fx-microprotocol, fx-microharness) or beside `MICA_FIXTURES_DIR`;
//!   [`protocol_session_lines`] reads the session at the fx-microharness tag
//!   whose protocol pin matches ours, not at that checkout's head.
//! - The other repositories sit where fx-agents/ puts them ([`MICROPROTOCOL`],
//!   [`MICROHARNESS`]), relative to this one.
//! - [`norm`]: the parity suite's normaliser (roots, stamps, shas, uuids).
//! - [`serial`]/[`Env::enter`]: tests that touch process-wide state (env vars,
//!   the cwd, the frozen config) take one global lock.
//! - [`typed`]/[`typed_content`]: a user message as the human typed it, the
//!   core's appended `[session: ...]` and `[cwd: ...]` lines taken off.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// the global serial lock

static SERIAL: Mutex<()> = Mutex::new(());

/// one test at a time through process-wide state (a panicking test does not
/// poison the rest)
pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// what the human typed, in the message the core sends the model

/// a user message's content without the lines the core appends to it: the
/// `[cwd: ...]` line, and the `[session: ...]` line before it (fx-microharness
/// 1.65.0, its functional design's "session line"); anything else, the typed
/// text included, is left exactly as it is
///
/// The 3.x core wraps its lines in a `<turn-context>` block, before or after
/// the text (or as a block of its own): that block comes off too, with the one
/// newline that joins it to the text (a block after the first starts with a
/// newline), so a typed text's own newlines stay
pub fn typed(content: &str) -> &str {
    let block = Regex::new(r"(?s)<turn-context>\n.*?\n</turn-context>").expect("a valid regex");
    let mut text = content;
    // a block at the end
    if let Some(m) = block.find_iter(text).last().filter(|m| m.end() == text.len()) {
        text = &text[..m.start()];
        text = text.strip_suffix('\n').unwrap_or(text);
    }
    // blocks at the start (a first turn leads with several)
    while let Some(m) = block.find(text).filter(|m| m.start() == 0) {
        text = &text[m.end()..];
        text = text.strip_prefix('\n').unwrap_or(text);
    }
    let notes =
        Regex::new(r"\n\n(?:\[session: [^\n]*\]\n)?\[cwd: [^\n]*\]\z").expect("a valid regex");
    notes.find(text).map_or(text, |m| &text[..m.start()])
}

/// [`typed`] on a JSON message's content (empty when it has no text)
pub fn typed_content(message: &Value) -> &str {
    match &message["content"] {
        Value::String(text) => typed(text),
        // the core now sends the turn's text as content blocks: the first
        // text block is what was typed, a later one is the core's note; a
        // block that is only the core's `<turn-context>` (the first turn
        // leads with one) is not what was typed
        // (a block after the first starts with a newline of its own)
        Value::Array(blocks) => blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| b["text"].as_str().map(|t| (i, t)))
            .find(|(_, t)| !typed(t).is_empty() || t.trim().is_empty())
            .map_or("", |(i, t)| {
                let t = typed(t);
                if i > 0 {
                    t.strip_prefix('\n').unwrap_or(t)
                } else {
                    t
                }
            }),
        _ => "",
    }
}

#[cfg(test)]
mod typed_tests {
    use super::*;

    #[test]
    fn the_core_notes_come_off_and_nothing_else() {
        assert_eq!(typed("hi\n\n[session: fx-microharness v1.65.0 (macos/aarch64), provider fake (fake-model)]\n[cwd: $/]"), "hi");
        assert_eq!(
            typed("\nline one\n  indented\n\n[cwd: $/docs/]"),
            "\nline one\n  indented"
        );
        assert_eq!(typed("as typed"), "as typed");
        // the 3.x core's block, after the text, before it, or alone
        assert_eq!(typed("hi\n<turn-context>\n[now: x]\n[cwd: $/]\n</turn-context>"), "hi");
        assert_eq!(typed("<turn-context>\n[now: x]\n</turn-context>\nhi"), "hi");
        assert_eq!(typed("<turn-context>\n[now: x]\n</turn-context>"), "");
        let blocks = json!({"content": [
            {"type": "text", "text": "<turn-context>\n[now: x]\n</turn-context>"},
            {"type": "text", "text": "typed here"},
        ]});
        assert_eq!(typed_content(&blocks), "typed here");
        // several leading blocks; a block after the first leads its text with a newline
        assert_eq!(
            typed("<turn-context>\n[a]\n</turn-context>\n<turn-context>\n[b]\n</turn-context>\nhi"),
            "hi"
        );
        assert_eq!(typed("\none\n<turn-context>\n[a]\n</turn-context>"), "\none");
        let later = json!({"content": [
            {"type": "text", "text": "<turn-context>\n[a]\n</turn-context>"},
            {"type": "text", "text": "\n\none"},
            {"type": "text", "text": "\n<turn-context>\n[now: x]\n</turn-context>"},
        ]});
        assert_eq!(typed_content(&later), "\none");
        // only a trailing note, after its blank line, is the core's
        assert_eq!(typed("[cwd: $/]"), "[cwd: $/]");
        assert_eq!(typed("a\n\n[cwd: $/]\nmore"), "a\n\n[cwd: $/]\nmore");
        assert_eq!(typed("a\n\n[session: x]"), "a\n\n[session: x]");
        assert_eq!(
            typed_content(&json!({"role": "user", "content": "x\n\n[cwd: $/]"})),
            "x"
        );
        assert_eq!(typed_content(&json!({"role": "user"})), "");
    }
}

// ---------------------------------------------------------------------------
// the agent core under test

/// the microspace pins a live session's environment may hold, which a test's
/// child must not inherit: the old names and the suite-prefixed ones
const LEAKED_MICROSPACE_PINS: [&str; 4] = [
    "MICA_MICROSPACE_ROOT",
    "MICA_MICROSPACE_DOTDIR",
    "FX_AGENTS_MICROSPACE",
    "FX_AGENTS_MICROSPACE_CONFIG",
];

fn strip_leaked_pins(cmd: &mut Command) {
    for leaked in LEAKED_MICROSPACE_PINS {
        cmd.env_remove(leaked);
    }
}

/// the MICA core binary this suite drives, found once: `MICA_CORE_BIN` wins
/// (point it at a fresh build to test what you just changed); else the first
/// `target/debug/fx-microharness` above this test binary --- the co-built
/// workspace's binary, when both projects live in one checkout (found from
/// `tmp/` too, where this workspace builds: `tmp/target/debug/`); else the
/// fx-microharness checkout's own build, in its `tmp/target/debug/` (when
/// the pair are developed side by side); else the installed
/// ~/.cargo/bin/fx-microharness
pub fn core_bin() -> PathBuf {
    static CORE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    CORE.get_or_init(|| {
        if let Some(from_env) = std::env::var_os("MICA_CORE_BIN") {
            let path = PathBuf::from(from_env);
            if path.is_file() {
                return path;
            }
            panic!("MICA_CORE_BIN is set but not a file: {}", path.display());
        }
        let mut dir = std::env::current_exe().ok();
        for _ in 0..8 {
            let Some(ancestor) = dir else { break };
            let candidate = ancestor.join("target/debug/fx-microharness");
            if candidate.is_file() {
                return candidate;
            }
            dir = ancestor.parent().map(Path::to_path_buf);
        }
        let dev_build = checkout(MICROHARNESS).join("tmp/target/debug/fx-microharness");
        if dev_build.is_file() {
            return dev_build;
        }
        let installed = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo/bin/fx-microharness"));
        if installed.as_ref().is_some_and(|p| p.is_file()) {
            return installed.expect("checked above");
        }
        panic!(
            "no fx-microharness core binary found: build the fx-microharness workspace, install it (cargo install --path crates/microharness), or set MICA_CORE_BIN"
        )
    })
    .clone()
}

/// the protocol's fixtures (fx-microprotocol's docs/fixtures/: the example
/// streams and segment files the spec ships), which this side's drawing is
/// tested against: `MICA_FIXTURES_DIR` wins; else the fx-microprotocol
/// checkout's
pub fn core_fixtures() -> PathBuf {
    if let Some(dir) = fixtures_override() {
        return dir;
    }
    let dir = checkout(MICROPROTOCOL).join("docs/fixtures");
    assert!(
        dir.is_dir(),
        "no protocol fixtures at {}: check out fx-microprotocol there, or set MICA_FIXTURES_DIR",
        dir.display()
    );
    dir
}

/// the protocol's catalog (at least one line of every type and inbound verb):
/// fx-microprotocol's docs/protocol-catalog.jsonl, or beside `MICA_FIXTURES_DIR`
pub fn protocol_catalog() -> PathBuf {
    wire_lines(MICROPROTOCOL, "protocol-catalog.jsonl")
}

/// one recorded session's wire lines, in order: fx-microharness's
/// docs/protocol-session.jsonl (its golden re-records them), or beside
/// `MICA_FIXTURES_DIR`
pub fn protocol_session() -> PathBuf {
    wire_lines(MICROHARNESS, "protocol-session.jsonl")
}

/// a release tag's number, `vMAJOR.MINOR.PATCH`, as numbers (as strings,
/// `v7.9.0` would sort after `v7.18.0`)
pub fn version_of(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut next = || parts.next()?.parse().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// the tag a fx-microharness `Cargo.toml` pins its `microprotocol` crate at
/// (the line whose key is exactly `microprotocol`, not `microprotocol-util`
/// and the like); None for a path pin or no pin
fn microprotocol_pin(manifest: &str) -> Option<String> {
    let line = manifest.lines().find(|line| {
        line.split('=')
            .next()
            .is_some_and(|k| k.trim() == "microprotocol")
    })?;
    let rest = line.split("tag").nth(1)?;
    Some(rest.split('"').nth(1)?.to_string())
}

/// the newest fx-microharness tag (of `tags`, each with its `Cargo.toml`)
/// whose microprotocol pin has `pin`'s major and is not newer than it
fn matching_harness_tag(pin: &str, tags: &[(String, String)]) -> Option<String> {
    let want = version_of(pin)?;
    tags.iter()
        .filter_map(|(tag, manifest)| {
            let theirs = version_of(&microprotocol_pin(manifest)?)?;
            (theirs.0 == want.0 && theirs <= want).then(|| (version_of(tag), tag.clone()))
        })
        .max()
        .map(|(_, tag)| tag)
}

fn git_in_harness(args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(checkout(MICROHARNESS))
        .args(args)
        .output()
        .expect("git runs")
}

/// the fx-microharness tag whose recorded session goes with the protocol
/// release `pin` (read-only `git` in its checkout); panics, naming the pin,
/// when there is none
pub fn session_tag_for(pin: &str) -> String {
    static TAGS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    let tags = TAGS.get_or_init(harness_tags);
    matching_harness_tag(pin, tags).unwrap_or_else(|| {
        panic!(
            "no fx-microharness tag pins a microprotocol of {pin}'s major, not newer than it ({} tags read): run `git fetch --tags` in the fx-microharness checkout",
            tags.len()
        )
    })
}

/// the microprotocol tag the fx-microharness tag `tag` pins (None for a path
/// pin)
pub fn harness_pin_at(tag: &str) -> Option<String> {
    let shown = git_in_harness(&["show", &format!("{tag}:Cargo.toml")]);
    assert!(
        shown.status.success(),
        "no Cargo.toml at fx-microharness {tag}"
    );
    microprotocol_pin(&String::from_utf8_lossy(&shown.stdout))
}

/// every fx-microharness release tag with its `Cargo.toml`
fn harness_tags() -> Vec<(String, String)> {
    let listed = git_in_harness(&["tag", "--list", "v*"]);
    assert!(
        listed.status.success(),
        "git tag in the fx-microharness checkout: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|tag| version_of(tag).is_some())
        .filter_map(|tag| {
            let shown = git_in_harness(&["show", &format!("{tag}:Cargo.toml")]);
            shown.status.success().then(|| {
                (
                    tag.to_string(),
                    String::from_utf8_lossy(&shown.stdout).into_owned(),
                )
            })
        })
        .collect()
}

/// the protocol release the `microscope` crate pins, from its manifest
pub fn pinned_protocol_tag() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../microscope/Cargo.toml");
    let manifest =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    microprotocol_pin(&manifest)
        .unwrap_or_else(|| panic!("no microprotocol tag pin in {}", path.display()))
}

/// the recorded session's wire lines, each with its place, as the harness
/// recorded them at the tag that goes with the protocol release `pin` (see
/// [`session_tag_for`]): the catalog and the session then come from one point
/// in the protocol's history; `MICA_FIXTURES_DIR`'s session, when set, is
/// read as it is
pub fn protocol_session_lines(pin: &str) -> Vec<(String, Value)> {
    let (text, name) = if fixtures_override().is_some() {
        let path = protocol_session();
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        (text, "protocol-session.jsonl".to_string())
    } else {
        let tag = session_tag_for(pin);
        let shown = git_in_harness(&["show", &format!("{tag}:docs/protocol-session.jsonl")]);
        assert!(
            shown.status.success(),
            "no docs/protocol-session.jsonl at fx-microharness {tag}: {}",
            String::from_utf8_lossy(&shown.stderr)
        );
        (
            String::from_utf8(shown.stdout).expect("the session is UTF-8"),
            format!("protocol-session.jsonl@{tag}"),
        )
    };
    text.lines()
        .enumerate()
        .map(|(n, line)| {
            let at = format!("{name}:{}", n + 1);
            let value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{at}: {e}"));
            (at, value)
        })
        .collect()
}

#[cfg(test)]
mod leaked_pin_tests {
    use super::*;

    /// a child of a test never inherits a live session's microspace pins, by
    /// the old names or the suite-prefixed ones
    #[test]
    fn a_test_command_strips_the_old_and_the_new_pins() {
        let mut cmd = Command::new("true");
        strip_leaked_pins(&mut cmd);
        let removed: Vec<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for pin in [
            "MICA_MICROSPACE_ROOT",
            "MICA_MICROSPACE_DOTDIR",
            "FX_AGENTS_MICROSPACE",
            "FX_AGENTS_MICROSPACE_CONFIG",
        ] {
            assert!(removed.iter().any(|k| k == pin), "{pin} is not stripped");
        }
    }
}

#[cfg(test)]
mod session_tag_tests {
    use super::*;

    fn harness(tag: &str, pin: &str) -> (String, String) {
        let manifest = format!(
            "microprotocol         = {{ git = \"file:///x\", tag = \"{pin}\" }}\nmicroprotocol-util    = {{ git = \"file:///x\", tag = \"v1.0.0\" }}\n"
        );
        (tag.to_string(), manifest)
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(version_of("v7.9.0") < version_of("v7.18.0"));
        assert_eq!(version_of("v1.2"), None);
        assert_eq!(version_of("7.1.0"), None);
    }

    #[test]
    fn the_pin_is_the_microprotocol_line_alone() {
        let (_, manifest) = harness("v3.1.0", "v7.20.0");
        assert_eq!(microprotocol_pin(&manifest).as_deref(), Some("v7.20.0"));
        assert_eq!(
            microprotocol_pin("microprotocol = { path = \"../p\" }\n"),
            None
        );
        assert_eq!(
            microprotocol_pin("microprotocol-util = { tag = \"v1.0.0\" }\n"),
            None
        );
    }

    #[test]
    fn the_newest_tag_not_ahead_of_the_pin_in_its_major_wins() {
        let tags = [
            harness("v3.66.0", "v7.20.0"),
            harness("v3.64.0", "v7.18.0"),
            harness("v3.29.0", "v6.12.0"),
            harness("v3.28.2", "v6.9.0"),
            harness("v3.9.0", "v6.9.0"),
        ];
        assert_eq!(
            matching_harness_tag("v6.10.0", &tags).as_deref(),
            Some("v3.28.2")
        );
        assert_eq!(
            matching_harness_tag("v7.18.0", &tags).as_deref(),
            Some("v3.64.0")
        );
        assert_eq!(matching_harness_tag("v7.9.0", &tags), None);
        assert_eq!(matching_harness_tag("v5.0.0", &tags), None);
    }
}

fn wire_lines(owner: &str, name: &str) -> PathBuf {
    let file = match fixtures_override() {
        Some(dir) => dir.join("..").join(name),
        None => checkout(owner).join("docs").join(name),
    };
    assert!(
        file.is_file(),
        "no {name} at {}: check out {owner} there, or set MICA_FIXTURES_DIR",
        file.display()
    );
    file
}

fn fixtures_override() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("MICA_FIXTURES_DIR")?);
    assert!(
        dir.is_dir(),
        "MICA_FIXTURES_DIR is set but not a directory: {}",
        dir.display()
    );
    Some(dir)
}

/// fx-microprotocol's checkout, from this repository's root: it sits
/// beside this one, in fx-agents/
pub const MICROPROTOCOL: &str = "../fx-microprotocol";
/// fx-microharness's checkout, from this repository's root: in
/// fx-agents/, beside this one
pub const MICROHARNESS: &str = "../fx-microharness";

/// another repository's checkout, by its path from this repository's root
pub fn checkout(from_root: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(from_root)
}

/// a conversation's current segment: the last `*.jsonl` in its `segments/`
/// by name (the names are UTC stamps, so they sort in time order)
fn current_segment(segments: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(segments)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    files.pop()
}

/// a segment's entries as role/content messages (the header line, the other
/// kinds and any torn line left out)
fn segment_messages(segment: &Path) -> Vec<Value> {
    std::fs::read_to_string(segment)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|entry| match entry["kind"].as_str()? {
            "user" => Some(json!({"role": "user", "content": entry["text"]})),
            "assistant" => Some(json!({"role": "assistant", "content": entry["text"]})),
            "tool_result" => Some(json!({"role": "tool", "content": entry["content"]})),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// test servers

/// an accept loop on its own thread that ends, closing the listener, when this
/// guard drops. A test server must not outlive its test: under plain `cargo
/// test` every test shares one process, and leaked listeners pile up past the
/// open-file limit (256 by default on macOS).
pub struct Acceptor {
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Acceptor {
    /// run `handle` for each accepted connection until the guard drops
    pub fn spawn(
        listener: TcpListener,
        mut handle: impl FnMut(TcpStream) + Send + 'static,
    ) -> Acceptor {
        let port = listener.local_addr().expect("local addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    handle(stream);
                }
            }
        });
        Acceptor { port, stop }
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Acceptor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port)); // wakes the blocked accept
    }
}

// ---------------------------------------------------------------------------
// the fake model server

#[derive(Default)]
struct ModelState {
    replies: VecDeque<Value>,
    requests: Vec<Value>,
}

/// a scripted model: each POST pops the next reply and streams it as SSE in
/// the endpoint's protocol. a reply is an object with any of
/// `thinking`, `text`, `tools: [{id, name, args}]`, `truncate`, `status`
/// (a bare error response), `sleep` (seconds before answering).
pub struct FakeModel {
    port: u16,
    state: Arc<Mutex<ModelState>>,
    _accept: Acceptor,
}

impl FakeModel {
    pub fn start() -> FakeModel {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake model");
        let state = Arc::new(Mutex::new(ModelState::default()));
        let shared = Arc::clone(&state);
        let accept = Acceptor::spawn(listener, move |stream| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let _ = serve(stream, &shared);
            });
        });
        FakeModel {
            port: accept.port(),
            state,
            _accept: accept,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self, protocol: &str) -> String {
        format!("http://127.0.0.1:{}/{protocol}", self.port)
    }

    /// replace the reply script (a JSON array of replies)
    pub fn script(&self, replies: Value) {
        let mut st = self.state.lock().unwrap();
        st.replies = replies.as_array().cloned().unwrap_or_default().into();
        st.requests.clear();
    }

    /// every request so far: `{path, headers, body}`
    pub fn requests(&self) -> Vec<Value> {
        self.state.lock().unwrap().requests.clone()
    }

    pub fn remaining(&self) -> usize {
        self.state.lock().unwrap().replies.len()
    }
}

fn serve(stream: TcpStream, state: &Mutex<ModelState>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();
    let mut headers = serde_json::Map::new();
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                length = v.parse().unwrap_or(0);
            }
            headers.insert(k.to_string(), json!(v));
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let reply = {
        let mut st = state.lock().unwrap();
        st.requests
            .push(json!({"path": path, "headers": headers, "body": body}));
        st.replies
            .pop_front()
            .unwrap_or_else(|| json!({"text": "(no more replies)"}))
    };
    if let Some(status) = reply.get("status").and_then(Value::as_u64) {
        let data = br#"{"error": "nope"}"#;
        write!(out, "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len())?;
        out.write_all(data)?;
        return out.flush();
    }
    if let Some(secs) = reply.get("sleep").and_then(Value::as_f64) {
        std::thread::sleep(Duration::from_secs_f64(secs));
    }
    out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
    let mut send = |s: String| -> std::io::Result<()> {
        write!(out, "{:x}\r\n", s.len())?;
        out.write_all(s.as_bytes())?;
        out.write_all(b"\r\n")?;
        out.flush()
    };
    let text = reply.get("text").and_then(Value::as_str).unwrap_or("");
    let thinking = reply.get("thinking").and_then(Value::as_str).unwrap_or("");
    let tools = reply
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if path.ends_with("/anthropic") {
        let event = |name: &str, data: Value| format!("event: {name}\ndata: {data}\n\n");
        send(event(
            "message_start",
            json!({"type":"message_start","message":{"usage":{"input_tokens":120,"cache_read_input_tokens":30}}}),
        ))?;
        let mut idx = 0;
        if !thinking.is_empty() {
            send(event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":idx,"delta":{"type":"thinking_delta","thinking":thinking}}),
            ))?;
            idx += 1;
        }
        if !text.is_empty() {
            let cut = text
                .char_indices()
                .nth(5)
                .map(|(i, _)| i)
                .unwrap_or(text.len());
            for part in [&text[..cut], &text[cut..]] {
                send(event(
                    "content_block_delta",
                    json!({"type":"content_block_delta","index":idx,"delta":{"type":"text_delta","text":part}}),
                ))?;
            }
            idx += 1;
        }
        for tc in &tools {
            send(event(
                "content_block_start",
                json!({"type":"content_block_start","index":idx,"content_block":{"type":"tool_use","id":tc["id"],"name":tc["name"]}}),
            ))?;
            send(event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":idx,"delta":{"type":"input_json_delta","partial_json":spaced_json(&tc["args"])}}),
            ))?;
            idx += 1;
        }
        let stop = if tools.is_empty() {
            "end_turn"
        } else {
            "tool_use"
        };
        send(event(
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":7}}),
        ))?;
        send(event("message_stop", json!({"type":"message_stop"})))?;
    } else {
        let data = |v: Value| format!("data: {v}\n\n");
        if !thinking.is_empty() {
            send(data(
                json!({"choices":[{"delta":{"reasoning_content":thinking}}]}),
            ))?;
        }
        if !text.is_empty() {
            send(data(json!({"choices":[{"delta":{"content":text}}]})))?;
        }
        for (i, tc) in tools.iter().enumerate() {
            let a = spaced_json(&tc["args"]);
            let cut = a.char_indices().nth(4).map(|(i, _)| i).unwrap_or(a.len());
            send(data(
                json!({"choices":[{"delta":{"tool_calls":[{"index":i,"id":tc["id"],"function":{"name":tc["name"],"arguments":&a[..cut]}}]}}]}),
            ))?;
            send(data(
                json!({"choices":[{"delta":{"tool_calls":[{"index":i,"function":{"arguments":&a[cut..]}}]}}]}),
            ))?;
        }
        if !reply
            .get("truncate")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let finish = if tools.is_empty() {
                "stop"
            } else {
                "tool_calls"
            };
            send(data(
                json!({"choices":[{"delta":{},"finish_reason":finish}],"usage":{"prompt_tokens":100,"completion_tokens":5,"total_tokens":105}}),
            ))?;
            send("data: [DONE]\n\n".to_string())?;
        }
    }
    out.write_all(b"0\r\n\r\n")?;
    out.flush()
}

/// JSON with spaced separators (", " and ": "): the tool arguments as the
/// fake model streams them
pub fn spaced_json(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let items: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{}: {}", Value::String(k.clone()), spaced_json(v)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(spaced_json).collect::<Vec<_>>().join(", ")
        ),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// the environment fixture

pub const GREET_SCRIPT: &str = r#"# ---
# description: greet someone
# args:
#   - name: who
#     description: who to greet
#     required: true
# ---
import sys
print("hello,", sys.argv[2])
"#;

/// a microspace config file's first lines (config v2, as fx-microprotocol's
/// testkit writes them): every config file the fixture writes starts with them
pub const CONFIG_HEADER: &str = "format  = \"fx-microspace-config\"\nversion = 2\n";

/// a fresh HOME, XDG dirs, global config and microspace (the parity suite's
/// `setup_env.sh`), pointed at its own fake model server
pub struct Env {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub model: LazyModel,
}

/// the fake model, started on first use: an [`Env`] that never touches it
/// binds no port (the sandbox refuses a TCP bind)
#[derive(Default)]
pub struct LazyModel(std::sync::OnceLock<FakeModel>);

impl std::ops::Deref for LazyModel {
    type Target = FakeModel;
    fn deref(&self) -> &FakeModel {
        self.0.get_or_init(FakeModel::start)
    }
}

impl Env {
    /// the full fixture, its global config pointed at the fake model (which
    /// binds a TCP port on first use: outside the sandbox only)
    pub fn new() -> Env {
        Env::build(true)
    }

    /// the same directories and files, with no model started and no global
    /// config: for a test that only needs the HOME and XDG dirs (it runs in
    /// the sandbox)
    pub fn offline() -> Env {
        Env::build(false)
    }

    fn build(with_model: bool) -> Env {
        // built under the serial lock: rustyline's history save narrows the
        // process-wide umask to 0o177 for a moment, and a directory made in that
        // window gets no search bit (EACCES for a non-root user)
        let _lock = serial();
        let model = LazyModel::default();
        let dir = tempfile::Builder::new()
            .prefix("mica-test-")
            .tempdir()
            .expect("tempdir");
        // canonical: macOS /var -> /private/var would otherwise leak into outputs
        let root = dir.path().canonicalize().expect("canonical root");
        let env = Env {
            _dir: dir,
            root,
            model,
        };
        for d in [
            "home",
            "state",
            // an empty macrospace directly above the test microspace: the core
            // walks up to the nearest `.macrospace/`, and without this it
            // reaches the real one, whose links need declaring in a real HOME
            ".macrospace",
            "ms/.microspace/safe-scripts",
            "ms/tmp",
            "cache",
            "xdg/fx-agents/secrets",
        ] {
            std::fs::create_dir_all(env.root.join(d)).expect("mkdir");
        }
        if with_model {
            env.write_global_config(&env.default_global_config());
        }
        env.write(
            "xdg/fx-agents/secrets/credentials.toml",
            "[inference.providers.fake]\napi-key = \"sk-fake\"\n[inference.providers.fake-anthropic]\napi-key = \"sk-ant-fake\"\n",
        );
        env.write(
            "ms/.microspace/config.toml",
            &format!("{CONFIG_HEADER}[harness]\nlog-level = \"debug\"\n[inference]\nallowed-providers = \"all\"\n"),
        );
        env.write("ms/.microspace/safe-scripts/greet.py", GREET_SCRIPT);
        // an interactive zsh in a HOME without startup files runs the new-user
        // wizard (Ubuntu's zsh does); an empty .zshrc is what a real home has
        env.write("home/.zshrc", "");
        env
    }

    pub fn default_global_config(&self) -> String {
        format!(
            r#"format  = "fx-microspace-config"
version = 2
[inference]
provider = "fake"
[inference.providers.fake]
protocol = "openai-chat-completions"
api-url  = "{openai}"
model    = "fake-model"
[inference.providers.fake-anthropic]
protocol = "anthropic-messages"
api-url  = "{anthropic}"
model    = "claude-fake"
effort   = "high"
[toolbox]
shell-path = "/bin/bash"
python-path = "{python}"
rules = [
  {{ action = "allow", op = "files-read", path = "*" }},
  {{ action = "allow", op = "files-write", path = "$/" }},
  {{ action = "allow", op = "network", host = "*", port = "*" }},
  {{ action = "allow", op = "network", host = "127.0.0.1", port = "*" }},
]
[toolbox.env]
TMPDIR = {{ path = "$/tmp/", override = "ok" }}
[conversation]
prompt = "{{CWD-NAME}} [{{PROVIDER}} {{CONVO-TIME}} @ {{CONTEXT-USED}}] > "
[conversation.tab-title]
template = "{{ACTIVITY}} {{PROVIDER}} -> {{CONVO-ID}}"
"#,
            openai = self.model.url("openai"),
            anthropic = self.model.url("anthropic"),
            python = test_python(),
        )
    }

    pub fn write_global_config(&self, text: &str) {
        self.write("xdg/fx-agents/microspace.toml", text);
    }

    /// write a file under the root (parents created)
    pub fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap_or_default()
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }
    pub fn ms(&self) -> PathBuf {
        self.root.join("ms")
    }
    pub fn xdg_config(&self) -> PathBuf {
        self.root.join("xdg")
    }
    pub fn xdg_state(&self) -> PathBuf {
        self.root.join("state")
    }
    pub fn state_dir(&self) -> PathBuf {
        self.root.join("state/fx-agents")
    }
    pub fn xdg_cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// the variables a run gets on top of the inherited environment.
    /// Locale vars are removed by the spawn seams: macOS injects a raw
    /// BCP-47 tag into LC_ALL for GUI-launched processes, whose warning
    /// bash prints into the captured output; the goldens were recorded
    /// without it.
    pub fn vars(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".into(), self.home().display().to_string()),
            (
                "XDG_CONFIG_HOME".into(),
                self.xdg_config().display().to_string(),
            ),
            (
                "XDG_STATE_HOME".into(),
                self.xdg_state().display().to_string(),
            ),
            // the core writes its cache dir at startup too: never the real one
            (
                "XDG_CACHE_HOME".into(),
                self.xdg_cache().display().to_string(),
            ),
        ]
    }

    /// `bin` run in the microspace with this environment, stdin closed
    pub fn command(&self, bin: impl AsRef<Path>) -> Command {
        let mut cmd = Command::new(bin.as_ref());
        // a test run under a live mica session inherits ITS microspace pins;
        // every pin here must come from `vars()` and this Env's dirs
        strip_leaked_pins(&mut cmd);
        cmd.current_dir(self.ms())
            .envs(self.vars())
            .stdin(Stdio::null());
        cmd.env_remove("NO_COLOR");
        cmd.env_remove("LANG");
        cmd.env_remove("LC_ALL");
        cmd
    }

    /// run `bin args` to completion, outputs normalised
    pub fn run(&self, bin: impl AsRef<Path>, args: &[&str]) -> Run {
        let out = self.command(bin).args(args).output().expect("spawn");
        Run {
            code: out.status.code().unwrap_or(-1),
            stdout: self.norm(&String::from_utf8_lossy(&out.stdout)),
            stderr: self.norm(&String::from_utf8_lossy(&out.stderr)),
        }
    }

    /// run a shell snippet in the microspace with this environment (`$IMPL` = bin)
    pub fn sh(&self, bin: impl AsRef<Path>, script: &str) -> Run {
        let mut cmd = Command::new("bash");
        strip_leaked_pins(&mut cmd);
        let out = cmd
            .arg("-c")
            .arg(script)
            .current_dir(self.ms())
            .envs(self.vars())
            .env("IMPL", bin.as_ref())
            .env_remove("LANG")
            .env_remove("LC_ALL")
            .stdin(Stdio::null())
            .output()
            .expect("spawn bash");
        Run {
            code: out.status.code().unwrap_or(-1),
            stdout: self.norm(&String::from_utf8_lossy(&out.stdout)),
            stderr: self.norm(&String::from_utf8_lossy(&out.stderr)),
        }
    }

    pub fn norm(&self, text: &str) -> String {
        norm(text, &self.root.display().to_string())
    }

    /// every conversation, oldest first, as the messages its current segment
    /// records (fx-microprotocol's docs/segment-format.md: the last
    /// `segments/*.jsonl` by name, its header line skipped): a `user` entry
    /// reads `{role: user, content: text}`, an `assistant` entry
    /// `{role: assistant, content: text}`, a `tool_result` entry
    /// `{role: tool, content}`; other kinds are left out
    pub fn conversations(&self) -> Vec<Value> {
        // older cores keep them in `.microspace/agents/<stamp>/` (and in
        // `.microspace/convos/` before fx-microharness 3.x); the newest keep
        // `<name>.agent/` packages, found below
        let agents = self.ms().join(".microspace/agents");
        let dir = if agents.is_dir() {
            agents
        } else {
            self.ms().join(".microspace/convos")
        };
        // newer cores keep an agent as a `<name>.agent/` package in the
        // microspace's root (or, from fx-microharness 3.x, in its `agents/`
        // folder), its history in `conversation/`
        let packages = [self.ms(), self.ms().join("agents")]
            .into_iter()
            .flat_map(|d| std::fs::read_dir(d).into_iter().flatten())
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "agent"))
            .map(|p| p.join("conversation/segments"));
        let mut segments: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("segments"))
            .chain(packages)
            .filter_map(|segments| current_segment(&segments))
            .map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).unwrap(), p))
            .collect();
        segments.sort();
        segments
            .into_iter()
            .map(|(_, p)| Value::Array(segment_messages(&p)))
            .collect()
    }

    /// the usage log's rows
    pub fn usage(&self) -> Vec<Value> {
        self.read("state/fx-agents/usage-log.jsonl")
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// the session events' names, in order: the harness writes them as
    /// `event: <kind> {json}` lines of its plain logs under
    /// `state/fx-agents/logs/<program>/` (debug level, set by the config
    /// the environment writes), no longer as YAML files
    pub fn log_events(&self) -> Vec<String> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(self.state_dir().join("logs"))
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
        // a file's name is the time of its first line
        files.sort();
        let re = Regex::new(r"event: (\S+)").unwrap();
        files
            .iter()
            .flat_map(|p| {
                let text = std::fs::read_to_string(p).unwrap_or_default();
                re.captures_iter(&text)
                    .map(|c| c[1].to_string())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// the requests the model saw, minus tool schemas and the system prompt
    pub fn requests_stripped(&self) -> Vec<Value> {
        self.model
            .requests()
            .into_iter()
            .map(|r| {
                let mut b = r["body"].clone();
                if let Some(o) = b.as_object_mut() {
                    o.remove("tools");
                    if o.get("system").is_some_and(Value::is_string) {
                        o.insert("system".into(), json!("<SYSTEM>"));
                    }
                }
                if let Some(msgs) = b.get_mut("messages").and_then(Value::as_array_mut) {
                    for m in msgs {
                        if m["role"] == "system" {
                            m["content"] = json!("<SYSTEM>");
                        }
                    }
                }
                b
            })
            .collect()
    }

    /// point the process at this environment (env vars and cwd) for an
    /// in-process test; restored when the guard drops. holds the serial lock.
    pub fn enter(&self) -> Entered {
        let lock = serial();
        let saved_cwd = std::env::current_dir().ok();
        let keys = [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ];
        let saved: Vec<(String, Option<String>)> = keys
            .iter()
            .map(|k| (k.to_string(), std::env::var(k).ok()))
            .collect();
        for (k, v) in self.vars() {
            std::env::set_var(k, v);
        }
        std::env::set_current_dir(self.ms()).expect("chdir");
        Entered {
            saved,
            saved_cwd,
            _lock: lock,
        }
    }
}

impl Default for Env {
    fn default() -> Self {
        Env::new()
    }
}

pub struct Entered {
    saved: Vec<(String, Option<String>)>,
    saved_cwd: Option<PathBuf>,
    _lock: MutexGuard<'static, ()>,
}

impl Drop for Entered {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        if let Some(cwd) = &self.saved_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

// ---------------------------------------------------------------------------
// normalisation

/// the parity suite's normaliser: the temp root, stamps, times, shas, uuids
pub fn norm(text: &str, root: &str) -> String {
    static RES: std::sync::OnceLock<Vec<(Regex, &'static str)>> = std::sync::OnceLock::new();
    let res = RES.get_or_init(|| {
        vec![
            (
                Regex::new(r"\d{4}-\d\d-\d\d-\d{6}[+-]\d{4}").unwrap(),
                "<STAMP>",
            ),
            (
                Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?[+-]\d\d:\d\d").unwrap(),
                "<TS>",
            ),
            (Regex::new(r"\b\d{6}\b").unwrap(), "<TIME>"),
            (Regex::new(r"sha=[0-9a-f]{12}").unwrap(), "sha=<SHA>"),
            (
                Regex::new(r"[0-9a-f]{12}\.(png|pdf|jpg)").unwrap(),
                "<UUID>.$1",
            ),
            (Regex::new(r"\(Rust build, [^)]*\)").unwrap(), "(<IMPL>)"),
            (Regex::new(r"127\.0\.0\.1:\d+").unwrap(), "127.0.0.1:<PORT>"),
        ]
    });
    let mut text = text.replace(root, "<ROOT>");
    for (re, rep) in res {
        text = re.replace_all(&text, *rep).into_owned();
    }
    text
}

// ---------------------------------------------------------------------------
// golden files

/// compare `actual` with the golden file at `path`; `UPDATE_GOLDEN=1` rewrites it
pub fn golden(path: impl AsRef<Path>, actual: &str) {
    let path = path.as_ref();
    if std::env::var_os("UPDATE_GOLDEN").is_some()
        || !path.exists() && std::env::var_os("CI").is_none()
    {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(path)
        .unwrap_or_else(|_| panic!("missing golden file {}", path.display()));
    if expected != actual {
        let mut diff = String::new();
        let (e, a): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), actual.lines().collect());
        for i in 0..e.len().max(a.len()) {
            let (x, y) = (e.get(i).copied(), a.get(i).copied());
            if x != y {
                diff.push_str(&format!(
                    "line {}:\n  - {}\n  + {}\n",
                    i + 1,
                    x.unwrap_or("<eof>"),
                    y.unwrap_or("<eof>")
                ));
            }
        }
        panic!(
            "golden mismatch: {} (UPDATE_GOLDEN=1 to accept)\n{diff}",
            path.display()
        );
    }
}

// ---------------------------------------------------------------------------
// tools on PATH

pub fn have(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

// ---------------------------------------------------------------------------
// the pseudo-terminal driver

/// what the reader thread has seen and not yet handed out, and whether the
/// child side of the terminal has closed
type Screen = Arc<(Mutex<(Vec<u8>, bool)>, std::sync::Condvar)>;

/// a child process on a pseudo-terminal, driven expect-style. like a real
/// terminal emulator, a background thread reads everything the child writes
/// as soon as it is written: on macOS `tcsetattr(TCSADRAIN)` waits until the
/// master has read pending output, so a driver that only reads inside
/// `expect` would stall the child mid-way through a terminal-mode switch.
pub struct Pty {
    master: OwnedFd,
    pub child: Child,
    /// output not yet consumed by `expect`/`drain`, and whether the reader is done
    shared: Screen,
}

impl Pty {
    /// spawn `cmd` with a fresh pty as its controlling terminal and stdio
    pub fn spawn(mut cmd: Command) -> Pty {
        let (mut master, mut slave) = (0, 0);
        let mut size = libc::winsize {
            ws_row: PTY_ROWS as u16,
            ws_col: PTY_COLS as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty fills the two fds; the pointers are valid
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size as *mut libc::winsize as _,
            )
        };
        assert_eq!(rc, 0, "openpty failed");
        // SAFETY: both fds were just opened and are owned here
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let slave_fd = slave.as_raw_fd();
        cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        use std::os::unix::process::CommandExt;
        let master_fd = master.as_raw_fd();
        // SAFETY: only async-signal-safe calls between fork and exec
        unsafe {
            cmd.pre_exec(move || {
                libc::close(master_fd);
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn on pty");
        drop(slave);
        let shared: Screen = Arc::new((Mutex::new((Vec::new(), false)), std::sync::Condvar::new()));
        let reader = master.try_clone().expect("dup master");
        let sink = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 65536];
            loop {
                // SAFETY: reading into a local buffer of the stated size
                let got = unsafe {
                    libc::read(
                        reader.as_raw_fd(),
                        chunk.as_mut_ptr() as *mut libc::c_void,
                        chunk.len(),
                    )
                };
                if got < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                let (lock, cvar) = &*sink;
                let mut state = lock.lock().unwrap();
                if got <= 0 {
                    state.1 = true; // EOF/EIO: the child side is gone
                    cvar.notify_all();
                    return;
                }
                state.0.extend_from_slice(&chunk[..got as usize]);
                cvar.notify_all();
            }
        });
        Pty {
            master,
            child,
            shared,
        }
    }

    /// wait for `pattern`; consume the output through the match and return it
    pub fn expect(&mut self, pattern: &str) -> String {
        self.expect_within(pattern, Duration::from_secs(20))
    }

    pub fn expect_within(&mut self, pattern: &str, timeout: Duration) -> String {
        let re = regex::bytes::Regex::new(pattern).expect("pattern");
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock().unwrap();
        loop {
            if let Some(m) = re.find(&state.0) {
                let end = m.end();
                let seen = String::from_utf8_lossy(&state.0[..end]).into_owned();
                state.0.drain(..end);
                return seen;
            }
            let now = Instant::now();
            if now >= deadline || state.1 {
                let tail = String::from_utf8_lossy(&state.0);
                let tail: String = tail
                    .chars()
                    .rev()
                    .take(1500)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let why = if state.1 {
                    "the child closed the terminal"
                } else {
                    "timeout"
                };
                panic!("{why} waiting for {pattern:?}; buffer tail:\n{tail}");
            }
            state = cvar.wait_timeout(state, deadline - now).unwrap().0;
        }
    }

    /// everything that arrives within `wait`
    pub fn drain(&mut self, wait: Duration) -> String {
        std::thread::sleep(wait);
        let mut state = self.shared.0.lock().unwrap();
        let text = String::from_utf8_lossy(&state.0).into_owned();
        state.0.clear();
        text
    }

    pub fn send(&mut self, text: &str) {
        let fd = self.master.as_raw_fd();
        let bytes = text.as_bytes();
        // SAFETY: writing a valid buffer to an owned fd
        let n = unsafe { libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) };
        assert_eq!(n as usize, bytes.len(), "short write to pty");
        std::thread::sleep(Duration::from_millis(150));
    }

    /// wait for the child to exit; its code
    pub fn wait(&mut self) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                return status.code().unwrap_or(-1);
            }
            assert!(Instant::now() < deadline, "child did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// the size of every `Pty`'s window
pub const PTY_ROWS: usize = 40;
pub const PTY_COLS: usize = 120;

/// what a terminal of `PTY_ROWS` by `PTY_COLS` shows after drawing `stream`:
/// every row that scrolled off the top, then the window's rows, each trimmed
/// at the end (trailing blank rows dropped). A small model of a terminal, as
/// much of one as the line editor's drawing uses: printable characters (with
/// the wrap at the last column deferred to the next character), CR, LF (which
/// scrolls at the bottom row), backspace, the CSI cursor moves `A` `B` `C` `D`
/// `G` `H` (clamped at the window's edges, as a terminal clamps them) and the
/// erases `K` `J`. Colours, modes and OSC strings (titles) draw nothing
pub fn screen(stream: &str) -> Vec<String> {
    let (rows, cols) = (PTY_ROWS, PTY_COLS);
    let blank = || vec![' '; cols];
    let mut gone: Vec<Vec<char>> = Vec::new();
    let mut grid: Vec<Vec<char>> = (0..rows).map(|_| blank()).collect();
    let (mut r, mut c, mut wrap) = (0usize, 0usize, false);
    let mut chars = stream.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut last = '\0';
                    for p in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&p) {
                            last = p;
                            break;
                        }
                        params.push(p);
                    }
                    let nums: Vec<usize> = params
                        .split(';')
                        .map(|n| n.trim_start_matches('?').parse().unwrap_or(0))
                        .collect();
                    let n = nums.first().copied().unwrap_or(0).max(1);
                    if params.starts_with('?') {
                        continue; // a mode (bracketed paste, the cursor): nothing drawn
                    }
                    match last {
                        'A' => r = r.saturating_sub(n),
                        'B' => r = (r + n).min(rows - 1),
                        'C' => c = (c + n).min(cols - 1),
                        'D' => c = c.saturating_sub(n),
                        'G' => c = (n - 1).min(cols - 1),
                        'H' => {
                            r = (n - 1).min(rows - 1);
                            c = (nums.get(1).copied().unwrap_or(1).max(1) - 1).min(cols - 1);
                        }
                        'K' => {
                            let span = match nums.first().copied().unwrap_or(0) {
                                1 => 0..=c,
                                2 => 0..=cols - 1,
                                _ => c..=cols - 1,
                            };
                            span.for_each(|i| grid[r][i] = ' ');
                        }
                        'J' => match nums.first().copied().unwrap_or(0) {
                            2 => grid.iter_mut().for_each(|row| *row = blank()),
                            _ => {
                                (c..cols).for_each(|i| grid[r][i] = ' ');
                                grid.iter_mut().skip(r + 1).for_each(|row| *row = blank());
                            }
                        },
                        _ => {} // colours and the rest: nothing drawn
                    }
                    wrap = false;
                }
                Some(']') => {
                    // an OSC string, to BEL or ST
                    while let Some(o) = chars.next() {
                        if o == '\x07' || (o == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {
                c = 0;
                wrap = false;
            }
            '\n' => {
                line_feed(&mut gone, &mut grid, &mut r, blank());
                wrap = false;
            }
            '\x08' => {
                c = c.saturating_sub(1);
                wrap = false;
            }
            ch if ch < ' ' => {}
            ch => {
                if wrap {
                    c = 0;
                    line_feed(&mut gone, &mut grid, &mut r, blank());
                    wrap = false;
                }
                grid[r][c] = ch;
                if c + 1 == cols {
                    wrap = true;
                } else {
                    c += 1;
                }
            }
        }
    }
    let mut shown: Vec<String> = gone
        .into_iter()
        .chain(grid)
        .map(|row| row.into_iter().collect::<String>().trim_end().to_string())
        .collect();
    while shown.last().is_some_and(|row| row.is_empty()) {
        shown.pop();
    }
    shown
}

fn line_feed(
    gone: &mut Vec<Vec<char>>,
    grid: &mut Vec<Vec<char>>,
    r: &mut usize,
    blank: Vec<char>,
) {
    if *r + 1 == grid.len() {
        gone.push(grid.remove(0));
        grid.push(blank);
    } else {
        *r += 1;
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;

    #[test]
    fn the_screen_model_draws_moves_and_erases() {
        assert_eq!(
            screen("\x1b]2;title\x07\x1b[32mab\x1b[0mc\r\nxyz\x1b[2Dq"),
            ["abc", "xqz"]
        );
        assert_eq!(screen("one\r\ntwo\x1b[A\r\x1b[K1\x1b[?2004h"), ["1", "two"]);
        // a cursor-up past the top stops there: what scrolled off stays
        let tall: String = (0..PTY_ROWS + 2).map(|n| format!("{n}\r\n")).collect();
        let shown = screen(&format!("{tall}\x1b[99A\r\x1b[Kx"));
        assert_eq!((shown[0].as_str(), shown[3].as_str()), ("0", "x"));
        assert_eq!(
            screen(&"w".repeat(PTY_COLS + 1)),
            ["w".repeat(PTY_COLS), "w".to_string()]
        ); // the deferred wrap
    }
}

// ---------------------------------------------------------------------------
// a static web server

/// serves fixed pages (path -> (content type, body)) to GET and POST; any other
/// path is a text/plain 404. every request path is recorded.
pub struct StaticServer {
    port: u16,
    pub hits: Arc<Mutex<Vec<String>>>,
    _accept: Acceptor,
}

impl StaticServer {
    pub fn start(pages: Vec<(&str, &str, String)>) -> StaticServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind static server");
        let pages: Arc<Vec<(String, String, String)>> = Arc::new(
            pages
                .into_iter()
                .map(|(p, t, b)| (p.to_string(), t.to_string(), b))
                .collect(),
        );
        let hits = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&hits);
        let accept = Acceptor::spawn(listener, move |stream| {
            let (pages, hits) = (Arc::clone(&pages), Arc::clone(&shared));
            std::thread::spawn(move || {
                let _ = serve_static(stream, &pages, &hits);
            });
        });
        StaticServer {
            port: accept.port(),
            hits,
            _accept: accept,
        }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

fn serve_static(
    stream: TcpStream,
    pages: &[(String, String, String)],
    hits: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim_end().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    hits.lock().unwrap().push(path.clone());
    let (status, ctype, data) = match pages.iter().find(|(p, _, _)| *p == path) {
        Some((_, t, b)) => ("200 OK", t.as_str(), b.as_str()),
        None => ("404 Not Found", "text/plain", "no such   page\nat all"),
    };
    write!(out, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len())?;
    out.flush()
}

/// the interpreter the fixture's `[toolbox] python-path` names (the harness
/// requires one, with no search of PATH): a uv-managed Python when uv has one
/// (macOS's /usr/bin/python3 is a launcher stub the seatbelt stops), else the
/// first python3 on PATH --- as fx-microharness's own end-to-end tests pick it
pub fn test_python() -> String {
    static FOUND: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let uv = Command::new("uv")
                .args(["python", "find", "--managed-python"])
                .current_dir(std::env::temp_dir())
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|p| p.starts_with('/'));
            uv.and_then(|p| std::fs::canonicalize(p).ok())
                .map(|p| p.display().to_string())
                .or_else(|| {
                    std::env::var("PATH")
                        .ok()?
                        .split(':')
                        .map(|d| Path::new(d).join("python3"))
                        .find(|p| p.is_file())
                        .map(|p| p.display().to_string())
                })
                .unwrap_or_else(|| "/usr/bin/python3".to_string())
        })
        .clone()
}
