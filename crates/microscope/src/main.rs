//! fx-microscope (MICS) --- the terminal UI for the MICA agent core. This
//! binary is the launcher: it resolves the core (`fx-microharness` beside
//! this executable, or `MICROSCOPE_CORE`), spawns it with the user's argv
//! (no mode flags --- the core is a protocol-only server), and pumps the
//! JSONL wire between the child and the terminal until the session ends.
//! With `-c TEXT`, the session is one turn, drawn to stderr, and the exit
//! code is the turn's outcome.

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // ours before the core's: no core flag or conversation NAME is spelled
    // `-V`/`--version`/`-h`/`--help`, so these tokens can only mean this UI
    if argv
        .iter()
        .any(|a| matches!(a.as_str(), "-V" | "--version" | "-h" | "--help"))
    {
        // the suite's shared wording: the protocol crate's name and release,
        // then the wire this binary speaks, named --- the crate's release
        // moves when no wire has changed, so neither stands for the other
        let protocols = format!(
            "microprotocol {}, UI protocol {}",
            microprotocol::VERSION,
            microprotocol::ui_events::PROTOCOL
        );
        if argv
            .iter()
            .any(|a| matches!(a.as_str(), "-V" | "--version"))
        {
            println!("microscope {} ({protocols})", env!("CARGO_PKG_VERSION"));
        } else {
            println!(
                "microscope {} ({protocols}) --- the terminal UI for the MICA agent core\n\n  microscope [NAME]        a session, drawn\n  microscope -c TEXT       one turn, drawn to stderr, exit code is the turn's outcome\n  microscope --check-data  the fresh-install check: microscope keeps no data, so it prints nothing and exits 0\n  microscope --log-level LEVEL  the plain log's level (trace, debug, info, warning, error, critical)\n\nNAME: a conversation (name, stamp prefix, slug, or `-` for a new one); default `-` for -c",
                env!("CARGO_PKG_VERSION")
            );
        }
        std::process::exit(0);
    }
    // the fresh-install check is answered here, before any core is started
    if microscope::data::asked(&argv) {
        std::process::exit(microscope::data::run(
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        ));
    }
    // the plain log: its flag is ours alone, the core's level is its own
    let argv = match microscope::logging::take_flag(&argv) {
        Ok((rest, level)) => match microscope::logging::start(level.as_deref()) {
            Ok(()) => rest,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        },
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    };
    match microscope::oneshot::take_flag(&argv) {
        Ok(Some((rest, text))) => {
            // one turn is drawn to stderr, so stdout stays a clean pipe, and
            // keeps no readline history: its gate answers neither load the
            // file nor overwrite it
            microscope::output::emit_to_stderr();
            microscope::input::without_history();
            stop(microscope::oneshot::launch(
                &microscope::oneshot::with_default_name(&rest),
                &text,
            ))
        }
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
        Ok(None) => stop(microscope::host::launch(&argv)),
    }
}

/// the end of a run: the stop line of the plain log, then the exit code
fn stop(code: i32) -> ! {
    tracing::info!(code, "stopped");
    std::process::exit(code)
}
