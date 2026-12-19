//! rustyline `Helper` for the REPL editor, assembled from the crate's own
//! pieces: the `derive` feature's `Helper`/`Highlighter`/`Validator` derives
//! plus the hand-written completion rules. Only `/...` subcommands and the
//! names after `/task ` are ever offered, never history entries. History
//! search is left to rustyline's native Ctrl-R.
use rustyline::completion::{Candidate, Completer, Pair};
use rustyline::hint::Hinter;
use rustyline::{Context, Helper, Highlighter, Validator};

/// REPL subcommands, the ones the editor completes with Tab. Keep in step
/// with the `/...` arms of the REPL loop in `main.rs`.
pub const COMMANDS: [&str; 6] = ["/exit", "/reset", "/compact", "/help", "/task", "//"];

/// Candidates for the word after `/task `: the task names, read from the
/// tasks dir on every Tab, never cached.
fn task_names_at(line: &str, pos: usize) -> Option<(usize, Vec<String>)> {
    let head = &line[..pos];
    let rest = head.strip_prefix("/task ")?;
    if rest.contains(char::is_whitespace) {
        return None;
    }
    // The candidate replaces what was typed after "/task ", so `start` must be the start of
    // that word, not the cursor: with `pos`, rustyline's default `update`
    // would insert the name at the cursor and duplicate it ("pr" + Tab ->
    // "prprepare_to_release").
    Some((
        pos - rest.len(),
        crate::prompt::task_names()
            .into_iter()
            .filter(|name| name.starts_with(rest))
            .collect(),
    ))
}

/// Editor with `/`-command completion.
#[derive(Helper, Highlighter, Validator, Default)]
pub struct EditorHelper;

/// No hints; the `Helper` bound requires a `Hinter`.
impl Hinter for EditorHelper {
    type Hint = String;
}

/// A completion candidate: `display` and `replacement` are the same text.
pub struct Command(&'static str);

impl Candidate for Command {
    fn display(&self) -> &str {
        self.0
    }
    fn replacement(&self) -> &str {
        self.0
    }
}

/// Completes the `/...` subcommands; holds no state.
#[derive(Default)]
pub struct CommandCompleter;

impl Completer for CommandCompleter {
    type Candidate = Command;

    /// Completes a word starting at the first `/` of the line, the only
    /// place a subcommand may appear. `"/co"` with the cursor at 3 =>
    /// `(0, [Command("/compact")])`.
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Command>)> {
        let word = &line[..pos];
        let Some(start) = word.find('/') else {
            return Ok((pos, Vec::new()));
        };
        // Only a bare word is completed: "/exit " and "/reset now" are not.
        if word[start..].contains(char::is_whitespace) {
            return Ok((pos, Vec::new()));
        }
        let typed = &word[start..];
        Ok((
            start,
            COMMANDS
                .iter()
                .copied()
                .filter(|command| command.starts_with(typed))
                .map(Command)
                .collect(),
        ))
    }
}

/// Completion of `EditorHelper`: Tab on `/...` completes the subcommands,
/// Tab on the word after `/task ` completes the task names.
impl Completer for EditorHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Self::Candidate>)> {
        if let Some((start, names)) = task_names_at(line, pos) {
            return Ok((
                start,
                names
                    .into_iter()
                    .map(|name| Pair {
                        display: name.clone(),
                        replacement: name,
                    })
                    .collect(),
            ));
        }
        let (start, commands) = CommandCompleter.complete(line, pos, ctx)?;
        Ok((
            start,
            commands
                .into_iter()
                .map(|command| Pair {
                    display: command.0.to_string(),
                    replacement: command.0.to_string(),
                })
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(line: &str, pos: usize) -> (usize, Vec<String>) {
        let history = rustyline::history::DefaultHistory::new();
        let ctx = Context::new(&history);
        let (start, candidates) = EditorHelper.complete(line, pos, &ctx).unwrap();
        (
            start,
            candidates.iter().map(|pair| pair.display.clone()).collect(),
        )
    }

    #[test]
    fn completes_a_partial_command() {
        assert_eq!(complete("/co", 3), (0, vec!["/compact".to_string()]));
    }

    #[test]
    fn a_full_command_still_lists_itself() {
        assert_eq!(complete("/exit", 5), (0, vec!["/exit".to_string()]));
    }

    #[test]
    fn an_empty_slash_lists_every_command() {
        assert_eq!(
            complete("/", 1),
            (
                0,
                vec![
                    "/exit".to_string(),
                    "/reset".to_string(),
                    "/compact".to_string(),
                    "/help".to_string(),
                    "/task".to_string(),
                    "//".to_string()
                ]
            )
        );
    }

    #[test]
    fn ignores_words_without_a_slash() {
        assert_eq!(complete("hello there", 11), (11, vec![]));
    }

    #[test]
    fn ignores_a_command_inside_a_sentence() {
        assert_eq!(complete("say /exit now", 13), (13, vec![]));
    }

    #[test]
    fn the_helper_completes_only_slash_commands() {
        let helper = EditorHelper;
        let history = rustyline::history::DefaultHistory::new();
        let ctx = Context::new(&history);
        let (start, candidates) = helper.complete("/etc/pa", 7, &ctx).unwrap();
        assert_eq!(start, 0);
        assert!(candidates.is_empty());
    }

    #[test]
    fn task_completion_starts_at_the_word_being_typed() {
        // "pr" + Tab must replace "pr", not append at the cursor and
        // produce "prprepare_to_release".
        let line = "/task pr";
        let (_, names) = task_names_at(line, line.len()).unwrap();
        assert!(names.iter().all(|name| name.starts_with("pr")));
    }
}
