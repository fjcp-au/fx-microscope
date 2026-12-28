//! The binary's own flags: `-V`/`--version` and `-h`/`--help` answer from
//! microscope alone --- whatever else is in the argv, they never ride to the
//! core.

use std::process::{Command, Stdio};

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_microscope"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("the microscope binary runs");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// the suite's wording: the protocol crate's release, then the wire, named
fn protocols() -> String {
    format!(
        "microprotocol {}, UI protocol {}",
        microprotocol::VERSION,
        microprotocol::ui_events::PROTOCOL
    )
}

#[test]
fn version_flags_print_microscopes_own_version_then_the_crates_release_and_the_wire() {
    let shape = regex::Regex::new(
        r"^microscope \d+\.\d+\.\d+ \(microprotocol \d+\.\d+\.\d+, UI protocol \d+\)\n$",
    )
    .unwrap();
    for flag in ["-V", "--version"] {
        let (code, stdout, stderr) = run(&[flag]);
        assert_eq!(code, 0, "{stderr}");
        assert_eq!(
            stdout,
            format!(
                "microscope {} ({})\n",
                env!("CARGO_PKG_VERSION"),
                protocols()
            )
        );
        assert!(shape.is_match(&stdout), "{stdout}");
        assert!(stderr.is_empty(), "{stderr}");
    }
}

#[test]
fn help_flags_print_a_usage_line() {
    for flag in ["-h", "--help"] {
        let (code, stdout, stderr) = run(&[flag]);
        assert_eq!(code, 0, "{stderr}");
        assert!(
            stdout.starts_with(&format!(
                "microscope {} ({}) --- ",
                env!("CARGO_PKG_VERSION"),
                protocols()
            )),
            "{stdout}"
        );
        assert!(stdout.contains("-c TEXT"), "{stdout}");
        assert!(stderr.is_empty(), "{stderr}");
    }
}

#[test]
fn the_version_flags_win_wherever_they_sit() {
    // even with a conversation NAME ahead of the flag, microscope answers
    // for itself; the NAME never makes the flag the core's business
    let (code, stdout, stderr) = run(&["some-convo", "--version"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("microscope "), "{stdout}");
    assert!(stderr.is_empty(), "{stderr}");
}

/// the fresh-install check is microscope's own: it keeps no data, so it prints
/// nothing and exits 0, with or without PATHs, and no core is ever started
/// (the core named here does not exist: forwarded, the run would exit 127)
#[test]
fn check_data_is_answered_by_microscope_alone() {
    for args in [
        vec!["--check-data"],
        vec!["--check-data", "/some/path", "/another"],
        vec!["a-convo", "--check-data"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_microscope"))
            .args(&args)
            .env("MICROSCOPE_CORE", "/nonexistent/no-core-here")
            .stdin(Stdio::null())
            .output()
            .expect("the microscope binary runs");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{args:?}");
    }
}

#[test]
fn a_oneshot_flag_without_text_is_a_usage_error() {
    // answered by microscope alone, before any core starts; in a temporary
    // HOME with no config, so a regression can't read the real one
    let env = microscope_testkit::Env::offline();
    let out = env
        .command(env!("CARGO_BIN_EXE_microscope"))
        .arg("-c")
        .output()
        .expect("the microscope binary runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("usage"), "{stderr}");
}
