use serde_json::{Value, json};
use tokio::process::Command;

pub const NAMES: [&str; 1] = ["shell"];

pub const MAX_OUTPUT: usize = 16_384;

pub fn definitions() -> Value {
    json!([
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

/// Human form of shell call args: `$ command` instead of a JSON dump.
pub fn command(raw_args: &str) -> String {
    serde_json::from_str::<Value>(raw_args)
        .ok()
        .and_then(|args| {
            args.get("command")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| raw_args.to_string())
}

pub async fn exec(name: &str, raw_args: &str, max_bytes: usize) -> (String, i32) {
    let args = match serde_json::from_str::<Value>(raw_args) {
        Ok(args) => args,
        Err(err) => {
            return (
                format!(
                    "error: {name} got invalid JSON arguments ({err}); pass an object, e.g. {{\"command\":\"ls\"}}"
                ),
                1,
            );
        }
    };
    match name {
        "shell" => shell(&args, max_bytes).await,
        other => (format!("error: unknown tool `{other}`"), 1),
    }
}

async fn shell(args: &Value, max_bytes: usize) -> (String, i32) {
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return ("error: shell needs a `command`".into(), 1);
    };
    let command = command.to_string();
    Command::new("sh")
        .arg("-c")
        .arg(command)
        .output()
        .await
        .map(|out| {
            let code = out.status.code().unwrap_or(-1);
            let text = [
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ]
            .concat();
            (clipped(text, max_bytes), code)
        })
        .unwrap_or_else(|e| (format!("error: shell: {e}"), 1))
}

fn clipped(text: String, max_bytes: usize) -> String {
    if text.len() > max_bytes {
        let cut = text.floor_char_boundary(max_bytes);
        format!("{}\n… truncated at {max_bytes} bytes", &text[..cut])
    } else {
        text
    }
}
