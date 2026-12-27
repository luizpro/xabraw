# Architecture

## Overview

xabraw is a minimal agent harness: a CLI that talks to any OpenAI-compatible
`/chat/completions` endpoint. It keeps the loop small — stream the answer, run
the tools, feed the results back, repeat. One tool, `shell`, advertised to the
model as a function. No MCPs, no skills, no dedicated read/write tools: reading
and writing happen through unix tools invoked via the shell.

The design goal is auditability. Every line in the binary was requested; the
harness stays small enough to review by eye.

Source of truth: `PREMISES.md` holds the assertions this implementation keeps.
The sections below justify each module, type and function that exists.

## Diagram

```
┌─────────────┐
│   User      │
└──────┬──────┘
       │ REPL / run
       ▼
┌─────────────────────────────────────────────┐
│  main.rs                                    │
│  ┌────────┐      ┌──────────────────┐       │
│  │  Cli   │─────▶│  TurnConfig      │       │
│  └────────┘      └──────────────────┘       │
│       │                    │                │
│       ▼                    ▼                │
│  ┌────────────────────────────────────────┐ │
│  │  repl(): dispatch /commands, then turn │ │
│  └──────────────┬─────────────────────────┘ │
│                 ▼                           │
│  ┌────────────────────────────────────────┐ │
│  │  turn() loop                           │ │
│  │  1. compact() if over budget           │ │
│  │  2. ep.completion() (retry) ─────────┼─┼─▶ client.rs
│  │  3. push assistant message            │ │      (SSE stream)
│  │  4. note (context, elapsed, rate)     │ │
│  │  5. for each tool call:               │ │
│  │     - print $ command                 │ │
│  │     - tools::exec() ─────────────────┼─┼─▶ sh -c
│  │     - clip output (LF only)           │ │      tree kill
│  │     - push tool message               │ │
│  │     - note (elapsed, exit, round)     │ │
│  │  6. repeat until no calls or limit    │ │
│  └───────────────────────────────────────┘ │
│       │                    │               │
│       ▼                    ▼               │
│  ┌──────────┐         ┌──────────┐         │
│  │ theme.rs │         │ log.rs   │         │
│  │ 4 voices │         │ session  │         │
│  └──────────┘         └──────────┘         │
│                                            │
│  editor.rs: Ctrl-E external editor         │
│  editor_helper.rs: Tab completion          │
│  prompt.rs: prompts, Vars, tasks           │
└────────────────────────────────────────────┘
```

## Modules

### src/main.rs — entry point, CLI, REPL, turn loop

`cli!` is the macro that declares the whole `Cli` struct from one table: each
option maps to a field, a `--flag`, an `XABRAW_*` environment variable, and an
optional default. It exists so a flag and its env counterpart are defined in a
single place and cannot drift.

`Command` is the subcommand enum: `chat` (REPL, or a single turn when given a
prompt), `run` (one turn, then exit), `config` (print the resolved configuration
as JSON), `prompt` (print the bundled system template raw, `{{vars}}` intact),
`tool` (run one tool locally), `cleanup` (delete the temp files of this session,
or of every session with `--all`).

`run()` is the single entry after `Cli::parse()`: it builds the theme and the
creates the temp dir, installs the session recorder, seeds the config files
(`system_prompt.txt`, `compaction_prompt.txt`, `example_task.txt`) through
`ensure_file()`, builds the `Endpoint` with its `Retry` policy and the
`TurnConfig`, then dispatches the subcommand. `theme_of()` turns the four
`--color-*` names into a `Theme`, rejecting unknown colour names.

Before the first request `run()` asks the endpoint what it serves
(`Endpoint::metadata()`) and takes the model name from its answer: what the
command line states is only what to ask for. The `Context` it builds after
that carries the ceiling -- `--max-context-tokens`, else the reported window
-- and the reserve, the completion plus one tool output in tokens.

`ensure_file()` writes a file only when it does not exist: the user's edits to
the prompts survive every later run.

`system_prompt()` reads the config-dir file if it exists (the user may have
edited it), falls back to the bundled template, and appends the `--system`
extra lines. `compaction_prompt()` follows the same rule for the compaction
prompt.

`context_size()` is the byte count of the JSON of every message: the figure
the compaction check is taken on, and the anchor the token estimate grows from
once the endpoint has counted a request.

`temp_dir_default()` / `temp_dir()` build `$HOME/.xabraw_temp_files` plus one
subdir per session, named like the session log, so parallel instances never mix
files. `xabraw_path()` resolves a config-dir path, honouring the override flag.

`repl()` runs the interactive loop on rustyline. A line whose first non-blank
character is `/` is a command, dispatched by name and never sent to the model;
`//` runs the rest of the line as a shell command and prints its output, with
no inference; a `/` anywhere else keeps the line a prompt. An unknown command
reaches a dedicated arm that only reports an error, with no inference. The
commands are `/help`, `/reset` (drop the conversation, keep the system prompt),
`/compact` (force compaction), `/task <name>` (send a saved prompt), `/review`
(open the last model reply in the editor; the edited text becomes the prompt 
line, as Ctrl-E does) and `/exit`. An empty line is skipped; a non-command line 
is added to `turn()`, which saves the history before reporting a turn error so 
a request failure keeps every line typed. Ctrl-E or Ctrl-C from the editor 
arrives as `ReadlineError::Interrupted` with a queued `Request`, and 
`edit_line()` hands that line to the editor; without `--editor` (`$EDITOR`) the 
error is reported and the line is kept. `prompt::line()` is rebuilt at the top 
of every turn, so a branch switch shows up on the next prompt.

`turn()` drives one conversation turn: compaction check, completion, the
assistant message, then the tool-call loop bounded by `--max-tool-rounds`. After
each completion a note prints the provider's own count of the prompt the way a
size is printed (`humansize`, `12.35 kB`; nothing when the stream carried no
usage), the elapsed time and the completion rate in raw tokens per second.
Each call prints its `$ command` line (bold `$`, the command in the colour of
the voice) before execution, runs via `tools::exec`, prints the output
unlabeled -- every escape the command sent dropped whole, so it carries no
colours or artifacts, whitespace kept -- and feeds the raw output back as a
`tool` message followed by a bold note with the elapsed time and the round
counter, bold red when the command did not exit 0.
An interrupted generation is pushed as an assistant
message and the turn ends; an interrupted tool call ends the turn with a
`[tool call interrupted by user]` note; reaching the round limit answers each
pending call with `[tool round limit reached]`.

`compact()` folds the middle of the conversation into a summary once the
projected token count passes the ceiling: the window the endpoint reports, or
`--max-context-tokens` when it states another, or `--max-context-chars` when
the endpoint reports none. The head (system prompt) and the tail (newest user
message and everything after) stay whole. `summarise()` asks the endpoint for
one short paragraph over head plus middle; if the summary cannot be written,
nothing is dropped.

`TurnConfig` bundles the limits and flags a single turn needs — rounds, max
chars, max bytes, tool timeout, the prompt `Vars` and the temp dir — so
`turn()` and `compact()` take one argument instead of a list that can drift.

### src/client.rs — HTTP client, SSE streaming, Ctrl-C

`Retry` carries the retry policy: attempts after the first, the per-attempt
timeout and the first backoff wait, doubled on each next attempt.

`Endpoint` holds the HTTP client, URL, model, `max_tokens`, optional bearer
token and basic auth, and the `Retry` policy. `completion()` retries while the
endpoint is unavailable, showing a dimmed note with the error, the wait and the
attempt count; `attempt()` sends one request and reads the whole stream.

`metadata()` asks the server what it is before the first request: `GET
.../models` for the models it serves and the window of the one the requests
name, `GET .../props` for the window llama.cpp runs, `POST .../api/show` for
the `<arch>.context_length` Ollama keeps per model. `window_of()` reads the
window under whichever name a server uses for it. Five seconds per probe and
none of them required: a server that answers nothing leaves the command line
to decide. `set_model()` takes the name the server reported, so every request
after the first names it.

`Call` is one tool call as it arrives: id, name and the raw JSON arguments,
kept as text so the arguments reach the tool untouched. `Reply` is one
completion: content, reasoning, tool calls, the `interrupted` / `truncated`
flags, the endpoint-counted prompt and completion tokens and the request
elapsed time. `reasoning_of()` picks the reasoning field the endpoint
used (`reasoning`, `reasoning_content` or `thinking`).

`drain()` parses the SSE buffer line by line and feeds each `data:` line to the
reply. Tool-call deltas are merged by index, not appended, so parallel calls
stay separate and one call is never split in two.

Ctrl-C is caught with `tokio::signal::ctrl_c()` inside `tokio::select!`:
generation stops, `interrupted` is set and the partial reply is returned, so the
caller can push what was already produced.

`Failure` is a failed attempt plus whether asking again would help: send
failures, retryable statuses (408, 425, 429, 5xx) and streams cut before
`[DONE]` are worth retrying; 401, 403, 404, 400 end the turn at once.
`retryable()` classifies the status, `human_wait()` formats the wait and
`clipped()` shortens long text for display.

### src/tools.rs — shell tool execution, process tree management

`NAMES`, `MAX_OUTPUT` and `TOOL_TIMEOUT_SECS` are the single source of the
advertised tool name, the default byte budget and the default timeout; the CLI
defaults and the tool definition read them.

`definitions()` builds the only advertised function, `shell`, and writes the
timeout into its description, so the model is told the real limit. `command()`
turns a JSON argument object into the human `$ command` line.

`ShellResult` is the outcome of a call: `Completed(String, i32)` with output and
exit code, or `Interrupted` for Ctrl-C. `exec()` parses the arguments (an
invalid JSON object comes back as an error naming the tool, never as an empty
call) and dispatches by name; an unknown name is its own error. `shell()` runs
`sh -c <command>` in a new process group (`process_group(0)`), inside a
`tokio::select!` with `tokio::signal::ctrl_c()` and `tokio::time::timeout`.

`SWEEP` is the POSIX shell function injected around the command: it kills the
descendants found under `/proc` before `sh` exits, so a child that called
`setsid()` and left the process group dies too. The sweep walks down from `$$`
and keeps a seen set, so a child that keeps spawning children cannot loop it
forever, and the agent's own chain is never signalled.

`kill_tree()` kills the process group led by the pid, and reports false when
the kill says "no such process": the pid was recycled, so the group is left
alone. `descendants()` reads `/proc/<pid>/task/<pid>/children`;
`sweep_tree()` is the Rust half of the kill, used after a Ctrl-C or a timeout.
`clipped()` cuts each stream at half the byte budget, on a char boundary.
### src/theme.rs — four-voice output printer

`Voice` names the four voices: `User`, `Think`, `Model` and `Shell`. `Theme`
holds one ANSI colour per voice, `Labels` one bold label per voice
(`Labels::label` maps a voice to its label).

`Printer` holds the theme, the labels and the voice that wrote last
(`open`). It exists so a voice never shares a line with another one: switching
voices closes the current line first. `write()` prints labelled text,
`unlabeled()` prints without a label (tool output under its `$ command`),
`newline()` starts a bare line, `close()` ends the current one.

`install()` stores the printer in a thread-local, and `write()`, `unlabeled()`,
`newline()`, `close()` and `note()` are the free functions every other module
calls; `note()` prints a dimmed annotation (elapsed time, exit status, round
counter, context size, errors).

### src/log.rs — plain-text session recorder

`Recorder` wraps the session file handle: `new()` creates the file under the
sessions dir, `append()` writes text best effort — a failing log never
interrupts the conversation. `printable()` strips colours and control chars,
keeping the whitespace a command prints as its own text -- space, tab, LF.

`sessions_root()` is `$HOME/.xabraw_sessions`, `session_name()` names a session
after its user and start time (`<user>-<yyyy_mm_dd_hh_mm_ss>-<pid>`), the same
name the temp dir uses. The thread-local `RECORDER` plus `install()` and
`write()` give the rest of the code a single logging call, so the mirror stays
next to the printer.

### src/prompt.rs — system prompt, compaction prompt, tasks

`SYSTEM_TEMPLATE` and `COMPACTION_TEMPLATE` are the bundled prompts, compiled
in with `include_str!`. `config_dir()` is `$HOME/.config/xabraw`, falling back
to `home/xabraw` when the config convention is missing.

`line()` builds the REPL prompt, `user path branch > `, reading the cwd and the
git branch again on every call so a branch switch shows up on the next prompt.
`short_path()` abbreviates the cwd relative to `~`, `branch()` reads the current
git branch.

`Vars` carries what the templates need beyond the paths — the model, the tool
limits and the version (`Vars::VERSION` from `CARGO_PKG_VERSION`), resolved from
the command line, so the prompt never lies about a limit the user changed.
`render()` substitutes `{{cwd}}`, `{{temp}}`, `{{config}}`, `{{tasks}}`,
`{{model}}`, `{{version}}`, `{{tool_timeout}}`, `{{max_tool_bytes}}` and
`{{max_tool_rounds}}`; `system()` and `compaction()` render the bundled
templates.

`tasks_dir()`, `task_names()` and `task_text()` are the tasks API: one `.txt`
file per task, the filename without extension being the name, listed and read
from disk every time, never cached. `task_text()` renders the file through
`render()`, so a task may use the same `{{vars}}` as the bundled prompts.

### src/editor.rs — external editor integration

`LineEditor` is the rustyline editor with the helper attached. `line_editor()`
binds Ctrl-E to `EditHandler`. `Request` wraps the line text the handler
queued; `queue()` is its thread-local store and `take_requests()` drains it,
which is how the REPL learns that Ctrl-E or Ctrl-C interrupted the readline.
`editor_command()` splits the `--editor` value (`None` when it is not set) and
`run_editor()` spawns it on a file and returns the edited text. `temp_file()`
builds a unique path per request: milliseconds alone collide between two
sessions started in the same millisecond, so the pid and an in-process counter
are part of the name.

### src/editor_helper.rs — rustyline completer

`EditorHelper` derives rustyline's `Helper`, `Highlighter` and `Validator` and
holds no state; its `Hinter` impl exists only to satisfy the trait bound.
`Command` is a completion candidate whose display and replacement are the same
text. `CommandCompleter` completes the `/...` subcommands from `COMMANDS`,
which must stay in step with the command arms of the REPL loop. task_names_at()
offers the task names after `/task `, read on every Tab, and returns the start
  of the typed word so rustyline replaces it instead of duplicating it. History
entries are never offered as completions; search stays on rustyline's Ctrl-R.

## Key design choices

- One tool, no duplication: `shell` covers reading (`cat`, `sed -n`, `grep`)
  and writing (`cat >`, `sed -i`, `tee`). Binary files reach the context only
  through unix tools (`file`, `strings`, `od`, `wc -c`), not a raw dump.
- No dedicated read/write tools on purpose: the user keeps total command of
  what exists. Every line was requested.
- `/` lines are commands, never prompts: `//` is the shell, and an unknown
  command only shows an error, so no inference is spent on a typo.
- Tool output is clipped and printable-only for the terminal; the model still
  sees the raw output in the tool message.
- Compaction keeps the head (system prompt) and tail (newest request) whole;
  only the middle is summarised.
- Ctrl-C interrupts both generation and tool calls: the child tree is killed
  and the turn ends gracefully.
- Session logs are best effort: a failure to write never interrupts the
  conversation.
- Retries only what an endpoint owes an answer to: send failures, 408,
  425, 429, 5xx and streams cut before `[DONE]`. A refusal that is the
  request's own fault (401, 403, 404, 400) ends the turn at once.
- The prompt states the model, the version and the tool limits it was built
  with, rendered from the resolved command line: it never lies about a limit
  the user changed.
