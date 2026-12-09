//! Ctrl-E: edit the prompt line in an external editor.
//!
//! A rustyline conditional handler may only return a `Cmd`, so the Ctrl-E
//! binding returns [`Cmd::Interrupt`]: rustyline restores the terminal,
//! prints a newline and returns `ReadlineError::Interrupted`, which leaves
//! raw mode off for the child process. The REPL catches it, runs the editor
//! on a temp file holding the line, and re-creates the editor with the
//! edited text pre-loaded. Ctrl-Q does the same to leave the REPL.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use colored::Colorize;
use rustyline::history::DefaultHistory;
use rustyline::{Cmd, Editor, EventHandler, KeyEvent};

use crate::editor_helper::EditorHelper;

/// What a key binding asked the REPL to do.
#[derive(Clone, Debug)]
pub enum Request {
    /// Put the current line through an external editor.
    Edit(String),
    /// Leave the REPL.
    Quit,
}

/// Editor driven by the REPL.
pub type LineEditor = Editor<EditorHelper, DefaultHistory>;

/// REPL editor with Ctrl-E and Ctrl-Q bound to [`Request`].
pub fn line_editor() -> rustyline::Result<LineEditor> {
    let mut editor = Editor::<EditorHelper, DefaultHistory>::with_helper(EditorHelper::default())?;
    editor.bind_sequence(
        KeyEvent::ctrl('E'),
        EventHandler::Conditional(Box::new(RequestHandler(Request::Edit(String::new())))),
    );
    editor.bind_sequence(
        KeyEvent::ctrl('Q'),
        EventHandler::Conditional(Box::new(RequestHandler(Request::Quit))),
    );
    Ok(editor)
}

struct RequestHandler(Request);
impl rustyline::ConditionalEventHandler for RequestHandler {
    fn handle(
        &self,
        _: &rustyline::Event,
        _: rustyline::RepeatCount,
        _: bool,
        ctx: &rustyline::EventContext<'_>,
    ) -> Option<Cmd> {
        match self.0 {
            Request::Quit => queue().borrow_mut().push(Request::Quit),
            Request::Edit(_) => {
                queue()
                    .borrow_mut()
                    .push(Request::Edit(ctx.line().to_string()));
            }
        }
        Some(Cmd::Interrupt)
    }
}

fn queue() -> &'static std::cell::RefCell<Vec<Request>> {
    use std::cell::RefCell;
    thread_local! {
        static QUEUE: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    }
    // SAFETY: the thread_local is never dropped while this thread runs, so the
    // reference stays valid for the lifetime of the process.
    unsafe { &*(QUEUE.with(|queue| queue as *const std::cell::RefCell<Vec<Request>>)) }
}

/// Requests queued by the key handlers since the last drain.
pub fn take_requests() -> Vec<Request> {
    std::mem::take(&mut *queue().borrow_mut())
}

/// Editor to launch: `$EDITOR`, else helix (`hx`).
pub fn editor_command() -> (OsString, Vec<String>) {
    let raw = std::env::var_os("EDITOR")
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| "hx".to_string());
    let mut words = raw.split_whitespace().map(str::to_string);
    let program = words.next().unwrap_or_else(|| "hx".to_string());
    (OsString::from(program), words.collect())
}

/// Run `program args… path`, wait, and read the file back.
///
/// `None` when the program could not be spawned or the file is unreadable.
pub fn run_editor(program: &OsString, args: &[String], path: &Path) -> Option<String> {
    let status = std::process::Command::new(program)
        .args(args)
        .arg(path)
        .status()
        .ok()?;
    if !status.success() {
        let code = status
            .code()
            .map_or_else(|| "signal".to_string(), |code| code.to_string());
        eprintln!(
            "{}",
            format!("{} exited with {code}", program.to_string_lossy()).dimmed()
        );
    }
    std::fs::read_to_string(path).ok()
}

/// Temp file for one editing session: `<temp>/prompt-<millis>.md`.
pub fn temp_file(temp: &Path) -> PathBuf {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default();
    temp.join(format!("prompt-{millis}.md"))
}
