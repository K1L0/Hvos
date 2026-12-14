//! hvsh: pure-logic control shell (tokenizer, line editor, command dispatch).
#![no_std]

use core::fmt::Write;

pub const MAX_ARGS: usize = 8;
pub const LINE_MAX: usize = 128;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ParseError {
    UnterminatedQuote,
    TooManyArgs,
}

/// Split `line` into tokens (space/tab separated, a leading `"` quotes to the next `"`).
pub fn tokenize<'a>(line: &'a str, out: &mut [&'a str; MAX_ARGS]) -> Result<usize, ParseError> {
    let mut rest = line;
    let mut n = 0;
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            return Ok(n);
        }
        let tok;
        if let Some(after) = rest.strip_prefix('"') {
            let end = after.find('"').ok_or(ParseError::UnterminatedQuote)?;
            tok = &after[..end];
            rest = &after[end + 1..];
        } else {
            let end = rest.find([' ', '\t']).unwrap_or(rest.len());
            tok = &rest[..end];
            rest = &rest[end..];
        }
        if n == MAX_ARGS {
            return Err(ParseError::TooManyArgs);
        }
        out[n] = tok;
        n += 1;
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Feed {
    Pending,
    Line,
    Interrupt,
    Eof,
}

pub struct LineEditor {
    buf: [u8; LINE_MAX],
    len: usize,
    /// 0 = none, 1 = saw ESC, 2 = saw ESC '[' (one more byte to swallow)
    esc: u8,
    finished: bool,
    last_was_cr: bool,
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl LineEditor {
    pub const fn new() -> Self {
        LineEditor {
            buf: [0; LINE_MAX],
            len: 0,
            esc: 0,
            finished: false,
            last_was_cr: false,
        }
    }

    pub fn line(&self) -> &str {
        // Only printable ASCII is ever stored, so this cannot fail.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn feed(&mut self, b: u8, out: &mut dyn Write) -> Feed {
        if self.finished {
            self.len = 0;
            self.finished = false;
        }
        let was_cr = self.last_was_cr;
        self.last_was_cr = false;

        match self.esc {
            1 => {
                self.esc = if b == b'[' { 2 } else { 0 };
                return Feed::Pending;
            }
            2 => {
                self.esc = 0;
                return Feed::Pending;
            }
            _ => {}
        }

        match b {
            0x1B => {
                self.esc = 1;
                Feed::Pending
            }
            b'\n' if was_cr => Feed::Pending,
            b'\r' | b'\n' => {
                self.last_was_cr = b == b'\r';
                self.finished = true;
                let _ = out.write_str("\r\n");
                Feed::Line
            }
            0x08 | 0x7F => {
                if self.len > 0 {
                    self.len -= 1;
                    let _ = out.write_str("\x08 \x08");
                }
                Feed::Pending
            }
            0x15 => {
                for _ in 0..self.len {
                    let _ = out.write_str("\x08 \x08");
                }
                self.len = 0;
                Feed::Pending
            }
            0x03 => {
                self.len = 0;
                let _ = out.write_str("^C\r\n");
                Feed::Interrupt
            }
            0x04 => {
                if self.len == 0 {
                    Feed::Eof
                } else {
                    Feed::Pending
                }
            }
            0x20..=0x7E => {
                if self.len < LINE_MAX {
                    self.buf[self.len] = b;
                    self.len += 1;
                    let _ = out.write_char(b as char);
                }
                Feed::Pending
            }
            _ => Feed::Pending,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum CmdError {
    Usage,
    Msg(&'static str),
}

#[derive(Clone, Copy)]
pub struct CmdSpec {
    pub name: &'static str,
    pub usage: &'static str,
    pub help: &'static str,
}

/// One titled section of the grouped operator help (card 42.0). Backends that return
/// [`Backend::help_groups`] get a concise daily-driver `help`; every `*-test` / `*-probe` /
/// `*-bench` command is hidden behind `help --tests` (or `help all`).
#[derive(Clone, Copy)]
pub struct HelpGroup {
    pub title: &'static str,
    pub names: &'static [&'static str],
}

pub trait Backend {
    fn commands(&self) -> &'static [CmdSpec];
    fn execute(&mut self, name: &str, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError>;
    /// Optional grouped operator help layout. `None` keeps the flat command dump.
    fn help_groups(&self) -> Option<&'static [HelpGroup]> {
        None
    }
}

/// True for automated verification commands hidden from the grouped operator help.
pub fn is_test_command(name: &str) -> bool {
    name.ends_with("-test") || name.ends_with("-probe") || name.ends_with("-bench")
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    Continue,
    Quit,
}

const BUILTINS: &[(&str, &str)] = &[
    ("help", "show this list"),
    ("echo <text...>", "print the arguments"),
    ("quit", "leave the shell"),
];

fn help_line(out: &mut dyn Write, usage: &str, help: &str) {
    let _ = writeln!(out, "  {:<24} {}", usage, help);
}

/// Flat fallback used by backends without a grouped layout (pre-42.0 behaviour).
fn help_flat(be: &dyn Backend, out: &mut dyn Write) {
    let _ = out.write_str("commands:\n");
    for (u, h) in BUILTINS {
        help_line(out, u, h);
    }
    for spec in be.commands() {
        help_line(out, spec.usage, spec.help);
    }
}

/// Concise daily-driver help: builtins, then the backend's titled groups. Every
/// `*-test` / `*-probe` / `*-bench` command is omitted (see `help --tests`).
fn help_grouped(be: &dyn Backend, groups: &[HelpGroup], out: &mut dyn Write) {
    let _ = out.write_str("commands:\n");
    for (u, h) in BUILTINS {
        help_line(out, u, h);
    }
    for group in groups {
        let mut printed = false;
        for spec in be.commands() {
            if group.names.contains(&spec.name) && !is_test_command(spec.name) {
                if !printed {
                    let _ = writeln!(out, "\n{}:", group.title);
                    printed = true;
                }
                help_line(out, spec.usage, spec.help);
            }
        }
    }
    let _ = out.write_str("\nrun 'help --tests' for automated verification suites\n");
}

/// Full automated verification catalogue: every `*-test`, `*-probe` and `*-bench` command.
fn help_tests(be: &dyn Backend, out: &mut dyn Write) {
    let _ = out.write_str("verification suites:\n");
    let mut printed = false;
    for spec in be.commands() {
        if is_test_command(spec.name) {
            help_line(out, spec.usage, spec.help);
            printed = true;
        }
    }
    if !printed {
        let _ = out.write_str("  (none)\n");
    }
}

pub fn dispatch(line: &str, be: &mut dyn Backend, out: &mut dyn Write) -> Outcome {
    let mut toks = [""; MAX_ARGS];
    let n = match tokenize(line, &mut toks) {
        Ok(n) => n,
        Err(ParseError::UnterminatedQuote) => {
            let _ = out.write_str("parse error: unterminated quote\n");
            return Outcome::Continue;
        }
        Err(ParseError::TooManyArgs) => {
            let _ = out.write_str("parse error: too many arguments\n");
            return Outcome::Continue;
        }
    };
    if n == 0 {
        return Outcome::Continue;
    }
    let name = toks[0];
    let args = &toks[1..n];
    match name {
        "help" => {
            match args {
                [] => match be.help_groups() {
                    Some(groups) => help_grouped(be, groups, out),
                    None => help_flat(be, out),
                },
                ["--tests"] | ["all"] => help_tests(be, out),
                _ => {
                    let _ = out.write_str("usage: help [--tests | all]\n");
                }
            }
            return Outcome::Continue;
        }
        "echo" => {
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    let _ = out.write_str(" ");
                }
                let _ = out.write_str(a);
            }
            let _ = out.write_str("\n");
            return Outcome::Continue;
        }
        "quit" | "exit" => return Outcome::Quit,
        _ => {}
    }
    match be.commands().iter().find(|s| s.name == name) {
        Some(spec) => match be.execute(name, args, out) {
            Ok(()) => {}
            Err(CmdError::Usage) => {
                let _ = writeln!(out, "usage: {}", spec.usage);
            }
            Err(CmdError::Msg(m)) => {
                let _ = writeln!(out, "error: {}", m);
            }
        },
        None => {
            let _ = writeln!(out, "unknown command '{}' (try 'help')", name);
        }
    }
    Outcome::Continue
}
