use std::path::Path;

const SYSTEM_TEMPLATE: &str = include_str!("../prompts/system_prompt.txt");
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
        .replace("{{config}}", &config)
}

pub fn system(temp_dir: &Path) -> String {
    render(SYSTEM_TEMPLATE, temp_dir)
}

pub fn compaction(temp_dir: &Path) -> String {
    render(COMPACTION_TEMPLATE, temp_dir)
}
