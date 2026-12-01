//! Interactive serial shell (feature `shell`): hvsh front end + hypervisor commands.

use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::fmt::Write;

use arch_x86_64::serial::{Serial, try_read_byte};
use arch_x86_64::svm;
use spin::Mutex;

use crate::domain::Domain;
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
    CmdSpec {
        name: "vm-create",
        usage: "vm-create <hello|npf> [name]",
        help: "create a domain",
    },
    CmdSpec {
        name: "vm-list",
        usage: "vm-list",
        help: "list domains",
    },
    CmdSpec {
        name: "vm-run",
        usage: "vm-run [id]",
        help: "run ready domains",
    },
    CmdSpec {
        name: "vm-kill",
        usage: "vm-kill <id>",
        help: "destroy a domain and free its memory",
    },
];

/// (free, total) frames from the global frame allocator.
fn frames() -> (u64, u64) {
    let guard = crate::memory::FRAMES.lock();
    let a = guard.as_ref().expect("FRAMES not initialized");
    (a.free_frames(), a.total_frames())
}

const NO_NPT: &str = "nested paging unavailable (use KVM)";
const MAX_LIVE_DOMAINS: usize = 8;
/// Free frames required before building a guest (256 RAM + page tables + VMCB, with margin).
const CREATE_MIN_FRAMES: u64 = 320;

/// Persistent domain table; ids start at 1 and are never reused within a boot.
struct DomTable {
    doms: Vec<Domain>,
    next_id: u32,
}

// SAFETY: the hypervisor runs on a single CPU and the table is only touched from the
// shell loop, so the raw pointers inside Domain are never accessed concurrently.
unsafe impl Send for DomTable {}

static DOMAINS: Mutex<DomTable> = Mutex::new(DomTable {
    doms: Vec::new(),
    next_id: 1,
});

pub struct ShellBackend {
    /// Set when SVM was enabled with nested paging at shell start.
    caps: Option<svm::SvmCaps>,
}

impl ShellBackend {
    fn vm_create(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if args.is_empty() || args.len() > 2 {
            return Err(CmdError::Usage);
        }
        let caps = self.caps.ok_or(CmdError::Msg(NO_NPT))?;
        let (pname, bytes): (&'static str, &[u8]) = match args[0] {
            "hello" => ("hello", crate::payloads::hello()),
            "npf" => ("npf", crate::payloads::npf()),
            _ => return Err(CmdError::Msg("unknown payload (use hello or npf)")),
        };
        let mut t = DOMAINS.lock();
        if t.doms.len() >= MAX_LIVE_DOMAINS {
            return Err(CmdError::Msg("too many domains"));
        }
        if frames().0 < CREATE_MIN_FRAMES {
            return Err(CmdError::Msg("out of memory"));
        }
        let id = t.next_id;
        t.next_id += 1;
        let name = match args.get(1) {
            Some(n) => n.to_string(),
            None => format!("d{}", id),
        };
        let asids = caps.asids.max(2);
        let asid = (id - 1) % (asids - 1) + 1;
        let dom = Domain::create(
            crate::hv::hhdm(),
            caps,
            id,
            asid,
            name.clone(),
            pname,
            bytes,
        );
        t.doms.push(dom);
        let _ = writeln!(out, "created domain {} ({}) payload={}", id, name, pname);
        Ok(())
    }

    fn vm_list(&mut self, out: &mut dyn Write) -> Result<(), CmdError> {
        self.caps.ok_or(CmdError::Msg(NO_NPT))?;
        let t = DOMAINS.lock();
        if t.doms.is_empty() {
            let _ = writeln!(out, "no domains");
            return Ok(());
        }
        let _ = writeln!(out, "ID NAME STATE PAYLOAD");
        for d in t.doms.iter() {
            let _ = writeln!(
                out,
                "{} {} {} {}",
                d.id,
                d.name,
                d.status.as_str(),
                d.payload
            );
        }
        Ok(())
    }

    fn vm_kill(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if args.len() != 1 {
            return Err(CmdError::Usage);
        }
        self.caps.ok_or(CmdError::Msg(NO_NPT))?;
        let no_dom = CmdError::Msg("no such domain");
        let id = args[0].parse::<u32>().map_err(|_| no_dom)?;
        let mut t = DOMAINS.lock();
        let pos = t
            .doms
            .iter()
            .position(|d| d.id == id)
            .ok_or(CmdError::Msg("no such domain"))?;
        t.doms.remove(pos).destroy();
        let _ = writeln!(out, "killed domain {}", id);
        Ok(())
    }

    fn vm_run(&mut self, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        if args.len() > 1 {
            return Err(CmdError::Usage);
        }
        self.caps.ok_or(CmdError::Msg(NO_NPT))?;
        let only = match args.first() {
            Some(a) => Some(a.parse::<u32>().map_err(|_| CmdError::Usage)?),
            None => None,
        };
        let mut t = DOMAINS.lock();
        if only.is_some_and(|id| !t.doms.iter().any(|d| d.id == id)) {
            return Err(CmdError::Msg("no such domain"));
        }
        if !crate::sched::run_selected(crate::hv::hhdm(), &mut t.doms, only) {
            let _ = writeln!(out, "nothing to run");
        }
        Ok(())
    }
}

impl Backend for ShellBackend {
    fn commands(&self) -> &'static [CmdSpec] {
        COMMANDS
    }

    fn execute(&mut self, name: &str, args: &[&str], out: &mut dyn Write) -> Result<(), CmdError> {
        match name {
            "vm-create" => return self.vm_create(args, out),
            "vm-run" => return self.vm_run(args, out),
            "vm-kill" => return self.vm_kill(args, out),
            "vm-list" if args.is_empty() => return self.vm_list(out),
            _ => {}
        }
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
    let caps = enable_svm();
    let svm_on = caps.is_some();
    let mut backend = ShellBackend { caps };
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
                    quit(&mut serial, svm_on);
                }
                let _ = write!(serial, "hvos> ");
            }
            Feed::Interrupt => {
                let _ = write!(serial, "hvos> ");
            }
            Feed::Eof => quit(&mut serial, svm_on),
        }
    }
}

/// Enable SVM once for the whole session when nested paging and nRIP are available.
fn enable_svm() -> Option<svm::SvmCaps> {
    let caps = svm::probe().ok().filter(|c| c.npt && c.nrips)?;
    match svm::enable(&mut crate::hv::KernelFrames) {
        Ok(_) => Some(caps),
        Err(e) => {
            arch_x86_64::serial_println!("[svm] shell enable failed: {:?}", e);
            None
        }
    }
}

fn quit(serial: &mut Serial, svm_on: bool) -> ! {
    if svm_on {
        svm::disable();
    }
    let _ = writeln!(serial, "bye");
    arch_x86_64::cpu::qemu_exit(0x10)
}
