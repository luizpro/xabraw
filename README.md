> **Disclaimer:** the first version of this project is vibecoded — it will be
> human-revised in future releases. It is an MVP and the API is unstable.

# xabraw

A minimalist agent harness: a CLI that talks to any OpenAI-compatible
`chat/completions` endpoint, built for local models. It keeps the loop small —
stream the answer, run the tools, feed the results back, repeat.

## Demo

Seven clips, all recorded the same way: asciinema inside a tmux pane at
80x24, xabraw against a local model, every GIF rendered from the `.cast`
that sits next to it in [`demo/`](demo). Each cast opens with the plan
typed at the prompt and erased with Ctrl-U before the action runs, so you
read what is about to happen before it happens.

![xabraw answering a question](demo/hello.gif)

Two turns. The first asks what the harness does and is answered from the
session alone, no tool at all. The second asks for `uname -a`, and you see
the three things that make up a turn: the note above the request carrying
the context size, the elapsed time and the token rate; the `$ uname -a`
line, printed the moment the call arrives, before the command runs; and the
note under the output carrying the elapsed time, the exit status and the
round counter. The `think` voice in between is the model's own reasoning.

![xabraw editing the line with Ctrl-E and /review](demo/editor.gif)

Ctrl-E is the point of the tool. A short line is typed, then Ctrl-E hands it
to hx in a temp file: inside, the request is written out over six lines, the
draft is deleted again, and only the single line that survives comes back to
the prompt — a prompt the rustyline never sees broken over two lines.
`/review` does the same to the last reply instead of the line you typed. The
last segment relaunches under `env -u EDITOR`, where Ctrl-E can only report
`no editor: cannot edit the line` and leave the line where it was.

![xabraw listing its own commands and running a shell line](demo/commands.gif)

Every line the REPL answers itself, with no inference and no cost. `/help`
prints the commands, the editor, the history file and the limits; Tab
completes the commands; `// uname -a` and `// git status` run as shell lines;
a bare `//` reports its own usage; the up arrow brings a line back from the
history. Then the trap: `how many lines has prompts/system_prompt.txt?`
carries a `/` in the middle of the sentence and is a prompt, not a command —
only a line whose first non-blank characters are `/` is. It ends with an
unknown command, `/reset` and `/compact`.

![xabraw completing and running a saved task](demo/tasks.gif)

The agent records a task on itself with a heredoc, `// ls` shows the tasks
directory, Tab completes `/task k` into `kernel` and Enter sends it — a task
is a plain file under `<config>/tasks/`, read on every call. Then the two
ways a task goes wrong: a name that does not exist, and `/task` with no name,
which prints the usage and every available task.

![xabraw answering from the git history and the source](demo/rounds.gif)

One question, no guidance: what fixed the off-by-one in the round counter.
The agent digs on its own — the git log, the commit, the commit message, then
the line in the source — four tool rounds inside a single turn, each one
carrying its own counter in the note, and closes with the commit and the line
that changed.

![xabraw interrupting a call, timing out and clipping](demo/limits.gif)

The four walls, launched with `--max-tool-bytes 2048 --tool-timeout 5
--max-tool-rounds 2`. `run sleep 300` and then Ctrl-C: the tree dies, the
turn ends with `[tool call interrupted by user]`. `run sleep 30` dies at 5s
with `shell killed after 5s (timeout)` and status 124. `printf` with a TAB
and a bell shows that the terminal drops the control characters while the
model still sees the raw bytes. `seq 1 700` comes back clipped at 2048 bytes
with `… truncated`. And the last prompt asks for more rounds than the cap
allows.

![xabraw subcommands: config, prompt, tool, run, chat, cleanup](demo/cli.gif)

Everything that does not need a REPL: `config` prints the resolved
configuration as JSON, `prompt` prints the bundled system prompt with its
`{{vars}}` intact, `tool shell` runs a single tool from the command line —
and the second call passes broken JSON and gets an error naming the tool
instead of an empty object. `run` is one turn and exits, `chat` is a single
turn too, the session log under `~/.xabraw_sessions` is the conversation as
you saw it, and `cleanup` removes the session's temp files.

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
Ctrl+E does here: throws the line at --editor ($EDITOR) and reloads whatever
you wrote.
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

## Install

From crates.io, with a Rust toolchain:

```bash
cargo install xabraw
```

Or the AppImage, with no toolchain. It needs glibc 2.39 or newer and nothing
else: the only dependencies are libc, libm and libgcc_s from the host, and
the TLS roots are compiled in, so no CA bundle is read.

Or through the install script, which puts it on `~/.local/bin`:

```bash
curl -L https://raw.githubusercontent.com/luizpro/xabraw/main/install.sh | sh
```

Audit the script before running it: [install.sh](install.sh) in this
repository is the same file the URL serves.

```bash
curl -L https://raw.githubusercontent.com/luizpro/xabraw/main/install.sh
```

## Build

```bash
cargo build --release
cargo install --path .
```

## Docker

A Debian image with the harness and the redteam toolset:
`ghcr.io/luizpro/xabraw:0.0.22`:

```bash
# interactive session; --rm removes the container on exit
docker run --rm -it ghcr.io/luizpro/xabraw:0.0.22

# use vim as the editor inside the container
docker run --rm -it -e EDITOR=vim ghcr.io/luizpro/xabraw:0.0.22

# deepseek endpoint
docker run --rm -it \
  -e XABRAW_URL=https://api.deepseek.com/v1/chat/completions \
  -e XABRAW_API_KEY=sk-... \
  -e XABRAW_MODEL=deepseek-chat \
  ghcr.io/luizpro/xabraw:0.0.22

# local inference: host network so the container reaches localhost:8080
docker run --rm -it --network host \
  -e XABRAW_URL=http://127.0.0.1:8080/v1/chat/completions \
  -e XABRAW_MODEL=Qwen4-35B-A3B-Ultra.strata \
  ghcr.io/luizpro/xabraw:0.0.22
```

## Usage

```bash
xabraw                      # REPL
xabraw run "prompt"         # one turn, then exit
xabraw config               # resolved configuration, as JSON
xabraw chat "prompt"        # REPL; with a prompt, a single turn instead
xabraw cleanup [--all]       # delete this session's temp files (`--all`: every 
session)
xabraw prompt               # the bundled template system prompt (raw, 
`{{vars}}` intact)
xabraw tool shell '{"command":"uname -a"}'   # run one tool locally
```

The prompt shows the username, the working directory (relative to `~`) and the
current git branch: `username path branch >`, rebuilt after every turn.
The REPL understands six lines of its own: `/help`, `/reset` (drops the
conversation, keeps the system prompt), `/compact` (asks the model for a
summary of the middle of the conversation and keeps the system prompt),
`/task <name>` (sends the saved prompt `<config>/tasks/<name>.txt` to the
conversation immediately; Tab completes the task names), `/review` (opens the
last model reply in the editor; the edited text becomes the prompt line) and
`/exit`. A line whose first non-blank characters are `/` is a command; a line
whose first non-blank characters are `//` runs the rest of the line as a shell
command and prints its output, with no inference. A `/` anywhere else is part
of a prompt. An unknown subcommand only prints an error, with no inference.
A task file is read on every call and rendered, so a task may use the same
`{{vars}}` as the bundled prompts.
`Ctrl-E` sends the current line to the editor in a temp file and re-loads the
edited text into the prompt. Without `--editor` (`$EDITOR`) set, Ctrl-E reports
and the line is kept.

Every flag is also readable from the environment (clap `env` support):

| flag | env | default |
| --- | --- | --- |
| `--url` | `XABRAW_URL` | `http://127.0.0.1:8080/v1/chat/completions` |
| `--model` | `XABRAW_MODEL` | `Qwen4-35B-A3B-Ultra.strata` |
| `--api-key` | `XABRAW_API_KEY` | bearer token, off when absent |
| `--auth-user`, `--auth-pass` | `XABRAW_AUTH_USER`, `XABRAW_AUTH_PASS` | off 
unless set |
| `--color-user` | `XABRAW_COLOR_USER` | colour of the `user` voice; `green` |
| `--color-think` | `XABRAW_COLOR_THINK` | `think` voice colour; `magenta` |
| `--color-model` | `XABRAW_COLOR_MODEL` | `model` voice colour; `cyan` |
| `--color-shell` | `XABRAW_COLOR_SHELL` | `shell` voice colour; `yellow` |
| `--user` | `USER` (native) | prompt name (`user path branch >`) |
| `--system` | `XABRAW_SYSTEM` | extra lines appended to the system prompt |
| `--temp-dir` | `XABRAW_TEMP_DIR` | per-session subdir of the temp root |
| `--editor` | `EDITOR` | editor for `Ctrl-E` and `/review`; off when unset |
| `--max-tool-rounds` | `XABRAW_MAX_TOOL_ROUNDS` | `512` |
| `--max-tool-bytes` | `XABRAW_MAX_TOOL_BYTES` | `16384` (`0` = keep whole) |
| `--max-tokens` | `XABRAW_MAX_TOKENS` | `4096` completion tokens per request |
| `--tool-timeout` | `XABRAW_TOOL_TIMEOUT` | `120` seconds per tool call |
| `--max-context-chars` | `XABRAW_MAX_CONTEXT_CHARS` | `1048576` (`0` = none) |
| `--request-attempts` | `XABRAW_REQUEST_ATTEMPTS` | `0` (no retry) |
| `--request-timeout` | `XABRAW_REQUEST_TIMEOUT` | `300` seconds per attempt |
| `--request-backoff` | `XABRAW_REQUEST_BACKOFF` | `5` seconds, x2 per retry |

## Session logs

Every session writes itself to 
`$HOME/.xabraw_sessions/<user>-<yyyy_mm_dd_hh_mm_ss>-<pid>.txt`,
named after its start time: the conversation as the user saw it (labels, voices
and notes included), with the colours and every other control char stripped out,
with the LF a command prints as text kept, TAB among every other control char 
dropped.
The log is best effort; a failure to write it never interrupts the conversation.

## Tools

Only one, advertised to the model as a function:

- `shell` — `{"command"}` runs `sh -c <command>` and returns stdout, stderr and 
the exit status; the call is killed after `--tool-timeout` (120s by default) 
and comes back as `error: shell killed after <n>s (timeout)` with status 124; 
the kill takes the whole tree the command spawned -- descendants included, 
`setsid()` ones too -- and never the agent's own processes. Ctrl-C interrupts 
the call: the tree is killed and the turn ends with a `[tool call interrupted 
by user]` note.

There is no dedicated read or write tool on purpose: `cat`, `sed -n`, `grep`
cover reading and `cat >`, `sed -i`, `tee` cover writing. One tool, no
duplication, and binary files can only reach the context through a unix tool
(`file`, `strings`, `od`, `wc -c`) rather than a raw dump.

Tool output is clipped at `--max-tool-bytes` (16384 by default), shown with
only printable chars: control chars (bell, escapes, cursor moves) never reach
the LF a command prints as text kept, TAB among every other control char 
dropped,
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
size, the elapsed time and the completion rate in raw tokens per second
(`(9.57 kB, 312ms, 115 tok/s)`).

## FAQ

**How do I select between models?** Just command arguments, per invocation, e.g.
`xabraw --url https://api.deepseek.com/v1/chat/completions --model 
deepseek-chat --api-key sk-… "sum this file"`;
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
SSE), `tokio` (runtime, `SIGINT`), `rustyline` (REPL, file history, editor 
 keys), `colored`
(output), `serde`/`serde_json` (payloads), `dirs` (home directory), `jiff`
(elapsed time) and `humansize` (context size and completion rate notes).


## Prompts

The system prompt is bundled and written to the config directory on first run;
edit it there to customise the agent. The compaction prompt works the same way.

## Architecture and premises

- [ARCHITECTURE.md](ARCHITECTURE.md): overview and justification of each module
- [PREMISES.md](PREMISES.md): assertions the project holds, the source of truth
  for implementation
