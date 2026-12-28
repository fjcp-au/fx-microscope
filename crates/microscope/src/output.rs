//! Terminal output: the one print sink, the separator state machine, the tab
//! title and desktop notifications.
//!
//! Every harness print goes through `out!`/`outln!` (this module's `emit`), so
//! the run-slash-command tool can capture what a command printed.
//!
//! The harness's output is a sequence of things --- tool banners, thinking
//! dots, answer blocks, human gates, notices --- and each sits on its own line
//! with one blank line between neighbours:
//!
//! ```text
//! state    meaning                          separate()     blank_line()
//! -------  -------------------------------  -------------  ---------------
//! CLEAN    screen ends with a blank         nothing        print \n -> CLEAN
//! DUE      a thing finished; next owes \n   print \n       print \n -> CLEAN
//! PARTIAL  cursor mid-line (dots)           print \n\n     print \n -> CLEAN
//! ```

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use microprotocol as tp;
pub use microprotocol::ui_events::Activity;

use crate::osc;
use crate::settings::settings;

pub(crate) const SHELL_USAGE: &str =
    "[usage: $command runs it in zsh; $$command also adds it and its output to the conversation]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenState {
    Clean,
    Due,
    Partial,
}

static STATE: Mutex<ScreenState> = Mutex::new(ScreenState::Clean);
static CAPTURE: Mutex<Option<String>> = Mutex::new(None);
/// `-c` mode: drawing goes to stderr, keeping stdout free for pipes (the
/// turn's transcript is a log, not output a pipeline consumes)
static TO_STDERR: Mutex<bool> = Mutex::new(false);
static CONVERSATION_ID: Mutex<String> = Mutex::new(String::new());
/// the activity the tab title last showed, so a context-status can repaint it
static LAST_ACTIVITY: Mutex<Option<Activity>> = Mutex::new(None);
/// the title text last painted, so a repaint that changes nothing is skipped
static LAST_TITLE: Mutex<String> = Mutex::new(String::new());
/// the conversation's working directory, in `workdir` form, as the core's
/// last `cwd-changed` gave it (empty until then: the root)
static CWD: Mutex<String> = Mutex::new(String::new());
/// the provider the core last announced (`provider-changed`)
static PROVIDER: Mutex<String> = Mutex::new(String::new());
/// the core's own release, as its last `hello` gave it
static CORE_VERSION: Mutex<String> = Mutex::new(String::new());

/// whether the core's `hello` named the `pause` feature (a `pause` reply at
/// the prompt gate is accepted)
static PAUSE_OFFERED: AtomicBool = AtomicBool::new(false);

/// draw to stderr from here on (and reset the screen state); `-c` pumps the
/// session's events to stderr so stdout stays a clean pipe
pub fn emit_to_stderr() {
    *TO_STDERR.lock().expect("stderr lock") = true;
    *STATE.lock().expect("state lock") = ScreenState::Clean;
}

/// write text to the terminal, or into the active capture
pub fn emit(text: &str) {
    if let Some(buffer) = CAPTURE.lock().expect("capture lock").as_mut() {
        buffer.push_str(text);
        return;
    }
    if *TO_STDERR.lock().expect("stderr lock") {
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(text.as_bytes());
        let _ = stderr.flush();
        return;
    }
    crate::live::settle(); // a running call's tail is an overlay: erased first
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => { $crate::output::emit(&format!($($arg)*)) };
}

#[macro_export]
macro_rules! outln {
    () => { $crate::output::emit("\n") };
    ($($arg:tt)*) => { $crate::output::emit(&format!("{}\n", format!($($arg)*))) };
}

/// run `f` with everything it prints captured; returns (f's value, the text)
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, String) {
    let previous = CAPTURE.lock().expect("capture lock").replace(String::new());
    let value = f();
    let mut guard = CAPTURE.lock().expect("capture lock");
    let text = guard.take().unwrap_or_default();
    *guard = previous;
    (value, text)
}

pub fn capturing() -> bool {
    CAPTURE.lock().expect("capture lock").is_some()
}

/// stdout is a terminal and not being captured: OSC sequences may go out
pub fn terminal_out() -> bool {
    !capturing() && osc::terminal()
}

/// the terminal itself is drawn on: stdout is one, nothing captures, and
/// `-c` hasn't moved the drawing to stderr (`live`'s tail needs all three)
pub fn live_terminal() -> bool {
    terminal_out() && !*TO_STDERR.lock().expect("stderr lock")
}

/// an OSC sequence, out only when `terminal_out` says so: piped or captured
/// output must not carry escape codes. Every title, announcement and
/// notification goes through here; `osc` itself only writes
fn escape(payload: &str) {
    if terminal_out() {
        osc::osc(payload);
    }
}

pub fn state() -> ScreenState {
    *STATE.lock().expect("state lock")
}

fn set_state(s: ScreenState) {
    *STATE.lock().expect("state lock") = s;
}

/// the separator for the thing about to be printed: exactly one blank line
/// between it and the thing above (a partial line is closed first).
pub fn separate() {
    match state() {
        ScreenState::Partial => emit("\n\n"),
        ScreenState::Due => emit("\n"),
        ScreenState::Clean => {}
    }
    set_state(ScreenState::Due);
}

/// emit the separator eagerly, before the thing it precedes is known
pub fn blank_line() {
    emit("\n");
    set_state(ScreenState::Clean);
}

/// the last bytes printed left the cursor mid-line
pub fn wrote_partial() {
    set_state(ScreenState::Partial);
}

/// a finished line just completed: the next thing owes the blank
pub fn wrote_line() {
    set_state(ScreenState::Due);
}

/// the thing just printed already drew its own trailing blank
pub fn ended_with_blank() {
    set_state(ScreenState::Clean);
}

pub fn reset() {
    set_state(ScreenState::Clean);
}

/// a fresh screen, no conversation ID, no capture
pub fn reset_all() {
    reset();
    CONVERSATION_ID.lock().expect("id lock").clear();
    CWD.lock().expect("cwd lock").clear();
    PROVIDER.lock().expect("provider lock").clear();
    CORE_VERSION.lock().expect("version lock").clear();
    PAUSE_OFFERED.store(false, Ordering::Relaxed);
    LAST_TITLE.lock().expect("title lock").clear();
    *LAST_ACTIVITY.lock().expect("activity lock") = None;
    *CAPTURE.lock().expect("capture lock") = None;
}

/// the microspace's directory name --- the title's tail, the prompt's prefix
pub fn microspace_name() -> String {
    settings()
        .and_then(|s| {
            Path::new(&s.microspace)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// the bare machine name (macOS mDNS `.local` dropped)
pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most buf.len() bytes
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } == 0;
    if !ok {
        return String::new();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    bare_name(&String::from_utf8_lossy(&buf[..end]))
}

/// a machine name without macOS's mDNS `.local` suffix
fn bare_name(name: &str) -> String {
    name.strip_suffix(".local").unwrap_or(name).to_string()
}

fn title_icon(activity: Activity) -> &'static str {
    match activity {
        Activity::Idle | Activity::Question => "❓ ",
        Activity::Away => "🌙 ",
        Activity::Working => "⏳ ",
        Activity::Approval => "🛑 ",
    }
}

/// record the current conversation's ID, announce it (OSC 775), and repaint
/// the title: {CONVO-ID} must never show a stale conversation.
pub fn set_conversation_id(convo_id: &str) {
    *CONVERSATION_ID.lock().expect("id lock") = convo_id.to_string();
    announce_conversation();
    set_title(Activity::Idle);
}

/// the current conversation's ID as OSC 775 (`ESC ] 775 ; convo=<id> BEL`) --- a
/// statement MICA makes about itself, so a wrapper never parses the title
pub fn announce_conversation() {
    escape(&format!("775;convo={}", conversation_id()));
}

pub fn conversation_id() -> String {
    CONVERSATION_ID.lock().expect("id lock").clone()
}

/// `cwd-changed`: the conversation's working directory, for the next prompt
pub fn set_cwd(cwd: &str) {
    *CWD.lock().expect("cwd lock") = cwd.to_string();
}

/// the working directory in `workdir` form: the root before any `cwd-changed`
pub fn cwd() -> String {
    microprotocol_util::workdir::or_root(Some(CWD.lock().expect("cwd lock").as_str()))
}

/// the prompt's `{CONVO-CWD}`: `$/` at the root, `$/docs/` below
pub fn cwd_shown() -> String {
    microprotocol_util::workdir::shown(&cwd())
}

/// the provider in use, as the core announced it
pub fn set_provider(name: &str) {
    *PROVIDER.lock().expect("provider lock") = name.to_string();
}

pub fn provider_name() -> String {
    PROVIDER.lock().expect("provider lock").clone()
}

/// the core's release, from its `hello`: the harness versions apart from
/// the protocol crate, so `microprotocol::VERSION` is not it
pub fn set_core_version(version: &str) {
    *CORE_VERSION.lock().expect("version lock") = version.to_string();
}

/// the core's `hello` features: whether it accepts the `pause` reply
pub fn set_features(features: &[String]) {
    PAUSE_OFFERED.store(
        features
            .iter()
            .any(|f| f == tp::ui_events::HELLO_FEATURE_PAUSE),
        Ordering::Relaxed,
    );
}

/// whether the pause control is offered: only a core that named `pause`
pub fn pause_offered() -> bool {
    PAUSE_OFFERED.load(Ordering::Relaxed)
}

/// `{VERSION}`: `v` and the core's release; empty before any hello
pub fn version_token() -> String {
    let version = CORE_VERSION.lock().expect("version lock").clone();
    if version.is_empty() {
        version
    } else {
        format!("v{version}")
    }
}

/// the tab title (OSC 2), from the required [conversation.tab-title] template
pub fn set_title(activity: Activity) {
    paint_title(activity, true);
}

/// build the title for `activity` and paint it; a repaint (`force` off) is
/// skipped when the text is the one already showing
fn paint_title(activity: Activity, force: bool) {
    *LAST_ACTIVITY.lock().expect("activity lock") = Some(activity);
    let Some(settings) = settings() else { return };
    let mut body = settings.tab_title_template.clone();
    for (token, value) in title_substitutions(activity) {
        // a value not known yet (the core's version, provider or conversation
        // before its hello) holds its place: grey out, don't hide
        let value = if value.is_empty() {
            UNKNOWN.to_string()
        } else {
            value
        };
        body = body.replace(&format!("{{{token}}}"), &value);
    }
    let mut shown = LAST_TITLE.lock().expect("title lock");
    if !force && *shown == body {
        return;
    }
    *shown = body.clone();
    drop(shown);
    escape(&format!("2;{body}"));
}

/// repaint the tab title with the activity it last showed (the context
/// percentage moved mid-turn), only when its text changed; nothing before
/// the first title
pub fn refresh_title() {
    let last = *LAST_ACTIVITY.lock().expect("activity lock");
    if let Some(activity) = last {
        paint_title(activity, false);
    }
}

/// a tab-title token's stand-in while its value is not known yet
pub const UNKNOWN: &str = "…";

fn title_substitutions(activity: Activity) -> Vec<(&'static str, String)> {
    let id = conversation_id();
    vec![
        ("ACTIVITY", title_icon(activity).to_string()),
        (
            "CONTEXT-USED",
            crate::cache::seen_text(crate::limits::now()),
        ),
        ("APP", tp::APP_NAME.to_string()),
        ("APP-ABBR", tp::APP_NAME_ABBR.to_string()),
        ("VERSION", version_token()),
        ("PROVIDER", provider_name()),
        ("CONVO-ID", id.clone()),
        ("CONVO-TIME", id),
        ("HOSTNAME", hostname()),
        ("CWD-NAME", microspace_name()),
        ("CONVO-CWD", cwd_shown()),
    ]
}

pub const NOTIFY_MAX: usize = 200;

/// a desktop notification (OSC 777, title and body)
pub fn notify(body: &str) {
    let id = conversation_id();
    let convo = if id.is_empty() {
        String::new()
    } else {
        format!(" ({id})")
    };
    let title = osc::clean(&format!(
        "[{}] {}{convo}",
        tp::APP_NAME_ABBR,
        microspace_name()
    ))
    .replace(';', ",");
    let body = osc::clean(body);
    escape(&format!(
        "777;notify;{title};{}",
        microprotocol_util::pyfmt::take_chars(&body, NOTIFY_MAX)
    ));
}

/// the palette lives in `style`; these are the names the drawing has always used
pub use crate::style::{ANSWER_COLOR, HARNESS_COLOR, RESET, THINKING_COLOR};
use crate::style::{PROBLEM_COLOR, SECONDARY_COLOR};

/// the harness voice: bright green, for status lines and MICA's notes
pub fn harness(text: &str) {
    emit(&format!("{HARNESS_COLOR}{text}{RESET}\n"));
}

/// a problem's line: red (a warning, an error, a failure)
pub fn problem(text: &str) {
    emit(&format!("{PROBLEM_COLOR}{text}{RESET}\n"));
}

/// routine detail: grey
pub fn secondary(text: &str) {
    emit(&format!("{SECONDARY_COLOR}{text}{RESET}\n"));
}

/// one routine line, grey, separated from the thing above it
pub fn note(text: &str) {
    separate();
    secondary(text);
    wrote_line();
}

/// one line in the harness voice, separated from the thing above it
pub fn say(text: &str) {
    separate();
    harness(text);
    wrote_line();
}

/// microscope's own warning: red, as every warning is
pub fn warn(text: &str) {
    separate();
    problem(&format!("[WARNING: {text}]"));
    wrote_line();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::test_sink;
    use microscope_testkit::serial;

    /// a fresh screen; everything `f` prints
    fn printed(f: impl FnOnce()) -> String {
        reset();
        capture(f).1
    }

    fn print(text: &str) {
        emit(text);
    }

    #[test]
    fn fresh_screen_prints_nothing_before_first_thing() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("thing");
        });
        assert_eq!(out, "thing");
    }

    #[test]
    fn two_things_get_exactly_one_blank() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("first\n");
            wrote_line();
            separate();
            print("second");
        });
        assert_eq!(out, "first\n\nsecond");
    }

    #[test]
    fn answer_owns_its_trailing_blank_next_thing_does_not_stack() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("answer\n\n");
            ended_with_blank();
            separate();
            print("banner");
        });
        assert_eq!(out, "answer\n\nbanner");
    }

    #[test]
    fn partial_line_gets_closed_and_separated() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("."); // a thinking dot
            wrote_partial();
            separate();
            print("[banner]");
        });
        assert_eq!(out, ".\n\n[banner]");
    }

    #[test]
    fn blank_line_after_prompt_then_first_thing_no_double() {
        let _g = serial();
        let out = printed(|| {
            blank_line();
            separate();
            print("dots or banner");
        });
        assert_eq!(out, "\ndots or banner");
    }

    #[test]
    fn blank_line_between_things_is_one_blank() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("thing\n");
            wrote_line();
            blank_line();
            separate();
            print("next");
        });
        assert_eq!(out, "thing\n\nnext");
    }

    #[test]
    fn empty_thinking_counts_as_the_blank() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("banner\n");
            wrote_line();
            // the empty thinking: no dots, no separate, no wrote_* --- just a hole
            separate();
            print("answer");
        });
        assert_eq!(out, "banner\n\nanswer");
    }

    #[test]
    fn reset_rearms_the_screen() {
        let _g = serial();
        let out = printed(|| {
            separate();
            print("x\n");
            wrote_line();
            reset();
            separate();
            print("y");
        });
        assert_eq!(out, "x\ny");
    }

    #[test]
    fn state_transitions() {
        let _g = serial();
        let _ = printed(|| {
            separate(); // clean: nothing printed, the thing is due
            print("thing\n");
            wrote_line();
            assert_eq!(state(), ScreenState::Due);
            wrote_partial();
            assert_eq!(state(), ScreenState::Partial);
            wrote_line();
            assert_eq!(state(), ScreenState::Due);
            blank_line();
            assert_eq!(state(), ScreenState::Clean);
            ended_with_blank();
            assert_eq!(state(), ScreenState::Clean);
        });
        reset();
    }

    // --- tab title and desktop notifications -----------------------------------------

    const CLASSIC: &str = "{ACTIVITY}[{APP-ABBR}] {CWD-NAME}";

    /// settings with this tab-title template; the microspace is `ms`, no
    /// conversation ID
    struct Tty {
        _serial: std::sync::MutexGuard<'static, ()>,
        _dir: tempfile::TempDir,
    }

    fn tty(template: &str) -> Tty {
        let serial = serial();
        let dir = tempfile::tempdir().unwrap();
        crate::configure(crate::Settings {
            prompt_template: String::new(),
            tab_title_template: template.to_string(),
            alert_sound: String::new(),
            microspace: dir.path().join("ms"),
            history_file: dir.path().join("history"),
            completions: Vec::new(),
            arguments: Default::default(),
            log: |_, _| {},
        });
        reset_all();
        Tty {
            _serial: serial,
            _dir: dir,
        }
    }

    #[test]
    fn set_title_prefixes_the_activity_icon() {
        let _t = tty(CLASSIC);
        for (activity, prefix) in [
            (Activity::Idle, "❓ "),
            (Activity::Away, "🌙 "),
            (Activity::Working, "⏳ "),
            (Activity::Question, "❓ "),
            (Activity::Approval, "🛑 "),
        ] {
            let got = test_sink::collect(|| set_title(activity));
            assert_eq!(got, format!("\x1b]2;{prefix}[mica] ms\x07"), "{activity:?}");
        }
    }

    #[test]
    fn set_title_renders_the_configured_template() {
        let _t = tty("{ACTIVITY}{APP} {APP-ABBR} {VERSION} | {PROVIDER} | {CONVO-ID} @ {CWD-NAME}");
        *CONVERSATION_ID.lock().unwrap() = "my-convo".into();
        set_provider("fake"); // as the core's provider-changed event leaves it
        set_core_version("1.60.0"); // as the core's hello leaves it
        let got = test_sink::collect(|| set_title(Activity::Working));
        assert_eq!(
            got,
            format!(
                "\x1b]2;⏳ {} mica v1.60.0 | fake | my-convo @ ms\x07",
                tp::APP_NAME
            )
        );
    }

    #[test]
    fn set_title_unknown_tokens_pass_through() {
        let _t = tty("{CONVO-ID} {NOPE}");
        *CONVERSATION_ID.lock().unwrap() = "c1".into();
        let got = test_sink::collect(|| set_title(Activity::Idle));
        assert_eq!(got, "\x1b]2;c1 {NOPE}\x07"); // {ACTIVITY} omitted: the template decides
    }

    #[test]
    fn set_title_renders_the_remaining_tokens() {
        // {CONVO-TIME} and {HOSTNAME}: the tokens the cases above leave out
        let _t = tty("{CONVO-TIME}@{HOSTNAME}");
        *CONVERSATION_ID.lock().unwrap() = "140509".into();
        let got = test_sink::collect(|| set_title(Activity::Idle));
        assert_eq!(got, format!("\x1b]2;140509@{}\x07", hostname()));
        assert!(!hostname().ends_with(".local"));
    }

    /// `{CONVO-CWD}`, as in the prompt: the root until the core's first
    /// `cwd-changed`, then where it says (shown at the title's next repaint,
    /// as `{PROVIDER}` is)
    #[test]
    fn the_title_shows_the_working_directory() {
        let _t = tty("{CWD-NAME} {CONVO-CWD}");
        assert_eq!(
            test_sink::collect(|| set_title(Activity::Idle)),
            "\x1b]2;ms $/\x07"
        );
        set_cwd("docs/fixtures");
        assert_eq!(
            test_sink::collect(|| set_title(Activity::Idle)),
            "\x1b]2;ms $/docs/fixtures/\x07"
        );
        reset_all();
    }

    #[test]
    fn conversation_id_token_tracks_set_conversation_id() {
        let _t = tty("{ACTIVITY}[{APP-ABBR}] {CWD-NAME} | {CONVO-ID}");
        let got = test_sink::collect(|| set_conversation_id("locking"));
        assert_eq!(
            got,
            "\x1b]775;convo=locking\x07\x1b]2;❓ [mica] ms | locking\x07"
        );
    }

    #[test]
    fn set_title_template_renders_verbatim_no_hidden_default() {
        let _t = tty("{ACTIVITY}[{APP-ABBR}] {CWD-NAME} | {CONVO-ID}");
        let got = test_sink::collect(|| set_title(Activity::Idle));
        assert_eq!(got, "\x1b]2;❓ [mica] ms | …\x07");
    }

    #[test]
    fn tokens_not_known_yet_hold_their_place() {
        let _t = tty("{VERSION} | {PROVIDER} | {CONVO-ID} | {CONVO-TIME}");
        assert_eq!(
            test_sink::collect(|| set_title(Activity::Idle)),
            "\x1b]2;… | … | … | …\x07"
        ); // before the hello
        set_core_version("1.81.0");
        set_provider("fake");
        *CONVERSATION_ID.lock().unwrap() = "c1".into();
        assert_eq!(
            test_sink::collect(|| set_title(Activity::Idle)),
            "\x1b]2;v1.81.0 | fake | c1 | c1\x07"
        );
        reset_all();
    }

    /// a context-status repaints the title only when its text changed
    #[test]
    fn a_refresh_repaints_only_a_changed_title() {
        let _t = tty("{ACTIVITY} {CONTEXT-USED}");
        reset_all();
        assert_eq!(
            test_sink::collect(refresh_title),
            "",
            "nothing before the first title"
        );
        crate::cache::set(40, None);
        set_title(Activity::Working);
        assert_eq!(
            test_sink::collect(refresh_title),
            "",
            "the same text is not painted again"
        );
        crate::cache::observe(Some(41), None);
        assert!(test_sink::collect(refresh_title).contains("41%"));
        reset_all();
    }

    #[test]
    fn notify_sends_osc_777_with_title_and_body() {
        let _t = tty(CLASSIC);
        let got = test_sink::collect(|| notify("approve? ls"));
        assert_eq!(got, "\x1b]777;notify;[mica] ms;approve? ls\x07");
    }

    #[test]
    fn notify_title_names_the_conversation() {
        let _t = tty(CLASSIC);
        test_sink::collect(|| set_conversation_id("locking")); // drop the title repaint
        let got = test_sink::collect(|| notify("approve? ls"));
        assert_eq!(got, "\x1b]777;notify;[mica] ms (locking);approve? ls\x07");
    }

    #[test]
    fn notify_strips_control_characters_and_caps_length() {
        let _t = tty(CLASSIC);
        let got = test_sink::collect(|| notify(&format!("a\x07b\n\x1bc{}", "x".repeat(500))));
        let body = got
            .strip_prefix("\x1b]777;notify;[mica] ms;")
            .unwrap()
            .strip_suffix('\x07')
            .unwrap();
        assert!(body.starts_with("ab x"));
        assert_eq!(body.chars().count(), NOTIFY_MAX);
        assert!(!body.contains('\x07') && !body.contains('\x1b'));
    }

    #[test]
    fn osc_is_silent_when_stdout_is_not_a_tty() {
        let _t = tty(CLASSIC);
        // captured output is never a terminal: nothing goes out, nothing is captured
        let ((), out) = capture(|| {
            assert!(!terminal_out());
            set_title(Activity::Working);
            notify("hello");
        });
        assert_eq!(out, "");
    }

    #[test]
    fn conversation_id_round_trip() {
        let _t = tty(CLASSIC);
        test_sink::collect(|| {
            set_conversation_id("140509");
            assert_eq!(conversation_id(), "140509");
            set_conversation_id("");
            assert_eq!(conversation_id(), "");
        });
    }

    #[test]
    fn set_conversation_id_announces_osc_775() {
        let _t = tty(CLASSIC);
        let got = test_sink::collect(|| set_conversation_id("dev-docs"));
        assert_eq!(got, "\x1b]775;convo=dev-docs\x07\x1b]2;❓ [mica] ms\x07");
    }

    #[test]
    fn an_empty_conversation_id_still_announces() {
        let _t = tty(CLASSIC);
        let got = test_sink::collect(|| set_conversation_id(""));
        assert_eq!(got, "\x1b]775;convo=\x07\x1b]2;❓ [mica] ms\x07");
    }

    #[test]
    fn announce_is_silent_when_stdout_is_not_a_tty() {
        let _t = tty(CLASSIC);
        let ((), out) = capture(|| set_conversation_id("dev-docs"));
        assert_eq!(out, "");
        assert_eq!(conversation_id(), "dev-docs"); // recorded all the same
    }

    #[test]
    fn announce_conversation_stands_alone() {
        let _t = tty(CLASSIC);
        let got = test_sink::collect(announce_conversation);
        assert_eq!(got, "\x1b]775;convo=\x07");
    }

    // --- the harness voice and the capture plumbing ------------

    #[test]
    fn harness_voice_lines_are_separated_and_green_and_a_warning_red() {
        let _g = serial();
        let out = printed(|| {
            say("one");
            warn("two");
            harness("three");
            note("four");
        });
        assert_eq!(
            out,
            format!("{HARNESS_COLOR}one{RESET}\n\n{PROBLEM_COLOR}[WARNING: two]{RESET}\n{HARNESS_COLOR}three{RESET}\n\n{SECONDARY_COLOR}four{RESET}\n")
        );
        reset();
    }

    #[test]
    fn captures_nest_and_restore() {
        let _g = serial();
        let (inner, outer) = capture(|| {
            crate::out!("a");
            let ((), inner) = capture(|| crate::outln!("b"));
            assert!(capturing());
            crate::outln!();
            inner
        });
        assert_eq!((inner.as_str(), outer.as_str()), ("b\n", "a\n"));
        assert!(!capturing());
        emit(""); // the real stdout path: nothing visible
    }

    #[test]
    fn reset_all_forgets_the_conversation_and_any_capture() {
        let _t = tty(CLASSIC);
        *CONVERSATION_ID.lock().unwrap() = "x".into();
        *CAPTURE.lock().unwrap() = Some(String::new());
        set_core_version("1.60.0");
        set_state(ScreenState::Partial);
        reset_all();
        assert!(!capturing() && conversation_id().is_empty() && state() == ScreenState::Clean);
        assert_eq!(version_token(), "", "no version before the next hello");
        assert_eq!(microspace_name(), "ms");
    }

    /// the machine's name is whatever the machine says (a router may add its
    /// own domain, as `Mac.lan`), so the test is on the suffix rule alone
    #[test]
    fn the_mdns_suffix_is_dropped_and_other_names_are_kept() {
        assert_eq!(bare_name("Mac.local"), "Mac");
        assert_eq!(bare_name("Mac.lan"), "Mac.lan");
        assert_eq!(bare_name("Mac"), "Mac");
        assert_eq!(bare_name(""), "");
        assert!(!hostname().ends_with(".local"));
    }
}
