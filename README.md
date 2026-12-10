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
xabraw prompt               # the resolved system prompt
xabraw tool shell '{"command":"uname -a"}'   # run one tool locally
```

The prompt shows the username: `username >`.
The REPL understands three lines of its own: `/help`, `/reset` (drops the
conversation, keeps the system prompt) and `/exit`. Every other line is a turn.
`Ctrl-E` sends the current line to an external editor (`$EDITOR`, helix `hx` by
default) in a temp file and re-loads the edited text into the prompt; `Ctrl-Q`
leaves the REPL.

Every flag is also readable from the environment (clap `env` support):

| flag | env | default |
| --- | --- | --- |
| `--url` | `XABRAW_URL` | `http://127.0.0.1:8080/v1/chat/completions` |
| `--model` | `XABRAW_MODEL` | `swift-1.5-iq3_s` |
| `--api-key` | `XABRAW_API_KEY` | bearer token, off when absent |
| `--auth-user` / `--auth-pass` | `XABRAW_AUTH_USER` / `XABRAW_AUTH_PASS` | basic auth, off unless both are set |
| `--user` | `USER` (native) | REPL prompt name (`username >`); default `user` |
| `--system` | `XABRAW_SYSTEM` | extra lines appended to the system prompt |
| `--temp-dir` | `XABRAW_TEMP_DIR` | `$HOME/.config/xabraw/temp` |
| `--history` | `XABRAW_HISTORY` | `$HOME/.config/xabraw/prompt_history.txt` |
| `--max-tool-rounds` | `XABRAW_MAX_TOOL_ROUNDS` | `512` |
| `--max-tool-bytes` | `XABRAW_MAX_TOOL_BYTES` | `16384` (`0` = keep whole output) |
| `--max-tokens` | `XABRAW_MAX_TOKENS` | `4096` |
| `--max-context-chars` | `XABRAW_MAX_CONTEXT_CHARS` | `1048576` (`0` = no compaction; assumes a 256k-context provider) |
| `--no-stream` | `XABRAW_NO_STREAM` | streaming on |

## Example config: DeepSeek

Any OpenAI-compatible endpoint works; DeepSeek needs the URL, a model name and
a bearer token. Put the token in the environment, not on the command line:

```
export DEEPSEEK_API_KEY=sk-…
alias xdabraw='XABRAW_URL=https://api.deepseek.com/v1/chat/completions \
  XABRAW_MODEL=deepseek-chat XABRAW_API_KEY="$DEEPSEEK_API_KEY" xabraw'
```

`deepseek-chat` is the cheap one; `deepseek-reasoner` thinks before answering,
which is worth the tokens on hard tasks and not on simple ones.

```
xdabraw run "read src/tools.rs and list the tools it exposes"
xdabraw --max-context-chars 200000 --max-tokens 8000   # raise for the reasoner
```

## Tools

Only one, advertised to the model as a function:

- `shell` — `{"command"}` runs `sh -c <command>` and returns stdout, stderr and the exit status.

There is no dedicated read or write tool on purpose: `cat`, `sed -n`, `grep`
cover reading and `cat >`, `sed -i`, `tee` cover writing. One tool, no
duplication, and binary files can only reach the context through a unix tool
(`file`, `strings`, `od`, `wc -c`) rather than a raw dump.

Tool output is clipped at `--max-tool-bytes` (16384 by default). Malformed JSON
arguments come back to the model as an error naming the tool and the parse
failure, instead of being silently read as an empty object.

## Defaults

Tuned for simple tasks on a local endpoint with a small context, measured
against a live server (a realistic tool-heavy payload costs **≈ 2.5 characters
per token**; prose is closer to 4, numbered output closer to 1.3):

| knob | default | why |
| --- | --- | --- |
| `--max-context-chars` | `65536` | ≈ 26k prompt tokens at 2.5 chars/token — fits a 32k context, trivial on larger servers |
| `--max-tokens` | `4096` | bounds one answer (thinking included); long dumps need it raised |
| `--max-tool-bytes` | `16384` | ≈ 6.5k tokens per tool result, so a `cat` keeps whole small source files |
| `--max-tool-rounds` | `32` | room for long shell chains, stops runaway loops |

Prompt + answer budget is then ≈ 30k tokens, safe on a 32k-context server and
small on this instance's 262k one. Lower both numbers together for smaller
contexts, e.g. `XABRAW_MAX_CONTEXT_CHARS=12000 XABRAW_MAX_TOKENS=2048`. Set
either to `0` to remove that cap (`--max-tokens` is always sent; `0` is not a
valid value there, use a large number).

## Behavior

- **Traffic is color-coded and labeled.** Reasoning streams
  behind a magenta `think:` label, the answer
  prints in cyan behind the model name (`swift-1.5-iq3_s: `), tool calls go to
  stderr in yellow as `$ command` and their output dimmed underneath, with the
  elapsed time and exit status in dimmed `(0.42s, exit 0)` after the last line.
  A silent model prints `[empty output]`. Answer text goes to
  stdout and tool noise to stderr, so `xabraw run … > note.md` captures just
  the answer.
- **Thinking is shown.** Reasoning deltas (`reasoning`, `reasoning_content` or
  `thinking` in the stream, and the same keys in a non-streaming message) print
  live behind the magenta `think:` prefix, ahead of the answer, so a model
  that thinks for a minute never looks hung.
- **Tool traffic is visible.** Each call echoes as `$ command` on stderr (the
  `command` argument, never the JSON), the whole result follows dimmed, clipped
  to `--max-tool-bytes`, and an `(Ns, exit N)` line closes the call.
- **Ctrl+C interrupts generation.** While the answer streams, `SIGINT` stops
  the stream, prints `[generation interrupted]`, keeps the partial answer in
  the conversation and leaves the process to exit cleanly (status 0). At the
  prompt, Ctrl+C or Ctrl-Q leaves the REPL.
- **Tool rounds are bounded, not fatal.** When `--max-tool-rounds` runs out, the
  run prints `[tool round limit reached]`, answers the pending calls with that
  notice and returns to the prompt (status 0) instead of dying.
- **Truncation is announced.** If an answer stops at `--max-tokens` the run
  prints `[answer hit --max-tokens; raise it for long output]`; if the head and
  the newest request alone still exceed `--max-context-chars`, it prints
  `[context over budget: …]` instead of compacting silently.
- **Context compaction.** `--max-context-chars` (default `1048576`) compacts the
  conversation before each request when it nears the budget: the initial system
  prompt and the newest user request onward are kept verbatim (so the current
  turn's tool results survive), everything between them is dropped and replaced
  by a one-line `[context compacted: N …]` notice. The instruction it follows
  lives in its own prompt file,
  [`compaction_prompt.txt`](prompts/compaction_prompt.txt), loaded with
  `include_str!` in `src/prompt.rs`. `0` keeps the whole
  conversation.
- **History.** The REPL persists its history with rustyline in
  `$HOME/.config/xabraw/prompt_history.txt`, and reloads it on start.
- **Temp files.** `$HOME/.config/xabraw/temp` is created at startup and named in the
  system prompt, so the harness puts scratch files there instead of the
  working tree.
- **System prompt.** It tells the model to prefer unix tools (`sh`, `sed`,
  `awk`, `grep`, `rg`, `jq`, `find`, `xargs`, `sort`, `wc`, `git`, `curl`, …)
  over interpreted languages (`python`, `node`, `perl`, `ruby`, …) for
  intermediate tasks, and to compose small unix pipelines instead of scripts.
  `shell` is the only tool: no separate read/write, since `cat`, `sed`, `grep`
  and `tee` already do that job. It lives in its own text file,
  [`system_prompt.txt`](prompts/system_prompt.txt), compiled in with
  `include_str!` in `src/prompt.rs`.

- **Prompt files.** On first run the config dir `$HOME/.config/xabraw/` is created and
  seeded with the two prompt files below, used as-is afterwards (edit them
  freely); xabraw never rewrites them unless you delete them. The system prompt
  itself tells the model that changes may only be made on the user's explicit
  request. Audit them here:
  [`system_prompt.txt`](prompts/system_prompt.txt) and
  [`compaction_prompt.txt`](prompts/compaction_prompt.txt).

## FAQ

**How do I select between models?** Command line arguments, per invocation:
`xabraw --url … --model … --api-key …`. Every flag also reads from the
environment, so if you use one provider all the time, alias it in your
`.bashrc` (see the DeepSeek example above) and stop typing it.

**How do I sandbox it?** Run it as a dedicated unprivileged user — create one,
drop unnecessary permissions, and launch xabraw from that account. The model
gets `sh -c` and nothing else, so the boundary is that user and nothing more.

**How do I do multiple tasks?** Multiple instances of xabraw, one per task, in
different working directories; use tmux or any other multiplexer to keep them
all on screen.

## Dependencies


Kept deliberately small: `clap` (CLI, with `env` support), `reqwest` (HTTP,
SSE), `tokio` (runtime, `SIGINT`), `rustyline` (REPL, file history, editor keys), `colored`
(output), `serde`/`serde_json` (payloads), `dirs` (home directory).
