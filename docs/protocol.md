# The JSONL protocol, version 2

> **The full, current spec is fx-microharness's** docs/protocol.md (with fx-microprotocol's docs/segment-format.md for the conversation record). This is microscope's copy: the version 1 lines, which version 2 keeps, then [what version 2 adds](#version-2-the-conversation-replay) as microscope draws it. microscope speaks version 2 only.

`fx-microharness [NAME]` runs a session with no terminal of its own: the agent core speaks JSON Lines on stdin and stdout, and a front end (fx-microscope, Macroscope, or any client) shows the session and answers its gates. This is the specification of that wire. The serde types are fx-microprotocol's `crates/microprotocol/src/ui_events.rs`; fx-microprotocol's [protocol-catalog.jsonl](https://github.com/fjcp-au/fx-microprotocol/blob/main/docs/protocol-catalog.jsonl) holds an example of every line, and fx-microharness's [protocol-session.jsonl](https://github.com/fjcp-au/fx-microharness/blob/main/docs/protocol-session.jsonl) one recorded session. Here, `crates/microscope/tests/protocol_fixtures.rs` reads both from the sibling checkouts and checks that every line decodes through the pinned `microprotocol` types, its hellos naming protocol 2.

`NAME` opens a conversation as on the terminal (a name, stamp prefix, slug or unique time; `-` for a new one). The core parses no mode flags: a session is all it does, and **EOF on stdin is the exit signal, wherever the core is blocked** --- at the prompt (a clean exit), at a gate (the fail-closed answer), mid-turn (the interrupt-like shutdown). A client closes the pipe to end the session; no quit command is required.

The terminal UI (`fx-microscope`, this repository) is a client of this same protocol: in a drawing session the binary becomes the UI's launcher --- the UI runs as the parent process, the core as its child on this wire (`self [NAME]`, no flags), and the launcher pumps the child's lines to the console and the console's gate answers back. The core itself never links terminal code. Everything below holds for every client, except where a line is marked as the terminal UI's alone.


## The channel

- **One JSON object per line, both ways,** UTF-8, `\n`-terminated. Every object carries a kebab-case `type`. The one exception is the bare inbound word `interrupt`.
- **stdout carries protocol lines and nothing else,** from the first byte to the exit. The first line is always `hello`.
- **stderr is free text** for humans: a startup failure's message, a skipped client line. It is never protocol.
- **Exit codes:** `0` when the session ends (a quit, `interrupt` at the prompt, or a hang-up --- a hang-up's blocked gate reads EOF, whose answers are fail-closed and clean), `2` for a usage error (nothing on stdout at all), `1` when startup fails after the `hello` (the reason is on stderr; any startup notices were sent first). The exit says nothing about how a turn went: a client reads the turn's outcome from the events if it needs one.
- **Outbound:** events (what happened) and gate requests (the core is blocked, waiting on the human). Both share stdout; the core sends a gate request, then sends nothing until the gate is answered.
- **Inbound:** gate replies, and `interrupt`.


## Versioning

The `hello` line's `protocol` is an integer, bumped only for a breaking change. Changes are additive: new message types, and new optional fields on existing ones. The meaning of an existing field never changes.

So a client:

- **skips an unknown `type`,** never fails on it;
- **ignores an unknown field;**
- **treats a missing optional field as its default** (`false`, an empty string or an empty array).

The core does the same with an unknown inbound line: it is skipped, with a note on stderr.

When a client needs to know about an addition before it can rely on it, the addition is named in `hello.features`.


## Session shape

```text
hello
notice*                          startup warnings, if any
provider-changed                 the provider in use
conversation-changed             the starting conversation
notice                           "Resumed N messages from ...", for a conversation with history
loop:
  title {idle | away}
  prompt                         <- line | quit | interrupted | interrupt
  ... events of the turn, the $-escape or the slash command,
      with approve / reply gates inside a turn ...
notice "Bye"                     the session ends (a quit, or a hang-up at the prompt)
```

The [recorded session](https://github.com/fjcp-au/fx-microharness/blob/main/docs/protocol-session.jsonl) shows one real run: startup, a `$$` escape, a turn and the quit.


## Outbound events

Events say what happened, not how to draw it. The fields marked as hints say how the terminal draws a line; a front end may follow or ignore them.

### `hello`

```json
{"type":"hello","protocol":2,"version":"1.46.0"}
```

The first line of every JSONL session. `version` is the MICA build. `features` (an array of strings) is omitted while empty. microscope reads one: `pause` (`HELLO_FEATURE_PAUSE`), which makes it accept a typed `/pause` at the prompt (below); every hello decides it afresh, so a restart's second hello can change it.

`ui` is the one optional field: the terminal UI's settings, sent to the client on this stdio (the launcher's child, whose client draws on the core's own host's terminal; Macroscope and every other client may ignore the field).

```json
{"type":"hello","protocol":2,"version":"1.46.0",
 "ui":{"prompt_template":"{time} mica ","tab_title_template":"mica: {activity}","alert_sound":"",
       "microspace":"/Users/me/Development/fx-microharness","history_file":".../readline-history",
       "completions":["provider","new-convo","switch-convo"],
       "arguments":{"rename":["current"]}}}
```

The values are: the prompt and tab-title templates unsubstituted, the alert sound's path (empty for none), the microspace and the readline history file as paths, the slash commands' names for tab completion, and `arguments`, each command's first-argument values for tab completion (keyed by the command's name, no `/`). Session state --- the conversation, the provider, the context fill --- never comes this way: it arrives on the wire as events. A `/config` reload re-sends the `hello` with fresh values.

A second `hello` mid-stream also comes when the core restarts itself in place (`/restart` under a client that did not offer `restart-requested`): same process, same pipes, then the startup lines again and a notice. Microscope takes it as a new session's start, not as an error or an end: it draws on, applies the new `ui` and version, and writes nothing down the pipe but answers to gates, so no input goes out until the new `prompt` arrives (`a_second_hello_mid_stream_is_a_restart_not_the_end` in `tests/terminal.rs`). Microscope never sends `harness`, so it never offers `restart-requested`. A `restart-requested` event (fx-microprotocol 1.104.0) would draw nothing. The run-shell `filter`, `head` and `tail` marks (1.105.0, 1.106.0) belong to the harness-run shells, which microscope does not offer, so none reaches it. Likewise the agent-starting lines (microprotocol 5.3.0, `docs/agent-starting.md` there): the core writes `start-agent` and `list-agents` only after a `harness` line names the `start-agent` feature, so none reaches microscope; the types decode them (they are in the protocol catalog the tests read), the router draws nothing for them, and they are no gate. The same goes for `agent-progress` (5.13.0). Microscope never answers `agent-started`, `start-refused` or `agents`, which are a macro harness's.

A `switch-requested` event (`{"type":"switch-requested","agent":"<stamp>"}`) is the core's last line when the agent is switched (`/agent X`, `/agent-new`). Microscope offers it by the environment variable `MICA_SWITCH_REQUESTED=1` (not a `harness` line, which means a macro harness), outside one-shot mode. It draws nothing itself, waits for the core to exit, draws a divider naming the new agent, and spawns a new core on the stamp: see the [technical design](technical-design.md). Without the variable the core re-executes itself onto the target.

### `notice`

```json
{"type":"notice","text":"[WARNING: careful]","voice":"harness","blank_after":false,"separate":true}
```

One status line from the harness: a warning, an error, `[interrupted]`, a slash command's output, the `$$` "added to the conversation" note.

- `voice` is `harness` for the harness speaking (the terminal draws it green), or `plain` for a plain status line about the model's reply.
- `separate` is a hint: the terminal puts a blank line above. It is omitted when false.
- `blank_after` is a hint: the terminal puts a blank line below.

### `answer`

```json
{"type":"answer","text":"Done."}
```

The model's finished reply, Markdown, whole. It is sent once, at the end of the reply. The terminal UI draws a subset of it (links, bare URLs, bold, code, headings, aligned tables): see the README's "Answers and questions".

### `thinking-dot`

```json
{"type":"thinking-dot"}
```

Progress while the model streams: one per thinking echo. It carries no content.

### `tool-banner`

```json
{"type":"tool-banner","name":"RUN SHELL","args":"cargo test","attention":"stop"}
```

A tool call is starting. `name` is the bracketed label, `args` the arguments as shown (possibly multi-line). `attention` is `plain` (a sandboxed call), `stop` (unsandboxed or gated: stop and look) or `warn` (an ungated unsandboxed runner: noted, not alarming). `call` names the call, and `tool-result` and `tool-output` (a running call's output as it streams) carry the same `call`.

### `tool-output`

```json
{"type":"tool-output","call":"c17","stream":"stderr","text":"warning: unused import\n","dropped":20480}
```

A running call's output as it arrives, for display only (fx-microprotocol's `docs/tool-output.md`): `stream` is `stdout` or `stderr`, `text` the new output with ANSI escapes stripped and `\r` kept, `dropped` the bytes the core's throttle skipped before it, and `tail: true` the running call's last output, sent once after a replay, which replaces what is held. Nothing follows the call's `tool-result`.

- **Where it shows:** a live tail just under the call's row (every microscope row counts as expanded, as it shows the whole call): the newest lines, at most 20 and fewer on a short window, each cleaned (control characters and escape sequences dropped, invisible characters shown as `[U+XXXX]`; the README's "What is cleaned") and clipped to one terminal row, a marker never cut in two; stdout grey, stderr muted rose; skipped output noted grey italic above (`… 20.0 KiB skipped`); a `\r` starts its line over
- **An overlay:** the tail is redrawn in place as output comes, and erased before anything else draws (a notice, a gate's prompt); the call's next output draws it again below
- **At the result:** the tail is erased, and the row's usual result view follows (a failure's note; nothing for a success), so the scrollback is as before. The turn's end, or the session's, forgets every call
- **Ignored:** output for a `call` with no row, and every `tool-output` when stdout is not a terminal or under `-c`
- **`show` on a result (v8.1.0):** a card under the call's row, live and on replay (`tool_result`'s `show`)
  - a rule headed by the label, the text, a closing rule, a blank line
  - the label comes from the `output-show` call's arguments: `Output of <command>`, or the path; `Output` when the call is not known
  - `markdown` is drawn with the answer's markdown subset; `text` and any other format as written, cleaned
  - `base` is not used: a relative link stays as written, as an answer's does

microscope reads it as `Event::ToolOutput`, and keeps the tail in `live.rs`.

### `activity-event`

```json
{"type":"activity-event","text":"runs: cargo test"}
```

A one-line summary for an activity feed: what a tool call does, a compaction's result. A finished reply is echoed as `AI: <its text>`. microscope draws nothing for it (it keeps no activity feed); it is skipped like any event it does not draw.

### `progress` and `progress-done`

```json
{"type":"progress","text":"Compacting... "}
{"type":"progress-done","text":"done.","blank_after":false}
```

An operation that takes a while opens a line with `progress`; `progress-done` completes it: the terminal appends its text to the same line. Compaction is the one user today.

### `title`

```json
{"type":"title","activity":"idle"}
```

The session's activity, which the terminal shows in its tab title. The core sends three values:

- `idle`: before each `prompt`. The core waits on the human.
- `away`: before the `prompt` that follows three empty submissions in a row --- the human pressed Enter and walked off.
- `working`: a turn started (a submission, or a bare Enter resending the conversation), or a `$`/`$$` escape started.

The other two values the core never sends: the gate requests are the signal, and a front end sets them for itself (the terminal UI does, for its tab):

- `approval`: an `approve` request is up.
- `question`: a `reply` request is up.

A tab-title token whose value isn't known yet (`{VERSION}`, `{PROVIDER}`, `{CONVO-ID}`, `{CONVO-TIME}` before the core's `hello` and the events after it) shows as `…` until it is.

### `blank-line`

```json
{"type":"blank-line"}
```

A hint: the terminal's blank line between the human's submission and the model's output.

### `conversation-changed`

```json
{"type":"conversation-changed","id":"ui-split","stamp":"2026-10-17-101010+1100"}
```

The current conversation: sent at startup, and again when a command switches or starts one. An empty `id` is valid (no conversation yet).

- `id`: the short ID --- the slug when the conversation has a name, else its stamp's time (`101010`); what the human types to switch, and what microscope shows
- `stamp`: the unique stamp that survives a rename, for a client that saves the conversation to reopen it; omitted when there is no conversation. microscope does not use it

### `cwd-changed`

```json
{"type":"cwd-changed","cwd":"docs"}
```

The current conversation's working directory, relative to the microspace root (`.` is the root; the form is fx-microprotocol's docs/working-directory.md): sent after every `conversation-changed`, and again whenever it changes (a top-level `cd` in run-shell, or the human's `$ cd`). microscope draws nothing for it; the prompt and tab-title templates' `{CONVO-CWD}` shows it (the title at its next repaint), through `microprotocol::workdir::shown` (`$/` at the root, `$/docs/` below), and shows the root until the first one.

### `provider-changed`

```json
{"type":"provider-changed","name":"anthropic-opus","usage_limits":true}
```

The inference provider in use: sent at startup, before the first `conversation-changed`, and again whenever it changes (`/provider`, or a conversation whose pin names another). The `prompt` request repeats it.

`usage_limits` (optional; fx-microprotocol's `docs/usage-limits.md`, "Whether a provider reports"): `false` when the provider reports no usage figures (an API key), and microscope words the usage placeholder `No usage figures from this provider`; `true` or absent keeps `No usage figures yet`.

### `approval-declined`

```json
{"type":"approval-declined","command":"run-shell-unsandboxed: brew upgrade"}
```

The terminal UI's alone. A front end with no terminal on stdin --- the one-shot `microscope -c TEXT` run from a pipe, say --- answers the approval gate EOF, and the core says so with this line. A front end at a real terminal answers for the human instead, and the line never comes.

### `usage-limits`

```json
{"type":"usage-limits","source":"claude-subscription","observed_at":1794390000,"status":"allowed","resets_at":1794402600,"limiting_window":"five_hour","windows":[{"name":"five_hour","utilization":0.24,"resets_at":1794402600,"status":"allowed"},{"name":"seven_day","utilization":0.17,"resets_at":1794535200,"status":"allowed"}],"overage":{"status":"allowed","in_use":false,"resets_at":1796083200}}
```

How much of the account's usage limits is used (fx-microprotocol's `docs/usage-limits.md`): sent whenever the core sees new figures, and the last one again to a front end that attaches later; never part of the conversation. microscope keeps the newest by `observed_at` for each `source`, draws nothing when it arrives, and shows it under each turn's stats line (the README's `Usage limits`). Until figures arrive, a dimmed placeholder holds the line's place: `No usage figures yet`, or `No usage figures from this provider` when `provider-changed` said the provider reports none (an API key).

microscope reads it as `Event::UsageLimits` and keeps it in `limits.rs`.

### `usage-spend`

```json
{"type":"usage-spend","source":"claude-subscription","fetched_at":1794380000,"enabled":true,"used":{"amount_minor":541,"currency":"USD","exponent":2},"capped":true,"limit":{"amount_minor":10000,"currency":"USD","exponent":2}}
```

The account's extra usage (fx-microprotocol's `docs/usage-limits.md`, "The extra-usage spend"): account-wide and a last-value event, never part of the conversation. microscope keeps the newest by `fetched_at` for each `source`, draws nothing when it arrives, and shows one grey line under the usage line at the turn's end: the spend, the cap and the balance as far as they are known, `cap reached` when `limit_hit`, and `stale, as of` the fetch time when `failed_at` is set. Extra usage that is off, or a line with nothing known, shows nothing. Money is shown by the protocol's own `Money::display`.

### `limit`

```json
{"type":"limit","limit":{"kind":"window","resets_at":1795688400,"topup":true}}
```

A usage limit has stopped the agent, or, bare (`{"type":"limit"}`), no longer does (fx-microprotocol's `docs/limits.md`): a last-value event, sent at session start and on every change, and not recorded. microscope draws one notice for each change: `Limited · 5-hour · until 18:20 MEL` (the window's name, as the usage line shows it, when the provider gave one; `Limited · until 18:20 MEL` without), `Limited · out of credit` or `Limited · spending cap reached`, then `top up to lift it sooner` and the provider's `message` when there are any, red while it holds; `Limit lifted` when the bare form follows one. A repeat draws nothing, and the bare form with nothing held draws nothing. The `turn_end.limit` and the `limited` agent state belong to the core wire and the harness, which microscope does not read.

### `context-status`

```json
{"type":"context-status","percent":37,"cache_expires_at":"2026-11-13T13:20:00Z"}
```

The context's state mid-turn (fx-microprotocol's `docs/context-status.md`). Both fields are optional: microscope keeps the last value of each, a frame with neither changes nothing, and the next `prompt` gate overrides both. It repaints the tab title when its text changed, whose `{CONTEXT-USED}` token shows them; nothing else draws.

## Gate requests

While a gate request is unanswered, the core is blocked. Answer it with exactly one reply of the matching type.

### `prompt`

```json
{"type":"prompt","percent":42,"marker":"","provider":"claude-code","conversation":"2026-10-17-101010-ui-split","cache_expires_at":"2026-11-13T13:20:00Z"}
```

The core waits for the human's next submission.

- `percent`: how full the model's context is, 0 to 100.
- `marker`: still on the wire, and unused by microscope.
- `provider`: the inference provider in use.
- `conversation`: the current conversation's ID (the prompt template's `{CONVO-TIME}`).
- `cache_expires_at`: when the prompt cache expires, RFC 3339 in UTC (fx-microprotocol's `docs/cache-countdown.md`); null when no lifetime is known. microscope draws it in `{CONTEXT-USED}`, after the percentage, as of when the prompt is drawn (the README's `The cache countdown`); null or unreadable shows nothing.

microscope's `line` answer leaves out `editor_context` and `shell`: it has no editor beside it, and its `$` lines run in zsh.

A multi-line submission is one `line` whose text holds newlines: the terminal UI assembles a `>>` block itself, as its own line editing.

Replies:

- `line`: the submission. The text means what a typed line means: a message to the model; `/command ...`; `$command` or `$$command`; `quit` or `exit`; or empty, to resend the conversation as it stands after a failed turn or a `$$`.
- `quit`: end the session (exit 0). The core says `Bye`, releases the conversation's lock and stops its network proxy.
- `interrupted` or `interrupt`: also ends the session, as ⌃C at the terminal prompt does.

### `approve`

```json
{"type":"approve","command":"run-shell-unsandboxed: brew upgrade","detail":"{\"command\": \"brew upgrade\", \"timeout\": 600}"}
```

A tool call needs the human's approval before it runs. An optional `ask` (a harness's id for the gate, for its watchers) is read and ignored: microscope answers its own terminal. `command` is the subject, one line. `detail` is the call's full arguments, for the front end to show on request; it may be empty, when there is nothing more to show.

Reply with `decision`:

- `y` approves. Case does not matter.
- `5` approves this call and opens a five-minute pass in which every unsandboxed call runs without asking.
- Anything else declines.
- Text after the first `:` is a comment that goes to the model with the verdict: `n: use the sandboxed fetch instead`.
- Showing `detail` is the front end's job. A `show` answer declines.

An optional `choices` (each `{"id","label"}`) and `default` (an id) offer more than yes and no (the cold-resume gate). microscope shows `detail` first, then the choices numbered with the default marked, and answers with the chosen `id`: typed as its number, id or label, or Enter or `y` for the default; `n`, ctrl-D declines (`n`), and a `: comment` rides the id (`compact: smaller is cheaper`). An absent or unknown `default` reads as the first choice. A gate with no `choices` is the y/N above.

`interrupted` (or `interrupt`) cuts the turn short.

### `reply`

```json
{"type":"reply","request":"Which branch should I base this on?"}
```

The model asked the human a question (an optional `ask` id is ignored, as for `approve`). Reply with `answer`; its `text` (multi-line, as typed) becomes the tool call's result. `interrupted` (or `interrupt`) cuts the turn short.

### `shell`

```json
{"type":"shell","command":"git log --oneline -3","shared":true,"cwd":"docs"}
```

A `$command` (or, `shared`, a `$$command`) line crosses as this gate: the front end that answers runs it, wherever the human's shell is. microscope runs it in the human's zsh in the foreground, with the terminal's stdin, so interactive programs work; a one-shot `microscope -c` does the same. The core never runs an escape itself.

`cwd` is where to run it: the conversation's working directory (`.` is the root). microscope starts the shell there, after `~/.zshrc` (which may `cd`); a directory that has gone runs the line at the root, with a note saying so. An EXIT trap in the line's shell writes its `pwd -P` to a temp file of microscope's (not to stderr, which a `$` line shares with the terminal), leaving the exit code and the output alone.

Reply with `shell`: the `command`, its `output` as the front end showed it (stdout and stderr interleaved; it may be empty for a plain `$`, which files nothing) and its exit `code` (128 plus the signal number for a signal death, 130 for ⌃C). The core logs it and, for `$$`, files the transcript into the conversation and sends the "added to the conversation" `notice`; the transcript goes with the next submission, and an empty submission (bare Enter) sends it alone. A bare `$` or `$$` arrives with an empty `command`: the front end shows the usage, and answers with code 0.

The reply also says where the line's shell finished, as fx-microtoolbox's run-shell reply does: `cwd`, in the working directory's form, when inside the microspace; `cwd_outside`, the absolute `pwd -P`, when not (the core refuses it, with a notice); neither when it isn't known (a bare `$`, a line that never reached the trap). microscope judges the reported directory against the canonical microspace root. The core takes it from there, and tells every client through `cwd-changed`.

Answered `eof`, the front end can't run `$` lines: nothing runs, and the core sends a warning `notice` saying so; a `$$` files nothing.


## Inbound

| Line                                                       | Answers           | Meaning                                                         |
| ---------------------------------------------------------- | ----------------- | --------------------------------------------------------------- |
| `{"type":"line","text":"..."}`                             | `prompt`          | the human's submission                                          |
| `{"type":"quit"}`                                          | `prompt`          | end the session                                                 |
| `{"type":"pause"}`                                         | `prompt`          | go away, as a blank Enter past the threshold does (only to a core whose `hello` named `pause`) |
| `{"type":"decision","answer":"y"}`                         | `approve`         | the approval answer, as typed                                   |
| `{"type":"answer","text":"..."}`                           | `reply`           | the answer to the model's question                              |
| `{"type":"shell","command":"...","output":"...","code":0}` | `shell`           | the escape the front end ran (plus `cwd` or `cwd_outside`)      |
| `{"type":"eof"}`                                           | `shell`           | "I can't run it": nothing runs, a notice says so                |
| `{"type":"interrupted"}`                                   | any gate          | ⌃C at that gate                                                 |
| `{"type":"interrupt"}` or `interrupt`                      | any gate, or none | ⌃C: at a gate, as `interrupted`; otherwise, cut short what runs |

**`interrupt` while no gate is up** cuts short the running turn (`notice` `[interrupted]`, then the next `prompt`); a running escape is the front end's own to interrupt. The interrupt lands when the core next reaches a gate: it never cancels the next submission.

**A reply sent while no gate is up** waits for the next gate, and answers it whatever it is. A reply of the wrong type for its gate reads as end-of-input at `approve` (it declines) and at `reply` (it cuts the turn short); at `prompt`, an `answer` counts as a `line` and a `decision` ends the session. So send a reply only in answer to its request.

**Closing stdin** ends the session promptly, mid-turn too: every gate reads end-of-input from then on (an approval declines), the running turn is cut short as by `interrupt`, the conversation is saved as an interrupt leaves it, and the process exits 0.


## The fixtures

The catalog ([protocol-catalog.jsonl](https://github.com/fjcp-au/fx-microprotocol/blob/main/docs/protocol-catalog.jsonl), fx-microprotocol's) and the recorded session ([protocol-session.jsonl](https://github.com/fjcp-au/fx-microharness/blob/main/docs/protocol-session.jsonl), fx-microharness's) have one object per line:

```json
{"case": "catalog", "dir": "out", "wire": {"type": "thinking-dot"}}
```

- `case` is `catalog` (at least one line of every type and inbound verb, by hand) or `session` (the recorded session, in order).
- `dir` is `out` (core to client) or `in` (client to core).
- `wire` is the line itself; the bare `interrupt` is the string `"interrupt"`.

In fx-microprotocol, `crates/microprotocol/tests/protocol_fixtures.rs` decodes and re-encodes every line, and fails if the catalog misses a type. In fx-microharness, `crates/microharness/tests/jsonl_mode.rs` re-records the session against the real binary and fails on any drift; `UPDATE_GOLDEN=1` re-records it. The recording is normalised: temp paths become `/Users/me/src/demo`, the conversation ID and the context percentage are fixed values.


## The one-shot consumer

`microscope -c TEXT` is this repository's smallest client of the wire: it spawns the core bare, sends `hello`'s `ui`, pipes `TEXT` as one `line` at the first `prompt` gate, answers later gates (a pipe's EOF declines, a terminal answers interactively), and hangs up --- drops stdin --- at the turn's end (a `Bye` notice or the next prompt), then drains to EOF and exits with the turn's outcome as its own exit code (`answer` 0, an interrupted turn 130, a failed turn 1). A nameless one-shot prepends `-` (a fresh conversation): a bare core launch resumes the most recently active conversation no live session holds, and one turn asked from a shell should not land in whatever was last worked on. A front end wanting one turn over this wire does the same. `fx-microharness` itself has no `-c`: one-shot driving is a client's job, and the wire above is the whole interface.


## Version 2: the conversation replay

The spec is fx-microharness's docs/protocol.md, with fx-microprotocol's docs/segment-format.md for the entries and its docs/fixtures/ for example streams and segments. The types are `microprotocol`'s (`ui_events::Event::{History, HistoryDone, ConversationDivider}`, the entries `entry::Entry` read through `Entry::body()`). microscope accepts a `hello` naming protocol 2, and refuses any other. What it draws from the version 2 lines:

- **`history{entry}`,** held until `history-done` (any other line draws the held entries first), then drawn in the live session's own grammar, one blank line between entries:
  - `user`: the prompt's green `>` and the text, a block's later lines indented. The entry's `text` is the words alone and the harness's lines about the turn are its `context` (fx-microprotocol's `docs/turn-context.md`); a pre-4.3.0 entry has them after the words in `text`, which `context::split_legacy` takes off. The routine lines (`now`, `cwd`, `session`, `started by`) are never drawn; a `[resumed: …]` or `[restart: …]` note (`context::notes`) is drawn as a small row in the harness's colour, indented under the message, so the human sees what the agent was told. An entry with no words, only a note, draws just the note row
  - `assistant`: the answer, as `answer` draws it; an empty text (a turn that only called tools) draws nothing
  - `tool_call`: the tool row, as `tool-banner` draws it --- `NAME: ` (the name upper-cased, bold), in the stop colour for an `-unsandboxed` tool; the leading argument (`command`, `path`, `url` or `query`) on the row, the others grey below as `key: value`
  - `tool_result`: with a `show`, the card; else nothing when ok (the row stands for the call); when not, a red `failed: ` and the content's first non-blank line under the row
  - `shell`: `> $command` (`$$` when shared), the output raw, then a red `exit code N` when it failed
  - `approval`: a yellow `✓ Approved` (`Approved for 5 minutes` for a `5`) or a red `✗ Denied`, then any comment (`: not now`)
  - `notice`: as `notice` draws it, in its voice; red when its text is a warning or an error (`[WARNING: ...`, `[ERROR: ...`: the record keeps no severity)
  - `compaction`: `Summary of the earlier conversation` in the harness voice, then the summary as an answer
  - `session`, `retract`, and a kind this build does not know: nothing (an entry that does not decode is skipped too)
- **Cut fields** arrive with the core's `[... N bytes left out ...]` in them, and draw as they are.
- **`history-done{omitted}`:** a grey italic `N earlier entries not shown` above the replayed entries (`1 earlier entry`; nothing for 0), and a grey `──────── Earlier in this conversation ────────` rule below them (when anything was left out or drawn).
- **`conversation-divider{id, fresh}`:** a grey rule naming the conversation by its short ID (its slug, or its stamp's time), as sent: `──────── Conversation tabs ────────`, with ` (new)` when fresh. The core then replays the new conversation after it, which draws below the rule like any replay.

- **An `origin` on a `user` entry** (fx-microprotocol's `docs/line-origin.md`): a line the harness sent itself, not the human's typing; it draws as `[mail]` (the origin) in the harness's colour in place of the green `>` (never as an empty human message: a line with no words draws the marker alone, and its notes under it). microscope never sends an `origin` on its own lines.
- **New outbound events microscope skips:** `answer-delta` (the whole `answer` follows), `tool-result` when ok (the row stands for the call; a failure draws `failed: ` and its summary under the row), `history-begin` (it only opens a replay; `history` lines are held without it) and a `shell` or `retract` `entry`. A live `entry` of kind `user` (an entry just filed, with its `context` and `origin`) draws what a replay of it would, except the human's own words, which the prompt echoed already: a `[resumed: …]` or `[restart: …]` note as the small harness row, and, for a line the harness sent (an `origin`), its `[mail]`-style row and notes.
- **Inbound requests microscope does not send:** `replay` and `replay-more` (`ui_events::Request`); the fixture test decodes them from the catalog all the same.

`crates/microscope/tests/replay_fixtures.rs` draws the protocol's fixtures (the fx-microprotocol checkout's docs/fixtures/, at `../fx-microprotocol/`, or `MICA_FIXTURES_DIR`) and checks the result. `crates/microscope/tests/protocol_fixtures.rs` decodes the catalog and the recorded session from their owners' checkouts (or beside `MICA_FIXTURES_DIR`).
