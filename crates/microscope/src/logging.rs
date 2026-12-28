//! The plain log (`$(user-state)/logs/fx-microscope/`): the level, from
//! `--log-level`, else `[microscope] log-level` in the config files, else
//! info; and the start of the log itself (microprotocol-log).
//!
//! The config files, most specific first (the order the core reads them):
//! the microspace's `config.local.toml` and `config.toml`, then the user's
//! `microspace.local.toml` and `microspace.toml`. The first that sets the key wins.

use std::path::{Path, PathBuf};

use microprotocol_log::{Level, Options, ParseLevelError};

/// the starter's level, below the flag and above the config
pub const LEVEL_ENV: &str = "FX_LOG_LEVEL";

/// the program's log folder name
pub const PROGRAM: &str = "fx-microscope";

/// the flag, taken out of the arguments: `(rest, value)`. The core does not
/// get it, as the core's level is its own (`[harness] log-level`). The scan
/// stops at `--`, and the text after `-c` or `--command` is never the flag
pub fn take_flag(argv: &[String]) -> Result<(Vec<String>, Option<String>), String> {
    let mut rest = Vec::with_capacity(argv.len());
    let mut value = None;
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            rest.push(a.clone());
            rest.extend(it.by_ref().cloned());
        } else if a == "-c" || a == "--command" {
            rest.push(a.clone());
            rest.extend(it.next().cloned());
        } else if a == "--log-level" {
            match it.next() {
                Some(v) => value = Some(v.clone()),
                None => return Err("microscope: usage: --log-level LEVEL --- it names no level".into()),
            }
        } else if let Some(v) = a.strip_prefix("--log-level=") {
            value = Some(v.to_string());
        } else {
            rest.push(a.clone());
        }
    }
    Ok((rest, value))
}

/// `[microscope] log-level` of the first file, in the order given, that sets it
pub fn config_level(files: &[PathBuf]) -> Option<String> {
    files.iter().find_map(|file| {
        let text = std::fs::read_to_string(file).ok()?;
        let table: toml::Table = text.parse().ok()?;
        table.get("microscope")?.get("log-level")?.as_str().map(str::to_string)
    })
}

/// the config files for a microspace dotdir and a user-config dir, most specific first
pub fn config_files(dotdir: &Path, user_config: &Path) -> Vec<PathBuf> {
    vec![
        dotdir.join("config.local.toml"),
        dotdir.join("config.toml"),
        user_config.join("microspace.local.toml"),
        user_config.join("microspace.toml"),
    ]
}

/// the level to log at: the flag, else `FX_LOG_LEVEL`, else the config files here, else info
pub fn level(flag: Option<&str>) -> Result<Level, ParseLevelError> {
    let env = std::env::var(LEVEL_ENV).ok().filter(|v| !v.is_empty());
    let root = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    level_in(&root, &microprotocol_util::locations::config_dir(), flag, env.as_deref())
}

/// [`level`] for a microspace root and a user-config dir, the environment's value handed in
pub fn level_in(root: &str, user_config: &Path, flag: Option<&str>, env: Option<&str>) -> Result<Level, ParseLevelError> {
    let dotdir = microprotocol_util::locations::find_microspace_dotdir(root);
    let config = config_level(&config_files(&dotdir, user_config));
    microprotocol_log::resolve(flag.or(env), config.as_deref())
}

/// start the log; a failure to open it is never the program's error. `Err` is a bad level
pub fn start(flag: Option<&str>) -> Result<(), String> {
    let level = level(flag).map_err(|e| format!("microscope: {e}"))?;
    // stderr stays the screen's: the terminal UI draws there in a one-turn run
    let _ = microprotocol_log::init(PROGRAM, Options::new(level));
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "started");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_flag_is_taken_out_in_both_forms() {
        let (rest, v) = take_flag(&argv(&["a", "--log-level", "debug", "b"])).unwrap();
        assert_eq!((rest, v), (argv(&["a", "b"]), Some("debug".into())));
        let (rest, v) = take_flag(&argv(&["--log-level=trace"])).unwrap();
        assert_eq!((rest, v), (argv(&[]), Some("trace".into())));
        assert_eq!(take_flag(&argv(&["a"])).unwrap(), (argv(&["a"]), None));
        assert!(take_flag(&argv(&["--log-level"])).is_err());
        let kept = argv(&["-c", "--log-level", "x", "--", "--log-level", "y"]);
        assert_eq!(take_flag(&kept).unwrap(), (kept.clone(), None));
    }

    #[test]
    fn the_first_file_that_sets_the_key_wins() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (dir.path().join("a.toml"), dir.path().join("b.toml"), dir.path().join("missing.toml"));
        std::fs::write(&a, "[microscope]\nother = 1\n").unwrap();
        std::fs::write(&b, "[microscope]\nlog-level = \"debug\"\n").unwrap();
        assert_eq!(config_level(&[c.clone(), a.clone(), b.clone()]).as_deref(), Some("debug"));
        assert_eq!(config_level(&[c, a]), None);
    }

    #[test]
    fn a_broken_file_is_skipped_and_files_run_specific_first() {
        let files = config_files(Path::new("/m/.microspace"), Path::new("/u"));
        assert!(files[0].ends_with("config.local.toml") && files[3].ends_with("microspace.toml"));
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.toml");
        std::fs::write(&bad, "not [valid").unwrap();
        assert_eq!(config_level(&[bad]), None);
    }

    #[test]
    fn the_level_goes_flag_then_env_then_config_and_a_bad_one_names_its_value() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ms");
        std::fs::create_dir_all(root.join(".microspace")).unwrap();
        std::fs::write(root.join(".microspace/config.toml"), "[microscope]\nlog-level = \"debug\"\n").unwrap();
        let (r, u) = (root.to_str().unwrap(), dir.path().join("user"));
        assert_eq!(level_in(r, &u, None, None).unwrap(), Level::Debug);
        assert_eq!(level_in(r, &u, None, Some("warning")).unwrap(), Level::Warning);
        assert_eq!(level_in(r, &u, Some("error"), Some("warning")).unwrap(), Level::Error);
        std::fs::write(root.join(".microspace/config.toml"), "[microscope]\nlog-level = \"loud\"\n").unwrap();
        let err = level_in(r, &u, None, None).unwrap_err();
        assert!(err.to_string().contains("loud"), "{err}");
    }

    #[test]
    fn flag_beats_config_and_a_bad_level_is_an_error() {
        assert_eq!(microprotocol_log::resolve(Some("warning"), Some("debug")).unwrap(), Level::Warning);
        assert!(microprotocol_log::resolve(None, Some("loud")).is_err());
    }
}
