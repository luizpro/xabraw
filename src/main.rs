mod client;
mod editor;
mod editor_helper;
mod log;
mod prompt;
mod theme;
mod tools;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use colored::Colorize;
use rustyline::error::ReadlineError;
use serde_json::{Value, json};

use client::Endpoint;
use jiff::{SignedDuration, fmt::friendly::SpanPrinter};
static PRINTER: SpanPrinter = SpanPrinter::new();
use theme::{Theme, Voice};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
/// Colour names accepted by the `--color-*` options: plain ANSI colours.
const COLORS: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];
/// The whole `Cli` from one table: each option is `field: type, "--flag",
/// "ENV" [, default = "..."] [, extra = attr]`. The four `--color-*` options
/// and their defaults are set here, in a single place.
macro_rules! cli {
    ($(
        $(#[doc = $doc:literal])*
        $field:ident: $ty:ty, $long:literal, $env:literal
        $(, default = $default_val:literal)?
        $(, extra = $extra_arg:tt = $extra_val:expr)?
    ;)* ) => {
        #[derive(Parser)]
        #[command(
            name = "xabraw",
            version,
            about = "Minimalist agent harness for OpenAI-compatible endpoints"
        )]
        struct Cli {
            $(
                $(#[doc = $doc])*
                #[arg(
                    global = true,
                    long = $long,
                    env = $env,
                    $(default_value = $default_val,)?
                    $($extra_arg = $extra_val,)?
                )]
                $field: $ty,
            )*
            #[command(subcommand)]
            command: Option<Command>,
        }
    };
}

cli! {
    /// Endpoint URL.
    url: String, "url", "XABRAW_URL", default = "http://127.0.0.1:8080/v1/chat/completions";
    /// Model name.
    model: String, "model", "XABRAW_MODEL", default = "Qwen4-35B-A3B-Ultra.strata";
    /// Bearer token.
    api_key: Option<String>, "api-key", "XABRAW_API_KEY";
    /// Username shown in the REPL prompt (`username >`).
    user: String, "user", "USER", default = "user";
    /// ANSI colour of the `user` voice.
    color_user: String, "color-user", "XABRAW_COLOR_USER", default = "green";
    /// ANSI colour of the `think` voice.
    color_think: String, "color-think", "XABRAW_COLOR_THINK", default = "magenta";
    /// ANSI colour of the `model` voice.
    color_model: String, "color-model", "XABRAW_COLOR_MODEL", default = "cyan";
    /// ANSI colour of the `shell` voice.
    color_shell: String, "color-shell", "XABRAW_COLOR_SHELL", default = "yellow";
    /// Basic auth user.
    auth_user: Option<String>, "auth-user", "XABRAW_AUTH_USER";
    /// Basic auth password.
    auth_pass: Option<String>, "auth-pass", "XABRAW_AUTH_PASS";
    /// Editor for Ctrl-E and /review; $EDITOR is the fallback.
    editor: Option<String>, "editor", "EDITOR";
    /// Extra system prompt lines.
    system: Vec<String>, "system", "XABRAW_SYSTEM", extra = num_args = 1;
    /// Temp directory.
    temp_dir: String, "temp-dir", "XABRAW_TEMP_DIR", extra = default_value_t = temp_dir_default();
    /// Prompt history file.
    history: Option<PathBuf>, "history", "XABRAW_HISTORY";
    /// Maximum tool-call rounds per turn.
    max_tool_rounds: usize, "max-tool-rounds", "XABRAW_MAX_TOOL_ROUNDS", default = "512";
    /// Bytes of tool output kept per call (0 keeps it whole).
    max_tool_bytes: usize, "max-tool-bytes", "XABRAW_MAX_TOOL_BYTES", extra = default_value_t = tools::MAX_OUTPUT;
    /// Seconds a tool call may run before it is killed.
    tool_timeout: u64, "tool-timeout", "XABRAW_TOOL_TIMEOUT", extra = default_value_t = tools::TOOL_TIMEOUT_SECS;
    /// Maximum completion tokens per request.
    max_tokens: usize, "max-tokens", "XABRAW_MAX_TOKENS", default = "4096";
    /// Fold the conversation to this many characters before each request (0 keeps
    /// it whole); the ceiling of an endpoint that reports no window.
    max_context_chars: usize, "max-context-chars", "XABRAW_MAX_CONTEXT_CHARS", default = "1048576";
    /// Fold the conversation to this many tokens before each request, on the count the
    /// endpoint itself gives (0: the ceiling is the window the endpoint reports).
    max_context_tokens: usize, "max-context-tokens", "XABRAW_MAX_CONTEXT_TOKENS", default = "0";
    /// Attempts after the first when the endpoint is unavailable (0: no retry).
    request_attempts: usize, "request-attempts", "XABRAW_REQUEST_ATTEMPTS", default = "0";
    /// Seconds one request may take before it is given up on and retried.
    request_timeout: u64, "request-timeout", "XABRAW_REQUEST_TIMEOUT", default = "300";
    /// Seconds to wait before the first retry; each next wait is double.
    request_backoff: u64, "request-backoff", "XABRAW_REQUEST_BACKOFF", default = "5";
}
#[derive(Subcommand)]
enum Command {
    /// REPL; with a prompt, a single turn instead.
    Chat { prompt: Vec<String> },
    /// One turn, then exit.
    Run { prompt: Vec<String> },
    /// Print the resolved configuration.
    Config,
    /// Print the bundled template system prompt (raw, `{{vars}}` intact) and exit.
    Prompt,
    /// Run one tool locally: `tool <name> <json-args>`
    Tool { name: String, args: String },
    /// Delete the temp files of this session, or of every session with `--all`.
    Cleanup {
        /// Clean every session subdir of the temp root, not just this session.
        #[arg(long)]
        all: bool,
    },
}

/// Default temp dir: `$HOME/.xabraw_temp_files`.
fn temp_dir_default() -> String {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xabraw_temp_files")
        .to_string_lossy()
        .into_owned()
}
/// The temp dir of this session: the temp root plus one subdir per session,
/// named like the session log, so parallel instances never mix their files.
fn temp_dir(cli: &Cli) -> PathBuf {
    PathBuf::from(&cli.temp_dir).join(log::session_name(&cli.user))
}
/// Every file under `dir`, at any depth: the temp files of a session are not
/// all at its top level, so cleanup walks the whole subtree.
fn files_below(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    Ok(files)
}
fn xabraw_path(sub: &str, over: &Option<PathBuf>) -> Result<PathBuf> {
    over.clone()
        .or_else(|| {
            let home = dirs::home_dir()?;
            Some(
                dirs::config_dir()
                    .unwrap_or_else(|| home.clone())
                    .join("xabraw")
                    .join(sub),
            )
        })
        .ok_or_else(|| format!("no --{sub} given and HOME is not set").into())
}

/// Write `path` with `content` when it does not exist yet, so the user can
/// audit and edit the prompts. Existing files are never touched.
fn ensure_file(path: &Path, content: &str) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

/// The system prompt: the file in the config dir if present (the user may
/// have edited it), the bundled template otherwise, plus `--system` extras.
fn system_prompt(extra: &[String], temp: &Path, vars: &prompt::Vars) -> Result<String> {
    let path = xabraw_path("system_prompt.txt", &None)?;
    let base = std::fs::read_to_string(&path).unwrap_or_else(|_| prompt::system(temp, vars));
    Ok(extra
        .iter()
        .filter(|line| !line.trim().is_empty())
        .fold(base, |acc, line| format!("{acc}\n{line}")))
}

/// Bytes the request would send: the JSON of every message.
fn context_size(messages: &[Value]) -> usize {
    messages
        .iter()
        .map(|message| message.to_string().len())
        .sum()
}

/// The compaction prompt: the file in the config dir if the user edited it --
/// rendered like the bundled template -- the bundled template when the file
/// is missing, unreadable or holds nothing but whitespace.
fn compaction_prompt(temp: &Path, vars: &prompt::Vars) -> Result<String> {
    let path = xabraw_path("compaction_prompt.txt", &None)?;
    Ok(std::fs::read_to_string(&path)
        .ok()
        .filter(|text| !text.trim().is_empty())
        .map_or_else(
            || prompt::compaction(temp, vars),
            |text| prompt::render(&text, temp, vars),
        ))
}

/// One summarising completion: head plus middle, asking for the summary.
async fn summarise(
    ep: &Endpoint,
    head: &[Value],
    middle: &[Value],
    temp: &Path,
    vars: &prompt::Vars,
) -> Result<String> {
    let mut request = head.to_vec();
    request.extend_from_slice(middle);
    request.push(json!({
        "role": "user",
        "content": compaction_prompt(temp, vars)?,
    }));
    let reply = ep.completion(&request, &json!([])).await?;
    Ok(reply.content.trim().to_string())
}

/// Compact when the conversation nears the char budget. The result is three
/// parts, in this order: the initial prompt verbatim, one summarised message
/// standing for everything between it and the newest user request, and the
/// newest user request verbatim. The summary is written by the model with the
/// compaction prompt, so the cached head prefix survives; tool results of the
/// middle are lost, which is why compaction happens before a request, never
/// inside a turn.
/// Compact the conversation. Returns true when messages were actually replaced.
/// With `force`, the budget check is skipped: `/compact` always summarises.
async fn compact(
    ep: &Endpoint,
    messages: &mut Vec<Value>,
    cfg: &TurnConfig<'_>,
    ctx: &mut Context,
    force: bool,
) -> bool {
    let bytes = context_size(messages);
    // What the check measures and what it is measured against, in one unit: the
    // ceiling in tokens when there is one, `--max-context-chars` when there is
    // not. The reserve is what the completion and one tool output will add
    // before the next check, so the ceiling is reached with room to answer.
    let ceiling = ctx.ceiling.filter(|ceiling| *ceiling > 0);
    let (now, limit, unit) = match ceiling {
        Some(ceiling) => (ctx.projected(bytes) + ctx.reserve, ceiling, "tokens"),
        None => (bytes, cfg.max_chars, "chars"),
    };
    // The budget is checked before the message count: a conversation of two
    // messages that is already over budget has nothing to summarise, but it is
    // not silently over budget either -- the user is told.
    if !force && !ctx.over(bytes, cfg.max_chars) {
        return false;
    }
    if messages.len() < 3 {
        if force {
            eprintln!(
                "{}",
                "[nothing to compact: conversation too short]".dimmed()
            );
        } else {
            eprintln!(
                "{}",
                format!("[context over budget: {now} > {limit} {unit}, and there is nothing to drop]").dimmed()
            );
        }
        return false;
    }
    let is_user = |message: &Value| message.get("role").and_then(Value::as_str) == Some("user");
    let last_user = match messages.iter().rposition(is_user) {
        Some(index) => index,
        None => return false,
    };
    if last_user < 2 {
        if force {
            eprintln!(
                "{}",
                "[nothing to compact: conversation too short]".dimmed()
            );
        } else {
            eprintln!(
                "{}",
                format!("[context over budget: initial prompt plus newest request alone is {now} > {limit} {unit}]").dimmed()
            );
        }
        return false;
    }
    let head = &messages[..1];
    let middle = &messages[1..last_user];
    let tail = messages[last_user..].to_vec();
    let summary = match summarise(ep, head, middle, cfg.temp, &cfg.vars).await {
        Ok(text) if !text.is_empty() => text,
        _ => {
            eprintln!(
                "{}",
                format!("[context still over budget: {now} > {limit} {unit}; the summary could not be written, nothing was dropped]").dimmed()
            );
            return false;
        }
    };
    let dropped = middle.len();
    let before = messages.len();
    let mut compacted = vec![
        head[0].clone(),
        json!({ "role": "user", "content": summary }),
    ];
    compacted.append(&mut tail.clone());
    *messages = compacted;
    let after = context_size(messages);
    // The middle is gone: the next request counts as much as it carries again.
    ctx.reset();
    let kept = match ceiling {
        Some(_) => ctx.projected(after) + ctx.reserve,
        None => after,
    };
    if kept > limit {
        eprintln!(
            "{}",
            format!("[context still over budget: {kept} > {limit} {unit}, prompt, summary and newest request are kept whole]").dimmed()
        );
    } else {
        eprintln!(
            "{}",
            format!(
                "[context compacted: {dropped} middle messages summarised, {before} > {} messages, {now} > {kept} {unit}]",
                messages.len(),
            )
            .dimmed()
        );
    }
    true
}

/// first turn of a session estimates more tokens than it carries and compacts
/// early rather than late. The first request the endpoint counts replaces it.
const DEFAULT_BYTES_PER_TOKEN: f64 = 3.0;

/// What the harness knows about the context it is about to send. The endpoint
/// counts the prompt of every request that carries usage; that count anchors
/// the estimate and the same request -- its bytes and its counted tokens --
/// measures the bytes per token the rest is estimated with. Nothing is assumed
/// once one request has been counted.
struct Context {
    /// Tokens the endpoint counted for the last request it counted, with the
    /// bytes that request had.
    anchor: Option<(usize, usize)>,
    /// Bytes per token, measured, smoothed on the last sample.
    ratio: Option<f64>,
    /// The ceiling in tokens: `--max-context-tokens`, or the window the server
    /// reported. `None` leaves `--max-context-chars` the only trigger.
    ceiling: Option<usize>,
    /// Tokens the completion and one tool output add before the next check, so
    /// the ceiling is reached with room to answer it.
    reserve: usize,
}

impl Context {
    /// Tokens `bytes` of JSON are estimated to carry.
    fn estimate(&self, bytes: usize) -> usize {
        (bytes as f64 / self.ratio.unwrap_or(DEFAULT_BYTES_PER_TOKEN)).ceil() as usize
    }

    /// Tokens the next request will carry: the anchor plus what the conversation
    /// grew since it, or all of it when no request has been counted yet.
    fn projected(&self, bytes: usize) -> usize {
        match self.anchor {
            Some((tokens, at)) if bytes >= at => tokens + self.estimate(bytes - at),
            _ => self.estimate(bytes),
        }
    }

    /// Over the ceiling in tokens when there is one, over `--max-context-chars`
    /// when there is not.
    fn over(&self, bytes: usize, max_chars: usize) -> bool {
        match self.ceiling {
            Some(ceiling) if ceiling > 0 => self.projected(bytes) + self.reserve > ceiling,
            _ => max_chars != 0 && bytes > max_chars,
        }
    }

    /// Fold in what the endpoint counted for the request of `bytes` bytes: the
    /// anchor for the next estimate and a sample of the ratio.
    fn observe(&mut self, bytes: usize, prompt: u64, completion: u64) {
        if prompt == 0 {
            return;
        }
        self.anchor = Some(((prompt + completion) as usize, bytes));
        let sample = bytes as f64 / prompt as f64;
        self.ratio = Some(match self.ratio {
            Some(old) => 0.7 * old + 0.3 * sample,
            None => sample,
        });
    }
    /// A compaction replaced the middle: the next request re-anchors.
    fn reset(&mut self) {
        self.anchor = None;
    }
}

/// Limits and flags shared by a single turn of the conversation.
struct TurnConfig<'a> {
    rounds: usize,
    max_chars: usize,
    max_bytes: usize,
    timeout: Duration,
    /// Editor for Ctrl-E and /review, from `--editor` (`$EDITOR`).
    editor: Option<String>,
    /// What the prompt templates are told: model, tool limits and version.
    vars: prompt::Vars,
    /// Temp directory: compaction reads the compaction prompt from it.
    temp: &'a Path,
}

/// Run one shell command from the REPL and print its output the way a tool
/// call does: the `$` line first, then the output on its own bare line, then
/// the footer with the elapsed time and the round counter. No inference is
/// spent; the round counter reads 1/1, the call is its own turn.
async fn shell(command: &str, cfg: &TurnConfig<'_>) -> bool {
    let args = json!({ "command": command }).to_string();
    theme::close();
    theme::write(Voice::Shell, &tools::command(&args));
    let start = Instant::now();
    match tools::exec("shell", &args, cfg.max_bytes, cfg.timeout).await {
        tools::ShellResult::Interrupted => {
            theme::note_red("[shell call interrupted by user]");
            false
        }
        tools::ShellResult::Completed(output, exit) => {
            theme::newline(Voice::Shell);
            theme::unlabeled(Voice::Shell, &theme::printable(&output));
            theme::tool_footer(
                &format!(
                    "{} 1/1",
                    PRINTER.duration_to_string(&SignedDuration::from_millis(
                        start.elapsed().as_millis().try_into().unwrap_or(i64::MAX)
                    )),
                ),
                exit,
            );
            exit == 0
        }
    }
}

async fn turn(
    ep: &Endpoint,
    messages: &mut Vec<Value>,
    cfg: &TurnConfig<'_>,
    ctx: &mut Context,
) -> Result<()> {
    let TurnConfig {
        rounds,
        max_bytes,
        timeout,
        max_chars: _,
        vars: _,
        temp: _,
        editor: _,
    } = cfg;
    let (rounds, max_bytes, timeout) = (*rounds, *max_bytes, *timeout);
    let definitions = tools::definitions(timeout);
    let mut left = rounds;
    loop {
        compact(ep, messages, cfg, ctx, false).await;
        let sent = context_size(messages);
        let client::Reply {
            content,
            reasoning,
            calls,
            interrupted,
            truncated,
            prompt_tokens,
            completion_tokens,
            elapsed,
            ..
        } = ep.completion(messages, &definitions).await?;
        // What the endpoint counted for the request of `sent` bytes anchors the
        // next estimate; a request it did not count anchors nothing.
        if let Some(prompt) = prompt_tokens {
            ctx.observe(sent, prompt, completion_tokens.unwrap_or(0));
        }
        // The context size is the provider's own count of the prompt: the only
        // measure of the context the protocol offers, printed the way a size is
        // printed. A stream that carries no usage leaves the note without a
        // size, never a byte count of the harness's own.
        let size = match prompt_tokens {
            Some(tokens) => format!("{}, ", humansize::format_size(tokens, humansize::DECIMAL)),
            None => String::new(),
        };
        let secs = elapsed.as_secs_f64();
        let rate = match completion_tokens {
            Some(tokens) if secs > 0.0 => format!(", {} tok/s", (tokens as f64 / secs) as u64),
            _ => String::new(),
        };
        let time = PRINTER.duration_to_string(&SignedDuration::from_millis(
            elapsed.as_millis().try_into().unwrap_or(i64::MAX),
        ));
        // The note is bold in the colour of the voice that just spoke: think
        // when the reply reasoned, the answer otherwise.
        let spoke = if reasoning.is_empty() {
            Voice::Model
        } else {
            Voice::Think
        };
        theme::request_note(&format!("{size}{time}{rate}"), spoke);
        theme::close();
        if truncated {
            theme::note(
                &"[answer hit --max-tokens; raise it for long output]"
                    .yellow()
                    .to_string(),
            );
        }
        if interrupted {
            theme::note(&"[generation interrupted]".red().to_string());
            messages.push(json!({
                "role": "assistant",
                "content": format!("{content}\n[generation interrupted by user]"),
            }));
            break;
        }
        if calls.is_empty() {
            messages.push(json!({ "role": "assistant", "content": content }));
            break;
        }
        messages.push(json!({
            "role": "assistant",
            "content": content,
            "tool_calls": calls.iter().map(|call| json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.args },
            })).collect::<Vec<_>>(),
        }));
        match left.checked_sub(1) {
            Some(next) => left = next,
            None => {
                theme::note(&"[tool round limit reached]".red().to_string());
                calls.iter().for_each(|call| {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "name": call.name,
                        "content": "[tool round limit reached]",
                    }));
                });
                break;
            }
        }
        for (index, call) in calls.iter().enumerate() {
            theme::close();
            // The `$` belongs to the input: only the command line carries it.
            // Printed before the call runs, so a slow command does not make
            // the turn look stuck.
            theme::write(Voice::Shell, &tools::command(&call.args));
            let start = Instant::now();
            let result = tools::exec(&call.name, &call.args, max_bytes, timeout).await;
            let (output, exit, interrupted) = match result {
                tools::ShellResult::Completed(output, exit) => (output, exit, false),
                tools::ShellResult::Interrupted => (String::new(), 0, true),
            };
            let elapsed = start.elapsed();
            // The output starts on its own bare line: the `$` only marks the
            // command that ran, never what it printed.
            theme::newline(Voice::Shell);
            // The output reaches the terminal as the command printed it:
            // every control char dropped, the LF a command prints among them
            // as its own text. The model still sees the raw `output` in the
            // tool message.
            theme::unlabeled(Voice::Shell, &theme::printable(&output));
            if interrupted {
                theme::note_red("[tool call interrupted by user]");
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "name": call.name,
                    "content": "[tool call interrupted by user]",
                }));
                // Every remaining call of this round still needs its tool
                // message: an assistant tool_calls without a matching tool
                // result is rejected by strict endpoints.
                for rest in &calls[index + 1..] {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": rest.id,
                        "name": rest.name,
                        "content": "[tool call interrupted by user]",
                    }));
                }
                break;
            }
            theme::tool_footer(
                &format!(
                    "{} {}/{}",
                    PRINTER.duration_to_string(&SignedDuration::from_millis(
                        elapsed.as_millis().try_into().unwrap_or(i64::MAX)
                    )),
                    rounds - left,
                    rounds,
                ),
                exit,
            );
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "name": call.name,
                "content": output,
            }));
        }
    }
    Ok(())
}
async fn repl(
    ep: &Endpoint,
    history: &Path,
    temp: &Path,
    cfg: &TurnConfig<'_>,
    ctx: &mut Context,
    username: &str,
    system: &str,
) -> Result<()> {
    let mut editor = editor::line_editor()?;
    editor.load_history(history).ok();
    let mut messages = vec![json!({ "role": "system", "content": system })];
    let mut pending: Option<String> = None;
    loop {
        // Rebuilt each turn: the path and the branch are read again so a
        // branch switch is visible on the next prompt.
        let prompt = prompt::line(username, theme::color(Voice::User));
        let line = match pending.take() {
            Some(line) => editor.readline_with_initial(&prompt, (&line, "")),
            None => editor.readline(&prompt),
        };
        match line {
            Ok(line) if line.trim().is_empty() => continue,
            Ok(line) if line.trim_start() == "/exit" => break,
            Ok(line) if line.trim_start() == "/reset" => {
                messages = vec![json!({ "role": "system", "content": system })];
                theme::note(&"conversation reset".dimmed().to_string());
            }
            Ok(line) if line.trim_start() == "/compact" => {
                let before = messages.len();
                let total = context_size(&messages);
                if compact(ep, &mut messages, cfg, ctx, true).await {
                    theme::note(
                        &format!(
                            "conversation compacted: {before} > {} messages, {} > {} bytes",
                            messages.len(),
                            total,
                            context_size(&messages),
                        )
                        .dimmed()
                        .to_string(),
                    );
                } else {
                    theme::note(&"nothing to compact".dimmed().to_string());
                }
            }
            Ok(line) if line.trim_start() == "/help" => {
                theme::note(&format!(
                    "/help  /reset  /compact  /review  /task <name>  // <command>  /exit\nCtrl-E edits the line in {}.\nhistory: {}\nmodel: {}  version: {}  tool limits: {} per call, {} rounds per turn",
                    editor::editor_command(&cfg.editor).map_or_else(
                        || "none (no --editor, $EDITOR unset)".to_string(),
                        |(program, _)| program.to_string_lossy().into_owned(),
                    ),
                    history.display(),
                    cfg.vars.model,
                    prompt::Vars::VERSION,
                    if cfg.vars.max_tool_bytes == 0 {
                        "unlimited".to_string()
                    } else {
                        format!("{} bytes", cfg.vars.max_tool_bytes)
                    },
                    cfg.vars.max_tool_rounds,
                ));
            }
            // `/task` is a command, not a prefix: `/taskfoo` is an unknown
            // command, never a call for the task `foo`.
            Ok(line) if line.trim_start() == "/task" || line.trim_start().starts_with("/task ") => {
                let name = line.trim_start()[5..].trim();
                if name.is_empty() {
                    theme::note(
                        &format!(
                            "usage: /task <name>; available: {}",
                            prompt::task_names().join(", ")
                        )
                        .dimmed()
                        .to_string(),
                    );
                } else {
                    match prompt::task_text(name, temp, &cfg.vars) {
                        Some(text) => {
                            theme::close();
                            messages.push(json!({ "role": "user", "content": text }));
                            log::write(&format!("{}: {text}\n", username));
                            // A failed turn does not end the session, as in the
                            // regular prompt arm: the history is saved and the
                            // error reported, so the lines typed before it are
                            // never lost.
                            if let Err(err) = turn(ep, &mut messages, cfg, ctx).await {
                                editor.save_history(history).ok();
                                theme::note(&format!("{err}").red().to_string());
                            }
                        }
                        None => {
                            theme::note(&format!("no such task: {name}").red().to_string());
                        }
                    }
                }
            }
            // /review opens the last model reply in $EDITOR; the edited text
            // becomes the prompt line, as Ctrl-E does: Enter still runs it.
            Ok(line) if line.trim_start() == "/review" => {
                let reply = messages.iter().rev().find_map(|message| {
                    let is_reply = message["role"] == "assistant"
                        && message["tool_calls"].is_null()
                        && message["content"].as_str().is_some();
                    is_reply.then(|| message["content"].as_str().unwrap().to_string())
                });
                match reply {
                    Some(text) => pending = edit_line(temp, &cfg.editor, text).await?,
                    None => theme::note(&"no model reply yet".dimmed().to_string()),
                }
            }
            // `//` is the shell: the rest of the line runs as a command and
            // its output is printed, with no inference spent.
            Ok(line) if line.trim_start() == "//" || line.trim_start().starts_with("// ") => {
                // The line goes into history with its `//`, so a later run of
                // that history entry is the same shell call.
                editor.add_history_entry(line.as_str())?;
                let command = line.trim_start()[2..].trim();
                if command.is_empty() {
                    theme::note(&"usage: // <command>".dimmed().to_string());
                } else {
                    shell(command, cfg).await;
                }
            }
            // An unknown subcommand only prints a note: no inference is spent.
            Ok(line) if line.trim_start().starts_with('/') => {
                theme::note(
                    &format!("unknown command: {}", line.trim_start())
                        .dimmed()
                        .to_string(),
                );
            }
            Ok(line) => {
                editor.add_history_entry(line.as_str())?;
                theme::close();
                log::write(&format!("{}: {line}\n", username));
                messages.push(json!({ "role": "user", "content": line }));
                // A failed turn does not end the session: the history is saved
                // before the error is reported, so a request error (network
                // blip, 4xx, malformed stream) keeps every line typed here.
                if let Err(err) = turn(ep, &mut messages, cfg, ctx).await {
                    editor.save_history(history).ok();
                    theme::note(&format!("{err}").red().to_string());
                }
            }
            Err(ReadlineError::Interrupted) => match editor::take_requests().pop() {
                Some(editor::Request(line)) => pending = edit_line(temp, &cfg.editor, line).await?,
                None => break,
            },
            Err(ReadlineError::Eof) => break,
            Err(err) => theme::note(&format!("{err}").red().to_string()),
        }
    }
    editor.save_history(history)?;
    Ok(())
}

/// Run $EDITOR on the current line in a temp file; hand the buffer back.
///
/// The editor blocks the thread (it owns the terminal), so it runs on a
/// blocking task while the async runtime keeps going.
async fn edit_line(temp: &Path, editor: &Option<String>, line: String) -> Result<Option<String>> {
    let Some((program, args)) = editor::editor_command(editor) else {
        eprintln!("{}", "no editor: cannot edit the line".red());
        return Ok(Some(line));
    };
    let path = editor::temp_file(temp);
    if let Err(err) = std::fs::write(&path, format!("{line}\n")) {
        eprintln!(
            "{}",
            format!("cannot write {}: {err}", path.display()).red()
        );
        return Ok(None);
    }
    let (program2, args2, path2) = (program.clone(), args.clone(), path.clone());
    let edited = tokio::task::spawn_blocking(move || editor::run_editor(&program2, &args2, &path2))
        .await
        .ok()
        .flatten();
    std::fs::remove_file(&path).ok();
    match edited {
        Some(text) => Ok(Some(text.trim_end_matches(['\n', '\r']).to_string())),
        None => {
            eprintln!(
                "{}",
                format!(
                    "{} did not produce {}",
                    program.to_string_lossy(),
                    path.display()
                )
                .red()
            );
            Ok(None)
        }
    }
}
#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("{}", format!("error: {err}").red());
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let theme = theme_of(&cli)?;
    let temp = temp_dir(&cli);
    std::fs::create_dir_all(&temp)?;
    // One file per session, installed before anything is printed, so the whole
    // conversation lands in it.
    if let Some(root) = log::sessions_root() {
        let name = log::session_name(&cli.user);
        match log::Recorder::new(&root, &name) {
            Ok(recorder) => log::install(recorder),
            Err(err) => eprintln!("{}", format!("cannot open session log: {err}").red()),
        }
    }
    // The endpoint says what it serves and how much window it holds; that is
    // the source of truth for the model name, and the window is the ceiling the
    // compaction aims at. A server that answers neither leaves the command line.
    let mut ep = Endpoint::new(
        &cli.url,
        &cli.model,
        cli.max_tokens,
        cli.api_key.clone(),
        cli.auth_user.clone().zip(cli.auth_pass.clone()),
        client::Retry {
            attempts: cli.request_attempts,
            timeout: Duration::from_secs(cli.request_timeout.max(1)),
            backoff: Duration::from_secs(cli.request_backoff),
        },
    );
    let meta = ep.metadata().await;
    let model = meta
        .models
        .iter()
        .find(|id| id.as_str() == cli.model.as_str())
        .or(match meta.models.as_slice() { [only] => Some(only), _ => None })
        .map(|id| id.to_string())
        .unwrap_or_else(|| cli.model.clone());
    ep.set_model(&model);
    // The model voice is labelled with the name the endpoint gave back, not the
    // one typed: the label is the model, and the model is the server's.
    theme::install(theme::Printer::new(
        theme,
        theme::Labels {
            think: "think: ".into(),
            model: format!("{model}: "),
            shell: "$ ".into(),
        },
    ));
    let vars = prompt::Vars {
        model,
        max_tool_bytes: cli.max_tool_bytes,
        max_tool_rounds: cli.max_tool_rounds,
        tool_timeout: Duration::from_secs(cli.tool_timeout.max(1)),
    };
    let history = xabraw_path("prompt_history.txt", &cli.history)?;
    ensure_file(&history, "")?;
    ensure_file(
        &xabraw_path("system_prompt.txt", &None)?,
        &prompt::system(&temp, &vars),
    )?;
    ensure_file(
        &xabraw_path("compaction_prompt.txt", &None)?,
        &prompt::compaction(&temp, &vars),
    )?;
    let tasks = prompt::tasks_dir().ok_or("HOME is not set; cannot create the tasks dir")?;
    std::fs::create_dir_all(&tasks)?;
    ensure_file(&tasks.join("example_task.txt"), prompt::EXAMPLE_TASK)?;
    if editor::editor_command(&cli.editor).is_none() {
        eprintln!("{}", "no editor: Ctrl-E and /review cannot edit".yellow());
    }
    let cfg = TurnConfig {
        rounds: cli.max_tool_rounds,
        max_chars: cli.max_context_chars,
        max_bytes: cli.max_tool_bytes,
        timeout: Duration::from_secs(cli.tool_timeout.max(1)),
        temp: &temp,
        editor: cli.editor.clone(),
        vars: vars.clone(),
    };
    // The ceiling: what the command line declared, else the window the server
    // reported. The reserve is the completion plus one tool output, in tokens.
    let mut context = Context {
        anchor: None,
        ratio: None,
        ceiling: if cli.max_context_tokens > 0 {
            Some(cli.max_context_tokens)
        } else {
            meta.window
        },
        reserve: 0,
    };
    context.reserve = cli.max_tokens + context.estimate(cli.max_tool_bytes);
    match cli.command {
        Some(Command::Config) => println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "url": cli.url,
                "model": vars.model.clone(),
                "auth": { "bearer": cli.api_key.is_some(), "basic": cli.auth_user.is_some() && cli.auth_pass.is_some() },
                "temp_dir": temp,
                "history": history,
                "max_tool_rounds": cli.max_tool_rounds,
                "max_tool_bytes": cli.max_tool_bytes,
                "tool_timeout_secs": cli.tool_timeout,
                "max_tokens": cli.max_tokens,
                "max_context_chars": cli.max_context_chars,
                "max_context_tokens": cli.max_context_tokens,
                "context_ceiling": context.ceiling,
                "context_reserve": context.reserve,
                "request_attempts": cli.request_attempts,
                "request_timeout_secs": cli.request_timeout,
                "request_backoff_secs": cli.request_backoff,
                "tools": tools::NAMES,
                "cwd": std::env::current_dir()?,
            }))?
        ),
        Some(Command::Prompt) => {
            let mut out = prompt::SYSTEM_TEMPLATE.to_string();
            for line in cli.system.iter().filter(|l| !l.trim().is_empty()) {
                out.push('\n');
                out.push_str(line);
            }
            println!("{out}");
        }
        Some(Command::Tool { name, args }) => {
            let result = tools::exec(
                &name,
                &args,
                cli.max_tool_bytes,
                Duration::from_secs(cli.tool_timeout.max(1)),
            )
            .await;
            let code = match result {
                tools::ShellResult::Completed(output, code) => {
                    println!("{}", output);
                    code
                }
                tools::ShellResult::Interrupted => {
                    println!("[interrupted]");
                    130
                }
            };
            // The command's exit status is the subcommand's own: a script
            // wrapping `xabraw tool` can detect the failure.
            std::process::exit(code);
        }
        Some(Command::Cleanup { all }) => {
            let mut removed = 0usize;
            // Every depth counts: a temp file in a nested subdir is still a
            // temp file of the session, and leaving it behind would make the
            // count and the removal disagree with what was claimed.
            for path in files_below(&temp)? {
                std::fs::remove_file(&path)?;
                removed += 1;
            }
            println!("removed {} temp file(s) from {}", removed, temp.display());
            if all {
                let root = PathBuf::from(&cli.temp_dir);
                let mut more = 0usize;
                if root.is_dir() {
                    for entry in std::fs::read_dir(&root)? {
                        let path = entry?.path();
                        if path.is_dir() && path != temp {
                            for path in files_below(&path)? {
                                std::fs::remove_file(&path)?;
                                more += 1;
                            }
                        }
                    }
                }
                println!("removed {} more temp file(s) from other sessions", more);
            }
        }
        // An empty `run` is a mistake, not an invitation to a REPL: it never
        // asks, so the fall-through below would open a session nobody asked for.
        Some(Command::Run { prompt }) if !prompt.is_empty() => {
            let text = prompt.join(" ");

            let mut messages = vec![
                json!({ "role": "system", "content": system_prompt(&cli.system, &temp, &vars)? }),
                json!({ "role": "user", "content": text }),
            ];
            turn(&ep, &mut messages, &cfg, &mut context).await?;
        }
        Some(Command::Run { .. }) => return Err("usage: xabraw run <prompt>".into()),
        Some(Command::Chat { prompt }) if !prompt.is_empty() => {
            let text = prompt.join(" ");

            let mut messages = vec![
                json!({ "role": "system", "content": system_prompt(&cli.system, &temp, &vars)? }),
                json!({ "role": "user", "content": text }),
            ];
            turn(&ep, &mut messages, &cfg, &mut context).await?;
        }
        _ => {
            repl(
                &ep,
                &history,
                &temp,
                &cfg,
                &mut context,
                &cli.user,
                &system_prompt(&cli.system, &temp, &vars)?,
            )
            .await?
        }
    }
    std::io::stdout().flush().ok();
    Ok(())
}

/// Colours of the four voices, by the names given on the command line.
fn theme_of(cli: &Cli) -> Result<Theme> {
    let parse = |name: &str| -> Result<colored::Color> {
        name.parse().map_err(|_| {
            format!(
                "unknown colour `{name}`; expected one of {}",
                COLORS.join(", ")
            )
            .into()
        })
    };
    Ok(Theme {
        user: parse(&cli.color_user)?,
        think: parse(&cli.color_think)?,
        model: parse(&cli.color_model)?,
        shell: parse(&cli.color_shell)?,
    })
}

// Premises asserted here: PREMISES.md is the source of trust, and this file
// has to reflect it. The two bounds below are checked by the compiler: `Cli`
// only implements `clap::Parser` through the derive macros of the `cli!`
// table, and `Command` only implements `clap::Subcommand` through its derive.
// That table passes every option's environment to clap (`env = $env`), so the
// environment is resolved by clap and never read by hand.
fn _premises() {
    fn parser<T: clap::Parser>() {}
    fn subcommand<T: clap::Subcommand>() {}
    parser::<Cli>();
    subcommand::<Command>();
}

#[cfg(test)]
mod tests {
    use super::files_below;

    #[test]
    fn it_lists_files_at_every_depth() {
        let root = std::env::temp_dir().join("xabraw_files_below_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("nested/deeper")).expect("mkdir");
        std::fs::write(root.join("top.txt"), "x").expect("write");
        std::fs::write(root.join("nested/b.txt"), "x").expect("write");
        std::fs::write(root.join("nested/deeper/c.txt"), "x").expect("write");
        let mut found = files_below(&root).expect("walk");
        found.sort();
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|p| p.is_file()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
