//! Hypercall dispatch (ABI: docs/ABI.md). Issued with VMMCALL; number in RAX.

use hv_abi::ClipboardOp;
use hv_abi::{Errno, Hc, HvResult};

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::domain::{Domain, MAX_LIVE_DOMAINS, Status, TABLE};
use crate::mem3::HhdmMem;

pub enum Outcome {
    Resume,
    Yield,
    Halt,
    Fatal,
}

const MAX_CONSOLE: u64 = 256;
const MAX_IMAGE: u64 = 512 * 1024;
const MAX_LINUX_BZIMAGE: u64 = 8 * 1024 * 1024;
const MAX_LINUX_INITRD: u64 = 8 * 1024 * 1024;
const MAX_LINUX_CMDLINE: u64 = 1024;
const MAX_LINUX_DISK: u64 = 12 * 1024 * 1024;
/// Largest virtio-blk capacity a `LinuxLoadReq` may ask for (`disk_cap_mib`).
const MAX_LINUX_DISK_CAP_MIB: u32 = 128;
/// Up to 3 GiB (strictly below the 32-bit PCI MMIO hole at `0xFE00_0000`, keeping E820 at 3
/// entries): a Linux guest needs one contiguous extent so its virtio devices can see all RAM.
const MAX_MEM_PAGES: u64 = 786_432;
/// Free frames that must remain beyond the requested RAM (tables, VMCB, IOPM, MSRPM, margin).
const CREATE_MARGIN_FRAMES: u64 = 64;

/// Set by the privileged `Hc::Shutdown`; read by the host code that runs `dom0`.
static SHUTDOWN: AtomicBool = AtomicBool::new(false);
static LINE_START: AtomicBool = AtomicBool::new(true);
static LAST_DOM: AtomicU32 = AtomicU32::new(0);

/// True once a privileged domain issued `Hc::Shutdown`.
#[allow(dead_code)]
pub fn shutdown_requested() -> bool {
    SHUTDOWN.load(Ordering::Relaxed)
}

/// Handle a VMMCALL exit of `dom`. `hhdm` is used to read guest memory.
pub fn dispatch(hhdm: u64, dom: &mut Domain) -> Outcome {
    let cpl = dom.vcpu.view().u16_at(svm_defs::OFF_CPL) & 0xFF;
    if cpl != 0 {
        arch_x86_64::serial_println!(
            "[svm] guest exception vec=13 (#GP(0) injected, vmmcall at cpl={})",
            cpl
        );
        dom.vcpu.view().set_u64(
            svm_defs::OFF_EVENT_INJ,
            svm_defs::event_inj(13, svm_defs::EVT_EXCEPTION, Some(0)),
        );
        return Outcome::Resume;
    }
    let mut outcome = Outcome::Resume;
    let hc_num = dom.vcpu.rax();
    let res: HvResult = match Hc::from_u64(hc_num) {
        Some(Hc::Version) => Ok(hv_abi::version_word(
            hv_abi::ABI_VERSION,
            hv_abi::HV_VERSION,
        )),
        Some(Hc::ConsoleWrite) => console_write(hhdm, dom),
        Some(Hc::ConsoleRead) => console_read(hhdm, dom),
        Some(Hc::SysInfo) => sys_info(hhdm, dom),
        Some(Hc::SchedYield) => {
            outcome = Outcome::Yield;
            Ok(0)
        }
        Some(hc) if needs_privilege(&hc) && !dom.privileged => {
            audit_deny(dom.id, hc as u32, 0);
            Err(Errno::Perm)
        }
        Some(Hc::DomCreate) => dom_create(hhdm, dom),
        Some(Hc::DomBuild) => dom_build(hhdm, dom),
        Some(Hc::DomUnpause) => dom_unpause(hhdm, dom),
        Some(Hc::DomPause) => dom_pause(dom),
        Some(Hc::DomDestroy) => dom_destroy(hhdm, dom),
        Some(Hc::DomList) => dom_list(hhdm, dom),
        Some(Hc::DomLoadLinux) => dom_load_linux(hhdm, dom),
        Some(Hc::Shutdown) => {
            arch_x86_64::serial_println!("[hvos] halt requested by d{}", dom.id);
            SHUTDOWN.store(true, Ordering::Relaxed);
            outcome = Outcome::Halt;
            Ok(0)
        }
        Some(Hc::DomConsoleInput) => dom_console_input(dom),
        Some(Hc::DomSetViewport) => dom_set_viewport(hhdm, dom),
        Some(Hc::DomGpuMode) => dom_gpu_mode(dom),
        Some(Hc::SmpInfo) => smp_info(hhdm, dom),
        Some(Hc::DomSmpRun) => dom_smp_run(hhdm, dom),
        Some(Hc::DomSetCaps) => dom_set_caps(hhdm, dom),
        Some(Hc::DomClipboard) => dom_clipboard(hhdm, dom),
        Some(Hc::DomClipboardOp) => dom_clipboard_op(hhdm, dom),
        Some(Hc::DomFileDiodeOp) => dom_file_diode_op(hhdm, dom),
        Some(Hc::DomSnapshotOp) => dom_snapshot_op(hhdm, dom),
        Some(Hc::DomPkgOp) => dom_pkg_op(hhdm, dom),
        Some(Hc::DomTemplateOp) => dom_template_op(hhdm, dom),
        Some(Hc::DomUsbOp) => dom_usb_op(hhdm, dom),
        Some(Hc::NetAttach) => net_attach(dom),
        Some(Hc::DomFileXfer) => dom_file_xfer(hhdm, dom),
        Some(Hc::DomSetVcpus) => dom_set_vcpus(hhdm, dom),
        Some(Hc::DomSetFocus) => dom_set_focus(hhdm, dom),
        Some(Hc::DomSendInput) => dom_send_input(hhdm, dom),
        Some(Hc::DomNetIo) => dom_net_io(hhdm, dom),
        Some(Hc::HostNetIo) => host_net_io(hhdm, dom),
        Some(Hc::HostBlkIo) => host_blk_io(hhdm, dom),
        Some(Hc::DomSetDisk) => dom_set_disk(hhdm, dom),
        Some(Hc::GrantOffer) => {
            if dom.caps & hv_abi::CAP_GRANT_OFFER == 0 {
                audit_deny(dom.id, Hc::GrantOffer as u32, hv_abi::CAP_GRANT_OFFER);
                Err(Errno::Perm)
            } else {
                let (gpa, flags) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
                crate::grant::offer(hhdm, dom, gpa, flags)
            }
        }
        Some(Hc::GrantMap) => {
            match read_struct::<hv_abi::GrantMapReq>(hhdm, dom, dom.vcpu.regs.rdi) {
                Ok(req) => crate::grant::map(hhdm, dom, req),
                Err(e) => Err(e),
            }
        }
        Some(Hc::GrantUnmap) => {
            let gpa = dom.vcpu.regs.rdi;
            crate::grant::unmap(hhdm, dom, gpa)
        }
        Some(Hc::GrantRevoke) => crate::grant::revoke(dom, dom.vcpu.regs.rdi),
        Some(Hc::EventBind) => {
            match read_struct::<hv_abi::EventBindReq>(hhdm, dom, dom.vcpu.regs.rdi) {
                // The peer is the sender; the caller receives `vector`.
                Ok(req) => crate::event::bind(req.peer_domid, dom.id, req.vector),
                Err(e) => Err(e),
            }
        }
        Some(Hc::EventSend) => match domid_arg(dom.vcpu.regs.rdi) {
            Ok(peer) => crate::event::send(dom.id, peer, None),
            Err(e) => Err(e),
        },
        Some(Hc::VirqInject) => match (domid_arg(dom.vcpu.regs.rdi), dom.vcpu.regs.rsi) {
            (Ok(target), v) if v <= 0xFF => crate::event::inject(target, v as u8, None),
            (Ok(_), _) => Err(Errno::Inval),
            (Err(e), _) => Err(e),
        },
        _ => Err(Errno::NoSys),
    };
    // Record hypercall for flight recorder (card 36.0).
    crate::trace::record_hypercall(
        dom.id as u16,
        dom.active_vcpu as u8,
        hc_num,
        dom.vcpu.regs.rdi,
        dom.vcpu.regs.rsi,
    );
    if let Err(err) = res {
        let log_unexpected = matches!(
            (Hc::from_u64(hc_num), err),
            (
                Some(Hc::GrantMap | Hc::GrantUnmap),
                Errno::Exist | Errno::Fault | Errno::NoMem
            ) | (
                Some(Hc::DomCreate | Hc::DomBuild | Hc::DomDestroy | Hc::DomLoadLinux),
                Errno::Fault | Errno::Exist | Errno::NoMem
            )
        );
        if log_unexpected {
            arch_x86_64::serial_println!(
                "[hc] err op={}({}) dom={} arg0={:#x} err={}({})",
                Hc::name_from_u64(hc_num),
                hc_num,
                dom.id,
                dom.vcpu.regs.rdi,
                err as i64,
                err.reason()
            );
        }
    }
    dom.vcpu.set_rax(hv_abi::encode(res) as u64);
    // SAFETY: NPT is enabled and nrips was checked, so nRIP is used (no byte decoding).
    if !unsafe { dom.vcpu.advance_rip() } {
        return Outcome::Fatal;
    }
    outcome
}

fn console_write(hhdm: u64, dom: &mut Domain) -> HvResult {
    let (gpa, len) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
    if len > MAX_CONSOLE {
        return Err(Errno::Inval);
    }
    let mut buf = [0u8; MAX_CONSOLE as usize];
    let buf = &mut buf[..len as usize];
    gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, gpa, buf).map_err(|_| Errno::Fault)?;
    for chunk in buf.split_inclusive(|&b| b == b'\n') {
        let prev_dom = LAST_DOM.swap(dom.id, Ordering::Relaxed);
        let at_start = LINE_START.load(Ordering::Relaxed);
        if at_start || prev_dom != dom.id {
            if !at_start {
                arch_x86_64::serial_println!();
            }
            arch_x86_64::serial_print!("[hc] (d{}) ", dom.id);
        }
        let mut rest: &[u8] = chunk;
        while !rest.is_empty() {
            match core::str::from_utf8(rest) {
                Ok(s) => {
                    arch_x86_64::serial_print!("{}", s);
                    break;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    if let Ok(s) = core::str::from_utf8(&rest[..good]) {
                        arch_x86_64::serial_print!("{}", s);
                    }
                    arch_x86_64::serial_print!("?");
                    let bad = e.error_len().unwrap_or(rest.len() - good);
                    rest = &rest[good + bad..];
                }
            }
        }
        LINE_START.store(chunk.last() == Some(&b'\n'), Ordering::Relaxed);
    }
    crate::fb::console_write(dom.id, dom.privileged, buf);
    Ok(len)
}

/// `ConsoleRead`: rdi = guest buffer GPA, rsi = max length (<= 256). Returns bytes copied.
fn console_read(hhdm: u64, dom: &mut Domain) -> HvResult {
    let (gpa, len) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
    if len > MAX_CONSOLE {
        return Err(Errno::Inval);
    }
    let mut buf = [0u8; MAX_CONSOLE as usize];
    let mut n = 0;
    let usb_console_active =
        crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed) == hv_abi::FOCUS_NONE;
    while n < len as usize {
        let next = arch_x86_64::serial::try_read_byte().or_else(|| {
            if usb_console_active {
                crate::xhci::try_read_ascii()
            } else {
                None
            }
        });
        match next {
            Some(b) => {
                buf[n] = b;
                n += 1;
            }
            None => break,
        }
    }
    if n > 0 {
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, &buf[..n])
            .map_err(|_| Errno::Fault)?;
    }
    Ok(n as u64)
}

/// `SysInfo`: rdi = guest GPA of a `hv_abi::SysInfo` buffer.
fn sys_info(hhdm: u64, dom: &mut Domain) -> HvResult {
    let gpa = dom.vcpu.regs.rdi;
    let (free, total) = {
        let guard = crate::memory::FRAMES.lock();
        match guard.as_ref() {
            Some(a) => (a.free_frames(), a.total_frames()),
            None => (0, 0),
        }
    };
    // CPUID leaf 0 is always valid; vendor string is EBX, EDX, ECX.
    let v = core::arch::x86_64::__cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&v.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&v.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&v.ecx.to_le_bytes());
    let mut brand = [0u8; 48];
    // `cpu::brand` fills `brand` (NUL/space padding trimmed only in the returned str).
    let _ = arch_x86_64::cpu::brand(&mut brand);
    if let Some(p) = brand.iter().position(|b| *b == 0) {
        brand[p..].fill(0);
    }
    let info = hv_abi::SysInfo {
        abi: hv_abi::ABI_VERSION,
        hv_version: hv_abi::HV_VERSION,
        nr_cpus: crate::smp::online_cpus(),
        nr_domains: crate::sched::nr_domains().max(1),
        total_pages: total,
        pool_free_pages: free,
        tsc_khz: u64::from(crate::cpuid::tsc_khz()),
        vendor,
        _pad: 0,
        brand,
    };
    // SAFETY: `SysInfo` is `repr(C)` plain data with no padding (4*4 + 3*8 + 12 + 4 + 48 = 104 bytes).
    let bytes = unsafe {
        core::slice::from_raw_parts(
            (&raw const info).cast::<u8>(),
            core::mem::size_of::<hv_abi::SysInfo>(),
        )
    };
    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, bytes)
        .map_err(|_| Errno::Fault)?;
    Ok(0)
}

/// Domain-control calls that need a privileged caller.
fn needs_privilege(hc: &Hc) -> bool {
    matches!(
        hc,
        Hc::DomCreate
            | Hc::DomBuild
            | Hc::DomUnpause
            | Hc::DomPause
            | Hc::DomDestroy
            | Hc::DomList
            | Hc::DomLoadLinux
            | Hc::Shutdown
            | Hc::VirqInject
            | Hc::DomConsoleInput
            | Hc::DomSetViewport
            | Hc::DomSetFocus
            | Hc::DomSendInput
            | Hc::DomNetIo
            | Hc::HostBlkIo
            | Hc::DomSetDisk
            | Hc::DomGpuMode
            | Hc::SmpInfo
            | Hc::DomSmpRun
            | Hc::DomSetCaps
            | Hc::DomClipboard
            | Hc::DomClipboardOp
            | Hc::DomFileDiodeOp
            | Hc::DomSnapshotOp
            | Hc::DomPkgOp
            | Hc::DomFileXfer
            | Hc::DomSetVcpus
            | Hc::NetAttach
    )
}

/// `DomSetDisk` crypt sub-ops (card 44.2): rsi = `CRYPT_*`, rdx = argument, r10 = extra arg.
///   * `CRYPT_UNLOCK`: arg = GPA of a passphrase buffer, r10 = length; derive the volume key.
///   * `CRYPT_LOCK`: zeroize the key and re-engage locked state.
///   * `CRYPT_STATUS`: write `CryptStatus` to GPA `arg`; returns 0.
///   * `CRYPT_ENABLE_SLICE`: arg = start LBA, r10 = sector count; verify the slice header under
///     the active key and register the range (bad passphrase / locked -> `-EPERM`).
///   * `CRYPT_POLICY`: return `1` when encrypted slices are locked, `0` when unlocked.
///   * `CRYPT_TAMPER_SECTOR`: arg = LBA, r10 = slice_id selector; flip a byte in the raw sector
///     (gate-only tamper probe; normal guests have no access).
fn crypt_op(hhdm: u64, dom: &mut Domain, op: u64, arg: u64, extra: u64) -> HvResult {
    match op {
        crate::crypt::CRYPT_POLICY => Ok(if crate::crypt::is_locked() { 1 } else { 0 }),
        crate::crypt::CRYPT_UNLOCK => {
            if extra == 0 || extra > 128 {
                return Err(Errno::Inval);
            }
            let mut pw = [0u8; 128];
            gmem::copy_from_guest(
                &dom.extents,
                &HhdmMem { hhdm },
                arg,
                &mut pw[..extra as usize],
            )
            .map_err(|_| Errno::Fault)?;
            let res = crate::crypt::unlock(&pw[..extra as usize]);
            virtio_modern::crypt_blk::zeroize(&mut pw);
            res?;
            crate::hypercall::audit_event(dom.id, hv_abi::CRYPT_AUDIT_UNLOCK, extra);
            Ok(0)
        }
        crate::crypt::CRYPT_LOCK => {
            crate::crypt::lock();
            audit_event(dom.id, hv_abi::CRYPT_AUDIT_LOCK, 0);
            Ok(0)
        }
        crate::crypt::CRYPT_STATUS => {
            let (locked, verified, failed, active) = crate::crypt::stats();
            let st = hv_abi::CryptStatus {
                locked: locked as u32,
                active_slices: active,
                verified,
                failed,
                key_present: (!locked) as u32,
                _pad: 0,
            };
            // SAFETY: `CryptStatus` is `repr(C)` plain integer fields.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&st as *const hv_abi::CryptStatus) as *const u8,
                    core::mem::size_of::<hv_abi::CryptStatus>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                .map_err(|_| Errno::Fault)?;
            Ok(0)
        }
        crate::crypt::CRYPT_ENABLE_SLICE => {
            // `extra` packs `sectors` in the low 32 bits and the slice selector (0=/home, 1=CoW)
            // in bit 32.
            let sectors = extra & 0xFFFF_FFFF;
            let sel = extra >> 32;
            crate::crypt::enable_and_verify_slice(arg, sectors, sel)?;
            Ok(0)
        }
        crate::crypt::CRYPT_FORMAT_SLICE => {
            // `extra` (r10) packs `sectors` in the low 32 bits and the slice selector in bit 32.
            let sectors = extra & 0xFFFF_FFFF;
            let sel = extra >> 32;
            crate::crypt::format_slice(arg, sectors, sel)?;
            Ok(0)
        }
        crate::crypt::CRYPT_VERIFY_SECTOR => {
            crate::crypt::verify_guest_sector(arg, extra)?;
            Ok(0)
        }
        crate::crypt::CRYPT_TAMPER_SECTOR => {
            // Flip one byte in the raw ciphertext sector at guest sector index `extra` of the
            // slice starting at `arg` (gate-only tamper probe: proves Poly1305 rejects it).
            let mut buf = [0u8; 512];
            let disk_lba = arg + extra;
            crate::host_blk::read(disk_lba, &mut buf)?;
            buf[100] ^= 0x01;
            crate::host_blk::write(disk_lba, &buf)?;
            crate::host_blk::flush()?;
            Ok(0)
        }
        _ => Err(Errno::Inval),
    }
}

/// `NetAttach` (card 45.0): rdi = dom_id. Exposes the modern `virtio-net` NIC (`00:06.0`, BAR4
/// `0xFE00_8004`, GSI 15) on the target domain's virtual PCI bus. The NIC's RX/TX queues are
/// driven by `dom0` through `Hc::DomNetIo` (same rings as the existing net tests); `dom0`
/// relays frames through `sys-firewall` -> `sys-net` -> SLIRP. Dom0-only.
fn net_attach(dom: &mut Domain) -> HvResult {
    let target = domid_arg(dom.vcpu.regs.rdi)?;
    if target == dom.id {
        return Err(Errno::Inval);
    }
    let mut t = TABLE.lock();
    let d = t
        .doms
        .iter_mut()
        .find(|d| d.id == target)
        .ok_or(Errno::NoEnt)?;
    d.pci.enable_net();
    Ok(0)
}

/// `DomSetDisk` (card 22.0): rdi = dom_id, rsi = op (`DISK_*`), rdx = argument. Sets the target
/// virtio-blk's writable/read-only mode and queries or clears its dirty-sector bitset.
fn dom_set_disk(hhdm: u64, dom: &mut Domain) -> HvResult {
    let target = domid_arg(dom.vcpu.regs.rdi)?;
    let (op, arg) = (dom.vcpu.regs.rsi, dom.vcpu.regs.rdx);
    if target == dom.id {
        return Err(Errno::Inval);
    }
    let mut t = crate::domain::TABLE.lock();
    if op == hv_abi::AUDIO_MIX_OP {
        // Card 45.1 / Batch 58: global desktop audio mixer control & detailed status (`rdi` = `FOCUS_NONE`).
        let sub = dom.vcpu.regs.r10;
        let mix_arg = dom.vcpu.regs.r8;
        if sub == hv_abi::AUDIO_MIX_OP_STATUS {
            let st = crate::host_audio::detailed_status();
            if arg != 0 {
                // SAFETY: `HostAudioStatus` is `#[repr(C)]` with no uninitialized padding.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&st as *const hv_abi::HostAudioStatus) as *const u8,
                        core::mem::size_of::<hv_abi::HostAudioStatus>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                    .map_err(|_| Errno::Fault)?;
            }
            return Ok(u64::from(st.backend));
        }
        let muted = crate::host_audio::mix_op(sub, mix_arg);
        if arg != 0 {
            if sub == hv_abi::AUDIO_MIX_OP_QUERY {
                let st = crate::host_audio::mix_stats();
                // SAFETY: `AudioMixerStats` is `#[repr(C)]` with no uninitialized padding.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&st as *const hv_abi::AudioMixerStats) as *const u8,
                        core::mem::size_of::<hv_abi::AudioMixerStats>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                    .map_err(|_| Errno::Fault)?;
            }
        }
        return Ok(u64::from(muted));
    }
    if op == hv_abi::SND_PUMP {
        let flags = dom.vcpu.regs.r10;
        if (flags & 1) != 0 {
            crate::host_audio::reset_stats();
        }
        let focused = if target == hv_abi::FOCUS_NONE {
            crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed)
        } else {
            target
        };
        crate::host_audio::host_audio_pump(&mut t.doms, focused);
        let st = crate::host_audio::stats(focused);
        // Record SND_PUMP cycle for flight recorder (card 36.0).
        crate::trace::record_snd_pump(
            dom.id as u16,
            dom.active_vcpu as u8,
            focused,
            st.focused_bytes,
        );
        if arg != 0 {
            // SAFETY: `HostAudioStats` is `#[repr(C)]` with no uninitialized padding bytes.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&st as *const hv_abi::HostAudioStats) as *const u8,
                    core::mem::size_of::<hv_abi::HostAudioStats>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                .map_err(|_| Errno::Fault)?;
        }
        return Ok(st.focused_bytes);
    }
    if (hv_abi::DISK_PERSIST..=hv_abi::DISK_RELEASE).contains(&op) {
        return disk_slot_op(&mut t, target, op, arg);
    }
    // Card 44.2: at-rest encryption control ops (`crypt_policy`, `crypt_unlock`, `crypt_lock`,
    // `crypt_status`, `crypt_enable_slice`, `crypt_tamper_sector`). The target is unused; dom0
    // names `PERSIST_ANCHOR_DOM` (not a live domain) so the domain lookup below never runs.
    if (crate::crypt::CRYPT_POLICY
        ..=crate::crypt::CRYPT_FORMAT_SLICE.max(crate::crypt::CRYPT_VERIFY_SECTOR))
        .contains(&op)
    {
        return crypt_op(hhdm, dom, op, arg, dom.vcpu.regs.r10);
    }
    let d = t
        .doms
        .iter_mut()
        .find(|d| d.id == target)
        .ok_or(Errno::NoEnt)?;
    if op == hv_abi::DISK_READ_SECTOR {
        // Card 22.2: dom0 cannot map a guest's disk frames, so it reads sectors one at a time.
        let sector = dom.vcpu.regs.r10;
        let (ptr, len) = d.virtio.blk.image().ok_or(Errno::Inval)?;
        let off = sector.checked_mul(512).ok_or(Errno::Inval)?;
        if off.saturating_add(512) > len as u64 {
            return Err(Errno::Inval);
        }
        let mut bytes = [0u8; 512];
        // SAFETY: `image()` is `len` valid bytes owned by the target's frame log or a slot, and
        // `off + 512 <= len` was checked above.
        unsafe { core::ptr::copy_nonoverlapping(ptr.add(off as usize), bytes.as_mut_ptr(), 512) };
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, &bytes)
            .map_err(|_| Errno::Fault)?;
        return Ok(512);
    }
    if op == hv_abi::DISK_WRITE_SECTOR {
        // Card 26.3: restore a 512-byte sector from dom0 (e.g. read from NVMe) into a guest's disk.
        let sector = dom.vcpu.regs.r10;
        let (ptr, len) = d.virtio.blk.image().ok_or(Errno::Inval)?;
        let off = sector.checked_mul(512).ok_or(Errno::Inval)?;
        if off.saturating_add(512) > len as u64 {
            return Err(Errno::Inval);
        }
        let mut bytes = [0u8; 512];
        gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, arg, &mut bytes)
            .map_err(|_| Errno::Fault)?;
        // SAFETY: `image()` is `len` valid writable bytes owned by the target's disk frames, and
        // `off + 512 <= len` was checked above.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.add(off as usize), 512) };
        return Ok(512);
    }
    let count = |d: &Domain| d.virtio.blk.dirty().count().min(i64::MAX as u64);
    match op {
        hv_abi::DISK_SET_WRITABLE if arg <= 1 => {
            d.virtio.blk.set_writable(arg == 1);
            Ok(0)
        }
        hv_abi::DISK_DIRTY_COUNT => Ok(count(d)),
        hv_abi::DISK_DIRTY_BITMAP => {
            let mut bytes = [0u8; hv_abi::DISK_DIRTY_BITMAP_BYTES];
            for (i, w) in d.virtio.blk.dirty().words().iter().enumerate() {
                bytes[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
            }
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, &bytes)
                .map_err(|_| Errno::Fault)?;
            Ok(count(d))
        }
        hv_abi::DISK_CLEAR_DIRTY => {
            let n = count(d);
            d.virtio.blk.clear_dirty();
            Ok(n)
        }
        hv_abi::DISK_ATTACH_GUI_RO => {
            let use_debian = arg == 1;
            let prefer_xfce = dom.vcpu.regs.r10 != 0;
            let backing = crate::host_blk::resolve_gui_ro(use_debian, prefer_xfce)?;
            let sectors = backing.sectors();
            d.pci.enable_blk2();
            d.virtio.blk2.enable_with_backing(backing);
            Ok(sectors)
        }
        hv_abi::DISK_ATTACH_COW_SLICE => {
            // Card 41.1: expose the domain's persistent CoW upperdir slice from its template bind.
            let info = crate::template::query(target)?;
            if info.mode() != Some(hv_abi::TemplateMode::CowPersist) {
                return Err(Errno::Inval);
            }
            if info.cow_sectors == 0 {
                return Err(Errno::Inval);
            }
            d.pci.enable_blk3();
            d.virtio.blk3.enable(
                info.cow_start_lba,
                info.cow_sectors,
                crate::virtio::BLK3_IRQ,
            );
            Ok(info.cow_sectors)
        }
        hv_abi::DISK_ATTACH_HOME_SLICE => {
            // Card 41.1: expose the domain's persistent /home slice from its template bind.
            let info = crate::template::query(target)?;
            if info.mode() != Some(hv_abi::TemplateMode::CowPersist) {
                return Err(Errno::Inval);
            }
            if info.home_sectors == 0 {
                return Err(Errno::Inval);
            }
            d.pci.enable_blk4();
            d.virtio.blk4.enable(
                info.home_start_lba,
                info.home_sectors,
                crate::virtio::BLK4_IRQ,
            );
            Ok(info.home_sectors)
        }
        hv_abi::DISK_ATTACH_CATALOG_IMG => {
            let mut req_bytes = [0u8; core::mem::size_of::<hv_abi::ImgOpReq>()];
            gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, arg, &mut req_bytes)
                .map_err(|_| Errno::Fault)?;
            // SAFETY: `ImgOpReq` is `#[repr(C)]` POD with all bit patterns valid.
            let req: hv_abi::ImgOpReq =
                unsafe { core::ptr::read_unaligned(req_bytes.as_ptr().cast()) };
            let name = nul_str(&req.name)?;
            let want_rw = (req.flags & hv_abi::IMG_OP_RW) != 0;
            let (start_lba, sector_count, read_only) =
                crate::img_cat::lookup_for_bind(name, want_rw)?;
            d.virtio
                .blk
                .set_host_window(start_lba, sector_count, read_only);
            Ok(sector_count)
        }
        hv_abi::SND_ATTACH => {
            d.pci.enable_snd();
            d.virtio.snd.enable();
            Ok(0)
        }
        hv_abi::SND_STATS => {
            let st = d.virtio.snd.stats();
            if arg != 0 {
                // SAFETY: `SndStats` is `#[repr(C)]` with no padding/uninitialized bytes.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&st as *const hv_abi::SndStats) as *const u8,
                        core::mem::size_of::<hv_abi::SndStats>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                    .map_err(|_| Errno::Fault)?;
            }
            Ok(st.total_tx_frames)
        }
        hv_abi::SND_DRAIN => {
            let max_len = (dom.vcpu.regs.r10 as usize).min(crate::virtio_snd::SND_RING_CAP);
            if max_len == 0 {
                return Ok(0);
            }
            let mut tmp = [0u8; 4096];
            let mut total = 0usize;
            while total < max_len {
                let want = (max_len - total).min(tmp.len());
                let got = d.virtio.snd.drain_pcm(&mut tmp[..want]);
                if got == 0 {
                    break;
                }
                gmem::copy_to_guest(
                    &dom.extents,
                    &mut HhdmMem { hhdm },
                    arg + total as u64,
                    &tmp[..got],
                )
                .map_err(|_| Errno::Fault)?;
                total += got;
            }
            Ok(total as u64)
        }
        _ => Err(Errno::Inval),
    }
}

/// A persistent disk (card 22.1): contiguous frames that outlive the domain which wrote them.
struct DiskSlot {
    alloc: crate::mem3::Alloc,
    len: usize,
    /// Domain that last held the slot; it cannot be re-attached or released while that lives.
    owner: u32,
}

static DISK_SLOT_TABLE: crate::smp::IrqSpinLock<[Option<DiskSlot>; hv_abi::DISK_SLOTS as usize]> =
    crate::smp::IrqSpinLock::new([const { None }; hv_abi::DISK_SLOTS as usize]);

/// `DISK_PERSIST` / `DISK_ATTACH` / `DISK_RELEASE` (card 22.1) with the domain table locked.
fn disk_slot_op(t: &mut crate::domain::DomTable, target: u32, op: u64, arg: u64) -> HvResult {
    let idx = usize::try_from(arg)
        .ok()
        .filter(|&i| i < hv_abi::DISK_SLOTS as usize)
        .ok_or(Errno::Inval)?;
    let mut slots = DISK_SLOT_TABLE.lock();
    let slot = &mut slots[idx];
    let alive = |t: &crate::domain::DomTable, id: u32| t.doms.iter().any(|d| d.id == id);
    use arch_x86_64::svm::FrameSource;
    let hhdm = crate::hv::KernelFrames.phys_to_virt(0) as u64;
    match op {
        hv_abi::DISK_PERSIST => {
            if slot.is_some() {
                return Err(Errno::Exist);
            }
            let d = t
                .doms
                .iter_mut()
                .find(|d| d.id == target)
                .ok_or(Errno::NoEnt)?;
            let (ptr, len) = d.virtio.blk.image().ok_or(Errno::Inval)?;
            let hpa = (ptr as u64).wrapping_sub(hhdm);
            let pos = d
                .allocs
                .iter()
                .position(|a| a.contiguous && a.addr == hpa && a.frames * 4096 >= len as u64)
                .ok_or(Errno::Inval)?;
            let alloc = d.allocs.remove(pos);
            *slot = Some(DiskSlot {
                alloc,
                len,
                owner: target,
            });
            Ok(0)
        }
        hv_abi::DISK_ATTACH => {
            let s = slot.as_mut().ok_or(Errno::NoEnt)?;
            if s.owner != target && alive(t, s.owner) {
                return Err(Errno::Busy);
            }
            let d = t
                .doms
                .iter_mut()
                .find(|d| d.id == target)
                .ok_or(Errno::NoEnt)?;
            // SAFETY: the slot's frames stay allocated until `DISK_RELEASE`, which refuses while
            // `owner` (this domain, which holds the virtio-blk using the pointer) is alive.
            unsafe {
                d.virtio
                    .blk
                    .set_readonly_disk((hhdm + s.alloc.addr) as *mut u8, s.len)
            };
            d.virtio.blk.clear_dirty();
            s.owner = target;
            Ok(0)
        }
        _ => {
            let s = slot.as_ref().ok_or(Errno::NoEnt)?;
            if alive(t, s.owner) {
                return Err(Errno::Busy);
            }
            crate::mem3::free_all(&[s.alloc]);
            *slot = None;
            Ok(0)
        }
    }
}

/// `DomSetViewport`: rdi = dom_id, rsi = GPA of `hv_abi::ViewportReq`. Sets where the target's
/// virtio-gpu scanout lands on the host framebuffer and its trust border colour.
fn dom_set_viewport(hhdm: u64, dom: &mut Domain) -> HvResult {
    let target = domid_arg(dom.vcpu.regs.rdi)?;
    let req = read_struct::<hv_abi::ViewportReq>(hhdm, dom, dom.vcpu.regs.rsi)?;
    if req.flags & hv_abi::VIEWPORT_QUERY != 0 {
        let px = |d: &Domain| Ok(d.virtio.gpu.g2d.stats.nonzero_px.min(i64::MAX as u64));
        if target == dom.id {
            return px(dom);
        }
        let t = crate::domain::TABLE.lock();
        let d = t.doms.iter().find(|d| d.id == target).ok_or(Errno::NoEnt)?;
        return px(d);
    }
    let vp = virtio_modern::gpu2d::ScanoutViewport {
        x: req.x,
        y: req.y,
        w: req.w,
        h: req.h,
        border_argb: req.border_argb,
        visible: req.flags & hv_abi::VIEWPORT_VISIBLE != 0,
    };
    if !vp.is_valid() {
        return Err(Errno::Inval);
    }
    if target == dom.id {
        dom.virtio.gpu.g2d.viewport = vp;
        return Ok(0);
    }
    let mut t = crate::domain::TABLE.lock();
    let d = t
        .doms
        .iter_mut()
        .find(|d| d.id == target)
        .ok_or(Errno::NoEnt)?;
    if d.virtio.gpu.g2d.viewport != vp {
        d.virtio.gpu.g2d.viewport = vp;
        d.virtio.gpu.g2d.mark_full_dirty();
    }
    Ok(0)
}

/// `SmpInfo` (card 26.0): dom0-only; rdi = GPA of `[u32; SMP_MAX_CPUS]` buffer. Copies the
/// APIC IDs of all online CPUs and returns the online CPU count.
fn smp_info(hhdm: u64, dom: &mut Domain) -> HvResult {
    let gpa = dom.vcpu.regs.rdi;
    let mut ids = [0u32; hv_abi::SMP_MAX_CPUS];
    let n = crate::smp::online_apic_ids(&mut ids);
    let mut bytes = [0u8; hv_abi::SMP_MAX_CPUS * 4];
    for (i, &id) in ids.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&id.to_le_bytes());
    }
    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, &bytes)
        .map_err(|_| Errno::Fault)?;
    Ok(n as u64)
}

/// `DomGpuMode` (card 23.0): rdi = dom_id, rsi = width, rdx = height. Sets the scanout size the
/// target's virtio-gpu advertises in `GET_DISPLAY_INFO` (call before booting its guest).
fn dom_gpu_mode(dom: &mut Domain) -> HvResult {
    let target = domid_arg(dom.vcpu.regs.rdi)?;
    let w = u32::try_from(dom.vcpu.regs.rsi).map_err(|_| Errno::Inval)?;
    let h = u32::try_from(dom.vcpu.regs.rdx).map_err(|_| Errno::Inval)?;
    let set = |d: &mut Domain| {
        if d.virtio.gpu.set_display(w, h) {
            Ok(0)
        } else {
            Err(Errno::Inval)
        }
    };
    if target == dom.id {
        return set(dom);
    }
    let mut t = crate::domain::TABLE.lock();
    let d = t
        .doms
        .iter_mut()
        .find(|d| d.id == target)
        .ok_or(Errno::NoEnt)?;
    set(d)
}

/// `DomSetFocus`: rdi = dom_id, rsi = op (`FOCUS_SET` / `FOCUS_INJECT` / `FOCUS_QUERY`).
/// SET makes `dom_id` the focused domain (`FOCUS_NONE` clears it; unknown ids are `NoEnt`).
/// INJECT delivers the synthetic key sequence to the focused domain only and returns the
/// number of events delivered (`NoEnt` when nothing is focused); unfocused domains get none.
/// QUERY returns the events delivered so far to `dom_id`'s virtio-input.
fn dom_set_focus(hhdm: u64, dom: &mut Domain) -> HvResult {
    use virtio_modern::{gpu2d, input};
    let (arg, op) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
    let exists =
        |t: &crate::domain::DomTable, id: u32| id == dom.id || t.doms.iter().any(|d| d.id == id);
    match op {
        hv_abi::FOCUS_SET => {
            let id = domid_arg(arg)?;
            if id != hv_abi::FOCUS_NONE && !exists(&crate::domain::TABLE.lock(), id) {
                return Err(Errno::NoEnt);
            }
            let prev = crate::virtio::FOCUSED_DOM.swap(id, Ordering::Relaxed);
            if id != hv_abi::FOCUS_NONE {
                crate::fb::yield_to_graphics();
            } else {
                // Explicitly clearing focus to `FOCUS_NONE` hands display ownership back to the
                // `dom0>` GOP text console immediately — including when detaching a live graphical
                // session via `Ctrl+Shift+Q` (`gui_dom` stays alive in `TABLE` with `flushes > 0`).
                crate::fb::release_graphics();
            }
            if prev != id {
                crate::host_audio::stop();
                crate::xhci::clear_queues();
                // Release any held Shift/Ctrl/Alt modifiers on focus switch and mark the newly
                // focused tab for a full-viewport repaint (card 34.1).
                let mut t = crate::domain::TABLE.lock();
                for d in t.doms.iter_mut() {
                    if d.id == prev || d.id == id {
                        let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
                        if d.virtio.input.release_modifiers(&ram) {
                            d.raise_gsi(hhdm, crate::pci::INPUT_GSI);
                            d.halted = false;
                        }
                    }
                    if d.id == id {
                        d.virtio.gpu.g2d.mark_full_dirty();
                    }
                }
            }
            Ok(0)
        }
        hv_abi::FOCUS_INJECT => {
            let focused = crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed);
            if focused == hv_abi::FOCUS_NONE {
                return Err(Errno::NoEnt);
            }
            let route = |d: &mut Domain| -> u64 {
                // Only the focused domain is eligible; every other domain is left untouched.
                if !input::focus_allows(focused, d.id) {
                    return 0;
                }
                let before = d.virtio.input.delivered;
                let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
                if d.virtio.input.inject(&input::ENTER_SEQUENCE, &ram) {
                    d.raise_gsi(hhdm, crate::pci::INPUT_GSI);
                    d.halted = false;
                }
                (d.virtio.input.delivered - before) as u64
            };
            if focused == dom.id {
                return Ok(route(dom) as u64);
            }
            let mut t = crate::domain::TABLE.lock();
            let mut n = 0;
            for d in t.doms.iter_mut() {
                n += route(d);
            }
            Ok(n as u64)
        }
        hv_abi::FOCUS_QUERY => {
            let id = domid_arg(arg)?;
            let count =
                |d: &Domain| d.virtio.input.delivered as u64 + d.virtio.input_ptr.delivered as u64;
            if id == dom.id {
                return Ok(count(dom));
            }
            let t = crate::domain::TABLE.lock();
            let d = t.doms.iter().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            Ok(count(d))
        }
        hv_abi::FOCUS_POLL_HID => i8042_poll()
            .or_else(|| {
                if crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed) != hv_abi::FOCUS_NONE {
                    crate::xhci::try_read_hid()
                } else {
                    None
                }
            })
            .ok_or(Errno::NoEnt),
        hv_abi::FOCUS_DRAW_BAR => {
            let id = |v: u64| u32::try_from(v).ok().filter(|&v| v != hv_abi::FOCUS_NONE);
            let st = gpu2d::BarState {
                left: id(dom.vcpu.regs.rdi),
                right: id(dom.vcpu.regs.rdx),
                focused: crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed),
            };
            let packed = CLIP_BAR_INFO.load(Ordering::Relaxed);
            let clip = if (packed & 0xFFFF_FFFF) > 0 {
                Some(((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32))
            } else {
                None
            };
            let zone_for = |dom_id: Option<u32>| -> Option<&'static [u8]> {
                let id = dom_id?;
                let t = TABLE.lock();
                let caps = t.doms.iter().find(|d| d.id == id)?.caps;
                if caps == (hv_abi::CAP_CLIPBOARD_IN | hv_abi::CAP_FILE_XFER) {
                    Some(b" [VAULT]")
                } else if caps & hv_abi::CAP_NET_PEER == 0 {
                    Some(b" [WORK]")
                } else {
                    None
                }
            };
            let zones = (zone_for(st.left), zone_for(st.right));
            crate::fb::with_host_fb(|fb| {
                fb.map(|fb| gpu2d::render_status_bar_with_clip(fb, &st, clip, zones))
            })
            .map(u64::from)
            .ok_or(Errno::NoEnt)
        }
        hv_abi::FOCUS_FB_SUM => {
            let y0 = u32::try_from(dom.vcpu.regs.rdi).map_err(|_| Errno::Inval)?;
            crate::fb::with_host_fb_raw(|fb| fb.map(|fb| gpu2d::checksum_rows(fb, y0)))
                .map(u64::from)
                .ok_or(Errno::NoEnt)
        }
        hv_abi::FOCUS_FB_INFO => crate::fb::with_host_fb_raw(|fb| {
            fb.map(|fb| (u64::from(fb.width) << 32) | u64::from(fb.height))
        })
        .ok_or(Errno::NoEnt),
        hv_abi::FOCUS_DRAW_CURSOR => {
            let pos = if dom.vcpu.regs.rdx != 0 {
                let p = dom.vcpu.regs.rdi;
                Some(((p & 0xFFFF) as i32, ((p >> 16) & 0xFFFF) as i32))
            } else {
                None
            };
            if crate::fb::set_cursor(pos) {
                Ok(0)
            } else {
                Err(Errno::NoEnt)
            }
        }
        hv_abi::FOCUS_DRAW_TABS => {
            let req = read_struct::<hv_abi::TabBarReq>(hhdm, dom, dom.vcpu.regs.rdi)?;
            let count = usize::try_from(req.count).map_err(|_| Errno::Inval)?;
            if count > hv_abi::TAB_BAR_MAX {
                return Err(Errno::Inval);
            }
            let mut pills = [gpu2d::TabPill {
                dom_id: 0,
                label: &[],
                accent_rgb: 0,
                is_disposable: false,
            }; hv_abi::TAB_BAR_MAX];
            for (dst, src) in pills.iter_mut().zip(req.tabs.iter()).take(count) {
                let len = (src.label_len as usize).min(src.label.len());
                *dst = gpu2d::TabPill {
                    dom_id: src.dom_id,
                    label: &src.label[..len],
                    accent_rgb: src.accent_rgb,
                    is_disposable: src.is_disposable != 0,
                };
            }
            let active_idx = if req.active_idx == u32::MAX {
                None
            } else {
                let idx = req.active_idx as usize;
                if idx < count { Some(idx) } else { None }
            };
            let hud = hv_abi::unpack_tab_hud(req.hud_telemetry).map(
                |(active_vcpus, free_ram_mib, audio_on)| gpu2d::HudTelemetry {
                    active_vcpus,
                    free_ram_mib,
                    audio_on,
                },
            );
            let comp = hv_abi::unpack_tab_hud_comp(req.hud_telemetry).map(
                |(net_up, fw_up, vpn_up, usb_attached, crypt_open)| gpu2d::CompBadges {
                    net_up,
                    fw_up,
                    vpn_up,
                    usb_attached,
                    crypt_open,
                },
            );
            let st = gpu2d::TabBarState {
                tabs: &pills[..count],
                active_idx,
                split_mode: req.view_mode == hv_abi::TAB_VIEW_SPLIT,
                hud,
                comp,
            };
            let packed = CLIP_BAR_INFO.load(Ordering::Relaxed);
            let src_id = (packed >> 32) as u32;
            let bytes = (packed & 0xFFFF_FFFF) as u32;
            let clip = if bytes > 0 || src_id == hv_abi::CLIP_BAR_CLEARED as u32 {
                Some((src_id, bytes))
            } else {
                None
            };
            crate::fb::with_host_fb(|fb| fb.map(|fb| gpu2d::render_status_bar_tabs(fb, &st, clip)))
                .map(u64::from)
                .ok_or(Errno::NoEnt)
        }
        hv_abi::FOCUS_BLIT_SURFACE => {
            let id = domid_arg(arg)?;
            let force_full = dom.vcpu.regs.rdx != 0;
            let mut t = crate::domain::TABLE.lock();
            let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            if !force_full && !d.virtio.gpu.g2d.has_pending_blit() {
                return Ok(0);
            }
            crate::fb::yield_to_graphics();
            let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
            let blitted = crate::fb::with_host_fb(|fb| {
                d.virtio.gpu.g2d.blit_dirty_or_full(&ram, fb, force_full)
            });
            if blitted == 0 {
                return Ok(0);
            }
            // Record GPU blit for flight recorder (card 36.0).
            crate::trace::record_gpu_blit(
                d.id as u16,
                d.active_vcpu as u8,
                blitted as u32,
                force_full as u16,
            );
            Ok(blitted)
        }
        hv_abi::FOCUS_BLIT_RECT => {
            let req = read_struct::<hv_abi::FocusBlitRect>(hhdm, dom, dom.vcpu.regs.rdi)?;
            if req.width == 0 || req.height == 0 {
                return Err(Errno::Inval);
            }
            crate::fb::yield_to_graphics();
            let id = req.dom_id;
            let blit = |d: &mut Domain| -> Result<Option<Result<u64, Errno>>, Errno> {
                let g2d = &mut d.virtio.gpu.g2d;
                let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
                Ok(crate::fb::with_host_fb(|fb| {
                    let fb = fb?;
                    Some(
                        g2d.blit_rect(
                            &ram, fb, req.src_x, req.src_y, req.dst_x, req.dst_y, req.width,
                            req.height,
                        )
                        .map_err(|_| Errno::Inval),
                    )
                }))
            };
            let blitted = if id == dom.id {
                blit(dom)?.ok_or(Errno::NoEnt)??
            } else {
                let mut t = crate::domain::TABLE.lock();
                let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
                blit(d)?.ok_or(Errno::NoEnt)??
            };
            crate::trace::record_gpu_blit(id as u16, dom.active_vcpu as u8, blitted as u32, 0);
            Ok(blitted)
        }
        hv_abi::FOCUS_TAKE_DIRTY_RECT => {
            let id = domid_arg(arg)?;
            let gpa = dom.vcpu.regs.rdx;
            let (rect, seq) = if id == dom.id {
                dom.virtio.gpu.g2d.take_dirty()
            } else {
                let mut t = crate::domain::TABLE.lock();
                let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
                d.virtio.gpu.g2d.take_dirty()
            };
            let out = hv_abi::DirtyBounds {
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: rect.h,
                seq,
            };
            // SAFETY: `DirtyBounds` is `#[repr(C)]` with no padding holes; its byte view is valid.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&out as *const hv_abi::DirtyBounds) as *const u8,
                    core::mem::size_of::<hv_abi::DirtyBounds>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, bytes)
                .map_err(|_| Errno::Fault)?;
            Ok(rect.area())
        }
        hv_abi::FOCUS_SET_FB_SCALE => {
            let mode = u32::try_from(dom.vcpu.regs.rdi).map_err(|_| Errno::Inval)?;
            let apply = dom.vcpu.regs.rdx != 0;
            let info = if apply {
                if mode > 3 {
                    return Err(Errno::Inval);
                }
                crate::fb::set_scale(mode)
            } else {
                crate::fb::scale_info()
            };
            let (scale, dst_x, dst_y) = info.ok_or(Errno::NoEnt)?;
            Ok((u64::from(scale) << 32)
                | (u64::from(dst_x & 0xFFFF) << 16)
                | u64::from(dst_y & 0xFFFF))
        }
        hv_abi::FOCUS_DOM_DIAG => {
            let id = domid_arg(arg)?;
            let gpa = dom.vcpu.regs.rdx;
            let cap = (dom.vcpu.regs.r10 as usize).min(256);
            let mut out = [0u8; 256];
            let mut len = 0usize;
            let mut push = |s: &str| {
                let rem = out.len().saturating_sub(len);
                let n = s.len().min(rem);
                out[len..len + n].copy_from_slice(&s.as_bytes()[..n]);
                len += n;
            };
            let fill = |target: &Domain, push: &mut dyn FnMut(&str)| {
                let reason = target.exit_reason_str();
                let tty = target.uart.diag_summary();
                if !reason.is_empty() {
                    push("reason=");
                    push(reason);
                }
                if !tty.is_empty() {
                    if !reason.is_empty() {
                        push(" | ");
                    }
                    push("tty=");
                    push(tty);
                }
            };
            if id == dom.id {
                fill(dom, &mut push);
            } else {
                let t = crate::domain::TABLE.lock();
                let target = t.doms.iter().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
                fill(target, &mut push);
            }
            let copy_len = len.min(cap);
            if copy_len > 0 {
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, &out[..copy_len])
                    .map_err(|_| Errno::Fault)?;
            }
            Ok(copy_len as u64)
        }
        hv_abi::FOCUS_PERF_STATS => {
            let id = domid_arg(arg)?;
            let gpa = dom.vcpu.regs.rdx;
            let (stats, dirty, dirty_seq) = if id == dom.id {
                let g = &dom.virtio.gpu.g2d;
                let (d, s) = g.pending_dirty();
                (g.stats, d, s)
            } else {
                let t = crate::domain::TABLE.lock();
                let g = &t
                    .doms
                    .iter()
                    .find(|d| d.id == id)
                    .ok_or(Errno::NoEnt)?
                    .virtio
                    .gpu
                    .g2d;
                let (d, s) = g.pending_dirty();
                (g.stats, d, s)
            };
            let out = hv_abi::PerfStats {
                flushes: stats.flushes,
                dirty_flushes: stats.dirty_flushes,
                full_equiv_px: stats.full_equiv_px,
                actual_blitted_px: stats.actual_blitted_px,
                fast_apic_exits: crate::sched::FAST_APIC_EXITS.load(Ordering::Relaxed),
                rdtsc_passthrough: u64::from(
                    crate::cpuid::has_invariant_tsc() || crate::cpuid::tsc_khz() > 0,
                ),
                dirty_x: dirty.x,
                dirty_y: dirty.y,
                dirty_w: dirty.w,
                dirty_h: dirty.h,
                dirty_seq: dirty_seq.min(u64::from(u32::MAX)) as u32,
            };
            // SAFETY: `PerfStats` is `#[repr(C)]` with no padding holes; its byte view is valid.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&out as *const hv_abi::PerfStats) as *const u8,
                    core::mem::size_of::<hv_abi::PerfStats>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, gpa, bytes)
                .map_err(|_| Errno::Fault)?;
            Ok(0)
        }
        hv_abi::FOCUS_DRAW_LAUNCHER => {
            crate::fb::yield_to_graphics();
            let sel = if arg <= 3 { Some(arg as usize) } else { None };
            crate::fb::with_host_fb(|fb| fb.map(|fb| gpu2d::render_tab_launcher(fb, sel)))
                .map(u64::from)
                .ok_or(Errno::NoEnt)
        }
        hv_abi::FOCUS_DRAW_SPLASH => {
            let req = read_struct::<hv_abi::SplashReq>(hhdm, dom, dom.vcpu.regs.rdi)?;
            crate::fb::yield_to_graphics();
            let label_len = (req.label_len as usize).min(req.label.len());
            let halted = req.halted != 0;
            crate::fb::with_host_fb(|fb| {
                fb.map(|fb| {
                    gpu2d::render_boot_splash(
                        fb,
                        req.x,
                        req.y,
                        req.w,
                        req.h,
                        &req.label[..label_len],
                        halted,
                    )
                })
            })
            .map(u64::from)
            .ok_or(Errno::NoEnt)
        }
        hv_abi::FOCUS_HW_INFO => {
            let out = crate::pci::hw_info();
            // SAFETY: `HwInfo` is `#[repr(C)]` with explicit padding fields; its byte view is valid.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&out as *const hv_abi::HwInfo) as *const u8,
                    core::mem::size_of::<hv_abi::HwInfo>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                .map_err(|_| Errno::Fault)?;
            Ok(0)
        }
        hv_abi::FOCUS_HW_REPORT => {
            let out = crate::pci::hw_report();
            // SAFETY: `HwReport` is `#[repr(C)]` with explicit reserved bytes; its byte view is valid.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&out as *const hv_abi::HwReport) as *const u8,
                    core::mem::size_of::<hv_abi::HwReport>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                .map_err(|_| Errno::Fault)?;
            Ok(0)
        }
        hv_abi::FOCUS_TRACE_DUMP => {
            // Dump flight recorder trace (card 36.0).
            // arg (rdi) = number of entries per CPU to dump; 0 = stats only.
            let count = dom.vcpu.regs.rdi as usize;
            let cpus = crate::trace::dump_all(count);
            Ok(cpus as u64)
        }
        hv_abi::FOCUS_TRACE_CLEAR => {
            // Clear flight recorder trace (card 36.0).
            crate::trace::clear_all();
            Ok(0)
        }
        _ => Err(Errno::Inval),
    }
}

const I8042_DATA: u16 = 0x60;
const I8042_CMD: u16 = 0x64;
static I8042_READY: AtomicBool = AtomicBool::new(false);

/// Waits (bounded) until the controller accepts a write.
fn i8042_wait_write() {
    for _ in 0..100_000 {
        // SAFETY: reading the i8042 status port has no side effects.
        if unsafe { arch_x86_64::cpu::inb(I8042_CMD) } & 2 == 0 {
            return;
        }
    }
}

/// One-time host PS/2 setup: enable the mouse port and its data reporting, drop the ack.
fn i8042_init() {
    use arch_x86_64::cpu::{inb, outb};
    // SAFETY: ports 0x60/0x64 are the host's i8042; the hypervisor owns them (guests only see
    // emulated ports) and these are the standard controller commands.
    unsafe {
        if inb(I8042_CMD) == 0xFF {
            // Bare-metal motherboards without an i8042/legacy USB emulator float port 0x64 at 0xFF.
            return;
        }
        for _ in 0..64 {
            let st = inb(I8042_CMD);
            if st == 0xFF || st & 1 == 0 {
                break;
            }
            let _ = inb(I8042_DATA);
        }
        i8042_wait_write();
        outb(I8042_CMD, 0xA8); // enable the aux (mouse) port
        i8042_wait_write();
        outb(I8042_CMD, 0xD4); // next data byte goes to the mouse
        i8042_wait_write();
        outb(I8042_DATA, 0xF4); // enable data reporting
        for _ in 0..100_000 {
            let st = inb(I8042_CMD);
            if st == 0xFF {
                break;
            }
            if st & 1 != 0 {
                let _ = inb(I8042_DATA); // 0xFA ack
                break;
            }
        }
    }
}

/// Pops one pending host i8042 byte: `byte`, plus `1 << 8` when it is from the mouse.
fn i8042_poll() -> Option<u64> {
    use arch_x86_64::cpu::inb;
    if !I8042_READY.swap(true, Ordering::Relaxed) {
        i8042_init();
    }
    // SAFETY: see `i8042_init`; reading the data port pops the controller's output buffer.
    let (st, b) = unsafe {
        let st = inb(I8042_CMD);
        if st == 0xFF || st & 1 == 0 {
            return None;
        }
        (st, inb(I8042_DATA))
    };
    Some(u64::from(b) | if st & 0x20 != 0 { 1 << 8 } else { 0 })
}

// The ABI op numbers must match the pure event builder in `virtio-modern`.
const _: () = {
    use virtio_modern::input as vi;
    assert!(hv_abi::INPUT_PTR_MOVE == vi::PTR_MOVE);
    assert!(hv_abi::INPUT_PTR_PRESS == vi::PTR_PRESS);
    assert!(hv_abi::INPUT_PTR_RELEASE == vi::PTR_RELEASE);
    assert!(hv_abi::INPUT_KEY_PRESS == vi::KEY_PRESS);
    assert!(hv_abi::INPUT_KEY_RELEASE == vi::KEY_RELEASE);
    assert!(hv_abi::INPUT_PTR_REL == vi::PTR_REL);
    assert!(hv_abi::INPUT_PTR_BTN_PRESS == vi::PTR_BTN_PRESS);
    assert!(hv_abi::INPUT_PTR_BTN_RELEASE == vi::PTR_BTN_RELEASE);
};

/// `DomSendInput`: rdx = op. Keyboard/absolute pointer ops target the focused domain's
/// keyboard virtio-input function (`00:05.0`); `INPUT_PTR_REL` / `INPUT_PTR_BTN_PRESS` /
/// `INPUT_PTR_BTN_RELEASE` target its dedicated relative pointer function (`00:0B.0`):
/// * `INPUT_PTR_MOVE/PRESS/RELEASE`: rdi/rsi = normalized x/y (`0..=32767`) -> `EV_ABS` packet.
/// * `INPUT_KEY_PRESS/RELEASE`: rdi = Linux `KEY_*` code -> `EV_KEY` + `SYN_REPORT`.
/// * `INPUT_PTR_REL`: rdi = dx, rsi = dy (two's complement i32) -> `EV_REL REL_X/REL_Y` + `SYN`.
/// * `INPUT_PTR_BTN_PRESS/RELEASE`: rdi = `BTN_LEFT/RIGHT/MIDDLE` -> `EV_KEY` + `SYN_REPORT`.
/// Dom0-only. Returns the number of events delivered; `NoEnt` when no domain is focused,
/// `Inval` for bad coordinates/codes/ops. Unfocused domains are left untouched.
fn dom_send_input(hhdm: u64, dom: &mut Domain) -> HvResult {
    use virtio_modern::input;
    let (x, y, op) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi, dom.vcpu.regs.rdx);
    let dummy = input::InputEvent::new(0, 0, 0);
    let (evs, n, pointer): ([input::InputEvent; 4], usize, bool) =
        if op == input::KEY_PRESS || op == input::KEY_RELEASE {
            // rdi = Linux KEY_* code (a pressed key must be one the guest can name).
            if x == 0 || x > 0x2FF {
                return Err(Errno::Inval);
            }
            let [e0, e1] = input::key_events(x as u16, op == input::KEY_PRESS);
            ([e0, e1, e1, e1], 2, false)
        } else if op == input::PTR_REL {
            let (dx, dy) = (x as u32 as i32, y as u32 as i32);
            let (e, n) = input::pointer_rel_events(dx, dy);
            (e, n, true)
        } else if op == input::PTR_BTN_PRESS || op == input::PTR_BTN_RELEASE {
            let code = u16::try_from(x).map_err(|_| Errno::Inval)?;
            let e = input::pointer_button_events(code, op == input::PTR_BTN_PRESS)
                .ok_or(Errno::Inval)?;
            ([e[0], e[1], dummy, dummy], 2, true)
        } else {
            let max = input::ABS_MAX as u64;
            if x > max || y > max {
                return Err(Errno::Inval);
            }
            match input::pointer_events(x as i32, y as i32, op) {
                Some((e, n)) => (e, n, false),
                None => return Err(Errno::Inval),
            }
        };
    let focused = crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed);
    if focused == hv_abi::FOCUS_NONE {
        return Err(Errno::NoEnt);
    }
    let route = |d: &mut Domain| -> u64 {
        if d.id != focused {
            return 0;
        }
        let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
        let (ok, before) = if pointer {
            let before = d.virtio.input_ptr.delivered;
            (d.virtio.input_ptr.inject(&evs[..n], &ram), before)
        } else {
            let before = d.virtio.input.delivered;
            (d.virtio.input.inject(&evs[..n], &ram), before)
        };
        if ok {
            // Raise through the IOAPIC redirection table so the interrupt follows the guest's
            // programmed vector *and* destination vCPU (Linux routes virtio-input to CPU1 on
            // multi-vCPU guests), and wake an idle/halted target either way.
            d.raise_gsi(hhdm, crate::pci::INPUT_GSI);
            d.halted = false;
        }
        let after = if pointer {
            d.virtio.input_ptr.delivered
        } else {
            d.virtio.input.delivered
        };
        (after - before) as u64
    };
    if focused == dom.id {
        return Ok(route(dom));
    }
    let mut t = crate::domain::TABLE.lock();
    if !t.doms.iter().any(|d| d.id == focused) {
        return Err(Errno::NoEnt);
    }
    let mut got = 0;
    for d in t.doms.iter_mut() {
        got += route(d);
    }
    Ok(got)
}

/// `HostNetIo`: rdi = op (`HOST_NET_INFO`/`TX`/`RX`/`STATUS`), rsi = GPA of a dom0 buffer,
/// rdx = frame length (`TX`). Dom0-only (or `CAP_NET_DRV`). Drives the active host uplink NIC
/// (`e1000e`, `r8125`, or `virtio-net`, `host_net.rs`); `HOST_NET_STATUS` always succeeds even
/// when no NIC is bound, while `INFO`/`TX`/`RX` return `NoSys` when no NIC was found at boot.
fn host_net_io(hhdm: u64, dom: &mut Domain) -> HvResult {
    if !dom.privileged && (dom.caps & hv_abi::CAP_NET_DRV == 0) {
        audit_deny(dom.id, Hc::HostNetIo as u32, hv_abi::CAP_NET_DRV);
        return Err(Errno::Perm);
    }
    let (op, buf_gpa, len) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi, dom.vcpu.regs.rdx);
    if op == hv_abi::HOST_NET_STATUS {
        let st = crate::host_net::status();
        // SAFETY: `HostNetStatus` is `#[repr(C)]` with explicit padding; its byte view is valid.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&st as *const hv_abi::HostNetStatus).cast::<u8>(),
                core::mem::size_of::<hv_abi::HostNetStatus>(),
            )
        };
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, bytes)
            .map_err(|_| Errno::Fault)?;
        return Ok(0);
    }
    if op == hv_abi::HOST_NET_RX_DIAG {
        let diag = crate::host_net::rx_diag();
        // SAFETY: `HostNetRxDiag` is `#[repr(C)]` with zero implicit padding; its byte view is valid.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&diag as *const hv_abi::HostNetRxDiag).cast::<u8>(),
                core::mem::size_of::<hv_abi::HostNetRxDiag>(),
            )
        };
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, bytes)
            .map_err(|_| Errno::Fault)?;
        return Ok(0);
    }
    if !crate::host_net::present() {
        return Err(Errno::NoSys);
    }
    let mut frame = [0u8; hv_abi::NET_FRAME_MAX];
    match op {
        hv_abi::HOST_NET_INFO => {
            let mac = crate::host_net::mac().ok_or(Errno::NoSys)?;
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, &mac)
                .map_err(|_| Errno::Fault)?;
            Ok(mac.len() as u64)
        }
        hv_abi::HOST_NET_TX => {
            if !(14..=hv_abi::NET_FRAME_MAX as u64).contains(&len) {
                return Err(Errno::Inval);
            }
            let n = len as usize;
            gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, buf_gpa, &mut frame[..n])
                .map_err(|_| Errno::Fault)?;
            crate::host_net::tx(&frame[..n])?;
            Ok(0)
        }
        hv_abi::HOST_NET_RX => {
            let n = crate::host_net::rx(&mut frame)?;
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, &frame[..n])
                .map_err(|_| Errno::Fault)?;
            Ok(n as u64)
        }
        hv_abi::HOST_NET_RX_FLUSH => Ok(u64::from(crate::host_net::flush_rx())),
        _ => Err(Errno::Inval),
    }
}

/// `HostBlkIo`: rdi = op, rsi = GPA of a dom0 buffer, rdx = first sector, r10 = sector count.
/// Dom0-only. Drives the active host persistence disk (NVMe, AHCI, or `virtio-blk`); returns
/// `NoSys` when no host disk was found at boot (except `HOST_BLK_AHCI_INFO`, which always writes
/// an `AhciInfo` struct with `present = 0` or `1`).
fn nul_str(buf: &[u8]) -> Result<&str, Errno> {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..len]).map_err(|_| Errno::Inval)
}

fn host_blk_io(hhdm: u64, dom: &mut Domain) -> HvResult {
    let r = &dom.vcpu.regs;
    let (op, buf_gpa, sector, count) = (r.rdi, r.rsi, r.rdx, r.r10);
    if op == hv_abi::HOST_BLK_AHCI_INFO {
        let info = crate::host_blk::ahci_info();
        // SAFETY: `AhciInfo` is `#[repr(C)]` with explicit reserved bytes; its byte view is valid.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&info as *const hv_abi::AhciInfo) as *const u8,
                core::mem::size_of::<hv_abi::AhciInfo>(),
            )
        };
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, bytes)
            .map_err(|_| Errno::Fault)?;
        return Ok(u64::from(info.present));
    }
    if op == hv_abi::HOST_BLK_AHCI_FORMAT {
        if sector != hv_abi::HOST_BLK_AHCI_FORMAT_CONFIRM_MAGIC {
            return Err(Errno::Perm);
        }
        let mut req_bytes = [0u8; core::mem::size_of::<hv_abi::AhciFormatReq>()];
        gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, buf_gpa, &mut req_bytes)
            .map_err(|_| Errno::Fault)?;
        // SAFETY: `AhciFormatReq` is `#[repr(C)]` POD with all bit patterns valid.
        let req: hv_abi::AhciFormatReq =
            unsafe { core::ptr::read_unaligned(req_bytes.as_ptr().cast()) };
        if req.confirm_magic != hv_abi::HOST_BLK_AHCI_FORMAT_CONFIRM_MAGIC {
            return Err(Errno::Perm);
        }
        let flen = usize::from(req.model_filter_len);
        if flen > req.model_filter.len() {
            return Err(Errno::Inval);
        }
        let filter = core::str::from_utf8(&req.model_filter[..flen]).map_err(|_| Errno::Inval)?;
        crate::host_blk::ahci_format_hvos(req.expected_port, filter)?;
        return Ok(0);
    }
    if op == hv_abi::HOST_BLK_AHCI_SET_SAFE_RO {
        let enable = match sector {
            0 => false,
            1 => true,
            _ => return Err(Errno::Inval),
        };
        let unsafe_override = count == hv_abi::HOST_BLK_UNSAFE_OVERRIDE_MAGIC;
        crate::host_blk::ahci_set_safe_ro(enable, unsafe_override)?;
        return Ok(0);
    }
    if op == hv_abi::HOST_BLK_IMG_LIST {
        let resp = crate::img_cat::list();
        // SAFETY: `ImgListResp` is `#[repr(C)]` with explicit padding and all fields initialized.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&resp as *const hv_abi::ImgListResp) as *const u8,
                core::mem::size_of::<hv_abi::ImgListResp>(),
            )
        };
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, bytes)
            .map_err(|_| Errno::Fault)?;
        return Ok(0);
    }
    if matches!(
        op,
        hv_abi::HOST_BLK_IMG_IMPORT
            | hv_abi::HOST_BLK_IMG_VERIFY
            | hv_abi::HOST_BLK_IMG_CLONE
            | hv_abi::HOST_BLK_IMG_RM
            | hv_abi::HOST_BLK_IMG_BIND
            | hv_abi::HOST_BLK_SLICES_SEED
    ) {
        let mut req_bytes = [0u8; core::mem::size_of::<hv_abi::ImgOpReq>()];
        gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, buf_gpa, &mut req_bytes)
            .map_err(|_| Errno::Fault)?;
        // SAFETY: `ImgOpReq` is `#[repr(C)]` POD with all bit patterns valid.
        let req: hv_abi::ImgOpReq = unsafe { core::ptr::read_unaligned(req_bytes.as_ptr().cast()) };
        return match op {
            hv_abi::HOST_BLK_IMG_IMPORT => {
                if (req.flags & hv_abi::IMG_OP_ALL) != 0 {
                    crate::img_cat::import_all(req.flags)
                } else {
                    let name = nul_str(&req.name)?;
                    let info = crate::img_cat::import_one(name, req.flags)?;
                    if sector != 0 {
                        // SAFETY: `ImgCatalogInfo` is `#[repr(C)]` with explicit `_pad = 0`.
                        let out = unsafe {
                            core::slice::from_raw_parts(
                                (&info as *const hv_abi::ImgCatalogInfo) as *const u8,
                                core::mem::size_of::<hv_abi::ImgCatalogInfo>(),
                            )
                        };
                        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, sector, out)
                            .map_err(|_| Errno::Fault)?;
                    }
                    Ok(1)
                }
            }
            hv_abi::HOST_BLK_IMG_VERIFY => {
                let name = nul_str(&req.name)?;
                let info = crate::img_cat::verify(name)?;
                if sector != 0 {
                    // SAFETY: `ImgCatalogInfo` is `#[repr(C)]` with explicit `_pad = 0`.
                    let out = unsafe {
                        core::slice::from_raw_parts(
                            (&info as *const hv_abi::ImgCatalogInfo) as *const u8,
                            core::mem::size_of::<hv_abi::ImgCatalogInfo>(),
                        )
                    };
                    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, sector, out)
                        .map_err(|_| Errno::Fault)?;
                }
                Ok(0)
            }
            hv_abi::HOST_BLK_IMG_CLONE => {
                let src = nul_str(&req.name)?;
                let dst = nul_str(&req.dst_name)?;
                let info = crate::img_cat::clone_image(src, dst, req.flags)?;
                if sector != 0 {
                    // SAFETY: `ImgCatalogInfo` is `#[repr(C)]` with explicit `_pad = 0`.
                    let out = unsafe {
                        core::slice::from_raw_parts(
                            (&info as *const hv_abi::ImgCatalogInfo) as *const u8,
                            core::mem::size_of::<hv_abi::ImgCatalogInfo>(),
                        )
                    };
                    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, sector, out)
                        .map_err(|_| Errno::Fault)?;
                }
                Ok(0)
            }
            hv_abi::HOST_BLK_IMG_RM => {
                if req.confirm_magic != hv_abi::HOST_BLK_IMG_RM_CONFIRM_MAGIC {
                    return Err(Errno::Perm);
                }
                let name = nul_str(&req.name)?;
                crate::img_cat::remove(name)?;
                Ok(0)
            }
            hv_abi::HOST_BLK_IMG_BIND => {
                let slot = req.flags & 0xFF;
                if (req.flags & hv_abi::IMG_BIND_CLEAR) != 0 {
                    crate::img_cat::clear_slot(slot)?;
                    return Ok(0);
                }
                let info = if (req.flags & hv_abi::IMG_BIND_QUERY) != 0 {
                    let prefer_xfce = (req.flags & hv_abi::IMG_OP_RO) != 0;
                    crate::img_cat::resolve_template_slot_info(slot, prefer_xfce)?
                } else {
                    let name = nul_str(&req.name)?;
                    crate::img_cat::bind_slot(slot, name)?
                };
                if sector != 0 {
                    // SAFETY: `ImgCatalogInfo` is `#[repr(C)]` with explicit `_pad = 0`.
                    let out = unsafe {
                        core::slice::from_raw_parts(
                            (&info as *const hv_abi::ImgCatalogInfo) as *const u8,
                            core::mem::size_of::<hv_abi::ImgCatalogInfo>(),
                        )
                    };
                    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, sector, out)
                        .map_err(|_| Errno::Fault)?;
                }
                Ok(info.sector_count)
            }
            hv_abi::HOST_BLK_SLICES_SEED => {
                if req.confirm_magic != hv_abi::HOST_BLK_SLICES_SEED_CONFIRM_MAGIC {
                    return Err(Errno::Perm);
                }
                let cow_name = nul_str(&req.name)?;
                let home_name = nul_str(&req.dst_name)?;
                crate::img_cat::seed_slices(cow_name, home_name)?;
                Ok(0)
            }
            _ => Err(Errno::Inval),
        };
    }
    if !crate::host_blk::present() {
        return Err(Errno::NoSys);
    }
    let mut buf = [0u8; 8 * 512];
    match op {
        hv_abi::HOST_BLK_INFO => {
            let sectors = crate::host_blk::sectors().ok_or(Errno::NoSys)?;
            gmem::copy_to_guest(
                &dom.extents,
                &mut HhdmMem { hhdm },
                buf_gpa,
                &sectors.to_le_bytes(),
            )
            .map_err(|_| Errno::Fault)?;
            Ok(sectors)
        }
        hv_abi::HOST_BLK_READ | hv_abi::HOST_BLK_WRITE => {
            if !(1..=hv_abi::HOST_BLK_MAX_SECTORS).contains(&count) {
                return Err(Errno::Inval);
            }
            let n = count as usize * 512;
            if op == hv_abi::HOST_BLK_READ {
                crate::host_blk::read(sector, &mut buf[..n])?;
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, &buf[..n])
                    .map_err(|_| Errno::Fault)?;
            } else {
                gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, buf_gpa, &mut buf[..n])
                    .map_err(|_| Errno::Fault)?;
                crate::host_blk::write(sector, &buf[..n])?;
            }
            Ok(count)
        }
        hv_abi::HOST_BLK_FLUSH => {
            crate::host_blk::flush()?;
            Ok(0)
        }
        hv_abi::HOST_BLK_SAFEGUARD_STATUS => Ok(crate::host_blk::safeguard_status()),
        hv_abi::HOST_BLK_GUI_INFO => {
            if sector == 1 {
                crate::host_blk::debian_sectors().ok_or(Errno::NoEnt)
            } else {
                crate::host_blk::gui_sectors().ok_or(Errno::NoEnt)
            }
        }
        hv_abi::HOST_BLK_NVME_FORMAT => {
            if sector != hv_abi::HOST_BLK_FORMAT_CONFIRM_MAGIC {
                return Err(Errno::Perm);
            }
            crate::host_blk::nvme_format_hvos()?;
            Ok(0)
        }
        hv_abi::HOST_BLK_NVME_SET_SAFE_RO => {
            let enable = match sector {
                0 => false,
                1 => true,
                _ => return Err(Errno::Inval),
            };
            let unsafe_override = count == hv_abi::HOST_BLK_UNSAFE_OVERRIDE_MAGIC;
            crate::host_blk::nvme_set_safe_ro(enable, unsafe_override)?;
            Ok(0)
        }
        _ => Err(Errno::Inval),
    }
}

/// `DomNetIo`: rdi = dom_id, rsi = op, rdx = GPA of a dom0 buffer, r10 = frame length. Dom0-only.
/// `NET_TX_POP` moves the oldest frame the target's virtio-net transmitted into the buffer (at
/// least `NET_FRAME_MAX` bytes) and returns its length (`NoEnt`: none queued). `NET_RX_PUSH`
/// injects the `r10`-byte frame into the target's receive queue and raises its virtio-net IRQ
/// (`Inval`: bad length, `Busy`: ring full, `Fault`: bad buffer). `NET_STATS` writes a
/// `hv_abi::NetStats` to the buffer.
fn dom_net_io(hhdm: u64, dom: &mut Domain) -> HvResult {
    let target = domid_arg(dom.vcpu.regs.rdi)?;
    let (op, buf_gpa, len) = (dom.vcpu.regs.rsi, dom.vcpu.regs.rdx, dom.vcpu.regs.r10);
    if !matches!(
        op,
        hv_abi::NET_TX_POP | hv_abi::NET_RX_PUSH | hv_abi::NET_STATS
    ) {
        return Err(Errno::Inval);
    }
    // Frame bytes cross between dom0 memory (`dom.extents`) and the target's device state.
    let mut frame = [0u8; hv_abi::NET_FRAME_MAX];
    let mut n = 0usize;
    if op == hv_abi::NET_RX_PUSH {
        if !(14..=hv_abi::NET_FRAME_MAX as u64).contains(&len) {
            return Err(Errno::Inval);
        }
        n = len as usize;
        gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, buf_gpa, &mut frame[..n])
            .map_err(|_| Errno::Fault)?;
    }
    let net_io = |d: &mut Domain, frame: &mut [u8; hv_abi::NET_FRAME_MAX]| -> HvResult {
        let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
        let (res, raise) = match op {
            hv_abi::NET_TX_POP => {
                let (got, raise) = d.virtio.net.tx_pop(&mut frame[..], &ram);
                (got.map(|n| n as u64).ok_or(Errno::NoEnt), raise)
            }
            hv_abi::NET_RX_PUSH => match d.virtio.net.rx_push(&frame[..n], &ram) {
                Ok(raise) => (Ok(0), raise),
                Err(virtio_modern::net::FrameError::Full) => (Err(Errno::Busy), false),
                Err(virtio_modern::net::FrameError::BadLength) => (Err(Errno::Inval), false),
            },
            _ => (Ok(0), false),
        };
        if raise {
            // Route through the IOAPIC redirection table so the interrupt reaches the guest's
            // programmed vector *and* destination vCPU (multi-vCPU guests like `[1: GUI]` may
            // route GSI 15 to AP vCPU 1; `raise_virq` always targeted BSP vCPU 0).
            d.raise_gsi(hhdm, crate::pci::NET_GSI);
            d.halted = false;
        }
        res
    };
    let res = if target == dom.id {
        net_io(dom, &mut frame)
    } else {
        let mut t = crate::domain::TABLE.lock();
        let d = t
            .doms
            .iter_mut()
            .find(|d| d.id == target)
            .ok_or(Errno::NoEnt)?;
        net_io(d, &mut frame)
    };
    let out = res?;
    // Hand results back to dom0's buffer.
    match op {
        hv_abi::NET_TX_POP => {
            gmem::copy_to_guest(
                &dom.extents,
                &mut HhdmMem { hhdm },
                buf_gpa,
                &frame[..out as usize],
            )
            .map_err(|_| Errno::Fault)?;
        }
        hv_abi::NET_STATS => {
            let stats = if target == dom.id {
                dom.virtio.net.stats()
            } else {
                let t = crate::domain::TABLE.lock();
                t.doms
                    .iter()
                    .find(|d| d.id == target)
                    .ok_or(Errno::NoEnt)?
                    .virtio
                    .net
                    .stats()
            };
            // SAFETY: `NetStats` is `repr(C)` plain data (integers and byte arrays, no padding
            // bytes: its `_pad` field is explicit and zeroed by `stats()`).
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&stats as *const hv_abi::NetStats).cast::<u8>(),
                    size_of::<hv_abi::NetStats>(),
                )
            };
            gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, buf_gpa, bytes)
                .map_err(|_| Errno::Fault)?;
        }
        _ => {}
    }
    Ok(out)
}

/// `DomConsoleInput`: rdi = dom_id, rsi = byte. Feeds the target's COM1 RX ring and raises
/// the RX vIRQ (0x24) when the guest enabled it.
fn dom_console_input(dom: &mut Domain) -> HvResult {
    let target = domid_arg(dom.vcpu.regs.rdi)?;
    let byte = (dom.vcpu.regs.rsi & 0xFF) as u8;
    let feed = |d: &mut Domain| {
        // A guest that is already running but has not enabled the RX interrupt has not
        // opened its serial port yet: a real 8250 start-up would discard the byte (-EBUSY).
        // Input queued before the guest produced any output is still accepted.
        if d.uart.tx_seen() && !d.uart.rx_irq_enabled() {
            return Err(Errno::Busy);
        }
        if !d.uart.push_rx(byte) {
            return Err(Errno::Inval);
        }
        if d.uart.rx_irq_enabled() {
            d.pending_virq = Some(0x24);
            d.halted = false;
        }
        Ok(0)
    };
    if target == dom.id {
        return feed(dom);
    }
    let mut t = crate::domain::TABLE.lock();
    let d = t
        .doms
        .iter_mut()
        .find(|d| d.id == target)
        .ok_or(Errno::NoEnt)?;
    feed(d)
}

/// Read a plain-data `repr(C)` struct (integers/byte arrays only) from the caller's memory.
fn read_struct<T: Copy>(hhdm: u64, dom: &Domain, gpa: u64) -> Result<T, Errno> {
    let mut v = core::mem::MaybeUninit::<T>::zeroed();
    // SAFETY: `v` is zero-initialised storage of exactly `size_of::<T>()` bytes; callers only
    // instantiate `T` with hv_abi structs where every bit pattern is valid.
    let bytes =
        unsafe { core::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, size_of::<T>()) };
    gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, gpa, bytes).map_err(|_| Errno::Fault)?;
    // SAFETY: fully initialised above (zeroed, then overwritten byte for byte).
    Ok(unsafe { v.assume_init() })
}

/// Convert a hypercall argument to a domain id (anything above u32 cannot exist).
fn domid_arg(v: u64) -> Result<u32, Errno> {
    u32::try_from(v).map_err(|_| Errno::NoEnt)
}

/// `DomCreate`: rdi = GPA of `hv_abi::DomCreate`. Returns the new domain id.
fn dom_create(hhdm: u64, dom: &mut Domain) -> HvResult {
    let req: hv_abi::DomCreate = read_struct(hhdm, dom, dom.vcpu.regs.rdi)?;
    let nr_vcpus = if req.nr_vcpus == 0 { 1 } else { req.nr_vcpus };
    if req.abi != hv_abi::ABI_VERSION
        || !(1..=MAX_MEM_PAGES).contains(&req.mem_pages)
        || nr_vcpus > hv_abi::MAX_VCPUS_PER_DOM
    {
        return Err(Errno::Inval);
    }
    let caps = arch_x86_64::svm::probe().map_err(|_| Errno::NoSys)?;
    // The guest layout needs 1 MiB of RAM, so smaller requests are backed by 256 pages.
    let pages = req.mem_pages.max(256);
    let free = crate::memory::FRAMES
        .lock()
        .as_ref()
        .map_or(0, |a| a.free_frames());
    let mut t = TABLE.lock();
    // The caller is not in the table while it runs but is live too.
    // Reserve enough frames for 4K NPT page tables (`pages / 512`) plus VMCB/IOPM/MSRPM margin.
    let npt_margin = (pages / 512) + CREATE_MARGIN_FRAMES;
    if t.doms.len() + 1 >= MAX_LIVE_DOMAINS || free < pages + npt_margin {
        return Err(Errno::NoMem);
    }
    let id = t.next_id;
    let end = req
        .name
        .iter()
        .position(|b| *b == 0)
        .unwrap_or(req.name.len());
    let mut name = alloc::string::String::new();
    for b in &req.name[..end] {
        name.push(if b.is_ascii_graphic() {
            *b as char
        } else {
            '?'
        });
    }
    if name.is_empty() {
        name = alloc::format!("d{}", id);
    }
    let mut d = Domain::try_create_empty(hhdm, caps, id, name, pages).ok_or(Errno::NoMem)?;
    if nr_vcpus > 1 {
        if let Err(e) = d.set_vcpus(caps, nr_vcpus) {
            d.destroy();
            return Err(e);
        }
    }
    d.log_pin();
    t.next_id += 1;
    t.doms.push(d);
    Ok(id as u64)
}

/// Image sink that writes into a domain's guest memory.
struct DomSink<'a> {
    hhdm: u64,
    ex: &'a gmem::Extents,
}

impl elf64::ImageSink for DomSink<'_> {
    fn write(&mut self, gpa: u64, data: &[u8]) -> Result<(), ()> {
        gmem::copy_to_guest(self.ex, &mut HhdmMem { hhdm: self.hhdm }, gpa, data).map_err(|_| ())
    }

    fn zero(&mut self, gpa: u64, len: usize) -> Result<(), ()> {
        gmem::zero_guest(self.ex, &mut HhdmMem { hhdm: self.hhdm }, gpa, len as u64).map_err(|_| ())
    }
}

/// `DomBuild`: rdi = GPA of `hv_abi::DomBuild`. Loads an image into the target and readies it.
fn dom_build(hhdm: u64, dom: &mut Domain) -> HvResult {
    let req: hv_abi::DomBuild = read_struct(hhdm, dom, dom.vcpu.regs.rdi)?;
    if req.src_len == 0 || req.src_len > MAX_IMAGE {
        return Err(Errno::Inval);
    }
    let kind = match req.kind {
        k if k == hv_abi::ImageKind::Elf64 as u32 => hv_abi::ImageKind::Elf64,
        k if k == hv_abi::ImageKind::Flat as u32 => hv_abi::ImageKind::Flat,
        _ => return Err(Errno::Inval),
    };
    let mut t = TABLE.lock();
    let target = t
        .doms
        .iter_mut()
        .find(|d| d.id == req.domid)
        .ok_or(Errno::NoEnt)?;
    if target.status != Status::Ready || target.state == hv_abi::DomState::Running {
        return Err(Errno::Busy);
    }
    let mut img = alloc::vec![0u8; req.src_len as usize];
    gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, req.src_gpa, &mut img)
        .map_err(|_| Errno::Fault)?;
    let entry = match kind {
        hv_abi::ImageKind::Flat => {
            gmem::copy_to_guest(&target.extents, &mut HhdmMem { hhdm }, req.load_gpa, &img)
                .map_err(|_| Errno::Fault)?;
            req.load_gpa
        }
        hv_abi::ImageKind::Elf64 => elf64::load_elf64(
            &img,
            &mut DomSink {
                hhdm,
                ex: &target.extents,
            },
        )
        .map_err(|_| Errno::Inval)?,
    };
    if !target.extents.contains(entry, 1) {
        return Err(Errno::Inval);
    }
    target.vcpu.view().set_u64(svm_defs::OFF_RIP, entry);
    target.built = true;
    target.state = hv_abi::DomState::Paused;
    Ok(0)
}

/// `DomLoadLinux`: rdi = GPA of `hv_abi::LinuxLoadReq`. Copies the bzImage, initrd and command
/// line (the disk is copied straight into its frames) out of the caller's RAM and loads them into the (ready, not running) target domain.
fn dom_load_linux(hhdm: u64, dom: &mut Domain) -> HvResult {
    let req: hv_abi::LinuxLoadReq = read_struct(hhdm, dom, dom.vcpu.regs.rdi)?;
    if req.bzimage_len == 0
        || req.bzimage_len > MAX_LINUX_BZIMAGE
        || req.initrd_len > MAX_LINUX_INITRD
        || req.cmdline_len > MAX_LINUX_CMDLINE
        || req.disk_len > MAX_LINUX_DISK
        || req.disk_cap_mib > MAX_LINUX_DISK_CAP_MIB
        || (req.disk_cap_mib != 0 && u64::from(req.disk_cap_mib) << 20 < req.disk_len)
        || (req.disk_len != 0 && dom.extents.translate(req.disk_gpa, req.disk_len).is_none())
    {
        return Err(Errno::Inval);
    }
    let mut copy = |gpa: u64, len: u64| -> Result<alloc::vec::Vec<u8>, Errno> {
        let mut buf = alloc::vec![0u8; len as usize];
        if len != 0 {
            gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, gpa, &mut buf)
                .map_err(|_| Errno::Fault)?;
        }
        Ok(buf)
    };
    let bzimage = copy(req.bzimage_gpa, req.bzimage_len)?;
    let initrd = copy(req.initrd_gpa, req.initrd_len)?;
    let cmdline = copy(req.cmdline_gpa, req.cmdline_len)?;
    let mut t = TABLE.lock();
    let target = t
        .doms
        .iter_mut()
        .find(|d| d.id == req.dom_id)
        .ok_or(Errno::NoEnt)?;
    if target.status != Status::Ready || target.state == hv_abi::DomState::Running {
        return Err(Errno::Busy);
    }
    crate::linux_loader::load_linux_guest(
        target,
        &bzimage,
        &initrd,
        &cmdline,
        &crate::linux_loader::DiskSrc {
            src: &dom.extents,
            gpa: req.disk_gpa,
            len: req.disk_len,
            cap_bytes: u64::from(req.disk_cap_mib) << 20,
        },
    )
    .map_err(|e| Errno::from_i64(e).unwrap_or(Errno::Inval))?;
    target.built = true;
    target.state = hv_abi::DomState::Paused;
    Ok(0)
}

/// Timer-preempted slices a child may use per `DomUnpause` before control returns to the caller.
const UNPAUSE_PREEMPT_BUDGET: u32 = 16;

/// `DomFileXfer` (card 27.2): `rdi = op` (`XFER_PULL`/`XFER_PUSH`/`XFER_AUDIT_POLICY`),
/// `rsi = dom_id`, `rdx = dom0_buf_gpa`, `r10 = len`. Dom0-only.
fn dom_file_xfer(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id_raw = dom.vcpu.regs.rsi;
    let arg = dom.vcpu.regs.rdx;
    let len_arg = dom.vcpu.regs.r10;
    match op {
        hv_abi::XFER_PULL => {
            let id = domid_arg(id_raw)?;
            let mut data = {
                let t = TABLE.lock();
                let d = t.doms.iter().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
                if d.caps & hv_abi::CAP_FILE_XFER == 0 {
                    drop(t);
                    audit_deny(id, Hc::DomFileXfer as u32, hv_abi::CAP_FILE_XFER);
                    return Err(Errno::Perm);
                }
                let n = d.virtio.vsock.xfer_out.len().min(hv_abi::FILE_XFER_MAX);
                d.virtio.vsock.xfer_out[..n].to_vec()
            };
            let out_len = data.len() as u64;
            let res = if !data.is_empty() {
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, &data)
                    .map_err(|_| Errno::Fault)
            } else {
                Ok(())
            };
            data.fill(0);
            res?;
            Ok(out_len)
        }
        hv_abi::XFER_PUSH => {
            let id = domid_arg(id_raw)?;
            let n = usize::try_from(len_arg).map_err(|_| Errno::Inval)?;
            if n > hv_abi::FILE_XFER_MAX {
                return Err(Errno::Inval);
            }
            let mut buf = alloc::vec![0u8; n];
            if n > 0
                && gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, arg, &mut buf).is_err()
            {
                buf.fill(0);
                return Err(Errno::Fault);
            }
            let mut t = TABLE.lock();
            let d = t.doms.iter_mut().find(|d| d.id == id).ok_or_else(|| {
                buf.fill(0);
                Errno::NoEnt
            })?;
            if d.caps & hv_abi::CAP_FILE_XFER == 0 {
                drop(t);
                buf.fill(0);
                audit_deny(id, Hc::DomFileXfer as u32, hv_abi::CAP_FILE_XFER);
                return Err(Errno::Perm);
            }
            d.virtio.vsock.xfer_in.fill(0);
            d.virtio.vsock.xfer_in = buf;
            Ok(n as u64)
        }
        hv_abi::XFER_AUDIT_POLICY => {
            let id = domid_arg(id_raw)?;
            audit_deny(id, Hc::DomFileXfer as u32, hv_abi::CAP_FILE_XFER);
            Ok(0)
        }
        // `op == 3`: consume & zeroize `xfer_out` for domain `rsi` (Batch 50 `qvm-copy`).
        3 => {
            let id = domid_arg(id_raw)?;
            let mut t = TABLE.lock();
            let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            d.virtio.vsock.xfer_out.fill(0);
            d.virtio.vsock.xfer_out.clear();
            Ok(0)
        }
        _ => Err(Errno::Inval),
    }
}

/// Status-bar clipboard indicator: `(source_dom_id << 32) | byte_len`, `0` when empty.
static CLIP_BAR_INFO: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// `DomClipboard` (card 27.1): `rdi = op` (`CLIP_PULL`/`CLIP_PUSH`/`CLIP_BAR_SET`), `rsi = dom_id`,
/// `rdx = dom0_buf_gpa` (or byte len for `CLIP_BAR_SET`), `r10 = len`. Dom0-only.
fn dom_clipboard(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id_raw = dom.vcpu.regs.rsi;
    let arg = dom.vcpu.regs.rdx;
    let len_arg = dom.vcpu.regs.r10;
    match op {
        hv_abi::CLIP_PULL => {
            let id = domid_arg(id_raw)?;
            let cap = usize::try_from(len_arg)
                .unwrap_or(hv_abi::CLIPBOARD_MAX)
                .min(hv_abi::CLIPBOARD_STAGING_MAX);
            let mut buf = {
                let t = TABLE.lock();
                let d = t.doms.iter().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
                if d.caps & hv_abi::CAP_CLIPBOARD_OUT == 0 {
                    drop(t);
                    audit_deny(id, Hc::DomClipboard as u32, hv_abi::CAP_CLIPBOARD_OUT);
                    return Err(Errno::Perm);
                }
                let n = d.virtio.vsock.clip_out.len().min(cap);
                d.virtio.vsock.clip_out[..n].to_vec()
            };
            let n = buf.len();
            let res = if n > 0 {
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, &buf)
                    .map_err(|_| Errno::Fault)
            } else {
                Ok(())
            };
            buf.fill(0);
            res?;
            Ok(n as u64)
        }
        hv_abi::CLIP_PUSH => {
            let id = domid_arg(id_raw)?;
            let n = usize::try_from(len_arg).map_err(|_| Errno::Inval)?;
            if n > hv_abi::CLIPBOARD_STAGING_MAX {
                return Err(Errno::Inval);
            }
            let mut buf = alloc::vec![0u8; n];
            if n > 0
                && gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, arg, &mut buf).is_err()
            {
                buf.fill(0);
                return Err(Errno::Fault);
            }
            let mut t = TABLE.lock();
            let d = t.doms.iter_mut().find(|d| d.id == id).ok_or_else(|| {
                buf.fill(0);
                Errno::NoEnt
            })?;
            if d.caps & hv_abi::CAP_CLIPBOARD_IN == 0 {
                drop(t);
                buf.fill(0);
                audit_deny(id, Hc::DomClipboard as u32, hv_abi::CAP_CLIPBOARD_IN);
                return Err(Errno::Perm);
            }
            d.virtio.vsock.clip_in.fill(0);
            d.virtio.vsock.clip_in = buf;
            Ok(n as u64)
        }
        hv_abi::CLIP_BAR_SET => {
            let src_id = id_raw & 0xFFFF_FFFF;
            let bytes = arg.min(hv_abi::CLIPBOARD_STAGING_MAX as u64);
            let packed = if bytes > 0 || src_id == hv_abi::CLIP_BAR_CLEARED {
                (src_id << 32) | bytes
            } else {
                0
            };
            CLIP_BAR_INFO.store(packed, Ordering::Relaxed);
            Ok(0)
        }
        hv_abi::CLIP_REQ_PULL | hv_abi::CLIP_REQ_PUSH => {
            let id = domid_arg(id_raw)?;
            let cmd: &[u8] = if op == hv_abi::CLIP_REQ_PULL {
                b"GRAB\n"
            } else {
                b"LOAD\n"
            };
            let mut t = TABLE.lock();
            let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            let ram = crate::virtio::GuestRam::new(&d.extents, hhdm);
            let (signaled, raise) = d.virtio.vsock.notify_clip_cmd(cmd, &ram);
            if raise {
                d.raise_gsi(hhdm, crate::pci::VSOCK_GSI);
                d.halted = false;
            }
            Ok(u64::from(signaled))
        }
        hv_abi::CLIP_POLL_READY => {
            let id = domid_arg(id_raw)?;
            let t = TABLE.lock();
            let d = t.doms.iter().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            Ok(u64::from(d.virtio.vsock.clip_pull_done))
        }
        _ => Err(Errno::Inval),
    }
}

/// `DomClipboardOp` (card 37.0): `rdi = op` (`ClipboardOp`), `rsi = src/dst dom_id`,
/// `rdx = buffer GPA`, `r10 = len/flags`. Dom0-only.
fn dom_clipboard_op(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id_raw = dom.vcpu.regs.rsi;
    let arg = dom.vcpu.regs.rdx;
    let len_arg = dom.vcpu.regs.r10;

    match ClipboardOp::from_u64(op) {
        Some(ClipboardOp::ClipboardCopy) => {
            let src_dom_id = domid_arg(id_raw)?;
            crate::clipboard::clipboard_copy(hhdm, dom, src_dom_id, arg, len_arg as u32)
        }
        Some(ClipboardOp::ClipboardLatch) => {
            let src_dom_id = domid_arg(id_raw)?;
            let src_zone = (arg & 0xFF) as u8;
            let flags = len_arg;
            crate::clipboard::clipboard_latch(src_dom_id, src_zone, flags)
        }
        Some(ClipboardOp::ClipboardPaste) => {
            let dst_dom_id = domid_arg(id_raw)?;
            let max_len = (len_arg & 0xFFFF_FFFF) as u32;
            let dst_zone = ((len_arg >> 40) & 0xFF) as u8;
            let override_flag = ((len_arg >> 48) & 1) != 0;
            let keep_latched = (len_arg & hv_abi::CLIP_PASTE_KEEP) != 0;
            crate::clipboard::clipboard_paste(
                hhdm,
                dom,
                dst_dom_id,
                arg,
                max_len,
                dst_zone,
                override_flag,
                keep_latched,
            )
        }
        Some(ClipboardOp::ClipboardWipe) => crate::clipboard::clipboard_wipe(hhdm),
        Some(ClipboardOp::ClipboardStats) => crate::clipboard::clipboard_stats(hhdm, dom, arg),
        _ => Err(Errno::Inval),
    }
}

/// `DomFileDiodeOp` (card 37.2): `rdi = op` (`FileDiodeOp`), `rsi = src/dst dom_id`, `rdx = buffer
/// GPA or `DiodeStageReq` GPA, `r10 = len/flags/dst_zone`. Dom0-only.
fn dom_file_diode_op(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id_raw = dom.vcpu.regs.rsi;
    let arg = dom.vcpu.regs.rdx;
    let flags = dom.vcpu.regs.r10;

    match hv_abi::FileDiodeOp::from_u64(op) {
        Some(hv_abi::FileDiodeOp::DiodeStage) => {
            // `arg` is the GPA of a `DiodeStageReq` in dom0 RAM.
            let req = read_struct::<hv_abi::DiodeStageReq>(hhdm, dom, arg)?;
            crate::diode::diode_stage(hhdm, dom, req)
        }
        Some(hv_abi::FileDiodeOp::DiodeAuthorize) => {
            let dst_dom_id = domid_arg(id_raw)?;
            let dst_zone = (arg & 0xFF) as u8;
            crate::diode::diode_authorize(dst_dom_id, dst_zone, flags)
        }
        Some(hv_abi::FileDiodeOp::DiodeReceive) => {
            let dst_dom_id = domid_arg(id_raw)?;
            crate::diode::diode_receive(hhdm, dom, dst_dom_id, arg, flags)
        }
        Some(hv_abi::FileDiodeOp::DiodeWipe) => crate::diode::diode_wipe(),
        Some(hv_abi::FileDiodeOp::DiodeStats) => crate::diode::diode_stats(hhdm, dom, arg),
        None => Err(Errno::Inval),
    }
}

/// Bounded kernel security audit ring buffer (card 27.0).
struct SecAuditRing {
    next_seq: u64,
    head: usize,
    count: usize,
    entries: [hv_abi::SecAuditEntry; hv_abi::SEC_AUDIT_MAX],
}

static SEC_AUDIT: crate::smp::IrqSpinLock<SecAuditRing> =
    crate::smp::IrqSpinLock::new(SecAuditRing {
        next_seq: 1,
        head: 0,
        count: 0,
        entries: [hv_abi::SecAuditEntry {
            seq: 0,
            tsc: 0,
            dom_id: 0,
            op_code: 0,
            missing_cap: 0,
        }; hv_abi::SEC_AUDIT_MAX],
    });

/// Record a denied hypercall or capability violation in the kernel security audit ring buffer.
pub fn audit_deny(dom_id: u32, op_code: u32, missing_cap: u64) {
    audit_event(dom_id, op_code, missing_cap);
}

/// Append one record (attach/detach/deny or hypercall denial) to the kernel security audit ring.
pub fn audit_event(dom_id: u32, op_code: u32, missing_cap: u64) {
    // SAFETY: rdtsc has no memory effects and is permitted at CPL 0.
    let tsc = unsafe { core::arch::x86_64::_rdtsc() };
    let seq = {
        let mut ring = SEC_AUDIT.lock();
        let seq = ring.next_seq;
        ring.next_seq = ring.next_seq.wrapping_add(1);
        let idx = (ring.head + ring.count) % hv_abi::SEC_AUDIT_MAX;
        ring.entries[idx] = hv_abi::SecAuditEntry {
            seq,
            tsc,
            dom_id,
            op_code,
            missing_cap,
        };
        if ring.count < hv_abi::SEC_AUDIT_MAX {
            ring.count += 1;
        } else {
            ring.head = (ring.head + 1) % hv_abi::SEC_AUDIT_MAX;
        }
        seq
    };
    arch_x86_64::serial_println!(
        "[sec-audit] seq={} deny dom={} op={} cap={:#x}",
        seq,
        dom_id,
        op_code,
        missing_cap
    );
}

/// `DomSetCaps` (card 27.0): rdi = op (`CAPS_SET`/`CAPS_GET`/`CAPS_AUDIT_READ`/`CAPS_AUDIT_CLEAR`),
/// rsi = dom_id, rdx = mask or dom0 buffer GPA. Dom0-only.
fn dom_set_caps(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id_raw = dom.vcpu.regs.rsi;
    let arg = dom.vcpu.regs.rdx;
    match op {
        hv_abi::CAPS_SET => {
            let id = domid_arg(id_raw)?;
            if id == dom.id {
                return Err(Errno::Inval);
            }
            let mask = arg & (hv_abi::CAP_ALL | hv_abi::CAP_NET_DRV | hv_abi::CAP_DOM_MANAGE);
            let mut t = TABLE.lock();
            let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            d.caps = mask;
            Ok(mask)
        }
        hv_abi::CAPS_GET => {
            let id = domid_arg(id_raw)?;
            if id == dom.id {
                return Ok(dom.caps);
            }
            let t = TABLE.lock();
            let d = t.doms.iter().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
            Ok(d.caps)
        }
        hv_abi::CAPS_AUDIT_READ => {
            let mut tmp = [hv_abi::SecAuditEntry::default(); hv_abi::SEC_AUDIT_MAX];
            let n = {
                let ring = SEC_AUDIT.lock();
                for i in 0..ring.count {
                    tmp[i] = ring.entries[(ring.head + i) % hv_abi::SEC_AUDIT_MAX];
                }
                ring.count
            };
            let byte_len = n * core::mem::size_of::<hv_abi::SecAuditEntry>();
            if byte_len > 0 {
                // SAFETY: `SecAuditEntry` is `#[repr(C)]` plain integer fields with no padding holes.
                let bytes =
                    unsafe { core::slice::from_raw_parts(tmp.as_ptr() as *const u8, byte_len) };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                    .map_err(|_| Errno::Fault)?;
            }
            Ok(n as u64)
        }
        hv_abi::CAPS_AUDIT_CLEAR => {
            let mut ring = SEC_AUDIT.lock();
            ring.head = 0;
            ring.count = 0;
            Ok(0)
        }
        hv_abi::CAPS_AUDIT_LOG => {
            // Card 43.1: dom0 logs a `sys-firewall` egress denial (`rdx` = op_code,
            // `r10` = packed packet metadata, `rsi` = source zone domain id).
            let id = domid_arg(id_raw)?;
            let op_code = u32::try_from(arg).map_err(|_| Errno::Inval)?;
            audit_deny(id, op_code, dom.vcpu.regs.r10);
            Ok(0)
        }
        _ => Err(Errno::Inval),
    }
}

/// `DomSetVcpus` (card 31.0): `rdi = op` (`VCPU_OP_SET_COUNT` / `VCPU_OP_QUERY` /
/// `VCPU_OP_READ_MADT`), `rsi = dom_id`, `rdx = arg1`, `r10 = arg2`. Dom0-only.
fn dom_set_vcpus(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let target = domid_arg(dom.vcpu.regs.rsi)?;
    let (arg1, arg2) = (dom.vcpu.regs.rdx, dom.vcpu.regs.r10);
    match op {
        hv_abi::VCPU_OP_SET_COUNT => {
            if target == dom.id {
                return Err(Errno::Inval);
            }
            let count = u32::try_from(arg1).map_err(|_| Errno::Inval)?;
            let caps = arch_x86_64::svm::probe().map_err(|_| Errno::NoSys)?;
            let mut t = TABLE.lock();
            let d = t
                .doms
                .iter_mut()
                .find(|d| d.id == target)
                .ok_or(Errno::NoEnt)?;
            if d.status != Status::Ready || d.state == hv_abi::DomState::Running {
                return Err(Errno::Busy);
            }
            let prev = d.nr_vcpus;
            let n = d.set_vcpus(caps, count)?;
            if n != prev {
                d.log_pin();
            }
            Ok(n as u64)
        }
        hv_abi::VCPU_OP_QUERY => {
            let vcpu_id = u32::try_from(arg1).map_err(|_| Errno::Inval)?;
            let info = if target == dom.id {
                dom.vcpu_info(vcpu_id).ok_or(Errno::Inval)?
            } else {
                let t = TABLE.lock();
                let d = t.doms.iter().find(|d| d.id == target).ok_or(Errno::NoEnt)?;
                d.vcpu_info(vcpu_id).ok_or(Errno::Inval)?
            };
            if arg2 != 0 {
                // SAFETY: `VcpuInfo` is `repr(C)` plain data with no padding (4*4 + 2*8 = 32 bytes).
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&raw const info).cast::<u8>(),
                        size_of::<hv_abi::VcpuInfo>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg2, bytes)
                    .map_err(|_| Errno::Fault)?;
            }
            Ok(info.state as u64)
        }
        hv_abi::VCPU_OP_READ_MADT => {
            let (out_gpa, max_len) = (arg1, arg2);
            if out_gpa == 0 || max_len < linux_boot::acpi::HEADER_LEN as u64 {
                return Err(Errno::Inval);
            }
            let madt_gpa = linux_boot::acpi::ACPI_BASE_GPA + linux_boot::acpi::MADT_OFF as u64;
            let mut buf = [0u8; 256];
            let madt_len = {
                let t = TABLE.lock();
                let d = t.doms.iter().find(|d| d.id == target).ok_or(Errno::NoEnt)?;
                let mut hdr = [0u8; linux_boot::acpi::HEADER_LEN];
                gmem::copy_from_guest(&d.extents, &HhdmMem { hhdm }, madt_gpa, &mut hdr)
                    .map_err(|_| Errno::Fault)?;
                if &hdr[0..4] != b"APIC" {
                    return Err(Errno::NoEnt);
                }
                let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                if len < 44 || len > buf.len() || len as u64 > max_len {
                    return Err(Errno::Inval);
                }
                gmem::copy_from_guest(&d.extents, &HhdmMem { hhdm }, madt_gpa, &mut buf[..len])
                    .map_err(|_| Errno::Fault)?;
                len
            };
            gmem::copy_to_guest(
                &dom.extents,
                &mut HhdmMem { hhdm },
                out_gpa,
                &buf[..madt_len],
            )
            .map_err(|_| Errno::Fault)?;
            Ok(madt_len as u64)
        }
        _ => Err(Errno::Inval),
    }
}

/// `DomSmpRun` (card 26.1): rdi = op (`SMP_RUN_SUBMIT` / `SMP_RUN_POLL`), rsi = domid,
/// rdx = vcpu_id (default 0 for BSP).
/// Submits a built `Ready` domain to the SMP ready queue for concurrent AP execution, or polls
/// completion returning the executing host CPU's Local APIC ID.
fn dom_smp_run(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id = domid_arg(dom.vcpu.regs.rsi)?;
    let vcpu_id = u32::try_from(dom.vcpu.regs.rdx).map_err(|_| Errno::Inval)?;
    match op {
        hv_abi::SMP_RUN_SUBMIT | hv_abi::SMP_RUN_SUBMIT_SLICE => {
            let mut child = {
                let mut t = TABLE.lock();
                let pos = t.doms.iter().position(|d| d.id == id).ok_or(Errno::NoEnt)?;
                let d = &t.doms[pos];
                if !d.built || d.status != Status::Ready || vcpu_id >= d.nr_vcpus {
                    return Err(Errno::Inval);
                }
                if vcpu_id != 0 {
                    return Err(Errno::Busy);
                }
                t.doms.remove(pos)
            };
            child.state = hv_abi::DomState::Running;
            child.halted = false;
            let budget = if op == hv_abi::SMP_RUN_SUBMIT_SLICE {
                Some(UNPAUSE_PREEMPT_BUDGET)
            } else {
                None
            };
            crate::smp::submit_domain(hhdm, child, budget);
            Ok(0)
        }
        hv_abi::SMP_RUN_POLL => {
            {
                let t = TABLE.lock();
                if let Some(d) = t.doms.iter().find(|d| d.id == id) {
                    return if d.state != hv_abi::DomState::Running {
                        Ok(d.last_apic_id as u64)
                    } else {
                        Err(Errno::Busy)
                    };
                }
            }
            if crate::smp::is_in_flight(id) {
                crate::xhci::poll_bg();
                Err(Errno::Busy)
            } else {
                Err(Errno::NoEnt)
            }
        }
        _ => Err(Errno::Inval),
    }
}

/// `DomUnpause`: rdi = domid. Runs the built domain until it halts or dies (a yield just
/// continues it) or it used up its preemption budget (it then stays `Ready` and the call
/// returns 0 so the caller can destroy it).
fn dom_unpause(hhdm: u64, dom: &mut Domain) -> HvResult {
    let id = domid_arg(dom.vcpu.regs.rdi)?;
    let vcpu_id = u32::try_from(dom.vcpu.regs.rsi).map_err(|_| Errno::Inval)?;
    let (pos, mut child) = {
        let mut t = TABLE.lock();
        let pos = t.doms.iter().position(|d| d.id == id).ok_or(Errno::NoEnt)?;
        let d = &t.doms[pos];
        if !d.built || d.status != Status::Ready || vcpu_id >= d.nr_vcpus {
            return Err(Errno::Inval);
        }
        if vcpu_id != 0 {
            return Err(Errno::Busy);
        }
        (pos, t.doms.remove(pos))
    };
    child.state = hv_abi::DomState::Running;
    child.halted = false;
    // Card 47.2: run `child` on its statically pinned physical core (Core 1 for service domains,
    // Cores 2+ for guests) whenever that core differs from the caller's CPU; run inline when
    // `pinned_cpu == current_cpu` (e.g. `-smp 1` fallback) so it can never self-deadlock.
    if child.pinned_cpu != crate::smp::current_cpu().cpu_id
        && crate::smp::cpu_can_run(child.pinned_cpu)
    {
        crate::smp::run_domain_on_pinned(hhdm, child, Some(UNPAUSE_PREEMPT_BUDGET));
    } else {
        // The table lock is not held while the child runs.
        if !crate::sched::run_to_end(hhdm, &mut child, Some(UNPAUSE_PREEMPT_BUDGET)) {
            child.state = hv_abi::DomState::Paused;
        }
        let mut t = TABLE.lock();
        let pos = pos.min(t.doms.len());
        t.doms.insert(pos, child);
    }
    Ok(0)
}

/// `DomPause`: rdi = domid.
fn dom_pause(dom: &mut Domain) -> HvResult {
    let id = domid_arg(dom.vcpu.regs.rdi)?;
    let mut t = TABLE.lock();
    let d = t.doms.iter_mut().find(|d| d.id == id).ok_or(Errno::NoEnt)?;
    if d.status != Status::Ready {
        return Err(Errno::Inval);
    }
    d.state = hv_abi::DomState::Paused;
    Ok(0)
}

/// `DomDestroy`: rdi = domid. Frees every host frame recorded for the domain.
fn dom_destroy(hhdm: u64, dom: &mut Domain) -> HvResult {
    let id = domid_arg(dom.vcpu.regs.rdi)?;
    if id == dom.id {
        return Err(Errno::Busy);
    }
    // Drop grants/foreign mappings first so no domain keeps a PTE to freed frames.
    crate::grant::cleanup_domain(hhdm, id, Some(&mut *dom));
    crate::event::cleanup_domain(id);
    crate::clipboard::cleanup_domain_clipboard(id);
    crate::diode::cleanup_domain_diode(id);
    crate::snapshot::cleanup_dirty_domain(id);
    crate::pkg::cleanup_domain(id);
    crate::template::cleanup_domain(id);
    let (victim, any_gpu_left) = {
        let mut t = TABLE.lock();
        let pos = t.doms.iter().position(|d| d.id == id).ok_or(Errno::NoEnt)?;
        let victim = t.doms.remove(pos);
        let any_gpu = t.doms.iter().any(|d| d.virtio.gpu.g2d.stats.flushes > 0);
        (victim, any_gpu)
    };
    victim.destroy();
    // A destroyed domain cannot keep the compositor focus or active AC97 DMA stream.
    let was_focused = crate::virtio::FOCUSED_DOM
        .compare_exchange(id, hv_abi::FOCUS_NONE, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok();
    if was_focused {
        crate::host_audio::stop();
    } else {
        crate::host_audio::stop_for_dom(id);
    }
    if !any_gpu_left && crate::virtio::FOCUSED_DOM.load(Ordering::Relaxed) == hv_abi::FOCUS_NONE {
        crate::fb::release_graphics();
    }
    Ok(0)
}

/// `Hc::DomSnapshotOp` (card 38.0): rdi = op (`SnapshotOp`), rsi = dom_id, rdx = optional GPA of a
/// `SnapshotStatus` struct in dom0 RAM. A privileged (dom0-only) hypercall.
///
/// `SnapQuiesce` / `SnapResume` toggle the target domain's pause state (card 38.0); the remaining
/// sub-operations (`SnapCapture` / `SnapRestore` / `SnapDirtyArm` / `SnapDirtySync`) are stubbed
/// with a structured `SnapshotStatus` (result `-ENOSYS`) until the kernel snapshot module lands in
/// card 38.1.
fn dom_snapshot_op(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let id = domid_arg(dom.vcpu.regs.rsi)?;
    let status_gpa = dom.vcpu.regs.rdx;
    let buf_gpa = dom.vcpu.regs.rdx;
    let buf_cap = dom.vcpu.regs.r10;
    let dirty_status_gpa = dom.vcpu.regs.r10;

    // Only a privileged caller may snapshot/restore arbitrary domains.
    if !dom.privileged {
        return Err(Errno::Perm);
    }

    let snap_op = hv_abi::SnapshotOp::from_u64(op);

    // Record every snapshot operation in the flight recorder (card 38.0).
    crate::trace::record_snapshot(dom.id as u16, dom.active_vcpu as u8, op as u16, id, 0);

    let result: HvResult = match snap_op {
        Some(hv_abi::SnapshotOp::SnapQuiesce) => {
            // Pause the target domain's vCPUs at a clean VMEXIT boundary.
            let mut t = TABLE.lock();
            match t.doms.iter_mut().find(|d| d.id == id) {
                Some(d) if d.status == Status::Ready => {
                    d.state = hv_abi::DomState::Paused;
                    Ok(0)
                }
                Some(_) => Err(Errno::Inval),
                None => Err(Errno::NoEnt),
            }
        }
        Some(hv_abi::SnapshotOp::SnapResume) => {
            // Unpause the target domain's vCPUs.
            let mut t = TABLE.lock();
            match t.doms.iter_mut().find(|d| d.id == id) {
                Some(d) if d.status == Status::Ready => {
                    d.state = hv_abi::DomState::Running;
                    Ok(0)
                }
                Some(_) => Err(Errno::Inval),
                None => Err(Errno::NoEnt),
            }
        }
        Some(hv_abi::SnapshotOp::SnapCapture) => {
            crate::snapshot::capture(hhdm, dom, id, buf_gpa, buf_cap)
        }
        Some(hv_abi::SnapshotOp::SnapRestore) => {
            crate::snapshot::restore(hhdm, dom, buf_gpa, buf_cap)
        }
        Some(hv_abi::SnapshotOp::SnapDirtyArm) => crate::snapshot::dirty_arm(hhdm, id),
        Some(hv_abi::SnapshotOp::SnapDirtySync) => {
            crate::snapshot::dirty_sync(hhdm, dom, id, buf_gpa, dirty_status_gpa)
        }
        None => Err(Errno::Inval),
    };

    let res = result;
    // For the "small" ops (Quiesce/Resume/DirtyArm) `rdx` is an optional `SnapshotStatus` staging
    // GPA; for Capture/Restore `rdx` is the snapshot image buffer GPA (and `r10` its capacity);
    // `SnapDirtySync` writes the dirty bitmap to `rdx` and its own `SnapshotStatus` to `r10`, so a
    // generic status write here would clobber those buffers — skip it.
    let small_op = matches!(
        snap_op,
        Some(hv_abi::SnapshotOp::SnapQuiesce)
            | Some(hv_abi::SnapshotOp::SnapResume)
            | Some(hv_abi::SnapshotOp::SnapDirtyArm)
    );
    if small_op && status_gpa != 0 {
        let result_code = match &res {
            Ok(v) => *v as i64,
            Err(e) => *e as i64,
        };
        let status = hv_abi::SnapshotStatus {
            result: result_code.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            op: op as u32,
            dom_id: id,
            _pad: 0,
            total_bytes: 0,
            vcpu_count: 0,
            dirty_pages: 0,
            _pad2: [0u8; 8],
        };
        // SAFETY: `SnapshotStatus` is `#[repr(C)]` plain data with no uninitialized padding.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&status as *const hv_abi::SnapshotStatus).cast::<u8>(),
                core::mem::size_of::<hv_abi::SnapshotStatus>(),
            )
        };
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, status_gpa, bytes)
            .map_err(|_| Errno::Fault)?;
    }
    res
}

/// Read a raw 32-byte `hvpkg` name field from the caller's address space.
fn read_pkg_name(hhdm: u64, dom: &Domain, gpa: u64) -> Result<[u8; hv_abi::PKG_NAME_MAX], Errno> {
    let mut name = [0u8; hv_abi::PKG_NAME_MAX];
    gmem::copy_from_guest(&dom.extents, &HhdmMem { hhdm }, gpa, &mut name)
        .map_err(|_| Errno::Fault)?;
    Ok(name)
}

/// `Hc::DomPkgOp` (card 39.0): privileged `hvpkg` package registry.
///
/// - `rdi` = `PkgOp` (`Register`/`Query`/`Verify`/`Audit`/`Remove`)
/// - `rsi` = owner domain id (`0` = the caller)
/// - `rdx` = GPA of an `HVPKG01` `PkgHeader` (Register/Verify) or of a 32-byte name (Query/Remove)
/// - `r10` = payload GPA (Register/Verify)
/// - `r8`  = payload capacity (Register/Verify) or the `PkgInfo`/`PkgAudit` output GPA (Query/Audit)
/// - `r9`  = trust zone of the owner domain (low byte; owner zone must be in the manifest mask)
///
/// Results: `Register`/`Verify`/`Remove` -> `0`, `Query` -> bytes written,
/// `Audit` -> live entry count. Every call emits a `TRACE_PKG` flight-recorder event.
fn dom_pkg_op(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    let owner = if dom.vcpu.regs.rsi == 0 {
        dom.id
    } else {
        domid_arg(dom.vcpu.regs.rsi)?
    };
    let arg_gpa = dom.vcpu.regs.rdx;
    let payload_gpa = dom.vcpu.regs.r10;
    let out_or_cap = dom.vcpu.regs.r8;
    let zone = (dom.vcpu.regs.r9 & 0xff) as u8;

    let res = (|| -> HvResult {
        match hv_abi::PkgOp::from_u64(op) {
            Some(hv_abi::PkgOp::Register) | Some(hv_abi::PkgOp::Verify) => {
                let header: hv_abi::PkgHeader = read_struct(hhdm, dom, arg_gpa)?;
                let len = header.payload_len as usize;
                if len > hv_abi::PKG_PAYLOAD_MAX || len as u64 > out_or_cap {
                    return Err(Errno::Inval);
                }
                let mut payload = alloc::vec![0u8; len];
                if len != 0 {
                    gmem::copy_from_guest(
                        &dom.extents,
                        &HhdmMem { hhdm },
                        payload_gpa,
                        &mut payload,
                    )
                    .map_err(|_| Errno::Fault)?;
                }
                if op == hv_abi::PKG_REGISTER {
                    crate::pkg::register(owner, zone, &header, &payload)
                } else {
                    crate::pkg::verify(owner, &header, &payload)
                }
            }
            Some(hv_abi::PkgOp::Query) => {
                let name = read_pkg_name(hhdm, dom, arg_gpa)?;
                let info = crate::pkg::query(owner, &name)?;
                if out_or_cap == 0 {
                    return Err(Errno::Inval);
                }
                // SAFETY: `PkgInfo` is `#[repr(C)]` plain data with no uninitialized padding.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&info as *const hv_abi::PkgInfo).cast::<u8>(),
                        core::mem::size_of::<hv_abi::PkgInfo>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, out_or_cap, bytes)
                    .map_err(|_| Errno::Fault)?;
                Ok(core::mem::size_of::<hv_abi::PkgInfo>() as u64)
            }
            Some(hv_abi::PkgOp::Audit) => {
                let st = crate::pkg::audit();
                if out_or_cap == 0 {
                    return Err(Errno::Inval);
                }
                // SAFETY: `PkgAudit` is `#[repr(C)]` plain data with no uninitialized padding.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&st as *const hv_abi::PkgAudit).cast::<u8>(),
                        core::mem::size_of::<hv_abi::PkgAudit>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, out_or_cap, bytes)
                    .map_err(|_| Errno::Fault)?;
                Ok(st.registered as u64)
            }
            Some(hv_abi::PkgOp::Remove) => {
                let name = read_pkg_name(hhdm, dom, arg_gpa)?;
                crate::pkg::remove(owner, &name)
            }
            None => Err(Errno::Inval),
        }
    })();
    crate::trace::record_pkg(
        dom.id as u16,
        dom.active_vcpu as u8,
        op as u16,
        owner,
        hv_abi::encode(res) as u32,
    );
    res
}

/// `Hc::DomTemplateOp` (card 41.0): TemplateVM & copy-on-write overlay slice registry.
///
/// - `rdi` = `TemplateOp` (`Bind`/`Query`/`ResetCow`/`Unbind`/`Stats`)
/// - `rsi` = target domain id (`0` = the caller)
/// - `rdx` = GPA of a `TemplateInfo` (`Bind` input, `Query` output)
/// - `r9`  = trust zone of the target domain (low byte; a `TrustZone` *value*, not a bit)
///
/// Allowed for `dom0` and for domains holding `CAP_DOM_MANAGE` (`-EPERM` otherwise, audited).
/// Results: `Bind`/`Unbind` -> `0`, `Query` -> bytes written, `ResetCow` -> the new
/// `cow_generations`, `Stats` -> the active binding count. Every call emits a `TRACE_TEMPLATE`
/// event, and `DomDestroy` drops the target's binding via `template::cleanup_domain`.
fn dom_template_op(hhdm: u64, dom: &mut Domain) -> HvResult {
    if !dom.privileged && dom.caps & hv_abi::CAP_DOM_MANAGE == 0 {
        audit_deny(dom.id, Hc::DomTemplateOp as u32, hv_abi::CAP_DOM_MANAGE);
        return Err(Errno::Perm);
    }
    let op = dom.vcpu.regs.rdi;
    let target = if dom.vcpu.regs.rsi == 0 {
        dom.id
    } else {
        domid_arg(dom.vcpu.regs.rsi)?
    };
    let info_gpa = dom.vcpu.regs.rdx;
    let zone = (dom.vcpu.regs.r9 & 0xff) as u8;

    let res = (|| -> HvResult {
        match hv_abi::TemplateOp::from_u64(op) {
            Some(hv_abi::TemplateOp::Bind) => {
                let info: hv_abi::TemplateInfo = read_struct(hhdm, dom, info_gpa)?;
                if !TABLE.lock().doms.iter().any(|d| d.id == target) {
                    return Err(Errno::NoEnt);
                }
                crate::template::bind(target, zone, &info)
            }
            Some(hv_abi::TemplateOp::Query) => {
                let info = crate::template::query(target)?;
                if info_gpa == 0 {
                    return Err(Errno::Inval);
                }
                // SAFETY: `TemplateInfo` is `#[repr(C)]` plain data with no uninitialized padding.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&info as *const hv_abi::TemplateInfo).cast::<u8>(),
                        core::mem::size_of::<hv_abi::TemplateInfo>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, info_gpa, bytes)
                    .map_err(|_| Errno::Fault)?;
                Ok(core::mem::size_of::<hv_abi::TemplateInfo>() as u64)
            }
            Some(hv_abi::TemplateOp::ResetCow) => crate::template::reset_cow(target),
            Some(hv_abi::TemplateOp::Unbind) => crate::template::unbind(target),
            Some(hv_abi::TemplateOp::Stats) => Ok(crate::template::stats()),
            None => Err(Errno::Inval),
        }
    })();
    crate::trace::record_template(
        dom.id as u16,
        dom.active_vcpu as u8,
        op as u16,
        target,
        hv_abi::encode(res) as u32,
    );
    res
}

/// `Hc::DomUsbOp` (card 44.1): hypervisor USB device registry + attachment policy.
///
/// Allowed for `dom0` (`UsbAttach`/`UsbDetach`/`UsbQuery`/`UsbList`/`UsbStats`/`UsbReset`) and
/// for an unprivileged `sys-usb` compartment during `UsbRegister`. The target device is named
/// by its packed `(bus << 8) | dev` id in `rsi`; the trust zone for `UsbAttach` is `r10` low
/// byte with an optional `[DISP]` override in `r10` bit 8.
fn dom_usb_op(hhdm: u64, dom: &mut Domain) -> HvResult {
    let op = dom.vcpu.regs.rdi;
    // Only `dom0` may broker attachments; an unprivileged `sys-usb` compartment is permitted to
    // register the devices it enumerates (`UsbRegister`) and nothing else.
    if !dom.privileged && op != hv_abi::USB_REGISTER {
        audit_deny(dom.id, Hc::DomUsbOp as u32, 0);
        return Err(Errno::Perm);
    }
    let id = dom.vcpu.regs.rsi;
    let (bus, dev) = (((id >> 8) & 0xFF) as u8, (id & 0xFF) as u8);
    let arg = dom.vcpu.regs.rdx;
    let zone_arg = dom.vcpu.regs.r10;
    let res = (|| -> HvResult {
        match hv_abi::UsbOp::from_u64(op) {
            Some(hv_abi::UsbOp::UsbRegister) => {
                let req: hv_abi::UsbDeviceReq = read_struct(hhdm, dom, arg)?;
                crate::usb::register(&req)
            }
            Some(hv_abi::UsbOp::UsbAttach) => {
                let zone = (zone_arg & 0xFF) as u8;
                let override_disp = ((zone_arg >> 8) & 1) != 0;
                let target = u32::try_from(arg).map_err(|_| Errno::Inval)?;
                crate::usb::attach(bus, dev, target, zone, override_disp)
            }
            Some(hv_abi::UsbOp::UsbQuery) => {
                let d = crate::usb::query(bus, dev)?;
                // SAFETY: `UsbDevice` is `#[repr(C)]` plain data with no padding holes.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&d as *const hv_abi::UsbDevice).cast::<u8>(),
                        core::mem::size_of::<hv_abi::UsbDevice>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                    .map_err(|_| Errno::Fault)?;
                Ok(core::mem::size_of::<hv_abi::UsbDevice>() as u64)
            }
            Some(hv_abi::UsbOp::UsbList) => {
                let max = usize::try_from(zone_arg).map_err(|_| Errno::Inval)?;
                let max = max.min(hv_abi::USB_MAX_DEVICES);
                let mut entries = [hv_abi::UsbDevice::default(); hv_abi::USB_MAX_DEVICES];
                let n = crate::usb::list(max, &mut entries);
                for (i, e) in entries[..n].iter().enumerate() {
                    // SAFETY: `UsbDevice` is `#[repr(C)]` plain data with no padding holes.
                    let bytes = unsafe {
                        core::slice::from_raw_parts(
                            (e as *const hv_abi::UsbDevice).cast::<u8>(),
                            core::mem::size_of::<hv_abi::UsbDevice>(),
                        )
                    };
                    let at = arg + (i * core::mem::size_of::<hv_abi::UsbDevice>()) as u64;
                    gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, at, bytes)
                        .map_err(|_| Errno::Fault)?;
                }
                Ok(n as u64)
            }
            Some(hv_abi::UsbOp::UsbDetach) => crate::usb::detach(bus, dev),
            Some(hv_abi::UsbOp::UsbStats) => {
                let st = crate::usb::stats();
                // SAFETY: `UsbStats` is `#[repr(C)]` plain data with no padding holes.
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        (&st as *const hv_abi::UsbStats).cast::<u8>(),
                        core::mem::size_of::<hv_abi::UsbStats>(),
                    )
                };
                gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, arg, bytes)
                    .map_err(|_| Errno::Fault)?;
                Ok(0)
            }
            Some(hv_abi::UsbOp::UsbReset) => {
                crate::usb::reset();
                Ok(0)
            }
            None => Err(Errno::Inval),
        }
    })();
    res
}

fn dom_info(d: &Domain) -> hv_abi::DomInfo {
    let mut name = [0u8; 16];
    let n = d.name.len().min(15);
    name[..n].copy_from_slice(&d.name.as_bytes()[..n]);
    hv_abi::DomInfo {
        id: d.id,
        state: d.state as u32,
        flags: d.privileged as u32,
        nr_vcpus: d.nr_vcpus,
        mem_pages: d.mem_pages(),
        cpu_time_ns: 0,
        name,
    }
}

/// `DomList`: rdi = GPA of a `DomInfo` array, rsi = capacity. Returns entries written
/// (live domains in id order, the caller included).
fn dom_list(hhdm: u64, dom: &mut Domain) -> HvResult {
    let (gpa, cap) = (dom.vcpu.regs.rdi, dom.vcpu.regs.rsi);
    let mut infos = alloc::vec::Vec::new();
    infos.push(dom_info(dom));
    infos.extend(TABLE.lock().doms.iter().map(dom_info));
    infos.sort_by_key(|i| i.id);
    let n = infos.len().min(cap.min(MAX_LIVE_DOMAINS as u64) as usize);
    for (i, info) in infos[..n].iter().enumerate() {
        // SAFETY: `DomInfo` is `repr(C)` plain data without padding (4*4 + 2*8 + 16 = 48 bytes).
        let bytes = unsafe {
            core::slice::from_raw_parts(
                info as *const hv_abi::DomInfo as *const u8,
                size_of::<hv_abi::DomInfo>(),
            )
        };
        let at = gpa + (i * size_of::<hv_abi::DomInfo>()) as u64;
        gmem::copy_to_guest(&dom.extents, &mut HhdmMem { hhdm }, at, bytes)
            .map_err(|_| Errno::Fault)?;
    }
    Ok(n as u64)
}
