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
/// Result of a shell execution.
pub enum ShellResult {
    /// Command completed (or timed out): output and exit code.
    Completed(String, i32),
    /// Command was interrupted by Ctrl-C.
    Interrupted,
}

pub async fn exec(name: &str, raw_args: &str, max_bytes: usize, timeout: Duration) -> ShellResult {
    let args = match serde_json::from_str::<Value>(raw_args) {
        Ok(args) => args,
        Err(err) => {
            return ShellResult::Completed(
                format!(
                    "error: {name} got invalid JSON arguments ({err}); pass an object, e.g. {{\"command\":\"ls\"}}"
                ),
                1,
            );
        }
    };
    match name {
        "shell" => shell(&args, max_bytes, timeout).await,
        other => ShellResult::Completed(format!("error: unknown tool `{other}`"), 1),
    }
}

async fn shell(args: &Value, max_bytes: usize, timeout: Duration) -> ShellResult {
    let Some(command) = args.get("command").and_then(Value::as_str) else {
        return ShellResult::Completed("error: shell needs a `command`".into(), 1);
    };
    // `sh` leads a fresh process group, so the group kill takes the ordinary
    // tree down. A child that called `setsid()` leaves the group, so the shell
    // also sweeps its own descendants through `/proc` before it dies: the sweep
    // walks DOWN from `$$` (this very `sh`), so the shell itself and every
    // ancestor -- xabraw, the harness, the session's login shell -- are never
    // signalled and the agent's own chain always survives. Silent: nothing it
    // prints ever reaches the model.
    let guarded = format!(
        "{SWEEP}
{command}
_status=$?
_sweep
exit $_status"
    );
    let mut child = match Command::new("sh")
        .arg("-c")
        .arg(guarded)
        .process_group(0)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => return ShellResult::Completed(format!("error: shell: {err}"), 1),
    };
    let Some(pid) = child.id() else {
        let _ = child.start_kill();
        return ShellResult::Completed("error: shell: cannot read pid".into(), 1);
    };
    let mut out = child.stdout.take().expect("stdout piped");
    let mut err = child.stderr.take().expect("stderr piped");
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    // The call ends when both pipes close and `sh` exits, at the timeout, or on Ctrl-C.
    let outcome = tokio::select! {
        res = tokio::time::timeout(timeout, async {
            let read_out = tokio::io::AsyncReadExt::read_to_end(&mut out, &mut out_buf);
            let read_err = tokio::io::AsyncReadExt::read_to_end(&mut err, &mut err_buf);
            let _ = tokio::join!(read_out, read_err);
            child.wait().await
        }) => res,
        _ = tokio::signal::ctrl_c() => {
            // Ctrl-C pressed: kill the child tree and return interrupted.
            let _ = child.start_kill();
            if kill_tree(pid).await {
                sweep_tree(pid);
            }
            return ShellResult::Interrupted;
        }
    };
    // Kill the group whatever happened: a daemon still holding the pipes would
    // otherwise survive the call, `setsid()` children included. If the group
    // kill reports "no such process", the pid was recycled before the kill ran
    // and the group now belongs to someone else -- possibly the agent itself --
    // so the kill is abandoned instead of firing at a recycled pid.
    if kill_tree(pid).await {
        sweep_tree(pid);
    }
    let (text, code) = match outcome {
        Err(_) => {
            // The timeout killed the call, but whatever the command already
            // printed is kept: it is the debugging signal exactly when a call
            // times out. The error line goes last, after the output.
            let keep = max_bytes / 2;
            let out = clipped(String::from_utf8_lossy(&out_buf).into_owned(), keep);
            let err = clipped(String::from_utf8_lossy(&err_buf).into_owned(), keep);
            let body = match (out.is_empty(), err.is_empty()) {
                (true, _) => err,
                (_, true) => out,
                _ => format!("{out}\n{err}"),
            };
            let text = format!(
                "{}error: shell killed after {}s (timeout)",
                if body.is_empty() { String::new() } else { format!("{body}\n") },
                timeout.as_secs()
            );
            (text, 124)
        }
        Ok(Err(err)) => (format!("error: shell: {err}"), 1),
        Ok(Ok(status)) => {
            // Each stream is clipped on half the budget: one busy stream can
            // no longer push all of stderr out of the kept window, and the
            // two are joined by a newline so the boundary stays readable.
            // `max_bytes` 0 keeps both whole, as the flag documents.
            let keep = max_bytes / 2;
            let out = clipped(String::from_utf8_lossy(&out_buf).into_owned(), keep);
            let err = clipped(String::from_utf8_lossy(&err_buf).into_owned(), keep);
            let body = match (out.is_empty(), err.is_empty()) {
                (true, _) => err,
                (_, true) => out,
                _ => format!("{out}\n{err}"),
            };
            (body, status.code().unwrap_or(-1))
        }
    };
    ShellResult::Completed(clipped(text, max_bytes), code)
}

/// POSIX shell function that kills the descendants of the `sh -c` that runs
/// it, read from `/proc`. The root is `$$`, this very shell: it and every
/// ancestor -- xabraw, the harness, the session's login shell -- are never
/// signalled, so the agent's own chain always survives whatever a tool call
/// spawns. One pass over `/proc/<pid>/task/<pid>/children` lists only direct
/// children, so the sweep walks down level by level: each pass kills the set
/// it finds and recurses into each member, catching grandchildren and deeper
/// trees, a `setsid()` child that left the process group included. The seen
/// set keeps a child that keeps spawning children during the sweep from
/// looping forever. Silent: nothing it prints ever reaches the model.
const SWEEP: &str = r#"
_sweep() {
  _seen=" "
  _sweep_level "$$"
}
_sweep_level() {
  _root=$1
  _now=""
  for _d in /proc/[0-9]*/task/[0-9]*/children; do
    case "$_d" in
      "/proc/$_root/task/$_root/children") ;;
      *) continue ;;
    esac
    for _c in $(cat "$_d" 2>/dev/null); do
      case "$_seen" in *" $_c "*) ;; *) _now="$_now $_c";; esac
    done
  done
  [ -z "$_now" ] && return
  _seen="$_seen$_now "
  for _c in $_now; do
    kill -9 "$_c" 2>/dev/null
    _sweep_level "$_c"
  done
}
"#;

/// Kill the whole process group led by `pid` (the leader is `pid` itself,
/// thanks to `process_group(0)`). Returns false when the group kill reports
/// "no such process": between `sh` exiting and the kill running its pid may
/// already have been recycled by another process, and killing that group
/// would risk a tree that is not the tool's -- possibly the agent's own.
async fn kill_tree(pid: u32) -> bool {
    let out = Command::new("kill")
        .args(["-KILL", &format!("-{pid}")])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .await;
    match out {
        Ok(out) if out.status.code() != Some(0) => {
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("no such process") || err.contains("ESRCH") {
                return false;
            }
        }
        _ => {}
    }
    true
}

/// Direct and transitive children of `pid`, read from `/proc/<pid>/task/<pid>/children`.
fn descendants(pid: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut queue = vec![pid];
    while let Some(pid) = queue.pop() {
        let Ok(children) = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        else {
            continue;
        };
        for child in children.split_whitespace().filter_map(|s| s.parse().ok()) {
            found.push(child);
            queue.push(child);
        }
    }
    found
}

/// The `/proc` half of `kill_tree`: sweep the descendants of a live `pid`,
/// which catches a child that called `setsid()` and left the group. Silent.
fn sweep_tree(pid: u32) {
    for child in descendants(pid) {
        drop(
            Command::new("kill")
                .args(["-KILL", &child.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status(),
        );
    }
}

/// Clip `text` to `max_bytes`, whole when `max_bytes` is 0 (the documented
/// meaning of "keep it whole"). The result never exceeds `max_bytes`: the
/// truncation note is part of the budget, appended inside it.
fn clipped(text: String, max_bytes: usize) -> String {
    const NOTE: &str = "\n… truncated";
    if max_bytes != 0 && text.len() > max_bytes {
        // The note only fits when the budget can hold it.
        if max_bytes <= NOTE.len() {
            return text[..text.floor_char_boundary(max_bytes)].to_string();
        }
        let note = format!("{NOTE} at {max_bytes} bytes");
        let keep = max_bytes - note.len();
        let cut = text.floor_char_boundary(keep);
        let mut head = text[..cut].to_string();
        head.push_str(&note);
        head
    } else {
        text
    }
}
