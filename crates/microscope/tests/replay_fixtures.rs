//! Protocol 2's replay drawn from the protocol's own fixtures (fx-microprotocol's
//! docs/fixtures/): the example streams through `event_line` as the pump
//! feeds it, and the segment files replayed whole, as a session start would.

use std::path::Path;

use microprotocol::ui_events::GateRequest;
use microscope::output;
use microscope_testkit::{core_fixtures, serial};
use serde_json::{json, Value};

/// what a fixture stream draws: its outbound lines, gates left unanswered
/// (they would block on a terminal), on a fresh screen
fn drawn_stream(name: &str) -> String {
    let lines: Vec<String> = fixture(name)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a fixture line is JSON"))
        .filter(|line| line["dir"] == "out")
        .map(|line| line["wire"].to_string())
        .filter(|wire| serde_json::from_str::<GateRequest>(wire).is_err())
        .collect();
    drawn(&lines)
}

/// what a segment file draws when replayed whole: its entries as `history`,
/// the header line left out, then `history-done`
fn drawn_segment(name: &str) -> String {
    let lines: Vec<String> = fixture(name)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a segment line is JSON"))
        .filter(|line| line.get("format").is_none())
        .map(|entry| json!({"type": "history", "entry": entry}).to_string())
        .chain([json!({"type": "history-done", "omitted": 0}).to_string()])
        .collect();
    drawn(&lines)
}

fn drawn(lines: &[String]) -> String {
    let _g = serial();
    output::reset();
    let out = output::capture(|| {
        lines
            .iter()
            .for_each(|line| microscope::route::event_line(line))
    })
    .1;
    microscope::route::finish();
    out
}

fn fixture(name: &str) -> String {
    let path = core_fixtures().join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", Path::new(&path).display()))
}

/// each needle appears, in this order
fn assert_in_order(out: &str, needles: &[&str]) {
    let mut from = 0;
    for needle in needles {
        let Some(at) = out[from..].find(needle) else {
            panic!("{needle:?} not found after byte {from} in:\n{out}");
        };
        from += at + needle.len();
    }
}

#[test]
fn the_full_replay_draws_every_kind_in_order_with_the_past_ruled_off() {
    let out = drawn_stream("replay-stream.jsonl");
    assert_in_order(
        &out,
        &[
            "Resumed 19 entries",
            "Summary of the earlier conversation",
            "The human asked which tests cover the proxy.",
            "\x1b[92m>\x1b[0m Is that commit covered by it? Run the test.",
            "The proxy tests bind localhost, so this needs the host.",
            "\x1b[93m\x1b[1mRUN SHELL UNSANDBOXED:\x1b[22m cargo test -p mica-agent --test proxy\x1b[0m\n  \x1b[90mtimeout: 300",
            "\x1b[93m✓\x1b[0m Approved",
            "Covered: \x1b[23;38;5;180ma_reset_mid_stream_is_retried_once\x1b[3;38;5;75m passes",
            "[compacted: 41250 -> ~6120 tokens]",
            "Add a test for a reset during the TLS handshake.",
            "EDIT FILE:\x1b[22m crates/mica-agent/tests/proxy.rs",
            "new_string: // --- resets ---",
            "#[test]",
            "Yes, run the whole proxy suite, one thread.",
            "--test-threads 1\x1b[0m\n  \x1b[90mtimeout: 600",
            "All 200 pass, the new handshake test included.",
            "──────── Earlier in this conversation ────────",
        ],
    );
    assert!(!out.contains("earlier entr"), "nothing was omitted:\n{out}");
    // a successful result adds nothing to its row (FXMacroscope's way)
    assert!(
        !out.contains("test result: ok. 9 passed") && !out.contains("1 replacement"),
        "a result was drawn:\n{out}"
    );
}

#[test]
fn a_capped_replay_notes_the_entries_left_out_above_the_tail() {
    let out = drawn_stream("replay-stream-capped.jsonl");
    assert_in_order(
        &out,
        &[
            "\x1b[90m\x1b[3m14 earlier entries not shown\x1b[0m\n\n",
            "All 200 pass",
            "Earlier in this conversation",
        ],
    );
    assert!(
        !out.contains("Is that commit covered"),
        "an omitted entry was drawn:\n{out}"
    );
}

#[test]
fn a_switch_draws_a_divider_naming_the_conversation_and_marking_a_new_one() {
    let out = drawn_stream("divider.jsonl");
    assert_in_order(
        &out,
        &[
            "──────── Conversation tabs ────────",
            "──────── Conversation 093512 (new) ────────",
        ],
    );
    assert!(
        !out.contains("tabs (new)"),
        "a resumed conversation is not new:\n{out}"
    );
}

#[test]
fn a_short_segment_replays_its_shared_shell_run_notice_and_approval() {
    let out = drawn_segment("segment-short.jsonl");
    assert_in_order(&out, &["$$git log --oneline -1", "✓\x1b[0m Approved"]);
    assert!(!out.contains("retract"), "a retract draws nothing:\n{out}");
}

#[test]
fn a_segment_after_compaction_opens_with_its_summary() {
    let out = drawn_segment("segment-after-compaction.jsonl");
    assert!(
        out.starts_with("\x1b[92mSummary of the earlier conversation\x1b[0m\n"),
        "{out}"
    );
}

#[test]
fn the_fixture_cores_hello_is_spoken_here() {
    let hello = fixture("replay-stream.jsonl")
        .lines()
        .next()
        .map(|line| serde_json::from_str::<Value>(line).expect("JSON")["wire"].to_string());
    assert!(microscope::child_utils::speaks_our_protocol(
        &hello.expect("a first line")
    ));
}

/// control, escape and invisible characters, ending in the text the cleaning
/// must never let through (`PWNED` is inside an OSC a terminal would read)
const HOSTILE: &str = "\x1b]0;PWNED\x07\x1b[2J\u{9b}\u{202e}\u{200b}\u{e0041}\x1bc";

/// how many string values `value` holds, at any depth
fn string_leaves(value: &Value) -> usize {
    match value {
        Value::String(_) => 1,
        Value::Array(items) => items.iter().map(string_leaves).sum(),
        Value::Object(map) => map.values().map(string_leaves).sum(),
        _ => 0,
    }
}

/// `value` with `HOSTILE` added to its `target`th string (counted from 0 by `seen`)
fn hostile_at(value: &Value, seen: &mut usize, target: usize) -> Value {
    match value {
        Value::String(text) => {
            let hit = *seen == target;
            *seen += 1;
            if hit {
                Value::String(format!("{text}{HOSTILE}"))
            } else {
                value.clone()
            }
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| hostile_at(v, seen, target)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, v)| (key.clone(), hostile_at(v, seen, target)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// every outbound line of the protocol's catalog and recorded session, with
/// `HOSTILE` in each of its string fields in turn (a field that is not free
/// text, an enum's name or a type, no longer decodes and is skipped), drawn
/// live and replayed: no escape sequence, control character or invisible
/// character of the model's reaches the screen
#[test]
fn no_event_string_draws_a_control_or_invisible_character() {
    use microprotocol::ui_events::Event;
    let catalog = microscope_testkit::protocol_catalog();
    let catalog_lines = std::fs::read_to_string(&catalog)
        .unwrap_or_else(|e| panic!("{}: {e}", catalog.display()))
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a fixture line is JSON"))
        .collect::<Vec<_>>();
    // the session at the harness tag that goes with our protocol pin
    let session_lines =
        microscope_testkit::protocol_session_lines(&microscope_testkit::pinned_protocol_tag())
            .into_iter()
            .map(|(_, line)| line);
    let wires: Vec<Value> = catalog_lines
        .into_iter()
        .chain(session_lines)
        .filter(|line| line["dir"] == "out")
        .map(|line| line["wire"].clone())
        .filter(|wire| serde_json::from_value::<GateRequest>(wire.clone()).is_err())
        .collect();
    let mut checked = 0;
    let mut leaks = Vec::new();
    for wire in &wires {
        for target in 0..string_leaves(wire) {
            let hostile = hostile_at(wire, &mut 0, target);
            let Ok(event) = serde_json::from_value::<Event>(hostile.clone()) else {
                continue;
            };
            let kept = serde_json::to_string(&event).is_ok_and(|json| json.contains("PWNED"));
            if matches!(event, Event::Unknown) || !kept {
                continue;
            }
            let out = drawn(&[hostile.to_string()]);
            for bad in [
                "PWNED",
                "\x1b[2J",
                "\x1bc",
                "\x07",
                "\u{9b}",
                "\u{202e}",
                "\u{200b}",
                "\u{e0041}",
            ] {
                if out.contains(bad) {
                    leaks.push(format!("{bad:?} drawn from {hostile}: {out:?}"));
                    break;
                }
            }
            checked += 1;
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    assert!(checked > 100, "only {checked} fields were checked");
}
