//! The launcher: the terminal UI's process, with the core as its child. The
//! binary re-execs the installed MICA core (`fx-microharness`, no mode flags
//! --- the core is a protocol-only server), pumps the child's protocol lines
//! to the terminal side and its gate answers back down the pipe, and
//! exits with the child's code. The pump calls `route`'s `event_line` and `gate_line` one line at a time,
//! across a pipe; the protocol's own rule (nothing new from the core until a gate is
//! answered) is what makes a single-threaded pump correct. One-shot mode
//! (`-c`, oneshot.rs) is the same session of one turn, drawn to stderr; both
//! find, spawn and check the child through child_utils.rs.
//!
//! A switch of agent is an end and a start: the core says `switch-requested`
//! with the target's stamp and exits, and the launcher spawns a new core on it.

use std::io::{BufRead, BufReader, Write};
use std::process::Child;

use crate::child_utils::{
    argv_for_switch, core_path, install_sigint_forwarding, mismatch, no_core_found, spawn_session,
    speaks_our_protocol, store_pid, switch_target,
};
use crate::route::{self, event_line, gate_line, is_gate};

/// the drawing-mode session, as a process of its own: spawn the core, pump
/// it, return its exit code. The default shape since the step-3 flip.
/// The core is told it may ask for a switch of agent (`switch-requested`):
/// when it does, and has exited, the next core is spawned on the target, with
/// the launch's arguments less the agent they named, and the session goes on
/// in the same window. One core runs one agent for its whole life
pub fn launch(argv: &[String]) -> i32 {
    install_sigint_forwarding();
    let Some(core) = core_path() else {
        eprintln!("{}", no_core_found());
        microprotocol_log::critical!("no core found");
        return 127;
    };
    let mut argv = argv.to_vec();
    loop {
        let mut child = match spawn_session(&core, &argv) {
            Ok(child) => child,
            // the core could not even start: its stderr went straight through
            Err(e) => {
                microprotocol_log::critical!(error = %e, "the core could not be started");
                return 127;
            }
        };
        store_pid(child.id());
        tracing::info!(pid = child.id(), "connected to the core");
        let (code, switch_to) = pump(&mut child);
        let _ = child.stdin.take();
        let status = child.wait();
        store_pid(0);
        let code = match status {
            Ok(status) => status.code().unwrap_or(code),
            Err(_) => code,
        };
        if code != 0 {
            tracing::error!(code, "the core ended with a failure");
        } else {
            tracing::info!(switch = switch_to.is_some(), "lost the core");
        }
        match switch_to {
            // the old core has exited cleanly: start the next on the target
            Some(target) if code == 0 => {
                argv = argv_for_switch(&argv, &target);
                // the new core's replay sends no divider of its own at a start
                crate::replay::divider(&target, false);
            }
            // a switch asked for, then a failing exit: stop, as at any end
            _ => return code,
        }
    }
}

/// the pump: the child's stdout lines out to the terminal side, its gate
/// answers back down the child's stdin, until the child hangs up; with the
/// agent a `switch-requested` line named, if one came (the core's last line)
fn pump(child: &mut Child) -> (i32, Option<String>) {
    let mut stdin = child.stdin.take().expect("child stdin, just piped");
    let stdout = BufReader::new(child.stdout.take().expect("child stdout, just piped")).lines();
    let mut first = true;
    let mut switch_to = None;
    for line in stdout {
        let Ok(line) = line else { break }; // the pipe died; the wait decides the code
        if first {
            first = false;
            // the pair must speak the same protocol; a mismatched pair (an
            // old child under a new parent, say) fails loudly instead of
            // drawing garbage
            if !speaks_our_protocol(&line) {
                eprintln!("{}", mismatch(&line));
                tracing::error!("the core does not speak our protocol");
                return (1, None);
            }
        }
        // a gate request needs an answer before the core moves; anything else
        // is drawing. Unknown types are skipped inside the TUI, per protocol
        if route::is_undecodable_gate(&line) {
            eprintln!("{}", route::undecodable_gate_message(&line));
            tracing::error!("the core sent a gate request this build cannot decode");
            return (1, None);
        }
        if let Some(target) = switch_target(&line) {
            // draws nothing here: `launch` draws the divider once the core has exited
            switch_to = Some(target);
        } else if is_gate(&line) {
            let reply = gate_line(&line);
            let _ = writeln!(stdin, "{reply}");
            let _ = stdin.flush();
        } else {
            event_line(&line);
        }
    }
    // the child is gone: a replay it never ended still draws (the history
    // file is input's, saved at process exit)
    route::finish();
    (0, switch_to) // the code is superseded by the child's own status at the wait
}
