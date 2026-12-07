use std::path::Path;

use serde_json::{json, Value};
use tokio::process::Command;

pub const NAMES: [&str; 3] = ["read", "write", "shell"];

const MAX_OUTPUT: usize = 20_000;

pub fn definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "read",
                "description": "Read a file and return its text content.",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "File path to read." } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write",
                "description": "Write text content to a file, creating parent directories.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path to write." },
                        "content": { "type": "string", "description": "Full file content." }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "shell",
                "description": "Run a command with `sh -c` and return stdout, stderr and the exit status.",
                "parameters": {
                    "type": "object",
                    "properties": { "command": { "type": "string", "description": "Shell command line." } },
                    "required": ["command"]
                }
            }
        }
    ])
}

pub async fn exec(name: &str, args: &Value, _temp_dir: &Path) -> String {
    match name {
        "read" => read(args),
        "write" => write(args),
        "shell" => shell(args).await,
        other => format!("error: unknown tool `{other}`"),
    }
}

fn read(args: &Value) -> String {
    args.get("path")
        .and_then(Value::as_str)
        .map(std::path::Path::new)
        .map_or("error: read needs a `path`".into(), |path| {
            std::fs::read_to_string(path)
                .map(clipped)
                .unwrap_or_else(|e| format!("error: read {}: {e}", path.display()))
        })
}

fn write(args: &Value) -> String {
    let Some(path) = args.get("path").and_then(Value::as_str).map(std::path::Path::new) else {
        return "error: write needs a `path`".into();
    };
    let content = args.get("content").and_then(Value::as_str).unwrap_or_default();
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .inspect(|dir| {
            std::fs::create_dir_all(dir).ok();
        });
    std::fs::write(path, content).map_or_else(
        |e| format!("error: write {}: {e}", path.display()),
        |_| format!("wrote {} bytes to {}", content.len(), path.display()),
    )
}

async fn shell(args: &Value) -> String {
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return "error: shell needs a `command`".into();
    };
    let command = command.to_string();
    Command::new("sh")
        .arg("-c")
        .arg(command)
        .output()
        .await
        .map(|out| {
            [
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
                format!("[exit {}]", out.status.code().unwrap_or(-1)),
            ]
            .into_iter()
            .collect::<String>()
        })
        .map(clipped)
        .unwrap_or_else(|e| format!("error: shell: {e}"))
}

fn clipped(text: String) -> String {
    if text.len() > MAX_OUTPUT {
        let cut = text.floor_char_boundary(MAX_OUTPUT);
        format!("{}\n… truncated at {MAX_OUTPUT} bytes", &text[..cut])
    } else {
        text
    }
}
