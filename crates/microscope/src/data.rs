//! `--check-data`: the fresh-install check (fx-agents-arch's
//! `docs/fresh-install-design.md`), answered by microscope itself and never
//! forwarded to the core, so the installer hears microscope's answer under
//! microscope's name. microscope keeps no data of its own (no config, state,
//! conversations, mail or caches), so it finds nothing: no output, exit 0.
//! The output and exit codes go through the suite's shared `datacheck`.

use std::io::Write;

use microprotocol_util::datacheck::{self, DataFinding};

/// the flag, as the installer spells it
pub const FLAG: &str = "--check-data";

/// does the command line ask for the check? Like `--version`, no core flag
/// or conversation NAME is spelled this, so the token can only mean this UI
pub fn asked(argv: &[String]) -> bool {
    argv.iter().any(|a| a == FLAG)
}

/// what microscope cannot read: nothing, for it reads no data of its own
/// (any PATH arguments name locations to look in, and there is nothing of
/// microscope's in them)
fn findings() -> Result<Vec<DataFinding>, String> {
    Ok(Vec::new())
}

/// run the check: findings to `out` as JSON lines, a failure to `err`; the exit code
pub fn run(out: &mut impl Write, err: &mut impl Write) -> i32 {
    datacheck::run(findings, out, err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn the_flag_is_found_wherever_it_stands() {
        assert!(asked(&argv(&["--check-data"])));
        assert!(asked(&argv(&["--check-data", "/some/path"])));
        assert!(asked(&argv(&["/some/path", "--check-data"])));
        assert!(!asked(&argv(&[])));
        assert!(!asked(&argv(&["my-convo", "--safe-mode"])));
    }

    #[test]
    fn microscope_finds_nothing_prints_nothing_and_exits_0() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run(&mut out, &mut err), 0);
        assert!(out.is_empty() && err.is_empty());
    }
}
