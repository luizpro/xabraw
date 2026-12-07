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
| `--no-stream` | `XABRAW_NO_STREAM` | streaming on |

## Tools

Only three, advertised to the model as functions:

- `read` — `{"path"}` returns a file's text.
- `write` — `{"path", "content"}` writes a file, creating parent directories.
- `shell` — `{"command"}` runs `sh -c <command>` and returns stdout, stderr and the exit status.

Output is clipped at 20 000 bytes.

## Behavior

- **Ctrl+C interrupts generation.** While the answer streams, `SIGINT` stops
  the stream, prints `[generation interrupted]`, keeps the partial answer in
  the conversation and leaves the process to exit cleanly (status 0). At the
  prompt, Ctrl+C ends the REPL.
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
