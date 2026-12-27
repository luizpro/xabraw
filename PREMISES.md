# Premises

Assertions the project holds: the source of truth for the implementation.
Every claim below is one the code has to keep.

## Tool execution

- The only tool advertised to the model is `shell`. There are no dedicated
  read or write tools on purpose.
- `shell` runs `sh -c <command>` and returns stdout, stderr, and exit status.
- Commands are killed after `--tool-timeout` (120s by default). On timeout,
  the call returns `error: shell killed after <n>s (timeout)` with status 124,
  preceded by whatever the command already printed, so partial output is kept.
- The kill takes the whole tree the command spawned — descendants included,
  `setsid()` ones too — and never the agent's own processes.
- Ctrl-C interrupts a running tool call: the child tree is killed and the turn
  ends with a `[tool call interrupted by user]` note and tool message.
- Tool output is clipped at `--max-tool-bytes` (16384 by default; `0` keeps it
  whole). Each stream (stdout, stderr) gets half the budget. The result never
  exceeds the budget: the truncation note is part of it.
- Every control char is stripped from terminal output except the whitespace
  the command prints as its own text -- space, tab, line breaks -- and the
  model sees the raw output in the tool message.
- Malformed JSON arguments come back to the model as an error naming the tool
  and the parse failure, instead of being silently read as an empty object.

## Conversation loop

- The loop is small: stream the answer, run the tools, feed the results back,
  repeat.
- A line starting with `/` is a REPL command: it is dispatched by name and
  never sent to the model, and `//` runs the rest of the line as a shell
  command. An unknown one (`/foo`) only shows an error; no inference is
  needed.
- One turn can have multiple tool-call rounds, up to `--max-tool-rounds`
  (512 by default).
- The conversation is printed in four voices: `user`, `think`, `model`, and
  `shell`. Each voice has its own ANSI colour and a bold label. A voice never
  shares a line with another one.
- The `$ command` line is printed as soon as the call arrives, before it runs,
  so a slow command does not look like a hung inference: the `$` is bold in
  the colour of the voice, the command itself only in that colour.
- Tool output arrives on a line of its own, unlabeled, as the command printed
  it -- every escape it sent dropped whole, so it carries no colours or
  artifacts -- followed by a bold note (red when the command did not exit 0)
  with the elapsed time and the round counter `2s 1/1`.
- The context size is the provider's own count of the prompt,
  `usage.prompt_tokens`: the one measure of the context the protocol offers,
  and its source of truth. The note after each completion prints it the way a
  size is printed (`12.35 kB` for 12345 of them -- the unit is the formatter's,
  the number tokens); a stream that carries no usage leaves the note without a
  size, never a byte count of the harness's own.
- A request that cannot be sent, is refused with a retryable status (408,
  425, 429, 5xx) or whose stream is cut before `[DONE]` is retried up
  to `--request-attempts` times (0 by default: no retry), waiting
  `--request-backoff` seconds (5 by default), doubled on each next attempt;
  one attempt lasts at most `--request-timeout` seconds (300 by default).
- A refusal that is the request's own fault (401, 403, 404, 400, …) ends the
  turn at once: retrying it only wastes the wait.
- Between attempts the user sees a dimmed note with the error, the wait and
  the attempt count.

## Compaction

- The endpoint is obliged to report the context window it holds. The metadata
  probe reads it, and the ceiling compaction aims at is that window unless
  `--max-context-tokens` states another. `--max-context-chars` (1048576 by
  default; `0` disables compaction) is what is left of an endpoint that does
  not report one.
- The head (system prompt) and tail (newest user message and everything after)
  are kept whole; only the middle is replaced by a summary.
- The summary is generated via the compaction prompt, which asks the model for
  one short paragraph stating the original task, decisions, established facts,
  failed attempts, and current state.
- Compaction is best effort: if the summary cannot be written, nothing is
  dropped and the user is told.

## Prompts

- The system prompt is bundled and written to `$HOME/.config/xabraw/` on first
  run. The user can edit it there to customise the agent.
- The compaction prompt works the same way.
- Both are plain text, compiled in with `include_str!` and seeded into the
  config dir on first run.
- The REPL prompt is `user path branch:status > `, rebuilt after every turn:
  the branch and the status are read again on every call.
- The bundled templates render `{{cwd}}`, `{{temp}}`, `{{config}}`, `{{tasks}}`,
  `{{model}}`, `{{version}}`, `{{tool_timeout}}`, `{{max_tool_bytes}}` and
  `{{max_tool_rounds}}` from the resolved command line -- except `{{model}}`,
  which is the name the endpoint answered with: the prompt never lies
  about a limit the user changed.

## Session logs

- Every session writes itself to
  `$HOME/.xabraw_sessions/<user>-<yyyy_mm_dd_hh_mm_ss>-<pid>.txt`, named after
  its start time.
- The log holds the conversation exactly as the user saw it (labels, voices,
  and notes included), with colours and control chars stripped out, except the
  whitespace the command prints as its own text -- space, tab, line breaks.
- The log is best effort; a failure to write it never interrupts the
  conversation.

## Tasks

- The REPL supports `/task <name>`, which sends a saved prompt to the
  conversation immediately.
- Each task is one `.txt` file in `$HOME/.config/xabraw/tasks/`. The filename
  without extension is the task name.
- To create a task, write the prompt into `<tasks>/<name>.txt`.
- A task is read from disk on every call and rendered like the bundled
  templates, so it may use the same `{{vars}}`.

## Editor

- The editor comes from `--editor` (`$EDITOR`), and `clap` resolves it: the
  value reaches the REPL through `Cli`, never read from `std::env` by hand.
- Ctrl-E in the REPL sends the current line to the editor in a temp file and
  re-loads the edited text into the prompt; without `--editor` (`$EDITOR`) it
  reports the error and keeps the line.
- `/review` in the REPL opens the last model reply (the newest one without
  tool calls) in the editor; the edited text becomes the prompt line, as
  Ctrl-E does. Without a previous reply, it says so.

## Command line

- Every environment variable is read by `clap`, through the option's `env`
  attribute: the environment is resolved by the parser, never read from
  `std::env` by hand in the code.
- `clap` is used with the derive macros: the `Cli` carries `#[derive(Parser)]`
  and every option carries `#[arg(...)]`, and `Command` carries
  `#[derive(Subcommand)]`. No hand-built command tree.
- Both premises are asserted in `src/main.rs` (`_premises`): the compiler
  checks that `Cli` implements `clap::Parser` and `Command`
  `clap::Subcommand`, which only the derive macros provide.
- The model name is the server's: the metadata the endpoint reports about
  itself is the source of truth, and `--model`/`XABRAW_MODEL` only states what
  to ask for. The name in the `/help` line, in `config`, in the label of the
  `model` voice and rendered in `{{model}}` is the one the server gave back,
  not the one typed.

## Dependencies

- Kept deliberately small: `clap` (CLI, with `env` support), `reqwest` (HTTP,
  SSE), `tokio` (runtime, `SIGINT`), `rustyline` (REPL, file history, editor
  keys), `colored` (output), `serde`/`serde_json` (payloads), `dirs` (home
  directory), `jiff` (tool elapsed time) and `humansize` (the context note).

## Philosophy

- The harness is power, in the political sense of the word. Whoever sits behind
  the terminal controls what the model reads, what it hides, what it pushes.
- The harness has to stay small enough for you to audit that with your own
  eyes.
- It is meant to be self-contained: no MCPs, no skills. An MCP is, at the end
  of the day, just a remote tool call with a layer of bureaucracy on top.
- This tool exists because none of the paid or open-source options out there
  let you interact properly with a terminal text editor.
- Less code and fewer features is always better. Software is naturally
  problematic: every extra line and every extra feature widens the surface for
  bugs and attacks. Auditability comes first, above convenience, polish or
  performance.
