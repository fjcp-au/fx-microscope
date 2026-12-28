//! The child process's helpers, shared by both launchers (`host`'s session
//! and `oneshot`'s one turn): find the core binary, spawn it on pipes, forward
//! a directed SIGINT to it, and check that its first line speaks this build's
//! protocol.

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use microprotocol::ui_events::{Event, PROTOCOL};

/// the core binary to spawn: `MICROSCOPE_CORE` overrides, else the
/// `fx-microharness` beside this executable (the same install directory ---
/// the rule `exe::sibling` gives the core's own children), else None
pub fn core_path() -> Option<std::path::PathBuf> {
    if let Some(explicit) = std::env::var_os("MICROSCOPE_CORE") {
        return Some(std::path::PathBuf::from(explicit));
    }
    let me = std::env::current_exe().ok()?;
    let sibling = me.with_file_name("fx-microharness");
    if sibling.is_file() {
        return Some(sibling);
    }
    None
}

/// the complaint when `core_path` finds nothing: no core next to us and no
/// override, so the pair cannot run. (A sibling of ourselves named
/// fx-microharness is how the release layout ships; MICROSCOPE_CORE overrides
/// for development.)
pub fn no_core_found() -> String {
    format!(
        "microscope: no fx-microharness core found beside {} (and MICROSCOPE_CORE is unset) --- install mica or set MICROSCOPE_CORE",
        std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "this binary".into())
    )
}

/// the core, spawned with the user's argv: `fx-microharness [NAME ...]`, no
/// mode flags of ours
pub fn spawn(core: &std::path::Path, argv: &[String]) -> std::io::Result<Child> {
    spawn_with(core, argv, false)
}

/// the environment variable that tells the core its container starts the next
/// core on a switch of agent (fx-microprotocol's `SWITCH_REQUESTED_ENV`): set
/// to `1` it makes the core send `switch-requested` and exit, instead of
/// re-executing itself. A `harness` line would say the same, but it means a
/// macro harness (no approvals in the audit log, a limited agent's resume left
/// to the harness), and microscope is neither. An older core ignores it
pub const SWITCH_REQUESTED_ENV: &str = "MICA_SWITCH_REQUESTED";

/// the core for a drawing session: as `spawn`, offering `switch-requested`
pub fn spawn_session(core: &std::path::Path, argv: &[String]) -> std::io::Result<Child> {
    spawn_with(core, argv, true)
}

fn spawn_with(
    core: &std::path::Path,
    argv: &[String],
    offer_switch: bool,
) -> std::io::Result<Child> {
    let mut command = Command::new(core);
    if offer_switch {
        command.env(SWITCH_REQUESTED_ENV, "1");
    } else {
        // a one-shot core never follows a switch: none inherited from the parent
        command.env_remove(SWITCH_REQUESTED_ENV);
    }
    command
        .args(argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // stderr is free text for humans (protocol.md): startup failures and
        // skipped-line notes surface here, unbuffered by the pump
        .stderr(Stdio::inherit())
        .spawn()
}

/// the agent a `switch-requested` line asks for (`{"type":"switch-requested",
/// "agent":"<stamp>"}`, the core's last line), or None for any other line.
/// Read as plain JSON, so it needs no more of the protocol crate than the
/// type name
pub fn switch_target(line: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
    if value.get("type")?.as_str()? != "switch-requested" {
        return None;
    }
    value.get("agent")?.as_str().map(str::to_string)
}

/// flags that take a value and pick or make an agent (or attach a file to
/// one), so they don't carry to the core on another agent
const AGENT_FLAGS_WITH_VALUE: [&str; 10] = [
    "--name",
    "--pin-provider",
    "--pin-model",
    "--tier",
    "--starter",
    "--role",
    "--cwd",
    "--home",
    "--file",
    "--view",
];

/// the flags of that kind that take no value
const AGENT_FLAGS_BARE: [&str; 1] = ["--scratch"];

/// the core's flags that carry over and take their value as the next
/// argument (`-pglm`, `--provider=glm` and the like are one argument and
/// carry over as they are)
const KEPT_FLAGS_WITH_VALUE: [&str; 5] = ["-p", "--provider", "-m", "--model", "--provider-url"];

/// the argv for the core on another agent: the launch's, less its positional
/// `NAME` (or `-`) and the flags that pick or make an agent, plus the target's
/// stamp as the `NAME`. After `--` every argument is the `NAME`, so only the
/// `--` stays, then the stamp. microscope keeps its own list: it can't call
/// the core's `argv_for_restart`
pub fn argv_for_switch(argv: &[String], target: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = argv.iter();
    while let Some(arg) = rest.next() {
        let flag = arg.split('=').next().unwrap_or(arg);
        if arg == "--" {
            out.push(arg.clone());
            break;
        } else if AGENT_FLAGS_WITH_VALUE.contains(&flag) {
            // `--flag value` takes the next argument too; `--flag=value` is one
            if !arg.contains('=') {
                rest.next();
            }
        } else if AGENT_FLAGS_BARE.contains(&flag) {
            // dropped
        } else if KEPT_FLAGS_WITH_VALUE.contains(&arg.as_str()) {
            out.push(arg.clone());
            out.extend(rest.next().cloned());
        } else if !arg.starts_with('-') || arg == "-" {
            // the positional NAME
        } else {
            out.push(arg.clone());
        }
    }
    out.push(target.to_string());
    out
}

/// the child's pid, for SIGINT forwarding: zero before a spawn and after a
/// wait (the launcher only ever has one child)
static CHILD_PID: AtomicU32 = AtomicU32::new(0);

pub fn store_pid(pid: u32) {
    CHILD_PID.store(pid, Ordering::SeqCst);
}

extern "C" fn forward_sigint(_: libc::c_int) {
    let pid = CHILD_PID.load(Ordering::SeqCst);
    if pid != 0 {
        // SAFETY: kill is async-signal-safe; signalling our own child
        unsafe { libc::kill(pid as i32, libc::SIGINT) };
    }
}

/// ^C at the terminal reaches the whole foreground group --- the parent's
/// readline reads it at its own prompts, and the child's abort handler cuts a
/// running turn short. A DIRECTED SIGINT (a test harness, an IDE killing the
/// launcher alone) must still reach the core: the parent forwards it. A
/// terminal ^C then delivers twice (group + forward), which the core's abort
/// flag absorbs idempotently
pub fn install_sigint_forwarding() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = forward_sigint as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

/// the child spoke first: its hello must name this build's protocol, or the
/// pair is mismatched (an old child under a new parent, say) --- fail loudly
/// rather than draw garbage
pub fn speaks_our_protocol(first: &str) -> bool {
    hello_protocol(first) == Some(PROTOCOL)
}

/// the mismatched pair's complaint
pub fn mismatch(first: &str) -> String {
    format!("microscope: the core on this pipe does not speak protocol {PROTOCOL} (its first line: {first})")
}

/// the protocol a hello line names; anything else names none
pub fn hello_protocol(first: &str) -> Option<u32> {
    match serde_json::from_str::<Event>(first) {
        Ok(Event::Hello { protocol, .. }) => Some(protocol),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_found_beside_us_or_not_at_all() {
        // whatever the resolution is here, it must not panic: an absent core
        // is a runtime message (launch returns 127), not a crash
        let _ = core_path();
    }

    #[test]
    fn the_core_override_wins_over_the_sibling_search() {
        let _g = microscope_testkit::serial();
        let dir = tempfile::tempdir().unwrap();
        let core = dir.path().join("fx-microharness");
        std::fs::write(&core, b"").unwrap();

        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                std::env::remove_var("MICROSCOPE_CORE");
            }
        }
        std::env::set_var("MICROSCOPE_CORE", &core);
        let _cleanup = Cleanup;
        assert_eq!(core_path(), Some(core));

        // a nonexistent override is handed through as told: the spawn's
        // failure is the launcher's 127, not a discovery error
        std::env::set_var("MICROSCOPE_CORE", "/nonexistent/core");
        assert_eq!(
            core_path(),
            Some(std::path::PathBuf::from("/nonexistent/core"))
        );

        // no override, and no fx-microharness beside the test binary: None
        std::env::remove_var("MICROSCOPE_CORE");
        let me = std::env::current_exe().unwrap();
        if !me.with_file_name("fx-microharness").is_file() {
            assert_eq!(core_path(), None);
        }
    }

    #[test]
    fn the_missing_core_complaint_names_both_ways_out() {
        let complaint = no_core_found();
        assert!(
            complaint.starts_with("microscope: no fx-microharness core found beside "),
            "{complaint}"
        );
        assert!(
            complaint.ends_with("--- install mica or set MICROSCOPE_CORE"),
            "{complaint}"
        );
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_switch_requested_line_names_its_target() {
        assert_eq!(
            switch_target(r#"{"type":"switch-requested","agent":"2026-12-03-140112+0800"}"#),
            Some("2026-12-03-140112+0800".to_string())
        );
        assert_eq!(switch_target(r#"{"type":"switch-requested"}"#), None);
        assert_eq!(switch_target(r#"{"type":"notice","agent":"x"}"#), None);
        assert_eq!(switch_target("not json"), None);
    }

    #[test]
    fn a_switch_drops_the_name_and_the_agent_flags_and_adds_the_target() {
        assert_eq!(
            argv_for_switch(&strings(&["old-name"]), "new"),
            strings(&["new"])
        );
        assert_eq!(argv_for_switch(&strings(&["-"]), "new"), strings(&["new"]));
        assert_eq!(argv_for_switch(&[], "new"), strings(&["new"]));
        assert_eq!(
            argv_for_switch(
                &strings(&[
                    "--name", "x", "--pin-provider=p", "--pin-model", "m", "--tier", "t",
                    "--starter", "s", "--role", "r", "--cwd", "/c", "--home=/h", "--scratch",
                    "-",
                ]),
                "new"
            ),
            strings(&["new"])
        );
    }

    #[test]
    fn a_switch_keeps_the_other_flags_in_order() {
        assert_eq!(
            argv_for_switch(&strings(&["--verbose", "--scratch", "old", "--other=1"]), "new"),
            strings(&["--verbose", "--other=1", "new"])
        );
    }

    #[test]
    fn a_switch_keeps_the_provider_and_model_with_their_values() {
        for (given, kept) in [
            (&["-p", "glm", "old"][..], &["-p", "glm"][..]),
            (&["-pglm", "old"], &["-pglm"]),
            (&["--provider=glm", "old"], &["--provider=glm"]),
            (&["--provider", "glm", "old"], &["--provider", "glm"]),
            (&["--model", "m", "old"], &["--model", "m"]),
            (&["-m", "m", "--provider-url", "u", "old"], &["-m", "m", "--provider-url", "u"]),
        ] {
            let mut want = strings(kept);
            want.push("new".into());
            assert_eq!(argv_for_switch(&strings(given), "new"), want, "{given:?}");
        }
    }

    #[test]
    fn a_switch_drops_the_file_flags_and_their_values() {
        assert_eq!(
            argv_for_switch(&strings(&["--file", "a.md", "--view=b.md", "-p", "glm"]), "new"),
            strings(&["-p", "glm", "new"])
        );
    }

    #[test]
    fn after_a_double_dash_the_name_is_replaced() {
        assert_eq!(
            argv_for_switch(&strings(&["-p", "glm", "--", "--odd-name"]), "new"),
            strings(&["-p", "glm", "--", "new"])
        );
    }

    #[test]
    fn a_session_offers_the_switch_and_a_plain_spawn_does_not() {
        use std::io::Read;
        use std::os::unix::fs::PermissionsExt;
        let _g = microscope_testkit::serial();
        std::env::remove_var(SWITCH_REQUESTED_ENV);
        let dir = tempfile::tempdir().unwrap();
        // a core that says what its environment holds, then its arguments
        let core = dir.path().join("core");
        std::fs::write(&core, "#!/bin/sh\necho \"env=$MICA_SWITCH_REQUESTED args=$*\"\n").unwrap();
        std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
        let said = |spawn: fn(&std::path::Path, &[String]) -> std::io::Result<Child>| {
            let mut child = spawn(&core, &strings(&["a", "b"])).unwrap();
            let mut out = String::new();
            child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
            child.wait().unwrap();
            out
        };
        assert_eq!(said(spawn_session), "env=1 args=a b\n");
        assert_eq!(said(spawn), "env= args=a b\n");
    }

    #[test]
    fn hello_lines_disclose_their_protocol() {
        let hello = serde_json::to_string(&Event::Hello {
            protocol: microprotocol::ui_events::PROTOCOL,
            version: "1.41.0".into(),
            features: Vec::new(),
            ui: None,
            proxy: None,
            fenced_links: Vec::new(),
        })
        .expect("hello serialises");
        assert_eq!(
            hello_protocol(&hello),
            Some(microprotocol::ui_events::PROTOCOL)
        );
        assert_eq!(
            hello_protocol(
                "{\"type\":\"notice\",\"text\":\"x\",\"voice\":\"plain\",\"blank_after\":false}"
            ),
            None
        );
        assert_eq!(hello_protocol("not json"), None);
    }

    #[test]
    fn protocol_two_is_spoken_and_no_other() {
        let hello = |p: u32| {
            format!(
                "{{\"type\":\"hello\",\"protocol\":{p},\"version\":\"1.57.0\",\"features\":[]}}"
            )
        };
        assert!(!speaks_our_protocol(&hello(1)));
        assert!(speaks_our_protocol(&hello(2)));
        assert!(!speaks_our_protocol(&hello(3)));
        assert!(!speaks_our_protocol(
            "{\"type\":\"title\",\"activity\":\"idle\"}"
        ));
        assert_eq!(
            mismatch("x"),
            "microscope: the core on this pipe does not speak protocol 2 (its first line: x)"
        );
    }
}
