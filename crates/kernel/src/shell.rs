//! Interactive serial shell (feature `shell`): hvsh front end + hypervisor commands.

use core::fmt::Write;

use arch_x86_64::serial::{Serial, try_read_byte};
use arch_x86_64::svm;
use hvsh::{Backend, CmdError, CmdSpec, Feed, LineEditor, Outcome};

const COMMANDS: &[CmdSpec] = &[
    CmdSpec {
        name: "sys-info",
        usage: "sys-info",
        help: "show hypervisor, CPU and memory summary",
    },
    CmdSpec {
        name: "mem",
        usage: "mem",
        help: "print free and total frames",
    },
];

/// (free, total) frames from the global frame allocator.
fn frames() -> (u64, u64) {
    let guard = crate::memory::FRAMES.lock();
    let a = guard.as_ref().expect("FRAMES not initialized");
    (a.free_frames(), a.total_frames())
}

pub struct ShellBackend;

impl Backend for ShellBackend {
    fn commands(&self) -> &'static [CmdSpec] {
        COMMANDS
    }

    fn execute(&mut self, name: &str, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if !args.is_empty() {
            return Err(CmdError::Usage);
        }
        match name {
            "sys-info" => {
                let mut buf = [0u8; 48];
                let brand = arch_x86_64::cpu::brand(&mut buf).unwrap_or("unknown");
                let (nrips, npt, asids) = match svm::probe() {
                    Ok(c) => (c.nrips, c.npt, c.asids),
                    Err(_) => (false, false, 0),
                };
                let (free, total) = frames();
                let _ = writeln!(out, "hvos    : 0.1");
                let _ = writeln!(out, "cpu     : {}", brand);
                let _ = writeln!(out, "svm     : nrips={} npt={} asids={}", nrips, npt, asids);
                let _ = writeln!(out, "frames  : {} free of {}", free, total);
                Ok(())
            }
            "mem" => {
                let (free, total) = frames();
                let _ = writeln!(out, "mem: free={} total={}", free, total);
                Ok(())
            }
            _ => Err(CmdError::Msg("unknown command")),
        }
    }
}

/// Run the shell forever; `quit` exits QEMU.
pub fn run() -> ! {
    // `Serial` already translates '\n' to "\r\n", so it serves as the sink.
    let mut serial = Serial;
    let mut backend = ShellBackend;
    let mut editor = LineEditor::new();
    let _ = writeln!(serial, "[hvos] shell ready");
    let _ = write!(serial, "hvos> ");
    loop {
        let Some(b) = try_read_byte() else {
            core::hint::spin_loop();
            continue;
        };
        match editor.feed(b, &mut Serial) {
            Feed::Pending => {}
            Feed::Line => {
                if hvsh::dispatch(editor.line(), &mut backend, &mut serial) == Outcome::Quit {
                    quit(&mut serial);
                }
                let _ = write!(serial, "hvos> ");
            }
            Feed::Interrupt => {
                let _ = write!(serial, "hvos> ");
            }
            Feed::Eof => quit(&mut serial),
        }
    }
}

fn quit(serial: &mut Serial) -> ! {
    let _ = writeln!(serial, "bye");
    arch_x86_64::cpu::qemu_exit(0x10)
}
