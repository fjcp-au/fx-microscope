# fx-microscope (MICS)

<img src="docs/images/logo.svg" alt="microscope logo" width="128">

The terminal UI for the MICA agent core: one agent's session, drawn
from the core's JSONL protocol ([docs/protocol.md](docs/protocol.md), version 2).

Designs: [functional](docs/functional-design.md) (what it does) and [technical](docs/technical-design.md) (how it's built).

The core replays the conversation record at session start; microscope draws it as the live session drew it: the human's lines, answers, tool rows (with a note under any that failed), `$`/`$$` runs, approvals, notices and the compaction summary, under a note of the entries left out and above an `Earlier in this conversation` rule. A mid-session switch draws a divider naming the conversation. The drawing is tested against the protocol's own fixtures (`../fx-microprotocol/docs/fixtures/`, or `MICA_FIXTURES_DIR`), and every wire line of the protocol's catalog at the pinned tag (`../fx-microprotocol/docs/protocol-catalog.jsonl`) and the core's recorded session (`../fx-microharness/docs/protocol-session.jsonl`) must decode through the pinned types, so the tests need both repositories checked out where fx-agents/ puts them (this one is in `fx-agents/` too).

The `microscope` binary is the launcher: it resolves the core binary
(`fx-microharness` beside this executable, or `MICROSCOPE_CORE`), spawns it
bare with the user's argv, and pumps the JSONL wire between the child and
the terminal until the session ends, exiting with the core's code. With
`-c TEXT` it runs one turn instead: same spawn, `TEXT` goes in as the
first line, and the process exits with the turn's outcome --- no terminal
is drawn, the answer lands on stderr. A nameless `-c` means a fresh
conversation (`-`): a bare core launch resumes the most recently active
conversation, and one turn asked from a shell should not land in it. `-V`/`--version` and `-h`/`--help` are
microscope's own (`--version` prints microscope's release, then the protocol crate's release and the wire it speaks, the UI protocol: `microscope 1.19.0 (microprotocol 6.10.0, UI protocol 2)`); every other argument rides to the core. A gate request from the core that this build cannot decode (a protocol skew) ends the session with an error naming the skew, instead of leaving both sides waiting.

Each conversation has a working directory inside the microspace (fx-microprotocol's `docs/working-directory.md`). The prompt and tab-title templates' `{CONVO-CWD}` shows it (`$/`, `$/docs/`), and the human's `$`/`$$` lines run in it and report where they finished, so a `$ cd docs` moves the conversation ([docs/protocol.md](docs/protocol.md), `cwd-changed` and the `shell` gate).

A tab-title token not known yet (the core's version, the provider, the conversation, before the core says) shows as `…` until it is, so the title keeps its shape.

A line opening with `>>` starts a multi-line block, read here line by line on `>>` prompts and submitted as one `line` when a line reads `EOF` (or at ⌃D). A paste into the block arrives as the lines it holds, each drawn once on its own `>>` row: the block's reads turn bracketed paste off (one paste as one editor buffer is repainted from the window's top row once it's taller than the window, so drawn twice), and the terminal's echo is off between them (a pasted line arriving between two reads would otherwise be echoed, then drawn again). Lines that arrive in one read anyway, such as a whole block pasted at the main prompt, count one by one, so an `EOF` among them ends the block.


## ^D

^D means "end of input here", as in a shell: it never quits anywhere but the main prompt's empty line, and never loses a draft.

| Where             | Empty line                                                  | Text on the line                   |
| ----------------- | ----------------------------------------------------------- | ---------------------------------- |
| Main prompt       | quits (`Bye`), as a shell does                              | deletes forward (the editor's own) |
| `>>` block        | ends the block, as `EOF` does                               | ends the line, then the block      |
| Approval prompt   | denies (`n`, the safe answer)                               | deletes forward                    |
| Ask-human answer  | ends the answer (empty if nothing was typed)                | ends the line, then the answer     |
| A `$`/`$$` run    | the program's (the run has the terminal)                    | the program's                      |
| While a turn runs | waits, with the other typed-ahead keys, for the next prompt | (as typed ahead)                   |

- ^C stays the interrupt everywhere
- An approval with no terminal to ask on still declines without asking (`approval-declined`)


## Pause

- **`/pause` at the main prompt** sends the core a `pause` reply: it goes away as a blank Enter past its threshold would (the tab title shows 🌙, asleep), and files nothing into the conversation
- **Only when the core offers it:** its `hello` must name the `pause` feature; with a core that doesn't, `/pause` is an ordinary line, sent as typed


## Usage limits

With a Claude subscription, a quiet grey line under each turn's stats line shows how much of each usage window is used, and when it resets, in this Mac's time zone: `5-hour 24% · resets 00:10 MEL · Weekly 17% · resets Fri 13:00 MEL`; the labels and time forms are FXMacroscope's.

- **Reset times:** 24-hour `HH:MM` and the zone's tag (the first three letters of its city, `MEL`); the weekday too when not today, and the date as well (`Fri 21 Nov 13:00 MEL`) when six days or more away
- **A window that has reset since the figures:** `reset since 00:10 MEL`, with no share and no colour (its figures are old)
- **Window names:** `five_hour` is `5-hour`, `seven_day` `Weekly`, `seven_day_opus` `Weekly Opus`, `seven_day_sonnet` `Weekly Sonnet`; a name microscope doesn't know shows with spaces for its underscores
- **Colours:** a window turns yellow at 80% used, or when the provider warns (`allowed_warning`); red when `rejected`
- **Overage:** shown (`Overage in use`) only while it is in use
- **The newest figures win:** the limits are account-wide, so microscope keeps the newest by when they were observed
- **No figures, a placeholder:** before any figures arrive, or the line stays, dimmed (grey italic): `No usage figures yet`, or `No usage figures from this provider` when the core says the provider reports none (an API key)
- **No windows:** the limiting window (`Limit` when it isn't named) and its reset show alone

It comes from the `usage-limits` event (`docs/protocol.md`).

**Extra usage:** the `usage-spend` event adds one more grey line under it while there is something to say: `Extra usage US$5.41 of US$100.00 · balance US$3.00`.

- **Only what is known:** a figure the endpoint didn't give is left out (a balance is never shown as zero); a cap of unknown amount reads `(capped)`; extra usage that is off shows nothing
- **Cap reached:** `cap reached` in red
- **Stale:** when the last fetch failed, the earlier figures stay, marked `stale, as of 06:53 MEL`
- **The newest wins:** per source, by when the figures were fetched

**Limited:** the `limit` event says a usage limit has stopped the agent. Each change draws one notice, red while the limit holds: `Limited · 5-hour · until 18:20 MEL` for a window (its name when the provider gave one), `Limited · out of credit`, `Limited · spending cap reached`; `top up to lift it sooner` when topping up would lift it, and the provider's own words last. A repeat of the same limit draws nothing, and the bare event draws `Limit lifted`.


## The cache countdown

The prompt line shows how long the prompt cache stays warm, right after the context percentage, so you can tell whether replying now is cheap: `42% · cache 4:12`.

- **Bands:** `cache 1h 0m` from an hour, `cache 52m` from eleven minutes, minutes and seconds up to `cache 10:00` (`cache 4:12`), amber under a minute, and `cache cold`, dimmed, once it has passed
- **Nothing known, nothing shown:** with no expiry (a provider with no cache lifetime) the percentage stands alone
- **Where:** it rides the prompt template's `{CONTEXT-USED}` token, so every template that shows the percentage shows it; a token of its own would need the harness to know the token too
- **As of the prompt's drawing:** the line editor owns the prompt once it is drawn, so the countdown doesn't tick while you type; each new prompt shows it afresh

It comes from the `prompt` gate's `cache_expires_at` (`docs/protocol.md`).

**Mid-turn:** a `context-status` event (fx-microprotocol 1.103.0) moves the percentage and the expiry during a turn. microscope keeps the last value of each field, and the tab-title template's `{CONTEXT-USED}` token shows them (`42% · cache 4:12`, as of the repaint; `…` until a percentage is known); a repaint that changes nothing is skipped. The prompt line is drawn only at a turn's end, so the next `prompt` frame simply overrides both.


## A running command's output

While a `run-shell` call or a curated script runs, the newest lines of its output show just under its tool row, redrawn in place as they come: stdout grey, stderr muted rose, a progress bar's `\r` redrawing its line.

- **Bounded:** at most 20 lines, fewer on a short window, each clipped to one row; output the core skipped to keep up shows as `… 20.0 KiB skipped`
- **Gone at the result:** the tail is erased when the call ends, and the row's usual result view follows, so the scrollback is as before
- **Out of the way:** anything else that draws erases the tail first, and the call's next output draws it again below
- **Joining mid-call:** after a replay, the running call's last output shows the same way
- **Terminal only:** nothing shows when stdout isn't a terminal, or under `-c`

It comes from the `tool-output` event (`docs/protocol.md`).


## Looking like FXMacroscope

microscope draws the session in FXMacroscope's (macs's) words, order, glyphs and colour meanings, where a terminal can. The colours and glyphs live in one place, `crates/microscope/src/style.rs`; `render.rs` and `replay.rs` use them, and their tests pin the drawn forms.

- **Answers and questions:** drawn as a pragmatic subset of markdown (`markdown.rs`, a small hand-written scanner, line by line, outside fenced code): `[text](url)` becomes `text (url)`, with the text an OSC 8 link on a live terminal (one without OSC 8 shows `text (url)`; piped, captured or `-c` stderr output carries no escape link, only the plain `text (url)`); a bare `http(s)://` URL is an OSC 8 link of itself on a live terminal (and as written elsewhere), GFM's trailing punctuation left out; the text is cleaned first (see **What is cleaned** below), so model text can't set the terminal's title, forge a link or reorder what is read; `**bold**` is bold; `` `code` `` is in the code colour, its backticks dropped; a `# heading` line is bold, its hashes dropped. Each style puts the answer colour back, never a reset. Everything else (lists, quotes, fences) is shown as written, and tables are aligned on their visible width. A question gate's request (`ask-human`) is drawn the same way above its banner; tool rows, notices and the human's own lines are plain
- **Tool rows:** `NAME: headline`, the name bold, the arguments' other lines grey below; plain calls in the text colour, stop (unsandboxed, gated) yellow, warn (an ungated unsandboxed runner) green; the unsandboxed shell says `RUN SHELL UNSANDBOXED`
- **Tool results:** a success adds nothing; a failure adds a red `failed: ` and its first line under the row
- **A running call's output:** a live tail under the row, shown only while the call runs (macs: while the row is expanded; every row here shows its whole call, so counts as expanded)
- **Notices:** warnings and errors red; everything else in its voice; a session proxy's `net:` report (allowed, denied, proxy failure, count) is a quiet grey line, red for a denial or a proxy failure; the path in an `Opened a viewer: …` or `Opened an editor: …` notice is a clickable OSC 8 `file://` link on a terminal (the text is unchanged, and a terminal without OSC 8 shows it plain; piped or captured output carries no escape)
- **What is cleaned:** text the model or a command wrote is cleaned before it is drawn (`clean.rs`, a leaf; the wire and the cores don't change), so it can't move the cursor, set the title, forge a link or hide what a human reads before approving:
  - **Always dropped:** control characters (C0, DEL, C1) and whole escape sequences (CSI, OSC, `ESC x`); an unfinished CSI or OSC drops only its introducer and keeps the text after it. Newlines and tabs stay in a block of lines; a one-line place (the live tail, the prompt, the title, a desktop notification, progress) turns them, and U+2028 and U+2029, into a space
  - **Invisible characters:** the bidi overrides and isolates, the zero-width and format characters and the tag characters (U+00AD, U+061C, U+180E, U+200B to U+200F, U+202A to U+202E, U+2060 to U+2064, U+2066 to U+2069, U+FEFF, U+FFF9 to U+FFFB, U+E0000 to U+E007F) are **shown** as `[U+XXXX]` where a human reads a command or a reason: tool rows (name and arguments), a failure's note, a declined approval, `show`'s full call and a gate's reason, notices, a replayed harness line, note or `$` run output, a divider's label, the live tail (the marker counts its own columns and is never cut in two) and the prompt's names and a gate's choice labels (plain there, as the line editor's); on a live terminal the marker is in reverse video, and reverse off leaves the row's colour going on after it
  - **Invisible characters dropped:** in answers, questions and compactions, in progress lines, and in the title and desktop notifications, except the joiners (U+200C, U+200D) that emoji and some scripts need
  - **A notice's file link:** the `Opened a viewer: …` link is built only when the text needed no cleaning; a path that did is drawn cleaned, with no link
  - **Left as they are:** the human's own lines (the replayed `> ` echo), a live `$$` run's output (the human's own shell, raw) and the stats line
- **The approval prompt:** `Approve? [y]es / [n]o / [5] minutes / [s]how`, as macs's buttons say; `y`, `n`, `5` and `s` (or the whole word) answer, and a bare Enter is no
- **An approval with choices** (the cold-resume gate): its reason, then `Choose: [1] Send (default) / [2] Compact first / [3] Clear context / [4] Cancel / [n]o`; a number, an id or a label answers with the id, Enter or `y` takes the default, `n` declines, `show` repeats the reason, and a `: comment` after any of them rides the answer
- **Decisions** (replayed): `✓ Approved`, `✓ Approved for 5 minutes` (glyph yellow) or `✗ Denied` (glyph red), then any comment
- **The turn's stats line,** grey, above the next prompt: `2 requests · 12k in (80 cached) · 789 out · 42 tok/s · first token 0.4 s · 2026-11-09 17:15:42+11:00` (each part only when known; the time is this Mac's, with its offset)
- **Dividers,** grey rules: `Conversation tabs` (` (new)` when fresh), `Earlier in this conversation` under a replay; `N earlier entries not shown` grey italic; a compaction's `Summary of the earlier conversation` heading
- **Exit codes:** a failing `$` run's `exit code N`, red
- **Questions:** `MICA asks`, in the asking colour, above the reply's lines

Kept as microscope's own, where macs's way needs a window or the terminal's reads better: the green harness voice (macs: grey), the blue italic answers (macs: cards), the `> ` prompt echo of the human's lines and runs, the thinking dots (macs: a spinner), the emoji tab titles (macs: coloured status words), the stats line on the left (macs: right-aligned), every argument shown (macs: a row expands), and no result shown for a success in a replay (macs: on expanding the row).


## Data

microscope keeps no data of its own: no config, state, conversations, mail or caches. Everything it shows comes over the wire from the core, which owns the data, so there is no migration code, and nothing for the fresh-install check to find. microscope still answers `--check-data [PATH...]` itself (the installer asks every program it installs), before any core is started and never forwarded to the core: through the suite's shared `datacheck` (`microprotocol_util::datacheck`, `src/data.rs`) it prints nothing and exits 0, with the same output and exit codes (0 current, 1 findings, 2 a failed check) as every other program's. The flag is found wherever it stands in the argv, as `--version` is. The one file it touches is the readline history at the path the core's `ui` settings name: plain typed lines, with no format version to go stale, so a missing or damaged file just starts the history empty. microscope never refuses on old data; run the core's `--safe-mode` through it (`microscope --safe-mode`, since the core's argv passes through) when the core itself won't start on old data.


## The dependency cut

The dependency cut is the contract: this crate depends on nothing but
`microprotocol` (the wire) and `microprotocol-util` (the utilities: `locations`, `pyfmt`, `spawn`, `workdir`), both git, both pinned to the same fx-microprotocol release tag --- the crates this repository
holds in lockstep with fx-microharness. Utilities are imported from `microprotocol_util`, never through `microprotocol`. Protocol changes land in the fx-microprotocol repository
first; bumping the pin here is a deliberate act.

The pin is a git tag, not a path, because a release builds from the tag's archive alone, where the sibling checkouts don't exist. The client may lag the protocol: a new fx-microprotocol release never fails the gate, and moving the pin is its own scheduled change. The release gate checks that the pins are tags, the same tag, and that `Cargo.lock` follows it (`the_pin_is_a_tag_and_the_lock_agrees`, in `tests/protocol_fixtures.rs`), and the catalog and recorded-session tests fail when a pinned type can no longer decode a wire line. At run time a known gate request that can't be decoded ends the session with a protocol-skew error instead of hanging. Additive evolution
only: new message types and optional fields are cheap, changing an
existing one's meaning is forbidden.


## Develop

- The build goes to `tmp/target/` (`target-dir` in `.cargo/config.toml`): `tmp/` is writable in the sandbox (CI makes it), so there is no top-level `target/`
- For the same reason `xcrun`'s lookup cache goes in `tmp/xcrun_db` (`[env] xcrun_db` in `.cargo/config.toml`): rustc and the `/usr/bin/cc` shim look their tools up through `xcrun`, whose default cache in `/var/folders/` the sandbox denies
- The tests are sorted into a suite inside the sandbox and a suite outside it (the `terminal` and `oneshot` binaries: a pty, a TCP port for the fake model, a nested sandbox), as two nextest profiles in `.config/nextest.toml`; `docs/testing.md` says which runs where and why
- A release is test, commit, tag, push, publish, install (the `ship` skill, `.microspace/skills/ship/SKILL.md`). Publishing puts `fx-microscope-<version>-aarch64-apple-darwin.tar.gz` (the `microscope`, `mics` and `fx-microscope` binaries, release-built from the tag) and its `SHA256SUMS` on the tag's GitHub release, where `fx-agents-install` fetches them for a Mac without the source
- Installing a release installs that published release (the `install-release` tool), on this Mac too; the shared global `install-binaries` script (configured by `.microspace/install-binaries.toml`) is for development builds only; the gate is the shared global `release-gate`, configured by `.microspace/release-gate.toml`


## Backlog

- The product backlog for the whole suite, microscope's items included (titled `[mics]`), lives in fx-agents-arch's `docs/product-backlog/`
- New items, or changes to existing ones, go to `arch` by macromail (a title and a description); arch files them
