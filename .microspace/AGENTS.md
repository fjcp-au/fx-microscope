# Microspace-level instructions for AI agents

The part of the AI agent harness developed in this microspace is 'fx-microscope', the TUI for fx-microharness.

fx-microharness is ALSO the agent harness used to do work in this microspace.

Keep the two uses clear, because it is potentially confusing: this repo *is* one UI to the harness, and it is also *built with* the harness (the installed `fx-microharness` tool).


## Other checkouts the tests need

This repo sits in `fx-agents/`; the paths below are from its root (the testkit's `MICROPROTOCOL` and `MICROHARNESS`).

- fx-microprotocol at `../fx-microprotocol/`: its `docs/fixtures/` (the protocol's example streams and segments) and `docs/protocol-catalog.jsonl`
- fx-microharness at `../fx-microharness/`: its `docs/protocol-session.jsonl` (the recorded session, read at the newest harness tag whose protocol pin matches ours, not at the checkout's head, so the checkout needs its tags fetched: `git fetch --tags`; the tests also prefer its dev build of the core, in `tmp/target/debug/`, over `~/.cargo/bin`'s)


## Release gate modes

- **The gate is the shared global `release-gate` unsafe script**, configured by `.microspace/release-gate.toml` (and `install-binaries.toml` for the installer); there is no local copy
- **The tests are sorted into two nextest profiles** (`docs/testing.md`): `inside` runs inside the sandbox, with no prompt; `outside` is the `terminal` and `oneshot` binaries (a pty, a TCP port for the fake model, a nested sandbox), which must run outside the sandbox, with the human's y/N
- **Daytime releases run `release-gate` (sandboxed, no prompt) with `mode` `quick`** (the default): plain nextest of the inside profile on the packages changed since the last `v*` tag and their dependents, no coverage run
- **`release-gate-unsandboxed`** runs the outside profile; use it only when a change touches what `terminal` or `oneshot` cover, and for arch's end-of-day full run
- **`mode` `full`** (the whole suite under coverage, 95% line floor, both profiles through the twin) only when arch sends the end-of-day regression run; never run it in the daytime
- **A new test** goes in the outside suite only for a pty, a TCP listener, a nested sandbox, a real terminal or launching an app; otherwise it runs inside the sandbox, so keep its test binary's name off `terminal` and `oneshot`
- A `filter` (a nextest expression) narrows a quick run further


## Releasing

The generic `ship` and `get-latest` skills (fx-microskills) do the steps; these are this repo's facts.

- **Version source:** `[workspace.package] version` in `Cargo.toml`; every crate inherits it
- **Binaries to pack:** `microscope`, `mics` and `fx-microscope` (the `[[bin]]` names in `crates/microscope/Cargo.toml`), built with `cargo build --release --locked --offline -p microscope` from a clean `git archive` of the tag; the tarball is `fx-microscope-X.Y.Z-aarch64-apple-darwin.tar.gz`
- **Lint:** `cargo clippy --workspace --all-targets` (warnings are errors via `.cargo/config.toml`)
- **Gate:** `release-gate` as in "Release gate modes" above
- **Stray files:** `git status --ignored --short` must list nothing under `transfer/`
- **After a pull:** `get-latest` also pulls the checkouts under "Other checkouts the tests need" when fixture tests fail
- **The core is not this repo's:** installing or updating microscope never updates `fx-microharness`
- **Remind the human:** a running session keeps the old binary until it restarts

