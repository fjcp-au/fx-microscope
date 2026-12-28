//! The terminal UI's own settings: handed over by the agent core inside the
//! wire's `hello.ui` field, set each time the core's config loads (and again
//! if its `/config` reload re-sends the hello). Session state --- the
//! conversation, the provider, the context fill --- never comes this way:
//! it arrives on the wire.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use microprotocol::ui_events::UiSettings as WireSettings;

pub struct Settings {
    /// the prompt template (`[conversation] prompt`), tokens unsubstituted
    pub prompt_template: String,
    /// the tab title template (`[conversation.tab-title]`)
    pub tab_title_template: String,
    /// the approval gate's alert sound file; empty for none
    pub alert_sound: String,
    /// the microspace: where `$`/`$$` run, and the titles' `{CWD-NAME}`
    pub microspace: PathBuf,
    /// readline's history file
    pub history_file: PathBuf,
    /// the slash commands' names, for tab completion
    pub completions: Vec<String>,
    /// per command, the values its first argument takes (from `hello.ui`)
    pub arguments: std::collections::BTreeMap<String, Vec<String>>,
    /// the core's session log, reported for this side's own failures (an
    /// alert sound that would not play); this side's notes go to its stderr
    /// --- the log function does not cross a process
    pub log: fn(&str, serde_json::Value),
}

static SETTINGS: RwLock<Option<Arc<Settings>>> = RwLock::new(None);

/// set (or replace) the settings
pub fn configure(settings: Settings) {
    *SETTINGS.write().expect("settings lock") = Some(Arc::new(settings));
}

/// back to before the first hello
#[cfg(test)]
pub fn unconfigure() {
    *SETTINGS.write().expect("settings lock") = None;
}

/// the settings, once the host has configured them
pub fn settings() -> Option<Arc<Settings>> {
    SETTINGS.read().expect("settings lock").clone()
}

/// apply settings that crossed the wire inside `hello`: the same values the
/// core's config carries. Nothing is configured until the first hello ---
/// the UI draws nothing before it --- and every later hello replaces the
/// values (a `/config` reload re-sends them). This side's own failures go
/// to its stderr, never the core's session log
pub fn apply_wire(wire: &WireSettings) {
    let handed = Settings {
        prompt_template: wire.prompt_template.clone(),
        tab_title_template: wire.tab_title_template.clone(),
        alert_sound: wire.alert_sound.clone(),
        microspace: PathBuf::from(&wire.microspace),
        history_file: PathBuf::from(&wire.history_file),
        completions: wire.completions.clone(),
        arguments: wire.arguments.clone(),
        log: |kind, data| eprintln!("microscope (terminal UI): {kind}: {data}"),
    };
    configure(handed);
}
