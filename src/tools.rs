use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

pub const NAMES: [&str; 1] = ["shell"];

pub const MAX_OUTPUT: usize = 16_384;
/// Default `--tool-timeout` in seconds: 2 minutes.
pub const TOOL_TIMEOUT_SECS: u64 = 120;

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
pub fn definitions(timeout: Duration) -> Value {
    let secs = timeout.as_secs();
    json!([
        {
            "type": "function",
            "function": {
                "name": "shell",
                "description": format!("Run a command with `sh -c` and return stdout, stderr and the exit status. Calls are killed after {secs}s (timeout)."),
                "parameters": {
                    "type": "object",
                    "properties": { "command": { "type": "string", "description": "Shell command line." } },
                    "required": ["command"]
                }
            }
        }
    ])
}

pub async fn exec(
    name: &str,
    raw_args: &str,
    max_bytes: usize,
    timeout: Duration,
) -> (String, i32) {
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
        "shell" => shell(&args, max_bytes, timeout).await,
        other => (format!("error: unknown tool `{other}`"), 1),
    }
}

async fn shell(args: &Value, max_bytes: usize, timeout: Duration) -> (String, i32) {
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return ("error: shell needs a `command`".into(), 1);
    };
    let command = command.to_string();
    let spawned = Command::new("sh")
        .arg("-c")
        .arg(command)
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(timeout, spawned).await;
    match output {
        // Timed out: the future (and its child, thanks to `kill_on_drop`) drops.
        Err(_) => (
            format!("error: shell killed after {}s (timeout)", timeout.as_secs()),
            124,
        ),
        Ok(Err(e)) => (format!("error: shell: {e}"), 1),
        Ok(Ok(out)) => {
            let code = out.status.code().unwrap_or(-1);
            let text = [
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ]
            .concat();
            (clipped(text, max_bytes), code)
        }
    }
}

fn clipped(text: String, max_bytes: usize) -> String {
    if text.len() > max_bytes {
        let cut = text.floor_char_boundary(max_bytes);
        format!("{}\n… truncated at {max_bytes} bytes", &text[..cut])
    } else {
        text
    }
}
