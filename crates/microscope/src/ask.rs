//! The human gates' terminal side: the prompt (the configured template, or a
//! `>>` block's marker), the approval read (`[y]es / [n]o / [5] minutes / [s]how`, `show` answered here)
//! and the ask-human block. Each returns the human's raw answer; what it
//! means --- the verdict, the five-minute pass, the session log --- is the
//! core's, on the other side of the wire. The gates read through `input`
//! and draw through `render`.

use std::io::IsTerminal;

use microprotocol as tp;
use microprotocol::limits::Choice;
use microprotocol::ui_events::Activity;
use serde_json::json;

use crate::input::{self, Input};
use crate::render::{
    self,
    marked::{BOLD_RED, GREEN, RESET, UNDERLINE, UNDERLINE_OFF},
};
use crate::settings::settings;

/// the gates' seam bodies and the arms a piped run reaches only through a
/// scripted readline: the pty suite's declines fire before its reads, so the
/// read loops' endings and the `show` re-ask are covered here
#[cfg(test)]
mod gate_seams {
    use super::*;
    use crate::output::capture as printed_by;
    use crate::settings::Settings;
    use microscope_testkit::serial;

    fn settings_with(alert_sound: &str) -> (std::sync::MutexGuard<'static, ()>, tempfile::TempDir) {
        let guard = serial();
        let dir = tempfile::tempdir().unwrap();
        crate::configure(Settings {
            prompt_template: String::new(),
            tab_title_template: String::new(),
            alert_sound: alert_sound.to_string(),
            microspace: dir.path().to_path_buf(),
            history_file: dir.path().join("history"),
            completions: Vec::new(),
            arguments: Default::default(),
            log: |kind, data| eprintln!("microscope (test): {kind}: {data}"),
        });
        (guard, dir)
    }

    #[test]
    fn beep_signals_through_the_seam_when_a_sound_is_configured() {
        let (_g, _dir) = settings_with("/dev/null");
        seam::clear();
        beep(); // the afplay child is fire-and-forget; the seam sees the call
        assert!(seam::SIGNALS
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.starts_with("beep ")));
        seam::clear();
    }

    #[test]
    fn beep_is_silent_without_a_sound_configured() {
        let (_g, _dir) = settings_with("");
        seam::clear();
        beep();
        assert!(!seam::SIGNALS
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.starts_with("beep ")));
        seam::clear();
    }

    #[test]
    fn the_stale_stdin_drain_signals_before_the_terminal_check() {
        let _g = serial();
        seam::clear();
        drain_stale_stdin();
        assert!(seam::SIGNALS.lock().unwrap().contains(&"drain".to_string()));
        seam::clear();
    }

    #[test]
    fn an_approval_without_a_terminal_declines_without_asking() {
        let _g = serial();
        seam::clear();
        // no script installed: can_ask falls to stdin, a pipe under the
        // runner, and the decline draws nothing on this side
        let said = printed_by(|| assert_eq!(approve("brew upgrade", "details"), Err(End::Eof))).1;
        assert_eq!(said, "");
        assert!(seam::PROMPTS.lock().unwrap().is_empty());
        seam::clear();
    }

    #[test]
    fn a_scripted_readline_stands_in_for_a_terminal() {
        let _g = serial();
        seam::clear();
        *seam::READLINE.lock().unwrap() = Some([Input::Line("N".into())].into_iter().collect());
        assert_eq!(approve("brew upgrade", "details").unwrap(), "n"); // the raw answer, lowercased
        seam::clear();
    }

    #[test]
    fn show_reprints_the_details_then_reasks() {
        let _g = serial();
        seam::clear();
        *seam::READLINE.lock().unwrap() = Some(
            [Input::Line("show".into()), Input::Line("y".into())]
                .into_iter()
                .collect(),
        );
        let said = printed_by(|| {
            assert_eq!(
                approve("brew upgrade", "brew upgrade --verbose").unwrap(),
                "y"
            )
        })
        .1;
        assert!(
            said.contains("--- full call the gate is asking about ---"),
            "{said}"
        );
        assert!(said.contains("brew upgrade --verbose"), "{said}");
        assert_eq!(seam::PROMPTS.lock().unwrap().len(), 2);
        seam::clear();
    }

    fn cold() -> Vec<Choice> {
        tp::limits::cold_resume_choices()
    }

    fn typed(answers: &[&str]) {
        *seam::READLINE.lock().unwrap() = Some(
            answers
                .iter()
                .map(|a| Input::Line((*a).into()))
                .collect(),
        );
    }

    #[test]
    fn a_typed_answer_picks_a_choice_by_id_label_number_or_default() {
        let choices = cold();
        let default = default_choice(&choices, Some("compact")).clone();
        assert_eq!(default.id, tp::limits::COLD_COMPACT);
        let answer = |s: &str| pick(s, &choices, &default);
        let said = |id: &str| Picked::Answer(id.to_string());
        assert_eq!(answer(""), said("compact")); // Enter: the default
        assert_eq!(answer("y"), said("compact")); // and `y`, as the old y/N reads it
        assert_eq!(answer("send"), said("send"));
        assert_eq!(answer("Clear Context"), said("clear")); // a label, any case
        assert_eq!(answer("4"), said("cancel"));
        assert_eq!(answer("n"), said("n")); // a decline, no choice made
        assert_eq!(answer("2: smaller is cheaper"), said("compact: smaller is cheaper")); // the comment rides, as typed
        assert_eq!(answer("show"), Picked::Show);
        assert_eq!(answer("9"), Picked::Again);
        assert_eq!(answer("whatever"), Picked::Again);
        assert_eq!(answer("show: x"), Picked::Again);
    }

    #[test]
    fn the_default_is_the_named_choice_else_the_first() {
        let choices = cold();
        assert_eq!(default_choice(&choices, None).id, "send");
        assert_eq!(default_choice(&choices, Some("nope")).id, "send");
        assert_eq!(default_choice(&choices, Some("clear")).id, "clear");
    }

    #[test]
    fn a_gate_with_choices_answers_the_chosen_id() {
        let _g = serial();
        seam::clear();
        let choices = cold();
        typed(&["3"]);
        let said = printed_by(|| {
            assert_eq!(
                approve_choosing("resume", "182k tokens uncached", &choices, Some("send")),
                Ok("clear".to_string())
            )
        })
        .1;
        assert!(said.contains("182k tokens uncached"), "{said}"); // the reason first
        let prompts = seam::PROMPTS.lock().unwrap().clone();
        assert!(
            prompts[0].contains("[1] Send (default) / [2] Compact first"),
            "{prompts:?}"
        );
        // what it is not asked: Enter takes the default; a muddle asks again; show reprints the reason
        typed(&["", "x"]);
        assert_eq!(
            approve_choosing("resume", "", &choices, None),
            Ok("send".to_string())
        );
        typed(&["muddle", "show", "2"]);
        let said = printed_by(|| {
            assert_eq!(
                approve_choosing("resume", "why", &choices, None),
                Ok("compact".to_string())
            )
        })
        .1;
        assert_eq!(said.matches("why").count(), 2, "{said}"); // up front, then once for `show`
        assert_eq!(seam::PROMPTS.lock().unwrap().len(), 3 + 1 + 1);
        seam::clear();
    }

    #[test]
    fn a_gate_with_choices_declines_on_ctrl_d_and_without_a_terminal() {
        let _g = serial();
        seam::clear();
        let choices = cold();
        *seam::READLINE.lock().unwrap() = Some([Input::Eof].into_iter().collect());
        assert_eq!(
            approve_choosing("resume", "", &choices, None),
            Ok(DENIED.to_string())
        );
        *seam::READLINE.lock().unwrap() = Some([Input::Interrupted].into_iter().collect());
        assert_eq!(
            approve_choosing("resume", "", &choices, None),
            Err(End::Interrupted)
        );
        seam::clear();
        assert_eq!(
            approve_choosing("resume", "", &choices, None),
            Err(End::Eof)
        );
        // no choices: the plain y/N gate
        typed(&["y"]);
        assert_eq!(approve_choosing("ls", "", &[], None), Ok("y".to_string()));
        seam::clear();
    }

    #[test]
    fn eof_and_interrupt_end_every_gate_read() {
        let _g = serial();
        seam::clear();
        *seam::READLINE.lock().unwrap() = Some([Input::Eof].into_iter().collect());
        assert_eq!(approve("brew upgrade", ""), Ok(DENIED.to_string())); // ctrl-D denies: never approves, never quits
        assert_eq!(block_line(), Ok(None));
        assert_eq!(prompt(0, "", "", None), Ok(None));
        assert_eq!(reply("?"), Ok(String::new())); // an EOF mid-block is just an end, not an Err
        assert_eq!(local_multiline(), Ok(String::new()));
        *seam::READLINE.lock().unwrap() = Some(vec![Input::Interrupted; 3].into_iter().collect());
        assert_eq!(prompt(0, "", "", None), Err(End::Interrupted));
        assert_eq!(local_multiline(), Err(End::Interrupted));
        assert_eq!(reply("?"), Err(End::Interrupted)); // an Interrupted mid-block IS an Err, where an EOF was not
        seam::clear();
    }

    /// a line ended by ctrl-D: the block's and the reply's last; the prompt's
    /// and the approval's line as typed (their reads never end that way)
    #[test]
    fn a_line_ended_by_ctrl_d_ends_a_block_and_a_reply() {
        let _g = serial();
        seam::clear();
        let script = [
            Input::LastLine("last  ".into()),
            Input::Line("first".into()),
            Input::LastLine("second".into()),
            Input::Line("never read".into()),
        ];
        *seam::READLINE.lock().unwrap() = Some(script.into_iter().collect());
        assert_eq!(block_line(), Ok(Some("last\nEOF".into())));
        assert_eq!(reply("?"), Ok("first\nsecond".into()));
        *seam::READLINE.lock().unwrap() = Some(
            [Input::LastLine("EOF".into()), Input::LastLine(" y ".into())]
                .into_iter()
                .collect(),
        );
        assert_eq!(local_multiline(), Ok(String::new()));
        assert_eq!(approve("brew upgrade", ""), Ok("y".into()));
        *seam::READLINE.lock().unwrap() =
            Some([Input::LastLine(" hi ".into())].into_iter().collect());
        assert_eq!(prompt(0, "", "", None), Ok(Some("hi".into())));
        seam::clear();
    }

    #[test]
    fn the_two_prompt_reads_trim_differently() {
        let _g = serial();
        seam::clear();
        *seam::READLINE.lock().unwrap() = Some(
            [
                Input::Line("  spaced  ".into()),
                Input::Line("  kept  ".into()),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(prompt(0, "", "", None).unwrap(), Some("spaced".into()));
        assert_eq!(block_line().unwrap(), Some("  kept".into())); // the block's read trims the end only
        seam::clear();
    }
}

/// a wire `hello.ui` handover configures this side with the core's values;
/// this side's own failures go to its stderr, never the core's log
#[cfg(test)]
mod settings_tests {
    use super::*;
    use crate::settings::apply_wire;
    use microprotocol::ui_events::UiSettings as WireSettings;
    use microscope_testkit::serial;

    #[test]
    fn the_wire_handover_configures_every_field() {
        let _g = serial();
        let dir = tempfile::tempdir().unwrap();
        apply_wire(&WireSettings {
            prompt_template: "{CONTEXT-USED}".into(),
            tab_title_template: "{APP}".into(),
            alert_sound: "/dev/null".into(),
            microspace: dir.path().display().to_string(),
            history_file: dir.path().join("history").display().to_string(),
            completions: vec!["quit".into()],
            arguments: [("rename".to_string(), vec!["current".to_string()])].into(),
        });
        let s = settings().expect("configured");
        assert_eq!(
            (s.prompt_template.as_str(), s.tab_title_template.as_str()),
            ("{CONTEXT-USED}", "{APP}")
        );
        assert_eq!(s.alert_sound, "/dev/null");
        assert_eq!(s.microspace, dir.path());
        assert_eq!(s.history_file, dir.path().join("history"));
        assert_eq!(s.completions, vec!["quit".to_string()]);
        assert_eq!(s.arguments["rename"], vec!["current".to_string()]);
    }

    #[test]
    fn this_sides_failures_go_to_stderr_not_the_session_log() {
        let _g = serial();
        apply_wire(&WireSettings {
            prompt_template: String::new(),
            tab_title_template: String::new(),
            alert_sound: String::new(),
            microspace: String::new(),
            history_file: String::new(),
            completions: Vec::new(),
            arguments: Default::default(),
        });
        let s = settings().expect("configured");
        // the log function prints; the session-log fn() a core installs would
        // never see it. (stderr itself is the runner's, uncaptured --- only
        // that the call goes somewhere and does not panic)
        (s.log)("alert-sound-error", serde_json::json!({"error": "x"}));
    }

    /// `{CONVO-CWD}`: the root before the core's first `cwd-changed`, then
    /// the directory as it moves
    #[test]
    fn the_prompt_shows_the_working_directory_the_root_until_told() {
        let _g = serial();
        apply_wire(&WireSettings {
            prompt_template: "{CWD-NAME} {CONVO-CWD} > ".into(),
            tab_title_template: String::new(),
            alert_sound: String::new(),
            microspace: "/Users/example/fx-microscope".into(),
            history_file: String::new(),
            completions: Vec::new(),
            arguments: Default::default(),
        });
        crate::output::reset_all();
        assert_eq!(
            render_prompt(0, "", "", None),
            format!("{GREEN}fx-microscope $/ > {RESET}")
        );
        crate::route::event_line(r#"{"type":"cwd-changed","cwd":"docs/fixtures"}"#);
        assert_eq!(
            render_prompt(0, "", "", None),
            format!("{GREEN}fx-microscope $/docs/fixtures/ > {RESET}")
        );
        crate::route::event_line(r#"{"type":"cwd-changed","cwd":"."}"#);
        assert_eq!(
            render_prompt(0, "", "", None),
            format!("{GREEN}fx-microscope $/ > {RESET}")
        );
        crate::output::reset_all();
    }

    /// `{CONTEXT-USED}` carries the cache countdown after the percentage,
    /// and only when the prompt names an expiry
    #[test]
    fn the_context_percentage_carries_the_cache_countdown() {
        let _g = serial();
        apply_wire(&WireSettings {
            prompt_template: "[{CONTEXT-USED}] > ".into(),
            tab_title_template: String::new(),
            alert_sound: String::new(),
            microspace: "/Users/example/fx-microscope".into(),
            history_file: String::new(),
            completions: Vec::new(),
            arguments: Default::default(),
        });
        assert_eq!(
            render_prompt(42, "", "", None),
            format!("{GREEN}[42%] > {RESET}")
        );
        let dim = crate::style::marked::DIM;
        assert_eq!(
            render_prompt(42, "", "", Some("2026-11-13T13:20:00Z")),
            format!("{GREEN}[42% · {dim}cache cold{GREEN}] > {RESET}")
        );
        let warm = render_prompt(42, "", "", Some("2099-01-01T00:00:00Z"));
        assert!(
            warm.starts_with(&format!("{GREEN}[42% · cache "))
                && warm.ends_with(&format!("m] > {RESET}")),
            "{warm:?}"
        );
    }
}

/// how a gate ended without an answer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// ctrl-C
    Interrupted,
    /// stdin closed
    Eof,
}

/// play the configured alert sound: the approval gate can sit unanswered while
/// the human is away. a failure is logged, never raised.
pub fn beep() {
    let Some(settings) = settings() else { return };
    let sound = &settings.alert_sound;
    if sound.is_empty() {
        return;
    }
    #[cfg(test)]
    seam::signal(format!("beep {sound}"));
    let spawned = std::process::Command::new("/usr/bin/afplay")
        .arg(sound)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Err(e) = spawned {
        (settings.log)(
            "alert-sound-error",
            json!({"error": microprotocol_util::pyfmt::oserror(&e, Some("/usr/bin/afplay"))}),
        );
    }
}

/// the prompt gate's read: Some(line), or None for the quit (ctrl-D on an
/// empty line)
pub fn prompt(
    percent: i64,
    conversation: &str,
    provider: &str,
    cache_expires_at: Option<&str>,
) -> Result<Option<String>, End> {
    match gate_readline(&render_prompt(
        percent,
        conversation,
        provider,
        cache_expires_at,
    )) {
        Input::Line(l) | Input::LastLine(l) => Ok(Some(l.trim().to_string())),
        Input::Eof => Ok(None),
        Input::Interrupted => Err(End::Interrupted),
    }
}

/// a `>>` block's line, on the `>>` prompt: None ends the block, and a line
/// ended by ctrl-D comes back with the block's own `EOF` line after it, so it
/// ends the block too
pub fn block_line() -> Result<Option<String>, End> {
    match block_readline(&format!("{GREEN}>>{RESET} ")) {
        Input::Line(l) => Ok(Some(l.trim_end().to_string())),
        Input::LastLine(l) => Ok(Some(format!("{}\nEOF", l.trim_end()))),
        Input::Eof => Ok(None),
        Input::Interrupted => Err(End::Interrupted),
    }
}

/// the configured template with tokens substituted, wrapped green for readline
fn render_prompt(
    percent: i64,
    conversation: &str,
    provider: &str,
    cache_expires_at: Option<&str>,
) -> String {
    let mut body = settings()
        .map(|s| s.prompt_template.clone())
        .unwrap_or_default();
    for (token, value) in substitutions(percent, conversation, provider, cache_expires_at) {
        body = body.replace(&format!("{{{token}}}"), &value);
    }
    format!("{GREEN}{body}{RESET}")
}

/// the prompt's tokens and their values; `{CONTEXT-USED}` carries the cache
/// countdown after the percentage when the prompt names an expiry (`cache`),
/// as of now: the line editor owns the prompt once drawn, so it doesn't tick
pub fn substitutions(
    percent: i64,
    conversation: &str,
    provider: &str,
    cache_expires_at: Option<&str>,
) -> Vec<(&'static str, String)> {
    // what the wire or the file system names goes into the prompt cleaned, its
    // invisible characters as plain `[U+XXXX]` markers (the prompt is the line
    // editor's: no style in it that is not readline-marked)
    let shown = |text: &str| crate::clean::line(text, crate::clean::Mode::Show).text;
    vec![
        ("APP", tp::APP_NAME.into()),
        ("APP-ABBR", tp::APP_NAME_ABBR.into()),
        ("VERSION", crate::output::version_token()),
        ("PROVIDER", shown(provider)),
        ("CONVO-TIME", shown(conversation)),
        (
            "CONTEXT-USED",
            crate::cache::context_used(percent, cache_expires_at, crate::limits::now()),
        ),
        ("HOSTNAME", shown(&render::hostname())),
        ("CWD-NAME", shown(&render::microspace_name())),
        ("CONVO-CWD", shown(&crate::output::cwd_shown())),
        ("NEWLINE", "\n".into()),
        ("BEGIN-UNDERLINE", UNDERLINE.into()),
        ("END-UNDERLINE", UNDERLINE_OFF.into()),
        ("BEGIN-GREEN", GREEN.into()),
        ("END-GREEN", RESET.into()),
    ]
}

/// discard keystrokes typed while nothing was on screen: a stray 'y' typed into
/// a silent compaction must not become an approval's answer
pub fn drain_stale_stdin() {
    #[cfg(test)]
    seam::signal("drain".into());
    if !std::io::stdin().is_terminal() {
        return;
    }
    // both queues: what the line editor already read ahead, and the kernel's
    input::discard_typeahead();
    // SAFETY: tcgetattr/tcsetattr on fd 0 with an initialized termios
    unsafe {
        let mut attr: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut attr) == 0 {
            libc::tcsetattr(0, libc::TCSAFLUSH, &attr);
        }
    }
}

/// the approval gate: drain stale keystrokes, flag the tab, sound, read,
/// restore the title --- the raw answer goes back to the core, which decides
/// what it means (`show` is answered here and asked again)
/// this side can ask interactively: a terminal on stdin --- or, under the
/// test seam, a readline script standing in for one (a test that installs a
/// script simulates interaction; one that does not simulates no terminal,
/// which is what the real check sees on a pipe). NEVER compiled out: the
/// binary-under-test carries the seam feature by unification, and the
/// decline must still fire there --- a piped stdin's bytes belong to later
/// gates, not to an approval that will not be asked
fn can_ask() -> bool {
    #[cfg(test)]
    if seam::READLINE.lock().expect("seam").is_some() {
        return true;
    }
    std::io::stdin().is_terminal()
}

pub fn approve(command: &str, detail: &str) -> Result<String, End> {
    // a text UI cannot ask interactively without a terminal on this side's
    // stdin: decline without asking, as the core does for a -c run with no
    // terminal. BEFORE the stale-stdin drain, and before any read: a piped
    // stdin's bytes belong to later gates (the ask-human reply), not to an
    // approval this side is about to decline
    if !can_ask() {
        return Err(End::Eof);
    }
    drain_stale_stdin();
    set_title(Activity::Approval);
    notify(&format!("approve? {command}"));
    let outcome = approve_read(detail);
    set_title(Activity::Working);
    outcome
}

/// the approval gate, for a request that may offer choices (the cold-resume
/// gate): without any it is `approve`, y/N as ever; with them the reason is
/// shown, then the choices, and the answer is the chosen id (docs/limits.md)
pub fn approve_choosing(
    command: &str,
    detail: &str,
    choices: &[Choice],
    default: Option<&str>,
) -> Result<String, End> {
    if choices.is_empty() {
        return approve(command, detail);
    }
    if !can_ask() {
        return Err(End::Eof); // as `approve`: nothing asked, a decline
    }
    drain_stale_stdin();
    set_title(Activity::Approval);
    notify(&format!("approve? {command}"));
    if !detail.is_empty() {
        render::gate_reason(detail);
    }
    let outcome = choose_read(detail, choices, default);
    set_title(Activity::Working);
    outcome
}

/// the id of the choice to highlight: `default` when it names one, else the first
fn default_choice<'a>(choices: &'a [Choice], default: Option<&str>) -> &'a Choice {
    default
        .and_then(|id| choices.iter().find(|c| c.id == id))
        .unwrap_or(&choices[0])
}

/// what a typed answer to a gate with choices means
#[derive(Debug, PartialEq, Eq)]
enum Picked {
    /// send this answer: a choice's id, `n`, either with a `: comment` riding it
    Answer(String),
    /// reprint the reason and ask again
    Show,
    /// not understood: ask again
    Again,
}

/// read a typed answer against the choices: a choice's id or label, its
/// number, Enter or `y` for the default, `n` to decline; a `: comment` after
/// any of them rides the answer as typed
fn pick(typed: &str, choices: &[Choice], default: &Choice) -> Picked {
    let (head, comment) = match typed.split_once(':') {
        Some((head, rest)) => (head, Some(rest)),
        None => (typed, None),
    };
    let key = head.trim().to_lowercase();
    let with = |id: &str| {
        Picked::Answer(match comment {
            Some(rest) => format!("{id}:{rest}"),
            None => id.to_string(),
        })
    };
    if key.is_empty() || key == "y" || key == "yes" {
        return with(&default.id);
    }
    if let Some(choice) = choices
        .iter()
        .find(|c| c.id.to_lowercase() == key || c.label.to_lowercase() == key)
    {
        return with(&choice.id);
    }
    if let Some(choice) = key
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| choices.get(i))
    {
        return with(&choice.id);
    }
    match key.as_str() {
        "n" | "no" => with(DENIED),
        "show" | "s" if comment.is_none() => Picked::Show,
        _ => Picked::Again,
    }
}

/// the numbered menu of a gate's choices; a label comes off the wire, so it is
/// cleaned, with a plain marker (as the prompt's names)
fn choice_menu(choices: &[Choice], default_id: &str) -> String {
    choices
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mark = if c.id == default_id { " (default)" } else { "" };
            let label = crate::clean::line(&c.label, crate::clean::Mode::Show).text;
            format!("[{}] {label}{mark}", i + 1)
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

/// the terminal loop of a gate with choices: ctrl-D declines, as at y/N
fn choose_read(detail: &str, choices: &[Choice], default: Option<&str>) -> Result<String, End> {
    let default = default_choice(choices, default);
    let menu = choice_menu(choices, &default.id);
    loop {
        beep();
        let typed = match gate_readline(&format!("{BOLD_RED}Choose: {menu} / [n]o{RESET} ")) {
            Input::Line(l) | Input::LastLine(l) => l.trim().to_string(),
            Input::Eof => return Ok(DENIED.to_string()),
            Input::Interrupted => return Err(End::Interrupted),
        };
        match pick(&typed, choices, default) {
            Picked::Answer(answer) => return Ok(answer),
            Picked::Show => {
                if !detail.is_empty() {
                    render::gate_reason(detail);
                }
            }
            Picked::Again => {}
        }
    }
}

/// the terminal loop: y/N decide, `s` or `show` prints the full arguments and re-asks,
/// `5` grants every unsandboxed call the next five minutes; ctrl-D on the
/// empty line answers `n`, the safe answer (never an approval, never a quit)
fn approve_read(detail: &str) -> Result<String, End> {
    loop {
        beep();
        let answer = match gate_readline(&format!(
            "{BOLD_RED}Approve? [y]es / [n]o / [5] minutes / [s]how{RESET} "
        )) {
            Input::Line(l) | Input::LastLine(l) => l.trim().to_lowercase(),
            Input::Eof => return Ok(DENIED.to_string()),
            Input::Interrupted => return Err(End::Interrupted),
        };
        if answer == "show" || answer == "s" {
            if !detail.is_empty() {
                render::full_call(detail);
            }
            continue; // nothing more to show, or shown: ask again
        }
        return Ok(answer);
    }
}

/// the ask-human gate: the banner, then EOF-terminated lines
pub fn reply(request: &str) -> Result<String, End> {
    set_title(Activity::Question);
    notify(&format!("question: {request}"));
    render::question(request);
    render::reply_banner();
    let result = local_multiline();
    set_title(Activity::Working);
    result
}

/// the approval's answer to a ctrl-D: the denial
pub const DENIED: &str = "n";

/// the reply's lines: to a line reading EOF, or to ctrl-D (on an empty line,
/// the reply as it stands, empty if nothing was typed; with text, that line
/// is the reply's last)
pub fn local_multiline() -> Result<String, End> {
    let mut lines = Vec::new();
    loop {
        match lines_readline("") {
            Input::Line(l) | Input::LastLine(l) if l.trim() == "EOF" => break,
            Input::Line(l) => lines.push(l),
            Input::LastLine(l) => {
                lines.push(l);
                break;
            }
            Input::Eof => break,
            Input::Interrupted => return Err(End::Interrupted),
        }
    }
    Ok(lines.join("\n"))
}

/// every gate's line read (the editor, or a test's script)
fn gate_readline(prompt: &str) -> Input {
    read_with(prompt, input::readline)
}

/// a reply's line read (the editor, ctrl-D ending the reply, or a test's script)
fn lines_readline(prompt: &str) -> Input {
    read_with(prompt, input::readline_lines)
}

/// a `>>` block's line read (the editor without bracketed paste, or a test's script)
fn block_readline(prompt: &str) -> Input {
    read_with(prompt, input::readline_block)
}

fn read_with(prompt: &str, read: fn(&str) -> Input) -> Input {
    #[cfg(test)]
    if let Some(script) = seam::READLINE.lock().expect("seam").as_mut() {
        seam::PROMPTS.lock().expect("seam").push(prompt.to_string());
        return script.pop_front().unwrap_or(Input::Eof);
    }
    read(prompt)
}

fn set_title(activity: Activity) {
    #[cfg(test)]
    seam::signal(format!("title {activity:?}"));
    render::set_title(activity);
}

fn notify(body: &str) {
    #[cfg(test)]
    seam::signal(format!("notify {body}"));
    render::notify(body);
}

/// test stand-ins for the terminal: scripted readline answers, and a record of
/// the gate's side signals (title, notify, beep, drain)
#[cfg(test)]
pub mod seam {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use crate::input::Input;

    /// Some: gate reads pop from here (an empty script reads as ctrl-D)
    pub static READLINE: Mutex<Option<VecDeque<Input>>> = Mutex::new(None);
    /// the prompts the scripted reads were given
    pub static PROMPTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    pub static SIGNALS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub fn signal(what: String) {
        SIGNALS.lock().expect("seam").push(what);
    }

    /// every seam back to the real terminal
    pub fn clear() {
        *READLINE.lock().expect("seam") = None;
        PROMPTS.lock().expect("seam").clear();
        SIGNALS.lock().expect("seam").clear();
    }
}

#[cfg(test)]
mod prompt_cleaning {
    use super::*;
    use microscope_testkit::serial;

    /// the prompt's names (the provider, the conversation, the working
    /// directory) are cleaned: no control character, an invisible character
    /// shown as a plain marker (the prompt is the line editor's)
    #[test]
    fn a_choices_label_is_cleaned_in_the_menu() {
        let choices = vec![
            Choice { id: "a".into(), label: "Yes\x1b[2J\u{202e}".into() },
            Choice { id: "b".into(), label: "No".into() },
        ];
        assert_eq!(choice_menu(&choices, "b"), "[1] Yes[U+202E] / [2] No (default)");
    }

    #[test]
    fn the_prompts_names_are_cleaned() {
        let _g = serial();
        crate::output::set_cwd("docs/\x1b[2Jevil\u{202e}dir");
        let values = substitutions(5, "c\x07onvo\u{200b}", "pro\nvider\u{202e}", None);
        let get = |token: &str| {
            values
                .iter()
                .find(|(name, _)| *name == token)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("PROVIDER"), "pro vider[U+202E]");
        assert_eq!(get("CONVO-TIME"), "convo[U+200B]");
        let cwd = get("CONVO-CWD");
        assert!(cwd.contains("evil[U+202E]dir"), "{cwd:?}");
        assert!(!cwd.contains('\x1b'), "{cwd:?}");
        crate::output::set_cwd("");
    }
}
