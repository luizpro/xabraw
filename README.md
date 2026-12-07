# xabraw

A minimalist agent harness: a CLI that talks to any OpenAI-compatible
`chat/completions` endpoint, built for local models. It keeps the loop small —
stream the answer, run the tools, feed the results back, repeat.

## Build

```
cargo build --release
cargo install --path .
```

## Usage

```
xabraw                      # REPL
xabraw run "prompt"         # one turn, then exit
xabraw config               # resolved configuration
xabraw tool shell '{"command":"uname -a"}'   # run one tool locally
```

Every flag is also readable from the environment (clap `env` support):

| flag | env | default |
| --- | --- | --- |
| `--url` | `XABRAW_URL` | `http://localhost:8080/v1/chat/completions` |
| `--model` | `XABRAW_MODEL` | `swift-1.5-iq3_s` |
| `--api-key` | `XABRAW_API_KEY` | bearer token, off when absent |
| `--user` / `--pass` | `XABRAW_USER` / `XABRAW_PASS` | basic auth, off unless both are set |
| `--system` | `XABRAW_SYSTEM` | extra lines appended to the system prompt |
| `--temp-dir` | `XABRAW_TEMP_DIR` | `$HOME/xabraw/temp` |
| `--history` | `XABRAW_HISTORY` | `$HOME/xabraw/history` |
| `--max-tool-rounds` | `XABRAW_MAX_TOOL_ROUNDS` | `8` |
| `--max-tool-bytes` | `XABRAW_MAX_TOOL_BYTES` | `8000` (`0` = keep whole output) |
| `--max-tokens` | `XABRAW_MAX_TOKENS` | `2048` |
| `--max-context-chars` | `XABRAW_MAX_CONTEXT_CHARS` | `12000` (`0` = no folding) |
| `--no-stream` | `XABRAW_NO_STREAM` | streaming on |

## Tools

Only three, advertised to the model as functions:

- `read` — `{"path"}` returns a file's text. Binary files are refused with a
  hint to use `shell` with a unix tool (`strings`, `od`, `file`, …), so raw
  bytes never enter the context.
- `write` — `{"path", "content"}` writes a file, creating parent directories.
  A missing `content` is an error; it never writes an empty file by accident.
- `shell` — `{"command"}` runs `sh -c <command>` and returns stdout, stderr and the exit status.

Tool output is clipped at `--max-tool-bytes` (8000 by default). Malformed JSON
arguments come back to the model as an error naming the tool and the parse
failure, instead of being silently read as an empty object.

## Defaults

Tuned for simple tasks on a local endpoint with a small context, measured
against a live server (a realistic tool-heavy payload costs **≈ 2.5 characters
per token**; prose is closer to 4, numbered output closer to 1.3):

| knob | default | why |
| --- | --- | --- |
| `--max-context-chars` | `12000` | ≈ 4800 prompt tokens at 2.5 chars/token — fits an 8k context with room to answer |
| `--max-tokens` | `2048` | bounds one answer (thinking included); long dumps need it raised |
| `--max-tool-bytes` | `8000` | ≈ 3200 tokens per tool result, so one `read` cannot eat the whole context |
| `--max-tool-rounds` | `8` | enough for read → shell → write chains, stops runaway loops |

Prompt + answer budget is then ≈ 6900 tokens, safe on an 8k-context server. Raise
both numbers together for a 16k/32k context, e.g.
`XABRAW_MAX_CONTEXT_CHARS=40000 XABRAW_MAX_TOKENS=4096`. Set either to `0` to
remove that cap (`--max-tokens` is always sent; `0` is not a valid value there,
use a large number).

## Behavior

- **Thinking is shown.** Reasoning deltas (`reasoning`, `reasoning_content` or
  `thinking` in the stream, and the same keys in a non-streaming message) print
  live behind a dimmed `thinking: ` prefix, ahead of the answer, so a model
  that thinks for a minute never looks hung.
- **Tool traffic is visible.** Each call (`tool shell {"command":…}`) and each
  result go to stderr, clipped to 600 bytes with a `[+N bytes]` tail. Answer
  text goes to stdout and tool noise to stderr, so `xabraw run … > note.md`
  captures just the answer.
- **Ctrl+C interrupts generation.** While the answer streams, `SIGINT` stops
  the stream, prints `[generation interrupted]`, keeps the partial answer in
  the conversation and leaves the process to exit cleanly (status 0). At the
  prompt, Ctrl+C ends the REPL.
- **Tool rounds are bounded, not fatal.** When `--max-tool-rounds` runs out, the
  run prints `[tool round limit reached]`, answers the pending calls with that
  notice and returns to the prompt (status 0) instead of dying.
- **Truncation is announced.** If an answer stops at `--max-tokens` the run
  prints `[answer hit --max-tokens; raise it for long output]`; if the newest
  message alone is bigger than `--max-context-chars`, it prints
  `[context over budget: …]` instead of folding silently.
- **Context folding.** `--max-context-chars` (default `12000`) folds the
  conversation before each request: the system prompt and the newest message are
  always kept, older messages are dropped from the middle, leading orphan `tool`
  messages are removed, and a `[context folded: N …]` notice is printed. `0`
  keeps the whole conversation.
- **History.** The REPL persists its history with rustyline in
  `$HOME/xabraw/history`, and reloads it on start.
- **Temp files.** `$HOME/xabraw/temp` is created at startup and named in the
  system prompt, so the harness puts scratch files there instead of the
  working tree.
- **System prompt.** It tells the model to prefer unix tools (`sh`, `sed`,
  `awk`, `grep`, `rg`, `jq`, `find`, `xargs`, `sort`, `wc`, `git`, `curl`, …)
  over interpreted languages (`python`, `node`, `perl`, `ruby`, …) for
  intermediate tasks, and to compose small unix pipelines instead of scripts.

## Dependencies

Kept deliberately small: `clap` (CLI, with `env` support), `reqwest` (HTTP,
SSE), `tokio` (runtime, `SIGINT`), `rustyline` (REPL, file history), `colored`
(output), `serde`/`serde_json` (payloads), `dirs` (home directory).
