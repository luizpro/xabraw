mod client;
mod prompt;
mod tools;

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use colored::Colorize;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;
use serde_json::{Value, json};

use client::{Endpoint, Reply};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(
    name = "xabraw",
    version,
    about = "Minimalist agent harness for OpenAI-compatible endpoints"
)]
struct Cli {
    #[arg(
        long,
        env = "XABRAW_URL",
        default_value = "http://localhost:8080/v1/chat/completions",
        global = true
    )]
    url: String,
    #[arg(
        long,
        env = "XABRAW_MODEL",
        default_value = "swift-1.5-iq3_s",
        global = true
    )]
    model: String,
    #[arg(long, env = "XABRAW_API_KEY", global = true)]
    api_key: Option<String>,
    /// Username shown in the REPL prompt (`username >`). Falls back to $USER, then "user".
    #[arg(long, env = "XABRAW_USERNAME", global = true)]
    username: Option<String>,
    #[arg(long, env = "XABRAW_USER", global = true)]
    user: Option<String>,
    #[arg(long, env = "XABRAW_PASS", global = true)]
    pass: Option<String>,
    #[arg(long, env = "XABRAW_SYSTEM", num_args = 1, global = true)]
    system: Vec<String>,
    #[arg(long, env = "XABRAW_TEMP_DIR", global = true)]
    temp_dir: Option<PathBuf>,
    #[arg(long, env = "XABRAW_HISTORY", global = true)]
    history: Option<PathBuf>,
    #[arg(
        long,
        env = "XABRAW_MAX_TOOL_ROUNDS",
        default_value = "32",
        global = true
    )]
    max_tool_rounds: usize,
    /// Bytes of tool output kept per call (0 keeps it whole).
    #[arg(long, env = "XABRAW_MAX_TOOL_BYTES", default_value_t = tools::MAX_OUTPUT, global = true)]
    max_tool_bytes: usize,
    #[arg(long, env = "XABRAW_MAX_TOKENS", default_value = "4096", global = true)]
    max_tokens: usize,
    /// Fold the conversation to this many characters before each request (0 keeps it whole).
    #[arg(
        long,
        env = "XABRAW_MAX_CONTEXT_CHARS",
        default_value = "65536",
        global = true
    )]
    max_context_chars: usize,
    #[arg(long, env = "XABRAW_NO_STREAM", global = true)]
    no_stream: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// REPL; with a prompt, a single turn instead.
    Chat { prompt: Vec<String> },
    /// One turn, then exit.
    Run { prompt: Vec<String> },
    /// Print the resolved configuration.
    Config,
    /// Print the system prompt (resolved temp dir, --system extras included) and exit.
    Prompt,
    /// Run one tool locally: tool <shell> <json-args>
    Tool { name: String, args: String },
}

fn xabraw_path(sub: &str, over: &Option<PathBuf>) -> Result<PathBuf> {
    over.clone()
        .or_else(|| dirs::home_dir().map(|home| home.join("xabraw").join(sub)))
        .ok_or_else(|| format!("no --{sub} given and HOME is not set").into())
}

/// REPL prompt name: --username, else $USER, else "user".
fn resolved_username(cli: &Cli) -> String {
    cli.username
        .clone()
        .or_else(|| std::env::var("USER").ok())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "user".into())
}

fn system_prompt(extra: &[String], temp: &Path) -> String {
    let base = prompt::system(temp);
    extra
        .iter()
        .filter(|line| !line.trim().is_empty())
        .fold(base, |acc, line| format!("{acc}\n{line}"))
}

fn fold(messages: &mut Vec<Value>, max_chars: usize) {
    let size = |message: &Value| message.to_string().len();
    let total = messages.iter().map(size).sum::<usize>();
    let folded = max_chars > 0 && total > max_chars;
    if !folded {
        return;
    }
    let system = messages
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("system"))
        .cloned();
    let budget = max_chars.saturating_sub(system.as_ref().map(size).unwrap_or(0));
    let mut tail = messages
        .iter()
        .rev()
        .skip(1)
        .scan(0usize, |used, message| {
            let size = size(message);
            (*used + size < budget).then(|| {
                *used += size;
                message.clone()
            })
        })
        .collect::<Vec<_>>();
    tail.reverse();
    while tail
        .first()
        .is_some_and(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
    {
        tail.remove(0);
    }
    let dropped = messages.len() - tail.len() - 1;
    let notice = if dropped > 0 {
        format!("[context folded: {dropped} earlier messages dropped, {total} > {max_chars} chars]")
    } else {
        format!("[context over budget: the newest message alone is {total} > {max_chars} chars]")
    };
    eprintln!("{}", notice.dimmed());
    *messages = system
        .into_iter()
        .chain(std::iter::once(json!({
            "role": "system",
            "content": format!("[context folded: {dropped} earlier messages dropped to stay under {max_chars} characters]"),
        })))
        .chain(tail)
        .chain(messages.last().cloned())
        .collect();
}

async fn turn(
    ep: &Endpoint,
    messages: &mut Vec<Value>,
    rounds: usize,
    max_chars: usize,
    max_bytes: usize,
    stream: bool,
) -> Result<()> {
    let definitions = tools::definitions();
    let mut left = rounds;
    loop {
        fold(messages, max_chars);
        let Reply {
            content,
            calls,
            interrupted,
            truncated,
            ..
        } = ep.completion(messages, &definitions, stream).await?;
        if truncated {
            eprintln!(
                "{}",
                "[answer hit --max-tokens; raise it for long output]".yellow()
            );
        }
        if interrupted {
            eprintln!("{}", "[generation interrupted]".red());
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
                eprintln!("{}", "[tool round limit reached]".red());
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
        for call in &calls {
            let start = std::time::Instant::now();
            eprintln!("{}", format!("$ {}", tools::command(&call.args)).yellow());
            let output = tools::exec(&call.name, &call.args, max_bytes).await;
            let elapsed = start.elapsed();
            for line in output.lines() {
                eprintln!("{}", line.dimmed());
            }
            eprintln!("{}", format!("({:.2}s)", elapsed.as_secs_f64()).dimmed());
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
    rounds: usize,
    max_chars: usize,
    max_bytes: usize,
    stream: bool,
    username: &str,
    system: &str,
) -> Result<()> {
    let mut editor = DefaultEditor::new()?;
    editor.load_history(history).ok();
    let mut messages = vec![json!({ "role": "system", "content": system })];
    loop {
        match editor.readline(&format!("{} > ", username.cyan())) {
            Ok(line) if line.trim().is_empty() => continue,
            Ok(line) if line.trim() == "/exit" => break,
            Ok(line) if line.trim() == "/reset" => {
                messages = vec![json!({ "role": "system", "content": system })];
                println!("{}", "conversation reset".dimmed());
            }
            Ok(line) if line.trim() == "/help" => {
                println!("/help  /reset  /exit\nhistory: {}", history.display());
            }
            Ok(line) => {
                editor.add_history_entry(line.as_str())?;
                eprintln!("{}", format!("[user] {line}").green());
                messages.push(json!({ "role": "user", "content": line }));
                turn(ep, &mut messages, rounds, max_chars, max_bytes, stream).await?;
            }
            Err(ReadlineError::Interrupted) | Err(ReadlineError::Eof) => break,
            Err(err) => eprintln!("{}", format!("{err}").red()),
        }
    }
    editor.save_history(history)?;
    Ok(())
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
    let temp = xabraw_path("temp", &cli.temp_dir)?;
    std::fs::create_dir_all(&temp)?;
    let history = xabraw_path("history", &cli.history)?;
    history
        .parent()
        .map(|dir| std::fs::create_dir_all(dir).ok());
    let ep = Endpoint::new(
        &cli.url,
        &cli.model,
        cli.max_tokens,
        cli.api_key.clone(),
        cli.user.clone().zip(cli.pass.clone()),
    );
    let stream = !cli.no_stream;
    match cli.command {
        Some(Command::Config) => println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "url": cli.url,
                "model": cli.model,
                "auth": { "bearer": cli.api_key.is_some(), "basic": cli.user.is_some() && cli.pass.is_some() },
                "temp_dir": temp,
                "history": history,
                "temp_chars": std::fs::read(temp.join("turn_001.txt")).map(|t| t.len()).unwrap_or(0),
                "stream": stream,
                "max_tool_rounds": cli.max_tool_rounds,
                "max_tool_bytes": cli.max_tool_bytes,
                "max_tokens": cli.max_tokens,
                "max_context_chars": cli.max_context_chars,
                "tools": tools::NAMES,
                "cwd": std::env::current_dir()?,
            }))?
        ),
        Some(Command::Prompt) => println!("{}", system_prompt(&cli.system, &temp)),
        Some(Command::Tool { name, args }) => {
            println!("{}", tools::exec(&name, &args, cli.max_tool_bytes).await);
        }
        Some(Command::Run { prompt }) | Some(Command::Chat { prompt }) if !prompt.is_empty() => {
            let text = prompt.join(" ");
            eprintln!("{}", format!("[user] {text}").green());
            let mut messages = vec![
                json!({ "role": "system", "content": system_prompt(&cli.system, &temp) }),
                json!({ "role": "user", "content": text }),
            ];
            turn(
                &ep,
                &mut messages,
                cli.max_tool_rounds,
                cli.max_context_chars,
                cli.max_tool_bytes,
                stream,
            )
            .await?;
        }
        _ => {
            repl(
                &ep,
                &history,
                cli.max_tool_rounds,
                cli.max_context_chars,
                cli.max_tool_bytes,
                stream,
                &resolved_username(&cli),
                &system_prompt(&cli.system, &temp),
            )
            .await?
        }
    }
    std::io::stdout().flush().ok();
    Ok(())
}
