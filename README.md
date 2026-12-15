> **Disclaimer:** the first version of this project is vibecoded — it will be
> human-revised in future releases. It is an MVP and the API is unstable.

# xabraw

A minimalist agent harness: a CLI that talks to any OpenAI-compatible
`chat/completions` endpoint, built for local models. It keeps the loop small —
stream the answer, run the tools, feed the results back, repeat.

## Motivation and philosophy

A harness is power, in the political sense of the word. Whoever sits behind
the terminal controls what the model reads, what it hides, what it pushes.
So the harness has to stay small enough for you to audit that with your own
eyes.

It is meant to be self-contained: no MCPs, no skills. An MCP is, at the end
of the day, just a remote toolcall with a layer of bureaucracy on top. If you
want an integration, drop an executable on your PATH and that's it.

This tool exists because none of the paid or open-source options out there
let you interact properly with a terminal text editor. Write a prompt, stop,
edit it the way you know how to edit, and only then send it. That's what
Ctrl+E does here: throws the line at $EDITOR and reloads whatever you wrote.
Sounds like a detail; it is the detail.

And it's a tool for people who care about the process. That's why the default
is unix tools and pipes, why the whole thinking is in your face as it
happens, and why there will never be a toolcall other than shell. One. The
rest, unix already solves.

## Prompts

- [`prompts/system_prompt.txt`](prompts/system_prompt.txt) — default system
  prompt.
- [`prompts/compaction_prompt.txt`](prompts/compaction_prompt.txt) — the
  compaction instruction.

Both are plain text, compiled in with `include_str!` in `src/prompt.rs`, and
seeded into `$HOME/.config/xabraw/` on first run.

## Dogfooding

xabraw was used to implement xabraw: this harness, its prompts and this very
README were built with xabraw running against a local endpoint, shell-only.
That is also where most of the defaults above came from — each knob was tuned
by watching the harness work on itself, tool rounds, clipping, compaction and
all.

Install from git with a single command (for a private repo, inline user and password):

```
cargo install --git https://USER:PASSWORD@git.luiz.pro/xabraw/xabraw
```

## Build

```
cargo build --release
cargo install --path .
```

## Usage

```
xabraw                      # REPL
xabraw run "prompt"         # one turn, then exit
xabraw config               # resolved configuration, as JSON
xabraw chat "prompt"        # REPL; with a prompt, a single turn instead
xabraw cleanup [--all]       # delete this session's temp files (`--all`: every session)
xabraw prompt               # the bundled template system prompt (raw, `{{vars}}` intact)
xabraw tool shell '{"command":"uname -a"}'   # run one tool locally
```

The prompt shows the username, the working directory (relative to `~`) and the
current git branch: `username path branch >`, rebuilt after every turn.
The REPL understands five lines of its own: `/help`, `/reset` (drops the
conversation, keeps the system prompt), `/compact` (asks the model for a
summary of the middle of the conversation and keeps the system prompt),
`/task <name>` (sends the saved prompt `<config>/tasks/<name>.txt` to the
conversation immediately; Tab completes the task names) and `/exit`.
`Ctrl-E` sends the current line to `$EDITOR` in a temp file and re-loads the
edited text into the prompt. Without `$EDITOR` set, Ctrl-E reports the error and the line is kept.

Every flag is also readable from the environment (clap `env` support):

| flag | env | default |
| --- | --- | --- |
| `--url` | `XABRAW_URL` | `http://127.0.0.1:8080/v1/chat/completions` |
| `--model` | `XABRAW_MODEL` | `Qwen4-35B-A3B-Ultra.strata` |
| `--api-key` | `XABRAW_API_KEY` | bearer token, off when absent |
| `--auth-user` / `--auth-pass` | `XABRAW_AUTH_USER` / `XABRAW_AUTH_PASS` | basic auth, off unless both are set |
| `--color-user` | `XABRAW_COLOR_USER` | ANSI colour of the `user` voice; `green` |
| `--color-think` | `XABRAW_COLOR_THINK` | ANSI colour of the `think` voice; `magenta` |
| `--color-model` | `XABRAW_COLOR_MODEL` | ANSI colour of the `model` voice; `cyan` |
| `--color-shell` | `XABRAW_COLOR_SHELL` | ANSI colour of the `shell` voice; `yellow` |
| `--user` | `USER` (native) | REPL prompt name (`username path branch >`); default `user` |
| `--system` | `XABRAW_SYSTEM` | extra lines appended to the system prompt |
| `--temp-dir` | `XABRAW_TEMP_DIR` | `$HOME/.xabraw_temp_files`, subdivided per session in a `<user>-<start time>` subdir |
| `--history` | `XABRAW_HISTORY` | `$HOME/.config/xabraw/prompt_history.txt` |
| `--max-tool-rounds` | `XABRAW_MAX_TOOL_ROUNDS` | `512` |
| `--max-tool-bytes` | `XABRAW_MAX_TOOL_BYTES` | `16384` (`0` = keep whole output; stdout and stderr each get half) |
| `--tool-timeout` | `XABRAW_TOOL_TIMEOUT` | `120` (seconds a tool call may run before it is killed) |
| `--max-context-chars` | `XABRAW_MAX_CONTEXT_CHARS` | `1048576` (`0` = no automatic compaction; assumes a 256k-context provider) |

## Session logs

Every session writes itself to `$HOME/.xabraw_sessions/<user>-<yyyy_mm_dd_hh_mm_ss>-<pid>.txt`,
named after its start time: the conversation as the user saw it (labels, voices
and notes included), with the colours and every other control char stripped out,
with the LF a command prints as text kept, TAB among every other control char dropped.
The log is best effort; a failure to write it never interrupts the conversation.

## Tools

Only one, advertised to the model as a function:

- `shell` — `{"command"}` runs `sh -c <command>` and returns stdout, stderr and the exit status; the call is killed after `--tool-timeout` (120s by default) and comes back as `error: shell killed after <n>s (timeout)` with status 124; the kill takes the whole tree the command spawned -- descendants included, `setsid()` ones too -- and never the agent's own processes. Ctrl-C interrupts the call: the tree is killed and the turn ends with a `[tool call interrupted by user]` note.

There is no dedicated read or write tool on purpose: `cat`, `sed -n`, `grep`
cover reading and `cat >`, `sed -i`, `tee` cover writing. One tool, no
duplication, and binary files can only reach the context through a unix tool
(`file`, `strings`, `od`, `wc -c`) rather than a raw dump.

Tool output is clipped at `--max-tool-bytes` (16384 by default), shown with
only printable chars: control chars (bell, escapes, cursor moves) never reach
the LF a command prints as text kept, TAB among every other control char dropped,
though the model still sees the raw output.

Malformed JSON arguments come back to the model as an error naming the
tool and the parse failure, instead of being silently read as an empty
object.

## Output

The conversation is printed in four voices — `user`, `think`, `model` and
`shell` — each with its own ANSI colour (`--color-*`) and a bold label; a voice
never shares a line with another one. The `$ command` line is printed as soon
as the call arrives, before it runs, so a slow command never looks like a hung
inference. Tool output arrives unlabeled (the `$`
only marks the command, never what it printed), followed by a note with the
friendly elapsed time, the exit status and the round counter
(`(2s, exit 0, 1/3)`). Before each request, a note carries the current context
size in human-readable units.

## FAQ

**How do I select between models?** Just command arguments, per invocation, e.g.
`xabraw --url https://api.deepseek.com/v1/chat/completions --model deepseek-chat --api-key sk-… "sum this file"`;
use an alias in your `.bashrc` if you are tired of typing it.

**How do I sandbox it?** Run it as a dedicated unprivileged user — create one,
drop unnecessary permissions, and launch xabraw from that account. The model
gets `sh -c` and nothing else, so the boundary is that user and nothing more. A
throwaway Docker container works too, if you prefer that.

**How do I do multiple tasks?** Multiple instances of xabraw, one per task, in
different working directories; use tmux or any other multiplexer to keep them
all on screen.

**How do I see usage and money spent?** Just use the provider monitor.

## Dependencies


Kept deliberately small: `clap` (CLI, with `env` support), `reqwest` (HTTP,
SSE), `tokio` (runtime, `SIGINT`), `rustyline` (REPL, file history, editor keys), `colored`
(output), `serde`/`serde_json` (payloads), `dirs` (home directory), `jiff` (tool
elapsed time) and `humansize` (context size note).


## Prompts

The system prompt is bundled and written to the config directory on first run;
edit it there to customise the agent. The compaction prompt works the same way.

## Architecture and premises

- [ARCHITECTURE.md](ARCHITECTURE.md): overview and justification of each module
- [PREMISES.md](PREMISES.md): assertions the project holds, source of truth for implementation
