mod client;
mod prompt;
mod tools;

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use colored::Colorize;
use rustyline::error::ReadlineError;
use rustyline::DefaultEditor;
use serde_json::{json, Value};

use client::{Endpoint, Reply};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(name = "xabraw", version, about = "Minimalist agent harness for OpenAI-compatible endpoints")]
struct Cli {
    #[arg(long, env = "XABRAW_URL", default_value = "http://localhost:8080/v1/chat/completions", global = true)]
    url: String,
    #[arg(long, env = "XABRAW_MODEL", default_value = "swift-1.5-iq3_s", global = true)]
    model: String,
    #[arg(long, env = "XABRAW_API_KEY", global = true)]
    api_key: Option<String>,
    #[arg(long, env = "XABRAW_USER", global = true)]
    user: Option<String>,
    #[arg(long, env = "XABRAW_PASS", global = true)]
    pass: Option<String>,
    /// Extra instructions appended to the harness system prompt.
    #[arg(long, env = "XABRAW_SYSTEM", num_args = 1, global = true)]
    system: Vec<String>,
    #[arg(long, env = "XABRAW_TEMP_DIR", global = true)]
    temp_dir: Option<PathBuf>,
    #[arg(long, env = "XABRAW_HISTORY", global = true)]
    history: Option<PathBuf>,
    #[arg(long, env = "XABRAW_MAX_TOOL_ROUNDS", default_value = "8", global = true)]
    max_tool_rounds: usize,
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
    /// Run one tool locally: tool <read|write|shell> <json-args>
    Tool { name: String, args: String },
}

fn xabraw_path(sub: &str, over: &Option<PathBuf>) -> Result<PathBuf> {
    over.clone()
        .or_else(|| dirs::home_dir().map(|home| home.join("xabraw").join(sub)))
        .ok_or_else(|| format!("no --{sub} given and HOME is not set").into())
}

fn system_prompt(extra: &[String], temp: &Path) -> String {
    let base = prompt::system(temp);
    extra
        .iter()
        .filter(|line| !line.trim().is_empty())
        .fold(base, |acc, line| format!("{acc}\n{line}"))
}

async fn turn(
    ep: &Endpoint,
    messages: &mut Vec<Value>,
    rounds: usize,
    stream: bool,
    temp: &Path,
) -> Result<()> {
    let definitions = tools::definitions();
    let mut left = rounds;
    loop {
        let Reply {
            content,
            calls,
            interrupted,
            ..
        } = ep.completion(messages, &definitions, stream).await?;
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
        left = left
            .checked_sub(1)
            .ok_or("tool round limit reached")?;
        for call in &calls {
            let args = serde_json::from_str::<Value>(&call.args).unwrap_or(json!({}));
            eprintln!("{}", format!("tool {} {args}", call.name).yellow());
            let output = tools::exec(&call.name, &args, temp).await;
            eprintln!("{}", output.dimmed());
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
    stream: bool,
    temp: &Path,
    system: &str,
) -> Result<()> {
    let mut editor = DefaultEditor::new()?;
    editor.load_history(history).ok();
    let mut messages = vec![json!({ "role": "system", "content": system })];
    loop {
        match editor.readline(&format!("{} {} ", "xabraw".cyan(), "›".cyan())) {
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
                messages.push(json!({ "role": "user", "content": line }));
                turn(ep, &mut messages, rounds, stream, temp).await?;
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
                "stream": stream,
                "max_tool_rounds": cli.max_tool_rounds,
                "tools": tools::NAMES,
                "cwd": std::env::current_dir()?,
            }))?
        ),
        Some(Command::Tool { name, args }) => {
            let args = serde_json::from_str::<Value>(&args).unwrap_or(json!({}));
            println!("{}", tools::exec(&name, &args, &temp).await);
        }
        Some(Command::Run { prompt }) | Some(Command::Chat { prompt }) if !prompt.is_empty() => {
            let mut messages = vec![
                json!({ "role": "system", "content": system_prompt(&cli.system, &temp) }),
                json!({ "role": "user", "content": prompt.join(" ") }),
            ];
            turn(&ep, &mut messages, cli.max_tool_rounds, stream, &temp).await?;
        }
        _ => repl(
            &ep,
            &history,
            cli.max_tool_rounds,
            stream,
            &temp,
            &system_prompt(&cli.system, &temp),
        )
        .await?,
    }
    std::io::stdout().flush().ok();
    Ok(())
}