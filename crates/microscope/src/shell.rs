//! The human's `$` and `$$` escapes, on this terminal: a line run by the
//! user's own interactive zsh, in the foreground, with the terminal's stdin
//! --- typed by the human, so never sandboxed.
//!
//! `zsh -i` sources ~/.zshrc, so aliases and functions behave as at the
//! human's own prompt; `+m` turns job control off (an interactive zsh would
//! otherwise take the terminal's foreground and, killed by ^C, never hand it
//! back). The line is one argv element, so zsh alone parses it.
//!
//! A line runs in the conversation's working directory (the gate's `cwd`),
//! and reports where its shell finished, as fx-microtoolbox's run-shell does:
//! an EXIT trap writes `pwd -P` to a file of this side's (not to stderr, which
//! a `$` line shares with the terminal), leaving the exit status alone.

use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use microprotocol::ui_events::{Activity, GateReply};
use microprotocol_util::workdir;

use crate::render;
use crate::settings::settings;

const SHELL: [&str; 3] = ["zsh", "+m", "-ic"];

/// a signal death as a shell reports it: 128 + the signal (^C is 130)
fn shell_style(status: std::process::ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// the microspace's config dotdir, for the pin children of `$` and `$$`
/// inherit: `.microspace`
fn dotdir(microspace: &Path) -> PathBuf {
    microspace.join(".microspace")
}

/// where a line runs, and the file its shell reports its final directory in
pub struct Place {
    /// the microspace root as the kernel sees it: `pwd -P` is canonical, so
    /// the root it is judged against is too
    root: PathBuf,
    start: PathBuf,
    report: PathBuf,
}

impl Place {
    /// the working directory `cwd` under the hello's
    /// microspace; None before the hello, with nothing to anchor it to. A
    /// directory that has gone runs the line at the root, saying so (its
    /// final directory then brings the harness back to where the shell is)
    pub fn new(cwd: &str) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let microspace = settings()?.microspace.clone();
        let root = std::fs::canonicalize(&microspace).unwrap_or(microspace);
        let cwd = workdir::or_root(Some(cwd));
        let dir = workdir::resolve(&root, &cwd);
        let start = if dir.is_dir() {
            dir
        } else {
            render::shell_note(&format!(
                "[the working directory {} is not a directory any more, so this runs at $/]",
                workdir::shown(&cwd)
            ));
            root.clone()
        };
        let report = std::env::temp_dir().join(format!(
            "microscope-cwd-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_file(&report);
        Some(Self {
            root,
            start,
            report,
        })
    }

    /// the line, wrapped: into the start directory (after ~/.zshrc, which may
    /// `cd`), and the EXIT trap that reports the final one
    fn script(&self, line: &str) -> String {
        format!(
            "cd -- {} || exit\n__microscope_cwd_report={}\ntrap 'pwd -P >| \"$__microscope_cwd_report\"' EXIT\n{line}",
            sh_quote(&self.start.to_string_lossy()),
            sh_quote(&self.report.to_string_lossy())
        )
    }

    /// where the line's shell finished, as the gate's reply carries it:
    /// (`cwd` inside the microspace, `cwd_outside` beyond it), neither when
    /// unknown (no report: a syntax error, an `exec`)
    pub fn finished(self) -> (Option<String>, Option<String>) {
        let reported = std::fs::read_to_string(&self.report).ok();
        let _ = std::fs::remove_file(&self.report);
        match reported
            .as_deref()
            .map(|r| r.strip_suffix('\n').unwrap_or(r))
        {
            None | Some("") => (None, None),
            Some(dir) => match workdir::relative(&self.root, Path::new(dir)) {
                Some(cwd) => (Some(cwd), None),
                None => (None, Some(dir.to_string())),
            },
        }
    }
}

/// a word the shell reads back verbatim
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn command(line: &str, place: Option<&Place>) -> Command {
    #[cfg(test)]
    let shell: Vec<&str> = TEST_SHELL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or(SHELL.to_vec());
    #[cfg(not(test))]
    let shell = SHELL;
    let mut cmd = Command::new(shell[0]);
    match place {
        Some(place) => cmd
            .args(&shell[1..])
            .arg(place.script(line))
            .current_dir(&place.start),
        None => cmd.args(&shell[1..]).arg(line),
    };
    if let Some(settings) = settings() {
        if place.is_none() {
            cmd.current_dir(&settings.microspace);
        }
        // the pins a session's own tools expect: the core sets its own in its
        // process; the passthrough shell derives the same pair from the wire's
        // microspace
        cmd.env(
            microprotocol_util::locations::MICROSPACE_ENV_VAR,
            &settings.microspace,
        );
        cmd.env(
            microprotocol_util::locations::MICROSPACE_DOTDIR_ENV_VAR,
            dotdir(&settings.microspace),
        );
    }
    cmd
}

/// a test's stand-in for the human's zsh (`sh -c`: no ~/.zshrc dependence)
#[cfg(test)]
pub static TEST_SHELL: std::sync::Mutex<Option<Vec<&'static str>>> = std::sync::Mutex::new(None);

/// the `shell` gate: the human's own zsh, foregrounded on this terminal, its
/// output drawn raw as it arrives. `$` answers with an empty output (it was
/// drawn live, and nothing files it); `$$` answers with the captured text,
/// for the core to file. It runs in `cwd`, the conversation's working
/// directory, and the reply says where it finished
pub fn gate(command: &str, shared: bool, cwd: &str) -> GateReply {
    if command.is_empty() {
        render::shell_usage();
        return GateReply::Shell {
            command: String::new(),
            output: String::new(),
            code: 0,
            cwd: None,
            cwd_outside: None,
        };
    }
    render::set_title(Activity::Working);
    let place = Place::new(cwd);
    let (output, code) = if shared {
        capture(command, place.as_ref())
    } else {
        let code = run(command, place.as_ref());
        render::shell_ended(code);
        (String::new(), code)
    };
    render::set_title(Activity::Idle);
    let (cwd, cwd_outside) = place.map(Place::finished).unwrap_or_default();
    GateReply::Shell {
        command: command.to_string(),
        output,
        code: code as i64,
        cwd,
        cwd_outside,
    }
}

/// `$`: the command's output goes straight to the terminal, untouched
pub fn run(line: &str, place: Option<&Place>) -> i32 {
    // the terminal's ^C reaches the shell (same process group) and the
    // host's abort flag; the flag is cleared after, so the session carries on
    let code = match command(line, place).status() {
        Ok(status) => shell_style(status),
        Err(e) => {
            render::shell_failed(&e);
            127
        }
    };
    after_child();
    code
}

/// `$$`: the output is echoed line by line as it arrives and also kept, stdout
/// and stderr interleaved as a terminal would show them: (output, exit code)
pub fn capture(line: &str, place: Option<&Place>) -> (String, i32) {
    let mut output = String::new();
    let exit_code = match std::io::pipe() {
        Ok((mut reader, writer)) => {
            let child = writer.try_clone().map(Stdio::from).and_then(|err| {
                command(line, place)
                    .stdout(Stdio::from(writer))
                    .stderr(err)
                    .stdin(Stdio::inherit())
                    .spawn()
            });
            match child {
                Ok(mut child) => {
                    let mut buf = [0u8; 8192];
                    let mut pending: Vec<u8> = Vec::new();
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                pending.extend_from_slice(&buf[..n]);
                                while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                                    let line: Vec<u8> = pending.drain(..=i).collect();
                                    let text = String::from_utf8_lossy(&line).into_owned();
                                    render::raw(&text);
                                    output.push_str(&text);
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }
                    if !pending.is_empty() {
                        let text = String::from_utf8_lossy(&pending).into_owned();
                        render::raw(&text);
                        output.push_str(&text);
                    }
                    child.wait().map(shell_style).unwrap_or(1)
                }
                Err(e) => {
                    render::shell_failed(&e);
                    127
                }
            }
        }
        Err(_) => 1,
    };
    after_child();
    (output, exit_code)
}

/// clear the ^C the child consumed, and reclaim the terminal's foreground
/// group (belt and braces for a ~/.zshrc that turns `monitor` back on)
fn after_child() {
    microprotocol_util::spawn::take_abort();
    // SAFETY: plain terminal syscalls on fd 0; SIGTTOU ignored around tcsetpgrp
    unsafe {
        if libc::isatty(0) == 0 {
            return;
        }
        let mine = libc::getpgrp();
        if libc::tcgetpgrp(0) == mine {
            return;
        }
        let previous = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        libc::tcsetpgrp(0, mine);
        libc::signal(libc::SIGTTOU, previous);
    }
}

#[cfg(test)]
mod tests;
