use std::path::{Path, PathBuf};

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

/// `user path branch > ` for the REPL prompt: the user voice, the working
/// directory relative to `~`, and the current git branch.
/// Both parts are read again on every call, so a branch switch -- by the agent
/// or by anyone else -- shows up on the next prompt.
pub fn line(user: &str, color: Color) -> String {
    format!(
        "{} {} {} > ",
        user.bold().color(color),
        short_path(&current_dir()).dimmed(),
        branch().dimmed()
    )
}

/// The working directory, or `.` when it cannot be read.
fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The path shown in the prompt: `~/…` under the home directory, else absolute.
pub fn short_path(cwd: &Path) -> String {
    let display = cwd.display().to_string();
    let home = dirs::home_dir().filter(|dir| dir.is_absolute());
    match home {
        Some(home) => match display.strip_prefix(&home.display().to_string()) {
            Some(rest) => format!("~{}", rest),
            None => display,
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

/// The bundled prompt template with `{{cwd}}`, `{{temp}}` and `{{config}}`
/// substituted.
fn render(template: &str, temp: &Path) -> String {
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
}

pub fn system(temp_dir: &Path) -> String {
    render(SYSTEM_TEMPLATE, temp_dir)
}

pub fn compaction(temp_dir: &Path) -> String {
    render(COMPACTION_TEMPLATE, temp_dir)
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

/// The content of the task named `name`, read from disk on every call.
pub fn task_text(name: &str) -> Option<String> {
    std::fs::read_to_string(tasks_dir()?.join(format!("{name}.txt"))).ok()
}

/// The closest task name to `name` by edit distance, when one is close
/// enough to be a useful suggestion (at most a third of the typed length,
/// at least 3 edits apart so an exact match is never "close").
pub fn task_suggestion(name: &str) -> Option<String> {
    let wanted = name.chars().count();
    let limit = (wanted / 3).max(1);
    let mut best: Option<(usize, String)> = None;
    for candidate in task_names() {
        let distance = edit_distance(name, &candidate);
        // An exact match is not a suggestion: the caller already ran the name.
        if (3..=limit).contains(&distance) {
            match &best {
                Some((best_distance, _)) if *best_distance <= distance => {}
                _ => best = Some((distance, candidate)),
            }
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Levenshtein distance over chars.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            curr[j + 1] = if ca == *cb {
                prev[j]
            } else {
                prev[j].min(prev[j + 1]).min(curr[j]) + 1
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}
