//! The protocol's wire-line fixtures, read from their owners: fx-microprotocol's
//! catalog and fx-microharness's recorded session, the session at the
//! harness tag whose protocol pin matches ours (not at that checkout's head).
//! Every line must decode
//! through the microprotocol types this crate pins, its hellos naming our
//! protocol.

use std::path::Path;

use microprotocol::ui_events::{Event, GateReply, GateRequest, Request};
use microscope_testkit::{
    checkout, harness_pin_at, pinned_protocol_tag, protocol_catalog, protocol_session_lines,
    session_tag_for, version_of, MICROHARNESS, MICROPROTOCOL,
};
use serde_json::Value;

/// the catalog's lines at the protocol release this crate pins (the tag in
/// Cargo.toml, not the checkout's moving head, so a newer protocol's events
/// never fail this gate) (`git show` of the tag's file in the
/// fx-microprotocol checkout, read-only); `MICA_FIXTURES_DIR`'s catalog, when
/// set, is read as it is
fn pinned_catalog_lines() -> Vec<(String, Value)> {
    if std::env::var_os("MICA_FIXTURES_DIR").is_some() {
        return lines_of(&protocol_catalog());
    }
    let pinned = pinned_protocol_tag();
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(checkout(MICROPROTOCOL))
        .arg("show")
        .arg(format!("{pinned}:docs/protocol-catalog.jsonl"))
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "no {pinned} catalog in the fx-microprotocol checkout: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("the catalog is UTF-8")
        .lines()
        .enumerate()
        .map(|(n, line)| {
            let at = format!("protocol-catalog.jsonl@{pinned}:{}", n + 1);
            let value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{at}: {e}"));
            (at, value)
        })
        .collect()
}

/// every line of the pinned catalog and the recorded session, each with its
/// file and line number
fn lines() -> Vec<(String, Value)> {
    let mut all = pinned_catalog_lines();
    all.extend(protocol_session_lines(&pinned_protocol_tag()));
    all
}

/// the session the tests read is the file at the harness tag that matches our
/// pin, not the checkout's head (which may pin a newer protocol)
#[test]
fn the_session_is_read_at_the_matching_harness_tag() {
    if std::env::var_os("MICA_FIXTURES_DIR").is_some() {
        return;
    }
    let pinned = pinned_protocol_tag();
    let tag = session_tag_for(&pinned);
    let theirs = harness_pin_at(&tag).expect("the chosen harness tag pins a protocol tag");
    let (ours, theirs) = (version_of(&pinned).unwrap(), version_of(&theirs).unwrap());
    assert_eq!(theirs.0, ours.0, "{tag} pins another major than {pinned}");
    assert!(theirs <= ours, "{tag} pins a protocol newer than {pinned}");
    let at = protocol_session_lines(&pinned)[0].0.clone();
    assert!(
        at.starts_with(&format!("protocol-session.jsonl@{tag}:")),
        "read at {at}"
    );
}

fn lines_of(path: &Path) -> Vec<(String, Value)> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    text.lines()
        .enumerate()
        .map(|(n, line)| {
            let at = format!("{name}:{}", n + 1);
            let value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{at}: {e}"));
            (at, value)
        })
        .collect()
}

/// the layout the testkit assumes is the one on disk: a moved repository
/// fails here, by name, instead of a fallback quietly standing in for it
#[test]
fn the_other_checkouts_are_where_the_layout_puts_them() {
    for (repo, from_root) in [
        ("fx-microprotocol", MICROPROTOCOL),
        ("fx-microharness", MICROHARNESS),
    ] {
        let dir = checkout(from_root);
        assert!(
            dir.join("Cargo.toml").is_file(),
            "no {repo} checkout at {}",
            dir.display()
        );
    }
}

#[test]
fn both_owners_files_hold_their_cases() {
    for (path, case) in [(protocol_catalog(), "catalog")] {
        let lines = lines_of(&path);
        assert!(!lines.is_empty(), "{} is empty", path.display());
        for (at, fixture) in lines {
            assert_eq!(fixture["case"], case, "{at}");
        }
    }
    let session = protocol_session_lines(&pinned_protocol_tag());
    assert!(!session.is_empty(), "the session is empty");
    for (at, fixture) in session {
        assert_eq!(fixture["case"], "session", "{at}");
    }
}

#[test]
fn every_line_decodes_through_the_pinned_types() {
    for (at, fixture) in lines() {
        let wire = &fixture["wire"];
        let decoded = match fixture["dir"].as_str() {
            Some("out") => {
                serde_json::from_value::<GateRequest>(wire.clone()).is_ok()
                    || serde_json::from_value::<Event>(wire.clone())
                        .is_ok_and(|event| !matches!(event, Event::Unknown))
            }
            Some("in") => {
                wire == "interrupt"
                    || wire["type"] == "interrupt"
                    || serde_json::from_value::<GateReply>(wire.clone()).is_ok()
                    || serde_json::from_value::<Request>(wire.clone()).is_ok()
            }
            other => panic!("{at}: dir is out or in: {other:?}"),
        };
        assert!(decoded, "{at} does not decode: {wire}");
    }
}

/// the pin is a release tag, not a path, and the lock agrees with it: a client
/// may lag the protocol (a new release of it never fails this gate), but a
/// release must build from the tag's archive alone, on what the lock names
#[test]
fn the_pin_is_a_tag_and_the_lock_agrees() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest =
        std::fs::read_to_string(crate_dir.join("Cargo.toml")).expect("this crate's manifest");
    let dependencies: Vec<&str> = manifest
        .lines()
        .filter(|line| line.starts_with("microprotocol"))
        .collect();
    assert!(!dependencies.is_empty(), "a microprotocol dependency");
    let lock = std::fs::read_to_string(crate_dir.join("../../Cargo.lock"))
        .expect("the workspace lock file");
    let sources: Vec<&str> = lock
        .lines()
        .filter(|line| line.starts_with("source") && line.contains("fx-microprotocol"))
        .collect();
    assert!(!sources.is_empty(), "microprotocol's source in the lock");
    // every crate of the repo pins one and the same tag: two tags in one graph don't unify types
    let tags: Vec<&str> = dependencies
        .iter()
        .map(|dependency| {
            assert!(
                !dependency.contains("path"),
                "a microprotocol crate is pinned by a path, not a tag: {dependency}"
            );
            dependency
                .split("tag")
                .nth(1)
                .and_then(|rest| rest.split('"').nth(1))
                .unwrap_or_else(|| {
                    panic!("a microprotocol crate is not pinned by a tag: {dependency}")
                })
        })
        .collect();
    let tag = tags[0];
    assert!(
        tags.iter().all(|t| *t == tag),
        "the microprotocol crates are pinned to different tags: {tags:?}"
    );
    for source in sources {
        assert!(source.contains(&format!("?tag={tag}#")), "Cargo.lock does not follow the pinned tag {tag} (run `cargo update -p microprotocol`): {source}");
    }
}

#[test]
fn every_hello_speaks_our_protocol() {
    let hellos: Vec<(String, Value)> = lines()
        .into_iter()
        .filter(|(_, fixture)| fixture["wire"]["type"] == "hello")
        .collect();
    assert!(!hellos.is_empty(), "the fixtures show a hello");
    for (at, fixture) in hellos {
        assert!(
            microscope::child_utils::speaks_our_protocol(&fixture["wire"].to_string()),
            "{at}: {}",
            fixture["wire"]
        );
    }
}
