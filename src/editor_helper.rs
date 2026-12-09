//! rustyline `Helper` for the REPL editor: history hints, no other opinion.
use rustyline::completion::Completer;
use rustyline::highlight::Highlighter;
use rustyline::hint::{Hinter, HistoryHinter};
use rustyline::validate::Validator;

/// Editor with history-based hints; highlighting and validation stay default.
#[derive(Default)]
pub struct EditorHelper {
    #[allow(dead_code)]
    hinter: HistoryHinter,
}

impl Completer for EditorHelper {
    type Candidate = String;
}
impl Hinter for EditorHelper {
    type Hint = String;
}
impl Highlighter for EditorHelper {}
impl Validator for EditorHelper {}
impl rustyline::Helper for EditorHelper {}
