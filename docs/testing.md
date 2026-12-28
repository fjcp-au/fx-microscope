# Testing

The human, 2026-11-24: get the most tested inside the sandbox; only a test that can't run there with any reasonable effort runs outside the sandbox, and every run outside needs the human's approval.


## Where the tests run

- **Gate:** the shared global `release-gate`, configured by `.microspace/release-gate.toml` (`inside-profile` and `outside-profile`), which names two nextest profiles
- **`inside` (the plain `release-gate`):** every test binary but the two below, the unit tests of each crate included; it runs inside the sandbox, with no prompt
- **`outside` (`release-gate-unsandboxed`):** the `terminal` and `oneshot` test binaries of `crates/microscope/tests/`; the human approves each run
- **The partition:** `.config/nextest.toml` gives each profile a `default-filter`, `not (binary(terminal) | binary(oneshot))` and `binary(terminal) | binary(oneshot)`, and both inherit the `ci` profile's timeouts; the gate checks, after the build and before any test runs, that every test is in exactly one profile. To look by hand: `cargo nextest list --profile inside` and `--profile outside` together are `cargo nextest list --profile ci` (the `ci` profile has no filter)
- **Names:** the suites are "the inside suite" and "the outside suite"; this repo selects by test binary, so no test carries the `outside_` prefix, and a test added to `terminal` or `oneshot` is outside the sandbox by its binary


## Why a test runs outside the sandbox

- **`terminal`:** drives the real client on a pty (`openpty`), against the real core and a fake model; the sandbox allows no ptys, and the fake model needs a TCP port
- **`oneshot`:** runs `microscope -c TEXT` against the real core and a fake model; the core is configured with the model's `http://127.0.0.1:PORT` URL and has no Unix-socket endpoint, so the fake model has to bind a TCP port, which the sandbox refuses; the core also starts its toolbox, a nested sandbox

A new test goes in the outside suite only for one of those reasons (a pty, a TCP listener, a nested sandbox, a real terminal, launching an app); otherwise it belongs inside the sandbox, and its binary name must not be `terminal` or `oneshot`.


## What was moved inside the sandbox

- **`Env::offline()`** (in `microscope-testkit`): the same temporary HOME and XDG directories as `Env::new()`, with no fake model started; the model (`env.model`) starts on first use, so an `Env` that never touches it binds no port. The history tests in `src/input.rs` use it
- **The one-shot usage error** (`-c` with no text) is answered by microscope alone, so its test is in `tests/cli.rs`, an inside binary


## Running them

- **Daytime:** `release-gate`, quick mode, with a `filter` where it narrows the work; it runs the inside profile
- **Outside the sandbox:** `release-gate-unsandboxed`, only when the change touches what `terminal` or `oneshot` cover, and for arch's end-of-day full run (both profiles, one coverage floor)
- **Without the gate:** `cargo nextest run --profile inside` or `--profile outside`


## Running them on GitHub

- **`.github/workflows/ci.yml`:** started by hand (Actions tab, "Run workflow"); one macOS job runs `inside`, then `outside`, with each test's result shown as it ends
- **Siblings:** the job checks out fx-microprotocol and fx-microharness (full history, for the tags), and builds the harness with fx-microloop, fx-microproxy and fx-microtoolbox into `tmp/target`; `MICA_CORE_BIN` names the harness
- **Locally:** `.microspace/release-gate.toml` stays, for the gate above
