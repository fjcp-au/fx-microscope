//! the account's usage limits (the `usage-limits` event, fx-microprotocol's
//! `docs/usage-limits.md`): kept as they come, newest by `observed_at` for
//! each source, and drawn as one quiet line under each turn's stats line,
//! `5-hour 24% · resets 00:10 MEL · Weekly 17% · resets Fri 13:00 MEL`, in
//! FXMacroscope's labels and time form (scopekit's `UsageGauge`): reset times
//! in this Mac's own time zone, tagged with its city's first three letters. A
//! window whose reset has passed reads `reset since 00:10 MEL`, without its
//! stale share. A window near its cap is yellow, a rejected one red;
//! the overage shows only while it is in use. With no figures to show the
//! line stays, dimmed, as a placeholder (grey out, don't hide): `No usage
//! figures yet`, or `No usage figures from this provider` when the core's
//! `provider-changed` said the provider reports none (an API key).
//!
//! The figures arrive as `Event::UsageLimits` (`route` hands them here)
//!
//! Two more last-value events of the same family (fx-microprotocol's
//! `docs/limits.md`, `docs/usage-limits.md`) are kept here too. `limit` says
//! a usage limit has stopped the agent (`Limited · until 18:20 MEL`, `Limited
//! · out of credit`) or, bare, that none does now (`Limit lifted`): each
//! change draws one notice, a repeat of the same limit draws nothing.
//! `usage-spend` is the account's extra usage (`Extra usage US$5.41 of
//! US$100.00 · balance US$3.00`): one more quiet line under the usage line
//! while there is anything to say, marked stale when its last fetch failed.

use std::collections::BTreeMap;
use std::sync::Mutex;

use microprotocol::limits::{Limit, LimitKind, LimitNotice};
use microprotocol::ui_events::{UsageLimits, UsageSpend};

use crate::style::{ITALIC, PROBLEM_COLOR, RESET, SECONDARY_COLOR, STOP_COLOR};

/// the usage line's text while there are no figures to show
pub const PLACEHOLDER: &str = "No usage figures yet";

/// the placeholder for a provider that reports none (`usage_limits: false`)
pub const PLACEHOLDER_NONE: &str = "No usage figures from this provider";

/// a window at or past this share used is drawn in the warning colour
pub const WARN_AT: f64 = 0.8;

/// the newest figures of each source
static LATEST: Mutex<BTreeMap<String, UsageLimits>> = Mutex::new(BTreeMap::new());

/// whether the provider in use reports usage figures, as its
/// `provider-changed` said (`usage_limits`): None when it didn't say
static REPORTS: Mutex<Option<bool>> = Mutex::new(None);

/// note what `provider-changed` said of the provider's usage figures
pub fn set_reports(reports: Option<bool>) {
    *REPORTS.lock().expect("reports lock") = reports;
}

/// keep these figures unless the source already has newer ones
pub fn observe(limits: UsageLimits) {
    let mut latest = LATEST.lock().expect("limits lock");
    if latest
        .get(&limits.source)
        .is_some_and(|kept| kept.observed_at > limits.observed_at)
    {
        return;
    }
    latest.insert(limits.source.clone(), limits);
}

/// the newest extra-usage figures of each source
static SPEND: Mutex<BTreeMap<String, UsageSpend>> = Mutex::new(BTreeMap::new());

/// the limit now stopping the agent, as the last `limit` event said
static LIMITED: Mutex<Option<Limit>> = Mutex::new(None);

/// keep these extra-usage figures unless the source already has newer ones
pub fn observe_spend(spend: UsageSpend) {
    let mut kept = SPEND.lock().expect("spend lock");
    if kept.get(&spend.source).is_some_and(|held| !spend.supersedes(held)) {
        return;
    }
    kept.insert(spend.source.clone(), spend);
}

/// a `limit` event: the notice's text when the limit is new or changed, or
/// that it lifted (`Limit lifted`); None for a repeat, and for the bare form
/// when nothing was held
pub fn observe_limit(notice: Option<LimitNotice>) -> Option<String> {
    // the limit alone is compared: `since` and `beacon_to` change as the
    // beacon goes, with the same limit still holding
    let limit = notice.map(|n| n.limit);
    let mut held = LIMITED.lock().expect("limited lock");
    if *held == limit {
        return None;
    }
    let text = match &limit {
        Some(limit) => limit_words(limit, now(), local),
        None => LIFTED.to_string(),
    };
    *held = limit;
    Some(text)
}

/// the notice for a limit that no longer stops the agent
pub const LIFTED: &str = "Limit lifted";

/// forget every source's figures and the limit (for tests)
pub fn reset() {
    LATEST.lock().expect("limits lock").clear();
    SPEND.lock().expect("spend lock").clear();
    *LIMITED.lock().expect("limited lock") = None;
    set_reports(None);
}

/// what stopped the agent, in words: `Limited · until 18:20 MEL` for a window
/// (or a cap with a known reset), `Limited · out of credit`, `Limited ·
/// spending cap reached`; `top up to lift it sooner` when the human can; the
/// provider's own words last. A reset already past is left out
pub fn limit_words(limit: &Limit, now: i64, local: fn(i64) -> Local) -> String {
    let mut parts = vec!["Limited".to_string()];
    match limit.kind {
        LimitKind::Credit => parts.push("out of credit".into()),
        LimitKind::Cap => parts.push("spending cap reached".into()),
        LimitKind::Window | LimitKind::Other => {}
    }
    if let Some(window) = limit.window.as_deref().filter(|w| !w.is_empty()) {
        parts.push(label(window));
    }
    if let Some(at) = limit.resets_at.filter(|at| *at > now) {
        parts.push(format!("until {}", when(at, now, local)));
    }
    if limit.topup {
        parts.push("top up to lift it sooner".into());
    }
    if let Some(message) = limit.message.as_deref().filter(|m| !m.is_empty()) {
        parts.push(message.to_string());
    }
    parts.join(" \u{b7} ")
}

/// the extra usage as one quiet line (`Extra usage US$5.41 of US$100.00 ·
/// balance US$3.00`), red once the cap is hit, `stale` after its time when
/// the last fetch failed; empty when extra usage is off or nothing is known
pub fn spend_line(spend: &UsageSpend, now: i64, local: fn(i64) -> Local) -> String {
    if spend.enabled == Some(false) {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut head = String::from("Extra usage");
    if let Some(used) = &spend.used {
        head.push(' ');
        head.push_str(&used.display());
        if let Some(limit) = &spend.limit {
            head.push_str(&format!(" of {}", limit.display()));
        }
    }
    if spend.limit.is_none() && spend.capped == Some(true) {
        head.push_str(" (capped)"); // a cap, its amount unknown
    }
    if spend.used.is_some() || spend.limit.is_some() || spend.capped == Some(true) {
        parts.push(head);
    }
    if let Some(balance) = &spend.balance {
        parts.push(format!("balance {}", balance.display()));
    }
    if parts.is_empty() && spend.limit_hit != Some(true) {
        return String::new();
    }
    let mut text = parts.join(" \u{b7} ");
    if spend.limit_hit == Some(true) {
        let hit = format!("{PROBLEM_COLOR}cap reached{SECONDARY_COLOR}");
        text = if text.is_empty() {
            format!("Extra usage \u{b7} {hit}")
        } else {
            format!("{text} \u{b7} {hit}")
        };
    }
    if spend.failed_at.is_some() {
        text.push_str(&format!(
            " \u{b7} stale, as of {}",
            when(spend.fetched_at, now, local)
        ));
    }
    format!("{SECONDARY_COLOR}{text}{RESET}")
}

/// the lines to draw now, one per source with anything to show, else the
/// dimmed placeholder
pub fn lines() -> Vec<String> {
    let now = now();
    let lines: Vec<String> = LATEST
        .lock()
        .expect("limits lock")
        .values()
        .map(|l| line(l, now, local))
        .filter(|l| !l.is_empty())
        .collect();
    let mut lines = if lines.is_empty() {
        vec![placeholder()]
    } else {
        lines
    };
    lines.extend(
        SPEND
            .lock()
            .expect("spend lock")
            .values()
            .map(|s| spend_line(s, now, local))
            .filter(|l| !l.is_empty()),
    );
    lines
}

/// the usage line with no figures: grey and italic, like the other placeholders
pub fn placeholder() -> String {
    let text = if *REPORTS.lock().expect("reports lock") == Some(false) {
        PLACEHOLDER_NONE
    } else {
        PLACEHOLDER
    };
    format!("{SECONDARY_COLOR}{ITALIC}{text}{RESET}")
}

/// the figures as one line, coloured, given now and a way to read an instant
/// as local (weekday 0 = Sunday, hour, minute); empty when there's nothing
pub fn line(limits: &UsageLimits, now: i64, local: fn(i64) -> Local) -> String {
    let mut parts: Vec<String> = Vec::new();
    if limits.windows.is_empty() {
        // only the top-level figures: the limiting window (or `Limit`) and its reset
        let past = limits.resets_at.is_some_and(|at| at <= now);
        let name = limits.limiting_window.as_deref().map(label);
        if name.is_some() || limits.resets_at.is_some() {
            let status = if past { None } else { limits.status.as_deref() };
            let mut part = paint(&name.unwrap_or_else(|| "Limit".to_string()), status, None);
            if let Some(at) = limits.resets_at {
                part.push_str(&format!(" · {}", resets(at, now, local)));
            }
            parts.push(part);
        }
    }
    for window in &limits.windows {
        let past = window.resets_at.is_some_and(|at| at <= now);
        let mut text = label(&window.name);
        let (status, share) = if past {
            (None, None)
        } else {
            (window.status.as_deref(), window.fraction())
        };
        if let Some(share) = share {
            text = join_words(&text, &format!("{:.0}%", share * 100.0));
        }
        let mut part = paint(&text, status, share);
        if let Some(at) = window.resets_at {
            part.push_str(&format!(" · {}", resets(at, now, local)));
        }
        parts.push(part);
    }
    if let Some(overage) = limits.overage.as_ref().filter(|o| o.in_use == Some(true)) {
        let mut text = paint("Overage in use", overage.status.as_deref(), None);
        if let Some(at) = overage.resets_at {
            text.push_str(&format!(" · {}", resets(at, now, local)));
        }
        parts.push(text);
    }
    if parts.is_empty() {
        return String::new();
    }
    format!("{SECONDARY_COLOR}{}{RESET}", parts.join(" · "))
}

/// a window's name as FXMacroscope reads it: `five_hour` is `5-hour`,
/// `seven_day` `Weekly`, `seven_day_opus` `Weekly Opus`, `seven_day_sonnet`
/// `Weekly Sonnet`; another keeps its name with spaces for the underscores
pub fn label(name: &str) -> String {
    match name {
        "five_hour" => "5-hour".to_string(),
        "seven_day" => "Weekly".to_string(),
        "seven_day_opus" => "Weekly Opus".to_string(),
        "seven_day_sonnet" => "Weekly Sonnet".to_string(),
        other => other.replace('_', " "),
    }
}

/// the status's colour around the text, then back to the line's grey: red when
/// rejected, yellow at a warning or at `WARN_AT` used, else as the line
fn paint(text: &str, status: Option<&str>, utilization: Option<f64>) -> String {
    let colour = match status {
        Some("rejected") => Some(PROBLEM_COLOR),
        Some(s) if s.ends_with("warning") => Some(STOP_COLOR),
        _ if utilization.is_some_and(|u| u >= WARN_AT) => Some(STOP_COLOR),
        _ => None,
    };
    match colour {
        Some(colour) => format!("{colour}{text}{SECONDARY_COLOR}"),
        None => text.to_string(),
    }
}

/// `resets 14:00 MEL`, or `reset since 14:00 MEL` once the time has passed
/// (the figures predate it: the window has started afresh)
pub fn resets(at: i64, now: i64, local: fn(i64) -> Local) -> String {
    let time = when(at, now, local);
    if at <= now {
        format!("reset since {time}")
    } else {
        format!("resets {time}")
    }
}

/// a reset's time as FXMacroscope draws it: the time alone on today's date
/// (`14:00`), else the weekday too (`Fri 13:00`), and the date when it is six
/// days or more away (`Fri 21 Nov 13:00`); the zone's tag after it
pub fn when(at: i64, now: i64, local: fn(i64) -> Local) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let then = local(at);
    let clock = format!("{:02}:{:02} {}", then.hour, then.minute, then.zone);
    let weekday = DAYS[then.weekday.rem_euclid(7) as usize];
    if then.day == local(now).day {
        clock
    } else if (at - now).abs() < 6 * 86_400 {
        format!("{weekday} {clock}")
    } else {
        format!(
            "{weekday} {} {} {clock}",
            then.month_day,
            MONTHS[then.month.rem_euclid(12) as usize]
        )
    }
}

/// a zone's short tag: the city of its identifier, its first three letters in
/// capitals (`Australia/Melbourne` is `MEL`, `America/New_York` `NEW`); an
/// identifier with no city (`UTC`) stands as it is
pub fn zone_tag(identifier: &str) -> String {
    match identifier.rsplit_once('/') {
        Some((_, city)) => city.chars().take(3).collect::<String>().to_uppercase(),
        None => identifier.to_string(),
    }
}

/// this Mac's zone identifier (`Australia/Melbourne`): `TZ` if set to a zone
/// name, else where `/etc/localtime` points; None when neither says
fn zone_identifier() -> Option<String> {
    let from_path = |path: &str| path.split_once("zoneinfo/").map(|(_, id)| id.to_string());
    if let Some(tz) = std::env::var("TZ").ok().filter(|tz| !tz.is_empty()) {
        let tz = tz.trim_start_matches(':');
        return Some(from_path(tz).unwrap_or_else(|| tz.to_string()));
    }
    let target = std::fs::read_link("/etc/localtime").ok()?;
    from_path(&target.to_string_lossy())
}

fn join_words(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("{a} {b}"),
    }
}

/// now, in epoch seconds
pub fn now() -> i64 {
    // SAFETY: time with a null pointer only returns the time
    unsafe { libc::time(std::ptr::null_mut()) }
}

/// an instant read in a time zone
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    /// the zone's calendar day, counted from the epoch: equal for two instants on the same date
    pub day: i64,
    /// 0 = Sunday
    pub weekday: i64,
    /// 1 to 31
    pub month_day: i64,
    /// 0 = January
    pub month: i64,
    pub hour: i64,
    pub minute: i64,
    /// the zone's tag (`MEL`)
    pub zone: String,
}

/// an instant in this Mac's own time zone
pub fn local(at: i64) -> Local {
    // SAFETY: localtime_r with a zeroed tm filled in by localtime_r
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&at, &mut tm).is_null() {
            return Local {
                day: at.div_euclid(86_400),
                weekday: 0,
                month_day: 1,
                month: 0,
                hour: 0,
                minute: 0,
                zone: "UTC".to_string(),
            };
        }
        tm
    };
    let zone = zone_identifier()
        .map(|id| zone_tag(&id))
        .unwrap_or_else(|| {
            // SAFETY: tm_zone is a NUL-terminated abbreviation owned by the C library, or null
            let abbreviation = unsafe {
                if tm.tm_zone.is_null() {
                    None
                } else {
                    Some(
                        std::ffi::CStr::from_ptr(tm.tm_zone)
                            .to_string_lossy()
                            .into_owned(),
                    )
                }
            };
            abbreviation.unwrap_or_default()
        });
    Local {
        day: (at + tm.tm_gmtoff).div_euclid(86_400),
        weekday: i64::from(tm.tm_wday),
        month_day: i64::from(tm.tm_mday),
        month: i64::from(tm.tm_mon),
        hour: i64::from(tm.tm_hour),
        minute: i64::from(tm.tm_min),
        zone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use microprotocol::ui_events::Event;
    use microscope_testkit::serial;

    /// a `usage-limits` line's figures, decoded as the wire does
    fn parse(line: &str) -> Option<UsageLimits> {
        match serde_json::from_str::<Event>(line) {
            Ok(Event::UsageLimits(limits)) => Some(limits),
            _ => None,
        }
    }

    /// the spec's example, observed at `observed_at`
    const EXAMPLE: &str = r#"{"type":"usage-limits","source":"claude-subscription","observed_at":1794390000,"status":"allowed","resets_at":1794402600,"limiting_window":"five_hour","windows":[{"name":"five_hour","utilization":0.24,"resets_at":1794402600,"status":"allowed"},{"name":"seven_day","utilization":0.17,"resets_at":1794535200,"status":"allowed"}],"overage":{"status":"allowed","in_use":false,"resets_at":1796083200}}"#;

    /// UTC, so the tests read the same in any zone (1794390000 is Wednesday 09:40)
    fn utc(at: i64) -> Local {
        let days = at.div_euclid(86_400);
        let secs = at.rem_euclid(86_400);
        // the civil date from the day count (Howard Hinnant's algorithm)
        let z = days + 719_468;
        let day_of_era = z.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let month_day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
        let month = if shifted_month < 10 {
            shifted_month + 2
        } else {
            shifted_month - 10
        };
        Local {
            day: days,
            weekday: (days + 4).rem_euclid(7),
            month_day,
            month,
            hour: secs / 3600,
            minute: secs % 3600 / 60,
            zone: "UTC".to_string(),
        }
    }

    /// the placeholder says "none from this provider" only when `provider-changed` said so
    #[test]
    fn the_placeholder_follows_what_the_provider_reports() {
        let _g = serial();
        reset();
        assert_eq!(lines(), vec![grey(&format!("{ITALIC}{PLACEHOLDER}"))]);
        set_reports(Some(true));
        assert_eq!(lines(), vec![grey(&format!("{ITALIC}{PLACEHOLDER}"))]);
        set_reports(Some(false));
        assert_eq!(lines(), vec![grey(&format!("{ITALIC}{PLACEHOLDER_NONE}"))]);
        set_reports(None);
        assert_eq!(lines(), vec![grey(&format!("{ITALIC}{PLACEHOLDER}"))]);
        reset();
    }

    fn grey(text: &str) -> String {
        format!("{SECONDARY_COLOR}{text}{RESET}")
    }

    #[test]
    fn the_spec_example_reads_as_the_quiet_line() {
        let limits = parse(EXAMPLE).unwrap();
        assert_eq!(
            line(&limits, limits.observed_at, utc),
            grey("5-hour 24% · resets 13:10 UTC · Weekly 17% · resets Fri 02:00 UTC")
        );
    }

    #[test]
    fn bare_figures_show_nothing() {
        assert!(parse(r#"{"type":"usage","input":1}"#).is_none());
        assert!(parse("not json").is_none());
        assert!(parse(r#"{"type":"usage-limits"}"#).is_none()); // no source: not figures
        let bare = parse(r#"{"type":"usage-limits","source":"s","observed_at":1}"#).unwrap();
        assert_eq!(line(&bare, 0, utc), ""); // nothing known, nothing shown
    }

    #[test]
    fn near_the_cap_is_yellow_and_rejected_is_red() {
        let limits = parse(r#"{"type":"usage-limits","source":"s","observed_at":0,"windows":[{"name":"five_hour","utilization":0.85},{"name":"seven_day","utilization":0.5,"status":"allowed_warning"},{"name":"seven_day_opus","utilization":1.0,"status":"rejected"}]}"#).unwrap();
        assert_eq!(
            line(&limits, 0, utc),
            grey(&format!("{STOP_COLOR}5-hour 85%{SECONDARY_COLOR} · {STOP_COLOR}Weekly 50%{SECONDARY_COLOR} · {PROBLEM_COLOR}Weekly Opus 100%{SECONDARY_COLOR}"))
        );
    }

    #[test]
    fn without_windows_the_limiting_one_and_its_reset_show() {
        let limits = parse(r#"{"type":"usage-limits","source":"s","observed_at":0,"status":"allowed_warning","resets_at":3000,"limiting_window":"five_hour"}"#).unwrap();
        assert_eq!(
            line(&limits, 0, utc),
            grey(&format!(
                "{STOP_COLOR}5-hour{SECONDARY_COLOR} · resets 00:50 UTC"
            ))
        );
        // no limiting window named: `Limit`
        let unnamed =
            parse(r#"{"type":"usage-limits","source":"s","observed_at":0,"resets_at":3000}"#)
                .unwrap();
        assert_eq!(line(&unnamed, 0, utc), grey("Limit · resets 00:50 UTC"));
    }

    #[test]
    fn a_window_past_its_reset_drops_its_share_and_colour() {
        let limits = parse(r#"{"type":"usage-limits","source":"s","observed_at":0,"windows":[{"name":"five_hour","utilization":0.9,"status":"allowed_warning","resets_at":100}]}"#).unwrap();
        assert_eq!(
            line(&limits, 1000, utc),
            grey("5-hour · reset since 00:01 UTC")
        );
    }

    #[test]
    fn the_overage_shows_only_in_use() {
        let limits = parse(r#"{"type":"usage-limits","source":"s","observed_at":0,"windows":[{"name":"five_hour","utilization":1.0,"status":"rejected"}],"overage":{"status":"allowed","in_use":true,"resets_at":600}}"#).unwrap();
        assert_eq!(
            line(&limits, 0, utc),
            grey(&format!(
                "{PROBLEM_COLOR}5-hour 100%{SECONDARY_COLOR} · Overage in use · resets 00:10 UTC"
            ))
        );
    }

    #[test]
    fn window_names_read_as_macs_labels_them() {
        assert_eq!(label("five_hour"), "5-hour");
        assert_eq!(label("seven_day"), "Weekly");
        assert_eq!(label("seven_day_opus"), "Weekly Opus");
        assert_eq!(label("seven_day_sonnet"), "Weekly Sonnet");
        assert_eq!(label("monthly"), "monthly");
        assert_eq!(label("some_new_window"), "some new window");
    }

    #[test]
    fn a_reset_on_another_date_names_its_weekday_and_a_far_one_its_date() {
        assert_eq!(when(86_399, 0, utc), "23:59 UTC");
        assert_eq!(when(86_400, 0, utc), "Fri 00:00 UTC"); // 1970-01-02: tomorrow
        assert_eq!(when(6 * 86_400, 0, utc), "Wed 7 Jan 00:00 UTC"); // six days away: the date too
        assert_eq!(when(0, 86_400, utc), "Thu 00:00 UTC"); // yesterday
        assert_eq!(resets(100, 1000, utc), "reset since 00:01 UTC");
        assert_eq!(resets(1000, 100, utc), "resets 00:16 UTC");
    }

    #[test]
    fn a_zone_is_tagged_by_its_city() {
        assert_eq!(zone_tag("Australia/Melbourne"), "MEL");
        assert_eq!(zone_tag("America/New_York"), "NEW");
        assert_eq!(zone_tag("America/Argentina/Buenos_Aires"), "BUE");
        assert_eq!(zone_tag("UTC"), "UTC");
    }

    #[test]
    fn the_newest_figures_of_each_source_are_kept() {
        let _g = serial();
        reset();
        let at = |t: i64, share: f64| {
            parse(&format!(r#"{{"type":"usage-limits","source":"s","observed_at":{t},"windows":[{{"name":"five_hour","utilization":{share}}}]}}"#)).unwrap()
        };
        observe(at(10, 0.3));
        observe(at(5, 0.1)); // older: ignored
        assert_eq!(lines(), [grey("5-hour 30%")]);
        observe(at(10, 0.4)); // the same moment: the later line wins
        assert_eq!(lines(), [grey("5-hour 40%")]);
        reset();
        assert_eq!(lines(), [placeholder()]); // nothing known: the dimmed placeholder
        observe(parse(r#"{"type":"usage-limits","source":"s","observed_at":20}"#).unwrap());
        assert_eq!(lines(), [placeholder()]); // figures with nothing to show: the same
        reset();
    }

    fn notice_of(json: &str) -> Option<LimitNotice> {
        match serde_json::from_str::<Event>(json) {
            Ok(Event::Limit { limit }) => limit,
            other => panic!("not a limit event: {other:?}"),
        }
    }

    fn spend_of(json: &str) -> UsageSpend {
        match serde_json::from_str::<Event>(json) {
            Ok(Event::UsageSpend(spend)) => spend,
            other => panic!("not a usage-spend event: {other:?}"),
        }
    }

    const NOW: i64 = 1_794_390_000; // Wednesday 09:40 UTC

    #[test]
    fn a_limit_is_worded_by_its_kind_reset_and_topup() {
        let words = |json: &str| limit_words(&notice_of(json).unwrap().limit, NOW, utc);
        assert_eq!(
            words(r#"{"type":"limit","limit":{"kind":"window","resets_at":1794402600}}"#),
            "Limited \u{b7} until 13:10 UTC"
        );
        assert_eq!(
            words(r#"{"type":"limit","limit":{"kind":"credit","topup":true}}"#),
            "Limited \u{b7} out of credit \u{b7} top up to lift it sooner"
        );
        assert_eq!(
            words(r#"{"type":"limit","limit":{"kind":"cap","message":"monthly cap"}}"#),
            "Limited \u{b7} spending cap reached \u{b7} monthly cap"
        );
        // the window the provider named, in the usage line's own label
        assert_eq!(
            words(r#"{"type":"limit","limit":{"kind":"window","window":"five_hour"}}"#),
            "Limited \u{b7} 5-hour"
        );
        // a reset already past is left out; a kind this build doesn't know reads as plain
        assert_eq!(
            words(r#"{"type":"limit","limit":{"kind":"quota","resets_at":1794380000}}"#),
            "Limited"
        );
    }

    #[test]
    fn a_limit_notice_comes_once_per_change_and_lifts_when_bare() {
        let _g = serial();
        reset();
        assert_eq!(observe_limit(notice_of(r#"{"type":"limit"}"#)), None); // nothing held, nothing lifted
        let credit = r#"{"type":"limit","limit":{"kind":"credit","since":"2026-11-27 12:00:00+11:00"}}"#;
        assert!(observe_limit(notice_of(credit))
            .unwrap()
            .contains("out of credit"));
        assert_eq!(observe_limit(notice_of(credit)), None); // a repeat
        // the same limit once the beacon has gone, or seen at another time: still a repeat
        let beaconed = r#"{"type":"limit","limit":{"kind":"credit","since":"2026-11-27 12:05:00+11:00","beacon_to":"arch/comms"}}"#;
        assert_eq!(observe_limit(notice_of(beaconed)), None);
        assert!(observe_limit(notice_of(r#"{"type":"limit","limit":{"kind":"cap"}}"#)).is_some()); // a change
        assert_eq!(
            observe_limit(notice_of(r#"{"type":"limit"}"#)).as_deref(),
            Some(LIFTED)
        );
        assert_eq!(observe_limit(None), None);
        reset();
    }

    #[test]
    fn extra_usage_is_one_quiet_line() {
        let line = |json: &str| spend_line(&spend_of(json), NOW, utc);
        let head = r#"{"type":"usage-spend","source":"claude-subscription","fetched_at":1794380000"#;
        let money = |minor: i64| {
            format!(r#"{{"amount_minor":{minor},"currency":"USD","exponent":2}}"#)
        };
        assert_eq!(
            line(&format!(
                r#"{head},"enabled":true,"used":{},"capped":true,"limit":{},"balance":{}}}"#,
                money(541),
                money(10_000),
                money(300)
            )),
            grey("Extra usage US$5.41 of US$100.00 \u{b7} balance US$3.00")
        );
        // a cap of unknown amount; no balance is unknown, never zero
        assert_eq!(
            line(&format!(r#"{head},"used":{},"capped":true}}"#, money(541))),
            grey("Extra usage US$5.41 (capped)")
        );
        // the cap hit shows in red, and a failed fetch leaves the figures stale
        let hit = line(&format!(
            r#"{head},"used":{},"limit":{},"limit_hit":true,"failed_at":1794389000,"error":"network"}}"#,
            money(10_000),
            money(10_000)
        ));
        assert!(hit.contains(&format!("{PROBLEM_COLOR}cap reached{SECONDARY_COLOR}")), "{hit}");
        assert!(hit.contains("stale, as of 06:53 UTC"), "{hit}");
        // off, or nothing known: no line
        assert_eq!(line(&format!(r#"{head},"enabled":false,"used":{}}}"#, money(5))), "");
        assert_eq!(line(&format!("{head}}}")), "");
    }

    #[test]
    fn the_newest_extra_usage_wins_and_draws_after_the_usage_line() {
        let _g = serial();
        reset();
        let at = |t: i64, minor: i64| {
            spend_of(&format!(
                r#"{{"type":"usage-spend","source":"s","fetched_at":{t},"used":{{"amount_minor":{minor},"currency":"USD","exponent":2}}}}"#
            ))
        };
        observe_spend(at(10, 100));
        observe_spend(at(5, 999)); // older: ignored
        assert_eq!(lines(), [placeholder(), grey("Extra usage US$1.00")]);
        observe_spend(at(10, 200)); // the same moment: the later one wins
        assert_eq!(lines()[1], grey("Extra usage US$2.00"));
        reset();
        assert_eq!(lines(), [placeholder()]);
    }

    #[test]
    fn local_reads_this_macs_zone() {
        let at = local(0);
        assert!(
            (0..7).contains(&at.weekday)
                && (0..24).contains(&at.hour)
                && (0..60).contains(&at.minute)
        );
        assert!((1..=31).contains(&at.month_day) && (0..12).contains(&at.month));
        assert!(!at.zone.is_empty());
    }
}
