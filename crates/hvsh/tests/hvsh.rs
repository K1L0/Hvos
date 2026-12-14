use hvsh::*;

fn tok(line: &str) -> Result<Vec<String>, ParseError> {
    let mut out = [""; MAX_ARGS];
    let n = tokenize(line, &mut out)?;
    Ok(out[..n].iter().map(|s| s.to_string()).collect())
}

fn v(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn tokenize_basic() {
    assert_eq!(
        tok("vm-create hello  web"),
        Ok(v(&["vm-create", "hello", "web"]))
    );
    assert_eq!(tok("\t a \t b  "), Ok(v(&["a", "b"])));
    assert_eq!(tok(""), Ok(v(&[])));
    assert_eq!(tok("   "), Ok(v(&[])));
}

#[test]
fn tokenize_quotes() {
    assert_eq!(
        tok("echo \"hello world\" x"),
        Ok(v(&["echo", "hello world", "x"]))
    );
    assert_eq!(tok("a \"\" b"), Ok(v(&["a", "", "b"])));
    assert_eq!(tok("echo \"abc"), Err(ParseError::UnterminatedQuote));
}

#[test]
fn tokenize_argument_limit() {
    assert_eq!(MAX_ARGS, 8);
    assert_eq!(tok("1 2 3 4 5 6 7 8").map(|t| t.len()), Ok(8));
    assert_eq!(tok("1 2 3 4 5 6 7 8 9"), Err(ParseError::TooManyArgs));
}

fn run(ed: &mut LineEditor, input: &[u8]) -> (Vec<Feed>, String) {
    let mut echo = String::new();
    let mut events = Vec::new();
    for &b in input {
        events.push(ed.feed(b, &mut echo));
    }
    (events, echo)
}

#[test]
fn editor_returns_a_line_on_enter() {
    let mut ed = LineEditor::new();
    let (ev, echo) = run(&mut ed, b"abc\r");
    assert_eq!(
        ev,
        vec![Feed::Pending, Feed::Pending, Feed::Pending, Feed::Line]
    );
    assert_eq!(echo, "abc\r\n");
    assert_eq!(ed.line(), "abc");
}

#[test]
fn editor_handles_crlf_and_bare_lf() {
    let mut ed = LineEditor::new();
    run(&mut ed, b"ab\r");
    let (ev, echo) = run(&mut ed, b"\n");
    assert_eq!(ev, vec![Feed::Pending]);
    assert_eq!(echo, "");
    let (ev, _) = run(&mut ed, b"x\r");
    assert_eq!(ev.last(), Some(&Feed::Line));
    assert_eq!(ed.line(), "x");
    let mut ed2 = LineEditor::new();
    let (ev, _) = run(&mut ed2, b"ab\n");
    assert_eq!(ev.last(), Some(&Feed::Line));
    assert_eq!(ed2.line(), "ab");
}

#[test]
fn editor_empty_line() {
    let mut ed = LineEditor::new();
    let (ev, echo) = run(&mut ed, b"\r");
    assert_eq!(ev, vec![Feed::Line]);
    assert_eq!(echo, "\r\n");
    assert_eq!(ed.line(), "");
}

#[test]
fn editor_backspace() {
    let mut ed = LineEditor::new();
    let (_, echo) = run(&mut ed, b"ab\x7f");
    assert_eq!(echo, "ab\x08 \x08");
    run(&mut ed, b"c\r");
    assert_eq!(ed.line(), "ac");
    let mut ed2 = LineEditor::new();
    let (_, echo) = run(&mut ed2, b"\x7f");
    assert_eq!(echo, "");
    run(&mut ed2, b"ab\x08c\r");
    assert_eq!(ed2.line(), "ac");
}

#[test]
fn editor_ctrl_u_clears_the_line() {
    let mut ed = LineEditor::new();
    let (_, echo) = run(&mut ed, b"abc\x15");
    assert_eq!(echo, "abc\x08 \x08\x08 \x08\x08 \x08");
    run(&mut ed, b"d\r");
    assert_eq!(ed.line(), "d");
}

#[test]
fn editor_ctrl_c_interrupts() {
    let mut ed = LineEditor::new();
    let (ev, echo) = run(&mut ed, b"abc\x03");
    assert_eq!(ev.last(), Some(&Feed::Interrupt));
    assert_eq!(echo, "abc^C\r\n");
    run(&mut ed, b"x\r");
    assert_eq!(ed.line(), "x");
}

#[test]
fn editor_ctrl_d() {
    let mut ed = LineEditor::new();
    let (ev, _) = run(&mut ed, b"\x04");
    assert_eq!(ev, vec![Feed::Eof]);
    let mut ed2 = LineEditor::new();
    let (ev, echo) = run(&mut ed2, b"a\x04");
    assert_eq!(ev, vec![Feed::Pending, Feed::Pending]);
    assert_eq!(echo, "a");
}

#[test]
fn editor_swallows_escape_sequences_and_junk() {
    let mut ed = LineEditor::new();
    let (ev, echo) = run(&mut ed, b"\x1b[A");
    assert_eq!(ev, vec![Feed::Pending, Feed::Pending, Feed::Pending]);
    assert_eq!(echo, "");
    run(&mut ed, b"q\r");
    assert_eq!(ed.line(), "q");
    let mut ed2 = LineEditor::new();
    let (_, echo) = run(&mut ed2, b"\x01\x80\xff");
    assert_eq!(echo, "");
}

#[test]
fn editor_caps_the_line_length() {
    assert_eq!(LINE_MAX, 128);
    let mut ed = LineEditor::new();
    let mut input = vec![b'a'; LINE_MAX + 10];
    input.push(b'\r');
    let (_, echo) = run(&mut ed, &input);
    assert_eq!(ed.line().len(), LINE_MAX);
    assert_eq!(echo.len(), LINE_MAX + 2);
}

const SPECS: &[CmdSpec] = &[
    CmdSpec {
        name: "vm-list",
        usage: "vm-list",
        help: "list domains",
    },
    CmdSpec {
        name: "vm-kill",
        usage: "vm-kill <id>",
        help: "destroy a domain",
    },
];

struct Fake {
    calls: Vec<(String, Vec<String>)>,
}

impl Fake {
    fn new() -> Self {
        Fake { calls: Vec::new() }
    }
}

impl Backend for Fake {
    fn commands(&self) -> &'static [CmdSpec] {
        SPECS
    }
    fn execute(
        &mut self,
        name: &str,
        args: &[&str],
        out: &mut dyn core::fmt::Write,
    ) -> Result<(), CmdError> {
        self.calls.push((
            name.to_string(),
            args.iter().map(|s| s.to_string()).collect(),
        ));
        match name {
            "vm-list" => {
                out.write_str("ID NAME\n").unwrap();
                Ok(())
            }
            "vm-kill" => {
                if args.len() != 1 {
                    Err(CmdError::Usage)
                } else if args[0] == "9" {
                    Err(CmdError::Msg("no such domain"))
                } else {
                    Ok(())
                }
            }
            _ => Err(CmdError::Usage),
        }
    }
}

fn dis(be: &mut Fake, line: &str) -> (Outcome, String) {
    let mut out = String::new();
    let r = dispatch(line, be, &mut out);
    (r, out)
}

#[test]
fn dispatch_ignores_empty_lines() {
    let mut be = Fake::new();
    assert_eq!(dis(&mut be, ""), (Outcome::Continue, String::new()));
    assert_eq!(dis(&mut be, "   "), (Outcome::Continue, String::new()));
    assert!(be.calls.is_empty());
}

#[test]
fn dispatch_help_lists_builtins_and_backend_commands() {
    let mut be = Fake::new();
    let (r, out) = dis(&mut be, "help");
    assert_eq!(r, Outcome::Continue);
    for needle in [
        "commands:",
        "help",
        "echo",
        "quit",
        "vm-list",
        "list domains",
        "vm-kill <id>",
        "destroy a domain",
    ] {
        assert!(out.contains(needle), "help output lacks {needle:?}: {out}");
    }
    assert!(be.calls.is_empty());
}

const GROUP_SPECS: &[CmdSpec] = &[
    CmdSpec {
        name: "vm-list",
        usage: "vm-list",
        help: "list domains",
    },
    CmdSpec {
        name: "vm-widget-test",
        usage: "vm-widget-test",
        help: "verify widgets",
    },
    CmdSpec {
        name: "host-net-probe",
        usage: "host-net-probe",
        help: "probe the NIC",
    },
];

struct Grouped;

impl Backend for Grouped {
    fn commands(&self) -> &'static [CmdSpec] {
        GROUP_SPECS
    }
    fn execute(
        &mut self,
        _name: &str,
        _args: &[&str],
        _out: &mut dyn core::fmt::Write,
    ) -> Result<(), CmdError> {
        Ok(())
    }
    fn help_groups(&self) -> Option<&'static [HelpGroup]> {
        Some(&[HelpGroup {
            title: "System & Diagnostics",
            names: &["vm-list", "vm-widget-test"],
        }])
    }
}

#[test]
fn dispatch_grouped_help_hides_tests_behind_the_flag() {
    let mut be = Grouped;
    let mut out = String::new();
    dispatch("help", &mut be, &mut out);
    assert!(out.contains("commands:"));
    assert!(out.contains("System & Diagnostics:"));
    assert!(out.contains("vm-list"));
    assert!(!out.contains("vm-widget-test"), "test leaked: {out}");
    assert!(!out.contains("host-net-probe"), "probe leaked: {out}");
    assert!(out.contains("run 'help --tests' for automated verification suites"));

    let mut out = String::new();
    dispatch("help --tests", &mut be, &mut out);
    assert!(out.contains("verification suites:"));
    assert!(out.contains("vm-widget-test"));
    assert!(out.contains("host-net-probe"));
    assert!(!out.contains("vm-list "), "operator cmd leaked: {out}");

    let mut out = String::new();
    dispatch("help all", &mut be, &mut out);
    assert!(out.contains("vm-widget-test"));
}

#[test]
fn dispatch_echo_and_quit() {
    let mut be = Fake::new();
    assert_eq!(
        dis(&mut be, "echo a  b"),
        (Outcome::Continue, "a b\n".to_string())
    );
    assert_eq!(dis(&mut be, "echo"), (Outcome::Continue, "\n".to_string()));
    assert_eq!(dis(&mut be, "quit").0, Outcome::Quit);
    assert_eq!(dis(&mut be, "exit").0, Outcome::Quit);
    assert!(be.calls.is_empty());
}

#[test]
fn dispatch_calls_the_backend() {
    let mut be = Fake::new();
    let (r, out) = dis(&mut be, "vm-list");
    assert_eq!(r, Outcome::Continue);
    assert!(out.contains("ID NAME"));
    dis(&mut be, "vm-kill 3");
    assert_eq!(
        be.calls,
        vec![
            ("vm-list".to_string(), v(&[])),
            ("vm-kill".to_string(), v(&["3"]))
        ]
    );
}

#[test]
fn dispatch_reports_usage_and_errors() {
    let mut be = Fake::new();
    assert_eq!(
        dis(&mut be, "vm-kill"),
        (Outcome::Continue, "usage: vm-kill <id>\n".to_string())
    );
    assert_eq!(
        dis(&mut be, "vm-kill 9"),
        (Outcome::Continue, "error: no such domain\n".to_string())
    );
}

#[test]
fn dispatch_unknown_command() {
    let mut be = Fake::new();
    assert_eq!(
        dis(&mut be, "nope x"),
        (
            Outcome::Continue,
            "unknown command 'nope' (try 'help')\n".to_string()
        )
    );
    assert!(be.calls.is_empty());
}

#[test]
fn dispatch_parse_errors() {
    let mut be = Fake::new();
    assert_eq!(
        dis(&mut be, "echo \"abc"),
        (
            Outcome::Continue,
            "parse error: unterminated quote\n".to_string()
        )
    );
    assert_eq!(
        dis(&mut be, "1 2 3 4 5 6 7 8 9"),
        (
            Outcome::Continue,
            "parse error: too many arguments\n".to_string()
        )
    );
    assert!(be.calls.is_empty());
}
