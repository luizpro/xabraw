//! How the conversation is printed: the label and the ANSI colour of each
//! voice, and the rule that a voice never shares a line with another one.
use std::cell::RefCell;
use std::io::Write;

use colored::{Color, Colorize};

/// The four voices of a conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    /// What the user typed at the prompt.
    User,
    /// The model's reasoning.
    Think,
    /// The model's answer.
    Model,
    /// A tool call and its output.
    Shell,
}

/// Colours of the four voices, one per `--color-*` option.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub user: Color,
    pub think: Color,
    pub model: Color,
    pub shell: Color,
}

impl Theme {
    pub fn color(self, voice: Voice) -> Color {
        match voice {
            Voice::User => self.user,
            Voice::Think => self.think,
            Voice::Model => self.model,
            Voice::Shell => self.shell,
        }
    }
}

/// Labels (identifiers) printed in bold before the text of each voice. The
/// user voice has none: the prompt is its own line, printed by the REPL.
#[derive(Clone, Debug)]
pub struct Labels {
    pub think: String,
    pub model: String,
    pub shell: String,
}

impl Labels {
    fn label(&self, voice: Voice) -> String {
        match voice {
            Voice::User => String::new(),
            Voice::Think => self.think.clone(),
            Voice::Model => self.model.clone(),
            Voice::Shell => self.shell.clone(),
        }
    }
}

/// Prints the conversation, remembering which voice wrote last: switching
/// voices closes the current line first, so two voices never collapse onto
/// the same line (think text interleaved with answer deltas, tool output after
/// an answer, and so on).
pub struct Printer {
    theme: Theme,
    labels: Labels,
    open: RefCell<Option<Voice>>,
}

impl Printer {
    pub fn new(theme: Theme, labels: Labels) -> Self {
        Self {
            theme,
            labels,
            open: RefCell::new(None),
        }
    }

    /// Text of `voice`, in its colour; only the label is bold. The model's
    /// answer keeps the terminal's own colour: no style on the text itself.
    fn styled(&self, voice: Voice, text: &str) -> String {
        match voice {
            Voice::Model => text.to_string(),
            voice => text.color(self.theme.color(voice)).to_string(),
        }
    }

    /// Print `text` in `voice` on the current line, without touching the
    /// label nor the line state.
    fn print(&self, voice: Voice, text: &str) {
        crate::log::write(text);
        print!("{}", self.styled(voice, text));
        let _ = std::io::stdout().flush();
    }

    /// Print `text` in `voice`, opening its line (with the label) when the
    /// voice changed since the last text.
    pub fn write(&self, voice: Voice, text: &str) {
        if text.is_empty() {
            return;
        }
        let fresh = self.open.borrow().is_none();
        self.open(voice);
        if fresh {
            crate::log::write(&self.labels.label(voice));
        }
        self.print(voice, text);
    }

    /// Print `text` in the terminal's own colour, without its label, on the
    /// line already open: for text that follows the labelled line of the
    /// same voice, like the output of a tool under its `$ command` input.
    pub fn unlabeled(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        crate::log::write(text);
        print!("{}", text);
        let _ = std::io::stdout().flush();
    }

    /// Start the line of `voice`, printing its label. A voice change first
    /// ends the line the previous voice was writing, so two voices never
    /// share one line.
    pub fn open(&self, voice: Voice) {
        if self.open.borrow().is_some_and(|last| last == voice) {
            return;
        }
        self.close();
        let label = self.labels.label(voice);
        print!("{}", label.bold().color(self.theme.color(voice)));
        let _ = std::io::stdout().flush();
        *self.open.borrow_mut() = Some(voice);
    }

    /// Close the line being written, if any.
    pub fn close(&self) {
        if self.open.borrow().is_some() {
            *self.open.borrow_mut() = None;
            println!();
            crate::log::write("\n");
            let _ = std::io::stdout().flush();
        }
    }

    /// End the current line and start a bare one of `voice`, without its
    /// label: the line then belongs to the text that follows, like the output
    /// of a tool under its `$ command` input.
    pub fn newline(&self, voice: Voice) {
        self.close();
        *self.open.borrow_mut() = Some(voice);
        let _ = std::io::stdout().flush();
    }

    /// The colour of `voice`.
    pub fn color(&self, voice: Voice) -> Color {
        self.theme.color(voice)
    }
}

thread_local! {
    static PRINTER: RefCell<Option<Printer>> = const { RefCell::new(None) };
}

/// Install the printer used by `Printer::write`, `Printer::open` and `Printer::close`.
pub fn install(printer: Printer) {
    PRINTER.with(|slot| *slot.borrow_mut() = Some(printer));
}

fn with(f: impl FnOnce(&Printer)) {
    PRINTER.with(|slot| {
        if let Some(printer) = slot.borrow().as_ref() {
            f(printer);
        }
    });
}

/// The colour of `voice` from the installed printer, white when none is.
pub fn color(voice: Voice) -> Color {
    let mut color = Color::White;
    PRINTER.with(|slot| {
        if let Some(printer) = slot.borrow().as_ref() {
            color = printer.color(voice);
        }
    });
    color
}

/// Print `text` in `voice`.
pub fn write(voice: Voice, text: &str) {
    with(|printer| printer.write(voice, text))
}

/// Print `text` in the terminal's own colour, without its label, on a line of
/// its own when the voice changed: the output of a tool, which follows its
/// labelled `$ command` input.
pub fn unlabeled(text: &str) {
    with(|printer| printer.unlabeled(text))
}

/// End the current line and start a bare one of `voice`: no label, so the line
/// belongs to the text that follows it (see [`Printer::newline`]).
pub fn newline(voice: Voice) {
    with(|printer| printer.newline(voice))
}

/// Close whatever line the printer has open, if any: [`note`] uses this so a
/// note never shares a line with the voice before it.
pub fn close() {
    with(Printer::close)
}

/// A note of its own line, in a colour of its own and bold: closes the line
/// the previous voice left open, so a note never shares a line with another
/// voice.
pub fn note_styled(text: &str, color: Color, bold: bool) {
    close();
    crate::log::write(&format!("{text}\n"));
    if text.is_empty() {
        return;
    }
    let painted = text.color(color);
    println!("{}", if bold { painted.bold() } else { painted.dimmed() });
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// Dim text on its own line: closes the line the previous voice left open,
/// so a note never shares a line with another voice.
pub fn note(text: &str) {
    note_styled(text, Color::White, false);
}

/// The note of a request: the context size, the elapsed time and the rate,
/// bold in the colour of the voice that just spoke.
pub fn request_note(text: &str, voice: Voice) {
    note_styled(text, color(voice), true);
}

/// The footer of a tool call: the elapsed time and the round counter, bold in
/// the colour of the `$` when the command exited 0, bold red when it did not.
pub fn tool_footer(text: &str, exit: i32) {
    let color = if exit == 0 {
        color(Voice::Shell)
    } else {
        Color::Red
    };
    note_styled(text, color, true);
}

/// A note in bold red of its own line: an error, an interruption, a limit
/// reached.
pub fn note_red(text: &str) {
    note_styled(text, Color::Red, true);
}

/// Tool output as it reached the terminal: every escape sequence dropped
/// whole, its body and all, and every other control char dropped except
/// the whitespace -- spaces, tabs, line breaks -- the command prints as
/// its own text. The model still sees the raw output in the tool message.
pub fn printable(output: &str) -> String {
    let mut out = String::with_capacity(output.len());
    let mut chars = output.chars();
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
