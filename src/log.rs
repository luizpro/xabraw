//! Session log: every session is saved as `$HOME/.xabraw_sessions/<user>-<start time>.txt`,
//! holding the conversation exactly as it was printed for the user: the same text
//! and the same labels, with the colours and every other control char stripped out,
//! the LF a command prints as text kept, TAB among every other control char dropped.
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Session logs dir: `$HOME/.xabraw_sessions`.
pub fn sessions_root() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".xabraw_sessions"))
}

/// The name of one session: `<username>-<yyyy_mm_dd_hh_mm_ss>-<pid>`, so the
/// sessions of a user keep their order and never collide.
///
/// One-second resolution was not enough: two sessions of the same user started
/// in the same second (relaunching after a crash, or a script) resolved to the
/// same name, and `Recorder` opens in append mode -- their conversations were
/// mixed into one file, with success reported in both cases. The pid keeps
/// concurrent processes apart; a name that still exists on disk gets a counter,
/// which covers a pid reused by a later session.
pub fn session_name(user: &str) -> String {
    let stamp = jiff::Timestamp::now().strftime("%Y_%m_%d_%H_%M_%S");
    let base = format!("{user}-{stamp}-{}", std::process::id());
    let Some(root) = sessions_root() else {
        return base;
    };
    let taken = |name: &str| root.join(format!("{name}.txt")).exists();
    if !taken(&base) {
        return base;
    }
    (1..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

/// Drop everything the terminal needs to draw: ANSI escape sequences, whole
/// body and all, and the control chars left over, except the whitespace --
/// spaces, tabs, line breaks -- which the command prints as its own text.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if !c.is_control() || c.is_whitespace() {
                out.push(c);
            }
            continue;
        }
        // An escape follows: the whole sequence goes, body and all. `CSI`
        // runs until its final byte; a string sequence (`OSC`, `DCS`, ...)
        // runs until its terminator (BEL, `ST`, or a final byte), `ST`
        // being an `ESC` of its own, then `\`; any other escape is a
        // single char.
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') | Some('P') | Some('X') | Some('^') | Some('_') => loop {
                match chars.next() {
                    Some('\u{7}') | Some('\u{92}') => break,
                    Some('\u{1b}') if chars.clone().next() == Some('\\') => {
                        chars.next();
                        break;
                    }
                    Some(c) if ('\u{40}'..='\u{7e}').contains(&c) => break,
                    _ => {}
                }
            },
            Some(_) | None => {}
        }
    }
    out
}

/// A plain-text mirror of the printer: the same lines, without colours or any
/// other control char. Installed by [`crate::main`] next to the printer.
pub struct Recorder {
    file: RefCell<Option<std::fs::File>>,
}

impl Recorder {
    /// Create the session file `<dir>/<name>.txt`; creates the dir when missing.
    pub fn new(dir: &Path, name: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{name}.txt")))?;
        Ok(Self {
            file: RefCell::new(Some(file)),
        })
    }

    /// Append `text` to the session file, best effort: a failing log never
    /// interrupts the conversation.
    fn append(&self, text: &str) {
        if let Some(file) = self.file.borrow_mut().as_mut() {
            let _ = file.write_all(printable(text).as_bytes());
            let _ = file.flush();
        }
    }
}

thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
}

/// Install the recorder for this session.
pub fn install(recorder: Recorder) {
    RECORDER.with(|slot| *slot.borrow_mut() = Some(recorder));
}

/// Record `text` on the session file (no newline added).
pub fn write(text: &str) {
    RECORDER.with(|slot| {
        if let Some(recorder) = slot.borrow().as_ref() {
            recorder.append(text);
        }
    });
}
