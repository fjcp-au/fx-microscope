//! the prompt cache's countdown on the prompt line (fx-microprotocol's
//! `docs/cache-countdown.md`): the `prompt` gate's `cache_expires_at` (RFC
//! 3339, UTC; null when no lifetime is known) read against now, and drawn
//! after the context percentage as `42% · cache 4:12`, so the human can tell
//! whether replying now is cheap.
//!
//! - **Bands:** `cache 1h 0m` from an hour, `cache 52m` from eleven minutes,
//!   `cache 4:12` (minutes and seconds) below, amber under a minute, and
//!   `cache cold`, dimmed, once the time has passed
//! - **Nothing known, nothing shown:** a null or missing field, or one that
//!   doesn't parse, leaves the percentage alone (no stray ` · `)
//! - **As of the prompt's drawing:** the line editor owns the prompt once it
//!   is drawn, so the countdown doesn't tick while the human types; each new
//!   prompt shows it afresh

use crate::style::marked::{AMBER, DIM, GREEN};

use std::sync::Mutex;

/// the last context percentage and cache expiry seen, from `context-status`
/// (mid-turn) or the `prompt` gate (which overrides both)
static SEEN: Mutex<(Option<i64>, Option<String>)> = Mutex::new((None, None));

/// a `context-status`: each field present replaces the one kept, each absent
/// one leaves it (a frame with neither changes nothing)
pub fn observe(percent: Option<i64>, expires_at: Option<String>) {
    let mut seen = SEEN.lock().expect("context lock");
    if percent.is_some() {
        seen.0 = percent;
    }
    if expires_at.is_some() {
        seen.1 = expires_at;
    }
}

/// a `prompt` gate: both fields override, the expiry too when it is null
pub fn set(percent: i64, expires_at: Option<&str>) {
    *SEEN.lock().expect("context lock") = (Some(percent), expires_at.map(String::from));
}

/// what was last seen as plain text for the tab title: `42% · cache 4:12`;
/// empty while no percentage is known
pub fn seen_text(now: i64) -> String {
    let (percent, expires_at) = SEEN.lock().expect("context lock").clone();
    let Some(percent) = percent else {
        return String::new();
    };
    match countdown(expires_at.as_deref(), now) {
        None => format!("{percent}%"),
        Some((text, _)) => format!("{percent}% · {text}"),
    }
}

/// how the countdown is drawn: as the prompt, amber near the end, dimmed past it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Warm,
    Soon,
    Cold,
}

/// the countdown's text and band, given the expiry (as the wire has it) and
/// now (epoch seconds); None when no expiry is known
pub fn countdown(expires_at: Option<&str>, now: i64) -> Option<(String, Band)> {
    let left = epoch(expires_at?)? - now;
    Some(match left {
        ..=0 => ("cache cold".to_string(), Band::Cold),
        1..=59 => (format!("cache 0:{left:02}"), Band::Soon),
        60..=600 => (format!("cache {}:{:02}", left / 60, left % 60), Band::Warm),
        601..=3599 => (format!("cache {}m", left / 60), Band::Warm),
        _ => (
            format!("cache {}h {}m", left / 3600, left % 3600 / 60),
            Band::Warm,
        ),
    })
}

/// `{CONTEXT-USED}`: the percentage, then the countdown when one is known,
/// its colour wrapped in readline's markers and the prompt's green after it
pub fn context_used(percent: i64, expires_at: Option<&str>, now: i64) -> String {
    match countdown(expires_at, now) {
        None => format!("{percent}%"),
        Some((text, Band::Warm)) => format!("{percent}% · {text}"),
        Some((text, Band::Soon)) => format!("{percent}% · {AMBER}{text}{GREEN}"),
        Some((text, Band::Cold)) => format!("{percent}% · {DIM}{text}{GREEN}"),
    }
}

/// an RFC 3339 date-time as epoch seconds: `2026-11-13T13:20:00Z`, with
/// fractional seconds dropped and a `±hh:mm` offset applied; None when it
/// isn't one
pub fn epoch(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let num = |from: usize, to: usize| num_in(text, from, to);
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // past the seconds: an optional fraction, then the zone
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        rest = &fraction[digits..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            if rest.len() != 6 || rest.as_bytes()[3] != b':' {
                return None;
            }
            let (h, m) = (num_in(rest, 1, 3)?, num_in(rest, 4, 6)?);
            sign * (h * 3600 + m * 60)
        }
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

fn num_in(text: &str, from: usize, to: usize) -> Option<i64> {
    let part = text.get(from..to)?;
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`)
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the catalog's example expiry, and moments before it
    const AT: &str = "2026-11-13T13:20:00Z";

    fn at() -> i64 {
        epoch(AT).unwrap()
    }

    #[test]
    fn rfc3339_reads_as_epoch_seconds() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch(AT), Some(1_794_576_000));
        assert_eq!(epoch("2026-11-14T00:20:00+11:00"), Some(1_794_576_000));
        assert_eq!(epoch("2026-11-13T13:20:00.123Z"), Some(1_794_576_000));
        assert_eq!(epoch("2000-02-29T12:00:00-01:30"), Some(951_831_000));
        for bad in [
            "",
            "soon",
            "2026-11-13",
            "2026-11-13T13:20:00",
            "2026-13-13T13:20:00Z",
            "2026-11-13T13:20:00.Z",
            "2026-11-13T13:20:00+1100",
            "2026-11-13T13:20:00+ab:00",
            "2026-11-13T13:20:00Y",
            "2026-1x-13T13:20:00Z",
        ] {
            assert_eq!(epoch(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn each_band_reads_as_arch_drew_it() {
        let left = |secs: i64| countdown(Some(AT), at() - secs);
        assert_eq!(left(3600), Some(("cache 1h 0m".into(), Band::Warm)));
        assert_eq!(
            left(3600 + 25 * 60 + 59),
            Some(("cache 1h 25m".into(), Band::Warm))
        );
        assert_eq!(left(52 * 60 + 30), Some(("cache 52m".into(), Band::Warm)));
        assert_eq!(left(601), Some(("cache 10m".into(), Band::Warm)));
        assert_eq!(left(600), Some(("cache 10:00".into(), Band::Warm)));
        assert_eq!(left(4 * 60 + 12), Some(("cache 4:12".into(), Band::Warm)));
        assert_eq!(left(60), Some(("cache 1:00".into(), Band::Warm)));
        assert_eq!(left(59), Some(("cache 0:59".into(), Band::Soon)));
        assert_eq!(left(1), Some(("cache 0:01".into(), Band::Soon)));
        assert_eq!(left(0), Some(("cache cold".into(), Band::Cold)));
        assert_eq!(left(-90), Some(("cache cold".into(), Band::Cold)));
    }

    #[test]
    fn nothing_known_shows_nothing() {
        assert_eq!(countdown(None, 0), None);
        assert_eq!(countdown(Some("not a time"), 0), None);
        assert_eq!(context_used(42, None, 0), "42%"); // no stray ` · `
        assert_eq!(context_used(42, Some("garbage"), 0), "42%");
    }

    #[test]
    fn the_percentage_carries_the_countdown_in_its_colour() {
        assert_eq!(context_used(42, Some(AT), at() - 252), "42% · cache 4:12");
        assert_eq!(
            context_used(42, Some(AT), at() - 30),
            format!("42% · {AMBER}cache 0:30{GREEN}")
        );
        assert_eq!(
            context_used(42, Some(AT), at() + 5),
            format!("42% · {DIM}cache cold{GREEN}")
        );
    }

    /// one test, as the state is shared: a context-status keeps the last of
    /// each field, a frame with neither changes nothing, a prompt overrides both
    #[test]
    fn context_status_keeps_the_last_of_each_field_and_the_prompt_overrides() {
        assert_eq!(seen_text(at()), "");
        observe(None, Some(AT.into())); // no percentage yet: nothing to show
        assert_eq!(seen_text(at() - 252), "");
        observe(Some(37), None);
        assert_eq!(seen_text(at() - 252), "37% · cache 4:12");
        observe(Some(38), None);
        assert_eq!(seen_text(at() - 252), "38% · cache 4:12");
        observe(None, None);
        assert_eq!(seen_text(at() - 252), "38% · cache 4:12");
        set(40, None);
        assert_eq!(seen_text(at() - 252), "40%");
    }
}
