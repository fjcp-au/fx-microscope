//! The human's `$` and `$$` escapes. `sh -c` stands in for `zsh +m -ic` (no
//! dependence on a ~/.zshrc); the real zsh is driven through a terminal in
//! tests/terminal.rs.

use std::ffi::OsStr;
use std::io::{Read, Seek};
use std::os::fd::AsRawFd;
use std::path::PathBuf;

use super::*;
use crate::output::capture as printed_by;

/// a microspace of its own, with `sh -c` as the shell; restored on drop
struct Sh {
    microspace: tempfile::TempDir,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Sh {
    fn drop(&mut self) {
        *TEST_SHELL.lock().unwrap() = None;
    }
}

fn plain_sh() -> Sh {
    let serial = microscope_testkit::serial();
    let microspace = tempfile::tempdir().unwrap();
    crate::configure(crate::Settings {
        prompt_template: String::new(),
        tab_title_template: String::new(),
        alert_sound: String::new(),
        microspace: microspace.path().to_path_buf(),
        history_file: microspace.path().join("history"),
        completions: Vec::new(),
        arguments: Default::default(),
        log: |_, _| {},
    });
    *TEST_SHELL.lock().unwrap() = Some(vec!["sh", "-c"]);
    Sh {
        microspace,
        _serial: serial,
    }
}

/// what `f`'s children write to this process's fd 1
fn capture_fd1<T>(f: impl FnOnce() -> T) -> (T, String) {
    let mut file = tempfile::tempfile().unwrap();
    // SAFETY: plain fd juggling on fd 1, restored before returning
    let value = unsafe {
        let saved = libc::dup(1);
        libc::dup2(file.as_raw_fd(), 1);
        let value = f();
        libc::dup2(saved, 1);
        libc::close(saved);
        value
    };
    file.rewind().unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    (value, text)
}

/// the current disposition of `sig`, without changing it
fn disposition(sig: libc::c_int) -> libc::sighandler_t {
    // SAFETY: a query-only sigaction (null new action)
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old);
        old.sa_sigaction
    }
}

#[test]
fn the_real_shell_is_interactive_zsh_without_job_control() {
    // -i sources ~/.zshrc; +m keeps zsh from taking the terminal's foreground
    assert_eq!(SHELL, ["zsh", "+m", "-ic"]);
    let _sh = plain_sh();
    *TEST_SHELL.lock().unwrap() = None;
    let cmd = command("echo x", None);
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(cmd.get_program(), "zsh");
    assert_eq!(args, ["+m", "-ic", "echo x"]); // the line is one argv element
}

#[test]
fn run_passes_the_line_through_unparsed() {
    let sh = plain_sh();
    let (code, out) = capture_fd1(|| {
        run(
            r#"echo "a  b" 'c;d' | tr a A; X=1 && echo "$X" && pwd"#,
            None,
        )
    });
    assert_eq!(code, 0);
    let real = std::fs::canonicalize(sh.microspace.path()).unwrap();
    assert_eq!(out, format!("A  b c;d\n1\n{}\n", real.display()));
}

#[test]
fn run_cd_does_not_move_the_harness() {
    let _sh = plain_sh();
    let before = std::env::current_dir().unwrap();
    assert_eq!(run("cd /", None), 0);
    assert_eq!(std::env::current_dir().unwrap(), before);
}

#[test]
fn run_returns_the_exit_code() {
    let _sh = plain_sh();
    assert_eq!(run("exit 3", None), 3);
}

#[test]
fn a_signal_death_reads_as_a_shell_reports_it() {
    let _sh = plain_sh();
    assert_eq!(run("kill -INT $$", None), 130);
    let ((_, code), _) = printed_by(|| capture("kill -TERM $$", None));
    assert_eq!(code, 143);
}

/// the `MICA_MICROSPACE_DOTDIR` value a child of `$` would inherit
fn pinned_dotdir() -> Option<PathBuf> {
    let cmd = command("true", None);
    let pin = microprotocol_util::locations::MICROSPACE_DOTDIR_ENV_VAR;
    cmd.get_envs()
        .find(|(k, _)| *k == OsStr::new(pin))
        .and_then(|(_, value)| value)
        .map(PathBuf::from)
}

/// no terminal on stdin: nothing to reclaim, SIGTTOU untouched. on a
/// terminal, the real zsh runs on a pty:
/// tests/terminal.rs::the_terminal_foreground_is_reclaimed_from_a_dead_shell
#[test]
fn the_terminal_foreground_is_reclaimed_from_a_dead_shell() {
    let _sh = plain_sh();
    let before = disposition(libc::SIGTTOU);
    assert_eq!(run("true", None), 0);
    assert_eq!(disposition(libc::SIGTTOU), before);
}

#[test]
fn capture_echoes_and_keeps_both_streams() {
    let _sh = plain_sh();
    let ((output, code), echoed) = printed_by(|| capture("echo out; echo err >&2; exit 2", None));
    assert_eq!((output.as_str(), code), ("out\nerr\n", 2));
    assert_eq!(echoed, "out\nerr\n");
}

/// a last line without a newline is still echoed and kept
#[test]
fn capture_keeps_an_unterminated_last_line() {
    let _sh = plain_sh();
    let ((output, _), echoed) = printed_by(|| capture("printf 'a\\nb'", None));
    assert_eq!((output.as_str(), echoed.as_str()), ("a\nb", "a\nb"));
}

#[test]
fn sigint_handler_is_restored_and_not_inherited_as_ignore() {
    let _sh = plain_sh();
    let before = disposition(libc::SIGINT);
    // dash has no `trap -p`; a bare `trap` lists the same (an ignored INT as '')
    let ((output, _), _) = printed_by(|| capture("trap; echo done", None));
    assert!(
        output.contains("done") && !output.contains("''"),
        "{output:?}"
    ); // not ignored
    assert_eq!(disposition(libc::SIGINT), before);
}

/// the pin is the microspace's `.microspace`
#[test]
fn the_dotdir_pin_is_dot_microspace() {
    let sh = plain_sh();
    std::fs::create_dir(sh.microspace.path().join(".microspace")).unwrap();
    assert_eq!(
        pinned_dotdir(),
        Some(sh.microspace.path().join(".microspace"))
    );
}

/// no shell to run: the human hears why, and the code is 127
#[test]
fn a_missing_shell_is_reported() {
    let _sh = plain_sh();
    *TEST_SHELL.lock().unwrap() = Some(vec!["/nonexistent/zsh"]);
    let (code, said) = printed_by(|| run("true", None));
    assert_eq!(code, 127);
    assert!(said.contains("[could not run zsh: "), "{said}");
    let ((_, code), said) = printed_by(|| capture("true", None));
    assert_eq!(code, 127);
    assert!(said.contains("[could not run zsh: "), "{said}");
}

// --- the conversation's working directory (the gate's `cwd`) ---------------

/// the microspace root as `pwd -P` reports it (a temp dir is under /private)
fn root_of(sh: &Sh) -> PathBuf {
    std::fs::canonicalize(sh.microspace.path()).unwrap()
}

/// a `$$` line through the gate: (output, code, cwd, cwd_outside), and what it drew
fn shared(line: &str, cwd: &str) -> ((String, i64, Option<String>, Option<String>), String) {
    printed_by(|| match gate(line, true, cwd) {
        GateReply::Shell {
            output,
            code,
            cwd,
            cwd_outside,
            ..
        } => (output, code, cwd, cwd_outside),
        other => panic!("not a shell reply: {other:?}"),
    })
}

#[test]
fn a_line_runs_in_the_working_directory_and_reports_it() {
    let sh = plain_sh();
    std::fs::create_dir_all(sh.microspace.path().join("docs/fixtures")).unwrap();
    let ((output, code, cwd, outside), _) = shared("pwd", "docs");
    assert_eq!(output, format!("{}\n", root_of(&sh).join("docs").display())); // the report is not in the output
    assert_eq!((code, cwd.as_deref(), outside), (0, Some("docs"), None));
}

#[test]
fn the_root_working_directory_runs_at_the_root() {
    let sh = plain_sh();
    let ((output, _, cwd, _), _) = shared("pwd", ".");
    assert_eq!(output, format!("{}\n", root_of(&sh).display()));
    assert_eq!(cwd.as_deref(), Some("."));
}

#[test]
fn a_cd_inside_reports_where_the_shell_finished() {
    let sh = plain_sh();
    std::fs::create_dir_all(sh.microspace.path().join("docs/fixtures")).unwrap();
    let ((_, code, cwd, outside), _) = shared("cd fixtures", "docs");
    assert_eq!(
        (code, cwd.as_deref(), outside),
        (0, Some("docs/fixtures"), None)
    );
}

#[test]
fn a_cd_outside_reports_the_absolute_directory_instead() {
    let _sh = plain_sh();
    let ((code, cwd, outside), _) = capture_fd1(|| match gate("cd /", false, ".") {
        GateReply::Shell {
            code,
            cwd,
            cwd_outside,
            ..
        } => (code, cwd, cwd_outside),
        other => panic!("{other:?}"),
    });
    assert_eq!((code, cwd, outside.as_deref()), (0, None, Some("/")));
}

#[test]
fn the_report_leaves_the_exit_code_alone() {
    let sh = plain_sh();
    std::fs::create_dir(sh.microspace.path().join("docs")).unwrap();
    let ((output, code, cwd, _), _) = shared("cd docs; echo x; exit 3", ".");
    assert_eq!(
        (output.as_str(), code, cwd.as_deref()),
        ("x\n", 3, Some("docs"))
    );
    let ((_, code, _, _), _) = shared("kill -TERM $$", ".");
    assert_eq!(code, 143); // a signal death still reads as a shell reports it
}

#[test]
fn a_working_directory_that_has_gone_runs_at_the_root_saying_so() {
    let sh = plain_sh();
    let ((output, _, cwd, _), said) = shared("pwd", "gone");
    assert_eq!(output, format!("{}\n", root_of(&sh).display()));
    assert!(
        said.contains(
            "[the working directory $/gone/ is not a directory any more, so this runs at $/]"
        ),
        "{said}"
    );
    assert_eq!(cwd.as_deref(), Some(".")); // which brings the harness back to the root
}

#[test]
fn a_working_directory_not_in_the_form_reads_as_the_root() {
    let sh = plain_sh();
    let ((output, _, cwd, _), _) = shared("pwd", "../..");
    assert_eq!(output, format!("{}\n", root_of(&sh).display()));
    assert_eq!(cwd.as_deref(), Some("."));
}

#[test]
fn a_shell_that_never_reports_leaves_both_fields_out() {
    let _sh = plain_sh();
    *TEST_SHELL.lock().unwrap() = Some(vec!["/nonexistent/zsh"]);
    let ((_, code, cwd, outside), _) = shared("true", "docs");
    assert_eq!((code, cwd, outside), (127, None, None));
}

#[test]
fn a_bare_escape_reports_no_directory() {
    let _sh = plain_sh();
    let ((_, code, cwd, outside), said) = shared("", "docs");
    assert_eq!((code, cwd, outside), (0, None, None));
    assert!(said.contains("$"), "{said}");
}

#[test]
fn the_real_shell_gets_the_wrapped_line_as_one_argv_element() {
    let sh = plain_sh();
    *TEST_SHELL.lock().unwrap() = None;
    let place = Place::new(".").unwrap();
    let cmd = command("echo x", Some(&place));
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(&args[..2], ["+m", "-ic"]);
    assert_eq!(args.len(), 3);
    assert!(
        args[2].starts_with(&format!("cd -- '{}' || exit\n", root_of(&sh).display())),
        "{}",
        args[2]
    );
    assert!(args[2].ends_with("EXIT\necho x"), "{}", args[2]);
    assert_eq!(cmd.get_current_dir(), Some(root_of(&sh).as_path()));
    let _ = place.finished(); // never ran: nothing reported
}
