use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use colored::{Color, Colorize};

pub const SYSTEM_TEMPLATE: &str = include_str!("../prompts/system_prompt.txt");
pub const COMPACTION_TEMPLATE: &str = include_str!("../prompts/compaction_prompt.txt");

/// `~/.config/xabraw`, or `home/xabraw` when the config convention is missing.
pub fn config_dir() -> Option<std::path::PathBuf> {
    let home = dirs::home_dir()?;
    Some(
        dirs::config_dir()
            .unwrap_or_else(|| home.clone())
            .join("xabraw"),
    )
}

/// `user path branch:status > ` for the REPL prompt, one block in bold and the
/// colour of the user voice.
/// Every part is read again on every call, so a branch switch -- by the agent
/// or by anyone else -- shows up on the next prompt.
pub fn line(user: &str, color: Color) -> String {
    let head = format!(
        "{} {} {}:{}",
        user,
        short_path(&current_dir()),
        branch(),
        status()
    );
    format!("{} > ", head.bold().color(color))
}

/// The state of the repository, one word, the most serious first. `git status`
/// is the only source that knows the index without a parser, so the two states
/// that live in it come from there; the answer is cached on the two mtimes that
/// decide it, `.git/HEAD` and `.git/index`, so a prompt costs no fork until
/// something in the repository moves.
fn status() -> &'static str {
    static CACHE: Mutex<(Option<SystemTime>, Option<SystemTime>, &'static str)> =
        Mutex::new((None, None, ""));
    let head = mtime(".git/HEAD");
    let index = mtime(".git/index");
    let mut cache = CACHE.lock().unwrap_or_else(|err| err.into_inner());
    if cache.0 == head && cache.1 == index {
        return cache.2;
    }
    let leaked: &'static str = match git_status() {
        // The prompt is rebuilt every turn and lives for the whole session: one
        // allocation per real change of state, never per prompt.
        state if state.is_empty() => "clean",
        state => Box::leak(state.into_boxed_str()),
    };
    *cache = (head, index, leaked);
    leaked
}

/// The mtime of a path, `None` when it cannot be read.
fn mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(current_dir().join(path))
        .ok()
        .and_then(|meta| meta.modified().ok())
}

/// The state of the repository, from `git status --porcelain -uall` and
/// `git rev-list --left-right --count`: conflict, staged, dirty, untracked,
/// ahead, behind, none outside a repository, clean when nothing else matches.
fn git_status() -> String {
    let out = match Command::new("git")
        .args(["status", "--porcelain", "-uall"])
        .current_dir(current_dir())
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return "none".to_string(),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut staged = false;
    let mut dirty = false;
    let mut untracked = false;
    for line in text.lines() {
        let (index, work) = line.split_at(1.min(line.len()));
        if line.starts_with("??") {
            untracked = true;
            continue;
        }
        if index.contains('U') || work.contains('U') || matches!(index, "A" | "D" | "R" | "C") {
            staged = true;
        }
        if work != " " && !work.is_empty() {
            dirty = true;
        }
        if index != " " && !index.is_empty() {
            staged = true;
        }
    }
    let (ahead, behind) = ahead_behind();
    if staged {
        return "staged".to_string();
    }
    if dirty {
        return "dirty".to_string();
    }
    if untracked {
        return "untracked".to_string();
    }
    if ahead > 0 {
        return format!("ahead {ahead}");
    }
    if behind > 0 {
        return format!("behind {behind}");
    }
    "clean".to_string()
}

/// How many commits the head is ahead of and behind its upstream, `0 0` when
/// there is no upstream to compare with.
fn ahead_behind() -> (u32, u32) {
    let out = match Command::new("git")
        .args(["rev-list", "--left-right", "--count", "@{upstream}...HEAD"])
        .current_dir(current_dir())
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return (0, 0),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fields = text.split_whitespace().filter_map(|f| f.parse::<u32>().ok());
    (fields.next().unwrap_or(0), fields.next().unwrap_or(0))
}
/// The working directory, or `.` when it cannot be read.
fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The path shown in the prompt: `~/…` under the home directory, else absolute.
///
/// The home prefix is stripped on component boundaries, not as a plain string:
/// a sibling directory whose name starts with the home name (`/home/user2`
/// next to `HOME=/home/user`) is not under `~`, so it keeps its full path.
pub fn short_path(cwd: &Path) -> String {
    let display = cwd.display().to_string();
    let home = dirs::home_dir().filter(|dir| dir.is_absolute());
    match home {
        Some(home) => match cwd.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => display,
        },
        None => display,
    }
}

/// The current git branch, read from `.git` with no subprocess; `none` outside
/// a repository. Detached heads report their commit.
fn branch() -> String {
    let head = match std::fs::read_to_string(
        std::env::current_dir()
            .unwrap_or_default()
            .join(".git/HEAD"),
    ) {
        Ok(head) => head,
        Err(_) => return "none".to_string(),
    };
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(name) => name.to_string(),
        None => head
            .strip_prefix("ref: ")
            .map(str::to_string)
            .or_else(|| Some(head.chars().take(7).collect()))
            .unwrap_or_else(|| "none".to_string()),
    }
}

/// What the bundled prompt templates need to know beyond the paths: the model
/// in use, the tool limits and the version, all of them resolved from the
/// command line so the prompt never lies about a limit the user changed.
#[derive(Debug, Clone)]
pub struct Vars {
    /// Model name, as `--model`.
    pub model: String,
    /// Bytes of tool output kept per call, as `--max-tool-bytes` (0 keeps it
    /// whole).
    pub max_tool_bytes: usize,
    /// Tool-call rounds per turn, as `--max-tool-rounds`.
    pub max_tool_rounds: usize,
    /// Seconds a tool call may run, as `--tool-timeout`.
    pub tool_timeout: Duration,
}

impl Vars {
    /// The crate version, compiled in.
    pub const VERSION: &'static str = env!("CARGO_PKG_VERSION");
}

/// The bundled prompt template with `{{cwd}}`, `{{temp}}`, `{{config}}`,
/// `{{tasks}}`, `{{tool_timeout}}`, `{{model}}`, `{{max_tool_bytes}}`,
/// `{{max_tool_rounds}}` and `{{version}}` substituted.
fn render(template: &str, temp: &Path, vars: &Vars) -> String {
    let cwd = std::env::current_dir()
        .unwrap_or_default()
        .display()
        .to_string();
    let config = config_dir()
        .map(|dir| dir.join("system_prompt.txt").display().to_string())
        .unwrap_or_else(|| "unavailable (HOME not set)".to_string());
    template
        .replace("{{cwd}}", &cwd)
        .replace("{{temp}}", &temp.display().to_string())
        .replace(
            "{{tasks}}",
            &config_dir().map_or_else(
                || "unavailable".to_string(),
                |dir| dir.join("tasks").display().to_string(),
            ),
        )
        .replace("{{config}}", &config)
        .replace(
            "{{tool_timeout}}",
            &format!("{}s", vars.tool_timeout.as_secs()),
        )
        .replace("{{model}}", &vars.model)
        .replace(
            "{{max_tool_bytes}}",
            &if vars.max_tool_bytes == 0 {
                "unlimited".to_string()
            } else {
                format!("{} bytes", vars.max_tool_bytes)
            },
        )
        .replace("{{max_tool_rounds}}", &vars.max_tool_rounds.to_string())
        .replace("{{version}}", Vars::VERSION)
}

pub fn system(temp_dir: &Path, vars: &Vars) -> String {
    render(SYSTEM_TEMPLATE, temp_dir, vars)
}

pub fn compaction(temp_dir: &Path, vars: &Vars) -> String {
    render(COMPACTION_TEMPLATE, temp_dir, vars)
}

/// The tasks directory inside the config dir: `<config>/tasks`. Each `.txt`
/// file in it is one task; the file name without the extension is the task
/// name.
pub fn tasks_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("tasks"))
}

/// The prompt written to `example_task.txt` on first run.
pub const EXAMPLE_TASK: &str = "apenas diga que essa é uma task de exemplo e para editar ou adicinar tasks é neccessário solicitar ao harness ou editar na pasta de configuração.\n";

/// Task names: the stems of the `.txt` files in the tasks dir, sorted. Read
/// from disk on every call -- never cached -- so a task added between two
/// prompts is already listed by the next Tab.
pub fn task_names() -> Vec<String> {
    let Some(dir) = tasks_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
        .filter_map(|entry| {
            entry
                .path()
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

/// The content of the task named `name`, read from disk on every call and
/// rendered like the bundled templates: a task may use the same `{{vars}}`.
/// The name is one path component: a name with a separator or a `..` would
/// read a file outside the tasks dir, so it is refused.
pub fn task_text(name: &str, temp_dir: &Path, vars: &Vars) -> Option<String> {
    if name.is_empty() || name.contains(['/', '\\']) || name == ".." {
        return None;
    }
    std::fs::read_to_string(tasks_dir()?.join(format!("{name}.txt")))
        .ok()
        .map(|text| render(&text, temp_dir, vars))
}
