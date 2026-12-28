//! Line input with editing and history (rustyline): every prompt, gate and
//! multi-line block reads through here, and every non-empty line joins the
//! history.
//!
//! The history file is this module's own: loaded at the first read (by then
//! the hello has named the file), saved once at process exit, and left alone
//! entirely by a one-shot (`without_history`, set by `main` for `-c`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rustyline::completion::{Completer, Pair};
use rustyline::config::Configurer;
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{
    Cmd, CompletionType, ConditionalEventHandler, Config, Context, Editor, Event, EventContext,
    EventHandler, Helper, KeyEvent, RepeatCount,
};

use crate::output;
use crate::settings::settings;

/// the outcome of one read
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Line(String),
    /// a line ended by ctrl-D, in a read of several lines (`readline_block`,
    /// `readline_lines`): the line, then the end of the input
    LastLine(String),
    /// ctrl-D on an empty line / end of input
    Eof,
    /// ctrl-C
    Interrupted,
}

struct SlashCompleter;

impl Helper for SlashCompleter {}
impl Highlighter for SlashCompleter {}
impl Validator for SlashCompleter {}
impl Hinter for SlashCompleter {
    type Hint = String;
}

/// the first argument after a command: `rest` is the text after the
/// command (it starts at the space, at `gap` in the line); only a first
/// argument completes, from the values the hello gave that command
fn argument(command: &str, rest: &str, gap: usize) -> (usize, Vec<Pair>) {
    let typed = rest.trim_start();
    if typed.contains([' ', '\t']) {
        return (gap, Vec::new());
    }
    let start = gap + rest.len() - typed.len();
    let values = settings()
        .and_then(|s| s.arguments.get(command).cloned())
        .unwrap_or_default();
    let matches = values
        .into_iter()
        .filter(|v| v.starts_with(typed))
        .map(|v| Pair {
            display: v.clone(),
            replacement: v,
        })
        .collect();
    (start, matches)
}

impl Completer for SlashCompleter {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        // only a command line completes: its first word, or the argument after it
        let start = line.len() - line.trim_start().len();
        let head = &line[start.min(pos)..pos];
        if pos < start || !head.starts_with('/') {
            return Ok((pos, Vec::new()));
        }
        if let Some(gap) = head.find([' ', '\t']) {
            return Ok(argument(&head[1..gap], &head[gap..], start + gap));
        }
        let stem = &head[1..];
        let names = settings()
            .map(|s| s.completions.clone())
            .unwrap_or_default();
        let matches = names
            .iter()
            .filter(|name| name.starts_with(stem))
            .map(|name| Pair {
                display: format!("/{name}"),
                replacement: format!("/{name}"),
            })
            .collect();
        Ok((start, matches))
    }
}

type Rl = Editor<SlashCompleter, DefaultHistory>;

static EDITOR: Mutex<Option<Rl>> = Mutex::new(None);

/// this read is one of several lines, ended as a whole by ctrl-D: a ctrl-D
/// with text on the line ends the line, then the input (`LastLine`)
static CTRL_D_ENDS_LINE: AtomicBool = AtomicBool::new(false);

/// the read that just ended was ended by such a ctrl-D
static ENDED_BY_CTRL_D: AtomicBool = AtomicBool::new(false);

/// ctrl-D, as a shell has it: on an empty line the end of input (the editor's
/// own EOF); with text, in a read of several lines, the line accepted and
/// the input ended after it; with text anywhere else the editor's own
/// delete-forward (a draft is never lost)
struct CtrlD;

impl ConditionalEventHandler for CtrlD {
    fn handle(&self, _: &Event, _: RepeatCount, _: bool, ctx: &EventContext) -> Option<Cmd> {
        ctrl_d(ctx.line())
    }
}

/// what ctrl-D does on `line`: None for the editor's own
fn ctrl_d(line: &str) -> Option<Cmd> {
    if line.is_empty() || !CTRL_D_ENDS_LINE.load(Ordering::SeqCst) {
        return None;
    }
    ENDED_BY_CTRL_D.store(true, Ordering::SeqCst);
    Some(Cmd::AcceptLine)
}

fn editor_config() -> Option<Config> {
    Some(
        Config::builder()
            .max_history_size(1000)
            .ok()?
            .auto_add_history(false)
            .completion_type(CompletionType::List)
            .build(),
    )
}

fn new_editor() -> Option<Rl> {
    let cfg = editor_config()?;
    let mut editor = Rl::with_config(cfg).ok()?;
    editor.set_helper(Some(SlashCompleter));
    editor.bind_sequence(
        KeyEvent::ctrl('D'),
        EventHandler::Conditional(Box::new(CtrlD)),
    );
    Some(editor)
}

fn with_editor<T>(f: impl FnOnce(&mut Rl) -> T) -> Option<T> {
    let mut guard = EDITOR.lock().expect("editor lock");
    if guard.is_none() {
        *guard = Some(new_editor()?);
    }
    guard.as_mut().map(f)
}

/// forget keystrokes the line editor read ahead but has not handed out yet:
/// the kernel flush at an approval gate cannot reach them. a fresh editor,
/// keeping the history.
pub fn discard_typeahead() {
    let mut guard = EDITOR.lock().expect("editor lock");
    if let Some(old) = guard.as_mut() {
        if let Some(mut fresh) = new_editor() {
            *fresh.history_mut() = std::mem::take(old.history_mut());
            *guard = Some(fresh);
        }
    }
}

#[cfg(test)]
mod typeahead_tests {
    use super::*;
    use microscope_testkit::serial;
    use rustyline::history::History as _;

    #[test]
    fn discarding_the_typeahead_swaps_editors_keeping_history() {
        let _g = serial();
        {
            let mut guard = EDITOR.lock().unwrap();
            *guard = Some(new_editor().expect("editor"));
            let editor = guard.as_mut().unwrap();
            let history = editor.history_mut();
            history.add("earlier line").unwrap();
        }
        discard_typeahead();
        let kept = {
            let guard = EDITOR.lock().unwrap();
            let editor = guard.as_ref().expect("a fresh editor stands in");
            editor
                .history()
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        }; // the guard drops before the cleanup lock below
        assert_eq!(kept, vec!["earlier line".to_string()]);
        *EDITOR.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod ctrl_d_tests {
    use super::*;
    use microscope_testkit::serial;

    /// ctrl-D on an empty line is always the editor's EOF; with text, the
    /// line is accepted (and marked) only in a read of several lines,
    /// elsewhere the editor deletes forward
    #[test]
    fn ctrl_d_ends_the_line_only_with_text_in_a_read_of_several() {
        let _g = serial();
        CTRL_D_ENDS_LINE.store(false, Ordering::SeqCst);
        ENDED_BY_CTRL_D.store(false, Ordering::SeqCst);
        assert_eq!(ctrl_d(""), None);
        assert_eq!(ctrl_d("draft"), None);
        assert!(!ENDED_BY_CTRL_D.load(Ordering::SeqCst));
        CTRL_D_ENDS_LINE.store(true, Ordering::SeqCst);
        assert_eq!(ctrl_d(""), None);
        assert!(!ENDED_BY_CTRL_D.load(Ordering::SeqCst));
        assert_eq!(ctrl_d("last line"), Some(Cmd::AcceptLine));
        assert!(ENDED_BY_CTRL_D.swap(false, Ordering::SeqCst));
        CTRL_D_ENDS_LINE.store(false, Ordering::SeqCst);
    }
}

/// the host's choice (it lives in the state dir)
pub fn history_file() -> PathBuf {
    settings()
        .map(|s| s.history_file.clone())
        .unwrap_or_default()
}

/// does this process keep a history file? a session does; a one-shot does not
static KEEPS_HISTORY: AtomicBool = AtomicBool::new(true);

/// has the history file been loaded (and its save at exit arranged)?
static HISTORY_LOADED: AtomicBool = AtomicBool::new(false);

/// this process neither loads nor saves the history file (`-c`: one turn,
/// whose few gate answers are not worth recalling)
pub fn without_history() {
    KEEPS_HISTORY.store(false, Ordering::SeqCst);
}

/// before a read: load the history file once, as soon as the settings name
/// it, and arrange its save at exit. Reads only come after the hello, so the
/// first read is the first moment the file is known
fn ensure_history() {
    if !KEEPS_HISTORY.load(Ordering::SeqCst)
        || HISTORY_LOADED.load(Ordering::SeqCst)
        || settings().is_none()
    {
        return;
    }
    HISTORY_LOADED.store(true, Ordering::SeqCst);
    load_history();
    save_at_exit();
}

/// the save needs no caller: every way out of the launcher is
/// `std::process::exit` (in `main`), which runs atexit hooks but no drops
#[cfg(not(test))]
fn save_at_exit() {
    // SAFETY: registers a plain extern "C" fn with no captured state
    unsafe { libc::atexit(saved_at_exit) };
}

/// in tests, record the arrangement instead: a hook would fire when the test
/// binary exits, long after its temp dir has gone
#[cfg(test)]
static SAVE_ARRANGED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
fn save_at_exit() {
    SAVE_ARRANGED.store(true, Ordering::SeqCst);
}

/// the atexit hook: a panic must not cross into C, and a failed save is not
/// worth one
extern "C" fn saved_at_exit() {
    let _ = std::panic::catch_unwind(save_history);
}

fn load_history() {
    let file = history_file();
    with_editor(|e| {
        let _ = e.load_history(&file); // missing or corrupted history is not worth dying over
    });
}

fn save_history() {
    let file = history_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    with_editor(|e| {
        let _ = e.save_history(&file);
    });
    // rustyline skips the write with nothing new to save; readline's
    // write_history_file always leaves the file behind (empty when there is no history)
    if !file.exists() {
        let _ = std::fs::write(&file, "");
    }
}

/// how a read takes bracketed paste and ctrl-D
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mode {
    bracketed_paste: bool,
    /// one of several lines: ctrl-D with text ends the line, then the input
    several_lines: bool,
}

/// read one line. a multi-line prompt prints its leading lines first and
/// hands the editor only the last (readline repaints from the cursor anyway);
/// the \x01..\x02 non-printing markers GNU readline uses are dropped.
pub fn readline(prompt: &str) -> Input {
    read(
        prompt,
        Mode {
            bracketed_paste: true,
            several_lines: false,
        },
    )
}

/// read one line of an answer of several (the ask-human reply): as
/// `readline`, but a ctrl-D with text ends the line and the answer
pub fn readline_lines(prompt: &str) -> Input {
    read(
        prompt,
        Mode {
            bracketed_paste: true,
            several_lines: true,
        },
    )
}

/// read one line of a `>>` block: as `readline`, but with bracketed paste
/// off, so a pasted block arrives as the lines it holds, each read (and drawn)
/// on its own `>>` row, as typed lines are. With it on, the whole paste lands
/// in one editor buffer, which the editor repaints by moving up a row per
/// line: past the top of the window the moves stop, and a paste taller than
/// the window is drawn a second time. A ctrl-D with text ends the line and the
/// block, as `readline_lines`
pub fn readline_block(prompt: &str) -> Input {
    read(
        prompt,
        Mode {
            bracketed_paste: false,
            several_lines: true,
        },
    )
}

fn read(prompt: &str, mode: Mode) -> Input {
    let prompt: String = prompt
        .chars()
        .filter(|c| *c != '\x01' && *c != '\x02')
        .collect();
    let (head, last) = match prompt.rfind('\n') {
        Some(i) => (&prompt[..=i], &prompt[i + 1..]),
        None => ("", prompt.as_str()),
    };
    if !head.is_empty() {
        output::emit(head);
    }
    ensure_history();
    CTRL_D_ENDS_LINE.store(mode.several_lines, Ordering::SeqCst);
    ENDED_BY_CTRL_D.store(false, Ordering::SeqCst);
    let result = with_editor(|e| {
        e.enable_bracketed_paste(mode.bracketed_paste);
        let read = e.readline(last);
        e.enable_bracketed_paste(true);
        if let Ok(line) = &read {
            if !line.trim().is_empty() {
                let _ = e.add_history_entry(line.as_str());
            }
        }
        read
    });
    CTRL_D_ENDS_LINE.store(false, Ordering::SeqCst);
    let by_ctrl_d = ENDED_BY_CTRL_D.swap(false, Ordering::SeqCst);
    match result {
        Some(Ok(line)) if by_ctrl_d => Input::LastLine(line),
        Some(Ok(line)) => Input::Line(line),
        Some(Err(ReadlineError::Interrupted)) => Input::Interrupted,
        Some(Err(_)) | None => Input::Eof,
    }
}

/// the terminal's echo off for as long as this lives (a `>>` block): the line
/// editor turns the terminal back to its own mode between reads, and a pasted
/// line arriving in that gap would be echoed by the terminal and then drawn
/// by the editor's next read, so shown twice. With the echo off, the editor's
/// mode between reads is the echo-less one; the drop puts the terminal back.
/// Nothing at all when stdin is not a terminal
pub struct EchoOff {
    saved: Option<libc::termios>,
}

impl EchoOff {
    pub fn new() -> EchoOff {
        EchoOff { saved: echo_off(0) }
    }
}

impl Default for EchoOff {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        if let Some(saved) = &self.saved {
            // SAFETY: tcsetattr on fd 0 with the termios tcgetattr filled in
            unsafe { libc::tcsetattr(0, libc::TCSANOW, saved) };
        }
    }
}

/// clear `fd`'s ECHO; its mode before, or None when it is not a terminal
fn echo_off(fd: libc::c_int) -> Option<libc::termios> {
    // SAFETY: tcgetattr/tcsetattr on an fd, with a zeroed termios filled in by tcgetattr
    unsafe {
        let mut attr: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut attr) != 0 {
            return None;
        }
        let saved = attr;
        attr.c_lflag &= !libc::ECHO;
        libc::tcsetattr(fd, libc::TCSANOW, &attr);
        Some(saved)
    }
}

#[cfg(test)]
mod echo_tests {
    use super::*;

    /// on a pipe (no terminal) the guard is inert: nothing saved, nothing restored
    #[test]
    fn the_echo_guard_leaves_a_non_terminal_alone() {
        let mut fds = [0; 2];
        // SAFETY: pipe fills the two fds
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        assert!(echo_off(fds[0]).is_none());
        // SAFETY: closing the fds just opened
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        drop(EchoOff::default()); // the tests' stdin is no terminal either
    }
}

/// completion and persistent history
#[cfg(test)]
mod history_tests {
    use super::*;
    use microscope_testkit::Env;

    /// the settings the agent hands over: a history file in the state dir,
    /// and its slash commands (a few, in their table's order)
    fn configure(history_file: PathBuf) {
        crate::configure(crate::Settings {
            prompt_template: String::new(),
            tab_title_template: String::new(),
            alert_sound: String::new(),
            microspace: PathBuf::new(),
            history_file,
            arguments: [
                (
                    "provider".to_string(),
                    vec!["default".to_string(), "claude-code".to_string()],
                ),
                (
                    "agent-wake".to_string(),
                    vec!["current".to_string(), "engineer".to_string()],
                ),
            ]
            .into(),
            completions: ["quit", "remember", "rename-convo", "version"]
                .map(String::from)
                .to_vec(),
            log: |_, _| {},
        });
    }

    fn complete(line: &str) -> (usize, Vec<String>) {
        configure(PathBuf::new());
        let history = DefaultHistory::new();
        let ctx = Context::new(&history);
        let (start, pairs) = SlashCompleter.complete(line, line.len(), &ctx).unwrap();
        (start, pairs.into_iter().map(|p| p.replacement).collect())
    }

    #[test]
    fn slash_completer_matches_prefix_and_declares_done() {
        // COMMANDS order, and nothing past the matches
        assert_eq!(complete("/re").1, ["/remember", "/rename-convo"]);
        assert_eq!(complete("/zzz").1, Vec::<String>::new());
        assert_eq!(complete("/").1.len(), 4);
    }

    #[test]
    fn slash_completer_only_completes_a_command_line() {
        assert_eq!(complete("/q"), (0, vec!["/quit".to_string()]));
        // a word without a slash, or in a sentence, gets nothing
        assert_eq!(complete("re").1, Vec::<String>::new());
        assert_eq!(complete("say /ver").1, Vec::<String>::new());
    }

    #[test]
    fn slash_completer_completes_the_first_argument() {
        assert_eq!(complete("/provider d"), (10, vec!["default".to_string()]));
        assert_eq!(complete("/provider ").1, ["default", "claude-code"]);
        assert_eq!(complete("/agent-wake e"), (12, vec!["engineer".to_string()]));
        assert_eq!(complete("  /agent-wake c"), (14, vec!["current".to_string()]));
        // a command with no values, or a second argument, gets nothing
        assert_eq!(complete("/quit /ver").1, Vec::<String>::new());
        assert_eq!(complete("/provider default x").1, Vec::<String>::new());
        assert_eq!(complete("/provider z").1, Vec::<String>::new());
    }

    #[test]
    fn slash_completer_ignores_spaces_before_the_slash() {
        assert_eq!(complete("  /ver"), (2, vec!["/version".to_string()]));
    }

    #[test]
    fn the_editor_lists_its_matches() {
        let cfg = editor_config().unwrap();
        assert_eq!(cfg.completion_type(), CompletionType::List);
    }

    /// a fresh state dir, the editor's history emptied (offline: no fake
    /// model, so it binds no port and runs in the sandbox)
    fn fresh() -> (Env, microscope_testkit::Entered) {
        let env = Env::offline();
        let entered = env.enter();
        configure(env.state_dir().join("readline-history"));
        with_editor(|e| e.clear_history().unwrap());
        (env, entered)
    }

    #[test]
    fn history_round_trip() {
        let (env, _g) = fresh();
        assert_eq!(history_file(), env.state_dir().join("readline-history"));
        save_history(); // no entries yet; must not fail
        load_history();
        assert!(history_file().exists());
        with_editor(|e| e.add_history_entry("remember me").unwrap());
        save_history();
        with_editor(|e| e.clear_history().unwrap());
        load_history();
        assert_eq!(
            with_editor(|e| e.history().iter().cloned().collect::<Vec<_>>()).unwrap(),
            ["remember me"]
        );
        with_editor(|e| e.clear_history().unwrap());
    }

    #[test]
    fn load_history_survives_missing_file() {
        let (_env, _g) = fresh();
        assert!(!history_file().exists());
        load_history(); // must not fail
        assert_eq!(with_editor(|e| e.history().iter().count()), Some(0));
    }

    #[test]
    fn load_history_survives_corrupt_file() {
        let (env, _g) = fresh();
        std::fs::create_dir_all(env.state_dir()).unwrap();
        std::fs::write(history_file(), b"\x00 garbage not a history file\xff\xfe").unwrap();
        load_history(); // must not fail
        with_editor(|e| e.clear_history().unwrap());
    }

    #[test]
    fn save_history_survives_unwritable_dir() {
        let (env, _g) = fresh();
        let blocker = env.root.join("blocker");
        std::fs::write(&blocker, "").unwrap(); // the state dir cannot be made under a file
        configure(blocker.join("sub").join("readline-history"));
        save_history(); // must not fail
        assert!(!history_file().exists());
    }

    /// sandbox-safe: a temp dir and the history state reset, without the
    /// testkit's `Env` (whose fake model binds a localhost port)
    fn fresh_in(dir: &tempfile::TempDir) -> PathBuf {
        let file = dir.path().join("readline-history");
        configure(file.clone());
        KEEPS_HISTORY.store(true, Ordering::SeqCst);
        HISTORY_LOADED.store(false, Ordering::SeqCst);
        SAVE_ARRANGED.store(false, Ordering::SeqCst);
        with_editor(|e| e.clear_history().unwrap());
        file
    }

    fn entries() -> Vec<String> {
        with_editor(|e| e.history().iter().cloned().collect()).unwrap()
    }

    #[test]
    fn the_first_read_loads_the_history_once_and_arranges_its_save() {
        let _g = microscope_testkit::serial();
        let dir = tempfile::tempdir().unwrap();
        let file = fresh_in(&dir);
        std::fs::write(&file, "#V2\nearlier session\n").unwrap();
        ensure_history();
        assert_eq!(entries(), ["earlier session"]);
        assert!(HISTORY_LOADED.load(Ordering::SeqCst) && SAVE_ARRANGED.load(Ordering::SeqCst));
        // a later read loads nothing again
        std::fs::write(&file, "#V2\nsomething else\n").unwrap();
        ensure_history();
        assert_eq!(entries(), ["earlier session"]);
        with_editor(|e| e.clear_history().unwrap());
    }

    #[test]
    fn nothing_loads_before_the_settings_name_the_file() {
        let _g = microscope_testkit::serial();
        let dir = tempfile::tempdir().unwrap();
        fresh_in(&dir);
        crate::settings::unconfigure();
        ensure_history();
        assert!(!HISTORY_LOADED.load(Ordering::SeqCst) && !SAVE_ARRANGED.load(Ordering::SeqCst));
    }

    #[test]
    fn a_process_without_history_neither_loads_nor_saves() {
        let _g = microscope_testkit::serial();
        let dir = tempfile::tempdir().unwrap();
        let file = fresh_in(&dir);
        std::fs::write(&file, "#V2\nearlier session\n").unwrap();
        without_history();
        ensure_history();
        assert!(entries().is_empty());
        assert!(!HISTORY_LOADED.load(Ordering::SeqCst) && !SAVE_ARRANGED.load(Ordering::SeqCst));
        KEEPS_HISTORY.store(true, Ordering::SeqCst);
    }

    #[test]
    fn the_exit_hook_saves_what_the_session_added_to_what_it_loaded() {
        let _g = microscope_testkit::serial();
        let dir = tempfile::tempdir().unwrap();
        let file = fresh_in(&dir);
        std::fs::write(&file, "#V2\nearlier session\n").unwrap();
        ensure_history();
        with_editor(|e| e.add_history_entry("this session").unwrap());
        saved_at_exit();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("earlier session") && text.contains("this session"),
            "{text}"
        );
        with_editor(|e| e.clear_history().unwrap());
    }

    #[test]
    fn history_is_capped() {
        // regression: the real history file once hit 1.8 GB --- at most 1000 entries persist
        let (_env, _g) = fresh();
        with_editor(|e| {
            for i in 0..2000 {
                e.add_history_entry(format!("prompt {i}")).unwrap();
            }
        });
        save_history();
        let text = std::fs::read_to_string(history_file()).unwrap();
        let entries: Vec<&str> = text.lines().filter(|l| l.starts_with("prompt ")).collect();
        assert!(!entries.is_empty()); // the write must not be vacuously passing
        assert!(entries.len() <= 1000, "{}", entries.len());
        assert_eq!(entries.last(), Some(&"prompt 1999")); // the newest kept
        with_editor(|e| e.clear_history().unwrap());
    }
}
