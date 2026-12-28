# fx-microscope: functional design

What microscope (MICS) does for the human, as of 1.22.0. The exact drawn forms are in [README.md](../README.md), and the wire in [protocol.md](protocol.md); this document says what the product is and how it behaves, and [technical-design.md](technical-design.md) says how it is built.


## What it is

- **The terminal UI for the MICA agent core:** one agent's conversation, in one terminal, drawn from the core's JSONL protocol (UI protocol 2)
- **A client, not the agent:** the core (`fx-microharness`) runs the model, the tools, the sandbox, the gates' meaning and every record; microscope draws what the core sends and answers what the core asks
- **A sibling of FXMacroscope (macs):** it uses macs's words, order, glyphs and colour meanings where a terminal can, so the two front ends read as one product
- **For a person at a terminal,** and for scripts that want one turn from a shell (`-c`)
- **Installed as three names for one binary:** `microscope`, `mics` and `fx-microscope`


## Launching

- **`microscope [NAME] [core args]`:** a session; every argument but microscope's own goes to the core, so a conversation name, `-` for a new one, or `--safe-mode` works as it does for the core
- **No name:** the core resumes the most recently active conversation that no other session holds
- **`microscope -c TEXT`:** one turn; `TEXT` is sent as the first line, the turn is drawn to stderr (stdout stays a clean pipe), and the exit code is the turn's outcome (0 an answer, 1 a failure, 130 an interrupt); a gate read from a pipe gets EOF, so an approval declines; without a name it starts a fresh conversation, so a turn asked from a shell never lands in the last one worked on
- **Microscope's own flags:** `-V`/`--version` (microscope's release, the protocol crate's release and the wire: `microscope 1.19.0 (microprotocol 8.5.0, UI protocol 2)`), `-h`/`--help`, and `--check-data` (the installer's fresh-install check: microscope keeps no data, so it prints nothing and exits 0); these are found wherever they stand in the argv, and never reach the core
- **The log:** microscope writes its own plain log, `~/.local/state/fx-agents/logs/fx-microscope/current.log`: start, the core connected and lost (fx-microprotocol's `docs/logging.md` has the line and the files)
  - **The level:** `--log-level LEVEL` (trace, debug, info, warning, error, critical), else the `FX_LOG_LEVEL` environment variable, else `log-level` in a `[microscope]` table of the config files, else info; the flag never reaches the core
  - **The config files,** most specific first, the first that sets it wins: the microspace's `config.local.toml` and `config.toml`, then the user's `microspace.local.toml` and `microspace.toml`
  - **An unknown level** ends the start with an error naming it
- **Finding the core:** `fx-microharness` beside the microscope binary, or the path in `MICROSCOPE_CORE`; with neither, it says so and exits 127
- **A mismatched pair fails loudly:** a core whose first line doesn't name protocol 2, or a gate request this build can't decode (a protocol skew), ends the session with an error naming it, never a hang or garbage


## The session on screen

- **Start:** the core replays the conversation record; microscope draws it as the live session drew it, under a note of the entries left out and above an `Earlier in this conversation` rule
- **A switch mid-session:** a divider naming the conversation (` (new)` when fresh), then its replay
- **A turn:** the human's line, thinking dots, answers (a subset of markdown: links, bare URLs, bold, code, headings, aligned tables), tool rows coloured by risk, a failed call's first line under its row, notices in their voice, progress, and the turn's grey stats line
- **A running command:** its newest output lines show live under its tool row (at most 20, fewer on a short window) and are erased when the call ends, so the scrollback keeps only the row and its result
- **Usage:** a grey line under each turn's stats line with each usage window's share and reset time in this Mac's zone; a second line for extra usage while there is something to say; a red notice while a usage limit stops the agent, and `Limit lifted` when it ends
- **The prompt line:** the configured template, with the context fill and the prompt cache's countdown (`42% · cache 4:12`), so the human can tell whether replying now is cheap
- **The tab title:** the configured template, with an activity glyph (🌙 while the agent is away, asleep); a token not known yet shows as `…`
- **Desktop notifications** for an approval or a question, and the alert sound the core's settings name for an approval


## What the human can do

- **Type a line:** at the prompt, with line editing, history and tab completion of a slash command's first word and its first argument, from the core's lists (a second Tab lists the matches; nothing else on the line completes); every slash command is the core's, sent as typed
- **A `>>` block:** a line opening with `>>` starts a multi-line message, ended by a line reading `EOF` or by ^D; a paste into it counts line by line
- **`$command` and `$$command`:** run in the human's own interactive zsh, in the conversation's working directory, never sandboxed; `$$` also files the command and its output into the conversation; a `$ cd` moves the conversation's working directory
- **Approve a tool call:** `[y]es / [n]o / [5] minutes / [s]how`; a bare Enter is no; `show` draws the whole call
- **Choose:** an approval with choices (the cold-resume gate) lists them by number; a number, id or label answers, Enter or `y` takes the default, `n` declines
- **Answer a question:** the agent's `ask-human` request is drawn as an answer, then the reply is read as a block
- **`/pause`:** sends the agent away (asleep) without filing anything, when the core offers it
- **^D:** "end of input here", as in a shell; it quits only on the main prompt's empty line, and never loses a draft (the full table is in the README)
- **^C:** the interrupt everywhere; it reaches the core


## Safety of what is drawn

- **Model and command text is cleaned before drawing:** control characters and escape sequences are dropped, so that text can't move the cursor, set the title, forge a link or reorder what a human reads before approving
- **Invisible characters are shown where a human decides:** bidi overrides, zero-width and tag characters appear as `[U+XXXX]` markers in tool rows, gate reasons and choices, notices and the live tail; they are dropped from answers, the title and notifications
- **The human's own text is left alone:** the echo of their lines, a live `$$` run's output and the stats line


## Data

- **Microscope keeps no data:** no config, state, conversations, mail or caches; everything shown comes over the wire, and the core owns it
- **The one file it touches** is the readline history, at the path the core's settings name: plain lines with no format to go stale, so a missing or damaged file starts the history empty; a `-c` turn neither reads nor writes it
- **So there is no migration,** and microscope never refuses to start on old data


## Out of scope

- **Anything the agent decides:** a gate's meaning (the verdict, the five-minute pass), the record, the sandbox, the model; all are the core's
- **More than one agent at a time:** that is FXMacroscope's
- **A protocol of its own:** microscope speaks the suite's UI protocol and nothing else; new needs land in fx-microprotocol first
