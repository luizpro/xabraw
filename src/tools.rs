use serde_json::{json, Value};
use tokio::process::Command;

pub const NAMES: [&str; 3] = ["read", "write", "shell"];

pub const MAX_OUTPUT: usize = 8_000;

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

pub async fn exec(name: &str, raw_args: &str, max_bytes: usize) -> String {
    let args = match serde_json::from_str::<Value>(raw_args) {
        Ok(args) => args,
        Err(err) => return format!(
            "error: {name} got invalid JSON arguments ({err}); pass an object, e.g. {{\"path\":\"x\"}}"
        ),
    };
    match name {
        "read" => read(&args, max_bytes),
        "write" => write(&args),
        "shell" => shell(&args, max_bytes).await,
        other => format!("error: unknown tool `{other}`"),
    }
}

pub const ECHO: usize = 600;

pub fn echo(text: &str) -> String {
    if text.len() > ECHO {
        let cut = text.floor_char_boundary(ECHO);
        format!("{}… [+{} bytes]", &text[..cut], text.len() - cut)
    } else {
        text.into()
    }
}

fn read(args: &Value, max_bytes: usize) -> String {
    args.get("path")
        .and_then(Value::as_str)
        .map(std::path::Path::new)
        .map_or("error: read needs a `path`".into(), |path| {
            std::fs::read(path)
                .map(|bytes| {
                    String::from_utf8(bytes).map_or_else(
                        |err| {
                            let bytes = err.into_bytes();
                            format!(
                                "error: {} is not text ({} bytes, binary): pass the path to shell and use a unix tool (`strings`, `file`, `wc -c`, `od -c`, `fd -e`)",
                                path.display(),
                                bytes.len()
                            )
                        },
                        move |text| clipped(text, max_bytes),
                    )
                })
                .unwrap_or_else(|e| format!("error: read {}: {e}", path.display()))
        })
}

fn write(args: &Value) -> String {
    let Some(path) = args.get("path").and_then(Value::as_str).map(std::path::Path::new) else {
        return "error: write needs a `path`".into();
    };
    let Some(content) = args.get("content").and_then(Value::as_str) else {
        return format!(
            "error: write needs a string `content`; refusing to write {} with an unspecified body",
            path.display()
        );
    };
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

async fn shell(args: &Value, max_bytes: usize) -> String {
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
        .map(move |text| clipped(text, max_bytes))
        .unwrap_or_else(|e| format!("error: shell: {e}"))
}

fn clipped(text: String, max_bytes: usize) -> String {
    if text.len() > max_bytes {
        let cut = text.floor_char_boundary(max_bytes);
        format!("{}\n… truncated at {max_bytes} bytes", &text[..cut])
    } else {
        text
    }
}
