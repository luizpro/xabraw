# Architecture

## Overview

xabraw is a minimal agent harness: a CLI that talks to any OpenAI-compatible
`/chat/completions` endpoint. It keeps the loop small — stream the answer, run
the tools, feed the results back, repeat. One tool, `shell`, advertised to the
model as a function. No MCPs, no skills, no dedicated read/write tools: reading
and writing happen through unix tools invoked via the shell.

The design goal is auditability. Every line in the binary was requested; the
harness stays small enough to review by eye.

## Diagram

```
┌─────────────┐
│   User      │
└──────┬──────┘
       │ REPL / run
       ▼
┌─────────────────────────────────────────┐
│  main.rs                                │
│  ┌────────┐      ┌──────────────────┐   │
│  │  Cli   │─────▶│  TurnConfig      │   │
│  └────────┘      └──────────────────┘   │
│       │                    │            │
│       ▼                    ▼            │
│  ┌────────────────────────────────────┐ │
│  │  turn() loop                       │ │
│  │  1. compact() if over budget       │ │
│  │  2. ep.completion() (retry)────┼─┼──▶ client.rs (SSE stream) │
│  │  3. push assistant message         │ │           │
│  │  4. for each tool call:            │ │           ▼
│  │     - print $ command              │ │    ┌─────────────┐
│  │     - tools::exec() ───────────────┼─┼──▶│  OpenAI     │
│  │     - clip output (LF only)        │ │    │  endpoint   │
│  │     - push tool message            │ │    └─────────────┘
│  │     - note (elapsed, exit, round)  │ │
│  │  5. repeat until no calls or limit │ │
│  └────────────────────────────────────┘ │
│       │                    │            │
│       ▼                    ▼            │
│  ┌──────────┐         ┌──────────┐      │
│  │ theme.rs │         │ log.rs   │      │
│  │ 4 voices │         │ session  │      │
│  └──────────┘         └──────────┘      │
│                                         │
│  tools.rs: shell only, sh -c, tree kill │
│  editor.rs: Ctrl-E external editor      │
│  prompt.rs: prompts, Vars, tasks        │
└─────────────────────────────────────────┘
```

## Modules

### src/main.rs — entry point, CLI, REPL, turn loop

The `cli!` macro declares the whole `Cli` struct from one table: each option
maps to a field, a `--flag`, and an `XABRAW_*` environment variable, with
optional defaults. This keeps flag definitions and their env counterparts in a
single place.

`Command` is the subcommand enum: `chat` (REPL or single turn), `run` (one
turn, then exit), `config` (print resolved configuration as JSON), `prompt`
(print the bundled system template raw), `tool` (run one tool locally), and
`cleanup` (delete temp files).

`turn()` drives one conversation turn: it calls the endpoint, pushes the
assistant message, then loops through tool calls. Each tool call prints its
`$ command` line before execution, runs via `tools::exec`, clips the output to
printable characters (LF kept, other control chars dropped), and feeds the
result back as a `tool` message. Ctrl-C during a tool call interrupts it: the
child tree is killed and the turn ends with a `[tool call interrupted by user]`
note.

`repl()` runs the interactive loop via rustyline. It understands six commands:
`/help`, `/reset` (drop conversation, keep system prompt), `/compact` (force
compaction), `/task <name>` (send a saved prompt), `/review` (open the last
model reply in `$EDITOR`; the edited text becomes the prompt line, as Ctrl-E
does), and `/exit`. Ctrl-E sends the current line to `$EDITOR` in a temp file;
without `$EDITOR`, it reports the error and the line is kept.

`compact()` folds the middle of the conversation into a summary when it exceeds
`--max-context-chars`. The head (system prompt) and tail (newest user message
and everything after) are kept whole; only the middle is replaced by a summary
generated via the compaction prompt.

`TurnConfig` bundles the limits and flags shared by a turn: rounds, max chars,
max bytes, timeout, the prompt `Vars` (model, limits, version), and the temp
directory.

### src/client.rs — HTTP client, SSE streaming, Ctrl-C

`Endpoint` holds the URL, model name, optional auth (bearer token or basic
auth) and a `Retry` policy: attempts after the first, the per-attempt timeout
and the first backoff wait (doubled on each retry). `completion()` retries
while the endpoint is unavailable; `attempt()` sends one request and streams
the SSE response, parsing `delta` objects into a `Reply` struct with content,
reasoning, tool calls, and interrupted/truncated flags.

`drain()` parses the SSE buffer line by line, extracting `data:` lines and
feeding them to the reply. Tool call deltas are parsed by position (index), not
appended, so parallel calls stay separate.

Ctrl-C is caught via `tokio::signal::ctrl_c()` inside a `tokio::select!`: the
generation stops, `interrupted` is set, and the partial reply is returned. The
caller pushes a `[generation interrupted by user]` message and breaks.

A failed attempt comes back as a `Failure`: the message plus whether the
endpoint would answer differently if asked again. Send failures, retryable
statuses (408, 409, 425, 429, 5xx) and streams cut before `[DONE]` are worth
retrying; 401, 403, 404, 400 and friends end the turn at once. Between
attempts the user sees a dimmed note with the wait and the attempt count;
`human_wait()` formats the wait. `retryable()` classifies the status.
`clipped()` shortens long text for display.

### src/tools.rs — shell tool execution, process tree management

The only tool advertised to the model is `shell`: it runs `sh -c <command>` and
returns stdout, stderr, and exit status. The command is wrapped in a guard that
sweeps descendants through `/proc` before exiting, so `setsid()` children are
killed too.

`exec()` returns a `ShellResult` enum: `Completed(String, i32)` for normal
completion or timeout, `Interrupted` for Ctrl-C. The shell call runs inside a
`tokio::select!` with `tokio::signal::ctrl_c()`: on interrupt, the child tree
is killed and `Interrupted` is returned.

`kill_tree()` sends SIGKILL to the process group. `descendants()` reads
`/proc/<pid>/task/<pid>/children` to find child pids. `sweep_tree()` walks down
the tree level by level, killing each set found, so grandchildren and deeper
descendants are caught.

Output is clipped at `--max-tool-bytes` (16384 by default; `0` keeps it whole).
Each stream (stdout, stderr) gets half the budget. Control chars are stripped
from terminal output (LF kept), but the model sees the raw output in the tool
message.

Timeout is `--tool-timeout` (120s by default). On timeout, the call returns
`error: shell killed after <n>s (timeout)` with status 124.

### src/theme.rs — four-voice output printer

The conversation is printed in four voices: `user`, `think`, `model`, and
`shell`. Each voice has its own ANSI colour (`--color-*` flags) and a bold
label. A voice never shares a line with another one.

`Printer` holds the colours and labels. `write()` prints labelled text,
`unlabeled()` prints without a label (for tool output under its `$ command`
input), `newline()` starts a bare line, `close()` ends the current line, and
`note()` prints a dimmed annotation (elapsed time, exit status, round counter,
context size).

The `$ command` line is printed as soon as the call arrives, before it runs, so
a slow command does not look like a hung inference. Tool output arrives
unlabeled, followed by a note with elapsed time, exit status, and round counter
`(2s, exit 0, 1/3)`.

### src/log.rs — plain-text session recorder

Every session writes itself to
`$HOME/.xabraw_sessions/<user>-<start time>-<pid>.txt`
named after its start time. The log holds the conversation exactly as the user
saw it: labels, voices, and notes included, with colours and control chars
stripped out (LF kept, TAB dropped). The log is best effort; a failure to write
it never interrupts the conversation.

`Recorder` wraps a file handle. `install()` sets it up, `write()` appends text.

### src/prompt.rs — system prompt, compaction prompt, tasks

The system prompt is bundled via `include_str!("../prompts/system_prompt.txt")`
and written to `$HOME/.config/xabraw/` on first run. The user can edit it there
to customise the agent. The compaction prompt works the same way.

`Vars` carries what the templates need beyond the paths: the model in use, the
tool limits and the version, resolved from the command line, so the prompt
never lies about a limit the user changed. `render()` substitutes the template
variables (`{{cwd}}`, `{{temp}}`, `{{config}}`, `{{tasks}}`, `{{model}}`,
`{{version}}`, `{{tool_timeout}}`, `{{max_tool_bytes}}`, `{{max_tool_rounds}}`)
with runtime values. `line()` builds the REPL prompt: `username path branch >`,
rebuilt after every turn.

`tasks_dir()` points to `$HOME/.config/xabraw/tasks/`. Each task is one `.txt`
file; the filename without extension is the task name. `task_names()` lists
them, `task_text()` reads one.

### src/editor.rs — external editor integration

Ctrl-E in the REPL sends the current line to `$EDITOR`. `Request` wraps the
line text. `queue()` holds pending edit requests. `run_editor()` spawns the
editor on a temp file and returns the edited text. `temp_file()` creates a
unique path under the session's temp dir.

### src/editor_helper.rs — rustyline completer

`EditorHelper` implements rustyline's `Helper` trait. It provides command
completion for the REPL commands (`/exit`, `/reset`, `/compact`, `/help`,
`/task`) and task-name completion after `/task `. `CommandCompleter` is the
completer struct.

## Key design choices

- One tool, no duplication: `shell` covers reading (`cat`, `sed -n`, `grep`)
  and writing (`cat >`, `sed -i`, `tee`). Binary files reach the context only
  through unix tools (`file`, `strings`, `od`, `wc -c`), not a raw dump.
- No dedicated read/write tools on purpose: the user keeps total command of
  what exists. Every line was requested.
- Tool output is clipped and printable-only for the terminal; the model still
  sees the raw output in the tool message.
- Compaction keeps the head (system prompt) and tail (newest request) whole;
  only the middle is summarised.
- Ctrl-C interrupts both generation and tool calls: the child tree is killed
  and the turn ends gracefully.
- Session logs are best effort: a failure to write never interrupts the
  conversation.
- Retries only what an endpoint owes an answer to: send failures, 408, 409,
  425, 429, 5xx and streams cut before `[DONE]`. A refusal that is the
  request's own fault (401, 403, 404, 400) ends the turn at once.
- The prompt states the model, the version and the tool limits it was built
  with, rendered from the resolved command line: it never lies about a limit
  the user changed.
