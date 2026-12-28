# fx-microscope: technical design

How microscope (MICS) is built, as of 1.22.0. What it does for the human is in [functional-design.md](functional-design.md); the wire it speaks is in [protocol.md](protocol.md), and the tests' split is in [testing.md](testing.md).


## Shape

- **A Rust workspace of two crates:** `crates/microscope` (the library and the binary, built as `microscope`, `mics` and `fx-microscope` from one `main.rs`) and `crates/microscope-testkit` (test-only fixtures, never published)
- **Two processes per session:** microscope is the parent and owns the terminal; the core (`fx-microharness`, spawned bare, with the user's argv and no mode flags) is the child and speaks only the JSONL protocol on its stdin and stdout; its stderr goes straight to the terminal
- **A switch of agent is an end and a start:** in a drawing session (not `-c`) microscope sets `MICA_SWITCH_REQUESTED=1` for the core
  - the core then ends its record, sends `switch-requested` with the target's stamp as its last line, and exits
  - `host::launch` waits for the exit, then spawns the core again with the launch's arguments, less the positional `NAME` (or `-`) and the agent-picking flags (`--name`, `--pin-provider`, `--pin-model`, `--tier`, `--starter`, `--role`, `--cwd`, `--home`, `--scratch`), plus the stamp as the `NAME` (`child_utils::argv_for_switch`)
  - the carried arguments keep `-p`/`--provider`, `-m`/`--model` and `--provider-url` with their values, and drop `--file` and `--view` with the agent flags
  - after `--` only the `--` stays, then the stamp
  - microscope draws a divider naming the new agent (`Conversation <stamp>`) before the new core's lines, since a core's start sends none
  - a core that exits with a failure after asking is not followed
  - one-shot mode sets no variable, so the core re-executes itself there
  - a `harness` line is not sent instead: it means a macro harness to the core
- **The wire is the only way in:** the crate depends on nothing of the agent's but the protocol crates, so it can't reach the core's state, config or records


## The dependency cut

- **`microprotocol`** (the wire's types: `ui_events::{Event, GateRequest, GateReply}`, the record's `entry::Entry`) and **`microprotocol-util`** (`locations`, `pyfmt`, `spawn`, `workdir`, `datacheck`), both from the fx-microprotocol repository, both pinned to the same release tag (now `v6.10.0`)
- **A tag, not a path:** a release builds from the tag's archive alone, where the sibling checkouts don't exist
- **The pin moves on purpose:** a new protocol release never breaks this build; moving the pin is its own scheduled change, and `the_pin_is_a_tag_and_the_lock_agrees` checks the tags and `Cargo.lock`
- **Additive evolution only:** new message types and optional fields are cheap; an unknown event type is skipped, and changing an existing field's meaning is forbidden
- **Other dependencies:** `libc` (signals, the terminal's echo), `rustyline` (line editing), `serde_json`


## The flow of a line

```text
core stdout --> host::pump --+-- gate request --> route::gate_line --> ask / shell --> reply --> core stdin
                             |
                             +-- event -------> route::event_line --> replay / limits / render --> output --> terminal
```

- **One thread, one line at a time:** the protocol's rule (the core sends nothing new until a gate is answered) is what makes a single-threaded pump correct; no line is buffered ahead of a gate
- **The first line is checked:** `child_utils::speaks_our_protocol` requires a `hello` naming protocol 2; anything else ends the session with the mismatch
- **A known gate that doesn't decode** ends the session with a skew error (`route::is_undecodable_gate`) rather than leaving both sides waiting
- **The child's exit is the session's:** when the pipe closes, the launcher waits on the child and exits with its code
- **^C:** the parent forwards a directed SIGINT to the child (`install_sigint_forwarding`); a terminal ^C reaches both, and the core's abort flag takes it once


## Modules

| Module        | Role                                                                                                                                                 |
| ------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `main`        | the argv: microscope's own flags, `--check-data`, `-c`, else the session                                                                             |
| `host`        | the session launcher and its pump                                                                                                                    |
| `oneshot`     | `-c TEXT`: the same pump for one turn, drawn to stderr; the turn's outcome, read from the events, is the exit code                                   |
| `logging`     | the plain log: `--log-level`, `[microscope] log-level` from the config files, `microprotocol_log::init`; stderr stays the screen's                   |
| `child_utils` | find the core, spawn it on pipes, forward SIGINT, check the hello                                                                                    |
| `route`       | each line to its handler; the `hello`'s settings applied; `>>` blocks gathered; gate endings mapped to replies                                       |
| `settings`    | the UI settings the `hello.ui` field carries (prompt and tab-title templates, alert sound, microspace, history file, completions, arguments), set on each hello |
| `ask`         | the human gates' terminal side: the prompt, the approval and its choices, the ask-human block; each returns the raw answer                           |
| `input`       | line input through rustyline, and the history file                                                                                                   |
| `shell`       | the human's `$`/`$$` escapes, run by an interactive zsh in the conversation's working directory                                                      |
| `replay`      | the record's replay at session start and after a switch: entries held until `history-done`, then drawn                                               |
| `render`      | the drawing of every event; the one logic module that prints                                                                                         |
| `markdown`    | the answers' subset of markdown, a hand-written line scanner                                                                                         |
| `align`       | markdown tables aligned on their visible width                                                                                                       |
| `live`        | the running call's output tail, an overlay redrawn in place                                                                                          |
| `limits`      | usage windows, extra usage and limit notices: kept newest-first by source, drawn under the stats line                                                |
| `cache`       | the prompt cache's countdown on the prompt line                                                                                                      |
| `output`      | the one print sink and the separator state machine; the tab title and notifications                                                                  |
| `osc`         | the OSC writers for the title and notifications (a config-free leaf, using only `clean`)                                               |
| `clean`       | cleaning model-sourced text before it is drawn (a leaf, knowing nothing of the terminal)                                                             |
| `style`       | every colour and glyph, in FXMacroscope's meanings                                                                                                   |
| `data`        | the `--check-data` answer, through the shared `datacheck`                                                                                            |


## Drawing

- **One sink:** every print goes through `output::emit`, so the separator state machine (`Clean`, `Due`, `Partial`) can keep exactly one blank line between neighbours whatever order they come in
- **Colours in one place:** `style.rs` holds every escape; `render` and `replay` take their colours from it, and their unit tests pin the drawn forms
- **A styled span never resets:** inside an answer each style puts the answer colour back, so a span can't end the block's colour early
- **Terminal or not:** escapes (OSC 8 links, the title, notifications, the live tail) go out only to a live terminal (`output::terminal_out`); piped, captured and `-c` output is plain text
- **The live tail is an overlay:** `live` draws it at the bottom, one row per line, clipped to the width; anything else about to draw calls `live::settle` first, which erases it by moving up its rows and clearing to the end of the screen, and the call's next output draws it again
- **Replay reuses the live drawing:** each entry is drawn by `render` as its live event would be; `render::replayed` draws what only a replay has (decisions, `$` runs, the compaction heading)


## Cleaning

- **`clean.rs` is a leaf:** it uses no other module and no config, and returns `Cleaned { text, marks }`, the marks being the positions of shown markers, so the caller styles them
- **`block` and `line`:** a block keeps `\n` and `\t`; a line turns them, and U+2028 and U+2029, into a space
- **`Mode::Show` and `Mode::Drop`:** Show turns an invisible character into `[U+XXXX]`; Drop removes it but keeps the joiners (U+200C, U+200D)
- **Escape sequences go whole:** CSI, OSC and `ESC x`; an unfinished CSI or OSC drops only its introducer
- **The callers:** `render` (`shown_block`, `shown_line`, `dropped_line`, with markers in reverse video on a live terminal, ended by reverse off so the row's colour carries on), `live::clip` (a marker counts its own columns and is never cut), `osc::clean` (Drop, for the title and notifications), `ask` (the prompt's names and a gate's choice labels, with plain markers for the line editor)
- **The design:** fx-agents-arch's `docs/2026-11-28-mics-strip-controls-design.md`


## The gates

- **Answers are raw:** `ask` returns what the human typed; the verdict and the five-minute pass are the core's
- **`>>` blocks:** `route` reads the block's lines on `>>` prompts, with bracketed paste off and the terminal's echo off between reads, so a paste is drawn once; lines that arrive in one read are counted one by one, so an `EOF` among them ends the block
- **EOF is fail-closed:** a gate read that ends (^D, a closed stdin, `-c` from a pipe) maps to the core's own safe answer: an approval declines, anything else ends the turn
- **`$`/`$$`:** `zsh +m -ic LINE` (interactive, so `~/.zshrc`'s aliases work; job control off, so the terminal comes back), in the foreground with the terminal's stdin, in the gate's `cwd`; the shell reports where it finished, so a `cd` moves the conversation


## Testing

- **Unit tests** sit beside each module; `ask::seam` (test-only) scripts the readline answers and records the side signals (title, notify, beep)
- **The protocol's own files:** `tests/protocol_fixtures.rs` decodes every line of fx-microprotocol's catalog (read at the pinned tag) and fx-microharness's recorded session through the pinned types; `tests/replay_fixtures.rs` draws the protocol's fixtures, and feeds hostile text into every string of every event to check that nothing unclean reaches the screen
- **The other checkouts:** the tests need fx-microprotocol at `../fx-microprotocol/` and fx-microharness at `../fx-microharness/` (or `MICA_FIXTURES_DIR`, `MICA_CORE_BIN`)
- **`microscope-testkit`:** a throwaway HOME and microspace (`Env`, with `Env::offline()` for no model), a scripted fake model speaking both streaming APIs, a pty driver, and the core binary seam
- **Inside and outside the sandbox:** the `terminal` and `oneshot` binaries need a pty, a TCP port and a nested sandbox, so they run outside it; everything else runs inside ([testing.md](testing.md))


## Build and release

- **Build output** goes to `tmp/target/`, and `xcrun`'s cache to `tmp/xcrun_db` (`.cargo/config.toml`), both writable in the sandbox
- **The gate** is the shared `release-gate`, configured by `.microspace/release-gate.toml`; daytime releases run its quick mode on the inside profile
- **Releases** are tagged `v*` and published as GitHub release files, installed with the suite's `install-release`
