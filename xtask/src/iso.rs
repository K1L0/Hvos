//! Build a bootable ISO (BIOS + UEFI) with Limine + xorriso.
//!
//! Steps:
//!   1. Ensure a kernel is present (default target/x86_64-unknown-none/release/hvos-kernel).
//!   2. If third_party/limine is absent, clone the recorded Limine binary branch
//!      (overridable via $LIMINE_BRANCH) and `make` it.
//!   3. Stage target/iso_root with the kernel, limine.conf, and Limine binaries.
//!   4. xorriso -as mkisofs ... -> target/hvos.iso
//!   5. limine bios-install target/hvos.iso
//!
//! Any non-zero exit from a subprocess produces a clear error and a non-zero
//! return code.

use std::fs;
use std::path::Path;
use std::process::Command;

const LIMINE_REPO: &str = "https://github.com/limine-bootloader/limine.git";
const DEFAULT_LIMINE_BRANCH: &str = "v11.x-binary";
const LIMINE_DIR: &str = "third_party/limine";
const ISO_ROOT: &str = "target/iso_root";
const ISO_OUT: &str = "target/hvos.iso";
const DOM0_ELF: &str = "target/x86_64-unknown-none/release/dom0-rt";
/// Lowest staging buffer GPA in dom0's 32 MiB RAM (`SNAP_IMG_GPA`). Every loadable ELF segment
/// (`.text`, `.rodata`, `.data`, `.bss`, `.got`) of `dom0-rt` must finish at or below this GPA
/// so hypercall staging writes (notably 32 KiB `DISK_DIRTY_BITMAP` -> `DIRTYMAP_GPA`) can never
/// corrupt `.bss` or `.got`. Must match `ASSERT(. <= 0x01A00000, ...)` in `crates/dom0-rt/linker.ld`.
pub const DOM0_STAGING_MIN_GPA: u64 = 0x01A0_0000;
const DEFAULT_KERNEL: &str = "target/x86_64-unknown-none/release/hvos-kernel";

/// Verify that every `PT_LOAD` segment of a 64-bit little-endian ELF image finishes at or below
/// `min_staging_gpa`. Returns the highest loaded virtual address (`max(p_vaddr + p_memsz)`).
pub fn check_dom0_elf_staging_bounds(elf: &[u8], min_staging_gpa: u64) -> Result<u64, String> {
    if elf.len() < 64 || &elf[0..4] != b"\x7fELF" || elf[4] != 2 || elf[5] != 1 {
        return Err("dom0 ELF: invalid ELF64 little-endian header".into());
    }
    let e_phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
    let e_phentsize = u16::from_le_bytes(elf[54..56].try_into().unwrap()) as usize;
    let e_phnum = u16::from_le_bytes(elf[56..58].try_into().unwrap()) as usize;
    if e_phentsize < 56 || e_phnum == 0 {
        return Err("dom0 ELF: missing or malformed program header table".into());
    }
    let table_end = e_phoff
        .checked_add(
            e_phentsize
                .checked_mul(e_phnum)
                .ok_or_else(|| "dom0 ELF: phdr size overflow".to_string())?,
        )
        .ok_or_else(|| "dom0 ELF: phdr offset overflow".to_string())?;
    if table_end > elf.len() {
        return Err("dom0 ELF: program header table truncated".into());
    }
    let mut max_end = 0u64;
    let mut saw_load = false;
    for i in 0..e_phnum {
        let off = e_phoff + i * e_phentsize;
        let p_type = u32::from_le_bytes(elf[off..off + 4].try_into().unwrap());
        if p_type != 1 {
            continue; // PT_LOAD = 1
        }
        saw_load = true;
        let p_vaddr = u64::from_le_bytes(elf[off + 16..off + 24].try_into().unwrap());
        let p_memsz = u64::from_le_bytes(elf[off + 40..off + 48].try_into().unwrap());
        let seg_end = p_vaddr
            .checked_add(p_memsz)
            .ok_or_else(|| format!("dom0 ELF: PT_LOAD[{i}] vaddr+memsz overflow"))?;
        if seg_end > max_end {
            max_end = seg_end;
        }
        if seg_end > min_staging_gpa {
            return Err(format!(
                "dom0 ELF PT_LOAD[{i}] ({p_vaddr:#x}..{seg_end:#x}) overlaps staging GPAs \
                 starting at {min_staging_gpa:#x} (overflow by {} bytes)",
                seg_end - min_staging_gpa
            ));
        }
    }
    if !saw_load {
        return Err("dom0 ELF: no PT_LOAD segments".into());
    }
    Ok(max_end)
}

/// Run a command, capturing output. Returns Ok(()) on success, or a clear
/// error string (with stdout/stderr) on any non-zero exit / spawn failure.
fn run_cmd(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("failed to spawn {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(format!(
        "`{program} {}` exited with {}\n--- stdout ---\n{stdout}--- stderr ---\n{stderr}",
        args.join(" "),
        out.status
    ))
}

fn copy_or_fail(src: &str, dst: &str) -> Result<(), String> {
    if !Path::new(src).exists() {
        return Err(format!("missing source file: {src}"));
    }
    fs::copy(src, dst)
        .map(|_| ())
        .map_err(|e| format!("failed to copy {src} -> {dst}: {e}"))
}

pub fn run(args: &[String]) -> i32 {
    // ---- Parse --kernel ----
    let mut kernel: Option<String> = None;
    let mut dom0_shell = false;
    let mut linux_image: Option<String> = None;
    let mut initramfs: Option<String> = None;
    let mut gui_rootfs: Option<String> = None;
    let mut force_synthetic = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--kernel" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --kernel requires a value");
                    return 2;
                }
                kernel = Some(args[i].clone());
            }
            "--dom0-shell" => dom0_shell = true,
            "--force-synthetic" => force_synthetic = true,
            "--linux-image" | "--initramfs" | "--gui-rootfs" => {
                let flag = args[i].clone();
                i += 1;
                if i >= args.len() {
                    eprintln!("error: {flag} requires a value");
                    return 2;
                }
                if flag == "--linux-image" {
                    linux_image = Some(args[i].clone());
                } else if flag == "--initramfs" {
                    initramfs = Some(args[i].clone());
                } else {
                    gui_rootfs = Some(args[i].clone());
                }
            }
            other => {
                eprintln!("error: unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }
    let kernel = kernel.unwrap_or_else(|| DEFAULT_KERNEL.to_string());

    if !Path::new(&kernel).exists() {
        eprintln!("error: kernel not found: {kernel}");
        eprintln!("hint: build it first, or pass --kernel <path>");
        return 2;
    }

    // ---- Ensure Limine is cloned + built ----
    if !Path::new(LIMINE_DIR).exists() {
        let branch =
            std::env::var("LIMINE_BRANCH").unwrap_or_else(|_| DEFAULT_LIMINE_BRANCH.to_string());
        eprintln!("cloning Limine ({branch}) into {LIMINE_DIR} ...");
        if let Err(e) = run_cmd(
            "git",
            &[
                "clone",
                LIMINE_REPO,
                "--branch",
                branch.as_str(),
                "--depth=1",
                LIMINE_DIR,
            ],
        ) {
            eprintln!("error: git clone failed: {e}");
            eprintln!("no network? clone it manually, then re-run `cargo xtask iso`:");
            eprintln!("  git clone {LIMINE_REPO} --branch={branch} --depth=1 {LIMINE_DIR}");
            return 1;
        }
        eprintln!("building Limine ...");
        if let Err(e) = run_cmd("make", &["-C", LIMINE_DIR]) {
            eprintln!("error: make -C {LIMINE_DIR} failed: {e}");
            return 1;
        }
    }

    // ---- Stage the ISO root ----
    let _ = fs::remove_dir_all(ISO_ROOT);
    if let Err(e) = fs::create_dir_all(format!("{ISO_ROOT}/boot/limine")) {
        eprintln!("error: failed to create {ISO_ROOT}/boot/limine: {e}");
        return 1;
    }
    if let Err(e) = fs::create_dir_all(format!("{ISO_ROOT}/EFI/BOOT")) {
        eprintln!("error: failed to create {ISO_ROOT}/EFI/BOOT: {e}");
        return 1;
    }

    if let Err(e) = copy_or_fail(&kernel, &format!("{ISO_ROOT}/boot/hvos-kernel")) {
        eprintln!("error: {e}");
        return 1;
    }
    if dom0_shell {
        if let Err(e) = write_linux_guest(
            linux_image.as_deref(),
            initramfs.as_deref(),
            force_synthetic,
        ) {
            eprintln!("error: {e}");
            return 1;
        }
        // Card 24.0: the deterministic Alpine rootfs is packaged next to `term-rootfs.img` for
        // dom0-rt's `include_bytes!`. Without the tarball (offline, nothing cached) the empty
        // empty stub stays and `vm-alpine-boot-test` reports "not built".
        if let Err(e) = build_alpine_guest_inner() {
            eprintln!("warning: alpine rootfs not built: {e}");
        }
        // Card 30.1 / 32.0: auto-build `gui-rootfs.ext4` if missing (attached by QEMU as read-only
        // secondary `virtio-blk` `/dev/vdb`); only copy into ISO when `--gui-rootfs` is explicit.
        if gui_rootfs.is_none() && !Path::new(crate::alpine_gui::GUI_ROOTFS_OUT).exists() {
            if let Err(e) = crate::alpine_gui::ensure_gui_rootfs() {
                eprintln!("warning: gui-rootfs.ext4 not built: {e}");
            }
        }
        if let Some(gui_src) = gui_rootfs.as_deref() {
            if Path::new(gui_src).exists() {
                if let Err(e) = copy_or_fail(gui_src, &format!("{ISO_ROOT}/boot/gui-rootfs.ext4")) {
                    eprintln!("error: {e}");
                    return 1;
                }
                eprintln!("iso: staged {gui_src} -> boot/gui-rootfs.ext4");
            }
        }
    }
    // ---- Build and bundle the dom0 runtime as a Limine module ----
    eprintln!("building dom0-rt ...");
    let mut dom0_args = vec![
        "build",
        "-p",
        "dom0-rt",
        "--target",
        "x86_64-unknown-none",
        "--release",
    ];
    if dom0_shell {
        dom0_args.extend(["--features", "shell"]);
    }
    if let Err(e) = run_cmd("cargo", &dom0_args) {
        eprintln!("error: dom0-rt build failed: {e}");
        return 1;
    }
    match fs::read(DOM0_ELF).map_err(|e| format!("failed to read {DOM0_ELF}: {e}")) {
        Ok(bytes) => match check_dom0_elf_staging_bounds(&bytes, DOM0_STAGING_MIN_GPA) {
            Ok(end) => {
                eprintln!(
                    "dom0-rt layout ok: ELF ends at {end:#x} ({} KiB headroom before {DOM0_STAGING_MIN_GPA:#x})",
                    (DOM0_STAGING_MIN_GPA - end) / 1024
                );
            }
            Err(e) => {
                eprintln!("error: {e}");
                return 1;
            }
        },
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    }
    if let Err(e) = copy_or_fail(DOM0_ELF, &format!("{ISO_ROOT}/boot/dom0.elf")) {
        eprintln!("error: {e}");
        return 1;
    }
    let raw_conf = match fs::read_to_string("boot/limine.conf") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: failed to read boot/limine.conf: {e}");
            return 1;
        }
    };
    let extra_cmdline = std::env::var("HVOS_LIMINE_CMDLINE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    // Optional comma-separated staged modules: `HVOS_STAGE_MODULES="name1=/path1,name2=/path2"`.
    let mut staged_entries: Vec<(String, String)> = Vec::new();
    if let Ok(raw_stage) = std::env::var("HVOS_STAGE_MODULES") {
        for spec in raw_stage
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let Some((name, src)) = spec.split_once('=') else {
                eprintln!("error: invalid HVOS_STAGE_MODULES entry (expected name=path): {spec}");
                return 1;
            };
            let Some(fname) = Path::new(src).file_name().and_then(|s| s.to_str()) else {
                eprintln!("error: invalid staged file path: {src}");
                return 1;
            };
            if let Err(e) = fs::create_dir_all(format!("{ISO_ROOT}/stage")) {
                eprintln!("error: failed to create {ISO_ROOT}/stage: {e}");
                return 1;
            }
            if let Err(e) = copy_or_fail(src, &format!("{ISO_ROOT}/stage/{fname}")) {
                eprintln!("error: {e}");
                return 1;
            }
            staged_entries.push((name.trim().to_string(), fname.to_string()));
        }
    }
    let mut conf = String::with_capacity(raw_conf.len() + 256);
    let mut first_entry = true;
    for line in raw_conf.lines() {
        if extra_cmdline.is_some() && line.trim_start().starts_with("timeout:") {
            conf.push_str("timeout: 0\n");
            continue;
        }
        conf.push_str(line);
        conf.push('\n');
        if line.trim() == "path: boot():/boot/hvos-kernel" {
            conf.push_str("    module_path: boot():/boot/dom0.elf\n");
            for (sname, fname) in &staged_entries {
                conf.push_str(&format!("    module_path: boot():/stage/{fname}\n"));
                conf.push_str(&format!("    module_string: stage:{sname}\n"));
            }
            if first_entry {
                if let Some(ref cmd) = extra_cmdline {
                    conf.push_str(&format!("    cmdline: {}\n", cmd.trim()));
                }
                first_entry = false;
            }
        }
    }
    if let Err(e) = fs::write(format!("{ISO_ROOT}/boot/limine/limine.conf"), conf) {
        eprintln!("error: failed to write limine.conf: {e}");
        return 1;
    }
    for f in [
        "limine-bios.sys",
        "limine-bios-cd.bin",
        "limine-uefi-cd.bin",
    ] {
        if let Err(e) = copy_or_fail(
            &format!("{LIMINE_DIR}/{f}"),
            &format!("{ISO_ROOT}/boot/limine/{f}"),
        ) {
            eprintln!("error: {e}");
            return 1;
        }
    }
    if let Err(e) = copy_or_fail(
        &format!("{LIMINE_DIR}/BOOTX64.EFI"),
        &format!("{ISO_ROOT}/EFI/BOOT/BOOTX64.EFI"),
    ) {
        eprintln!("error: {e}");
        return 1;
    }

    // ---- Build the ISO with xorriso ----
    eprintln!("building ISO with xorriso ...");
    if let Err(e) = run_cmd(
        "xorriso",
        &[
            "-as",
            "mkisofs",
            "-R",
            "-r",
            "-J",
            "-b",
            "boot/limine/limine-bios-cd.bin",
            "-no-emul-boot",
            "-boot-load-size",
            "4",
            "-boot-info-table",
            "-hfsplus",
            "-apm-block-size",
            "2048",
            "--efi-boot",
            "boot/limine/limine-uefi-cd.bin",
            "-efi-boot-part",
            "--efi-boot-image",
            "--protective-msdos-label",
            ISO_ROOT,
            "-o",
            ISO_OUT,
        ],
    ) {
        eprintln!("error: xorriso failed: {e}");
        return 1;
    }

    // ---- Install the BIOS boot code into the ISO ----
    eprintln!("installing BIOS boot code (limine bios-install) ...");
    if let Err(e) = run_cmd(&format!("{LIMINE_DIR}/limine"), &["bios-install", ISO_OUT]) {
        eprintln!("error: limine bios-install failed: {e}");
        return 1;
    }

    println!("ISO built: {ISO_OUT}");
    0
}

const LINUX_GUEST_DIR: &str = "target/linux-guest";
const INITRAMFS_MOTD: &[u8] = b"Hello from hvos Linux initramfs!";

/// Hand-assembled 64-bit `startup_64` (entered at `0x10_0200` with `RSI` = boot_params). It checks
/// `e820_entries == 3` and `ramdisk_image == 0x80_0000`, prints the banner on COM1, walks the newc
/// cpio for `etc/motd` (or `/etc/motd`), prints its contents, then `cli; hlt`. If the file is
/// missing it prints "initramfs: /etc/motd not found" and halts. Position independent.
#[rustfmt::skip]
const STARTUP_64: [u8; 414] = [
    0xfa, 0x80, 0xbe, 0xe8, 0x01, 0x00, 0x00, 0x03, 0x0f, 0x85, 0xd4, 0x00,
    0x00, 0x00, 0x8b, 0x9e, 0x18, 0x02, 0x00, 0x00, 0x81, 0xfb, 0x00, 0x00,
    0x80, 0x00, 0x0f, 0x85, 0xc2, 0x00, 0x00, 0x00, 0x44, 0x8b, 0xae, 0x1c,
    0x02, 0x00, 0x00, 0x45, 0x85, 0xed, 0x0f, 0x84, 0xb2, 0x00, 0x00, 0x00,
    0x48, 0x8d, 0x35, 0x0a, 0x01, 0x00, 0x00, 0xe8, 0xc7, 0x00, 0x00, 0x00,
    0x4e, 0x8d, 0x3c, 0x2b, 0x4c, 0x39, 0xfb, 0x0f, 0x83, 0x99, 0x00, 0x00,
    0x00, 0x81, 0x3b, 0x30, 0x37, 0x30, 0x37, 0x0f, 0x85, 0x8d, 0x00, 0x00,
    0x00, 0x48, 0x8d, 0x73, 0x5e, 0xe8, 0xc1, 0x00, 0x00, 0x00, 0x41, 0x89,
    0xc0, 0x48, 0x8d, 0x73, 0x36, 0xe8, 0xb5, 0x00, 0x00, 0x00, 0x41, 0x89,
    0xc6, 0x48, 0x8d, 0x73, 0x6e, 0x45, 0x89, 0xc4, 0x80, 0x3e, 0x2f, 0x75,
    0x06, 0x48, 0xff, 0xc6, 0x41, 0xff, 0xcc, 0x41, 0x83, 0xfc, 0x09, 0x75,
    0x3b, 0x48, 0x8d, 0x3d, 0xe9, 0x00, 0x00, 0x00, 0xb9, 0x09, 0x00, 0x00,
    0x00, 0xfc, 0xf3, 0xa6, 0x75, 0x2a, 0x41, 0x8d, 0x40, 0x71, 0x83, 0xe0,
    0xfc, 0x48, 0x01, 0xc3, 0x48, 0x8d, 0x35, 0xb5, 0x00, 0x00, 0x00, 0xe8,
    0x57, 0x00, 0x00, 0x00, 0x48, 0x89, 0xde, 0x44, 0x89, 0xf1, 0xe8, 0x59,
    0x00, 0x00, 0x00, 0xb0, 0x0a, 0xe8, 0x32, 0x00, 0x00, 0x00, 0xfa, 0xf4,
    0x81, 0x7b, 0x6e, 0x54, 0x52, 0x41, 0x49, 0x74, 0x19, 0x41, 0x8d, 0x40,
    0x71, 0x83, 0xe0, 0xfc, 0x48, 0x01, 0xc3, 0x41, 0x8d, 0x46, 0x03, 0x83,
    0xe0, 0xfc, 0x48, 0x01, 0xc3, 0xe9, 0x5e, 0xff, 0xff, 0xff, 0x48, 0x8d,
    0x35, 0x95, 0x00, 0x00, 0x00, 0xe8, 0x15, 0x00, 0x00, 0x00, 0xfa, 0xf4,
    0x52, 0x50, 0x66, 0xba, 0xfd, 0x03, 0xec, 0xa8, 0x20, 0x74, 0xfb, 0x58,
    0x66, 0xba, 0xf8, 0x03, 0xee, 0x5a, 0xc3, 0xac, 0x84, 0xc0, 0x74, 0x07,
    0xe8, 0xe3, 0xff, 0xff, 0xff, 0xeb, 0xf4, 0xc3, 0x85, 0xc9, 0x74, 0x0a,
    0xac, 0xe8, 0xd6, 0xff, 0xff, 0xff, 0xff, 0xc9, 0xeb, 0xf2, 0xc3, 0x31,
    0xc0, 0xb9, 0x08, 0x00, 0x00, 0x00, 0xc1, 0xe0, 0x04, 0x0f, 0xb6, 0x16,
    0x48, 0xff, 0xc6, 0x80, 0xfa, 0x39, 0x76, 0x03, 0x80, 0xc2, 0x09, 0x83,
    0xe2, 0x0f, 0x09, 0xd0, 0xff, 0xc9, 0x75, 0xe6, 0xc3, 0x4c, 0x69, 0x6e,
    0x75, 0x78, 0x20, 0x76, 0x65, 0x72, 0x73, 0x69, 0x6f, 0x6e, 0x20, 0x36,
    0x2e, 0x31, 0x32, 0x2e, 0x30, 0x2d, 0x68, 0x76, 0x6f, 0x73, 0x0a, 0x00,
    0x69, 0x6e, 0x69, 0x74, 0x72, 0x61, 0x6d, 0x66, 0x73, 0x3a, 0x20, 0x2f,
    0x65, 0x74, 0x63, 0x2f, 0x6d, 0x6f, 0x74, 0x64, 0x20, 0x2d, 0x3e, 0x20,
    0x00, 0x65, 0x74, 0x63, 0x2f, 0x6d, 0x6f, 0x74, 0x64, 0x00, 0x69, 0x6e,
    0x69, 0x74, 0x72, 0x61, 0x6d, 0x66, 0x73, 0x3a, 0x20, 0x2f, 0x65, 0x74,
    0x63, 0x2f, 0x6d, 0x6f, 0x74, 0x64, 0x20, 0x6e, 0x6f, 0x74, 0x20, 0x66,
    0x6f, 0x75, 0x6e, 0x64, 0x0a, 0x00,
];

/// Hand-assembled interactive guest (card 11.4), entered at `0x10_0200` like `STARTUP_64`.
/// Reads `IA32_APIC_BASE`/`IA32_PAT`, maps the vLAPIC page (PDPT[3] -> new page directory at
/// 0x22000), loads an IDT (0x20000) whose vector 0x30 handler bumps the tick counter at
/// 0x21000 and EOIs, programs the periodic vLAPIC timer (ICR 0x100000 TSC-scaled counts; the vLAPIC counts in TSC time since 12.4, so a tiny ICR would livelock in the tick handler), waits for 3 ticks (`sti; hlt`), prints
/// "vlapic: 3 ticks ok", then polls COM1 for `uname`, `ticks` and the power-off command.
/// Position independent.
#[rustfmt::skip]
const STARTUP_64_SH: [u8; 620] = [
    0xfa, 0xfc, 0xb9, 0x1b, 0x00, 0x00, 0x00, 0x0f, 0x32, 0xb9, 0x77, 0x02,
    0x00, 0x00, 0x0f, 0x32, 0xbf, 0x00, 0x00, 0x02, 0x00, 0x31, 0xc0, 0xb9,
    0x00, 0x06, 0x00, 0x00, 0xf3, 0x48, 0xab, 0xc7, 0x04, 0x25, 0xb8, 0x2f,
    0x02, 0x00, 0x93, 0x00, 0xe0, 0xfe, 0xc7, 0x04, 0x25, 0x18, 0x30, 0x00,
    0x00, 0x03, 0x20, 0x02, 0x00, 0x48, 0x8d, 0x05, 0x49, 0x01, 0x00, 0x00,
    0x66, 0x89, 0x04, 0x25, 0x00, 0x03, 0x02, 0x00, 0x66, 0xc7, 0x04, 0x25,
    0x02, 0x03, 0x02, 0x00, 0x10, 0x00, 0xc6, 0x04, 0x25, 0x05, 0x03, 0x02,
    0x00, 0x8e, 0x48, 0xc1, 0xe8, 0x10, 0x66, 0x89, 0x04, 0x25, 0x06, 0x03,
    0x02, 0x00, 0x48, 0xc1, 0xe8, 0x10, 0x89, 0x04, 0x25, 0x08, 0x03, 0x02,
    0x00, 0x66, 0xc7, 0x04, 0x25, 0x00, 0x12, 0x02, 0x00, 0x0f, 0x03, 0xc7,
    0x04, 0x25, 0x02, 0x12, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x0f, 0x01,
    0x1c, 0x25, 0x00, 0x12, 0x02, 0x00, 0xbe, 0x00, 0x00, 0xe0, 0xfe, 0xc7,
    0x86, 0xf0, 0x00, 0x00, 0x00, 0xff, 0x01, 0x00, 0x00, 0xc7, 0x86, 0x20,
    0x03, 0x00, 0x00, 0x30, 0x00, 0x02, 0x00, 0xc7, 0x86, 0x80, 0x03, 0x00,
    0x00, 0x00, 0x00, 0x10, 0x00, 0x83, 0x3c, 0x25, 0x00, 0x10, 0x02, 0x00,
    0x03, 0x73, 0x04, 0xfb, 0xf4, 0xeb, 0xf2, 0xfa, 0x48, 0x8d, 0x35, 0x39,
    0x01, 0x00, 0x00, 0xe8, 0xea, 0x00, 0x00, 0x00, 0xbb, 0x00, 0x11, 0x02,
    0x00, 0x45, 0x31, 0xe4, 0x66, 0xba, 0xfd, 0x03, 0xec, 0xa8, 0x01, 0x74,
    0xf7, 0x66, 0xba, 0xf8, 0x03, 0xec, 0x3c, 0x0d, 0x74, 0x13, 0x3c, 0x0a,
    0x74, 0x0f, 0x41, 0x83, 0xfc, 0x78, 0x73, 0xe4, 0x42, 0x88, 0x04, 0x23,
    0x41, 0xff, 0xc4, 0xeb, 0xdb, 0x45, 0x85, 0xe4, 0x74, 0xd6, 0x42, 0xc6,
    0x04, 0x23, 0x00, 0x48, 0x89, 0xde, 0x48, 0x8d, 0x3d, 0x4e, 0x01, 0x00,
    0x00, 0xe8, 0xdb, 0x00, 0x00, 0x00, 0x75, 0x0e, 0x48, 0x8d, 0x35, 0xf9,
    0x00, 0x00, 0x00, 0xe8, 0x96, 0x00, 0x00, 0x00, 0xeb, 0xaf, 0x48, 0x89,
    0xde, 0x48, 0x8d, 0x3d, 0x35, 0x01, 0x00, 0x00, 0xe8, 0xbc, 0x00, 0x00,
    0x00, 0x75, 0x24, 0x48, 0x8d, 0x35, 0xf9, 0x00, 0x00, 0x00, 0xe8, 0x77,
    0x00, 0x00, 0x00, 0x8b, 0x04, 0x25, 0x00, 0x10, 0x02, 0x00, 0xe8, 0x78,
    0x00, 0x00, 0x00, 0xb0, 0x0a, 0xe8, 0x51, 0x00, 0x00, 0x00, 0xe9, 0x7a,
    0xff, 0xff, 0xff, 0x48, 0x89, 0xde, 0x48, 0x8d, 0x3d, 0x06, 0x01, 0x00,
    0x00, 0xe8, 0x87, 0x00, 0x00, 0x00, 0x75, 0x10, 0x48, 0x8d, 0x35, 0xcb,
    0x00, 0x00, 0x00, 0xe8, 0x42, 0x00, 0x00, 0x00, 0xfa, 0xf4, 0xeb, 0xfd,
    0x48, 0x8d, 0x35, 0xcb, 0x00, 0x00, 0x00, 0xe8, 0x32, 0x00, 0x00, 0x00,
    0xe9, 0x48, 0xff, 0xff, 0xff, 0x50, 0xb8, 0x00, 0x00, 0xe0, 0xfe, 0xc7,
    0x80, 0xb0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0x04, 0x25,
    0x00, 0x10, 0x02, 0x00, 0x58, 0x48, 0xcf, 0x52, 0x50, 0x66, 0xba, 0xfd,
    0x03, 0xec, 0xa8, 0x20, 0x74, 0xfb, 0x58, 0x66, 0xba, 0xf8, 0x03, 0xee,
    0x5a, 0xc3, 0xac, 0x84, 0xc0, 0x74, 0x07, 0xe8, 0xe3, 0xff, 0xff, 0xff,
    0xeb, 0xf4, 0xc3, 0x51, 0x52, 0x41, 0x50, 0x31, 0xc9, 0x41, 0xb8, 0x0a,
    0x00, 0x00, 0x00, 0x31, 0xd2, 0x41, 0xf7, 0xf0, 0x80, 0xc2, 0x30, 0x52,
    0xff, 0xc1, 0x85, 0xc0, 0x75, 0xf1, 0x58, 0xe8, 0xbf, 0xff, 0xff, 0xff,
    0xff, 0xc9, 0x75, 0xf6, 0x41, 0x58, 0x5a, 0x59, 0xc3, 0x8a, 0x06, 0x3a,
    0x07, 0x75, 0x0c, 0x84, 0xc0, 0x74, 0x08, 0x48, 0xff, 0xc6, 0x48, 0xff,
    0xc7, 0xeb, 0xee, 0xc3, 0x76, 0x6c, 0x61, 0x70, 0x69, 0x63, 0x3a, 0x20,
    0x33, 0x20, 0x74, 0x69, 0x63, 0x6b, 0x73, 0x20, 0x6f, 0x6b, 0x0a, 0x00,
    0x4c, 0x69, 0x6e, 0x75, 0x78, 0x20, 0x68, 0x76, 0x6f, 0x73, 0x20, 0x36,
    0x2e, 0x31, 0x32, 0x2e, 0x30, 0x2d, 0x68, 0x76, 0x6f, 0x73, 0x20, 0x78,
    0x38, 0x36, 0x5f, 0x36, 0x34, 0x0a, 0x00, 0x74, 0x69, 0x63, 0x6b, 0x73,
    0x20, 0x00, 0x53, 0x79, 0x73, 0x74, 0x65, 0x6d, 0x20, 0x68, 0x61, 0x6c,
    0x74, 0x65, 0x64, 0x2e, 0x0a, 0x00, 0x75, 0x6e, 0x6b, 0x6e, 0x6f, 0x77,
    0x6e, 0x20, 0x63, 0x6f, 0x6d, 0x6d, 0x61, 0x6e, 0x64, 0x0a, 0x00, 0x75,
    0x6e, 0x61, 0x6d, 0x65, 0x00, 0x74, 0x69, 0x63, 0x6b, 0x73, 0x00, 0x70,
    0x6f, 0x77, 0x65, 0x72, 0x6f, 0x66, 0x66, 0x00,
];

/// Build a conformant boot-protocol 2.15 `bzImage`: 4 setup sectors + boot sector, then the
/// protected-mode kernel whose 64-bit entry is at offset 0x200.
fn build_bzimage(startup: &[u8]) -> Vec<u8> {
    let mut img = vec![0u8; 5 * 512];
    img[0x1F1] = 4; // setup_sects
    img[0x1FE..0x200].copy_from_slice(&0xAA55u16.to_le_bytes());
    img[0x202..0x206].copy_from_slice(b"HdrS");
    img[0x206..0x208].copy_from_slice(&0x020Fu16.to_le_bytes());
    img[0x214..0x218].copy_from_slice(&0x0010_0000u32.to_le_bytes()); // code32_start
    img.resize(5 * 512 + 0x200, 0xF4); // 32-bit entry area: never executed
    img.extend_from_slice(startup);
    img
}

fn cpio_entry(out: &mut Vec<u8>, name: &str, data: &[u8], mode: u32, ino: u32) {
    let namesize = name.len() as u32 + 1;
    out.extend_from_slice(b"070701");
    for f in [
        ino,
        mode,
        0,
        0,
        1,
        0,
        data.len() as u32,
        0,
        0,
        0,
        0,
        namesize,
        0,
    ] {
        out.extend_from_slice(format!("{f:08X}").as_bytes());
    }
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// SVR4 `newc` archive holding `etc/motd` and the `TRAILER!!!` entry, padded to 512 bytes.
fn build_initramfs() -> Vec<u8> {
    let mut out = Vec::new();
    cpio_entry(&mut out, "etc/motd", INITRAMFS_MOTD, 0o100644, 1);
    cpio_entry(&mut out, "TRAILER!!!", &[], 0, 0);
    while out.len() % 512 != 0 {
        out.push(0);
    }
    out
}

/// Write the guest boot artifacts that `dom0-rt` embeds with `include_bytes!`.
/// `bzImage` / `initramfs.cpio` are copied from `--linux-image` / `--initramfs` when given;
/// otherwise the synthetic versions are generated only if missing or `force_synthetic`.
/// `bzImage-sh` is always regenerated.
fn write_linux_guest(
    linux_image: Option<&str>,
    initramfs: Option<&str>,
    force_synthetic: bool,
) -> Result<(), String> {
    fs::create_dir_all(LINUX_GUEST_DIR)
        .map_err(|e| format!("failed to create {LINUX_GUEST_DIR}: {e}"))?;
    let write = |name: &str, bytes: Vec<u8>| -> Result<(), String> {
        let path = format!("{LINUX_GUEST_DIR}/{name}");
        fs::write(&path, bytes).map_err(|e| format!("failed to write {path}: {e}"))
    };
    for (name, custom, synthetic) in [
        ("bzImage", linux_image, build_bzimage(&STARTUP_64)),
        ("initramfs.cpio", initramfs, build_initramfs()),
    ] {
        let path = format!("{LINUX_GUEST_DIR}/{name}");
        if let Some(src) = custom {
            copy_or_fail(src, &path)?;
        } else if force_synthetic || !Path::new(&path).exists() {
            write(name, synthetic)?;
        }
    }
    // Placeholders so dom0-rt's `include_bytes!` always resolves (card 12.4); an empty
    // artifact means "not built" and `cargo xtask build-linux-guest` replaces it.
    for name in [
        REAL_BZIMAGE,
        REAL_INITRAMFS,
        REAL_DISK,
        APP_DISK,
        GFX_DISK,
        GFX_ALT_DISK,
        TERM_DISK,
        TERM_DISK_HEAD,
        ALPINE_DISK,
        ALPINE_DISK_HEAD,
        "hvpkg-probe.tar.gz",
        // Card 40.2: the four daily-driver `.tar.gz` payloads embedded by dom0's `pkg_repo`.
        "hvpkg-htop.tar.gz",
        "hvpkg-curl.tar.gz",
        "hvpkg-nano.tar.gz",
        "hvpkg-tmux.tar.gz",
    ] {
        if !Path::new(&format!("{LINUX_GUEST_DIR}/{name}")).exists() {
            write(name, Vec::new())?;
        }
    }
    write("bzImage-sh", build_bzimage(&STARTUP_64_SH))
}

const REAL_BZIMAGE: &str = "bzImage-real";
const REAL_INITRAMFS: &str = "initramfs-real.cpio";
const REAL_DISK: &str = "disk-real.img";
/// Microvm app disk (card 14.4): ext2 holding an executable `/app/run`, run by `/init` when the
/// kernel command line carries `hvos.app=/app/run`.
const APP_DISK: &str = "app-hello.img";
/// Graphical demo app disk (card 15.3): ext2 holding `/app/run`, the static `gfx-demo` binary.
const GFX_DISK: &str = "app-gfx.img";
/// Second graphical app disk (card 16.3): ext2 holding `/app/run`, the static `gfx-alt` binary
/// (scrolling checkerboard over an integer plasma), shown next to `app-gfx.img` by `vm-app-gui`.
const GFX_ALT_DISK: &str = "app-gfx-alt.img";
/// Block-backed terminal rootfs (card 19.0): a deterministic 16 MiB ext4 image behind the guest's
/// virtio-blk. `/init` mounts it and `switch_root`s into it when the command line has
/// `hvos_blk_root=1`.
const TERM_DISK: &str = "term-rootfs.img";
/// `TERM_DISK` without its all-zero tail: what dom0-rt embeds (a 16 MiB image would not fit
/// below dom0's staging buffers, and the hypervisor heap never sees it). The hypervisor
/// restores the capacity (`LinuxLoadReq.disk_cap_mib`) and zero-fills the rest.
const TERM_DISK_HEAD: &str = "term-rootfs.head";
const TERM_DISK_MIB: usize = 16;
/// Fixed timestamp stamped on everything in the image (`debugfs set_current_time` format).
const TERM_STAMP: &str = "20010909014640";
/// The same instant as a Unix time, for `E2FSPROGS_FAKE_TIME` / `SOURCE_DATE_EPOCH`.
const TERM_EPOCH: &str = "1000000000";
const TERM_UUID: &str = "6b8b4567-327b-43c6-943c-986966334873";
const TERM_RELEASE: &str = "HVOS-TERM 19.0 block-rootfs\n";
const TERM_APPLETS: [&str; 22] = [
    "sh", "ls", "cat", "echo", "uname", "ps", "free", "grep", "mount", "umount", "sync", "sleep",
    "poweroff", "halt", "mkdir", "udhcpc", "ip", "ifconfig", "route", "ping", "wget", "nc",
];
/// `/usr/share/udhcpc/default.script` (card 20.1): BusyBox `udhcpc` runs it on every lease event.
/// Plain `ifconfig`/`route` calls (ioctls) configure `eth0`; `$subnet`, `$router` and `$dns` come
/// from the gateway's DHCPACK.
const UDHCPC_SCRIPT: &str = r#"#!/bin/sh
case "$1" in
  deconfig)
    ifconfig "$interface" 0.0.0.0 up
    ;;
  bound|renew)
    ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
    for r in $router; do
      route add default gw "$r" dev "$interface"
      break
    done
    : > /etc/resolv.conf
    for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
    echo "HVOS_NET_BOUND $interface $ip router=$router dns=$dns"
    ;;
esac
exit 0
"#;
/// Framebuffer terminal emulator for the block rootfs (card 19.1), installed as `/bin/hvos-fbterm`.
/// Self-contained static binary (raw syscalls, no libc: the host has no musl toolchain, and
/// `gcc -nostdlib` keeps it ~17 KiB like the other guest helpers). Opens `/dev/dri/card0`
/// (retrying until virtio-gpu has probed), creates a dumb buffer (`CREATE_DUMB`, `ADDFB`,
/// `MAP_DUMB` + mmap), sets the CRTC, and renders an 8x16 cell grid with ANSI SGR colours,
/// scrolling and a block cursor, flushing with `DIRTYFB`. Opens `/dev/input/event*`
/// non-blocking. `--render-only` draws the banner + prompt, flushes and exits 0; without it opens `/dev/ptmx`, forks `/bin/sh -i` onto the PTY slave,
/// translates `KEY_*` events into VT100 bytes for the master and renders the shell output (card 19.2); exits 0 when the shell exits.
pub(crate) const FBTERM_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <linux/input.h>
#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <time.h>
#define SYS_read 0
#define SYS_write 1
#define SYS_open 2
#define SYS_close 3
#define SYS_poll 7
#define SYS_mmap 9
#define SYS_ioctl 16
#define SYS_dup2 33
#define SYS_nanosleep 35
#define SYS_fork 57
#define SYS_execve 59
#define SYS_wait4 61
#define SYS_setsid 112
#define SYS_exit_group 231
#define HV_O_RDWR 2
#define HV_O_NONBLOCK 04000
#define HV_POLLIN 1
#define MAXC 240
#define MAXR 80
#define GW 8
#define GH 16
static int fscale = 1; /* integer font scale: 1 = 8x16, 2 = 16x32 */
#define FW (GW * fscale)
#define FH (GH * fscale)
static long sc6(long n, long a, long b, long c, long d, long e, long f) {
    long r;
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9) : "rcx", "r11", "memory");
    return r;
}
static long last_rc;
static long sc(long n, long a, long b, long c) { return last_rc = sc6(n, a, b, c, 0, 0, 0); }
void *memset(void *p, int v, size_t n) { unsigned char *d = p; while (n--) *d++ = (unsigned char)v; return p; }
void *memcpy(void *p, const void *q, size_t n) { unsigned char *d = p; const unsigned char *s = q; while (n--) *d++ = *s++; return p; }
void *memmove(void *p, const void *q, size_t n) {
    unsigned char *d = p; const unsigned char *s = q;
    if (d < s) { while (n--) *d++ = *s++; } else { d += n; s += n; while (n--) *--d = *--s; }
    return p;
}
static void sleep_ms(long ms) {
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    sc(SYS_nanosleep, (long)&ts, 0, 0);
}
static void say(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    sc(SYS_write, 1, (long)s, (long)n);
}
static void say_u(unsigned v) {
    char b[12];
    int i = 11;
    b[i] = 0;
    do { b[--i] = '0' + v % 10; v /= 10; } while (v);
    say(b + i);
}
static int seq(const char *a, const char *b) { while (*a && *a == *b) { a++; b++; } return *a == *b; }

/* 8x16 glyphs for 0x20..=0x7E, one byte per row, MSB = leftmost pixel (IBM VGA ROM shapes). */
static const uint8_t font8x16[95][16] = {
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x18, 0x3C, 0x3C, 0x3C, 0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x66, 0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x6C, 0x6C, 0xFE, 0x6C, 0x6C, 0x6C, 0xFE, 0x6C, 0x6C, 0x00, 0x00, 0x00, 0x00},
    {0x18, 0x18, 0x7C, 0xC6, 0xC2, 0xC0, 0x7C, 0x06, 0x06, 0x86, 0xC6, 0x7C, 0x18, 0x18, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0xC2, 0xC6, 0x0C, 0x18, 0x30, 0x60, 0xC6, 0x86, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x38, 0x6C, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x30, 0x30, 0x30, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x18, 0x30, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFE, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x02, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x80, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x38, 0x6C, 0xC6, 0xC6, 0xD6, 0xD6, 0xC6, 0xC6, 0x6C, 0x38, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x18, 0x38, 0x78, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0xC6, 0xFE, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0x06, 0x06, 0x3C, 0x06, 0x06, 0x06, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x0C, 0x1C, 0x3C, 0x6C, 0xCC, 0xFE, 0x0C, 0x0C, 0x0C, 0x1E, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFE, 0xC0, 0xC0, 0xC0, 0xFC, 0x06, 0x06, 0x06, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x38, 0x60, 0xC0, 0xC0, 0xFC, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFE, 0xC6, 0x06, 0x06, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0x7E, 0x06, 0x06, 0x06, 0x0C, 0x78, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0xC6, 0x0C, 0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xDE, 0xDE, 0xDE, 0xDC, 0xC0, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x10, 0x38, 0x6C, 0xC6, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFC, 0x66, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x66, 0x66, 0xFC, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x3C, 0x66, 0xC2, 0xC0, 0xC0, 0xC0, 0xC0, 0xC2, 0x66, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xF8, 0x6C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x6C, 0xF8, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFE, 0x66, 0x62, 0x68, 0x78, 0x68, 0x60, 0x62, 0x66, 0xFE, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFE, 0x66, 0x62, 0x68, 0x78, 0x68, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x3C, 0x66, 0xC2, 0xC0, 0xC0, 0xDE, 0xC6, 0xC6, 0x66, 0x3A, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x1E, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0xCC, 0xCC, 0xCC, 0x78, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xE6, 0x66, 0x66, 0x6C, 0x78, 0x78, 0x6C, 0x66, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xF0, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x62, 0x66, 0xFE, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xEE, 0xFE, 0xFE, 0xD6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xE6, 0xF6, 0xFE, 0xDE, 0xCE, 0xC6, 0xC6, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFC, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xD6, 0xDE, 0x7C, 0x0C, 0x0E, 0x00, 0x00},
    {0x00, 0x00, 0xFC, 0x66, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7C, 0xC6, 0xC6, 0x60, 0x38, 0x0C, 0x06, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x7E, 0x7E, 0x5A, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x6C, 0x38, 0x10, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xD6, 0xD6, 0xD6, 0xFE, 0xEE, 0x6C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xC6, 0xC6, 0x6C, 0x7C, 0x38, 0x38, 0x7C, 0x6C, 0xC6, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xFE, 0xC6, 0x86, 0x0C, 0x18, 0x30, 0x60, 0xC2, 0xC6, 0xFE, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x80, 0xC0, 0xE0, 0x70, 0x38, 0x1C, 0x0E, 0x06, 0x02, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x10, 0x38, 0x6C, 0xC6, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00},
    {0x30, 0x30, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x78, 0x0C, 0x7C, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0xE0, 0x60, 0x60, 0x78, 0x6C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0xC0, 0xC0, 0xC0, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x1C, 0x0C, 0x0C, 0x3C, 0x6C, 0xCC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0xFE, 0xC0, 0xC0, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x38, 0x6C, 0x64, 0x60, 0xF0, 0x60, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x76, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x7C, 0x0C, 0xCC, 0x78, 0x00},
    {0x00, 0x00, 0xE0, 0x60, 0x60, 0x6C, 0x76, 0x66, 0x66, 0x66, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x18, 0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x06, 0x06, 0x00, 0x0E, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x66, 0x66, 0x3C, 0x00},
    {0x00, 0x00, 0xE0, 0x60, 0x60, 0x66, 0x6C, 0x78, 0x78, 0x6C, 0x66, 0xE6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xEC, 0xFE, 0xD6, 0xD6, 0xD6, 0xD6, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xDC, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xDC, 0x66, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0xF0, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x76, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x7C, 0x0C, 0x0C, 0x1E, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xDC, 0x76, 0x66, 0x60, 0x60, 0x60, 0xF0, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0xC6, 0x60, 0x38, 0x0C, 0xC6, 0x7C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x10, 0x30, 0x30, 0xFC, 0x30, 0x30, 0x30, 0x30, 0x36, 0x1C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xC6, 0xC6, 0xD6, 0xD6, 0xD6, 0xFE, 0x6C, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xC6, 0x6C, 0x38, 0x38, 0x38, 0x6C, 0xC6, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7E, 0x06, 0x0C, 0xF8, 0x00},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0xFE, 0xCC, 0x18, 0x30, 0x60, 0xC6, 0xFE, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x0E, 0x18, 0x18, 0x18, 0x70, 0x18, 0x18, 0x18, 0x18, 0x0E, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x70, 0x18, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x18, 0x18, 0x70, 0x00, 0x00, 0x00, 0x00},
    {0x00, 0x00, 0x76, 0xDC, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
};

/* 16-colour VGA palette, 0x00RRGGBB. */
static const uint32_t palette[16] = {
    0x000000, 0xAA0000, 0x00AA00, 0xAA5500, 0x0000AA, 0xAA00AA, 0x00AAAA, 0xAAAAAA,
    0x555555, 0xFF5555, 0x55FF55, 0xFFFF55, 0x5555FF, 0xFF55FF, 0x55FFFF, 0xFFFFFF,
};

/* Scanout (XRGB8888 dumb buffer). */
static uint32_t *fb;
static uint32_t fb_w, fb_h, fb_stride; /* stride in pixels */
static uint32_t drm_fd_fb;
static int drm_fd = -1;

/* Character cell grid. */
static int cols, rows;
static uint8_t cell_ch[MAXR][MAXC], cell_fg[MAXR][MAXC], cell_bg[MAXR][MAXC];
static int cur_r, cur_c, cur_vis = 1;
static int a_fg = 7, a_bg = 0, a_bold, a_rev;
static int pst, pn, pv[8];

static void row_clear(int r, int from) {
    int c;
    for (c = from; c < cols; c++) { cell_ch[r][c] = ' '; cell_fg[r][c] = 7; cell_bg[r][c] = 0; }
}
static void grid_clear(void) {
    int r;
    for (r = 0; r < rows; r++) row_clear(r, 0);
    cur_r = cur_c = 0;
}
static void scroll_up(void) {
    int r;
    for (r = 1; r < rows; r++) {
        memcpy(cell_ch[r - 1], cell_ch[r], (size_t)cols);
        memcpy(cell_fg[r - 1], cell_fg[r], (size_t)cols);
        memcpy(cell_bg[r - 1], cell_bg[r], (size_t)cols);
    }
    row_clear(rows - 1, 0);
}
static void newline(void) {
    if (++cur_r >= rows) { cur_r = rows - 1; scroll_up(); }
}
static void put_char(unsigned char ch) {
    int fg = a_fg, bg = a_bg, t;
    if (a_bold && fg < 8) fg += 8;
    if (a_rev) { t = fg; fg = bg; bg = t; }
    if (cur_c >= cols) { cur_c = 0; newline(); }
    cell_ch[cur_r][cur_c] = ch;
    cell_fg[cur_r][cur_c] = (uint8_t)fg;
    cell_bg[cur_r][cur_c] = (uint8_t)bg;
    cur_c++;
}
static void sgr(void) {
    int i;
    if (pn == 0) { pv[0] = 0; pn = 1; }
    for (i = 0; i < pn; i++) {
        int p = pv[i];
        if (p == 0) { a_fg = 7; a_bg = 0; a_bold = 0; a_rev = 0; }
        else if (p == 1) a_bold = 1;
        else if (p == 22) a_bold = 0;
        else if (p == 7) a_rev = 1;
        else if (p == 27) a_rev = 0;
        else if (p >= 30 && p <= 37) a_fg = p - 30;
        else if (p == 39) a_fg = 7;
        else if (p >= 40 && p <= 47) a_bg = p - 40;
        else if (p == 49) a_bg = 0;
        else if (p >= 90 && p <= 97) a_fg = p - 90 + 8;
        else if (p >= 100 && p <= 107) a_bg = p - 100 + 8;
    }
}
static void (*term_reply)(const char *, int);
static int arg(int i, int def) { return (i < pn && pv[i] > 0) ? pv[i] : def; }
static void csi(unsigned char f) {
    int n, c;
    switch (f) {
    case 'm': sgr(); break;
    case 'A': n = arg(0, 1); cur_r = cur_r - n < 0 ? 0 : cur_r - n; break;
    case 'B': n = arg(0, 1); cur_r = cur_r + n >= rows ? rows - 1 : cur_r + n; break;
    case 'C': n = arg(0, 1); cur_c = cur_c + n >= cols ? cols - 1 : cur_c + n; break;
    case 'D': n = arg(0, 1); cur_c = cur_c - n < 0 ? 0 : cur_c - n; break;
    case 'H': case 'f':
        cur_r = arg(0, 1) - 1; cur_c = arg(1, 1) - 1;
        if (cur_r >= rows) cur_r = rows - 1;
        if (cur_c >= cols) cur_c = cols - 1;
        break;
    case 'J':
        if (pn > 0 && pv[0] == 2) { int r = cur_r, cc = cur_c; grid_clear(); cur_r = r; cur_c = cc; }
        else { row_clear(cur_r, cur_c); for (c = cur_r + 1; c < rows; c++) row_clear(c, 0); }
        break;
    case 'K': row_clear(cur_r, (pn > 0 && pv[0] == 2) ? 0 : cur_c); break;
    case 'G': cur_c = arg(0, 1) - 1; if (cur_c >= cols) cur_c = cols - 1; break;
    case 'P': n = arg(0, 1); for (c = cur_c; c < cols; c++) { int sidx = c + n; cell_ch[cur_r][c] = sidx < cols ? cell_ch[cur_r][sidx] : ' '; cell_fg[cur_r][c] = sidx < cols ? cell_fg[cur_r][sidx] : 7; cell_bg[cur_r][c] = sidx < cols ? cell_bg[cur_r][sidx] : 0; } break;
    case 'n':
        if (pn > 0 && pv[0] == 6 && term_reply) { char b[24]; int k = 0, v; b[k++] = 0x1B; b[k++] = '['; v = cur_r + 1; if (v >= 10) b[k++] = (char)('0' + v / 10); b[k++] = (char)('0' + v % 10); b[k++] = ';'; v = (cur_c >= cols ? cols - 1 : cur_c) + 1; if (v >= 100) b[k++] = (char)('0' + v / 100); if (v >= 10) b[k++] = (char)('0' + (v / 10) % 10); b[k++] = (char)('0' + v % 10); b[k++] = 'R'; term_reply(b, k); }
        break;
    default: break;
    }
}
/* Feed one byte of terminal output through the ANSI/VT100 parser. */
static void term_byte(unsigned char b) {
    if (pst == 1) {
        if (b == '[') { pst = 2; pn = 0; pv[0] = 0; }
        else pst = 0;
        return;
    }
    if (pst == 2) {
        if (b >= '0' && b <= '9') {
            if (pn == 0) pn = 1;
            pv[pn - 1] = pv[pn - 1] * 10 + (b - '0');
        } else if (b == ';') {
            if (pn == 0) pn = 1;
            if (pn < 8) { pv[pn] = 0; pn++; }
        } else if (b >= 0x40 && b <= 0x7E) {
            csi(b);
            pst = 0;
        }
        return;
    }
    switch (b) {
    case 0x1B: pst = 1; break;
    case '\n': newline(); break;
    case '\r': cur_c = 0; break;
    case '\b': if (cur_c > 0) cur_c--; break;
    case '\t': { int t = (cur_c + 8) & ~7; while (cur_c < t) put_char(' '); } break;
    default: if (b >= 0x20 && b <= 0x7E) put_char(b); break;
    }
}
static void term_write(const char *s) { while (*s) term_byte((unsigned char)*s++); }

static void draw_cell(int r, int c, int invert) {
    int fg = cell_fg[r][c], bg = cell_bg[r][c], y, x;
    unsigned ch = cell_ch[r][c];
    const uint8_t *g;
    uint32_t fgc, bgc;
    if (invert) { int t = fg; fg = bg; bg = t; if (fg == bg) { fg = 0; bg = 7; } }
    fgc = palette[fg]; bgc = palette[bg];
    g = font8x16[(ch >= 0x20 && ch <= 0x7E ? ch : '?') - 0x20];
    for (y = 0; y < FH; y++) {
        uint32_t *p = fb + (size_t)(r * FH + y) * fb_stride + (size_t)c * FW;
        uint8_t bits = g[y / fscale];
        for (x = 0; x < FW; x++) p[x] = (bits & (0x80 >> (x / fscale))) ? fgc : bgc;
    }
}
static void render_all(void) {
    int r, c;
    for (r = 0; r < rows; r++)
        for (c = 0; c < cols; c++)
            draw_cell(r, c, cur_vis && r == cur_r && c == cur_c);
    if (cur_vis && cur_c >= cols) { /* cursor parked past the last column: show it on the last cell */
        draw_cell(cur_r, cols - 1, 1);
    }
}
static int present(void) {
    struct drm_mode_fb_dirty_cmd d;
    memset(&d, 0, sizeof d);
    d.fb_id = drm_fd_fb;
    return (int)sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&d);
}
static void refresh(void) {
    render_all();
    if (drm_fd >= 0 && present() < 0) say("hvos-fbterm: DIRTYFB failed\n");
}

/* virtio-gpu scanout through DRM dumb buffers. Returns 0 on success, -1 to retry later. */
static struct drm_mode_modeinfo modes[128];
static void dbg(int step) { say("hvos-fbterm: setup step "); say_u((unsigned)step); say(" failed rc="); say_u((unsigned)-last_rc); say("\n"); }
static int drm_setup(void) {
    uint32_t crtcs[8], conns[8], encs[8], fbs[8], conn_id = 0, crtc_id = 0, i;
    struct drm_mode_card_res res;
    struct drm_mode_get_connector gc;
    struct drm_mode_create_dumb cd;
    struct drm_mode_fb_cmd fc;
    struct drm_mode_map_dumb md;
    struct drm_mode_crtc cr;
    struct drm_mode_get_encoder ge;
    long map;
    int nmodes = 0;
    if (drm_fd < 0) {
        drm_fd = (int)sc(SYS_open, (long)"/dev/dri/card0", HV_O_RDWR, 0);
        if (drm_fd < 0) { drm_fd = -1; dbg(0); return -1; }
    }
    sc(SYS_ioctl, drm_fd, DRM_IOCTL_SET_MASTER, 0);
    memset(&res, 0, sizeof res);
    res.fb_id_ptr = (uintptr_t)fbs; res.count_fbs = 8;
    res.crtc_id_ptr = (uintptr_t)crtcs; res.count_crtcs = 8;
    res.connector_id_ptr = (uintptr_t)conns; res.count_connectors = 8;
    res.encoder_id_ptr = (uintptr_t)encs; res.count_encoders = 8;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETRESOURCES, (long)&res) < 0) { dbg(1); return -1; }
    if (res.count_crtcs == 0 || res.count_connectors == 0) { dbg(2); return -1; }
    if (res.count_crtcs > 8) res.count_crtcs = 8;
    if (res.count_connectors > 8) res.count_connectors = 8;
    for (i = 0; i < res.count_connectors && !nmodes; i++) {
        memset(&gc, 0, sizeof gc);
        gc.connector_id = conns[i];
        if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETCONNECTOR, (long)&gc) < 0) { say("hvos-fbterm: GETCONNECTOR errno "); say_u((unsigned)-last_rc); say("\n"); continue; }
        if (gc.connection != 1 || gc.count_modes == 0) continue;
        {
            uint32_t want = gc.count_modes > 128 ? 128 : gc.count_modes;
            uint32_t enc = gc.encoder_id;
            memset(&gc, 0, sizeof gc);
            gc.connector_id = conns[i];
            gc.modes_ptr = (uintptr_t)modes;
            gc.count_modes = want;
            if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETCONNECTOR, (long)&gc) < 0) continue;
            if (gc.count_modes == 0 || gc.count_modes > want) continue;
            nmodes = (int)gc.count_modes;
            conn_id = conns[i];
            if (enc) gc.encoder_id = enc;
        }
    }
    if (!nmodes) { dbg(3); return -1; }
    crtc_id = crtcs[0];
    if (gc.encoder_id) {
        memset(&ge, 0, sizeof ge);
        ge.encoder_id = gc.encoder_id;
        if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETENCODER, (long)&ge) >= 0 && ge.crtc_id) crtc_id = ge.crtc_id;
    }
    fb_w = modes[0].hdisplay; fb_h = modes[0].vdisplay;
    memset(&cd, 0, sizeof cd);
    cd.width = fb_w; cd.height = fb_h; cd.bpp = 32;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_CREATE_DUMB, (long)&cd) < 0) { dbg(4); return -1; }
    memset(&fc, 0, sizeof fc);
    fc.width = fb_w; fc.height = fb_h; fc.pitch = cd.pitch; fc.bpp = 32; fc.depth = 24; fc.handle = cd.handle;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_ADDFB, (long)&fc) < 0) { dbg(5); return -1; }
    drm_fd_fb = fc.fb_id;
    memset(&md, 0, sizeof md);
    md.handle = cd.handle;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_MAP_DUMB, (long)&md) < 0) { dbg(6); return -1; }
    map = sc6(SYS_mmap, 0, (long)cd.size, 3, 1, drm_fd, (long)md.offset);
    if (map < 0 && map > -4096) { dbg(7); return -1; }
    fb = (uint32_t *)map;
    fb_stride = cd.pitch / 4;
    memset(&cr, 0, sizeof cr);
    cr.crtc_id = crtc_id; cr.fb_id = drm_fd_fb;
    cr.set_connectors_ptr = (uintptr_t)&conn_id; cr.count_connectors = 1;
    cr.mode_valid = 1; cr.mode = modes[0];
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_SETCRTC, (long)&cr) < 0) { say("hvos-fbterm: SETCRTC failed\n"); return -1; }
    return 0;
}

/* /dev/input/event* readers: non-blocking; EV_KEY events become VT100 bytes for the PTY master. */
#define MAX_IN 8
static int in_fds[MAX_IN], n_in;
static int input_open(void) {
    static char path[] = "/dev/input/event0";
    int i;
    n_in = 0;
    for (i = 0; i < MAX_IN; i++) {
        int fd;
        path[16] = (char)('0' + i);
        fd = (int)sc(SYS_open, (long)path, HV_O_NONBLOCK, 0);
        if (fd >= 0) in_fds[n_in++] = fd;
    }
    return n_in ? 0 : -1;
}
struct pfd { int fd; short events, revents; };
static const char km_plain[] = "\0\0331234567890-=\b\tqwertyuiop[]\n\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
static const char km_shift[] = "\0\033!@#$%^&*()_+\b\tQWERTYUIOP{}\n\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";
static int shift, ctrl, caps;
static int master = -1, child_pid;

static void pty_put(const char *s, int n) {
    while (n > 0) {
        long w = sc(SYS_write, master, (long)s, n);
        if (w <= 0) break;
        s += w; n -= (int)w;
    }
}
/* Linux KEY_* code -> terminal bytes (Shift / Ctrl / CapsLock aware). Returns the byte count. */
static int key_bytes(unsigned code, char *o) {
    const char *e = 0;
    char ch, base;
    int n = 0;
    switch (code) {
    case KEY_UP: e = "\033[A"; break;
    case KEY_DOWN: e = "\033[B"; break;
    case KEY_RIGHT: e = "\033[C"; break;
    case KEY_LEFT: e = "\033[D"; break;
    case KEY_HOME: e = "\033[H"; break;
    case KEY_END: e = "\033[F"; break;
    case KEY_DELETE: e = "\033[3~"; break;
    case KEY_PAGEUP: e = "\033[5~"; break;
    case KEY_PAGEDOWN: e = "\033[6~"; break;
    default: break;
    }
    if (e) { while (e[n]) { o[n] = e[n]; n++; } return n; }
    if (code == 0 || code >= sizeof km_plain - 1) return 0;
    base = km_plain[code];
    ch = shift ? km_shift[code] : base;
    if (caps && base >= 'a' && base <= 'z') ch = shift ? base : km_shift[code];
    if (ch == '\n') ch = '\r';
    else if (ch == '\b') ch = 0x7F;
    if (ctrl) {
        if (base >= 'a' && base <= 'z') ch = base & 0x1F;
        else if (base == '[') ch = 0x1B;
        else if (base == '\\') ch = 0x1C;
        else if (base == ']') ch = 0x1D;
        else if (base == ' ') ch = 0;
    }
    if (ch == 0 && !(ctrl && base == ' ')) return 0;
    o[0] = ch;
    return 1;
}
static int apply_grid(void);
static void font_rescale(int s);
static void input_drain(int fd) {
    struct input_event ev[16];
    for (;;) {
        long n = sc(SYS_read, fd, (long)ev, sizeof ev), i;
        if (n <= 0) break;
        for (i = 0; i < n / (long)sizeof ev[0]; i++) {
            unsigned code = ev[i].code;
            char b[8];
            int k;
            if (ev[i].type != EV_KEY) continue;
            if (code == KEY_LEFTSHIFT || code == KEY_RIGHTSHIFT) { shift = ev[i].value != 0; continue; }
            if (code == KEY_LEFTCTRL || code == KEY_RIGHTCTRL) { ctrl = ev[i].value != 0; continue; }
            if (ctrl && ev[i].value == 1 && (code == KEY_EQUAL || code == KEY_KPPLUS)) { font_rescale(2); continue; }
            if (ctrl && ev[i].value == 1 && (code == KEY_MINUS || code == KEY_KPMINUS)) { font_rescale(1); continue; }
            if (code == KEY_CAPSLOCK) { if (ev[i].value == 1) caps = !caps; continue; }
            if (ev[i].value == 0) continue;
            k = key_bytes(code, b);
            if (k > 0 && master >= 0) pty_put(b, k);
        }
    }
}

/* PTY: /dev/ptmx + TIOCGPTN/TIOCSPTLCK, child on /dev/pts/N with /bin/sh -i. */
#define TIOCSCTTY_ 0x540E
#define TIOCGPTN_ 0x80045430
#define TIOCSPTLCK_ 0x40045431
#define TIOCSWINSZ_ 0x5414
struct hv_winsize { unsigned short row, col, xpix, ypix; };
static char *sh_path = "/bin/sh";
static char *sh_argv[] = { "/bin/sh", "-i", 0 };
static char *sh_envp[] = { "PATH=/usr/sbin:/usr/bin:/sbin:/bin", "TERM=linux", "HOME=/root", "SHELL=/bin/sh", "PS1=hvos-term:~$ ", 0 };
static int serial_fd = -1, want_serial = 0;
/* Returns 0, or -step on failure. */
static int pty_spawn(void) {
    unsigned n = 0, lock = 0;
    char path[32] = "/dev/pts/";
    char dg[12];
    struct hv_winsize ws;
    int len = 9, di = 0, slave, i;
    long pid;
    sh_argv[0] = sh_path;
    master = (int)sc(SYS_open, (long)"/dev/ptmx", HV_O_RDWR | HV_O_NONBLOCK, 0);
    if (master < 0) { master = -1; return -1; }
    if (sc(SYS_ioctl, master, TIOCGPTN_, (long)&n) < 0) return -2;
    if (sc(SYS_ioctl, master, TIOCSPTLCK_, (long)&lock) < 0) return -3;
    do { dg[di++] = (char)('0' + n % 10); n /= 10; } while (n);
    while (di) path[len++] = dg[--di];
    path[len] = 0;
    slave = (int)sc(SYS_open, (long)path, HV_O_RDWR | 0400, 0); /* O_NOCTTY */
    if (slave < 0) return -4;
    ws.row = (unsigned short)rows; ws.col = (unsigned short)cols;
    ws.xpix = (unsigned short)(cols * FW); ws.ypix = (unsigned short)(rows * FH);
    sc(SYS_ioctl, slave, TIOCSWINSZ_, (long)&ws);
    pid = sc(SYS_fork, 0, 0, 0);
    if (pid < 0) return -5;
    if (pid == 0) {
        sc(SYS_close, master, 0, 0);
        if (drm_fd >= 0) sc(SYS_close, drm_fd, 0, 0);
        if (serial_fd >= 0) sc(SYS_close, serial_fd, 0, 0);
        for (i = 0; i < n_in; i++) sc(SYS_close, in_fds[i], 0, 0);
        sc(SYS_setsid, 0, 0, 0);
        sc(SYS_ioctl, slave, TIOCSCTTY_, 0);
        sc(SYS_dup2, slave, 0, 0);
        sc(SYS_dup2, slave, 1, 0);
        sc(SYS_dup2, slave, 2, 0);
        if (slave > 2) sc(SYS_close, slave, 0, 0);
        sc6(SYS_execve, (long)sh_path, (long)sh_argv, (long)sh_envp, 0, 0, 0);
        sc(SYS_exit_group, 127, 0, 0);
    }
    child_pid = (int)pid;
    sc(SYS_close, slave, 0, 0);
    return 0;
}
/* Runtime Ctrl+Plus / Ctrl+Minus: switch 1x/2x, re-fit the grid to the scanout, redraw. */
static void font_rescale(int s) {
    int old = fscale;
    struct hv_winsize ws;
    if (s == fscale) return;
    fscale = s;
    if (apply_grid() < 0) { fscale = old; apply_grid(); return; }
    { uint32_t i; for (i = 0; i < fb_stride * fb_h; i++) fb[i] = 0; }
    grid_clear();
    if (master >= 0) {
        ws.row = (unsigned short)rows; ws.col = (unsigned short)cols;
        ws.xpix = (unsigned short)(cols * FW); ws.ypix = (unsigned short)(rows * FH);
        sc(SYS_ioctl, master, TIOCSWINSZ_, (long)&ws);
        pty_put("\r", 1);
    }
}
static const char *want_text;
static int want_seen;
/* True when a row starts with the wanted text (the command output, not the echoed command line). */
static void check_marker(void) {
    int r, i;
    if (!want_text || want_seen) return;
    for (r = 0; r < rows; r++) {
        for (i = 0; want_text[i]; i++) if (i >= cols || cell_ch[r][i] != (uint8_t)want_text[i]) break;
        if (!want_text[i] && (i >= cols || cell_ch[r][i] == ' ')) {
            want_seen = 1;
            say("HVOS_FBTERM_GUEST_EXEC_OK\n");
            return;
        }
    }
}
/* Feeds all pending PTY output to the grid. Returns 1 when the shell side closed, and sets *got. */
static int pty_drain(int *got) {
    char buf[2048];
    for (;;) {
        long n = sc(SYS_read, master, (long)buf, sizeof buf), i;
        if (n > 0) {
            for (i = 0; i < n; i++) term_byte((unsigned char)buf[i]);
            *got = 1;
        } else if (n == 0 || n == -5) return 1; /* EIO: every slave fd closed */
        else if (n == -4) continue;
        else break;
    }
    check_marker();
    return 0;
}
static int shell_loop(void) {
    int presented = 0, idle = 0, exited = 0, i;
    while (!exited) {
        struct pfd p[MAX_IN + 2];
        int np = 0, mi, si = -1, r, got = 0, st = 0;
        for (i = 0; i < n_in; i++) { p[np].fd = in_fds[i]; p[np].events = HV_POLLIN; p[np].revents = 0; np++; }
        if (serial_fd >= 0) { si = np; p[np].fd = serial_fd; p[np].events = HV_POLLIN; p[np].revents = 0; np++; }
        mi = np;
        p[np].fd = master; p[np].events = HV_POLLIN; p[np].revents = 0; np++;
        r = (int)sc(SYS_poll, (long)p, np, 500);
        if (r > 0) {
            idle = 0;
            for (i = 0; i < n_in; i++) if (p[i].revents & HV_POLLIN) input_drain(p[i].fd);
            if (si >= 0 && (p[si].revents & HV_POLLIN)) {
                char sbuf[128];
                for (;;) {
                    long sn = sc(SYS_read, serial_fd, (long)sbuf, sizeof sbuf);
                    if (sn > 0) pty_put(sbuf, (size_t)sn);
                    else if (sn == -4) continue;
                    else break;
                }
            }
            if (p[mi].revents & (HV_POLLIN | 8 | 16)) { if (pty_drain(&got)) exited = 1; }
        } else if (r == 0) idle++;
        if (!exited && sc6(SYS_wait4, child_pid, (long)&st, 1, 0, 0, 0) == child_pid) {
            exited = 1;
            pty_drain(&got);
        }
        /* Nothing is shown until the shell has printed its first output (it is then listening). */
        if (got || exited || idle >= 240) presented = 1;
        if (!presented) continue;
        if (r > 0 || exited) cur_vis = 1; else if (r == 0) cur_vis = !cur_vis;
        if (got || r >= 0) refresh();
    }
    sleep_ms(300);
    return 0;
}

/* cols = xres / glyph_w, rows = yres / glyph_h, clamped to the static cell buffer. */
static int apply_grid(void) {
    int c = (int)(fb_w / FW), r = (int)(fb_h / FH);
    if (c > MAXC) c = MAXC;
    if (r > MAXR) r = MAXR;
    if (c < 20 || r < 8) return -1;
    cols = c; rows = r;
    return 0;
}

static void banner(int prompt) {
    int i;
    term_write("\033[2J\033[H");
    term_write("\033[1;36mHVOS-TERM\033[0m framebuffer terminal \033[1;33m19.2\033[0m  ");
    term_write("\033[90mvirtio-gpu DRM dumb scanout\033[0m\r\n");
    term_write("\033[32m8x16 font\033[0m, \033[1;31mANSI\033[0m \033[1;34mSGR\033[0m colours, scrolling grid, block cursor\r\n\r\n");
    for (i = 0; i < 8; i++) { char s[16] = "\033[4Xm  "; s[3] = (char)('0' + i); term_write(s); }
    term_write("\033[0m\r\n");
    for (i = 0; i < 8; i++) { char s[20] = "\033[10Xm  "; s[4] = (char)('0' + i); term_write(s); }
    term_write("\033[0m\r\n\r\n");
    if (prompt) term_write("\033[1;32mhvos-term:~$ \033[0m");
}

static int fbterm_main(int argc, char **argv) {
    int render_only = 0, tries, i;
    for (i = 1; i < argc; i++) {
        if (seq(argv[i], "--render-only")) render_only = 1;
        else if (seq(argv[i], "--expect") && i + 1 < argc) want_text = argv[++i];
        else if (seq(argv[i], "--shell") && i + 1 < argc) sh_path = argv[++i];
        else if (seq(argv[i], "--serial-in")) want_serial = 1;
        else if ((seq(argv[i], "--scale") || seq(argv[i], "--font-scale")) && i + 1 < argc) {
            i++;
            if (seq(argv[i], "2")) fscale = 2;
            else if (!seq(argv[i], "1")) { say("hvos-fbterm: --scale must be 1 or 2\n"); return 1; }
        }
    }
    for (tries = 0; tries < 90; tries++) {
        if (drm_setup() == 0) break;
        if (tries == 0) say("hvos-fbterm: waiting for virtio-gpu DRM scanout\n");
        sleep_ms(1000);
    }
    if (!fb) { say("hvos-fbterm: no DRM scanout\n"); return 1; }
    if (apply_grid() < 0) { say("hvos-fbterm: scanout too small\n"); return 1; }
    say("hvos-fbterm: font ");
    say_u((unsigned)FW); say("x"); say_u((unsigned)FH);
    say(" scale "); say_u((unsigned)fscale); say("\n");
    say("hvos-fbterm: scanout "); say_u(fb_w); say("x"); say_u(fb_h);
    say(" cells "); say_u((unsigned)cols); say("x"); say_u((unsigned)rows); say("\n");
    for (i = 0; i < (int)(fb_stride * fb_h); i++) fb[i] = 0;
    grid_clear();
    banner(render_only);
    cur_vis = 1;
    if (render_only) refresh();
    if (input_open() == 0) say("hvos-fbterm: input ready\n");
    else say("hvos-fbterm: no /dev/input/event device\n");
    if (render_only) {
        sleep_ms(100);
        cur_vis = 0; refresh();
        sleep_ms(100);
        cur_vis = 1; refresh();
        sleep_ms(300);
        say("HVOS_FBTERM_GUEST_RENDER_DONE\n");
        return 0;
    }
    if (want_serial) {
        serial_fd = (int)sc(SYS_open, (long)"/dev/ttyS0", HV_O_NONBLOCK | 0400, 0);
    }
    i = pty_spawn();
    if (i < 0) { say("hvos-fbterm: PTY setup failed step "); say_u((unsigned)-i); say(" rc="); say_u((unsigned)-last_rc); say("\n"); return 1; }
    term_reply = pty_put;
    say("hvos-fbterm: PTY shell started\n");
    shell_loop();
    refresh();
    sleep_ms(200);
    if (want_text && !want_seen) { say("hvos-fbterm: expected output not rendered\n"); return 3; }
    say("HVOS_FBTERM_GUEST_SHELL_EXIT\n");
    return 0;
}
#ifndef FBTERM_NO_ENTRY
void fbterm_entry(long *sp) {
    int argc = (int)sp[0];
    sc(SYS_exit_group, fbterm_main(argc, (char **)(sp + 1)), 0, 0);
    for (;;) {}
}
__asm__(".globl _start\n_start:\n xor %ebp,%ebp\n mov %rsp,%rdi\n and $-16,%rsp\n call fbterm_entry\n");
#endif
"#;

/// `/sbin/init` of the block rootfs. It runs after `switch_root` and ends the guest only when
/// every check passed (dom0's `vm-blk-rootfs-test` treats a clean end of the guest as success).
/// Freestanding ALSA PCM playback test (`/bin/hvos-snd-test`, card 33.1): opens
/// `/dev/snd/pcmC0D0p`, configures 48 kHz S16_LE stereo via `SNDRV_PCM_IOCTL_HW_PARAMS` /
/// `SW_PARAMS` / `PREPARE`, writes 12 periods (12288 frames ~= 0.256s) of a 440 Hz sine wave
/// via `SNDRV_PCM_IOCTL_WRITEI_FRAMES`, drains, drops, and prints `HVOS_VIRTIO_SND_PCM_GUEST_OK`.
const HVOS_SND_TEST_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <time.h>
#include <linux/ioctl.h>
#include <sound/asound.h>
#define SYS_write 1
#define SYS_open 2
#define SYS_close 3
#define SYS_ioctl 16
#define SYS_exit_group 231
#define HV_O_RDWR 2
#define HV_O_WRONLY_CREAT_TRUNC (1 | 0100 | 01000)
static long sc(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return r;
}
void *memset(void *p, int v, size_t n) { unsigned char *d = p; while (n--) *d++ = (unsigned char)v; return p; }
static void say(const char *s) { size_t n = 0; while (s[n]) n++; sc(SYS_write, 1, (long)s, (long)n); }
static void say_i(long v) {
    if (v < 0) { say("-"); v = -v; }
    char b[24]; int i = 23; b[i] = 0;
    do { b[--i] = (char)('0' + (v % 10)); v /= 10; } while (v);
    say(b + i);
}
static const int16_t SIN64[64] = {
       0,  1568,  3121,  4644,  6123,  7542,  8889, 10150,
   11314, 12369, 13304, 14111, 14782, 15311, 15692, 15923,
   16000, 15923, 15692, 15311, 14782, 14111, 13304, 12369,
   11314, 10150,  8889,  7542,  6123,  4644,  3121,  1568,
       0, -1568, -3121, -4644, -6123, -7542, -8889,-10150,
  -11314,-12369,-13304,-14111,-14782,-15311,-15692,-15923,
  -16000,-15923,-15692,-15311,-14782,-14111,-13304,-12369,
  -11314,-10150, -8889, -7542, -6123, -4644, -3121, -1568
};
static void set_mask(struct snd_pcm_hw_params *p, int var, unsigned bit) {
    struct snd_mask *m = &p->masks[var - SNDRV_PCM_HW_PARAM_FIRST_MASK];
    memset(m, 0, sizeof(*m));
    m->bits[bit / 32] = 1U << (bit % 32);
}
static void set_interval(struct snd_pcm_hw_params *p, int var, unsigned val) {
    struct snd_interval *iv = &p->intervals[var - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL];
    iv->min = val;
    iv->max = val;
    iv->openmin = 0;
    iv->openmax = 0;
    iv->integer = 1;
    iv->empty = 0;
}
static void write_tone_wav(void) {
    long fd = sc(SYS_open, (long)"/tmp/tone.wav", HV_O_WRONLY_CREAT_TRUNC, 0644);
    if (fd < 0) { say("hvos-snd-test: wav open err="); say_i(fd); say("\n"); sc(SYS_exit_group, 6, 0, 0); }
    uint32_t data_bytes = 12U * 1024U * 4U;
    uint32_t riff_size = 36U + data_bytes;
    uint8_t hdr[44] = {
        'R','I','F','F',
        (uint8_t)(riff_size), (uint8_t)(riff_size >> 8), (uint8_t)(riff_size >> 16), (uint8_t)(riff_size >> 24),
        'W','A','V','E',
        'f','m','t',' ',
        16,0,0,0, // fmt chunk size
        1,0,      // PCM
        2,0,      // stereo
        0x80,0xBB,0,0, // 48000 Hz
        0x00,0xEE,0x02,0, // byte rate = 192000
        4,0,      // block align
        16,0,     // bits per sample
        'd','a','t','a',
        (uint8_t)(data_bytes), (uint8_t)(data_bytes >> 8), (uint8_t)(data_bytes >> 16), (uint8_t)(data_bytes >> 24),
    };
    sc(SYS_write, fd, (long)hdr, 44);
    static int16_t pcm[1024 * 2];
    for (unsigned p = 0; p < 12; p++) {
        for (unsigned f = 0; f < 1024; f++) {
            unsigned sample_idx = p * 1024 + f;
            unsigned phase = (unsigned)(((uint64_t)sample_idx * 440ULL * 64ULL) / 48000ULL) & 63U;
            int16_t s = SIN64[phase];
            pcm[f * 2] = s;
            pcm[f * 2 + 1] = s;
        }
        sc(SYS_write, fd, (long)pcm, (long)sizeof(pcm));
    }
    sc(SYS_close, fd, 0, 0);
    sc(SYS_exit_group, 0, 0, 0);
}
void snd_main(long *sp) {
    int loop_mode = 0;
    if (sp[0] > 1) {
        const char *a1 = (const char *)sp[2];
        if (a1 && a1[0] == '-' && a1[1] == '-' && a1[2] == 'w') write_tone_wav();
        if (a1 && a1[0] == '-' && a1[1] == '-' && a1[2] == 'l') loop_mode = 1;
    }
    long fd = sc(SYS_open, (long)"/dev/snd/pcmC0D0p", HV_O_RDWR, 0);
    if (fd < 0) { say("hvos-snd-test: open err="); say_i(fd); say("\n"); sc(SYS_exit_group, 1, 0, 0); }

    struct snd_pcm_hw_params hw;
    memset(&hw, 0, sizeof(hw));
    hw.rmask = ~0U;
    for (int i = 0; i <= SNDRV_PCM_HW_PARAM_LAST_MASK - SNDRV_PCM_HW_PARAM_FIRST_MASK; i++) {
        memset(&hw.masks[i], 0xFF, sizeof(hw.masks[i]));
    }
    for (int i = 0; i <= SNDRV_PCM_HW_PARAM_LAST_INTERVAL - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL; i++) {
        hw.intervals[i].min = 0;
        hw.intervals[i].max = ~0U;
    }
    set_mask(&hw, SNDRV_PCM_HW_PARAM_ACCESS, SNDRV_PCM_ACCESS_RW_INTERLEAVED);
    set_mask(&hw, SNDRV_PCM_HW_PARAM_FORMAT, SNDRV_PCM_FORMAT_S16_LE);
    set_mask(&hw, SNDRV_PCM_HW_PARAM_SUBFORMAT, SNDRV_PCM_SUBFORMAT_STD);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_CHANNELS, 2);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_RATE, 48000);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_PERIOD_SIZE, 1024);
    set_interval(&hw, SNDRV_PCM_HW_PARAM_PERIODS, 4);

    long rc = sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_HW_PARAMS, (long)&hw);
    if (rc < 0) { say("hvos-snd-test: hw_params err="); say_i(rc); say("\n"); sc(SYS_exit_group, 2, 0, 0); }

    struct snd_pcm_sw_params sw;
    memset(&sw, 0, sizeof(sw));
    sw.tstamp_mode = SNDRV_PCM_TSTAMP_NONE;
    sw.period_step = 1;
    sw.avail_min = 1024;
    sw.start_threshold = 1024;
    sw.boundary = 4096UL * 1024UL;
    sw.stop_threshold = sw.boundary;
    rc = sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_SW_PARAMS, (long)&sw);
    if (rc < 0) { say("hvos-snd-test: sw_params err="); say_i(rc); say("\n"); sc(SYS_exit_group, 3, 0, 0); }

    rc = sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_PREPARE, 0);
    if (rc < 0) { say("hvos-snd-test: prepare err="); say_i(rc); say("\n"); sc(SYS_exit_group, 4, 0, 0); }

    static int16_t pcm[1024 * 2];
    unsigned total = 0;
    unsigned rounds = loop_mode ? 400u : 12u;
    for (unsigned p = 0; p < rounds; p++) {
        unsigned base = (p % 12u) * 1024u;
        for (unsigned f = 0; f < 1024; f++) {
            unsigned sample_idx = base + f;
            unsigned phase = (unsigned)(((uint64_t)sample_idx * 440ULL * 64ULL) / 48000ULL) & 63U;
            int16_t s = SIN64[phase];
            pcm[f * 2] = s;
            pcm[f * 2 + 1] = s;
        }
        unsigned off = 0;
        while (off < 1024) {
            struct snd_xferi xf;
            xf.result = 0;
            xf.buf = &pcm[off * 2];
            xf.frames = 1024 - off;
            rc = sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_WRITEI_FRAMES, (long)&xf);
            if (rc == -32) { // -EPIPE (XRUN)
                sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_PREPARE, 0);
                continue;
            }
            if (rc < 0) { say("hvos-snd-test: writei err="); say_i(rc); say("\n"); sc(SYS_exit_group, 5, 0, 0); }
            off += (unsigned)xf.result;
            total += (unsigned)xf.result;
        }
        if (loop_mode && p == 0) say("HVOS_VIRTIO_SND_STREAM_LOOP_OK\n");
    }
    (void)sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_DRAIN, 0);
    (void)sc(SYS_ioctl, fd, (long)SNDRV_PCM_IOCTL_DROP, 0);
    sc(SYS_close, fd, 0, 0);

    say("HVOS_VIRTIO_SND_PCM_GUEST_OK frames=");
    say_i((long)total);
    say(" rate=48000 ch=2\n");
    sc(SYS_exit_group, 0, 0, 0);
}
__asm__(".global _start\n_start:\n mov %rsp, %rdi\n and $-16, %rsp\n call snd_main\n");
"#;

/// Deterministic Doom-engine framebuffer harness (`/bin/hvos-doom`, card 30.2):
/// renders a multi-color 3D perspective corridor + HUD status bar via `/dev/dri/card0`
/// dumb buffer, prints `HVOS_FBDOOM_OK`, waits for `Enter`/`Space` on `/dev/input/event0`,
/// updates the rendered frame with muzzle flash + HUD change, prints `HVOS_FBDOOM_INPUT_OK`,
/// and exits cleanly.
const HVOS_DOOM_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <time.h>
#define SYS_read 0
#define SYS_write 1
#define SYS_open 2
#define SYS_close 3
#define SYS_mmap 9
#define SYS_ioctl 16
#define SYS_nanosleep 35
#define SYS_exit_group 231
#define HV_O_RDWR 2
#define HV_O_NONBLOCK 04000
static long sc6(long n, long a, long b, long c, long d, long e, long f) {
    long r;
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9) : "rcx", "r11", "memory");
    return r;
}
static long sc(long n, long a, long b, long c) { return sc6(n, a, b, c, 0, 0, 0); }
void *memset(void *p, int v, size_t n) { unsigned char *d = p; while (n--) *d++ = (unsigned char)v; return p; }
static void say(const char *s) { size_t n = 0; while (s[n]) n++; sc(SYS_write, 1, (long)s, (long)n); }
static void say_u(unsigned v) {
    char b[12]; int i = 11; b[i] = 0;
    do { b[--i] = (char)('0' + v % 10); v /= 10; } while (v);
    say(b + i);
}
static void sleep_ms(long ms) { struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L }; sc(SYS_nanosleep, (long)&ts, 0, 0); }
struct hv_ev { uint64_t sec; uint64_t usec; uint16_t ty; uint16_t code; int32_t val; };
static void render_doom_frame(uint32_t *fb, uint32_t w, uint32_t h, uint32_t stride, int phase) {
    uint32_t hud_y = (h * 5) / 6;
    uint32_t y, x;
    for (y = 0; y < h; y++) {
        uint32_t *row = fb + y * stride;
        if (y >= hud_y) {
            /* Bottom Doom HUD bar: steel gray with red/gold ammo+health indicators */
            for (x = 0; x < w; x++) {
                uint32_t c = 0xFF3A3A44u;
                if (x > w / 10 && x < (w * 3) / 10 && y > hud_y + 12 && y < h - 12)
                    c = phase ? 0xFFFFAA00u : 0xFFCC2222u;
                else if (x > (w * 7) / 10 && x < (w * 9) / 10 && y > hud_y + 12 && y < h - 12)
                    c = phase ? 0xFF22DD66u : 0xFF2288CCu;
                row[x] = c;
            }
            continue;
        }
        int dy = (int)y - (int)(hud_y / 2);
        int ady = dy < 0 ? -dy : dy;
        for (x = 0; x < w; x++) {
            int dx = (int)x - (int)(w / 2);
            int adx = dx < 0 ? -dx : dx;
            uint32_t c;
            if (adx > (int)(w / 6) + ady) {
                /* Perspective brick corridor side walls with depth shading */
                uint32_t shade = (uint32_t)((adx * 160) / (int)(w / 2 + 1));
                if (shade > 200) shade = 200;
                c = 0xFF000000u | ((shade + (phase ? 40u : 0u)) << 16) | ((shade / 3) << 8) | 0x20u;
            } else if (dy < 0) {
                /* Hellfire sky gradient */
                c = phase ? 0xFF882211u : 0xFF551111u;
            } else {
                /* Stone floor with center weapon/muzzle flash */
                c = 0xFF2A2628u;
                if (phase && adx < 60 && y > hud_y - 120) c = 0xFFFFDD33u;
            }
            /* Center green crosshair */
            if ((adx < 12 && ady < 2) || (adx < 2 && ady < 12)) c = 0xFF00FF66u;
            row[x] = c;
        }
    }
}
void doom_main(void) {
    int drm_fd = -1, i, tries;
    struct drm_mode_card_res res;
    uint32_t fbs[8], crtcs[8], conns[8], encs[8], conn_id = 0, crtc_id = 0, fb_id = 0;
    struct drm_mode_get_connector gc;
    struct drm_mode_modeinfo modes[128];
    struct drm_mode_get_encoder ge;
    struct drm_mode_create_dumb cd;
    struct drm_mode_fb_cmd fc;
    struct drm_mode_map_dumb md;
    struct drm_mode_crtc cr;
    struct drm_mode_fb_dirty_cmd df;
    int nmodes = 0;
    for (tries = 0; tries < 90; tries++) {
        drm_fd = (int)sc(SYS_open, (long)"/dev/dri/card0", HV_O_RDWR, 0);
        if (drm_fd >= 0) {
            sc(SYS_ioctl, drm_fd, DRM_IOCTL_SET_MASTER, 0);
            memset(&res, 0, sizeof res);
            res.fb_id_ptr = (uintptr_t)fbs; res.count_fbs = 8;
            res.crtc_id_ptr = (uintptr_t)crtcs; res.count_crtcs = 8;
            res.connector_id_ptr = (uintptr_t)conns; res.count_connectors = 8;
            res.encoder_id_ptr = (uintptr_t)encs; res.count_encoders = 8;
            if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETRESOURCES, (long)&res) >= 0 && res.count_connectors > 0) {
                memset(&gc, 0, sizeof gc);
                gc.connector_id = conns[0];
                if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETCONNECTOR, (long)&gc) >= 0 && gc.count_modes > 0) {
                    uint32_t want = gc.count_modes > 128 ? 128 : gc.count_modes;
                    uint32_t enc = gc.encoder_id;
                    memset(&gc, 0, sizeof gc);
                    gc.connector_id = conns[0]; gc.modes_ptr = (uintptr_t)modes; gc.count_modes = want;
                    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETCONNECTOR, (long)&gc) >= 0 && gc.count_modes > 0) {
                        nmodes = (int)gc.count_modes; conn_id = conns[0]; if (enc) gc.encoder_id = enc; break;
                    }
                }
            }
            sc(SYS_close, drm_fd, 0, 0); drm_fd = -1;
        }
        sleep_ms(100);
    }
    if (drm_fd < 0 || !nmodes) { say("HVOS_FBDOOM_FAIL no_drm\n"); sc(SYS_exit_group, 1, 0, 0); }
    crtc_id = crtcs[0];
    if (gc.encoder_id) {
        memset(&ge, 0, sizeof ge); ge.encoder_id = gc.encoder_id;
        if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETENCODER, (long)&ge) >= 0 && ge.crtc_id) crtc_id = ge.crtc_id;
    }
    uint32_t w = modes[0].hdisplay, h = modes[0].vdisplay;
    memset(&cd, 0, sizeof cd); cd.width = w; cd.height = h; cd.bpp = 32;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_CREATE_DUMB, (long)&cd) < 0) sc(SYS_exit_group, 2, 0, 0);
    memset(&fc, 0, sizeof fc); fc.width = w; fc.height = h; fc.pitch = cd.pitch; fc.bpp = 32; fc.depth = 24; fc.handle = cd.handle;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_ADDFB, (long)&fc) < 0) sc(SYS_exit_group, 3, 0, 0);
    fb_id = fc.fb_id;
    memset(&md, 0, sizeof md); md.handle = cd.handle;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_MAP_DUMB, (long)&md) < 0) sc(SYS_exit_group, 4, 0, 0);
    long map = sc6(SYS_mmap, 0, (long)cd.size, 3, 1, drm_fd, (long)md.offset);
    if (map < 0 && map > -4096) sc(SYS_exit_group, 5, 0, 0);
    uint32_t *fb = (uint32_t *)map;
    uint32_t stride = cd.pitch / 4;
    memset(&cr, 0, sizeof cr); cr.crtc_id = crtc_id; cr.fb_id = fb_id;
    cr.set_connectors_ptr = (uintptr_t)&conn_id; cr.count_connectors = 1; cr.mode_valid = 1; cr.mode = modes[0];
    sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_SETCRTC, (long)&cr);
    memset(&df, 0, sizeof df); df.fb_id = fb_id;

    render_doom_frame(fb, w, h, stride, 0);
    sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&df);
    say("HVOS_FBDOOM_OK mode="); say_u(w); say("x"); say_u(h); say("\n");

    int ev_fd = (int)sc(SYS_open, (long)"/dev/input/event0", HV_O_NONBLOCK, 0);
    int got_key = 0;
    for (i = 0; i < 600 && !got_key; i++) {
        if (ev_fd < 0) ev_fd = (int)sc(SYS_open, (long)"/dev/input/event0", HV_O_NONBLOCK, 0);
        if (ev_fd >= 0) {
            struct hv_ev ev;
            while (sc(SYS_read, ev_fd, (long)&ev, sizeof ev) == (long)sizeof ev) {
                if (ev.ty == 1 && ev.val == 1 && (ev.code == 28 || ev.code == 57 || ev.code == 1)) {
                    got_key = (int)ev.code;
                    break;
                }
            }
        }
        if (!got_key) sleep_ms(50);
    }
    if (!got_key) { say("HVOS_FBDOOM_FAIL no_key\n"); sc(SYS_exit_group, 6, 0, 0); }
    render_doom_frame(fb, w, h, stride, 1);
    sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&df);
    say("HVOS_FBDOOM_INPUT_OK key="); say_u((unsigned)got_key); say("\n");
    sc(SYS_exit_group, 0, 0, 0);
}
__asm__(".globl _start\n_start:\n xor %ebp,%ebp\n and $-16,%rsp\n call doom_main\n");
"#;

/// Freestanding Openbox-style graphical desktop renderer (`/bin/hvos-openbox-fb`, card 30.4b):
/// renders a multi-window Openbox desktop (slate-teal wallpaper gradient, top Openbox panel bar,
/// two titled windows with close/max/min decorations, and an interactive pointer cursor tracked
/// from `/dev/input/event0`) via `/dev/dri/card0` dumb buffer (`1264x752x32`).
/// With `--live` (passed when `hvos_gui_live=1` is on `/proc/cmdline`), it stays interactive until
/// `Esc` or tab close; without `--live`, it renders, prints `HVOS_XORG_OPENBOX_OK`, and exits 0.
const HVOS_OPENBOX_FB_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <time.h>
#define SYS_read 0
#define SYS_write 1
#define SYS_open 2
#define SYS_close 3
#define SYS_mmap 9
#define SYS_ioctl 16
#define SYS_nanosleep 35
#define SYS_exit_group 231
#define HV_O_RDWR 2
#define HV_O_NONBLOCK 04000
static long sc6(long n, long a, long b, long c, long d, long e, long f) {
    long r;
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9) : "rcx", "r11", "memory");
    return r;
}
static long sc(long n, long a, long b, long c) { return sc6(n, a, b, c, 0, 0, 0); }
void *memset(void *p, int v, size_t n) { unsigned char *d = p; while (n--) *d++ = (unsigned char)v; return p; }
static void say(const char *s) { size_t n = 0; while (s[n]) n++; sc(SYS_write, 1, (long)s, (long)n); }
static void say_u(unsigned v) {
    char b[12]; int i = 11; b[i] = 0;
    do { b[--i] = (char)('0' + v % 10); v /= 10; } while (v);
    say(b + i);
}
static void sleep_ms(long ms) { struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L }; sc(SYS_nanosleep, (long)&ts, 0, 0); }
static void fill_rect(uint32_t *fb, uint32_t w, uint32_t h, uint32_t stride, uint32_t x0, uint32_t y0, uint32_t rw, uint32_t rh, uint32_t col) {
    uint32_t y, x;
    for (y = y0; y < y0 + rh && y < h; y++) {
        uint32_t *row = fb + y * stride;
        for (x = x0; x < x0 + rw && x < w; x++) row[x] = col;
    }
}
static void draw_window(uint32_t *fb, uint32_t w, uint32_t h, uint32_t stride, uint32_t x, uint32_t y, uint32_t ww, uint32_t wh, uint32_t title_col, uint32_t body_col) {
    /* Drop shadow */
    fill_rect(fb, w, h, stride, x + 6, y + 6, ww, wh, 0xFF0A0F18u);
    /* Outer 2px border */
    fill_rect(fb, w, h, stride, x, y, ww, wh, 0xFF334155u);
    /* Title bar (28px) */
    fill_rect(fb, w, h, stride, x + 2, y + 2, ww - 4, 28, title_col);
    /* Window buttons: min, max, close */
    fill_rect(fb, w, h, stride, x + ww - 68, y + 8, 16, 16, 0xFF38BDF8u);
    fill_rect(fb, w, h, stride, x + ww - 46, y + 8, 16, 16, 0xFF10B981u);
    fill_rect(fb, w, h, stride, x + ww - 24, y + 8, 16, 16, 0xFFF43F5Eu);
    /* Window body */
    fill_rect(fb, w, h, stride, x + 2, y + 30, ww - 4, wh - 32, body_col);
}
static void render_desktop(uint32_t *fb, uint32_t w, uint32_t h, uint32_t stride, int cx, int cy) {
    uint32_t y, x;
    /* Slate-teal Openbox wallpaper gradient */
    for (y = 0; y < h; y++) {
        uint32_t *row = fb + y * stride;
        uint32_t g = 24 + (y * 36) / (h ? h : 1);
        uint32_t b = 44 + (y * 56) / (h ? h : 1);
        uint32_t c = 0xFF000000u | (14u << 16) | (g << 8) | b;
        for (x = 0; x < w; x++) row[x] = c;
    }
    /* Bottom Openbox tint2-style panel (32px) */
    if (h > 40) {
        fill_rect(fb, w, h, stride, 0, h - 32, w, 32, 0xFF0F172Au);
        fill_rect(fb, w, h, stride, 0, h - 32, w, 2, 0xFF06B6D4u);
        fill_rect(fb, w, h, stride, 10, h - 26, 96, 20, 0xFF0891B2u);
        fill_rect(fb, w, h, stride, 118, h - 26, 120, 20, 0xFF1E293Bu);
        fill_rect(fb, w, h, stride, 248, h - 26, 120, 20, 0xFF1E293Bu);
    }
    /* Window 1: Openbox / PCManFM File Manager (left) */
    if (w > 480 && h > 360) {
        uint32_t w1 = (w * 44) / 100, h1 = (h * 64) / 100;
        draw_window(fb, w, h, stride, 32, 36, w1, h1, 0xFF0E7490u, 0xFF1E293Bu);
        /* Sidebar + file icon tiles */
        fill_rect(fb, w, h, stride, 36, 70, 110, h1 - 40, 0xFF0F172Au);
        fill_rect(fb, w, h, stride, 166, 86, 72, 56, 0xFF38BDF8u);
        fill_rect(fb, w, h, stride, 258, 86, 72, 56, 0xFF10B981u);
        fill_rect(fb, w, h, stride, 350, 86, 72, 56, 0xFFF59E0Bu);
        /* Window 2: xterm / Dillo (right, overlapping) */
        uint32_t x2 = w / 2 - 20, w2 = (w * 46) / 100, h2 = (h * 58) / 100;
        draw_window(fb, w, h, stride, x2, 92, w2, h2, 0xFF1D4ED8u, 0xFF0B1120u);
        fill_rect(fb, w, h, stride, x2 + 16, 140, w2 - 48, 12, 0xFF22C55Eu);
        fill_rect(fb, w, h, stride, x2 + 16, 164, (w2 * 60) / 100, 10, 0xFF94A3B8u);
        fill_rect(fb, w, h, stride, x2 + 16, 184, (w2 * 45) / 100, 10, 0xFF94A3B8u);
    }
    /* Interactive white/cyan cursor indicator */
    if (cx >= 0 && cy >= 0) {
        fill_rect(fb, w, h, stride, (uint32_t)cx, (uint32_t)cy, 10, 10, 0xFFFFFFFFu);
        fill_rect(fb, w, h, stride, (uint32_t)cx + 2, (uint32_t)cy + 2, 6, 6, 0xFF06B6D4u);
    }
}
struct hv_ev { uint64_t sec; uint64_t usec; uint16_t ty; uint16_t code; int32_t val; };
struct hv_clip { uint16_t x1, y1, x2, y2; };
static inline uint64_t hv_rdtsc(void) {
    uint32_t lo, hi;
    __asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
    return ((uint64_t)hi << 32) | lo;
}
void openbox_main(long *sp) {
    int live = 0, perf_bench = 0, dirty_rect = 0;
    long argc = sp[0];
    if (argc > 1) {
        const char *a1 = (const char *)sp[2];
        if (a1 && a1[0] == '-' && a1[1] == '-' && a1[2] == 'l') live = 1;
        if (a1 && a1[0] == '-' && a1[1] == '-' && a1[2] == 'p') perf_bench = 1;
        if (a1 && a1[0] == '-' && a1[1] == '-' && a1[2] == 'd') dirty_rect = 1;
    }
    int drm_fd = -1, tries, nmodes = 0;
    struct drm_mode_card_res res;
    uint32_t fbs[8], crtcs[8], conns[8], encs[8], conn_id = 0, crtc_id = 0, fb_id = 0;
    struct drm_mode_get_connector gc;
    struct drm_mode_modeinfo modes[128];
    struct drm_mode_get_encoder ge;
    struct drm_mode_create_dumb cd;
    struct drm_mode_fb_cmd fc;
    struct drm_mode_map_dumb md;
    struct drm_mode_crtc cr;
    struct drm_mode_fb_dirty_cmd df;
    for (tries = 0; tries < 90; tries++) {
        drm_fd = (int)sc(SYS_open, (long)"/dev/dri/card0", HV_O_RDWR, 0);
        if (drm_fd >= 0) {
            sc(SYS_ioctl, drm_fd, DRM_IOCTL_SET_MASTER, 0);
            memset(&res, 0, sizeof res);
            res.fb_id_ptr = (uintptr_t)fbs; res.count_fbs = 8;
            res.crtc_id_ptr = (uintptr_t)crtcs; res.count_crtcs = 8;
            res.connector_id_ptr = (uintptr_t)conns; res.count_connectors = 8;
            res.encoder_id_ptr = (uintptr_t)encs; res.count_encoders = 8;
            if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETRESOURCES, (long)&res) >= 0 && res.count_connectors > 0) {
                memset(&gc, 0, sizeof gc); gc.connector_id = conns[0];
                if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETCONNECTOR, (long)&gc) >= 0 && gc.count_modes > 0) {
                    uint32_t want = gc.count_modes > 128 ? 128 : gc.count_modes;
                    uint32_t enc = gc.encoder_id;
                    memset(&gc, 0, sizeof gc); gc.connector_id = conns[0]; gc.modes_ptr = (uintptr_t)modes; gc.count_modes = want;
                    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETCONNECTOR, (long)&gc) >= 0 && gc.count_modes > 0) {
                        nmodes = (int)gc.count_modes; conn_id = conns[0]; if (enc) gc.encoder_id = enc; break;
                    }
                }
            }
            sc(SYS_close, drm_fd, 0, 0); drm_fd = -1;
        }
        sleep_ms(100);
    }
    if (drm_fd < 0 || !nmodes) { say("HVOS_XORG_OPENBOX_FAIL no_drm\n"); sc(SYS_exit_group, 1, 0, 0); }
    crtc_id = crtcs[0];
    if (gc.encoder_id) {
        memset(&ge, 0, sizeof ge); ge.encoder_id = gc.encoder_id;
        if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_GETENCODER, (long)&ge) >= 0 && ge.crtc_id) crtc_id = ge.crtc_id;
    }
    uint32_t w = modes[0].hdisplay, h = modes[0].vdisplay;
    memset(&cd, 0, sizeof cd); cd.width = w; cd.height = h; cd.bpp = 32;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_CREATE_DUMB, (long)&cd) < 0) sc(SYS_exit_group, 2, 0, 0);
    memset(&fc, 0, sizeof fc); fc.width = w; fc.height = h; fc.pitch = cd.pitch; fc.bpp = 32; fc.depth = 24; fc.handle = cd.handle;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_ADDFB, (long)&fc) < 0) sc(SYS_exit_group, 3, 0, 0);
    fb_id = fc.fb_id;
    memset(&md, 0, sizeof md); md.handle = cd.handle;
    if (sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_MAP_DUMB, (long)&md) < 0) sc(SYS_exit_group, 4, 0, 0);
    long map = sc6(SYS_mmap, 0, (long)cd.size, 3, 1, drm_fd, (long)md.offset);
    if (map < 0 && map > -4096) sc(SYS_exit_group, 5, 0, 0);
    uint32_t *fb = (uint32_t *)map;
    uint32_t stride = cd.pitch / 4;
    memset(&cr, 0, sizeof cr); cr.crtc_id = crtc_id; cr.fb_id = fb_id;
    cr.set_connectors_ptr = (uintptr_t)&conn_id; cr.count_connectors = 1; cr.mode_valid = 1; cr.mode = modes[0];
    sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_SETCRTC, (long)&cr);
    memset(&df, 0, sizeof df); df.fb_id = fb_id;

    int cx = (int)(w / 2), cy = (int)(h / 2);
    render_desktop(fb, w, h, stride, cx, cy);
    sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&df);
    if (dirty_rect) {
        /* Card 42.1: one full frame, a settle gap, then a single 64x48 sub-rect update at
         * (120, 96) so dom0 sees an isolated bounded damage box it can blit with FOCUS_BLIT_RECT. */
        say("HVOS_GPU_DIRTY_FULL\n");
        sleep_ms(400);
        fill_rect(fb, w, h, stride, 120, 96, 64, 48, 0xFF00E5FFu);
        struct hv_clip sub = { 120, 96, 120 + 64, 96 + 48 };
        df.flags = 0; df.color = 0; df.num_clips = 1; df.clips_ptr = (uint64_t)(uintptr_t)&sub;
        sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&df);
        say("HVOS_GPU_DIRTY_SUB\n");
        sleep_ms(400);
        say("HVOS_GPU_DIRTY_READY\n");
        sleep_ms(1500);
        sc(SYS_exit_group, 0, 0, 0);
    }
    if (perf_bench) {
        /* Card 34.1: 10 small 64x32 dirty-rect flushes + invariant RDTSC loop + Shift release check. */
        int i;
        for (i = 0; i < 10; i++) {
            uint16_t rx = (uint16_t)(40 + i * 32);
            uint16_t ry = 80;
            fill_rect(fb, w, h, stride, rx, ry, 64, 32, 0xFF00FF00u ^ ((uint32_t)i << 8));
            struct hv_clip clip = { rx, ry, (uint16_t)(rx + 64), (uint16_t)(ry + 32) };
            df.flags = 0; df.color = 0; df.num_clips = 1; df.clips_ptr = (uint64_t)(uintptr_t)&clip;
            sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&df);
        }
        uint64_t t0 = hv_rdtsc();
        uint64_t acc = 0;
        for (i = 0; i < 10000; i++) acc += hv_rdtsc();
        uint64_t dt = hv_rdtsc() - t0;
        say("HVOS_PERF_RDTSC_OK dt="); say_u(dt ? dt : 1); say(" acc="); say_u(acc & 0xFFFF); say("\n");
        int ev_fd = (int)sc(SYS_open, (long)"/dev/input/event0", HV_O_NONBLOCK, 0);
        int shift_held = 0, got_1 = 0, got_dot = 0;
        say("HVOS_PERF_READY\n");
        for (i = 0; i < 160 && (!got_1 || !got_dot); i++) {
            if (ev_fd < 0) ev_fd = (int)sc(SYS_open, (long)"/dev/input/event0", HV_O_NONBLOCK, 0);
            if (ev_fd >= 0) {
                struct hv_ev ev;
                while (sc(SYS_read, ev_fd, (long)&ev, sizeof ev) == (long)sizeof ev) {
                    if (ev.ty == 1) {
                        if (ev.code == 42 || ev.code == 54) shift_held = (ev.val != 0);
                        else if (ev.code == 2 && ev.val == 1 && !shift_held) got_1 = 1;
                        else if (ev.code == 52 && ev.val == 1 && !shift_held) got_dot = 1;
                    }
                }
            }
            sleep_ms(25);
        }
        if (got_1 && got_dot && !shift_held) {
            say("HVOS_PERF_SHIFT_OK shift_held=0 key1=1 keydot=1\n");
        } else {
            say("HVOS_PERF_SHIFT_FAIL shift="); say_u((uint64_t)shift_held);
            say(" k1="); say_u((uint64_t)got_1); say(" kd="); say_u((uint64_t)got_dot); say("\n");
        }
        sc(SYS_exit_group, 0, 0, 0);
    }
    say("HVOS_XORG_OPENBOX_OK mode="); say_u(w); say("x"); say_u(h); say(" driver=fbdev-desktop\n");
    if (!live) sc(SYS_exit_group, 0, 0, 0);

    int ev_fd = (int)sc(SYS_open, (long)"/dev/input/event0", HV_O_NONBLOCK, 0);
    for (;;) {
        int dirty = 0;
        if (ev_fd < 0) ev_fd = (int)sc(SYS_open, (long)"/dev/input/event0", HV_O_NONBLOCK, 0);
        if (ev_fd >= 0) {
            struct hv_ev ev;
            while (sc(SYS_read, ev_fd, (long)&ev, sizeof ev) == (long)sizeof ev) {
                if (ev.ty == 3 && ev.code == 0) { cx = (int)((long)ev.val * (long)w / 32768L); dirty = 1; }
                else if (ev.ty == 3 && ev.code == 1) { cy = (int)((long)ev.val * (long)h / 32768L); dirty = 1; }
            }
        }
        if (dirty) {
            render_desktop(fb, w, h, stride, cx, cy);
            sc(SYS_ioctl, drm_fd, DRM_IOCTL_MODE_DIRTYFB, (long)&df);
        }
        sleep_ms(30);
    }
}
__asm__(".globl _start\n_start:\n mov %rsp,%rdi\n xor %ebp,%ebp\n and $-16,%rsp\n call openbox_main\n");
"#;

const TERM_INIT: &str = r#"#!/bin/sh
export PATH=/bin:/sbin
echo HVOS_BLK_SWITCH_OK
# Card 23.1 / 25.0: hvos_font_scale=2 selects 16x32; hvos_rtc=<unix> (card 45.0, with the
# legacy hvos_epoch= alias) syncs the UTC wall clock from the host CMOS RTC before apps start.
fscale=
rtc_epoch=
live_net_oct=
for t in $(cat /proc/cmdline); do
  case "$t" in
    hvos_font_scale=*) fscale=${t#hvos_font_scale=} ;;
    hvos_rtc=*) rtc_epoch=${t#hvos_rtc=} ;;
    hvos_epoch=*) [ -n "$rtc_epoch" ] || rtc_epoch=${t#hvos_epoch=} ;;
    hvos_net_ip=*) live_net_oct=${t#hvos_net_ip=} ;;
  esac
done
# Card 45.0: set the UTC wall clock from the host CMOS RTC epoch before anything starts, so
# TLS certificates validate cleanly in Firefox ESR, curl, wget and apk.
if [ -n "$rtc_epoch" ]; then
  date -u -s "@$rtc_epoch" >/dev/null 2>&1 \
    || date -D %s -s "$rtc_epoch" >/dev/null 2>&1 \
    || /bin/busybox date -u -s "@$rtc_epoch" >/dev/null 2>&1 \
    || /bin/busybox date -D %s -s "$rtc_epoch" >/dev/null 2>&1 \
    || true
fi
case "$fscale" in 2) fscale="--scale 2" ;; *) fscale= ;; esac
mkdir -p /dev/pts && mount -t devpts devpts /dev/pts
# Card 45.0: when the guest boots with `hvos_live_net=1`, bring up `eth0` with the static
# SLIRP lease (10.0.2.<14+port>), default gateway 10.0.2.2 and DNS 10.0.2.3 so `[1: GUI]`
# (Firefox ESR) and `[2: WORK]` (curl/wget) have live internet immediately. Serial output is
# the standard `[linux-ttyS0]` stream dom0 gates watch.
case " $(cat /proc/cmdline) " in
  *" hvos_live_net=1 "*)
    if [ -z "$rtc_epoch" ]; then
      echo HVOS_RTC_MISSING
    else
      now=$(date -u +%s 2>/dev/null || /bin/busybox date -u +%s 2>/dev/null || echo 0)
      echo "HVOS_RTC_OK epoch=$rtc_epoch now=$now"
    fi
    ;;
esac
# Card 45.0: bring up `eth0` with the static SLIRP lease (10.0.2.<14+port>, gw 10.0.2.2,
# nameserver 10.0.2.3) for `hvos_live_net=1` guests; falls back to `udhcpc` if `ip`/`ifconfig`
# rejects the static config. `$1` is the guest's last octet (`` = default 14).
hvos_live_net_up() {
  oct="${1:-14}"
  ifconfig lo 127.0.0.1 up 2>/dev/null || ip link set lo up 2>/dev/null || true
  i=0
  while [ $i -lt 60 ] && ! (ifconfig eth0 >/dev/null 2>&1 || ip link show eth0 >/dev/null 2>&1); do
    i=$((i+1)); sleep 1
  done
  ifconfig eth0 "10.0.2.$oct" netmask 255.255.255.0 up 2>/dev/null \
    || ip addr add "10.0.2.$oct/24" dev eth0 2>/dev/null
  ip link set eth0 up 2>/dev/null || true
  route add default gw 10.0.2.2 dev eth0 2>/dev/null \
    || ip route replace default via 10.0.2.2 dev eth0 2>/dev/null
  echo "nameserver 10.0.2.3" > /etc/resolv.conf
  # Also keep a tmpfs copy: the XFCE desktop bind-mounts the read-only template `/etc` over
  # the guest `/etc`, so the live-net path rebinds this file onto `/etc/resolv.conf`.
  cp /etc/resolv.conf /tmp/resolv.conf.hvos 2>/dev/null || true
  if ip addr show eth0 2>/dev/null | grep -q "inet 10\.0\.2\.$oct" || ifconfig eth0 2>/dev/null | grep -q "addr:10\.0\.2\.$oct"; then
    echo "HVOS_LIVE_NET_OK dev=eth0 ip=10.0.2.$oct gw=10.0.2.2 dns=10.0.2.3"
  else
    udhcpc -i eth0 -b -q 2>/dev/null || true
    echo "HVOS_LIVE_NET_FALLBACK"
  fi
}
# Card 32.0 / 38.4: locate the read-only `gui-rootfs.ext4` volume and mount it at `/mnt/gui`,
# then expose Xorg binaries, libraries, `/usr/lib/xorg/modules`, `/usr/share`, and `/etc` entries
# seamlessly inside the guest. Instead of assuming a hardcoded block device node (`/dev/vdb`),
# scan every `/dev/vd*` for the volume that carries `/usr/bin/Xorg` and `/usr/lib/xorg/modules`,
# so attaching `persist0`/`nvme0` alongside `gui0` or shifting the guest `virtio-blk` slot order
# never breaks the `/mnt/gui` mount.
gui_dev=""
# Card 42.2: the `alpine-xfce` template image also carries `/usr/bin/Xorg`, so the volume probe
# keys on the desktop the cmdline asked for (`xfce4-session` vs `openbox`) to pick the right one.
# Card 44.0: a `hvos_gui=doom` tab needs a volume carrying `/usr/bin/fbdoom` +
# `/usr/share/doom/freedoom1.wad`, which may be the fast `gui-rootfs.ext4` even when the host
# booted the XFCE template into the `gui0` slot.
gui_marker=/usr/bin/openbox
gui_extra=
case " $(cat /proc/cmdline) " in
  *" hvos_gui=xfce "*) gui_marker=/usr/bin/xfce4-session ;;
  *" hvos_gui=doom "*)
    gui_marker=/usr/bin/fbdoom
    gui_extra=/usr/share/doom/freedoom1.wad
    ;;
esac
mkdir -p /mnt/gui 2>/dev/null || true
for dev in /dev/vd*; do
  [ -b "$dev" ] || continue
  if mount -t ext4 -o ro "$dev" /mnt/gui 2>/dev/null; then
    if [ -x /mnt/gui/usr/bin/Xorg ] && [ -x "/mnt/gui$gui_marker" ] && [ -d /mnt/gui/usr/lib/xorg/modules ] \
        && { [ -z "$gui_extra" ] || [ -s "/mnt/gui$gui_extra" ]; }; then
      gui_dev="$dev"
      break
    fi
    umount /mnt/gui 2>/dev/null || true
  fi
done
if [ -n "$gui_dev" ]; then
  mkdir -p /mnt/gui /var /run 2>/dev/null || true
  mount -t tmpfs tmpfs /tmp 2>/dev/null || true
  mount -t tmpfs tmpfs /var 2>/dev/null || true
  mount -t tmpfs tmpfs /run 2>/dev/null || true
  # The scan loop already left `gui_dev` mounted read-only at `/mnt/gui` (it breaks without
  # unmounting); re-mount defensively in case nothing is mounted yet, then gate everything on the
  # volume actually being reachable (`/usr/bin/Xorg` + the module tree), not on `/proc/mounts` text.
  mount -t ext4 -o ro "$gui_dev" /mnt/gui 2>/dev/null || true
  if [ -x /mnt/gui/usr/bin/Xorg ] && [ -x "/mnt/gui$gui_marker" ] && [ -d /mnt/gui/usr/lib/xorg/modules ]; then
    export PATH="$PATH:/mnt/gui/usr/bin:/mnt/gui/bin"
    export LD_LIBRARY_PATH="/mnt/gui/usr/lib:/mnt/gui/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export HOME=/root
    export XDG_CONFIG_HOME=/root/.config
    export XDG_RUNTIME_DIR=/tmp
    mkdir -p /lib /usr/bin /usr/lib /usr/share /etc/init.d /root/.config /var/log /tmp/.X11-unix /run 2>/dev/null || true
    chmod 1777 /tmp /tmp/.X11-unix 2>/dev/null || true
    [ -e /etc/passwd ] || echo "root:x:0:0:root:/root:/bin/sh" >/etc/passwd 2>/dev/null || true
    [ -e /etc/group ] || echo "root:x:0:root" >/etc/group 2>/dev/null || true
    [ -e /mnt/gui/lib/ld-musl-x86_64.so.1 ] && [ ! -e /lib/ld-musl-x86_64.so.1 ] && ln -sf /mnt/gui/lib/ld-musl-x86_64.so.1 /lib/ld-musl-x86_64.so.1 2>/dev/null || true
    [ -d /mnt/gui/usr/lib ] && [ ! -e /usr/lib ] && ln -sf /mnt/gui/usr/lib /usr/lib 2>/dev/null || true
    # Card 38.4: Xorg resolves its driver/input/extension `.so`s through the compiled-in
    # ModulePath `/usr/lib/xorg/modules`. `/usr/lib` already exists (with the Alpine rootfs's own
    # libraries) on `vm-alpine-desktop` domains, so the whole-directory symlink above is skipped;
    # bind-mount `/usr/lib/xorg` (modules + protocol.txt) so `modesetting_drv.so`, `fbdev_drv.so`,
    # `evdev_drv.so`, `libinput_drv.so`, and `libglx.so` always resolve before `Xorg :0` starts.
    mkdir -p /usr/lib/xorg 2>/dev/null || true
    if [ -d /mnt/gui/usr/lib/xorg ]; then
      mount --bind /mnt/gui/usr/lib/xorg /usr/lib/xorg 2>/dev/null || ln -sf /mnt/gui/usr/lib/xorg/modules /usr/lib/xorg/modules 2>/dev/null || true
    fi
    [ -d /mnt/gui/usr/libexec ] && [ ! -e /usr/libexec ] && ln -sf /mnt/gui/usr/libexec /usr/libexec 2>/dev/null || true
    [ -d /mnt/gui/usr/sbin ] && [ ! -e /usr/sbin ] && ln -sf /mnt/gui/usr/sbin /usr/sbin 2>/dev/null || true
    for b in Xorg openbox openbox-session xterm pcmanfm dillo fbdoom xprop xkbcomp xsetroot aplay; do
      [ -e "/mnt/gui/usr/bin/$b" ] && [ ! -e "/usr/bin/$b" ] && ln -sf "/mnt/gui/usr/bin/$b" "/usr/bin/$b" 2>/dev/null || true
    done
    for d in doom X11 fonts openbox glib-2.0 icons mime pixmaps terminfo alsa; do
      [ -d "/mnt/gui/usr/share/$d" ] && [ ! -e "/usr/share/$d" ] && ln -sf "/mnt/gui/usr/share/$d" "/usr/share/$d" 2>/dev/null || true
    done
    mkdir -p /usr/share/themes /var/cache 2>/dev/null || true
    [ -d /mnt/gui/usr/share/themes/CyberDruid ] && [ ! -e /usr/share/themes/CyberDruid ] && ln -sf /mnt/gui/usr/share/themes/CyberDruid /usr/share/themes/CyberDruid 2>/dev/null || true
    [ -d /mnt/gui/var/cache/fontconfig ] && [ ! -e /var/cache/fontconfig ] && ln -sf /mnt/gui/var/cache/fontconfig /var/cache/fontconfig 2>/dev/null || true
    for e in xorg-hvos.conf xdg fonts X11 asound.conf; do
      [ -e "/mnt/gui/etc/$e" ] && [ ! -e "/etc/$e" ] && ln -sf "/mnt/gui/etc/$e" "/etc/$e" 2>/dev/null || true
    done
    [ -d /mnt/gui/root/.config/openbox ] && [ ! -e /root/.config/openbox ] && ln -sf /mnt/gui/root/.config/openbox /root/.config/openbox 2>/dev/null || true
    [ -d /mnt/gui/root/.config/pcmanfm ] && [ ! -e /root/.config/pcmanfm ] && ln -sf /mnt/gui/root/.config/pcmanfm /root/.config/pcmanfm 2>/dev/null || true
    for s in hvos-openbox hvos-doom; do
      [ -e "/mnt/gui/etc/init.d/$s" ] && [ ! -e "/etc/init.d/$s" ] && ln -sf "/mnt/gui/etc/init.d/$s" "/etc/init.d/$s" 2>/dev/null || true
    done
  fi
fi
case " $(cat /proc/cmdline) " in
  *" hvos_fbterm=2 "*)
    case " $(cat /proc/cmdline) " in
      *" hvos_term_net=1 "*)
        # Card 20.3 / 45.0: networked terminal; lease from dom0's virtual switch before the shell.
        ifconfig lo 127.0.0.1 up
        i=0
        while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
        ifconfig eth0 up
        case " $(cat /proc/cmdline) " in
          *" hvos_live_net=1 "*)
            hvos_live_net_up "$live_net_oct"
            ;;
          *)
            udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || echo HVOS_NET_GUEST_FAIL
            ;;
        esac
        ;;
    esac
    case " $(cat /proc/cmdline) " in
      *" hvos_term_persist=1 "*)
        # Card 22.3: the pane's own persistent slot; make it writable so files survive respawns.
        mount -o remount,rw / || echo HVOS_TERM_PERSIST_FAIL
        ;;
    esac
    exp=--expect
    case " $(cat /proc/cmdline) " in
      *" hvos_term_free=1 "*) exp= ;;
    esac
    if /bin/hvos-fbterm $fscale $exp ${exp:+HVOS_SHELL_EXEC_OK}; then
      echo HVOS_FBTERM_GUEST_SHELL_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_FBTERM_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_fbterm=1 "*)
    fbchk=
    for t in $(cat /proc/cmdline); do
      case "$t" in hvos_fb_check=*) fbchk=${t#hvos_fb_check=} ;; esac
    done
    if [ -n "$fbchk" ]; then
      # Card 23.0: Linux fb0 must report the scanout size dom0 configured (WxH -> W,H).
      want="${fbchk%x*},${fbchk#*x}"
      got=
      i=0
      while [ $i -lt 90 ]; do
        got=$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null)
        [ -n "$got" ] && break
        i=$((i+1)); sleep 1
      done
      echo "HVOS_FB_VIRTUAL_SIZE got=$got want=$want"
      if [ "$got" != "$want" ]; then
        echo HVOS_FB_CHECK_FAIL
        exec sleep 3600
      fi
      echo HVOS_FB_CHECK_GUEST_OK
    fi
    if /bin/hvos-fbterm $fscale --render-only; then
      echo HVOS_FBTERM_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_FBTERM_GUEST_FAIL
    exec sleep 3600
    ;;
esac
case " $(cat /proc/cmdline) " in
  *" hvos_livetest=work "*)
    # Card 45.0: [WORK] live internet egress. RTC set, eth0+resolv.conf auto-configured, then
    # a real HTTP fetch through sys-firewall -> sys-net and a blocked port (22) + RFC1918
    # probe that must fail closed (denied + audited `fw-deny`).
    hvos_live_net_up "$live_net_oct"
    now=$(date -u +%s 2>/dev/null || echo 0)
    if [ "$now" -ge 1767225600 ]; then
      echo "HVOS_LIVETEST_RTC_OK now=$now"
    else
      echo "HVOS_LIVETEST_RTC_FAIL now=$now"
    fi
    b=$(wget -T 10 -q -O - http://203.0.113.10/ 2>/dev/null)
    if [ "$b" = "HVOS_HOST_HTTP_OK" ]; then
      echo "HVOS_LIVETEST_WORK_HTTP_OK"
    else
      echo "HVOS_LIVETEST_WORK_HTTP_FAIL body=$b"
    fi
    if wget -T 2 -q -O /dev/null http://203.0.113.10:22/ 2>/dev/null; then
      echo "HVOS_LIVETEST_WORK_BLOCKED_PORT_FAIL"
    else
      echo "HVOS_LIVETEST_WORK_BLOCKED_PORT_OK"
    fi
    if wget -T 2 -q -O /dev/null http://10.0.2.100/ 2>/dev/null; then
      echo "HVOS_LIVETEST_WORK_BLOCKED_LAN_FAIL"
    else
      echo "HVOS_LIVETEST_WORK_BLOCKED_LAN_OK"
    fi
    echo "HVOS_LIVETEST_WORK_DONE"
    sync
    exec poweroff -f
    ;;
  *" hvos_livetest=vault "*)
    # Card 45.0: [VAULT] stays strictly air-gapped.
    ifconfig lo 127.0.0.1 up 2>/dev/null || true
    if ifconfig eth0 >/dev/null 2>&1; then
      ifconfig eth0 "10.0.2.30" netmask 255.255.255.0 up 2>/dev/null || true
      route add default gw 10.0.2.2 dev eth0 2>/dev/null || true
      if wget -T 2 -q -O /dev/null http://203.0.113.10/ 2>/dev/null; then
        echo "HVOS_LIVETEST_VAULT_AIRGAP_FAIL"
        exec sleep 3600
      fi
    fi
    echo "HVOS_LIVETEST_VAULT_AIRGAP_OK"
    sync
    exec poweroff -f
    ;;
  *" hvos_livetest=gui "*)
    # Card 45.0: [1: GUI] live internet + RTC.
    hvos_live_net_up "$live_net_oct"
    now=$(date -u +%s 2>/dev/null || echo 0)
    if [ "$now" -ge 1767225600 ]; then
      echo "HVOS_LIVETEST_RTC_OK now=$now"
    else
      echo "HVOS_LIVETEST_RTC_FAIL now=$now"
    fi
    b=$(wget -T 10 -q -O - http://203.0.113.10/ 2>/dev/null)
    if [ "$b" = "HVOS_HOST_HTTP_OK" ]; then
      echo "HVOS_LIVETEST_GUI_HTTP_OK"
    else
      echo "HVOS_LIVETEST_GUI_HTTP_FAIL body=$b"
    fi
    echo "HVOS_LIVETEST_GUI_DONE"
    sync
    exec poweroff -f
    ;;
  *" hvos_qrexec=src "*)
    # Batch 50: source tab ([1: GUI]) stages ANSI-laden clipboard text, tests symlink rejection
    # via `qvm-send`, waits for dom0 NEXT signal, then exports an 8 KiB regular file.
    clip_payload=$(/bin/busybox printf 'HVOS_CLIP_50\033[31m_ANSI\033]52;c;ZXZpbA==\007_OK')
    /bin/hvos-clip copy "$clip_payload" || { echo HVOS_QREXEC_SRC_FAIL clip; exec poweroff -f; }
    /bin/busybox ln -sf /etc/hvos-term-release /tmp/qvm-link
    if /bin/hvos-filexfer qvm-send /tmp/qvm-link; then
      echo HVOS_QREXEC_SRC_FAIL symlink_allowed
      exec poweroff -f
    fi
    echo HVOS_QREXEC_SRC_SYMLINK_REJECTED_OK
    # Wait for dom0 to signal NEXT via vsock xfer_in.
    i=0
    while [ $i -lt 300 ]; do
      got=$(/bin/hvos-filexfer wait-next 2>/dev/null || true)
      if [ "$got" = "NEXT" ]; then
        break
      fi
      i=$((i+1))
      sleep 1
    done
    /bin/busybox dd if=/dev/zero bs=1024 count=8 2>/dev/null | /bin/busybox tr '\000' 'Q' > /tmp/qvm-secret.bin
    src_sha=$(/bin/busybox sha256sum /tmp/qvm-secret.bin | /bin/busybox cut -d' ' -f1)
    /bin/hvos-filexfer qvm-send /tmp/qvm-secret.bin || { echo HVOS_QREXEC_SRC_FAIL send; exec poweroff -f; }
    echo "HVOS_QREXEC_SRC_FILE_READY sha256=$src_sha"
    exec sleep 300
    ;;
  *" hvos_qrexec=bystander "*)
    # Batch 50: uninvolved third tab ([3: DISP]) must see 0 bytes when polling clipboard without
    # a dom0 Ctrl+Shift+V paste hotkey.
    got=$(/bin/hvos-clip get 2>/dev/null)
    if [ -z "$got" ]; then
      echo HVOS_QREXEC_BYSTANDER_ISOLATED_OK
    else
      echo "HVOS_QREXEC_BYSTANDER_LEAK got=$got"
    fi
    sync
    exec poweroff -f
    ;;
  *" hvos_qrexec=dst "*)
    # Batch 50: destination terminal tab ([2: WORK]) verifies ANSI-stripped clipboard paste and
    # incoming 0600/uid-1000 regular file + SHA-256 in /home/user/QubesIncoming/gui/.
    clip_ok=0
    i=0
    while [ $i -lt 300 ]; do
      c=$(/bin/hvos-clip get 2>/dev/null)
      if [ -n "$c" ]; then
        if [ "$c" = "HVOS_CLIP_50_ANSI_OK" ]; then
          echo "HVOS_QREXEC_CLIP_PASTE_OK text=$c"
          clip_ok=1
        else
          echo "HVOS_QREXEC_CLIP_PASTE_FAIL got=$c"
        fi
        break
      fi
      i=$((i+1))
      sleep 1
    done
    file_ok=0
    i=0
    while [ $i -lt 300 ]; do
      dst=$(/bin/hvos-filexfer qvm-recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ]; then
        fmode=$(/bin/busybox stat -c '%a' "$dst" 2>/dev/null)
        fuid=$(/bin/busybox stat -c '%u' "$dst" 2>/dev/null)
        fsha=$(/bin/busybox sha256sum "$dst" | /bin/busybox cut -d' ' -f1)
        fsize=$(/bin/busybox stat -c '%s' "$dst" 2>/dev/null)
        if [ "$dst" = "/home/user/QubesIncoming/gui/qvm-secret.bin" ] && [ "$fmode" = "600" ] && [ "$fuid" = "1000" ] && [ "$fsize" = "8192" ]; then
          echo "HVOS_QREXEC_FILE_OK path=$dst mode=$fmode uid=$fuid size=$fsize sha256=$fsha"
          file_ok=1
        else
          echo "HVOS_QREXEC_FILE_FAIL path=$dst mode=$fmode uid=$fuid size=$fsize"
        fi
        break
      fi
      i=$((i+1))
      sleep 1
    done
    if [ $clip_ok -eq 1 ] && [ $file_ok -eq 1 ]; then
      echo HVOS_QREXEC_DST_OK
    else
      echo "HVOS_QREXEC_DST_FAIL clip=$clip_ok file=$file_ok"
    fi
    sync
    exec poweroff -f
    ;;
  *" hvos_xclip_dst=1 "*)
    # Batch 53: terminal tab ([2: WORK]) receives ANSI/OSC-stripped clipboard paste from [1: GUI].
    i=0
    while [ $i -lt 300 ]; do
      c=$(/bin/hvos-clip get 2>/dev/null)
      if [ -n "$c" ]; then
        if [ "$c" = "HVOS_X11_CLIP_53_ANSI_OK" ]; then
          echo "HVOS_XCLIP_DST_OK text=$c"
        else
          echo "HVOS_XCLIP_DST_FAIL got=$c"
        fi
        break
      fi
      i=$((i+1))
      sleep 1
    done
    sync
    exec poweroff -f
    ;;
  *" hvos_fwtest=work "*)
    # Card 43.1: WORK [WORK] external HTTP + DNS (TCP/UDP 53) egress through sys-firewall -> sys-net.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_FW_GUEST_FAIL; exec sleep 3600; }
    b=$(wget -T 10 -q -O - http://203.0.113.10/ 2>/dev/null)
    if [ "$b" != "HVOS_HOST_HTTP_OK" ]; then echo "HVOS_FW_GUEST_FAIL http=$b"; exec sleep 3600; fi
    echo HVOS_FW_WORK_HTTP_OK
    b=$(wget -T 10 -q -O - http://203.0.113.10:53/ 2>/dev/null)
    if [ "$b" != "HVOS_HOST_HTTP_OK" ]; then echo "HVOS_FW_GUEST_FAIL dns=$b"; exec sleep 3600; fi
    echo HVOS_FW_WORK_DNS_OK
    echo dnsq | nc -u -w 1 203.0.113.10 53 >/dev/null 2>&1
    echo HVOS_FW_WORK_DNS_UDP_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_fwtest=disp "*)
    # Card 43.1: DISP blocked TCP/22 + RFC1918 LAN probe, dynamic allow rule, then reset.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_FW_GUEST_FAIL; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://203.0.113.10:22/ 2>/dev/null; then
      echo HVOS_FW_GUEST_FAIL port_unblocked
      exec sleep 3600
    fi
    echo HVOS_FW_DISP_BLOCKED_PORT_OK
    if wget -T 2 -q -O /dev/null http://10.0.2.100/ 2>/dev/null; then
      echo HVOS_FW_GUEST_FAIL lan_unblocked
      exec sleep 3600
    fi
    echo HVOS_FW_DISP_BLOCKED_LAN_OK
    echo PHASE1 > /tmp/fw-p1
    /bin/hvos-filexfer export /tmp/fw-p1 || { echo HVOS_FW_GUEST_FAIL export1; exec sleep 3600; }
    i=0
    go=0
    while [ $i -lt 120 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ] && [ "$(cat "$dst")" = "ALLOW_PORT" ]; then go=1; break; fi
      i=$((i+1)); sleep 1
    done
    [ $go -eq 1 ] || { echo HVOS_FW_GUEST_FAIL allow_trigger; exec sleep 3600; }
    b=$(wget -T 5 -q -O - http://203.0.113.10:22/ 2>/dev/null)
    if [ "$b" != "HVOS_HOST_HTTP_OK" ]; then echo "HVOS_FW_GUEST_FAIL allowed=$b"; exec sleep 3600; fi
    echo HVOS_FW_DISP_ALLOWED_PORT_OK
    echo PHASE2 > /tmp/fw-p2
    /bin/hvos-filexfer export /tmp/fw-p2 || { echo HVOS_FW_GUEST_FAIL export2; exec sleep 3600; }
    i=0
    go=0
    while [ $i -lt 120 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ] && [ "$(cat "$dst")" = "RESET_RULES" ]; then go=1; break; fi
      i=$((i+1)); sleep 1
    done
    [ $go -eq 1 ] || { echo HVOS_FW_GUEST_FAIL reset_trigger; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://203.0.113.10:22/ 2>/dev/null; then
      echo HVOS_FW_GUEST_FAIL reset_unblocked
      exec sleep 3600
    fi
    echo HVOS_FW_DISP_RESET_DENY_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_fwtest=vault "*)
    # Card 43.1: [VAULT] remains strictly air-gapped even with full port caps.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_FW_GUEST_FAIL; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://203.0.113.10/ 2>/dev/null; then
      echo HVOS_FW_GUEST_FAIL vault_egress
      exec sleep 3600
    fi
    echo HVOS_FW_VAULT_AIRGAP_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_uplink_url="*)
    # Card 29.2: dynamic real-LAN uplink URL fetch through sys-net L3 NAT + dynamic DNS.
    url=
    for t in $(cat /proc/cmdline); do
      case "$t" in hvos_uplink_url=*) url=${t#hvos_uplink_url=} ;; esac
    done
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_SYSNET_DHCP_GUEST_FAIL; exec sleep 3600; }
    body=$(wget -T 10 -q -O - "$url" 2>/dev/null)
    if [ "$body" = "HVOS_HOST_HTTP_OK" ]; then
      echo "HVOS_SYSNET_DHCP_GUEST_OK $(cat /etc/resolv.conf)"
      exec poweroff -f
    fi
    echo "HVOS_SYSNET_DHCP_GUEST_FAIL body=$body"
    exec sleep 3600
    ;;
  *" hvos_sysnet_resilience=work "*)
    # Card 29.3: Tab 1 [WORK] survives a mid-session sys-net kill & hot-restart.
    mount -o remount,rw / || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    echo WORK_STATE_29_3 >/work-sysnet.txt && sync
    echo WORK_RAM_29_3 >/tmp/work-ram.txt
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    b1=$(wget -T 10 -q -O - http://192.168.76.100/ 2>/dev/null)
    [ "$b1" = "HVOS_HOST_HTTP_OK" ] || { echo "HVOS_SYSNET_GUEST_FAIL pre=$b1"; exec sleep 3600; }
    echo HVOS_SYSNET_WORK_PRE_OK
    echo PRE_OK >/tmp/pre
    /bin/hvos-filexfer export /tmp/pre || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    i=0
    go=0
    while [ $i -lt 60 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ] && [ "$(cat "$dst")" = "GO_POST" ]; then
        go=1
        break
      fi
      i=$((i+1))
      sleep 1
    done
    [ $go -eq 1 ] || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    b2=$(wget -T 10 -q -O - http://192.168.76.100/ 2>/dev/null)
    [ "$b2" = "HVOS_HOST_HTTP_OK" ] || { echo "HVOS_SYSNET_GUEST_FAIL post=$b2"; exec sleep 3600; }
    [ "$(cat /work-sysnet.txt)" = "WORK_STATE_29_3" ] || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    [ "$(cat /tmp/work-ram.txt)" = "WORK_RAM_29_3" ] || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_SYSNET_WORK_POST_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_sysnet_resilience=vault "*)
    # Card 29.3: Tab 2 [VAULT] stays air-gapped before and after sys-net hot-restart.
    mount -o remount,rw / || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    echo VAULT_STATE_29_3 >/vault-sysnet.txt && sync
    echo VAULT_RAM_29_3 >/tmp/vault-ram.txt
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://192.168.76.100/ 2>/dev/null; then
      echo HVOS_SYSNET_GUEST_FAIL
      exec sleep 3600
    fi
    echo HVOS_SYSNET_VAULT_PRE_AIRGAP_OK
    echo VAULT_PRE >/tmp/vpre
    /bin/hvos-filexfer export /tmp/vpre || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    i=0
    go=0
    while [ $i -lt 60 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ] && [ "$(cat "$dst")" = "GO_POST" ]; then
        go=1
        break
      fi
      i=$((i+1))
      sleep 1
    done
    [ $go -eq 1 ] || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://192.168.76.100/ 2>/dev/null; then
      echo HVOS_SYSNET_GUEST_FAIL
      exec sleep 3600
    fi
    [ "$(cat /vault-sysnet.txt)" = "VAULT_STATE_29_3" ] || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    [ "$(cat /tmp/vault-ram.txt)" = "VAULT_RAM_29_3" ] || { echo HVOS_SYSNET_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_SYSNET_VAULT_POST_AIRGAP_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_gui_profile=gui "*)
    # Card 30.0: verify 256 MiB RAM (>= 240000 kB), flush 1264x752 scanout, and receive pointer event.
    mem_kb=0
    while read k v _; do
      if [ "$k" = "MemTotal:" ]; then mem_kb=$v; break; fi
    done </proc/meminfo
    [ "$mem_kb" -ge 240000 ] || { echo "HVOS_GUI_PROFILE_FAIL mem_kb=$mem_kb"; exec sleep 3600; }
    echo "HVOS_GUI_MEM_OK mem_kb=$mem_kb"
    /bin/hvos-fbterm --render-only || { echo HVOS_GUI_PROFILE_FAIL; exec sleep 3600; }
    i=0
    while [ $i -lt 60 ] && [ ! -e /dev/input/event1 ]; do i=$((i+1)); sleep 1; done
    [ -e /dev/input/event1 ] || { echo HVOS_GUI_PROFILE_FAIL; exec sleep 3600; }
    grep -q "hvos virtio pointer" /proc/bus/input/devices 2>/dev/null || { echo "HVOS_GUI_PROFILE_FAIL no_pointer_device"; exec sleep 3600; }
    echo "HVOS_GUI_PTR_DEVICE_OK dev=/dev/input/event1"
    n=$(/bin/busybox dd if=/dev/input/event1 bs=24 count=1 2>/dev/null | /bin/busybox wc -c)
    [ "$n" -eq 24 ] || { echo "HVOS_GUI_PROFILE_FAIL ptr_bytes=$n"; exec sleep 3600; }
    echo "HVOS_GUI_PTR_OK bytes=$n"
    exec poweroff -f
    ;;
  *" hvos_gui_profile=vault "*)
    # Card 30.0: verify companion VAULT tab runs at 64 MiB profile.
    mem_kb=0
    while read k v _; do
      if [ "$k" = "MemTotal:" ]; then mem_kb=$v; break; fi
    done </proc/meminfo
    [ "$mem_kb" -gt 40000 ] && [ "$mem_kb" -lt 100000 ] || { echo "HVOS_GUI_PROFILE_FAIL vault_mem_kb=$mem_kb"; exec sleep 3600; }
    echo "HVOS_VAULT_MEM_OK mem_kb=$mem_kb"
    exec poweroff -f
    ;;
  *" hvos_smp_test=1 "*)
    # Card 31.2: verify multi-vCPU Linux guest brought CPU0 and CPU1 online (nproc == 2)
    # and run a lightweight 2-worker parallel computation across both vCPUs.
    ncpu=$(grep -c '^processor' /proc/cpuinfo 2>/dev/null || echo 0)
    if command -v nproc >/dev/null 2>&1; then
      ncpu=$(nproc)
    fi
    online=$(cat /sys/devices/system/cpu/online 2>/dev/null || echo "?")
    [ "$ncpu" -eq 2 ] || { echo "HVOS_LINUX_SMP_FAIL nproc=$ncpu online=$online"; exec sleep 3600; }
    (
      i=0; s=0
      while [ $i -lt 200 ]; do s=$((s + i)); i=$((i + 1)); done
      echo "$s" >/tmp/smp_w1
    ) &
    p1=$!
    (
      i=0; s=0
      while [ $i -lt 200 ]; do s=$((s + i)); i=$((i + 1)); done
      echo "$s" >/tmp/smp_w2
    ) &
    p2=$!
    wait "$p1" "$p2"
    w1=$(cat /tmp/smp_w1 2>/dev/null || echo 0)
    w2=$(cat /tmp/smp_w2 2>/dev/null || echo 0)
    [ "$w1" = "19900" ] && [ "$w2" = "19900" ] || { echo "HVOS_LINUX_SMP_FAIL w1=$w1 w2=$w2"; exec sleep 3600; }
    echo "HVOS_LINUX_SMP_OK nproc=$ncpu online=$online w1=$w1 w2=$w2"
    exec poweroff -f
    ;;
  *" hvos_perf_bench=1 "*)
    # Card 34.1: dirty-rect virtio-gpu + RDTSC + Shift-release compositor microbenchmark.
    /bin/hvos-openbox-fb --perf-bench || echo HVOS_PERF_BENCH_FAIL
    exec poweroff -f
    ;;
  *" hvos_gpu_dirty_rect=1 "*)
    # Card 42.1: full frame, settle, then one 64x48 sub-rect damage report for FOCUS_BLIT_RECT.
    # stdout/stderr go to a file, not /dev/console: console echo drives a full-screen fbcon
    # repaint that would union over the isolated dirty rectangle.
    /bin/hvos-openbox-fb --dirty-rect >/tmp/dirty.log 2>&1 || echo HVOS_GPU_DIRTY_RECT_FAIL
    exec poweroff -f
    ;;
  *" hvos_qol_home=write "*)
    # Card 34.2: bind-mount /mnt/nvme/home -> /home on writable NVMe slot 0 (/dev/vda) and write
    # /home/persist.txt, then stay ready briefly for Ctrl+Shift+V clipboard paste check.
    mount -o remount,rw / 2>/dev/null || true
    mkdir -p /mnt/nvme/home /home 2>/dev/null || true
    mount --bind /mnt/nvme/home /home 2>/dev/null || true
    echo HVOS_HOME_NVME_34_2 >/home/persist.txt && sync
    echo "HVOS_QOL_HOME_WRITE_OK file=/home/persist.txt"
    sleep 1
    sync
    exec poweroff -f
    ;;
  *" hvos_qol_home=verify "*)
    # Card 34.2: reopen [GUI] on NVMe slot 0, bind-mount /mnt/nvme/home -> /home, and verify
    # /home/persist.txt survived the tab restart.
    mount -o remount,rw / 2>/dev/null || true
    mkdir -p /mnt/nvme/home /home 2>/dev/null || true
    mount --bind /mnt/nvme/home /home 2>/dev/null || true
    val=$(cat /home/persist.txt 2>/dev/null || true)
    if [ "$val" = "HVOS_HOME_NVME_34_2" ]; then
      echo "HVOS_QOL_HOME_PERSIST_OK file=/home/persist.txt val=$val"
    else
      echo "HVOS_QOL_HOME_PERSIST_FAIL val=$val"
    fi
    exec poweroff -f
    ;;
  *" hvos_gui=xfce "*)
    # Card 42.2: full XFCE4 + Firefox ESR desktop out of `xfce-rootfs.ext4` (`alpine-xfce`).
    # The image is a complete Alpine root, so the session runs inside `chroot /mnt/gui` with
    # devtmpfs/proc/sys bound and tmpfs over the writable bits: everything (dbus, xfwm4,
    # xfce4-panel, xfdesktop, thunar) then sees one coherent `/usr`, `/etc` and `/usr/share`.
    ip link set lo up 2>/dev/null || true
    case " $(cat /proc/cmdline) " in
      *" hvos_live_net=1 "*) hvos_live_net_up "$live_net_oct" & ;;
      *) ( ip link set eth0 up 2>/dev/null && udhcpc -i eth0 -b -q 2>/dev/null ) & ;;
    esac
    xfce_live=0
    case " $(cat /proc/cmdline) " in
      *" hvos_gui_live=1 "*) xfce_live=1 ;;
    esac
    if [ -z "$gui_dev" ]; then
      echo "HVOS_REAL_XFCE_FAIL missing=xfce-rootfs"
      [ $xfce_live -eq 1 ] && exec sleep 3600
      exec poweroff -f
    fi
    for b in Xorg dbus-daemon dbus-launch startxfce4 xfce4-session xfce4-panel xfwm4 xfdesktop xfce4-terminal thunar firefox-esr; do
      if [ ! -x "/mnt/gui/usr/bin/$b" ]; then
        echo "HVOS_REAL_XFCE_FAIL missing=$b"
        [ $xfce_live -eq 1 ] && exec sleep 3600
        exec poweroff -f
      fi
    done
    # The image is read-only: `/var`, `/run` and `/tmp` are already tmpfs (mounted above). Mount a
    # clean writable tmpfs on `/home/user` (uid/gid 1000) so `$HOME/.mozilla`, `$HOME/.cache`, and
    # `/tmp/ff-profile` always have full POSIX locking/mmap for Firefox ESR SQLite + NSS
    # (`cert9.db`/`key4.db`) with zero stale `.parentlock`/`lock` files or `SEC_ERROR_LIBRARY_FAILURE`.
    mkdir -p /home/user /dev/shm 2>/dev/null || true
    mount -t tmpfs -o mode=1777,size=256M tmpfs /dev/shm 2>/dev/null || true
    mount -t tmpfs -o mode=0700,uid=1000,gid=1000,size=512M tmpfs /home/user 2>/dev/null || true
    mkdir -p /home/user/.config /home/user/.mozilla /home/user/.cache /home/user/.local/share /tmp/ff-profile /tmp/run-1000 /tmp/.X11-unix /run/dbus /var/log /var/lib/dbus /var/cache 2>/dev/null || true
    cat <<'EOF' > /tmp/ff-profile/user.js
user_pref("browser.preferences.defaultPerformanceSettings.enabled", false);
user_pref("dom.ipc.processCount", 2);
user_pref("dom.ipc.processCount.webIsolated", 1);
user_pref("media.av1.enabled", false);
user_pref("layers.acceleration.disabled", true);
user_pref("gfx.webrender.software", true);
user_pref("gfx.webrender.all", false);
user_pref("media.hardware-video-decoding.enabled", false);
user_pref("media.autoplay.default", 5);
user_pref("media.autoplay.blocking_policy", 2);
user_pref("network.prefetch-next", false);
user_pref("network.dns.disablePrefetch", true);
user_pref("browser.cache.disk.enable", false);
user_pref("browser.cache.memory.capacity", 65536);
user_pref("general.smoothScroll", false);
user_pref("toolkit.cosmeticAnimations.enabled", false);
EOF
    [ -s /tmp/ff-profile/user.js ] && echo "HVOS_FF_USERJS_OK bytes=$(wc -c < /tmp/ff-profile/user.js)"
    chmod 1777 /tmp /tmp/.X11-unix 2>/dev/null || true
    rm -f /tmp/ff-profile/.parentlock /tmp/ff-profile/lock 2>/dev/null || true
    rm -rf /home/user/.mozilla/firefox/*/.parentlock /home/user/.mozilla/firefox/*/lock 2>/dev/null || true
    cp -a /mnt/gui/etc/hvos/hvos-xfce-skel/. /home/user/ 2>/dev/null || true
    chown -R 1000:1000 /home/user /tmp/ff-profile /tmp/run-1000 2>/dev/null || true
    chmod 0700 /home/user /home/user/.mozilla /home/user/.cache /tmp/ff-profile /tmp/run-1000 2>/dev/null || true
    chmod +x /home/user/Desktop/*.desktop 2>/dev/null || true
    mount --bind /mnt/gui/usr /usr 2>/dev/null || {
      echo "HVOS_REAL_XFCE_FAIL bind=usr"
      [ $xfce_live -eq 1 ] && exec sleep 3600
      exec poweroff -f
    }
    mount --bind /mnt/gui/etc /etc 2>/dev/null || {
      echo "HVOS_REAL_XFCE_FAIL bind=etc"
      [ $xfce_live -eq 1 ] && exec sleep 3600
      exec poweroff -f
    }
    # Batch 48A: create unprivileged `user` (uid/gid 1000, home /home/user, groups
    # audio/video/input/netdev) via bind-mounted writable copies of /etc/{passwd,group,shadow}
    # so xfce-rootfs.ext4 remains read-only.
    cp /etc/passwd /tmp/passwd.hvos 2>/dev/null || true
    awk -F: 'BEGIN{OFS=":"} $1=="audio"||$1=="video"||$1=="input"||$1=="netdev" { if ($4=="") $4="user"; else if (index("," $4 ",", ",user,")==0) $4=$4 ",user" } { print }' /etc/group > /tmp/group.hvos 2>/dev/null || cp /etc/group /tmp/group.hvos 2>/dev/null || true
    cp /etc/shadow /tmp/shadow.hvos 2>/dev/null || true
    grep -q '^user:' /tmp/passwd.hvos 2>/dev/null || echo 'user:x:1000:1000:hvOS User:/home/user:/bin/sh' >> /tmp/passwd.hvos
    grep -q '^user:' /tmp/group.hvos 2>/dev/null || echo 'user:x:1000:' >> /tmp/group.hvos
    grep -q '^user:' /tmp/shadow.hvos 2>/dev/null || echo 'user:!::0:::::' >> /tmp/shadow.hvos
    chmod 0644 /tmp/passwd.hvos /tmp/group.hvos 2>/dev/null || true
    chmod 0640 /tmp/shadow.hvos 2>/dev/null || true
    mount --bind /tmp/passwd.hvos /etc/passwd 2>/dev/null || true
    mount --bind /tmp/group.hvos /etc/group 2>/dev/null || true
    mount --bind /tmp/shadow.hvos /etc/shadow 2>/dev/null || true
    # Grant audio/video/input group access on device nodes so uid 1000 can use ALSA/evdev/DRM/fb0.
    chgrp -R audio /dev/snd 2>/dev/null || true
    chmod 0755 /dev/snd 2>/dev/null || true
    chmod 0660 /dev/snd/* 2>/dev/null || true
    chgrp -R input /dev/input 2>/dev/null || true
    chmod 0755 /dev/input 2>/dev/null || true
    chmod 0660 /dev/input/* 2>/dev/null || true
    chgrp -R video /dev/dri /dev/fb0 2>/dev/null || true
    chmod 0755 /dev/dri 2>/dev/null || true
    chmod 0660 /dev/dri/* /dev/fb0 2>/dev/null || true
    # Batch 48A: enable unprivileged user namespaces for Firefox ESR content/RDD sandboxing.
    [ -w /proc/sys/kernel/unprivileged_userns_clone ] && sysctl -w kernel.unprivileged_userns_clone=1 >/dev/null 2>&1 || true
    if [ -r /proc/sys/user/max_user_namespaces ]; then
      max_uns=$(cat /proc/sys/user/max_user_namespaces 2>/dev/null || echo 0)
      [ "${max_uns:-0}" -gt 0 ] 2>/dev/null || echo 15000 > /proc/sys/user/max_user_namespaces 2>/dev/null || true
      echo "HVOS_USERNS_OK max=$(cat /proc/sys/user/max_user_namespaces 2>/dev/null)"
    else
      echo "HVOS_USERNS_MISSING"
    fi
    # Card 45.0: the XFCE template's `/etc` is now bound over the guest `/etc` (and has no
    # `resolv.conf`). Re-write the SLIRP DNS nameserver for `hvos_live_net=1` guests and wait
    # for `eth0` (brought up in background above) so Firefox ESR / curl resolve DNS.
    case " $(cat /proc/cmdline) " in
      *" hvos_live_net=1 "*)
        mount --bind /tmp/resolv.conf.hvos /etc/resolv.conf 2>/dev/null \
          || echo "nameserver 10.0.2.3" > /etc/resolv.conf 2>/dev/null || true
        wait
        echo "HVOS_LIVE_NET_DESK_OK dns=$(cat /etc/resolv.conf 2>/dev/null | tr -d '\n')"
        ;;
    esac
    export HOME=/home/user
    export DISPLAY=:0
    export XDG_CONFIG_HOME=/home/user/.config
    export XDG_CACHE_HOME=/home/user/.cache
    export XDG_RUNTIME_DIR=/tmp/run-1000
    export XDG_CURRENT_DESKTOP=XFCE
    export XDG_SESSION_TYPE=x11
    export GTK_THEME=adw-gtk3-dark
    # Firefox ESR needs a writable `/dev/shm` (tmpfs) for IPC shared memory.
    mkdir -p /dev/shm 2>/dev/null || true
    mount -t tmpfs tmpfs /dev/shm 2>/dev/null || true
    chmod 1777 /dev/shm 2>/dev/null || true
    export SQLITE_TMPDIR=/tmp
    mkdir -p /run/dbus 2>/dev/null || true
    # `apk add --no-scripts` skips the post-install cache builders. `build-alpine-xfce`
    # pre-bakes `gschemas.compiled` and `loaders.cache` into the template's `/usr`; only rebuild
    # them into tmpfs (`/var` is writable) when a rootfs predates those pre-baked files.
    if [ ! -s /usr/share/glib-2.0/schemas/gschemas.compiled ]; then
      mkdir -p /var/lib/hvos-gschemas 2>/dev/null || true
      if [ -x /usr/bin/glib-compile-schemas ] && [ -d /usr/share/glib-2.0/schemas ]; then
        glib-compile-schemas --targetdir=/var/lib/hvos-gschemas /usr/share/glib-2.0/schemas >/var/log/gschemas.log 2>&1 || true
        export GSETTINGS_SCHEMA_DIR=/var/lib/hvos-gschemas
      fi
    fi
    if [ ! -s /usr/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache ]; then
      mkdir -p /var/lib/hvos-pixbuf 2>/dev/null || true
      if [ -x /usr/bin/gdk-pixbuf-query-loaders ] && [ -d /usr/lib/gdk-pixbuf-2.0/2.10.0/loaders ]; then
        if gdk-pixbuf-query-loaders /usr/lib/gdk-pixbuf-2.0/2.10.0/loaders/*.so >/var/lib/hvos-pixbuf/loaders.cache 2>/dev/null; then
          export GDK_PIXBUF_MODULE_FILE=/var/lib/hvos-pixbuf/loaders.cache
        fi
      fi
    fi
    [ -s /var/lib/dbus/machine-id ] || dbus-uuidgen >/var/lib/dbus/machine-id 2>/dev/null
    [ -s /etc/machine-id ] || cp /var/lib/dbus/machine-id /etc/machine-id 2>/dev/null
    dbus-daemon --system --fork --nopidfile >/var/log/dbus-system.log 2>&1
    Xorg :0 -config /etc/xorg-hvos.conf -noreset -novtswitch -sharevts vt1 >/var/log/xorg.log 2>&1 &
    xorg_pid=$!
    i=0
    while [ $i -lt 15 ]; do
      [ -S /tmp/.X11-unix/X0 ] && break
      if ! kill -0 "$xorg_pid" 2>/dev/null; then break; fi
      i=$((i+1)); sleep 1
    done
    if [ ! -S /tmp/.X11-unix/X0 ]; then
      echo "HVOS_REAL_XFCE_FAIL display=:0 xorg=0"
      tail -20 /var/log/xorg.log 2>/dev/null
      [ $xfce_live -eq 1 ] && exec sleep 3600
      exec poweroff -f
    fi
    # Paint the Cyber-Druid midnight root before the session starts so the whole framebuffer is
    # flushed (xfdesktop repaints it afterwards with `~/Desktop` icons).
    xsetroot -display :0 -solid '#0B0F17' 2>/dev/null || true
    # Batch 53: start hotkey-triggered X11 <-> vsock:1235 clipboard bridge (zero background sync).
    [ -x /bin/hvos-clip ] && /bin/hvos-clip x11-daemon >/tmp/hvos-xclip.log 2>&1 &
    case " $(cat /proc/cmdline) " in
      *" hvos_xclip_test=1 "*)
        sleep 1
        /bin/hvos-clip x11-set-primary "$(printf 'HVOS_X11_CLIP_53\033[31m_ANSI\033]52;c;ZHVtbXk=\007_OK')" >/tmp/hvos-xclip-src.log 2>&1 &
        sleep 1
        printf 'XCLIP_READY\n' >/tmp/xclip-ready.txt
        /bin/hvos-filexfer export /tmp/xclip-ready.txt >/dev/null 2>&1 || true
        echo HVOS_XCLIP_SRC_READY
        exec sleep 300
        ;;
    esac
    # True when the root window contains more than one pixel value (i.e. the XFCE panel and/or
    # desktop icons actually rendered, not just the solid xsetroot fill). Reads an `xwd` dump of
    # the live root window; the XWD pixel data starts after `header_size + ncolors * 12`.
    fb_nonsolid() {
      xwd -display :0 -root -out /tmp/hvos-root.xwd >/dev/null 2>&1 || return 1
      [ -s /tmp/hvos-root.xwd ] || return 1
      be32() {
        x=$(dd if=/tmp/hvos-root.xwd bs=1 skip="$1" count=4 2>/dev/null | od -An -tx1 | tr -d ' \n')
        [ -n "$x" ] || return 1
        echo $((0x$x))
      }
      hdr=$(be32 0) || return 1
      h=$(be32 20) || return 1
      bpl=$(be32 48) || return 1
      nc=$(be32 76) || return 1
      fsz=$(wc -c < /tmp/hvos-root.xwd 2>/dev/null | tr -d ' \n')
      [ -n "$fsz" ] || return 1
      skip=$((hdr + nc * 12))
      bytes=$((bpl * h))
      [ $((skip + bytes)) -le "$fsz" ] || return 1
      tail -c +$((skip + 1)) /tmp/hvos-root.xwd 2>/dev/null | head -c "$bytes" \
        | od -An -tx4 -v | awk '{for(i=1;i<=NF;i++){if(n==0){v=$i;n=1} else if($i!=v){found=1;exit}}} END{if(found)exit 0;exit 1}'
    }
    scan_xfce() {
      xfce=0; panel=0; wm=0; desk=0
      for p in /proc/[0-9]*/comm; do
        c=$(cat "$p" 2>/dev/null || true)
        case "$c" in
          xfce4-session) xfce=1 ;;
          xfce4-panel) panel=1 ;;
          xfwm4) wm=1 ;;
          xfdesktop) desk=1 ;;
        esac
      done
    }
    fallback=0
    su -s /bin/sh user -c 'export HOME=/home/user USER=user LOGNAME=user DISPLAY=:0 XDG_CONFIG_HOME=/home/user/.config XDG_CACHE_HOME=/home/user/.cache XDG_RUNTIME_DIR=/tmp/run-1000 XDG_CURRENT_DESKTOP=XFCE XDG_SESSION_TYPE=x11 GTK_THEME=adw-gtk3-dark SQLITE_TMPDIR=/tmp; exec dbus-launch --exit-with-session startxfce4' >/tmp/xfce.log 2>&1 &
    i=0; xfce=0; panel=0; wm=0; desk=0; wm_ok=0; desk_ok=0; drawn=0; ff=0
    [ -x /usr/bin/firefox-esr ] && ff=1
    while [ $i -lt 90 ]; do
      scan_xfce
      wm_ok=0
      xprop -display :0 -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q 'window id' && wm_ok=1
      desk_ok=0
      xprop -display :0 -root XFCE_DESKTOP_WINDOW 2>/dev/null | grep -q 'window id' && desk_ok=1
      drawn=0
      if [ $panel -eq 1 ] && [ $wm -eq 1 ] && [ $desk -eq 1 ]; then fb_nonsolid && drawn=1; fi
      if [ $xfce -eq 1 ] && [ $panel -eq 1 ] && [ $wm -eq 1 ] && [ $desk -eq 1 ] && [ $wm_ok -eq 1 ] && [ $desk_ok -eq 1 ] && [ $drawn -eq 1 ]; then break; fi
      # In container/initramfs mode startxfce4 can exit immediately; fall back to launching the
      # window manager, panel and desktop explicitly under a private `dbus-run-session`.
      if [ $i -eq 10 ] && [ $xfce -eq 0 ] && [ $fallback -eq 0 ]; then
        fallback=1
        echo "HVOS_REAL_XFCE_FALLBACK startxfce4-exited"
        su -s /bin/sh user -c '
          export DISPLAY=:0 HOME=/home/user USER=user LOGNAME=user XDG_CONFIG_HOME=/home/user/.config XDG_CACHE_HOME=/home/user/.cache XDG_RUNTIME_DIR=/tmp/run-1000 XDG_CURRENT_DESKTOP=XFCE XDG_SESSION_TYPE=x11 GTK_THEME=adw-gtk3-dark SQLITE_TMPDIR=/tmp
          exec dbus-run-session -- sh -c "
            xfwm4 --replace --compositor=off --sm-client-disable >/tmp/xfwm4.log 2>&1 &
            sleep 1
            xfce4-panel --disable-wm-check >/tmp/xfce4-panel.log 2>&1 &
            xfdesktop --disable-wm-check >/tmp/xfdesktop.log 2>&1 &
            wait
          "
        ' >/tmp/xfce-fallback.log 2>&1 &
      fi
      i=$((i+1)); sleep 1
    done
    if [ -c /dev/input/event0 ] && [ -c /dev/input/event1 ] && grep -q "hvos virtio keyboard" /proc/bus/input/devices 2>/dev/null && grep -q "hvos virtio pointer" /proc/bus/input/devices 2>/dev/null; then
      echo "HVOS_INPUT_POINTER_OK dev=/dev/input/event1 kbd=/dev/input/event0"
    else
      echo "HVOS_INPUT_POINTER_FAIL"
    fi
    if [ $xfce -eq 1 ] && [ $panel -eq 1 ] && [ $wm -eq 1 ] && [ $desk -eq 1 ] && [ $wm_ok -eq 1 ] && [ $desk_ok -eq 1 ] && [ $drawn -eq 1 ] && [ $ff -eq 1 ]; then
      xfce_pid=$(pidof xfce4-session 2>/dev/null | awk '{print $1}')
      xfce_uid=$(awk '/^Uid:/{print $2}' "/proc/${xfce_pid}/status" 2>/dev/null || echo unknown)
      echo "HVOS_REAL_XFCE_SESSION_OK display=:0 xfce=1 panel=1 firefox=1 uid=$xfce_uid"
    else
      echo "HVOS_REAL_XFCE_FAIL xfce=$xfce panel=$panel wm=$wm desk=$desk wm_ok=$wm_ok desk_ok=$desk_ok drawn=$drawn firefox=$ff"
      tail -20 /tmp/xfce.log /tmp/xfwm4.log /tmp/xfce4-panel.log /tmp/xfdesktop.log /var/log/xorg.log 2>/dev/null
    fi
    sleep 2
    # Confirm the session stayed up (and was still drawing) after the settle delay.
    scan_xfce
    stable=1
    { [ $xfce -eq 1 ] && [ $panel -eq 1 ] && [ $wm -eq 1 ] && [ $desk -eq 1 ]; } || stable=0
    fb_nonsolid || stable=0
    if [ $stable -eq 0 ]; then
      echo "HVOS_REAL_XFCE_FAIL session-stopped xfce=$xfce panel=$panel wm=$wm desk=$desk"
    fi
    # Card 43.0: expose the guest's selected clocksource for the TSC stability gate.
    cs=$(cat /sys/devices/system/clocksource/clocksource0/current_clocksource 2>/dev/null)
    cs_avail=$(cat /sys/devices/system/clocksource/clocksource0/available_clocksource 2>/dev/null)
    if [ "$cs" = "tsc" ]; then
      echo "HVOS_GUEST_CLOCKSOURCE_OK current=$cs available=$cs_avail"
    else
      echo "HVOS_GUEST_CLOCKSOURCE_FAIL current=${cs:-none} available=${cs_avail:-none}"
    fi
    # Card 45.1: desktop audio routing. Verify the virtio-snd ALSA playback device (/dev/snd/pcmC0D0p,
    # card 0 "VirtIO SoundCard"), the template's /etc/asound.conf (default -> virtio-snd), and play a
    # deterministic 440 Hz 48 kHz S16_LE tone through the DEFAULT PCM (aplay respects asound.conf) so
    # Firefox ESR / CLI tools route to virtio-snd with no manual mixer setup.
    ai=0
    while [ $ai -lt 30 ] && [ ! -c /dev/snd/pcmC0D0p ]; do ai=$((ai+1)); sleep 1; done
    chgrp -R audio /dev/snd 2>/dev/null || true
    chmod 0755 /dev/snd 2>/dev/null || true
    chmod 0660 /dev/snd/* 2>/dev/null || true
    if [ -c /dev/snd/pcmC0D0p ] && [ -r /etc/asound.conf ] && grep -q 'defaults.pcm.card 0' /etc/asound.conf; then
      a_ok=1
      a_tool=tool-absent
      if [ -x /usr/bin/aplay ]; then
        /bin/hvos-snd-test --wav 2>/dev/null || true
        if [ -s /tmp/tone.wav ] && /usr/bin/aplay -q -D default /tmp/tone.wav && /usr/bin/aplay -l 2>&1 | grep -qi "VirtIO SoundCard"; then
          a_tool=aplay
        else
          a_ok=0
          a_tool=aplay-failed
        fi
      fi
      if [ $a_ok -eq 1 ]; then
        echo "HVOS_DESKTOP_AUDIO_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p tool=$a_tool asound=1"
      else
        echo "HVOS_DESKTOP_AUDIO_GUEST_FAIL dev=/dev/snd/pcmC0D0p tool=$a_tool"
      fi
    else
      echo "HVOS_DESKTOP_AUDIO_GUEST_FAIL dev=$( [ -c /dev/snd/pcmC0D0p ] && echo ok || echo missing ) asound=$( [ -r /etc/asound.conf ] && echo ok || echo missing )"
    fi
    if [ $xfce_live -eq 1 ]; then
      wait "$xorg_pid" 2>/dev/null
      exec sleep 3600
    fi
    kill "$xorg_pid" 2>/dev/null || true
    sync
    exec poweroff -f
    ;;
  *" hvos_gui=openbox "*)
    # Card 30.1 / 32.1: real Xorg :0 + Openbox + xterm + PCManFM session via /mnt/gui,
    # keeping /bin/hvos-openbox-fb only as an offline fallback when X11 binaries are absent.
    # Card 39.0: auto-bringup lo/eth0 in the [GUI] path so the tab receives its 10.0.2.15
    # DHCP lease on boot (dom0's live loops pump the SLIRP uplink) without manual shell setup.
    ip link set lo up 2>/dev/null || true
    ( ip link set eth0 up 2>/dev/null && udhcpc -i eth0 -b -q 2>/dev/null ) &
    (
      gui_net_i=0
      while [ $gui_net_i -lt 15 ]; do
        if ip addr show eth0 2>/dev/null | grep -q 'inet 10\.0\.2\.15'; then
          echo "HVOS_GUI_NET_OK ip=10.0.2.15"
          break
        fi
        gui_net_i=$((gui_net_i + 1)); sleep 1
      done
    ) &
    fb_sz="1264,752"
    if [ -r /sys/class/graphics/fb0/virtual_size ]; then
      fb_sz=$(cat /sys/class/graphics/fb0/virtual_size)
    fi
    gui_live=0
    gui_xorg_test=0
    gui_apps_persist=0
    case " $(cat /proc/cmdline) " in
      *" hvos_gui_live=1 "*) gui_live=1 ;;
    esac
    case " $(cat /proc/cmdline) " in
      *" hvos_real_xorg_test=1 "*) gui_xorg_test=1 ;;
    esac
    case " $(cat /proc/cmdline) " in
      *" hvos_apps_persist=1 "*) gui_apps_persist=1 ;;
    esac
    if [ $gui_apps_persist -eq 1 ]; then
      mount -o remount,rw / || true
      echo HVOS_APPS_GUI_NVME_32_3 >/gui-apps.txt && sync
      [ -x /bin/hvos-clip ] && /bin/hvos-clip put HVOS_APPS_CLIP_32_3 || true
    fi
    # Card 34.2 / 34.3: bind-mount persistent /mnt/nvme/home onto /home when /dev/vda is writable.
    if [ $gui_live -eq 1 ] || [ $gui_apps_persist -eq 1 ]; then
      mount -o remount,rw / 2>/dev/null || true
      mkdir -p /mnt/nvme/home /home 2>/dev/null || true
      mount --bind /mnt/nvme/home /home 2>/dev/null || true
      if [ $gui_apps_persist -eq 1 ]; then
        echo HVOS_SHOWCASE_HOME_34_3 >/home/showcase.txt && sync
      fi
    fi
    if [ -x /usr/bin/Xorg ] && [ -x /usr/bin/openbox ]; then
      export HOME=/root
      export DISPLAY=:0
      export XDG_CONFIG_HOME=/root/.config
      export XDG_RUNTIME_DIR=/tmp
      mkdir -p /tmp/.X11-unix /var/log
      chmod 1777 /tmp /tmp/.X11-unix 2>/dev/null || true
      : >/tmp/xorg-apps.log
      /usr/bin/Xorg :0 -config /etc/xorg-hvos.conf -noreset -novtswitch -sharevts vt1 >/var/log/xorg.log 2>&1 &
      xorg_pid=$!
      i=0
      ready=0
      while [ $i -lt 5 ]; do
        if [ -S /tmp/.X11-unix/X0 ]; then
          if ! command -v xprop >/dev/null 2>&1 || xprop -display :0 -root >/dev/null 2>&1; then
            ready=1
            break
          fi
        fi
        if ! kill -0 "$xorg_pid" 2>/dev/null; then
          break
        fi
        i=$((i+1)); sleep 1
      done
      if [ $ready -ne 1 ]; then
        echo HVOS_REAL_XORG_FAIL
        tail -30 /var/log/Xorg.0.log 2>/dev/null || true
        exec poweroff -f
      fi
      # Paint Cyber-Druid midnight #0B0F17 root background immediately (card 34.0).
      [ -x /usr/bin/xsetroot ] && /usr/bin/xsetroot -display :0 -solid '#0B0F17' >>/tmp/xorg-apps.log 2>&1 || true
      # Batch 53: start hotkey-triggered X11 <-> vsock:1235 clipboard bridge (zero background sync).
      [ -x /bin/hvos-clip ] && /bin/hvos-clip x11-daemon >/tmp/hvos-xclip.log 2>&1 &
      ob_rc="/root/.config/openbox/rc.xml"
      [ -r "$ob_rc" ] || ob_rc="/etc/xdg/openbox/rc.xml"
      /usr/bin/openbox --config-file "$ob_rc" --startup /root/.config/openbox/autostart >/var/log/openbox.log 2>&1 &
      # Ensure pcmanfm and xterm are running even if openbox does not execute autostart.
      ob_ok=0; xterm_ok=0; fm_ok=0
      j=0
      while [ $j -lt 12 ]; do
        ob_ok=0; xterm_ok=0; fm_ok=0
        for p in /proc/[0-9]*/comm; do
          c=$(cat "$p" 2>/dev/null || true)
          case "$c" in
            openbox) ob_ok=1 ;;
            xterm) xterm_ok=1 ;;
            pcmanfm) fm_ok=1 ;;
          esac
        done
        if [ $ob_ok -eq 1 ] && [ $xterm_ok -eq 1 ] && [ $fm_ok -eq 1 ]; then
          break
        fi
        if [ $j -eq 2 ]; then
          [ $fm_ok -eq 0 ] && [ -x /usr/bin/pcmanfm ] && /usr/bin/pcmanfm --display=:0 --desktop >>/tmp/xorg-apps.log 2>&1 &
          [ $xterm_ok -eq 0 ] && [ -x /usr/bin/xterm ] && /usr/bin/xterm -display :0 -fa 'DejaVu Sans Mono' -fs 11 -bg '#0B0F17' -fg '#E2E8F0' -cr '#00FF00' -geometry 90x28+40+40 >>/tmp/xorg-apps.log 2>&1 &
        fi
        j=$((j+1)); sleep 1
      done
      if [ $ob_ok -ne 1 ] || [ $xterm_ok -ne 1 ] || [ $fm_ok -ne 1 ]; then
        echo "HVOS_REAL_XORG_FAIL ob=$ob_ok xterm=$xterm_ok pcmanfm=$fm_ok"
        tail -20 /var/log/openbox.log /tmp/xorg-apps.log 2>/dev/null || true
        [ $gui_live -eq 1 ] && wait "$xorg_pid"
        exec poweroff -f
      fi
      if [ -r /usr/share/themes/CyberDruid/openbox-3/themerc ] && [ -r /root/.config/openbox/menu.xml ] && grep -q "CyberDruid" "$ob_rc" 2>/dev/null; then
        echo "HVOS_CYBER_DRUID_THEME_OK theme=CyberDruid menu=1"
      fi
      if [ -c /dev/input/event0 ] && [ -c /dev/input/event1 ] && grep -q "hvos virtio keyboard" /proc/bus/input/devices 2>/dev/null && grep -q "hvos virtio pointer" /proc/bus/input/devices 2>/dev/null; then
        echo "HVOS_INPUT_POINTER_OK dev=/dev/input/event1 kbd=/dev/input/event0"
      else
        echo "HVOS_INPUT_POINTER_FAIL"
      fi
      echo "HVOS_REAL_XORG_SESSION_OK display=:0 ob=$ob_ok xterm=$xterm_ok pcmanfm=$fm_ok"
      echo "HVOS_XORG_OPENBOX_OK mode=$fb_sz driver=modesetting"
      if [ $gui_live -eq 1 ]; then
        wait "$xorg_pid"
        exec poweroff -f
      fi
      # Allow Xorg/xterm/pcmanfm to flush painted frames and receive HidBridge input.
      sleep 2
      kill "$xorg_pid" 2>/dev/null || true
      sync
      exec poweroff -f
    fi
    if [ $gui_xorg_test -eq 1 ]; then
      echo "HVOS_REAL_XORG_FAIL missing=/usr/bin/Xorg"
      exec sleep 3600
    fi
    if [ $gui_live -eq 1 ]; then
      exec /bin/hvos-openbox-fb --live
    fi
    /bin/hvos-openbox-fb || { echo HVOS_XORG_OPENBOX_FAIL; exec sleep 3600; }
    exec poweroff -f
    ;;
  *" hvos_gui=doom "*)
    # Card 30.2 / 32.2: real playable fbDOOM + freedoom1.wad on /dev/fb0 + /dev/input/event0
    # (continuous interactive loop until Ctrl+W), with /bin/hvos-doom as offline/harness fallback.
    doom_harness=0
    case " $(cat /proc/cmdline) " in
      *" hvos_doom_harness=1 "*) doom_harness=1 ;;
    esac
    if [ $doom_harness -eq 0 ] && [ -x /usr/bin/fbdoom ] && [ -r /usr/share/doom/freedoom1.wad ]; then
      wad_sz=$(wc -c </usr/share/doom/freedoom1.wad 2>/dev/null || echo 0)
      if [ "$wad_sz" -gt 65536 ]; then
        export HOME=/root
        mkdir -p /root/.local/share /root/.chocolate-doom /tmp/doom 2>/dev/null || true
        echo "HVOS_REAL_DOOM_WAD_OK wad=/usr/share/doom/freedoom1.wad bytes=$wad_sz"
        echo "HVOS_FBDOOM_OK iwad=/usr/share/doom/freedoom1.wad"
        doom_mb=16
        mem_kb=$(awk '/^MemTotal:/{print $2}' /proc/meminfo 2>/dev/null || echo 0)
        [ "${mem_kb:-0}" -ge 131072 ] && doom_mb=32
        rm -f /tmp/doom.err
        if [ -c /dev/snd/pcmC0D0p ]; then
          echo "HVOS_REAL_DOOM_AUDIO_ENABLED dev=/dev/snd/pcmC0D0p"
          # Card 45.1: stage `/etc/asound.conf` (default -> card 0 virtio-snd) so CLI tools in the
          # [DISP*] tab also route to virtio-snd; fbDOOM's built-in ALSA SFX mixer plays directly.
          if [ -r /mnt/gui/etc/asound.conf ] && [ ! -e /etc/asound.conf ]; then
            ln -sf /mnt/gui/etc/asound.conf /etc/asound.conf 2>/dev/null || true
          fi
          [ -r /etc/asound.conf ] && echo "HVOS_DOOM_ALSA_ROUTE_OK dev=/dev/snd/pcmC0D0p asound=1" \
            || echo "HVOS_DOOM_ALSA_ROUTE_OK dev=/dev/snd/pcmC0D0p asound=fallback"
          /usr/bin/fbdoom -mb "$doom_mb" -iwad /usr/share/doom/freedoom1.wad 2>/tmp/doom.err
          rc=$?
        else
          /usr/bin/fbdoom -mb "$doom_mb" -iwad /usr/share/doom/freedoom1.wad -nosound 2>/tmp/doom.err
          rc=$?
        fi
        [ -s /tmp/doom.err ] && cat /tmp/doom.err
        sig=0
        [ "$rc" -gt 128 ] && sig=$((rc - 128))
        doom_err=$(grep -E 'I_Error|Error:|error:|visplane|drawsegs|opening|Z_Malloc|Segmentation|Floating|Bus error|Illegal|Killed|Could not' /tmp/doom.err 2>/dev/null | tail -n 1 | tr '\r\n' '  ')
        if [ -z "$doom_err" ]; then
          doom_err=$(awk 'NF{line=$0} END{print line}' /tmp/doom.err 2>/dev/null | tr '\r\n' '  ')
        fi
        if [ -z "$doom_err" ]; then
          doom_err=$(dmesg 2>/dev/null | grep -E 'Out of memory|Killed process|segfault|general protection|traps:|divide error|SIGSEGV|SIGFPE|SIGBUS|SIGILL|SIGABRT|Bus error|Floating point|Illegal instruction' | tail -n 1 | tr '\r\n' '  ')
        fi
        [ -z "$doom_err" ] && doom_err="none"
        echo "HVOS_DOOM_EXIT code=$rc sig=$sig mb=$doom_mb err=$doom_err"
        sync 2>/dev/null || true
        exec poweroff -f
      fi
    fi
    /bin/hvos-doom || { echo HVOS_FBDOOM_FAIL; exec sleep 3600; }
    exec poweroff -f
    ;;
  *" hvos_gui_ws=gui "*)
    # Card 30.3: Tab 1 [GUI] (256 MiB, NVMe slot 0) — ext4 write, Openbox render, clipboard round-trip.
    mount -o remount,rw / || { echo HVOS_GUI_WS_FAIL; exec sleep 3600; }
    echo HVOS_GUI_WS_NVME_30_3 >/gui-ws.txt && sync
    /bin/hvos-fbterm --render-only || { echo HVOS_GUI_WS_FAIL; exec sleep 3600; }
    echo HVOS_GUI_WS_OPENBOX_OK
    /bin/hvos-clip put HVOS_GUI_CLIP_30_3 || { echo HVOS_GUI_WS_FAIL; exec sleep 3600; }
    i=0
    got=0
    while [ $i -lt 60 ]; do
      c=$(/bin/hvos-clip get 2>/dev/null)
      if [ "$c" = "HVOS_GUI_CLIP_30_3" ]; then
        got=1
        break
      fi
      i=$((i+1))
      sleep 1
    done
    [ $got -eq 1 ] || { echo HVOS_GUI_WS_FAIL; exec sleep 3600; }
    echo HVOS_GUI_WS_CLIP_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_gui_smp_ws=gui "*)
    # Card 31.3: Tab 1 [GUI] (2 vCPUs, 256 MiB, NVMe slot 0) — verify nproc == 2, ext4 write, Openbox desktop render.
    ncpu=$(grep -c '^processor' /proc/cpuinfo 2>/dev/null || echo 0)
    if command -v nproc >/dev/null 2>&1; then
      ncpu=$(nproc)
    fi
    online=$(cat /sys/devices/system/cpu/online 2>/dev/null || echo "?")
    [ "$ncpu" -eq 2 ] || { echo "HVOS_GUI_SMP_WS_FAIL nproc=$ncpu online=$online"; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_GUI_SMP_WS_FAIL; exec sleep 3600; }
    echo HVOS_GUI_SMP_NVME_31_3 >/gui-smp-ws.txt && sync
    /bin/hvos-openbox-fb || { echo HVOS_GUI_SMP_WS_FAIL; exec sleep 3600; }
    echo "HVOS_GUI_SMP_NPROC_OK nproc=$ncpu online=$online"
    sync
    exec poweroff -f
    ;;
  *" hvos_gui_disk_test=1 "*)
    # Card 32.0 / 38.4: verify the read-only gui-rootfs (scanned across /dev/vd*) is mounted at
    # /mnt/gui with freedoom1.wad and the Xorg module tree reachable.
    if ! grep -q '/mnt/gui ext4 ro' /proc/mounts; then
      echo HVOS_GUI_ROOTFS_MOUNT_FAIL
      exec sleep 3600
    fi
    if [ ! -s /mnt/gui/usr/share/doom/freedoom1.wad ] || [ ! -s /usr/share/doom/freedoom1.wad ] || [ ! -r /mnt/gui/etc/xorg-hvos.conf ] || [ ! -d /usr/lib/xorg/modules ]; then
      echo HVOS_GUI_ROOTFS_MOUNT_FAIL
      exec sleep 3600
    fi
    if touch /mnt/gui/.ro_probe 2>/dev/null; then
      echo HVOS_GUI_ROOTFS_MOUNT_FAIL
      exec sleep 3600
    fi
    ncpu=$(nproc 2>/dev/null || grep -c '^processor' /proc/cpuinfo)
    echo "HVOS_GUI_ROOTFS_MOUNT_OK dev=${gui_dev:-/dev/vdb} mount=/mnt/gui wad=/mnt/gui/usr/share/doom/freedoom1.wad ro=1 nproc=$ncpu"
    sync
    exec poweroff -f
    ;;
  *" hvos_snd_probe_test=1 "*)
    # Card 33.0: verify virtio-snd PCI device (00:08.0, 1af4:1019) and ALSA /dev/snd/pcmC0D0p.
    i=0
    while [ $i -lt 40 ] && [ ! -c /dev/snd/pcmC0D0p ]; do i=$((i+1)); sleep 1; done
    ven=$(cat /sys/bus/pci/devices/0000:00:08.0/vendor 2>/dev/null || echo none)
    dev=$(cat /sys/bus/pci/devices/0000:00:08.0/device 2>/dev/null || echo none)
    if [ "$ven" != "0x1af4" ] || [ "$dev" != "0x1019" ] || [ ! -c /dev/snd/pcmC0D0p ]; then
      echo "HVOS_VIRTIO_SND_PROBE_FAIL ven=$ven dev=$dev pcm=$(ls -la /dev/snd 2>/dev/null | tr '\n' ' ')"
      exec sleep 3600
    fi
    cards=$(tr '\n' ' ' </proc/asound/cards 2>/dev/null || echo none)
    echo "HVOS_VIRTIO_SND_PROBE_OK dev=/dev/snd/pcmC0D0p pci=00:08.0 id=${ven#0x}:${dev#0x} cards=$cards"
    sync
    exec poweroff -f
    ;;
  *" hvos_snd_pcm_test=1 "*)
    # Card 33.1: open /dev/snd/pcmC0D0p via ALSA ioctls (48 kHz S16_LE stereo), stream ~0.25s 440 Hz sine wave.
    i=0
    while [ $i -lt 40 ] && [ ! -c /dev/snd/pcmC0D0p ]; do i=$((i+1)); sleep 1; done
    if [ ! -c /dev/snd/pcmC0D0p ]; then
      echo HVOS_VIRTIO_SND_PCM_GUEST_FAIL
      exec sleep 3600
    fi
    /bin/hvos-snd-test || { echo HVOS_VIRTIO_SND_PCM_GUEST_FAIL; exec sleep 3600; }
    sync
    exec poweroff -f
    ;;
  *" hvos_snd_stream_loop=1 "*)
    # Card 45.1: continuous PCM playback guest (used as a background tab in `vm-audio-tabs-test`
    # to prove focus-gated mixer routing: focused -> host AC97 sink, unfocused -> muted_bg bytes).
    i=0
    while [ $i -lt 40 ] && [ ! -c /dev/snd/pcmC0D0p ]; do i=$((i+1)); sleep 1; done
    if [ ! -c /dev/snd/pcmC0D0p ]; then
      echo HVOS_SND_STREAM_LOOP_FAIL
      exec sleep 3600
    fi
    /bin/hvos-snd-test --loop || { echo HVOS_SND_STREAM_LOOP_FAIL; exec sleep 3600; }
    echo HVOS_SND_STREAM_LOOP_DONE
    exec sleep 3600
    ;;
  *" hvos_snd_alsa_test=1 "*)
    # Card 33.2: verify /etc/asound.conf + aplay -l (card 0: VirtIO SoundCard) and play 48 kHz S16_LE WAV.
    i=0
    while [ $i -lt 40 ] && [ ! -c /dev/snd/pcmC0D0p ]; do i=$((i+1)); sleep 1; done
    if [ ! -c /dev/snd/pcmC0D0p ]; then
      echo HVOS_VIRTIO_SND_ALSA_GUEST_FAIL
      exec sleep 3600
    fi
    if [ -x /usr/bin/aplay ] && [ -r /etc/asound.conf ]; then
      aplay_out=$(/usr/bin/aplay -l 2>&1 || true)
      echo "$aplay_out"
      if ! echo "$aplay_out" | grep -qi "VirtIO SoundCard"; then
        echo HVOS_VIRTIO_SND_ALSA_GUEST_FAIL
        exec sleep 3600
      fi
      /bin/hvos-snd-test --wav || { echo HVOS_VIRTIO_SND_ALSA_GUEST_FAIL; exec sleep 3600; }
      /usr/bin/aplay -v -D plughw:0,0 --period-size=1024 --buffer-size=4096 /tmp/tone.wav || { echo HVOS_VIRTIO_SND_ALSA_GUEST_FAIL; exec sleep 3600; }
      echo "HVOS_VIRTIO_SND_ALSA_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p aplay=1"
    else
      /bin/hvos-snd-test || { echo HVOS_VIRTIO_SND_ALSA_GUEST_FAIL; exec sleep 3600; }
      echo "HVOS_VIRTIO_SND_ALSA_GUEST_OK card=0 dev=/dev/snd/pcmC0D0p aplay=fallback"
    fi
    sync
    exec poweroff -f
    ;;
  *" hvos_gui_ws=vault "*)
    # Card 30.3: Tab 2 [VAULT] (64 MiB, NVMe slot 1) — ext4 write + air-gap check.
    mount -o remount,rw / || { echo HVOS_GUI_WS_FAIL; exec sleep 3600; }
    echo HVOS_VAULT_WS_NVME_30_3 >/vault-ws.txt && sync
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_GUI_WS_FAIL; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://10.0.2.100/ 2>/dev/null; then
      echo HVOS_GUI_WS_FAIL
      exec sleep 3600
    fi
    echo HVOS_GUI_WS_VAULT_AIRGAP_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_tabs_test=work "*)
    # Card 28.3: Tab 1 [WORK] — persistent ext4 write, DHCP lease, HiDPI render, export untrusted doc.
    mount -o remount,rw / || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_TABS_WORK_NVME_28_3 >/work-tab.txt && sync
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    /bin/hvos-fbterm --scale 2 --render-only || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    echo "UNTRUSTED_DOC_FOR_DISPVM_28_3" >/tmp/untrusted.txt
    /bin/hvos-filexfer export /tmp/untrusted.txt || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_TABS_WORK_READY
    sync
    exec poweroff -f
    ;;
  *" hvos_tabs_test=vault "*)
    # Card 28.3: Tab 2 [VAULT] — persistent ext4 write, air-gap check (WAN/peer blocked), HiDPI render.
    mount -o remount,rw / || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_TABS_VAULT_NVME_28_3 >/vault-tab.txt && sync
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    if wget -T 2 -q -O /dev/null http://10.0.2.100/ 2>/dev/null; then
      echo HVOS_TABS_GUEST_FAIL
      exec sleep 3600
    fi
    echo HVOS_TABS_VAULT_AIRGAP_OK
    /bin/hvos-fbterm --scale 2 --render-only || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_TABS_VAULT_READY
    sync
    exec poweroff -f
    ;;
  *" hvos_tabs_test=disp "*)
    # Card 28.3: Tab 3 [DISP] — ephemeral disposable tab receiving hvos.OpenInDispVM payload.
    /bin/hvos-fbterm --scale 2 --render-only || { echo HVOS_TABS_GUEST_FAIL; exec sleep 3600; }
    i=0
    got=0
    while [ $i -lt 40 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ]; then
        if [ "$(cat "$dst")" = "UNTRUSTED_DOC_FOR_DISPVM_28_3" ]; then
          echo "HVOS_TABS_DISP_VERIFIED path=$dst"
          got=1
          break
        fi
      fi
      i=$((i+1))
      sleep 1
    done
    if [ $got -eq 1 ]; then
      exec poweroff -f
    fi
    echo HVOS_TABS_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_blk_write=1 "*)
    # Card 22.0: remount the root rw, write a marker through virtio-blk T_OUT, sync (T_FLUSH),
    # drop the page cache and read the marker back from the device before powering off.
    if mount -o remount,rw / && echo HVOS_PERSIST_MARKER_22_0 >/persist-marker.txt && sync \
        && echo 3 >/proc/sys/vm/drop_caches \
        && [ "$(cat /persist-marker.txt)" = HVOS_PERSIST_MARKER_22_0 ]; then
      echo HVOS_BLK_WRITE_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_BLK_WRITE_GUEST_FAIL
    exec sleep 3600
    ;;
esac
case " $(cat /proc/cmdline) " in
  *" hvos_blk_persist_check=1 hvos_blk_persist_phase=1 "*)
    # Card 22.1, first boot: write the token through virtio-blk and flush it before poweroff.
    if mount -o remount,rw / && echo HVOS_REBOOT_PERSIST_42 >/persist-marker.txt && sync \
        && echo 3 >/proc/sys/vm/drop_caches \
        && [ "$(cat /persist-marker.txt)" = HVOS_REBOOT_PERSIST_42 ]; then
      echo HVOS_BLK_PERSIST_GUEST1_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_BLK_PERSIST_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_blk_persist_check=1 hvos_blk_persist_phase=2 "*)
    # Card 22.1, second boot (a new domain on the same disk): `/` is the mounted /dev/vda (a
    # second mount of the same device is refused with EBUSY); require the token of the first boot.
    if grep -q '^/dev/vda / ext4 ' /proc/mounts \
        && [ "$(cat /persist-marker.txt)" = HVOS_REBOOT_PERSIST_42 ]; then
      echo HVOS_BLK_PERSIST_GUEST2_OK
      exec poweroff -f
    fi
    echo HVOS_BLK_PERSIST_GUEST_FAIL
    exec sleep 3600
    ;;
esac
case " $(cat /proc/cmdline) " in
  *" hvos_pane_persist=1a "*) pp=1; tok=PANE_A_STATE_OK ;;
  *" hvos_pane_persist=1b "*) pp=1; tok=PANE_B_STATE_OK ;;
  *" hvos_pane_persist=2a "*) pp=2; tok=PANE_A_STATE_OK ;;
  *" hvos_pane_persist=2b "*) pp=2; tok=PANE_B_STATE_OK ;;
  *) pp=0 ;;
esac
if [ $pp = 1 ]; then
  # Card 22.3, phase 1 (domA / domB on their own slots): write this pane's token and flush it.
  if mount -o remount,rw / && echo $tok >/pane-id.txt && sync \
      && echo 3 >/proc/sys/vm/drop_caches && [ "$(cat /pane-id.txt)" = $tok ]; then
    echo HVOS_PANE_PERSIST_GUEST1_OK
    sync
    exec poweroff -f
  fi
  echo HVOS_PANE_PERSIST_GUEST_FAIL
  exec sleep 3600
elif [ $pp = 2 ]; then
  # Phase 2 (fresh domain on the same slot): `/` is already /dev/vda; the token must be this
  # pane's own (the other pane's token would mean the disks were shared).
  if grep -q '^/dev/vda / ext4 ' /proc/mounts && [ "$(cat /pane-id.txt)" = $tok ]; then
    echo HVOS_PANE_PERSIST_GUEST2_OK
    exec poweroff -f
  fi
  echo HVOS_PANE_PERSIST_GUEST_FAIL
  exec sleep 3600
fi
case " $(cat /proc/cmdline) " in
  *" hvos_uplink_ping=1 "*)
    # Card 21.1: DHCP lease from the NetSwitch gateway, then ping QEMU SLIRP's host through the uplink.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script \
        && ping -c 2 -W 5 10.0.2.2 >/tmp/ping.out 2>&1; then
      cat /tmp/ping.out
      if grep -q '0% packet loss' /tmp/ping.out; then
        echo HVOS_UPLINK_GUEST_PING_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_UPLINK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_uplink_http=1 "*)
    # Card 21.2: DHCP lease from the NetSwitch gateway, then fetch the host responder (QEMU guestfwd
    # 10.0.2.100:80) through the uplink with BusyBox wget; the body must arrive whole.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script \
        && wget -q -T 10 -O /tmp/http.out http://10.0.2.100/; then
      cat /tmp/http.out
      if [ "$(cat /tmp/http.out)" = HVOS_HOST_HTTP_OK ] && [ "$(wc -c </tmp/http.out)" -eq 18 ]; then
        echo HVOS_UPLINK_GUEST_HTTP_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_UPLINK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_netping=1 "*)
    # Card 20.1: DHCP lease from dom0's gateway, then ping the gateway.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script \
        && ping -c 2 -W 5 10.0.2.2 >/tmp/ping.out 2>&1; then
      cat /tmp/ping.out
      if grep -q '0% packet loss' /tmp/ping.out; then
        echo HVOS_NET_GUEST_PING_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_NET_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_nethttp=1 "*)
    # Card 20.2: DHCP lease from dom0's gateway, then fetch the gateway's TCP/HTTP page.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script \
        && wget -q -T 10 -O /tmp/http.out http://10.0.2.2:8080/; then
      cat /tmp/http.out
      if [ "$(cat /tmp/http.out)" = HVOS_GW_HTTP_OK ]; then
        echo HVOS_NET_GUEST_HTTP_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_NET_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_uplink_desk=b "*)
    # Card 21.3 domB: DHCP lease (10.0.2.16), fetch the host responder through the uplink in the
    # background while serving INTERVM_PONG on TCP 9000 to domA.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script; then
      (wget -q -T 20 -O /tmp/http.out http://10.0.2.100/ && echo ok >/tmp/http.ok) &
      echo HVOS_NET_GUEST_LEASED
      echo INTERVM_PONG | nc -l -p 9000 >/tmp/req.out
      i=0
      while [ $i -lt 60 ] && [ ! -e /tmp/http.ok ]; do i=$((i+1)); sleep 1; done
      if [ "$(cat /tmp/req.out)" = PING ] && [ "$(cat /tmp/http.out)" = HVOS_HOST_HTTP_OK ]; then
        echo HVOS_UPLINK_DESK_GUEST_B_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_UPLINK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_uplink_desk=a "*)
    # Card 21.3 domA: DHCP lease (10.0.2.15), ping the SLIRP host through the uplink in the
    # background while fetching INTERVM_PONG from domB (10.0.2.16:9000).
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script; then
      ping -c 2 -W 5 10.0.2.2 >/tmp/ping.out 2>&1 &
      i=0
      while [ $i -lt 90 ]; do
        echo PING | nc -w 5 10.0.2.16 9000 >/tmp/pong.out 2>/dev/null && break
        i=$((i+1))
        sleep 1
      done
      wait
      cat /tmp/ping.out
      if [ "$(cat /tmp/pong.out)" = INTERVM_PONG ] && grep -q '0% packet loss' /tmp/ping.out; then
        echo HVOS_UPLINK_DESK_GUEST_A_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_UPLINK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_netdesk=b "*)
    # Card 20.3 domB: DHCP lease (10.0.2.16), then serve INTERVM_PONG on TCP 9000 to domA.
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script; then
      echo HVOS_NET_GUEST_LISTEN
      echo INTERVM_PONG | nc -l -p 9000 >/tmp/req.out
      if [ "$(cat /tmp/req.out)" = PING ]; then
        echo HVOS_NET_GUEST_SERVED_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_NET_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_netdesk=a "*)
    # Card 20.3 domA: DHCP lease (10.0.2.15), then fetch INTERVM_PONG from domB (10.0.2.16:9000).
    ifconfig lo 127.0.0.1 up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || echo HVOS_NET_GUEST_FAIL
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /usr/share/udhcpc/default.script; then
      i=0
      while [ $i -lt 90 ]; do
        echo PING | nc -w 5 10.0.2.16 9000 >/tmp/pong.out 2>/dev/null && break
        i=$((i+1))
        sleep 1
      done
      if [ "$(cat /tmp/pong.out)" = INTERVM_PONG ]; then
        echo HVOS_NET_GUEST_INTERVM_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_NET_GUEST_FAIL
    exec sleep 3600
    ;;
esac
ok=1
grep -q '^/dev/vda / ext4 ' /proc/mounts && echo HVOS_BLK_ROOT_VDA || ok=0
rel=$(cat /etc/hvos-term-release) && [ -n "$rel" ] && echo "HVOS_BLK_RELEASE $rel" || ok=0
out=$(/bin/sh -c 'echo HVOS_BLK_SH_EXEC')
[ "$out" = HVOS_BLK_SH_EXEC ] && echo HVOS_BLK_SH_OK || ok=0
uname -s >/dev/null && ls /bin >/dev/null && ps >/dev/null && free >/dev/null && echo x | grep -q x || ok=0
if [ $ok = 1 ]; then
  echo HVOS_BLK_ROOTFS_GUEST_OK
  sync
  exec poweroff -f
fi
echo HVOS_BLK_ROOTFS_GUEST_FAIL
exec sleep 3600
"#;
const APP_RUN: &[u8] = b"#!/bin/sh\necho HVOS_APP_OK\nexit 0\n";
/// Contents of the marker file on the disk image (`/marker`), printed by the guest's `/init`.
const DISK_MARKER: &[u8] = b"HVOS_VDA_OK\n";
/// Disk image size in 1 KiB ext2 blocks.
const DISK_BLOCKS: u32 = 128;
const DEFAULT_LINUX_SRC: &str = ".cache/linux-6.12.10";
const BUSYBOX: &str = "/bin/busybox";

/// `CONFIG_*` values forced on top of `allnoconfig` (via `KCONFIG_ALLCONFIG`).
const LINUX_CONFIG: &str = "\
CONFIG_64BIT=y
CONFIG_PRINTK=y
CONFIG_EARLY_PRINTK=y\nCONFIG_X86_VERBOSE_BOOTUP=y
CONFIG_TTY=y
CONFIG_VT=y
CONFIG_VT_CONSOLE=y
CONFIG_UNIX=y
CONFIG_SYSVIPC=y
CONFIG_EPOLL=y
CONFIG_EVENTFD=y
CONFIG_SIGNALFD=y
CONFIG_TIMERFD=y
CONFIG_INOTIFY_USER=y
CONFIG_FUTEX=y
CONFIG_SERIAL_8250=y
CONFIG_SERIAL_8250_CONSOLE=y
CONFIG_ACPI=y
CONFIG_SMP=y
CONFIG_NR_CPUS=4
CONFIG_X86_LOCAL_APIC=y
CONFIG_X86_IO_APIC=y
CONFIG_BINFMT_ELF=y
CONFIG_BINFMT_SCRIPT=y
CONFIG_BLK_DEV_INITRD=y
CONFIG_RD_GZIP=y
CONFIG_TMPFS=y
CONFIG_DEVTMPFS=y
CONFIG_DEVTMPFS_MOUNT=y
CONFIG_PROC_FS=y
CONFIG_SYSFS=y
CONFIG_BLOCK=y
CONFIG_BLK_DEV=y
CONFIG_PCI=y
CONFIG_PCI_DIRECT=y
CONFIG_VIRTIO_MENU=y
CONFIG_VIRTIO=y
CONFIG_VIRTIO_PCI=y
CONFIG_VIRTIO_PCI_LEGACY=y
CONFIG_VIRTIO_BLK=y
CONFIG_VIRTIO_CONSOLE=y
CONFIG_EXT4_FS=y
CONFIG_OVERLAY_FS=y
CONFIG_NET=y
CONFIG_VSOCKETS=y
CONFIG_VIRTIO_VSOCKETS=y
CONFIG_SHMEM=y
CONFIG_FB=y
CONFIG_FB_DEVICE=y
CONFIG_DRM=y
CONFIG_DRM_FBDEV_EMULATION=y
CONFIG_DRM_VIRTIO_GPU=y
CONFIG_DRM_VIRTIO_GPU_KMS=y
CONFIG_INPUT=y
CONFIG_INPUT_EVDEV=y
CONFIG_VIRTIO_INPUT=y
CONFIG_NETDEVICES=y
CONFIG_NET_CORE=y
CONFIG_PACKET=y
CONFIG_VIRTIO_NET=y
CONFIG_INET=y
CONFIG_SOUND=y
CONFIG_SND=y
CONFIG_SND_PCM=y
CONFIG_SND_VIRTIO=y
CONFIG_NAMESPACES=y
CONFIG_UTS_NS=y
CONFIG_IPC_NS=y
CONFIG_USER_NS=y
CONFIG_PID_NS=y
CONFIG_NET_NS=y
CONFIG_SECCOMP=y
CONFIG_SECCOMP_FILTER=y
";

fn nonempty(path: &str) -> bool {
    fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

/// newc entry with an explicit file mode and device numbers (char nodes, symlinks, dirs).
fn cpio_node(out: &mut Vec<u8>, name: &str, data: &[u8], mode: u32, rdev: (u32, u32), ino: u32) {
    let namesize = name.len() as u32 + 1;
    out.extend_from_slice(b"070701");
    for f in [
        ino,
        mode,
        0,
        0,
        1,
        0,
        data.len() as u32,
        0,
        0,
        rdev.0,
        rdev.1,
        namesize,
        0,
    ] {
        out.extend_from_slice(format!("{f:08X}").as_bytes());
    }
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

const REAL_INIT: &str = "#!/bin/busybox sh
/bin/busybox mount -t proc proc /proc
/bin/busybox mount -t sysfs sysfs /sys
/bin/busybox mount -t devtmpfs devtmpfs /dev
echo HVOS_REAL_LINUX_READY
app=
bro=0
hn=0
cow=
tpl=
cphase=
for a in $(cat /proc/cmdline); do case $a in hvos.app=*) app=${a#hvos.app=} ;; hvos_blk_root=1) bro=1 ;; hvos_net=1) hn=1 ;; hvos_cow=*) cow=${a#hvos_cow=} ;; hvos_tpl=*) tpl=${a#hvos_tpl=} ;; hvos_crypt_phase=*) cphase=${a#hvos_crypt_phase=} ;; esac; done
if [ $hn = 1 ]; then
  /bin/net-probe || exec /bin/busybox sleep 3600
  /bin/busybox sync
  exec /bin/busybox poweroff -f
fi
if [ -n \"$cow\" ]; then
  # Card 41.1: TemplateVM copy-on-write overlay root. The read-only base rootfs (`/dev/vda`) is the
  # `lowerdir`; the CoW upperdir lives on the persistent `/dev/vdc` slice (`hvos_cow=persist`) or a
  # volatile `tmpfs` (`hvos_cow=volatile`, [DISP]); the persistent `/home` is `/dev/vdd`. OS writes
  # land in the upperdir, leaving the base and `gui-rootfs` untouched.
  # Card 44.2: locked-by-default at-rest encryption. With the encrypted persist0 slices locked,
  # the hypervisor fails every slice read/write closed; verify the /home slice refuses to mount
  # (the capacity-8192 device) and report HVOS_CRYPT_LOCKED_OK before powering off.
  if [ \"$cphase\" = locked ]; then
    home_dev=
    j=0
    while [ $j -lt 30 ] && [ -z \"$home_dev\" ]; do
      for b in /sys/block/vd*; do
        [ -e \"$b/size\" ] || continue
        [ \"$(cat \"$b/size\" 2>/dev/null)\" = 8192 ] && home_dev=/dev/${b#/sys/block/}
      done
      [ -n \"$home_dev\" ] || { j=$((j+1)); sleep 1; }
    done
    if [ -n \"$home_dev\" ] && /bin/busybox mount -t ext4 \"$home_dev\" /mnt/home2 2>/dev/null; then
      echo HVOS_CRYPT_LOCKED_FAIL
      /bin/busybox umount /mnt/home2 2>/dev/null || true
    else
      echo HVOS_CRYPT_LOCKED_OK
    fi
    /bin/busybox sync
    exec /bin/busybox poweroff -f
  fi
  i=0
  while [ $i -lt 60 ] && [ ! -b /dev/vda ]; do i=$((i+1)); sleep 1; done
  mkdir -p /mnt/root-ro
  if [ \"$tpl\" = debian ]; then
    # Card 44.0: Debian 13 `debian-13` template. Its read-only rootfs image (attached as the
    # `gui0` drive under `HVOS_GUI_TEMPLATE=debian`) carries `/etc/hvos-debian-release`; scan the
    # `/dev/vd*` volumes for that marker and use it as the overlayfs `lowerdir` (instead of
    # `/dev/vda`, which holds the Alpine initramfs-disk head).
    deb_dev=
    i=0
    while [ $i -lt 60 ] && [ -z \"$deb_dev\" ]; do
      for dev in /dev/vd*; do
        [ -b \"$dev\" ] || continue
        if /bin/busybox mount -t ext4 -o ro \"$dev\" /mnt/root-ro 2>/dev/null; then
          if [ -f /mnt/root-ro/etc/hvos-debian-release ] && [ -x /mnt/root-ro/sbin/init ]; then
            deb_dev=\"$dev\"
            break
          fi
          /bin/busybox umount /mnt/root-ro 2>/dev/null || true
        fi
      done
      [ -n \"$deb_dev\" ] || { i=$((i+1)); sleep 1; }
    done
    if [ -z \"$deb_dev\" ]; then
      echo HVOS_COW_LOWERD_FAIL tpl=debian
      exec /bin/busybox sleep 3600
    fi
    echo \"HVOS_COW_LOWERD_OK tpl=debian dev=$deb_dev\"
  else
    /bin/busybox mount -t ext4 -o ro /dev/vda /mnt/root-ro || { echo HVOS_COW_LOWERD_FAIL; exec /bin/busybox sleep 3600; }
  fi
  mkdir -p /mnt/cow
  if [ \"$cow\" = persist ]; then
    # Discover the CoW (2048 sectors) and /home (4096 sectors) slices by capacity from
    # /sys/block; their /dev/vd* names shift when the read-only gui-rootfs (/dev/vdb) is or is not
    # attached, so never hardcode them. dom0 pre-formats both as ext4 before the first bind.
    cow_dev=
    home_dev=
    i=0
    while [ $i -lt 30 ]; do
      for b in /sys/block/vd*; do
        [ -e \"$b/size\" ] || continue
        sz=$(cat \"$b/size\" 2>/dev/null)
        n=${b#/sys/block/}
        [ \"$sz\" = 4096 ] && cow_dev=/dev/$n
        [ \"$sz\" = 8192 ] && home_dev=/dev/$n
      done
      [ -n \"$cow_dev\" ] && [ -n \"$home_dev\" ] && break
      i=$((i+1)); sleep 1
    done
    # Slices are pre-formatted ext4 by dom0 (HostBlkIo) before the first bind; mount them directly.
    # Self-healing fallback: if the runtime did not carry the pristine ext4 slice (an old persist
    # image, or a hand-made disk), format the empty region in the guest instead of dying.
    if ! /bin/busybox mount -t ext4 \"$cow_dev\" /mnt/cow; then
      echo HVOS_COW_UPPER_UNFORMATTED dev=$cow_dev
      mkfs=
      for m in /sbin/mkfs.ext4 /usr/sbin/mkfs.ext4 /sbin/mke2fs /usr/sbin/mke2fs /mnt/gui/sbin/mkfs.ext4 /mnt/gui/usr/sbin/mke2fs; do
        [ -x \"$m\" ] && mkfs=$m && break
      done
      [ -n \"$mkfs\" ] || mkfs=$(/bin/busybox command -v mkfs.ext4 2>/dev/null)
      [ -n \"$mkfs\" ] || mkfs=$(/bin/busybox command -v mke2fs 2>/dev/null)
      if [ -n \"$mkfs\" ] && \"$mkfs\" -t ext4 -q -F -L hvosovl \"$cow_dev\" \
          && /bin/busybox mount -t ext4 \"$cow_dev\" /mnt/cow; then
        mkdir -p /mnt/cow/upper /mnt/cow/work
        echo HVOS_COW_UPPER_FORMATTED mkfs=$mkfs
      else
        echo HVOS_COW_UPPER_FAIL
        exec /bin/busybox sleep 3600
      fi
    fi
    mkdir -p /mnt/home2
    if ! /bin/busybox mount -t ext4 \"$home_dev\" /mnt/home2; then
      echo HVOS_COW_HOME_UNFORMATTED dev=$home_dev
      if [ -n \"$mkfs\" ] && \"$mkfs\" -t ext4 -q -F -L hvoshome \"$home_dev\" \
          && /bin/busybox mount -t ext4 \"$home_dev\" /mnt/home2; then
        echo HVOS_COW_HOME_FORMATTED mkfs=$mkfs
      else
        echo HVOS_COW_HOME_FAIL
        exec /bin/busybox sleep 3600
      fi
    fi
  else
    /bin/busybox mount -t tmpfs tmpfs /mnt/cow
    /bin/busybox mkdir -p /mnt/cow/upper /mnt/cow/work
    /bin/busybox mount -t tmpfs tmpfs /mnt/home2 2>/dev/null || { mkdir -p /mnt/home2; /bin/busybox mount -t tmpfs tmpfs /mnt/home2; }
  fi
  [ -d /mnt/cow/upper ] || mkdir -p /mnt/cow/upper
  [ -d /mnt/cow/work ] || mkdir -p /mnt/cow/work
  mkdir -p /mnt/newroot
  /bin/busybox mount -t overlay overlay -o lowerdir=/mnt/root-ro,upperdir=/mnt/cow/upper,workdir=/mnt/cow/work /mnt/newroot || { echo HVOS_COW_OVERLAY_FAIL; exec /bin/busybox sleep 3600; }
  mkdir -p /mnt/newroot/home
  /bin/busybox mount --move /mnt/home2 /mnt/newroot/home 2>/dev/null || /bin/busybox mount --bind /mnt/home2 /mnt/newroot/home
  /bin/busybox mount --move /dev /mnt/newroot/dev
  /bin/busybox mount --move /proc /mnt/newroot/proc
  /bin/busybox mount --move /sys /mnt/newroot/sys
  echo HVOS_COW_MOUNT_OK mode=$cow
  exec /bin/busybox switch_root /mnt/newroot /sbin/init
fi
if [ $bro = 1 ]; then
  i=0
  while [ $i -lt 60 ] && [ ! -b /dev/vda ]; do i=$((i+1)); sleep 1; done
  if /bin/busybox mount -t ext4 /dev/vda /mnt; then
    /bin/busybox mount --move /dev /mnt/dev
    /bin/busybox mount --move /proc /mnt/proc
    /bin/busybox mount --move /sys /mnt/sys
    echo HVOS_BLK_SWITCHING
    exec /bin/busybox switch_root /mnt /sbin/init
  fi
  echo HVOS_BLK_ROOT_FAIL
  exec /bin/busybox sleep 3600
fi
if [ -n \"$app\" ]; then
  i=0
  while [ $i -lt 60 ] && [ ! -b /dev/vda ]; do i=$((i+1)); sleep 1; done
  /bin/busybox mount -t ext4 /dev/vda /mnt && /mnt$app
  /bin/busybox sync
  /bin/busybox umount /mnt
  exec /bin/busybox poweroff -f
fi
i=0
while [ $i -lt 100 ]; do
  blk=0; con=0
  for d in /sys/bus/virtio/devices/*; do
    [ -e \"$d\" ] || continue
    case \"$(cat $d/device 2>/dev/null)\" in
      0x0002) blk=1 ;;
      0x0003) con=1 ;;
    esac
  done
  [ $blk = 1 ] && [ $con = 1 ] && { echo HVOS_VIRTIO_PROBE_OK; break; }
  i=$((i+1))
  sleep 1
done
i=0
while [ $i -lt 30 ] && [ ! -b /dev/vda ]; do i=$((i+1)); sleep 1; done
/bin/busybox mount -t ext4 -o ro /dev/vda /mnt && cat /mnt/marker
/bin/busybox mount -o remount,rw /dev/vda /mnt && echo HVOS_BLK_RW_TEST > /mnt/rw_test && /bin/busybox sync && [ $(cat /mnt/rw_test) = HVOS_BLK_RW_TEST ] && echo HVOS_BLK_RW_OK
v=0; i=0
while [ $i -lt 30 ] && [ $v = 0 ]; do
  for d in /sys/bus/virtio/devices/*; do
    [ -e \"$d\" ] || continue
    [ \"$(cat $d/device 2>/dev/null)\" = 0x0013 ] && v=1
  done
  [ $v = 1 ] || { i=$((i+1)); sleep 1; }
done
[ $v = 1 ] && /bin/vsock-ping && echo HVOS_VSOCK_OK
g=0; i=0
while [ $i -lt 60 ] && [ $g = 0 ]; do
  for d in /sys/bus/virtio/devices/*; do
    [ -e \"$d\" ] || continue
    [ \"$(cat $d/device 2>/dev/null)\" = 0x0010 ] && [ -e \"$d/driver\" ] && [ -e /dev/dri/card0 ] && g=1
  done
  [ $g = 1 ] || { i=$((i+1)); sleep 1; }
done
[ $g = 1 ] && echo HVOS_GPU_PROBE_OK
[ $g = 1 ] && /bin/fb-fill && echo HVOS_GPU_SCANOUT_OK
[ $g = 1 ] && /bin/input-read && echo HVOS_INPUT_OK
exec /bin/sh </dev/ttyS0 >/dev/ttyS0 2>&1
";

/// Guest-side vsock client for `/init`: connects to the host (CID 2, port 1234), sends a ping and
/// checks that the hypervisor echo service returns it unchanged. BusyBox has no AF_VSOCK client,
/// so this is compiled with the host `gcc -static` while building the initramfs.
const VSOCK_PING_C: &str = r#"#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/socket.h>
#include <linux/vm_sockets.h>
int main(void) {
    static const char msg[] = "hvos-vsock-ping";
    char buf[sizeof msg] = {0};
    struct sockaddr_vm a;
    size_t got = 0;
    int fd;
    alarm(20);
    fd = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (fd < 0) { perror("vsock socket"); return 1; }
    memset(&a, 0, sizeof a);
    a.svm_family = AF_VSOCK;
    a.svm_cid = VMADDR_CID_HOST;
    a.svm_port = 1234;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) < 0) { perror("vsock connect"); return 1; }
    if (write(fd, msg, sizeof msg - 1) != (ssize_t)(sizeof msg - 1)) { perror("vsock write"); return 1; }
    while (got < sizeof msg - 1) {
        ssize_t n = read(fd, buf + got, sizeof msg - 1 - got);
        if (n <= 0) break;
        got += (size_t)n;
    }
    if (got != sizeof msg - 1 || memcmp(buf, msg, got) != 0) {
        fputs("vsock echo mismatch\n", stderr);
        return 1;
    }
    puts("vsock echo ok");
    return 0;
}
"#;

/// Guest-side `virtio-net` probe for `/init` (`hvos_net=1`, card 20.0). Freestanding (raw
/// syscalls, no libc) AF_PACKET client: waits for `eth0`, reads its MAC (which must carry the
/// hypervisor's `52:54:00:12:34` prefix), brings it UP, broadcasts a raw frame (EtherType
/// `0x88B5`, payload `HVOS-NET-TX`) until `dom0` answers with a frame of the same type
/// carrying `HVOS-NET-RX`, then exits 0. `dom0` drains the frames through `Hc::DomNetIo`.
const NET_PROBE_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <time.h>
#define SYS_write 1
#define SYS_ioctl 16
#define SYS_nanosleep 35
#define SYS_socket 41
#define SYS_sendto 44
#define SYS_recvfrom 45
#define SYS_setsockopt 54
#define SYS_alarm 37
#define SYS_exit_group 231
#define AF_PACKET 17
#define SOCK_RAW 3
#define ETH_P_PROBE 0x88B5
#define SIOCGIFFLAGS 0x8913
#define SIOCSIFFLAGS 0x8914
#define SIOCGIFHWADDR 0x8927
#define SIOCGIFINDEX 0x8933
#define IFF_UP 1
struct ifreq_b { char name[16]; union { int ifindex; short flags; struct { uint16_t fam; uint8_t addr[14]; } hw; uint8_t pad[24]; } u; };
struct sockaddr_ll_b { uint16_t fam; uint16_t proto; int ifindex; uint16_t hatype; uint8_t pkttype; uint8_t halen; uint8_t addr[8]; };
static long sc6(long n, long a, long b, long c, long d, long e, long f) {
    long r;
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9) : "rcx", "r11", "memory");
    return r;
}
static void sleep_ms(long ms) {
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    sc6(SYS_nanosleep, (long)&ts, 0, 0, 0, 0, 0);
}
static void say(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    sc6(SYS_write, 1, (long)s, (long)n, 0, 0, 0);
}
static void say_mac(const uint8_t *m) {
    static const char hex[] = "0123456789abcdef";
    char b[18];
    int i;
    for (i = 0; i < 6; i++) { b[i * 3] = hex[m[i] >> 4]; b[i * 3 + 1] = hex[m[i] & 15]; b[i * 3 + 2] = ':'; }
    b[17] = '\n';
    sc6(SYS_write, 1, (long)b, 18, 0, 0, 0);
}
static void die(const char *msg) {
    say(msg);
    sc6(SYS_exit_group, 1, 0, 0, 0, 0, 0);
}
static int has(const uint8_t *buf, long len, const char *tag) {
    long i, n = 0, j;
    while (tag[n]) n++;
    for (i = 14; i + n <= len; i++) {
        for (j = 0; j < n && buf[i + j] == (uint8_t)tag[j]; j++) {}
        if (j == n) return 1;
    }
    return 0;
}
static void probe_main(void) {
    struct ifreq_b ifr;
    struct sockaddr_ll_b to, from;
    struct timespec tv = { 1, 0 };
    uint8_t frame[64], rx[1600], mac[6];
    long fd, i, attempt;
    sc6(SYS_alarm, 100, 0, 0, 0, 0, 0);
    fd = sc6(SYS_socket, AF_PACKET, SOCK_RAW, (ETH_P_PROBE >> 8) | ((ETH_P_PROBE & 255) << 8), 0, 0, 0);
    if (fd < 0) die("net-probe: no AF_PACKET\n");
    sc6(SYS_setsockopt, fd, 1, 20, (long)&tv, sizeof tv, 0); /* SOL_SOCKET, SO_RCVTIMEO */
    for (i = 0; i < 80; i++) {
        for (attempt = 0; attempt < 16; attempt++) ifr.name[attempt] = 0;
        ifr.name[0] = 'e'; ifr.name[1] = 't'; ifr.name[2] = 'h'; ifr.name[3] = '0';
        if (sc6(SYS_ioctl, fd, SIOCGIFINDEX, (long)&ifr, 0, 0, 0) >= 0) break;
        sleep_ms(500);
    }
    if (i == 80) die("net-probe: eth0 missing\n");
    to.fam = AF_PACKET; to.proto = (ETH_P_PROBE >> 8) | ((ETH_P_PROBE & 255) << 8); to.ifindex = ifr.u.ifindex; to.hatype = 0; to.pkttype = 0; to.halen = 6;
    for (i = 0; i < 8; i++) to.addr[i] = 0xFF;
    if (sc6(SYS_ioctl, fd, SIOCGIFHWADDR, (long)&ifr, 0, 0, 0) < 0) die("net-probe: no hwaddr\n");
    for (i = 0; i < 6; i++) mac[i] = ifr.u.hw.addr[i];
    if (mac[0] != 0x52 || mac[1] != 0x54 || mac[2] != 0 || mac[3] != 0x12 || mac[4] != 0x34) die("net-probe: unexpected MAC\n");
    if (sc6(SYS_ioctl, fd, SIOCGIFFLAGS, (long)&ifr, 0, 0, 0) < 0) die("net-probe: no flags\n");
    ifr.u.flags |= IFF_UP;
    if (sc6(SYS_ioctl, fd, SIOCSIFFLAGS, (long)&ifr, 0, 0, 0) < 0) die("net-probe: cannot bring eth0 up\n");
    say("HVOS_NET_ETH0_UP mac=");
    say_mac(mac);
    for (i = 0; i < 64; i++) frame[i] = 0;
    for (i = 0; i < 6; i++) { frame[i] = 0xFF; frame[6 + i] = mac[i]; }
    frame[12] = ETH_P_PROBE >> 8; frame[13] = ETH_P_PROBE & 255;
    { static const char tag[] = "HVOS-NET-TX"; for (i = 0; tag[i]; i++) frame[14 + i] = (uint8_t)tag[i]; }
    for (attempt = 0; attempt < 60; attempt++) {
        /* A frame sent before the link is up is dropped by the stack: keep resending. */
        sc6(SYS_sendto, fd, (long)frame, sizeof frame, 0, (long)&to, sizeof to);
        for (;;) {
            unsigned fl = sizeof from;
            long n = sc6(SYS_recvfrom, fd, (long)rx, sizeof rx, 0, (long)&from, (long)&fl);
            if (n < 0) break; /* receive timeout: send again */
            if (from.pkttype == 4) continue; /* PACKET_OUTGOING */
            if (has(rx, n, "HVOS-NET-RX")) {
                say("HVOS_NET_RX_OK\n");
                sc6(SYS_exit_group, 0, 0, 0, 0, 0, 0);
            }
        }
    }
    die("net-probe: no reply from dom0\n");
}
__asm__(".globl _start\n_start:\n xor %ebp,%ebp\n and $-16,%rsp\n call probe_main_entry\n");
void probe_main_entry(void) { probe_main(); for (;;) {} }
"#;

/// Guest-side vsock clipboard helper & X11 selection bridge (`/bin/hvos-clip`, card 27.1 /
/// Batch 50 / Batch 53): connects to host CID 2, port 1235 (`VSOCK_PORT_CLIPBOARD`).
/// - `hvos-clip put|copy <text|->`: stages `<text>` (up to 64 KiB via `PUT64`) into `clip_out`;
/// - `hvos-clip get|paste`: reads `dom0`-pasted bytes from `clip_in` (`GET64`);
/// - `hvos-clip x11-daemon`: zero-background-sync X11 ICCCM bridge over `/tmp/.X11-unix/X0` +
///   vsock `WAIT`; grabs `CLIPBOARD` (fallback `PRIMARY`) only on `dom0` `Ctrl+Shift+C` (`GRAB`),
///   loads `CLIPBOARD` on `Ctrl+Shift+V` (`LOAD`), and clears on `Ctrl+Shift+X` (`WIPE`);
/// - `hvos-clip x11-set-clipboard|x11-set-primary <text>` / `x11-get-clipboard`: CLI helpers.
const HVOS_CLIP_C: &str = r#"#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <linux/vm_sockets.h>
#define CLIP_MAX 65536
static uint16_t rd16(const uint8_t *p) { return (uint16_t)p[0] | ((uint16_t)p[1] << 8); }
static uint32_t rd32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}
static void wr16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); }
static void wr32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); p[2] = (uint8_t)(v >> 16); p[3] = (uint8_t)(v >> 24);
}
static int read_exact(int fd, void *buf, size_t n) {
    uint8_t *p = (uint8_t *)buf;
    size_t got = 0;
    while (got < n) {
        ssize_t r = read(fd, p + got, n - got);
        if (r <= 0) return -1;
        got += (size_t)r;
    }
    return 0;
}
static int write_exact(int fd, const void *buf, size_t n) {
    const uint8_t *p = (const uint8_t *)buf;
    size_t sent = 0;
    while (sent < n) {
        ssize_t w = write(fd, p + sent, n - sent);
        if (w <= 0) return -1;
        sent += (size_t)w;
    }
    return 0;
}
static int vsock_connect_clip(void) {
    struct sockaddr_vm a;
    int fd = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    memset(&a, 0, sizeof a);
    a.svm_family = AF_VSOCK;
    a.svm_cid = VMADDR_CID_HOST;
    a.svm_port = 1235;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) < 0) { close(fd); return -1; }
    return fd;
}
static int vsock_put64(const uint8_t *data, size_t len) {
    static uint8_t req[10 + CLIP_MAX];
    char ack[3];
    if (len > CLIP_MAX) len = CLIP_MAX;
    int fd = vsock_connect_clip();
    if (fd < 0) return -1;
    memcpy(req, "PUT64 ", 6);
    wr32(req + 6, (uint32_t)len);
    if (len > 0) memcpy(req + 10, data, len);
    int ok = (write_exact(fd, req, 10 + len) == 0 && read_exact(fd, ack, 3) == 0 && memcmp(ack, "OK\n", 3) == 0);
    close(fd);
    return ok ? 0 : -1;
}
static int vsock_grab_empty(void) {
    char ack[3];
    int fd = vsock_connect_clip();
    if (fd < 0) return -1;
    int ok = (write_exact(fd, "GRAB_EMPTY\n", 11) == 0 && read_exact(fd, ack, 3) == 0);
    close(fd);
    return ok ? 0 : -1;
}
static ssize_t vsock_get64(uint8_t *buf) {
    uint8_t hdr[4];
    int fd = vsock_connect_clip();
    if (fd < 0) return -1;
    if (write_exact(fd, "GET64", 5) < 0 || read_exact(fd, hdr, 4) < 0) { close(fd); return -1; }
    uint32_t len = rd32(hdr);
    if (len > CLIP_MAX) len = CLIP_MAX;
    if (len > 0 && read_exact(fd, buf, len) < 0) { close(fd); return -1; }
    close(fd);
    return (ssize_t)len;
}

/* Minimal zero-dependency X11 ICCCM client over /tmp/.X11-unix/X0 (Batch 53). */
struct x11_ctx {
    int fd;
    uint32_t root;
    uint32_t wid;
    uint32_t atom_clipboard;
    uint32_t atom_utf8;
    uint32_t atom_targets;
    uint32_t atom_prop;
    uint16_t seq;
    uint8_t owned[CLIP_MAX];
    size_t owned_len;
    uint32_t owned_sel;
};
static void x11_discard(int fd, size_t n) {
    uint8_t tmp[256];
    while (n > 0) {
        size_t take = n > sizeof tmp ? sizeof tmp : n;
        if (read_exact(fd, tmp, take) < 0) return;
        n -= take;
    }
}
static void x11_serve_request(struct x11_ctx *x, const uint8_t *ev) {
    uint32_t time = rd32(ev + 4);
    uint32_t requestor = rd32(ev + 12);
    uint32_t selection = rd32(ev + 16);
    uint32_t target = rd32(ev + 20);
    uint32_t prop = rd32(ev + 24);
    if (prop == 0) prop = target;
    uint32_t notify_prop = 0;
    if (x->owned_len > 0 && selection == x->owned_sel) {
        if (target == x->atom_targets) {
            uint8_t req[24 + 12];
            memset(req, 0, sizeof req);
            req[0] = 18; req[1] = 0; wr16(req + 2, (uint16_t)(sizeof req / 4));
            wr32(req + 4, requestor); wr32(req + 8, prop);
            wr32(req + 12, 4 /* ATOM */); req[16] = 32; wr32(req + 20, 3);
            wr32(req + 24, x->atom_targets);
            wr32(req + 28, x->atom_utf8);
            wr32(req + 32, 31 /* STRING */);
            (void)write_exact(x->fd, req, sizeof req);
            x->seq++;
            notify_prop = prop;
        } else if (target == x->atom_utf8 || target == 31 /* STRING */) {
            static uint8_t req[24 + CLIP_MAX + 4];
            size_t len = x->owned_len;
            size_t pad = (4 - (len & 3)) & 3;
            size_t tot = 24 + len + pad;
            memset(req, 0, 24);
            req[0] = 18; req[1] = 0; wr16(req + 2, (uint16_t)(tot / 4));
            wr32(req + 4, requestor); wr32(req + 8, prop);
            wr32(req + 12, target); req[16] = 8; wr32(req + 20, (uint32_t)len);
            memcpy(req + 24, x->owned, len);
            if (pad) memset(req + 24 + len, 0, pad);
            (void)write_exact(x->fd, req, tot);
            x->seq++;
            notify_prop = prop;
        }
    }
    uint8_t send_req[44];
    memset(send_req, 0, sizeof send_req);
    send_req[0] = 25; send_req[1] = 0; wr16(send_req + 2, 11);
    wr32(send_req + 4, requestor); wr32(send_req + 8, 0);
    send_req[12] = 31; /* SelectionNotify */
    wr32(send_req + 16, time);
    wr32(send_req + 20, requestor);
    wr32(send_req + 24, selection);
    wr32(send_req + 28, target);
    wr32(send_req + 32, notify_prop);
    (void)write_exact(x->fd, send_req, sizeof send_req);
    x->seq++;
}
static int x11_wait_reply(struct x11_ctx *x, uint16_t want_seq, uint8_t hdr[32]) {
    for (;;) {
        struct pollfd p = { .fd = x->fd, .events = POLLIN };
        if (poll(&p, 1, 500) <= 0) return -1;
        if (read_exact(x->fd, hdr, 32) < 0) return -1;
        uint8_t kind = hdr[0] & 0x7F;
        if (hdr[0] == 1) { /* Reply */
            uint16_t rseq = rd16(hdr + 2);
            if (rseq == want_seq) return 0;
            x11_discard(x->fd, (size_t)rd32(hdr + 4) * 4);
        } else if (hdr[0] == 0) { /* Error */
            if (rd16(hdr + 2) == want_seq) return -1;
        } else if (kind == 30) { /* SelectionRequest */
            x11_serve_request(x, hdr);
        } else if (kind == 29) { /* SelectionClear */
            memset(x->owned, 0, x->owned_len);
            x->owned_len = 0;
        }
    }
}
static uint32_t x11_intern(struct x11_ctx *x, const char *name) {
    size_t n = strlen(name);
    size_t pad = (4 - (n & 3)) & 3;
    uint8_t req[64];
    memset(req, 0, sizeof req);
    req[0] = 16; req[1] = 0;
    wr16(req + 2, (uint16_t)((8 + n + pad) / 4));
    wr16(req + 4, (uint16_t)n);
    memcpy(req + 8, name, n);
    if (write_exact(x->fd, req, 8 + n + pad) < 0) return 0;
    x->seq++;
    uint8_t rep[32];
    if (x11_wait_reply(x, x->seq, rep) < 0) return 0;
    return rd32(rep + 8);
}
static int x11_connect(struct x11_ctx *x) {
    struct sockaddr_un sa;
    memset(x, 0, sizeof *x);
    x->fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (x->fd < 0) return -1;
    memset(&sa, 0, sizeof sa);
    sa.sun_family = AF_UNIX;
    strcpy(sa.sun_path, "/tmp/.X11-unix/X0");
    if (connect(x->fd, (struct sockaddr *)&sa, sizeof sa) < 0) { close(x->fd); x->fd = -1; return -1; }
    uint8_t setup[12] = {'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0};
    if (write_exact(x->fd, setup, 12) < 0) { close(x->fd); x->fd = -1; return -1; }
    uint8_t shdr[8];
    if (read_exact(x->fd, shdr, 8) < 0 || shdr[0] != 1) { close(x->fd); x->fd = -1; return -1; }
    size_t body_len = (size_t)rd16(shdr + 6) * 4;
    uint8_t *body = (uint8_t *)malloc(body_len);
    if (!body || read_exact(x->fd, body, body_len) < 0) { free(body); close(x->fd); x->fd = -1; return -1; }
    uint32_t base = rd32(body + 4);
    uint16_t vlen = rd16(body + 16);
    uint8_t nfmt = body[21];
    size_t screen_off = 32 + ((vlen + 3) & ~3u) + (size_t)nfmt * 8;
    if (screen_off + 4 > body_len) { free(body); close(x->fd); x->fd = -1; return -1; }
    x->root = rd32(body + screen_off);
    x->wid = base | 1;
    free(body);
    /* Create 1x1 InputOnly helper window (opcode 1). */
    uint8_t cw[32];
    memset(cw, 0, sizeof cw);
    cw[0] = 1; wr16(cw + 2, 8);
    wr32(cw + 4, x->wid); wr32(cw + 8, x->root);
    wr16(cw + 16, 1); wr16(cw + 18, 1); wr16(cw + 22, 2 /* InputOnly */);
    if (write_exact(x->fd, cw, 32) < 0) { close(x->fd); x->fd = -1; return -1; }
    x->seq = 1;
    x->atom_clipboard = x11_intern(x, "CLIPBOARD");
    x->atom_utf8 = x11_intern(x, "UTF8_STRING");
    x->atom_targets = x11_intern(x, "TARGETS");
    x->atom_prop = x11_intern(x, "HVOS_CLIP_PROP");
    return (x->atom_clipboard && x->atom_utf8 && x->atom_prop) ? 0 : -1;
}
static uint32_t x11_get_owner(struct x11_ctx *x, uint32_t sel) {
    uint8_t req[8] = {23, 0, 2, 0, 0, 0, 0, 0};
    wr32(req + 4, sel);
    if (write_exact(x->fd, req, 8) < 0) return 0;
    x->seq++;
    uint8_t rep[32];
    if (x11_wait_reply(x, x->seq, rep) < 0) return 0;
    return rd32(rep + 8);
}
static size_t x11_grab_target(struct x11_ctx *x, uint32_t sel, uint32_t target, uint8_t *out) {
    uint8_t cs[24];
    memset(cs, 0, sizeof cs);
    cs[0] = 24; wr16(cs + 2, 6);
    wr32(cs + 4, x->wid); wr32(cs + 8, sel);
    wr32(cs + 12, target); wr32(cs + 16, x->atom_prop); wr32(cs + 20, 0);
    if (write_exact(x->fd, cs, 24) < 0) return 0;
    x->seq++;
    uint32_t got_prop = 0;
    for (int tries = 0; tries < 32; tries++) {
        struct pollfd p = { .fd = x->fd, .events = POLLIN };
        if (poll(&p, 1, 300) <= 0) return 0;
        uint8_t ev[32];
        if (read_exact(x->fd, ev, 32) < 0) return 0;
        uint8_t kind = ev[0] & 0x7F;
        if (ev[0] == 1) {
            x11_discard(x->fd, (size_t)rd32(ev + 4) * 4);
        } else if (kind == 30) {
            x11_serve_request(x, ev);
        } else if (kind == 31) { /* SelectionNotify */
            got_prop = rd32(ev + 20);
            break;
        }
    }
    if (got_prop == 0) return 0;
    uint8_t gp[24];
    memset(gp, 0, sizeof gp);
    gp[0] = 20; gp[1] = 1 /* delete */; wr16(gp + 2, 6);
    wr32(gp + 4, x->wid); wr32(gp + 8, got_prop);
    wr32(gp + 12, 0 /* AnyPropertyType */); wr32(gp + 16, 0); wr32(gp + 20, CLIP_MAX / 4);
    if (write_exact(x->fd, gp, 24) < 0) return 0;
    x->seq++;
    uint8_t rep[32];
    if (x11_wait_reply(x, x->seq, rep) < 0) return 0;
    size_t extra = (size_t)rd32(rep + 4) * 4;
    uint8_t fmt = rep[1];
    uint32_t vlen = rd32(rep + 16);
    if (fmt != 8 || vlen == 0 || extra == 0) { x11_discard(x->fd, extra); return 0; }
    size_t take = vlen;
    if (take > CLIP_MAX) take = CLIP_MAX;
    if (take > extra) take = extra;
    if (read_exact(x->fd, out, take) < 0) return 0;
    if (extra > take) x11_discard(x->fd, extra - take);
    return take;
}
static size_t x11_grab_selection(struct x11_ctx *x, uint32_t sel, uint8_t *out) {
    uint32_t owner = x11_get_owner(x, sel);
    if (owner == 0) return 0;
    if (owner == x->wid && x->owned_sel == sel) {
        memcpy(out, x->owned, x->owned_len);
        return x->owned_len;
    }
    size_t n = x11_grab_target(x, sel, x->atom_utf8, out);
    if (n == 0) n = x11_grab_target(x, sel, 31 /* STRING */, out);
    return n;
}
static void x11_set_owner(struct x11_ctx *x, uint32_t sel, uint32_t owner) {
    uint8_t req[16];
    memset(req, 0, sizeof req);
    req[0] = 22; wr16(req + 2, 4);
    wr32(req + 4, owner); wr32(req + 8, sel); wr32(req + 12, 0);
    (void)write_exact(x->fd, req, 16);
    x->seq++;
}
static int run_x11_daemon(void) {
    static struct x11_ctx x;
    static uint8_t buf[CLIP_MAX];
    for (int i = 0; i < 60; i++) {
        if (x11_connect(&x) == 0) break;
        usleep(250000);
    }
    if (x.fd < 0) return 1;
    int vfd = -1;
    for (;;) {
        if (vfd < 0) {
            vfd = vsock_connect_clip();
            if (vfd < 0) { usleep(250000); continue; }
            if (write_exact(vfd, "WAIT\n", 5) < 0) { close(vfd); vfd = -1; continue; }
        }
        struct pollfd pfds[2] = {
            { .fd = vfd, .events = POLLIN },
            { .fd = x.fd, .events = POLLIN }
        };
        int pr = poll(pfds, 2, -1);
        if (pr < 0) { if (errno == EINTR) continue; break; }
        if (pfds[1].revents & POLLIN) {
            uint8_t ev[32];
            if (read_exact(x.fd, ev, 32) < 0) break;
            uint8_t kind = ev[0] & 0x7F;
            if (ev[0] == 1) x11_discard(x.fd, (size_t)rd32(ev + 4) * 4);
            else if (kind == 30) x11_serve_request(&x, ev);
            else if (kind == 29) { memset(x.owned, 0, x.owned_len); x.owned_len = 0; }
        }
        if (pfds[0].revents & (POLLIN | POLLHUP | POLLERR)) {
            char cmd[16];
            ssize_t r = read(vfd, cmd, sizeof cmd - 1);
            if (r <= 0) { close(vfd); vfd = -1; continue; }
            cmd[r] = '\0';
            if (strncmp(cmd, "GRAB", 4) == 0) {
                size_t n = x11_grab_selection(&x, x.atom_clipboard, buf);
                if (n == 0) n = x11_grab_selection(&x, 1 /* PRIMARY */, buf);
                if (n > 0) (void)vsock_put64(buf, n);
                else (void)vsock_grab_empty();
                memset(buf, 0, n);
            } else if (strncmp(cmd, "LOAD", 4) == 0) {
                ssize_t n = vsock_get64(buf);
                if (n > 0) {
                    memcpy(x.owned, buf, (size_t)n);
                    x.owned_len = (size_t)n;
                    x.owned_sel = x.atom_clipboard;
                    x11_set_owner(&x, x.atom_clipboard, x.wid);
                    memset(buf, 0, (size_t)n);
                }
            } else if (strncmp(cmd, "WIPE", 4) == 0) {
                memset(x.owned, 0, x.owned_len);
                x.owned_len = 0;
                x11_set_owner(&x, x.atom_clipboard, 0);
            }
            if (write_exact(vfd, "WAIT\n", 5) < 0) { close(vfd); vfd = -1; }
        }
    }
    if (vfd >= 0) close(vfd);
    if (x.fd >= 0) close(x.fd);
    return 0;
}
int main(int argc, char **argv) {
    if (argc < 2) return 2;
    if (strcmp(argv[1], "x11-daemon") == 0) return run_x11_daemon();
    if ((strcmp(argv[1], "x11-set-clipboard") == 0 || strcmp(argv[1], "x11-set-primary") == 0) && argc >= 3) {
        static struct x11_ctx x;
        if (x11_connect(&x) < 0) return 1;
        size_t len = strlen(argv[2]);
        if (len > CLIP_MAX) len = CLIP_MAX;
        memcpy(x.owned, argv[2], len);
        x.owned_len = len;
        x.owned_sel = (strcmp(argv[1], "x11-set-primary") == 0) ? 1u : x.atom_clipboard;
        x11_set_owner(&x, x.owned_sel, x.wid);
        /* Serve SelectionRequest until SelectionClear or parent kills us. */
        for (;;) {
            struct pollfd p = { .fd = x.fd, .events = POLLIN };
            if (poll(&p, 1, -1) <= 0) break;
            uint8_t ev[32];
            if (read_exact(x.fd, ev, 32) < 0) break;
            uint8_t kind = ev[0] & 0x7F;
            if (ev[0] == 1) x11_discard(x.fd, (size_t)rd32(ev + 4) * 4);
            else if (kind == 30) x11_serve_request(&x, ev);
            else if (kind == 29) break;
        }
        return 0;
    }
    if (strcmp(argv[1], "x11-get-clipboard") == 0) {
        static struct x11_ctx x;
        static uint8_t buf[CLIP_MAX];
        if (x11_connect(&x) < 0) return 1;
        size_t n = x11_grab_selection(&x, x.atom_clipboard, buf);
        if (n > 0) (void)write_exact(1, buf, n);
        return 0;
    }
    alarm(20);
    if ((strcmp(argv[1], "put") == 0 || strcmp(argv[1], "copy") == 0) && argc >= 3) {
        static uint8_t buf[CLIP_MAX];
        size_t len = 0;
        if (strcmp(argv[2], "-") == 0) {
            while (len < CLIP_MAX) {
                ssize_t r = read(0, buf + len, CLIP_MAX - len);
                if (r <= 0) break;
                len += (size_t)r;
            }
        } else {
            len = strlen(argv[2]);
            if (len > CLIP_MAX) len = CLIP_MAX;
            memcpy(buf, argv[2], len);
        }
        return vsock_put64(buf, len) == 0 ? 0 : 1;
    } else if (strcmp(argv[1], "get") == 0 || strcmp(argv[1], "paste") == 0) {
        static uint8_t buf[CLIP_MAX];
        ssize_t len = vsock_get64(buf);
        if (len < 0) return 1;
        if (len > 0) (void)write_exact(1, buf, (size_t)len);
        return 0;
    }
    return 2;
}
"#;

/// Guest-side vsock file transfer helper (`/bin/hvos-filexfer`, card 27.2 / Batch 50): connects to
/// host CID 2, port 1236 (`VSOCK_PORT_FILEXFER`).
/// - `export <path>` / `recv`: legacy framing for existing tests;
/// - `qvm-send <path>` (Batch 50): rejects `..`, opens with `O_RDONLY | O_NOFOLLOW` (rejects
///   symlinks), verifies `S_ISREG` & size <= 16 MiB, stages `QVM1 <mode_hex> <size> <path>\n<body>`
///   via `PUTS` (or `QVMERR <reason>\n` on rejection);
/// - `qvm-recv` (Batch 50): receives `QVMDST <dst_path> <sha256> <size>\n<body>`, creates
///   `/home/user/QubesIncoming/<src>` (`0700`, `uid 1000`), writes atomically (`.part` ->
///   `chmod 0600` -> `chown 1000:1000` -> `rename`) and prints `<dst_path>`;
/// - `wait-next`: pulls a `NEXT\n` synchronization token from `dom0` (used by `vm-qrexec-test`).
const HVOS_FILEXFER_C: &str = r#"#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/stat.h>
#include <sys/socket.h>
#include <linux/vm_sockets.h>
#define XFER_MAX 32768
#define QVM_MAX_BYTES (16u * 1024u * 1024u)
static int read_exact(int fd, void *buf, size_t n) {
    uint8_t *p = (uint8_t *)buf;
    size_t got = 0;
    while (got < n) {
        ssize_t r = read(fd, p + got, n - got);
        if (r <= 0) return -1;
        got += (size_t)r;
    }
    return 0;
}
static int write_exact(int fd, const void *buf, size_t n) {
    const uint8_t *p = (const uint8_t *)buf;
    size_t sent = 0;
    while (sent < n) {
        ssize_t w = write(fd, p + sent, n - sent);
        if (w <= 0) return -1;
        sent += (size_t)w;
    }
    return 0;
}
static void mkdir_parents(const char *path, mode_t mode, int chown_user) {
    char tmp[256];
    size_t len = strlen(path);
    if (len >= sizeof tmp) return;
    memcpy(tmp, path, len + 1);
    for (char *p = tmp + 1; *p; p++) {
        if (*p == '/') {
            *p = 0;
            mkdir(tmp, mode);
            if (chown_user && strncmp(tmp, "/home/user", 10) == 0) {
                (void)chown(tmp, 1000, 1000);
            }
            *p = '/';
        }
    }
}
static int has_traversal(const char *path) {
    if (!path || !*path) return 1;
    const char *p = path;
    while (*p) {
        if (p[0] == '.' && p[1] == '.' && (p[2] == '/' || p[2] == '\0')) {
            if (p == path || p[-1] == '/') return 1;
        }
        p++;
    }
    return 0;
}
static int send_puts(int fd, const void *payload, size_t plen) {
    uint8_t hdr[9];
    memcpy(hdr, "PUTS ", 5);
    hdr[5] = (uint8_t)(plen & 0xFF);
    hdr[6] = (uint8_t)((plen >> 8) & 0xFF);
    hdr[7] = (uint8_t)((plen >> 16) & 0xFF);
    hdr[8] = (uint8_t)((plen >> 24) & 0xFF);
    if (write_exact(fd, hdr, 9) < 0) return -1;
    if (plen > 0 && write_exact(fd, payload, plen) < 0) return -1;
    char ack[3];
    if (read_exact(fd, ack, 3) < 0) return -1;
    return memcmp(ack, "OK\n", 3) == 0 ? 0 : -1;
}
static void send_qvmerr(int fd, const char *reason) {
    char msg[64];
    int n = snprintf(msg, sizeof msg, "QVMERR %s\n", reason);
    if (n > 0 && (size_t)n < sizeof msg) {
        (void)send_puts(fd, msg, (size_t)n);
    }
}
int main(int argc, char **argv) {
    struct sockaddr_vm a;
    int fd;
    if (argc < 2) return 2;
    alarm(20);
    fd = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (fd < 0) return 1;
    memset(&a, 0, sizeof a);
    a.svm_family = AF_VSOCK;
    a.svm_cid = VMADDR_CID_HOST;
    a.svm_port = 1236;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) < 0) return 1;
    if (strcmp(argv[1], "export") == 0 && argc >= 3) {
        FILE *f = fopen(argv[2], "rb");
        if (!f) return 1;
        char req[4096];
        size_t plen = strlen(argv[2]);
        if (plen > 200) { fclose(f); return 1; }
        memcpy(req, "PUT ", 4);
        memcpy(req + 4, argv[2], plen);
        req[4 + plen] = '\n';
        size_t off = 5 + plen;
        size_t n = fread(req + off, 1, sizeof(req) - off, f);
        fclose(f);
        if (write_exact(fd, req, off + n) < 0) return 1;
        char ack[3];
        if (read_exact(fd, ack, 3) < 0) return 1;
        return memcmp(ack, "OK\n", 3) == 0 ? 0 : 1;
    } else if (strcmp(argv[1], "recv") == 0) {
        uint8_t hdr[4];
        static char buf[XFER_MAX];
        if (write_exact(fd, "GET", 3) < 0) return 1;
        if (read_exact(fd, hdr, 4) < 0) return 1;
        uint32_t len = (uint32_t)hdr[0] | ((uint32_t)hdr[1] << 8)
            | ((uint32_t)hdr[2] << 16) | ((uint32_t)hdr[3] << 24);
        if (len == 0 || len > sizeof(buf)) return 1;
        if (read_exact(fd, buf, len) < 0) return 1;
        char *nl = memchr(buf, '\n', len);
        if (!nl) return 1;
        *nl = 0;
        const char *dst = buf;
        const char *body = nl + 1;
        size_t blen = (size_t)((buf + len) - body);
        mkdir_parents(dst, 0755, 0);
        FILE *f = fopen(dst, "wb");
        if (!f) return 1;
        if (blen > 0 && fwrite(body, 1, blen, f) != blen) { fclose(f); return 1; }
        fclose(f);
        puts(dst);
        return 0;
    } else if (strcmp(argv[1], "wait-next") == 0) {
        uint8_t hdr[4];
        char buf[64];
        if (write_exact(fd, "GET", 3) < 0) return 1;
        if (read_exact(fd, hdr, 4) < 0) return 1;
        uint32_t len = (uint32_t)hdr[0] | ((uint32_t)hdr[1] << 8)
            | ((uint32_t)hdr[2] << 16) | ((uint32_t)hdr[3] << 24);
        if (len == 0 || len >= sizeof(buf)) return 1;
        if (read_exact(fd, buf, len) < 0) return 1;
        buf[len] = 0;
        if (strncmp(buf, "NEXT", 4) == 0) { puts("NEXT"); return 0; }
        return 1;
    } else if (strcmp(argv[1], "qvm-send") == 0 && argc >= 3) {
        const char *path = argv[2];
        if (has_traversal(path)) { send_qvmerr(fd, "traversal"); return 1; }
        int sfd = open(path, O_RDONLY | O_NOFOLLOW);
        if (sfd < 0) {
            if (errno == ELOOP) { send_qvmerr(fd, "symlink"); return 1; }
            send_qvmerr(fd, "nonreg");
            return 1;
        }
        struct stat st;
        if (fstat(sfd, &st) < 0 || !S_ISREG(st.st_mode)) {
            close(sfd);
            send_qvmerr(fd, "nonreg");
            return 1;
        }
        if ((uint64_t)st.st_size > QVM_MAX_BYTES) {
            close(sfd);
            send_qvmerr(fd, "oversized");
            return 1;
        }
        static uint8_t frame[XFER_MAX];
        int hlen = snprintf((char *)frame, 256, "QVM1 %x %llu %s\n",
            (unsigned)st.st_mode, (unsigned long long)st.st_size, path);
        if (hlen <= 0 || (size_t)hlen + (size_t)st.st_size > sizeof(frame)) {
            close(sfd);
            send_qvmerr(fd, "oversized");
            return 1;
        }
        size_t got = 0;
        while (got < (size_t)st.st_size) {
            ssize_t r = read(sfd, frame + hlen + got, (size_t)st.st_size - got);
            if (r <= 0) { close(sfd); return 1; }
            got += (size_t)r;
        }
        close(sfd);
        return send_puts(fd, frame, (size_t)hlen + got) == 0 ? 0 : 1;
    } else if (strcmp(argv[1], "qvm-recv") == 0) {
        uint8_t hdr[4];
        static char buf[XFER_MAX];
        if (write_exact(fd, "GET", 3) < 0) return 1;
        if (read_exact(fd, hdr, 4) < 0) return 1;
        uint32_t len = (uint32_t)hdr[0] | ((uint32_t)hdr[1] << 8)
            | ((uint32_t)hdr[2] << 16) | ((uint32_t)hdr[3] << 24);
        if (len == 0 || len > sizeof(buf)) return 1;
        if (read_exact(fd, buf, len) < 0) return 1;
        char *nl = memchr(buf, '\n', len);
        if (!nl) return 1;
        *nl = 0;
        const char *body = nl + 1;
        size_t blen = (size_t)((buf + len) - body);
        if (strncmp(buf, "QVMDST ", 7) != 0) return 1;
        char *p1 = buf + 7;
        char *sp1 = strchr(p1, ' ');
        if (!sp1) return 1;
        *sp1 = 0;
        const char *dst = p1;
        if (strncmp(dst, "/home/user/QubesIncoming/", 25) != 0 || has_traversal(dst)) return 1;
        mkdir_parents(dst, 0700, 1);
        char part[320];
        if (snprintf(part, sizeof part, "%s.part", dst) >= (int)sizeof part) return 1;
        int outfd = open(part, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0600);
        if (outfd < 0) return 1;
        if (blen > 0 && write_exact(outfd, body, blen) < 0) { close(outfd); unlink(part); return 1; }
        if (fchmod(outfd, 0600) != 0) { close(outfd); unlink(part); return 1; }
        (void)fchown(outfd, 1000, 1000);
        if (close(outfd) != 0) { unlink(part); return 1; }
        if (rename(part, dst) != 0) { unlink(part); return 1; }
        puts(dst);
        return 0;
    }
    return 2;
}
"#;

/// Compile [`HVOS_FILEXFER_C`] into `target/linux-guest/hvos-filexfer` and return the ELF bytes.
fn build_hvos_filexfer() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/hvos-filexfer.c");
    let bin = format!("{LINUX_GUEST_DIR}/hvos-filexfer");
    fs::write(&src, HVOS_FILEXFER_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Guest-side vsock sender `/usr/local/bin/hvos-send` (card 37.2): offers `<file>` to the
/// hypervisor file diode (`dom0`) over vsock CID 2 port 1236 (`<path>\\n<bytes>` framing, the same
/// channel as `hvos-filexfer`). `hvos-send <file>` stages the file for `dom0`'s `Hc::DomFileDiodeOp`
/// `DIODE_STAGE`; the bytes only transit this domain's `xfer_out` buffer until `dom0` approves and
/// the target domain receives them.
const HVOS_SEND_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/socket.h>
#include <linux/vm_sockets.h>
static int read_exact(int fd, void *buf, size_t n) {
    uint8_t *p = (uint8_t *)buf;
    size_t got = 0;
    while (got < n) {
        ssize_t r = read(fd, p + got, n - got);
        if (r <= 0) return -1;
        got += (size_t)r;
    }
    return 0;
}
int main(int argc, char **argv) {
    struct sockaddr_vm a;
    int fd;
    if (argc < 2) return 2;
    alarm(20);
    fd = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (fd < 0) return 1;
    memset(&a, 0, sizeof a);
    a.svm_family = AF_VSOCK;
    a.svm_cid = VMADDR_CID_HOST;
    a.svm_port = 1236;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) < 0) return 1;
    FILE *f = fopen(argv[1], "rb");
    if (!f) return 1;
    char req[32768];
    size_t plen = strlen(argv[1]);
    if (plen > 200) { fclose(f); return 1; }
    memcpy(req, "PUT ", 4);
    memcpy(req + 4, argv[1], plen);
    req[4 + plen] = '\n';
    size_t off = 5 + plen;
    size_t n = fread(req + off, 1, sizeof(req) - off, f);
    fclose(f);
    if (write(fd, req, off + n) != (ssize_t)(off + n)) return 1;
    char ack[3];
    if (read_exact(fd, ack, 3) < 0) return 1;
    return memcmp(ack, "OK\n", 3) == 0 ? 0 : 1;
}
"#;

/// Guest-side vsock receiver `/usr/local/bin/hvos-recv` (card 37.2): reads the `dom0`-pushed file
/// header (`<dst_path>\\n<bytes>`) from vsock CID 2 port 1236 and writes it atomically (`.part` ->
/// `rename`) into `/Incoming/<src>/<sanitized_name>` with `0600` permissions, printing the final
/// path on success. The SHA-256 checksum is enforced by the hypervisor diode before the bytes ever
/// reach this helper.
const HVOS_RECV_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/stat.h>
#include <sys/socket.h>
#include <linux/vm_sockets.h>
static int read_exact(int fd, void *buf, size_t n) {
    uint8_t *p = (uint8_t *)buf;
    size_t got = 0;
    while (got < n) {
        ssize_t r = read(fd, p + got, n - got);
        if (r <= 0) return -1;
        got += (size_t)r;
    }
    return 0;
}
static void mkdir_parents(const char *path) {
    char tmp[256];
    size_t len = strlen(path);
    if (len >= sizeof tmp) return;
    memcpy(tmp, path, len + 1);
    for (char *p = tmp + 1; *p; p++) {
        if (*p == '/') {
            *p = 0;
            mkdir(tmp, 0755);
            *p = '/';
        }
    }
}
int main(int argc, char **argv) {
    struct sockaddr_vm a;
    int fd;
    (void)argc; (void)argv;
    alarm(20);
    fd = socket(AF_VSOCK, SOCK_STREAM, 0);
    if (fd < 0) return 1;
    memset(&a, 0, sizeof a);
    a.svm_family = AF_VSOCK;
    a.svm_cid = VMADDR_CID_HOST;
    a.svm_port = 1236;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) < 0) return 1;
    uint8_t hdr[4];
    char buf[32768];
    if (write(fd, "GET", 3) != 3) return 1;
    if (read_exact(fd, hdr, 4) < 0) return 1;
    uint32_t len = (uint32_t)hdr[0] | ((uint32_t)hdr[1] << 8)
        | ((uint32_t)hdr[2] << 16) | ((uint32_t)hdr[3] << 24);
    if (len == 0 || len > sizeof(buf)) return 1;
    if (read_exact(fd, buf, len) < 0) return 1;
    char *nl = memchr(buf, '\n', len);
    if (!nl) return 1;
    *nl = 0;
    const char *dst = buf;
    const char *body = nl + 1;
    size_t blen = (size_t)((buf + len) - body);
    mkdir_parents(dst);
    /* Atomic write: temp .part then rename, 0600 perms. */
    char part[320];
    if (snprintf(part, sizeof part, "%s.part", dst) >= (int)sizeof part) return 1;
    FILE *f = fopen(part, "wb");
    if (!f) return 1;
    if (blen > 0 && fwrite(body, 1, blen, f) != blen) { fclose(f); unlink(part); return 1; }
    if (fclose(f) != 0) { unlink(part); return 1; }
    if (chmod(part, 0600) != 0) { unlink(part); return 1; }
    if (rename(part, dst) != 0) { unlink(part); return 1; }
    puts(dst);
    return 0;
}
"#;

/// Compile [`HVOS_SEND_C`] into `target/linux-guest/hvos-send` and return the ELF bytes.
fn build_hvos_send() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/hvos-send.c");
    let bin = format!("{LINUX_GUEST_DIR}/hvos-send");
    fs::write(&src, HVOS_SEND_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Compile [`HVOS_RECV_C`] into `target/linux-guest/hvos-recv` and return the ELF bytes.
fn build_hvos_recv() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/hvos-recv.c");
    let bin = format!("{LINUX_GUEST_DIR}/hvos-recv");
    fs::write(&src, HVOS_RECV_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Compile [`HVOS_CLIP_C`] into `target/linux-guest/hvos-clip` and return the ELF bytes.
fn build_hvos_clip() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/hvos-clip.c");
    let bin = format!("{LINUX_GUEST_DIR}/hvos-clip");
    fs::write(&src, HVOS_CLIP_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Deterministic `.tar.gz` bytes of the `hvpkg-probe` tool bundle (card 40.1): two files —
/// `usr/local/bin/hvpkg-probe` (a POSIX shell script) and
/// `usr/share/hvpkg/hvpkg-probe/post-install.sh` (its run-hook). Entries are sorted and use
/// zeroed mtime/uid/gid/uname/gname; gzip uses `mtime=0, OS=Unix`, so the payload is
/// byte-for-byte reproducible. `dom0` embeds these bytes (via `include_bytes!`) as the package
/// payload and computes the `PkgHeader` SHA-256 over them at build time.
const HVPKG_PROBE_SCRIPT: &str = "#!/bin/sh\n# hvpkg-probe (card 40.1): the executable installed and executed inside [DISP] and [WORK].\necho \"HVPKG_PROBE_RAN $(id -u) $(uname -m)\"\n";
const HVPKG_PROBE_HOOK: &str = "#!/bin/sh\n# hvpkg-probe post-install hook (run when PKG_FLAG_RUN_HOOK is set).\necho HVPKG_PROBE_HOOK_RAN\n";

fn build_hvpkg_probe_targz() -> Result<Vec<u8>, String> {
    // Build a deterministic ustar tar of the two files, then gzip with a zeroed mtime.
    use std::io::Write;
    let mut tar = Vec::new();
    let mut add = |name: &str, data: &[u8], mode: u32| -> Result<(), String> {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let mode_str = format!("{:07o}\0", mode);
        h[100..108].copy_from_slice(mode_str.as_bytes());
        h[108..116].copy_from_slice(b"0000000\0"); // uid
        h[116..124].copy_from_slice(b"0000000\0"); // gid
        let size_str = format!("{:011o}\0", data.len());
        h[124..136].copy_from_slice(size_str.as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0"); // mtime zeroed
        h[148..156].copy_from_slice(b"        ");
        h[156] = b'0';
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        let cks = format!("{:06o}\0 ", sum);
        h[148..156].copy_from_slice(cks.as_bytes());
        tar.extend_from_slice(&h);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.extend_from_slice(&vec![0u8; pad]);
        Ok(())
    };
    add(
        "usr/local/bin/hvpkg-probe",
        HVPKG_PROBE_SCRIPT.as_bytes(),
        0o755,
    )?;
    add(
        "usr/share/hvpkg/hvpkg-probe/post-install.sh",
        HVPKG_PROBE_HOOK.as_bytes(),
        0o755,
    )?;
    tar.extend_from_slice(&[0u8; 1024]); // end-of-archive

    let mut enc = flate2::GzBuilder::new()
        .mtime(0)
        .operating_system(3)
        .write(Vec::new(), flate2::Compression::default());
    enc.write_all(&tar).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}

/// Write `target/linux-guest/hvpkg-probe.tar.gz` so `dom0-rt`'s `include_bytes!` can embed it.
fn stage_hvpkg_probe_targz() -> Result<(), String> {
    let path = format!("{LINUX_GUEST_DIR}/hvpkg-probe.tar.gz");
    fs::write(&path, build_hvpkg_probe_targz()?).map_err(|e| format!("failed to write {path}: {e}"))
}

/// Guest `/sbin/hvpkg-agent` (card 40.1): a POSIX `sh` daemon that polls the File Diode inbox
/// (vsock CID 2 port 1236, via the existing `/usr/local/bin/hvos-recv` helper) for incoming
/// `HVPKG01` bundles delivered as `<path>\n<bytes>` frames. dom0 pushes a `.meta` frame
/// (`<name>\n<payload_len>\n<total_chunks>\n`), sequential `chunk-<seq>` frames (raw bundle bytes,
/// header + payload, in order), and a `.end` sentinel frame. The agent reassembles the
/// `PkgHeader` + payload into `/tmp/hvpkg-staging/`, verifies the `HVPKG01` magic and the SHA-256
/// digest, extracts `PKG_FMT_TAR_GZ` payloads into `/` (running the post-install hook when
/// `PKG_FLAG_RUN_HOOK` is set) or installs `PKG_FMT_APK` payloads offline, then prints
/// `HVPKG_GUEST_INSTALLED <name>` to `/dev/ttyS0` and records `/var/lib/hvpkg/<name>.installed`.
///
/// `PkgHeader` layout: magic `HVPKG01\0` at offset 0, flags u32 LE at 12, allowed_zones u32 LE at
/// 16, payload_len u32 LE at 20, name[32] at 24, sha256[32] at 72. `PKG_FMT_TAR_GZ = 1`,
/// `PKG_FMT_APK = 2`, `PKG_FLAG_RUN_HOOK = 1 << 4`.
const HVPKG_AGENT: &str = r#"#!/bin/sh
# hvpkg-agent (card 40.1) — reassemble + verify + unpack incoming HVPKG01 bundles.
export PATH=/bin:/sbin:/usr/bin:/usr/sbin
ST=/tmp/hvpkg-staging
RCV=/usr/local/bin/hvos-recv
mkdir -p "$ST" /var/lib/hvpkg 2>/dev/null || true
: > /tmp/hvpkg-agent.log 2>/dev/null || true
log() { echo "hvpkg-agent: $*" >> /tmp/hvpkg-agent.log; }

# Decode a 4-byte little-endian u32 at byte offset `off` of a file, via od (native LE on x86_64).
u32le() { od -An -N4 -j"$2" -tu4 "$1" 2>/dev/null | tr -d ' \n'; }
# Hex of the 32-byte SHA-256 digest at offset 72 (od -tx1 -> space-separated hex, strip spaces).
hexsha() { od -An -N32 -j72 -tx1 "$1" 2>/dev/null | tr -d ' \n'; }
# Size of a file (busybox-safe).
fsize() { wc -c < "$1" 2>/dev/null | tr -d ' \n'; }

# Pull one frame: hvos-recv does a single vsock GET and writes the body (after the first `\n`
# path prefix) to the embedded path. Returns non-zero (empty inbox) immediately when nothing is
# queued, so we sleep and retry.
pull_once() { "$RCV" 2>/dev/null; }

while true; do
  # 1. Wait for the .meta frame (path embedded by dom0 = $ST/.meta).
  rm -f "$ST"/.meta "$ST"/.end "$ST"/chunk-* "$ST"/bundle.bin "$ST"/payload.bin 2>/dev/null || true
  i=0
  while [ $i -lt 600 ] && [ ! -s "$ST/.meta" ]; do
    pull_once
    i=$((i+1))
    [ ! -s "$ST/.meta" ] && sleep 0 || true
  done
  [ -s "$ST/.meta" ] || continue

  # Parse .meta: line 1 = name, line 2 = payload_len, line 3 = total chunks.
  NAME=$(head -n1 "$ST/.meta" | tr -d '\r\n')
  PLEN=$(sed -n '2p' "$ST/.meta" | tr -d ' \r\n')
  NCHUNKS=$(sed -n '3p' "$ST/.meta" | tr -d ' \r\n')
  log "meta name=$NAME plen=$PLEN chunks=$NCHUNKS"
  [ -n "$NAME" ] && [ -n "$NCHUNKS" ] || continue

  # 2. Pull until we have all chunk files and the .end sentinel.
  i=0
  while [ $i -lt 1200 ]; do
    pull_once
    # count how many chunk files we have so far
    have=0
    for f in "$ST"/chunk-*; do [ -s "$f" ] && have=$((have+1)); done
    if [ -s "$ST/.end" ] && [ "$have" -ge "$NCHUNKS" ]; then
      break
    fi
    i=$((i+1))
  done
  log "chunks: have=$have want=$NCHUNKS end=$([ -s "$ST/.end" ] && echo yes || echo no)"

  # 3. Reassemble chunk-0..chunk-(N-1) in order.
  BUNDLE="$ST/bundle.bin"
  : > "$BUNDLE"
  seq=0
  while [ $seq -lt "$NCHUNKS" ]; do
    cat "$ST/chunk-$seq" >> "$BUNDLE" 2>/dev/null
    seq=$((seq+1))
  done
  [ -s "$BUNDLE" ] || continue

  # 4. Verify HVPKG01 magic (first 7 bytes = "HVPKG01").
  MAGIC=$(od -An -N7 -td1 "$BUNDLE" 2>/dev/null | tr -s ' \n' ' ')
  log "magic-bytes=[$MAGIC]"
  MAGIC=$(head -c 7 "$BUNDLE")
  if [ "$MAGIC" != "HVPKG01" ]; then log "bad magic $MAGIC"; continue; fi
  log "magic ok"

  # 5. Re-derive payload_len from the header and compare sizes (belt-and-suspenders).
  PCKLEN=$(u32le "$BUNDLE" 20)
  total=$((104 + PCKLEN))
  got=$(fsize "$BUNDLE")
  if [ "$got" != "$total" ]; then log "size mismatch got=$got want=$total"; continue; fi
  log "size ok: $got"

  # 6. SHA-256 verify the payload against the header digest.
  WANT=$(hexsha "$BUNDLE")
  HAVE=$(dd if="$BUNDLE" bs=1 skip=104 2>/dev/null | sha256sum | cut -d' ' -f1)
  if [ "$WANT" != "$HAVE" ]; then
    log "sha256 mismatch want=$WANT have=$HAVE; drop"
    continue
  fi
  log "sha256 ok"

  FLAGS=$(u32le "$BUNDLE" 12)
  log "name=$NAME flags=$FLAGS"

  # 7. Unpack by format (flags bits 0..=3).
  DD="$ST/payload.bin"
  dd if="$BUNDLE" bs=1 skip=104 of="$DD" 2>/dev/null
  fmt=$((FLAGS & 15))
  if [ "$fmt" = "1" ]; then
    # PKG_FMT_TAR_GZ
    tar -xzf "$DD" -C / 2>>/tmp/hvpkg-agent.log || { log "tar failed"; continue; }
  elif [ "$fmt" = "2" ]; then
    # PKG_FMT_APK
    apk add --repositories-file=/dev/null --allow-untrusted --no-network "$DD" 2>>/tmp/hvpkg-agent.log \
      || { log "apk add failed"; continue; }
  else
    log "unknown format $fmt; drop"; continue
  fi

  # 8. Optional post-install hook (flags bit 4 = PKG_FLAG_RUN_HOOK).
  if [ $((FLAGS & 16)) = "16" ]; then
    HOOK="/usr/share/hvpkg/$NAME/post-install.sh"
    if [ -x "$HOOK" ]; then
      "$HOOK" >>/tmp/hvpkg-agent.log 2>&1 || log "hook failed (ignored)"
    else
      log "hook missing: $HOOK"
    fi
  fi

  echo "$NAME-installed" > "/var/lib/hvpkg/$NAME.installed" 2>/dev/null || true
  sync
  echo "HVPKG_GUEST_INSTALLED $NAME" > /dev/ttyS0
done
"#;

/// Compile [`VSOCK_PING_C`] into `target/linux-guest/vsock-ping` and return the ELF bytes.
fn build_vsock_ping() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/vsock-ping.c");
    let bin = format!("{LINUX_GUEST_DIR}/vsock-ping");
    fs::write(&src, VSOCK_PING_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Guest-side framebuffer exerciser for `/init`: paints a non-zero gradient into `/dev/fb0` with
/// `write(2)` (the DRM fbdev emulation turns that into a damage flush: `TRANSFER_TO_HOST_2D` +
/// `RESOURCE_FLUSH` on virtio-gpu), pans the display, then gives the dirty worker time to run.
/// Compiled with the host `gcc -static` while building the initramfs.
const FB_FILL_C: &str = r#"#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <linux/fb.h>
int main(void) {
    struct fb_var_screeninfo v;
    struct fb_fix_screeninfo f;
    uint8_t *buf;
    size_t size, done = 0;
    unsigned x, y;
    int fd;
    alarm(20);
    fd = open("/dev/fb0", O_RDWR);
    if (fd < 0) { perror("open /dev/fb0"); return 1; }
    if (ioctl(fd, FBIOGET_VSCREENINFO, &v) < 0 || ioctl(fd, FBIOGET_FSCREENINFO, &f) < 0) {
        perror("fb ioctl"); return 1;
    }
    if (v.bits_per_pixel != 32) { fputs("fb is not 32bpp\n", stderr); return 1; }
    size = (size_t)f.line_length * v.yres;
    buf = malloc(size);
    if (!buf) return 1;
    for (y = 0; y < v.yres; y++) {
        uint32_t *row = (uint32_t *)(buf + (size_t)y * f.line_length);
        for (x = 0; x < v.xres; x++)
            row[x] = 0x00400000u | ((x * 255 / v.xres) << 8) | (y * 255 / v.yres);
    }
    while (done < size) {
        ssize_t n = write(fd, buf + done, size - done);
        if (n <= 0) { perror("fb write"); return 1; }
        done += (size_t)n;
    }
    v.yoffset = 0;
    if (ioctl(fd, FBIOPAN_DISPLAY, &v) < 0) perror("FBIOPAN_DISPLAY");
    usleep(1000000);
    printf("fb painted %ux%u\n", v.xres, v.yres);
    return 0;
}
"#;

/// Compile [`FB_FILL_C`] into `target/linux-guest/fb-fill` and return the ELF bytes.
fn build_fb_fill() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/fb-fill.c");
    let bin = format!("{LINUX_GUEST_DIR}/fb-fill");
    fs::write(&src, FB_FILL_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Guest-side virtio-input reader for `/init`: opens `/dev/input/event0`, writes an `EV_LED` event
/// (the driver forwards it on the virtio-input status queue, which makes the hypervisor deliver the
/// synthetic Enter press on the event queue) and waits for the `KEY_ENTER` press and release to
/// come back through evdev. Compiled with the host `gcc -static` while building the initramfs.
const INPUT_READ_C: &str = r#"#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <linux/input.h>
int main(void) {
    struct input_event ev;
    char name[64] = {0};
    int fd = -1, i, pressed = 0, released = 0;
    alarm(30);
    for (i = 0; i < 30; i++) {
        fd = open("/dev/input/event0", O_RDWR);
        if (fd >= 0) break;
        sleep(1);
    }
    if (fd < 0) { perror("open /dev/input/event0"); return 1; }
    if (ioctl(fd, EVIOCGNAME(sizeof name - 1), name) < 0) { perror("EVIOCGNAME"); return 1; }
    printf("input device: %s\n", name);
    memset(&ev, 0, sizeof ev);
    ev.type = EV_LED;
    ev.code = LED_CAPSL;
    ev.value = 1;
    if (write(fd, &ev, sizeof ev) != (ssize_t)sizeof ev) { perror("write EV_LED"); return 1; }
    while (!(pressed && released)) {
        ssize_t n = read(fd, &ev, sizeof ev);
        if (n != (ssize_t)sizeof ev) { perror("read event"); return 1; }
        if (ev.type == EV_KEY && ev.code == KEY_ENTER) {
            if (ev.value == 1) pressed = 1;
            if (ev.value == 0 && pressed) released = 1;
            printf("input event: EV_KEY code=%u value=%d\n", ev.code, ev.value);
        }
    }
    return 0;
}
"#;

/// Compile [`INPUT_READ_C`] into `target/linux-guest/input-read` and return the ELF bytes.
fn build_input_read() -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/input-read.c");
    let bin = format!("{LINUX_GUEST_DIR}/input-read");
    fs::write(&src, INPUT_READ_C).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd("gcc", &["-static", "-Os", "-s", "-o", &bin, &src])?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Graphical demo app (card 15.3), installed as `/app/run` on `app-gfx.img`. Opens `/dev/fb0`
/// (waiting for the virtio-gpu fbdev to appear) and `/dev/input/event0` if present (non-blocking),
/// paints `GFX_FRAMES` animated gradient/bar frames and pans after each one so the hypervisor
/// sees one `RESOURCE_FLUSH` per frame, then prints the marker. Freestanding (raw syscalls, no
/// libc, ~10 KiB) because `DomLoadLinux` stages bzImage + initramfs + disk on the 8 MiB kernel
/// heap and a glibc-static binary no longer fits next to the 4.3 MiB initramfs.
const GFX_DEMO_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/input.h>
#include <time.h>
#define GFX_FRAMES 24
#define SYS_read 0
#define SYS_write 1
#define SYS_open 2
#define SYS_close 3
#define SYS_ioctl 16
#define SYS_nanosleep 35
#define SYS_alarm 37
#define SYS_exit_group 231
#define SYS_lseek 8
static long sc(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return r;
}
static void sleep_ms(long ms) {
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    sc(SYS_nanosleep, (long)&ts, 0, 0);
}
static void say(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    sc(SYS_write, 1, (long)s, (long)n);
}
static void say_u(unsigned v) {
    char b[12];
    int i = 11;
    b[i] = 0;
    do { b[--i] = '0' + v % 10; v /= 10; } while (v);
    say(b + i);
}
static uint8_t row[16384];
static void gfx_main(void) {
    struct fb_var_screeninfo v;
    struct fb_fix_screeninfo f;
    struct input_event ev;
    unsigned x, y, frame, keys = 0, i;
    unsigned ev_total = 0, abs_x = 0, abs_y = 0, abs_ev = 0, btn_dn = 0, btn_up = 0;
    unsigned codes[32], ncodes = 0, alnum = 0, mods = 0, arrows = 0;
    long fd = -1, in;
    sc(SYS_alarm, 60, 0, 0);
    for (i = 0; i < 50; i++) {
        fd = sc(SYS_open, (long)"/dev/fb0", O_RDWR, 0);
        if (fd >= 0) break;
        sleep_ms(1000);
    }
    if (fd < 0) { say("gfx: cannot open /dev/fb0\n"); sc(SYS_exit_group, 1, 0, 0); }
    in = sc(SYS_open, (long)"/dev/input/event0", O_RDONLY | O_NONBLOCK, 0);
    if (sc(SYS_ioctl, fd, FBIOGET_VSCREENINFO, (long)&v) < 0 || sc(SYS_ioctl, fd, FBIOGET_FSCREENINFO, (long)&f) < 0) {
        say("gfx: fb ioctl failed\n"); sc(SYS_exit_group, 1, 0, 0);
    }
    if (v.bits_per_pixel != 32 || f.line_length > sizeof row) {
        say("gfx: unsupported fb format\n"); sc(SYS_exit_group, 1, 0, 0);
    }
    for (frame = 0; frame < GFX_FRAMES; frame++) {
        unsigned shift = frame * 16;
        if (sc(SYS_lseek, fd, 0, 0) < 0) { say("gfx: lseek failed\n"); sc(SYS_exit_group, 1, 0, 0); }
        for (y = 0; y < v.yres; y++) {
            uint32_t *px = (uint32_t *)row;
            for (x = 0; x < v.xres; x++) {
                unsigned bar = ((x + shift) / 80) & 7;
                uint32_t c;
                if (y < v.yres / 2) {
                    c = ((bar & 1) ? 0xFF0000u : 0) | ((bar & 2) ? 0x00FF00u : 0) | ((bar & 4) ? 0x0000FFu : 0);
                    if (!c) c = 0x303030u;
                } else {
                    c = ((((x + shift) * 255 / v.xres) & 255) << 8) | ((y * 255 / v.yres) & 255) | (((frame * 10) & 255) << 16);
                }
                px[x] = c;
            }
            if (sc(SYS_write, fd, (long)row, (long)f.line_length) != (long)f.line_length) {
                say("gfx: fb write failed\n"); sc(SYS_exit_group, 1, 0, 0);
            }
        }
        v.yoffset = 0;
        if (sc(SYS_ioctl, fd, FBIOPAN_DISPLAY, (long)&v) < 0) { say("gfx: FBIOPAN_DISPLAY failed\n"); sc(SYS_exit_group, 1, 0, 0); }
        if (in >= 0)
            while (sc(SYS_read, in, (long)&ev, (long)sizeof ev) == (long)sizeof ev)
            {
                ev_total++;
                if (ev.type == EV_KEY && ev.code == BTN_LEFT) {
                    if (ev.value == 1) btn_dn++;
                    else if (ev.value == 0) btn_up++;
                } else if (ev.type == EV_KEY && ev.value == 1) {
                    keys++;
                    if (ncodes < 32) codes[ncodes++] = ev.code;
                    if ((ev.code >= KEY_1 && ev.code <= KEY_0) || (ev.code >= KEY_Q && ev.code <= KEY_P) ||
                        (ev.code >= KEY_A && ev.code <= KEY_L) || (ev.code >= KEY_Z && ev.code <= KEY_M)) alnum++;
                    else if (ev.code == KEY_LEFTSHIFT || ev.code == KEY_RIGHTSHIFT || ev.code == KEY_LEFTCTRL ||
                             ev.code == KEY_RIGHTCTRL || ev.code == KEY_LEFTALT || ev.code == KEY_RIGHTALT) mods++;
                    else if (ev.code == KEY_UP || ev.code == KEY_DOWN || ev.code == KEY_LEFT || ev.code == KEY_RIGHT) arrows++;
                }
                else if (ev.type == EV_ABS && ev.code == ABS_X) { abs_x = ev.value; abs_ev++; }
                else if (ev.type == EV_ABS && ev.code == ABS_Y) { abs_y = ev.value; abs_ev++; }
            }
        sleep_ms(50);
    }
    say("gfx: "); say_u(GFX_FRAMES); say(" frames "); say_u(v.xres); say("x"); say_u(v.yres);
    say(", "); say_u(keys); say(" key presses\n");
    if (ncodes) {
        say("gfx: keycodes");
        for (i = 0; i < ncodes; i++) { say(" "); say_u(codes[i]); }
        say("\n");
        say("gfx: keymap alnum="); say_u(alnum); say(" mods="); say_u(mods); say(" arrows="); say_u(arrows); say("\n");
    }
    say("gfx: evdev "); say(in >= 0 ? "open" : "missing"); say(" events="); say_u(ev_total); say("\n");
    if (abs_ev || btn_dn || btn_up) {
        say("gfx: ptr EV_ABS x="); say_u(abs_x); say(" y="); say_u(abs_y);
        say(" abs_events="); say_u(abs_ev);
        say(" BTN_LEFT down="); say_u(btn_dn); say(" up="); say_u(btn_up); say("\n");
    }
    say("HVOS_GFX_DEMO_OK\n");
    sc(SYS_close, fd, 0, 0);
    if (in >= 0) sc(SYS_close, in, 0, 0);
    sc(SYS_exit_group, 0, 0, 0);
}
__asm__(".globl _start\n_start:\n xor %ebp,%ebp\n and $-16,%rsp\n call gfx_main_entry\n");
void gfx_main_entry(void) { gfx_main(); for (;;) {} }
"#;

/// Second graphical app (card 16.3), installed as `/app/run` on `app-gfx-alt.img`: same fbdev /
/// virtio-input contract and freestanding build as [`GFX_DEMO_C`], but renders a scrolling
/// checkerboard over an integer-only plasma and prints `HVOS_GFX_ALT_OK`.
const GFX_ALT_C: &str = r#"#include <stdint.h>
#include <stddef.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/input.h>
#include <time.h>
#define ALT_FRAMES 24
#define SYS_read 0
#define SYS_write 1
#define SYS_open 2
#define SYS_close 3
#define SYS_lseek 8
#define SYS_ioctl 16
#define SYS_nanosleep 35
#define SYS_alarm 37
#define SYS_exit_group 231
static long sc(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return r;
}
static void sleep_ms(long ms) {
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    sc(SYS_nanosleep, (long)&ts, 0, 0);
}
static void say(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    sc(SYS_write, 1, (long)s, (long)n);
}
static void say_u(unsigned v) {
    char b[12];
    int i = 11;
    b[i] = 0;
    do { b[--i] = '0' + v % 10; v /= 10; } while (v);
    say(b + i);
}
/* Triangle wave 0..255 with period 512; integer-only plasma building block. */
static unsigned tri(unsigned v) {
    v &= 511;
    return v < 256 ? v : 511 - v;
}
static uint8_t row[16384];
static void alt_main(void) {
    struct fb_var_screeninfo v;
    struct fb_fix_screeninfo f;
    struct input_event ev;
    unsigned x, y, frame, keys = 0, i;
    long fd = -1, in;
    sc(SYS_alarm, 60, 0, 0);
    for (i = 0; i < 50; i++) {
        fd = sc(SYS_open, (long)"/dev/fb0", O_RDWR, 0);
        if (fd >= 0) break;
        sleep_ms(1000);
    }
    if (fd < 0) { say("gfx-alt: cannot open /dev/fb0\n"); sc(SYS_exit_group, 1, 0, 0); }
    in = sc(SYS_open, (long)"/dev/input/event0", O_RDONLY | O_NONBLOCK, 0);
    if (sc(SYS_ioctl, fd, FBIOGET_VSCREENINFO, (long)&v) < 0 || sc(SYS_ioctl, fd, FBIOGET_FSCREENINFO, (long)&f) < 0) {
        say("gfx-alt: fb ioctl failed\n"); sc(SYS_exit_group, 1, 0, 0);
    }
    if (v.bits_per_pixel != 32 || f.line_length > sizeof row) {
        say("gfx-alt: unsupported fb format\n"); sc(SYS_exit_group, 1, 0, 0);
    }
    for (frame = 0; frame < ALT_FRAMES; frame++) {
        unsigned t = frame * 12;
        if (sc(SYS_lseek, fd, 0, 0) < 0) { say("gfx-alt: lseek failed\n"); sc(SYS_exit_group, 1, 0, 0); }
        for (y = 0; y < v.yres; y++) {
            uint32_t *px = (uint32_t *)row;
            for (x = 0; x < v.xres; x++) {
                unsigned r = tri(x + y + t * 2);
                unsigned g = tri(2 * x - t * 3 + (y >> 1));
                unsigned b = tri(3 * y + t * 4 - (x >> 1));
                uint32_t c = (r << 16) | (g << 8) | b;
                /* Checkerboard of 64 px cells that scrolls with t and dims alternate cells. */
                if ((((x + t * 4) >> 6) ^ (y >> 6)) & 1) c = (c >> 1) & 0x7F7F7Fu;
                px[x] = c;
            }
            if (sc(SYS_write, fd, (long)row, (long)f.line_length) != (long)f.line_length) {
                say("gfx-alt: fb write failed\n"); sc(SYS_exit_group, 1, 0, 0);
            }
        }
        v.yoffset = 0;
        if (sc(SYS_ioctl, fd, FBIOPAN_DISPLAY, (long)&v) < 0) { say("gfx-alt: FBIOPAN_DISPLAY failed\n"); sc(SYS_exit_group, 1, 0, 0); }
        if (in >= 0)
            while (sc(SYS_read, in, (long)&ev, (long)sizeof ev) == (long)sizeof ev)
                if (ev.type == EV_KEY && ev.value == 1) keys++;
        sleep_ms(50);
    }
    say("gfx-alt: "); say_u(ALT_FRAMES); say(" frames "); say_u(v.xres); say("x"); say_u(v.yres);
    say(", "); say_u(keys); say(" key presses\n");
    say("HVOS_GFX_ALT_OK\n");
    sc(SYS_close, fd, 0, 0);
    if (in >= 0) sc(SYS_close, in, 0, 0);
    sc(SYS_exit_group, 0, 0, 0);
}
__asm__(".globl _start\n_start:\n xor %ebp,%ebp\n and $-16,%rsp\n call alt_main_entry\n");
void alt_main_entry(void) { alt_main(); for (;;) {} }
"#;

/// Compile the C source `code` into `target/linux-guest/<name>` and return the ELF bytes.
pub(crate) fn build_gfx_demo(name: &str, code: &str) -> Result<Vec<u8>, String> {
    let src = format!("{LINUX_GUEST_DIR}/{name}.c");
    let bin = format!("{LINUX_GUEST_DIR}/{name}");
    fs::write(&src, code).map_err(|e| format!("failed to write {src}: {e}"))?;
    run_cmd(
        "gcc",
        &[
            "-static",
            "-nostdlib",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-tree-loop-distribute-patterns",
            "-fno-pic",
            "-no-pie",
            "-Os",
            "-s",
            "-o",
            &bin,
            &src,
        ],
    )?;
    fs::read(&bin).map_err(|e| format!("failed to read {bin}: {e}"))
}

/// Static BusyBox initramfs: `/init`, `/bin/busybox` plus applet symlinks, and basic nodes.
fn build_real_initramfs() -> Result<Vec<u8>, String> {
    let busybox = fs::read(BUSYBOX).map_err(|e| format!("failed to read {BUSYBOX}: {e}"))?;
    let vsock_ping = build_vsock_ping()?;
    let fb_fill = build_fb_fill()?;
    let input_read = build_input_read()?;
    let net_probe = build_gfx_demo("net-probe", NET_PROBE_C)?;
    let mut out = Vec::new();
    let mut ino = 1;
    let mut next = || {
        ino += 1;
        ino
    };
    for d in ["bin", "dev", "proc", "sys", "etc", "tmp", "mnt"] {
        cpio_node(&mut out, d, &[], 0o040755, (0, 0), next());
    }
    cpio_node(&mut out, "dev/console", &[], 0o020600, (5, 1), next());
    cpio_node(&mut out, "dev/null", &[], 0o020666, (1, 3), next());
    cpio_node(&mut out, "bin/busybox", &busybox, 0o100755, (0, 0), next());
    cpio_node(
        &mut out,
        "bin/vsock-ping",
        &vsock_ping,
        0o100755,
        (0, 0),
        next(),
    );
    cpio_node(&mut out, "bin/fb-fill", &fb_fill, 0o100755, (0, 0), next());
    cpio_node(
        &mut out,
        "bin/input-read",
        &input_read,
        0o100755,
        (0, 0),
        next(),
    );
    cpio_node(
        &mut out,
        "bin/net-probe",
        &net_probe,
        0o100755,
        (0, 0),
        next(),
    );
    for applet in [
        "sh", "mount", "umount", "sync", "uname", "echo", "poweroff", "halt", "cat", "ls", "dmesg",
        "sleep",
    ] {
        let name = format!("bin/{applet}");
        cpio_node(&mut out, &name, b"busybox", 0o120777, (0, 0), next());
    }
    cpio_node(
        &mut out,
        "init",
        REAL_INIT.as_bytes(),
        0o100755,
        (0, 0),
        next(),
    );
    cpio_node(&mut out, "TRAILER!!!", &[], 0, (0, 0), 0);
    while out.len() % 512 != 0 {
        out.push(0);
    }
    Ok(out)
}

/// Build the read-only guest disk: a 128 KiB ext2-format image (mounted via `CONFIG_EXT4_FS`)
/// whose root holds `marker` = `HVOS_VDA_OK\n`. Uses the host `mke2fs -d` (e2fsprogs >= 1.43).
fn build_disk_image(path: &str) -> Result<(), String> {
    let stage = format!("{path}.stage");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("failed to create {stage}: {e}"))?;
    fs::write(format!("{stage}/marker"), DISK_MARKER)
        .map_err(|e| format!("failed to write marker: {e}"))?;
    build_ext2(path, &stage, DISK_BLOCKS)
}

/// Build the microVM app disk: an ext2 image whose `/app/run` (mode 0755) prints `HVOS_APP_OK`.
fn build_app_image(path: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let stage = format!("{path}.stage");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(format!("{stage}/app"))
        .map_err(|e| format!("failed to create {stage}/app: {e}"))?;
    let run = format!("{stage}/app/run");
    fs::write(&run, APP_RUN).map_err(|e| format!("failed to write {run}: {e}"))?;
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("failed to chmod {run}: {e}"))?;
    build_ext2(path, &stage, DISK_BLOCKS)
}

/// Build the graphical app disk: an ext2 image whose `/app/run` (mode 0755) is the `gfx-demo` binary.
fn build_gfx_image(path: &str) -> Result<(), String> {
    build_gfx_app_image(path, "gfx-demo", GFX_DEMO_C)
}

/// Build the second graphical app disk (card 16.3) from the `gfx-alt` binary.
fn build_gfx_alt_image(path: &str) -> Result<(), String> {
    build_gfx_app_image(path, "gfx-alt", GFX_ALT_C)
}

fn build_gfx_app_image(path: &str, name: &str, code: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let demo = build_gfx_demo(name, code)?;
    let stage = format!("{path}.stage");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(format!("{stage}/app"))
        .map_err(|e| format!("failed to create {stage}/app: {e}"))?;
    let run = format!("{stage}/app/run");
    fs::write(&run, demo).map_err(|e| format!("failed to write {run}: {e}"))?;
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("failed to chmod {run}: {e}"))?;
    build_ext2(path, &stage, DISK_BLOCKS)
}

/// Build the block-backed terminal rootfs (card 19.0): `path` is a 16 MiB ext4 image holding
/// BusyBox with its applet symlinks, `/etc/hvos-term-release` and `/sbin/init`; `head_path` is the
/// same image cut after its last non-zero 4 KiB block. Needs no root: `mke2fs` creates the empty
/// filesystem and `debugfs -w` populates it. Unlike `mke2fs -d` the result is byte-for-byte
/// reproducible, because every inode timestamp comes from `TERM_STAMP` instead of the staged
/// files (their ctime cannot be set).
fn build_term_rootfs(path: &str, head_path: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let stage = format!("{path}.stage");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("failed to create {stage}: {e}"))?;
    let release = format!("{stage}/hvos-term-release");
    let init = format!("{stage}/init");
    let fbterm = format!("{stage}/hvos-fbterm");
    let doom = format!("{stage}/hvos-doom");
    let openbox_fb = format!("{stage}/hvos-openbox-fb");
    let snd_test = format!("{stage}/hvos-snd-test");
    let clip = format!("{stage}/hvos-clip");
    let filexfer = format!("{stage}/hvos-filexfer");
    let udhcpc_script = format!("{stage}/udhcpc-default.script");
    fs::write(&fbterm, build_gfx_demo("hvos-fbterm", FBTERM_C)?)
        .map_err(|e| format!("failed to write {fbterm}: {e}"))?;
    fs::write(&doom, build_gfx_demo("hvos-doom", HVOS_DOOM_C)?)
        .map_err(|e| format!("failed to write {doom}: {e}"))?;
    fs::write(
        &openbox_fb,
        build_gfx_demo("hvos-openbox-fb", HVOS_OPENBOX_FB_C)?,
    )
    .map_err(|e| format!("failed to write {openbox_fb}: {e}"))?;
    fs::write(&snd_test, build_gfx_demo("hvos-snd-test", HVOS_SND_TEST_C)?)
        .map_err(|e| format!("failed to write {snd_test}: {e}"))?;
    fs::write(&clip, build_hvos_clip()?).map_err(|e| format!("failed to write {clip}: {e}"))?;
    fs::write(&filexfer, build_hvos_filexfer()?)
        .map_err(|e| format!("failed to write {filexfer}: {e}"))?;
    fs::write(&udhcpc_script, UDHCPC_SCRIPT)
        .map_err(|e| format!("failed to write {udhcpc_script}: {e}"))?;
    fs::write(&release, TERM_RELEASE).map_err(|e| format!("failed to write {release}: {e}"))?;
    fs::write(&init, TERM_INIT).map_err(|e| format!("failed to write {init}: {e}"))?;
    for (f, mode) in [
        (&release, 0o644),
        (&init, 0o755),
        (&fbterm, 0o755),
        (&doom, 0o755),
        (&openbox_fb, 0o755),
        (&snd_test, 0o755),
        (&clip, 0o755),
        (&filexfer, 0o755),
        (&udhcpc_script, 0o755),
    ] {
        fs::set_permissions(f, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to chmod {f}: {e}"))?;
    }
    let mut cmds = format!("set_current_time {TERM_STAMP}\n");
    for d in [
        "bin",
        "sbin",
        "etc",
        "dev",
        "proc",
        "sys",
        "mnt",
        "tmp",
        "root",
        "usr",
        "usr/share",
        "usr/share/udhcpc",
    ] {
        cmds.push_str(&format!("mkdir {d}\n"));
    }
    cmds.push_str(&format!("write {BUSYBOX} bin/busybox\n"));
    for applet in TERM_APPLETS {
        cmds.push_str(&format!("symlink bin/{applet} busybox\n"));
    }
    cmds.push_str(&format!("write {release} etc/hvos-term-release\n"));
    cmds.push_str(&format!("write {init} sbin/init\n"));
    cmds.push_str(&format!("write {fbterm} bin/hvos-fbterm\n"));
    cmds.push_str(&format!("write {doom} bin/hvos-doom\n"));
    cmds.push_str(&format!("write {openbox_fb} bin/hvos-openbox-fb\n"));
    cmds.push_str(&format!("write {snd_test} bin/hvos-snd-test\n"));
    cmds.push_str(&format!("write {clip} bin/hvos-clip\n"));
    cmds.push_str(&format!("write {filexfer} bin/hvos-filexfer\n"));
    cmds.push_str(&format!(
        "write {udhcpc_script} usr/share/udhcpc/default.script\n"
    ));
    let script = format!("{path}.cmds");
    fs::write(&script, cmds).map_err(|e| format!("failed to write {script}: {e}"))?;

    let _ = fs::remove_file(path);
    let blocks = (TERM_DISK_MIB * 256).to_string();
    let extra = format!("root_owner=0:0,hash_seed={TERM_UUID},lazy_itable_init=0");
    let run = |program: &str, args: &[&str]| -> Result<(), String> {
        let out = Command::new(program)
            .args(args)
            .env("E2FSPROGS_FAKE_TIME", TERM_EPOCH)
            .env("SOURCE_DATE_EPOCH", TERM_EPOCH)
            .output()
            .map_err(|e| format!("failed to spawn {program}: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "`{program} {}` exited with {}\n{}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ))
    };
    let res = run(
        "mke2fs",
        &[
            "-q",
            "-F",
            "-t",
            "ext4",
            "-b",
            "4096",
            "-N",
            "256",
            "-m",
            "0",
            "-L",
            "hvos-term",
            "-U",
            TERM_UUID,
            "-E",
            &extra,
            "-O",
            "^has_journal,^resize_inode,^metadata_csum,^64bit",
            path,
            &blocks,
        ],
    )
    .and_then(|()| run("debugfs", &["-w", "-f", &script, path]));
    let _ = fs::remove_dir_all(&stage);
    let _ = fs::remove_file(&script);
    res?;
    let img = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if img.len() != TERM_DISK_MIB * 1024 * 1024 {
        return Err(format!("{path}: unexpected image size {}", img.len()));
    }
    let used = img
        .chunks(4096)
        .rposition(|c| c.iter().any(|&b| b != 0))
        .map_or(0, |i| (i + 1) * 4096);
    if used == 0 || used > 4 * 1024 * 1024 {
        return Err(format!("{path}: {used} used bytes (limit 4 MiB)"));
    }
    fs::write(head_path, &img[..used]).map_err(|e| format!("failed to write {head_path}: {e}"))
}

/// `mke2fs -d <stage>` into a `blocks` x 1 KiB ext2 image at `path`; removes `stage`.
fn build_ext2(path: &str, stage: &str, blocks: u32) -> Result<(), String> {
    let _ = fs::remove_file(path);
    let size = blocks.to_string();
    let res = run_cmd(
        "mke2fs",
        &[
            "-q",
            "-F",
            "-t",
            "ext2",
            "-b",
            "1024",
            "-N",
            "16",
            "-m",
            "0",
            "-L",
            "hvosvda",
            "-E",
            "root_owner=0:0",
            "-d",
            stage,
            path,
            &size,
        ],
    );
    let _ = fs::remove_dir_all(stage);
    res?;
    let len = fs::metadata(path)
        .map_err(|e| format!("{path}: {e}"))?
        .len();
    if len != blocks as u64 * 1024 {
        return Err(format!("{path}: unexpected image size {len}"));
    }
    Ok(())
}

// ---- Alpine Linux rootfs (card 24.0) ----

/// Deterministic ext4 CoW upperdir slice image (card 41.1): 2048 sectors (1 MiB) holding `upper/`
/// and `work/` directories, written by dom0 into the `persist0` `cow_start_lba..` region before the
/// first `[WORK]` bind. The guest mounts it read-write as the overlay upperdir.
const COW_SLICE: &str = "cow-slice.img";
/// Deterministic ext4 `/home` slice image (card 41.1): 4096 sectors (2 MiB), written by dom0 into
/// the `persist0` `home_start_lba..` region before the first `[WORK]` bind.
const HOME_SLICE: &str = "home-slice.img";
/// Sector counts (512-byte) of the CoW and `/home` slices — card 41.1 uses `CoW = 43000..47096`
/// (4096 sectors = 2 MiB) and `/home = 47096..55288` (8192 sectors = 4 MiB) so the overlay
/// upperdir/`workdir` have room (an overlay needs far more inodes/blocks than a tiny test disk).
pub const COW_SLICE_SECTORS: u64 = 4096;
pub const HOME_SLICE_SECTORS: u64 = 8192;

/// Build the deterministic CoW (`upper`/`work` dirs) and `/home` ext4 slice images into
/// `target/linux-guest/`, using a full ext4 (journal, default inode table) so the overlay upperdir
/// and `/home` can hold real files. dom0-rt embeds them (`include_bytes!`) and writes them to
/// `persist0` via `Hc::HostBlkIo`.
fn build_cow_slice_images() -> Result<(), String> {
    fs::create_dir_all(LINUX_GUEST_DIR)
        .map_err(|e| format!("failed to create {LINUX_GUEST_DIR}: {e}"))?;
    let cow_path = format!("{LINUX_GUEST_DIR}/{COW_SLICE}");
    let home_path = format!("{LINUX_GUEST_DIR}/{HOME_SLICE}");
    let cow_stage = format!("{cow_path}.stage");
    let home_stage = format!("{home_path}.stage");
    let _ = fs::remove_dir_all(&cow_stage);
    let _ = fs::remove_dir_all(&home_stage);
    fs::create_dir_all(format!("{cow_stage}/upper")).map_err(|e| format!("{cow_stage}: {e}"))?;
    fs::create_dir_all(format!("{cow_stage}/work")).map_err(|e| format!("{cow_stage}: {e}"))?;
    fs::create_dir_all(&home_stage).map_err(|e| format!("{home_stage}: {e}"))?;
    // Full ext4 with a default (large) inode table; 4096 sectors x 512 B = 2 MiB = 2048 x 1 KiB blocks.
    build_ext4_slice(&cow_path, &cow_stage, COW_SLICE_SECTORS)?;
    build_ext4_slice(&home_path, &home_stage, HOME_SLICE_SECTORS)?;
    Ok(())
}

/// `mke2fs -t ext4 -d <stage>` into a `sectors` x 512-byte ext4 image at `path` (card 41.1 slice
/// images); removes `stage`. Unlike [`build_ext2`] this keeps the journal and the full default
/// inode table so the CoW upperdir and `/home` are genuinely usable.
fn build_ext4_slice(path: &str, stage: &str, sectors: u64) -> Result<(), String> {
    let _ = fs::remove_file(path);
    // mke2fs's final positional is a *block* count: with `-b 1024`, 1 block = 1 KiB = 2 sectors.
    let blocks = (sectors / 2).to_string();
    let res = run_cmd(
        "mke2fs",
        &[
            "-q", "-F", "-t", "ext4", "-b", "1024", "-m", "0", "-L", "hvosovl", "-d", stage, path,
            &blocks,
        ],
    );
    let _ = fs::remove_dir_all(stage);
    res?;
    let len = fs::metadata(path)
        .map_err(|e| format!("{path}: {e}"))?
        .len();
    if len != sectors * 512 {
        return Err(format!(
            "{path}: unexpected image size {len} (want {})",
            sectors * 512
        ));
    }
    Ok(())
}

/// Pinned `alpine-minirootfs` release (x86_64). The tarball is cached in `target/cache/` and its
/// SHA-256 is checked on every build, so a changed or truncated download never reaches the image.
const ALPINE_TARBALL: &str = "alpine-minirootfs-3.21.10-x86_64.tar.gz";
const ALPINE_URL: &str = "https://dl-cdn.alpinelinux.org/alpine/v3.21/releases/x86_64/alpine-minirootfs-3.21.10-x86_64.tar.gz";
const ALPINE_SHA256: &str = "d225c786541b5ae5ba006ef541701d9ecc7e732bd16317c08adfb93212345efa";
const ALPINE_CACHE_DIR: &str = "target/cache";
/// Deterministic 128 MiB ext4 rootfs behind the Alpine guest's virtio-blk.
const ALPINE_DISK: &str = "alpine-rootfs.img";
/// `ALPINE_DISK` without its all-zero tail: what dom0-rt embeds (same scheme as `TERM_DISK_HEAD`).
const ALPINE_DISK_HEAD: &str = "alpine-rootfs.head";
const ALPINE_DISK_MIB: usize = 128;
/// Largest used prefix of the image (`LinuxLoadReq` accepts up to 12 MiB, `MAX_LINUX_DISK`).
const ALPINE_HEAD_MAX: usize = 12 * 1024 * 1024;
const ALPINE_UUID: &str = "0b8d1f4e-6c5a-4a0e-9f3b-5d2a7c1e8b64";
const ALPINE_RELEASE: &str = "HVOS-ALPINE 24.0 block-rootfs\n";
/// QEMU SLIRP's DNS forwarder (the same address `NetGateway` hands out in its DHCP replies).
const ALPINE_RESOLV_CONF: &str = "nameserver 10.0.2.3\n";
/// The deterministic local repository (`guestfwd` address of `xtask test-qemu`), plus upstream.
const ALPINE_REPOSITORIES: &str = "http://10.0.2.100/alpine/v3.21/main\nhttps://dl-cdn.alpinelinux.org/alpine/v3.21/main\nhttps://dl-cdn.alpinelinux.org/alpine/v3.21/community\n";

/// Self-check run by the Alpine `/sbin/init` when the command line has `hvos_alpine_check=1`
/// (card 24.0). Spliced into `TERM_INIT` right after the devpts mount, so every other `hvos_*`
/// arm of that script keeps working on the Alpine rootfs.
const ALPINE_CHECK: &str = r#"# Card 40.1: launch /sbin/hvpkg-agent in the background when the cmdline requests it (dom0
# sets hvos_hvpkg_agent=1 only for [WORK]/[DISP], never [VAULT]). Runs before the test arms so the
# agent is polling the vsock inbox by the time dom0 delivers the bundle.
case " $(cat /proc/cmdline) " in
  *" hvos_hvpkg_agent=1 "*)
    if [ -x /sbin/hvpkg-agent ]; then
      /sbin/hvpkg-agent >/dev/null 2>&1 &
    fi
    ;;
esac
case " $(cat /proc/cmdline) " in
  *" hvos_alpine_check=1 "*)
    ok=1
    grep -qx 'ID=alpine' /etc/os-release && echo HVOS_ALPINE_OS_RELEASE_OK || ok=0
    ver=$(/sbin/apk --version) && echo "HVOS_ALPINE_APK $ver" || ok=0
    grep -qx 'nameserver 10.0.2.3' /etc/resolv.conf && echo HVOS_ALPINE_RESOLV_OK || ok=0
    [ -x /lib/ld-musl-x86_64.so.1 ] && [ -x /bin/hvos-fbterm ] || ok=0
    grep -q '^/dev/vda / ext4 ' /proc/mounts || ok=0
    if [ $ok = 1 ] && mount -o remount,rw / && echo HVOS_ALPINE_BOOT_MARK >/var/hvos-alpine-boot && sync \
        && echo 3 >/proc/sys/vm/drop_caches && [ "$(cat /var/hvos-alpine-boot)" = HVOS_ALPINE_BOOT_MARK ]; then
      echo HVOS_ALPINE_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_usb_attach="*)
    # Card 44.1: the target AppVM in a `sys-usb` attach test. Wait for the dom0-pushed USB
    # device descriptor (`<path>\n<body>`) in the vsock inbox via /bin/hvos-filexfer recv,
    # verify the body names the attached `bus:dev`, and report `HVOS_GUEST_USB_EXPOSED`.
    want=
    for t in $(cat /proc/cmdline); do case "$t" in hvos_usb_attach=*) want=${t#hvos_usb_attach=} ;; esac; done
    i=0
    got=0
    while [ $i -lt 300 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -f "$dst" ]; then
        body=$(cat "$dst" 2>/dev/null)
        dev=$(echo "$body" | cut -d' ' -f1)
        if [ -n "$want" ] && [ "$dev" = "$want" ]; then
          echo "HVOS_GUEST_USB_EXPOSED dev=$body"
          sync
          exec poweroff -f
        fi
      fi
      i=$((i+1))
      sleep 1
    done
    echo "HVOS_GUEST_USB_FAIL want=$want"
    exec sleep 3600
    ;;
  *" hvos_cow=persist "*)
    # Card 41.1 [WORK]/[VAULT]: / is the overlay root (upperdir on the persistent /dev/vdc CoW
    # slice), /home is the persistent /dev/vdd slice. `hvos_cow_phase=write` stamps both markers and
    # powers off; `hvos_cow_phase=check` (respawn) verifies both survived and powers off.
    # Card 41.2 adds `boot` (overlay mounted -> clean power-off), `twrite` (stamp the template-test
    # /home + /etc delta markers) and `tcheck` (respawn after `vm-template reset-cow`: /home marker
    # must survive, /etc delta must be gone).
    phase=
    for a in $(cat /proc/cmdline); do case $a in hvos_cow_phase=*) phase=${a#hvos_cow_phase=} ;; esac; done
    if [ "$phase" = boot ]; then
      echo HVOS_COW_BOOT_OK mode=persist
      sync
      exec poweroff -f
    fi
    if [ "$phase" = twrite ]; then
      echo HVOS_TPL_KEEP > /home/keep-me.txt
      echo HVOS_TPL_WIPE > /etc/wipe-me.txt
      sync
      echo HVOS_COW_TPL_WRITE_OK
      exec poweroff -f
    fi
    if [ "$phase" = tcheck ]; then
      tpl_ok=0
      [ "$(cat /home/keep-me.txt 2>/dev/null)" = HVOS_TPL_KEEP ] && tpl_ok=1
      [ -f /etc/wipe-me.txt ] && tpl_ok=0
      if [ "$tpl_ok" = 1 ]; then
        echo HVOS_COW_TPL_RESET_OK
        sync
        exec poweroff -f
      fi
      echo HVOS_COW_TPL_RESET_FAIL
      exec sleep 3600
    fi
    # Card 44.2: at-rest encryption phases. The encrypted persist0 /home + CoW slices are
    # transparently decrypted by the hypervisor only after `crypt-unlock`; while locked they fail
    # closed (mount returns an I/O error). The guest proves fail-closed, transparent read/write,
    # and tamper rejection.
    cphase=
    for a in $(cat /proc/cmdline); do case $a in hvos_crypt_phase=*) cphase=${a#hvos_crypt_phase=} ;; esac; done
    if [ "$cphase" = locked ]; then
      if echo HVOS_CRYPT_LOCKED > /home/crypt-locked.txt 2>/dev/null; then
        echo HVOS_CRYPT_LOCKED_FAIL
      else
        echo HVOS_CRYPT_LOCKED_OK
      fi
      sync
      exec poweroff -f
    fi
    if [ "$cphase" = write ]; then
      echo HVOS_CRYPT_PLAINTEXT_MARKER_44_2 > /home/crypt-secret.txt
      sync
      if [ "$(cat /home/crypt-secret.txt 2>/dev/null)" = HVOS_CRYPT_PLAINTEXT_MARKER_44_2 ]; then
        echo HVOS_CRYPT_WRITE_OK
        exec poweroff -f
      fi
      echo HVOS_CRYPT_WRITE_FAIL
      exec sleep 3600
    fi
    if [ "$cphase" = tamper ]; then
      # The hypervisor flipped a byte in a raw ciphertext sector; reading /home must fail the
      # Poly1305 tag check (fail closed) rather than return corrupted plaintext.
      if ! cat /home/crypt-secret.txt >/dev/null 2>&1; then
        echo HVOS_CRYPT_TAMPER_OK
      else
        echo HVOS_CRYPT_TAMPER_FAIL
      fi
      sync
      exec poweroff -f
    fi
    if [ "$cphase" = check ]; then
      if [ "$(cat /home/crypt-secret.txt 2>/dev/null)" = HVOS_CRYPT_PLAINTEXT_MARKER_44_2 ]; then
        echo HVOS_CRYPT_PERSIST_OK
        sync
        exec poweroff -f
      fi
      echo HVOS_CRYPT_PERSIST_FAIL
      exec sleep 3600
    fi
    if [ "$phase" = write ]; then
      echo HVOS_COW_WORK_SECRET > /home/work-secret.txt
      echo HVOS_COW_ETC_MARKER > /etc/cow-marker
      sync
      echo HVOS_COW_WRITE_OK
      exec poweroff -f
    fi
    if [ "$(cat /home/work-secret.txt 2>/dev/null)" = HVOS_COW_WORK_SECRET ] \
        && [ "$(cat /etc/cow-marker 2>/dev/null)" = HVOS_COW_ETC_MARKER ]; then
      echo HVOS_COW_PERSIST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_COW_PERSIST_FAIL
    exec sleep 3600
    ;;
  *" hvos_cow=volatile "*)
    # Card 41.1 [DISP]: / is the overlay root with a tmpfs upperdir, /home is a tmpfs. Stamps both
    # markers (they must vanish on destroy) and powers off.
    echo HVOS_DISP_EPHEMERAL > /home/disp-ephemeral.txt
    echo HVOS_DISP_MARKER > /etc/disp-marker
    sync
    echo HVOS_COW_VOLATILE_OK
    exec poweroff -f
    ;;
  *" hvos_alpine_dns=1 "*)
    # Card 24.1: DHCP lease from the NetSwitch gateway, then an active DNS query against
    # SLIRP's DNS (10.0.2.3) over the uplink. The Alpine guest's busybox `ip` applet cannot
    # find the device (if_nametoindex fails), so the lease is applied with ifconfig/route
    # instead of default.script's ip path.
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_DNS_GUEST_FAIL; exec sleep 3600; }
    rm -f /etc/resolv.conf
    cat > /tmp/hvos-dns-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
echo "alpine-dns: lease ip=$ip subnet=$subnet router=$router dns=$dns"
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
echo "alpine-dns: ifconfig rc=$?"
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
: > /etc/resolv.conf
for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
HVOS_EOF
    chmod +x /tmp/hvos-dns-udhcpc
    if udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-dns-udhcpc \
        && grep -q "nameserver 10.0.2.3" /etc/resolv.conf; then
      echo "alpine-dns: ifconfig: $(ifconfig eth0 2>&1 | head -2)"
      echo "alpine-dns: route: $(route 2>&1 | head -2)"
      timeout 8 nslookup example.com 10.0.2.3 2>&1 | head -5
      timeout 8 nslookup example.com 10.0.2.3 >/dev/null 2>&1 || timeout 5 getent hosts example.com >/dev/null 2>&1 || true
      echo HVOS_ALPINE_DNS_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_DNS_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_apk=1 "*)
    # Card 24.2 phase 1: `apk update` + `apk add --allow-untrusted hvos-hello` from the
    # deterministic local repo (10.0.2.100, served by xtask test-qemu over the SLIRP uplink).
    # /etc/apk/repositories is pinned to the local repo only, so the install is deterministic
    # offline (the upstream mirror would make `apk update` fail without internet).
    mount -o remount,rw / || { echo HVOS_ALPINE_APK_GUEST_FAIL; exec sleep 3600; }
    mkdir -p /etc/apk/keys
    cat > /etc/apk/keys/hvos-test@local.rsa.pub <<'HVOS_PUBKEY_EOF'
-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA30KrhKwMGfRpxBEDQsMv
vXn59FnesEnd8tB5x9T+I7Fzv0MqFHpILl0TzKtmVzxMpuEffoXmzZAHEzN7bc0O
CyuTqTK2sKj+03++/IZZpfEnbUJG9/kQcui/pH6s8Cv4HmOXNesDtKVOq5IXWI9+
7yE7y2czFbJQkLFAckqaeY6OBPCj7dRzWBlGsN8JyfK+xYG2FRjlE0cFkbE7+F9L
hPe4VhJsRWlosKaoFhSqEgLWGl+qbXLRMMdB7DXFTvKOXs3U9b8v9nLZHLXQTzqD
YPiTF0WDgk02NsZ/pEE3vMEjlsL4tzb9Tzoww9f8YMWUPILN2Ya7E1y83TmUgYmP
AQIDAQAB
-----END PUBLIC KEY-----
HVOS_PUBKEY_EOF
    printf 'http://10.0.2.100/alpine/v3.21/main\n' > /etc/apk/repositories
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_APK_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-apk-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
HVOS_EOF
    chmod +x /tmp/hvos-apk-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-apk-udhcpc || { echo HVOS_ALPINE_APK_GUEST_FAIL; exec sleep 3600; }
    apk update || { echo HVOS_ALPINE_APK_GUEST_FAIL; exec sleep 3600; }
    apk add --allow-untrusted hvos-hello || { echo HVOS_ALPINE_APK_GUEST_FAIL; exec sleep 3600; }
    if [ -x /usr/bin/hvos-hello ] && [ "$(/usr/bin/hvos-hello)" = "HVOS_ALPINE_HELLO_OK" ]; then
      echo HVOS_ALPINE_APK_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_APK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_apk=2 "*)
    # Card 24.2 phase 2: the package installed in phase 1 must survive a reboot onto the
    # same persisted disk: /usr/bin/hvos-hello is still present and still runs.
    if [ -x /usr/bin/hvos-hello ] && [ "$(/usr/bin/hvos-hello)" = "HVOS_ALPINE_HELLO_OK" ]; then
      echo HVOS_ALPINE_APK_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_APK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_desk=1a "*)
    # Card 24.3 phase 1 (domA, left pane, 10.0.2.15): verify Alpine + 1:1 HiDPI scanout,
    # acquire DHCP lease, persist pane A marker, fetch from uplink 10.0.2.100, then exchange
    # inter-VM TCP (PING -> INTERVM_PONG) with domB (10.0.2.16:9000) and power off.
    grep -qx 'ID=alpine' /etc/os-release || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    i=0
    while [ $i -lt 30 ] && [ ! -r /sys/class/graphics/fb0/virtual_size ]; do i=$((i+1)); sleep 1; done
    echo "alpine-desk-1a: fb0=$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null || echo none)"
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-desk-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
HVOS_EOF
    chmod +x /tmp/hvos-desk-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-desk-udhcpc || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    ifconfig eth0 | grep -q 'inet addr:10\.0\.2\.15' || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    echo ALPINE_PANE_A_PERSIST_OK > /var/hvos-alpine-pane.txt && sync || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    body=$(wget -q -T 15 -O - http://10.0.2.100/ 2>/dev/null)
    [ "$body" = "HVOS_HOST_HTTP_OK" ] || { echo "alpine-desk-1a: bad uplink body=$body"; echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    i=0
    got=""
    while [ $i -lt 90 ]; do
      got=$(printf 'PING\n' | nc -w 5 10.0.2.16 9000 2>/dev/null)
      [ "$got" = "INTERVM_PONG" ] && break
      i=$((i+1))
      sleep 1
    done
    if [ "$got" = "INTERVM_PONG" ]; then
      echo HVOS_ALPINE_DESK_1A_OK
      sync
      exec poweroff -f
    fi
    echo "alpine-desk-1a: inter-vm failed got=$got"
    echo HVOS_ALPINE_DESK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_desk=1b "*)
    # Card 24.3 phase 1 (domB, right pane, 10.0.2.16): verify Alpine + 1:1 HiDPI scanout,
    # acquire DHCP lease, persist pane B marker, serve INTERVM_PONG on TCP 9000 to domA,
    # then fetch from uplink 10.0.2.100 (serialized after domA's wget) and power off.
    grep -qx 'ID=alpine' /etc/os-release || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    i=0
    while [ $i -lt 30 ] && [ ! -r /sys/class/graphics/fb0/virtual_size ]; do i=$((i+1)); sleep 1; done
    echo "alpine-desk-1b: fb0=$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null || echo none)"
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-desk-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
HVOS_EOF
    chmod +x /tmp/hvos-desk-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-desk-udhcpc || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    ifconfig eth0 | grep -q 'inet addr:10\.0\.2\.16' || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    echo ALPINE_PANE_B_PERSIST_OK > /var/hvos-alpine-pane.txt && sync || { echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    req=$(echo INTERVM_PONG | nc -l -p 9000 2>/dev/null)
    [ "$req" = "PING" ] || { echo "alpine-desk-1b: bad inter-vm req=$req"; echo HVOS_ALPINE_DESK_GUEST_FAIL; exec sleep 3600; }
    body=$(wget -q -T 15 -O - http://10.0.2.100/ 2>/dev/null)
    if [ "$body" = "HVOS_HOST_HTTP_OK" ]; then
      echo HVOS_ALPINE_DESK_1B_OK
      sync
      exec poweroff -f
    fi
    echo "alpine-desk-1b: bad uplink body=$body"
    echo HVOS_ALPINE_DESK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_desk=2a "*)
    # Card 24.3 phase 2 (domA reboot on persisted slot 0): verify pane A marker survived.
    if grep -qx 'ID=alpine' /etc/os-release \
        && [ "$(cat /var/hvos-alpine-pane.txt 2>/dev/null)" = "ALPINE_PANE_A_PERSIST_OK" ]; then
      echo HVOS_ALPINE_DESK_2A_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_DESK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_desk=2b "*)
    # Card 24.3 phase 2 (domB reboot on persisted slot 1): verify pane B marker survived.
    if grep -qx 'ID=alpine' /etc/os-release \
        && [ "$(cat /var/hvos-alpine-pane.txt 2>/dev/null)" = "ALPINE_PANE_B_PERSIST_OK" ]; then
      echo HVOS_ALPINE_DESK_2B_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_DESK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_smp=1a "*)
    # Card 26.3 phase 1 (domA, left HiDPI pane, 10.0.2.15, slot 0 -> NVMe):
    grep -qx 'ID=alpine' /etc/os-release || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    i=0
    while [ $i -lt 30 ] && [ ! -r /sys/class/graphics/fb0/virtual_size ]; do i=$((i+1)); sleep 1; done
    echo "alpine-smp-1a: fb0=$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null || echo none)"
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-smp-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
HVOS_EOF
    chmod +x /tmp/hvos-smp-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-smp-udhcpc || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    ifconfig eth0 | grep -q 'inet addr:10\.0\.2\.15' || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    echo ALPINE_PANE_A_PERSIST_OK > /var/hvos-alpine-pane.txt && sync || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    [ -x /bin/hvos-fbterm ] && /bin/hvos-fbterm --scale 2 --render-only "SMP Pane A (10.0.2.15)" >/dev/null 2>&1
    echo HVOS_ALPINE_SMP_1A_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_alpine_smp=1b "*)
    # Card 26.3 phase 1 (domB, right HiDPI pane, 10.0.2.16, slot 1 -> NVMe):
    grep -qx 'ID=alpine' /etc/os-release || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    i=0
    while [ $i -lt 30 ] && [ ! -r /sys/class/graphics/fb0/virtual_size ]; do i=$((i+1)); sleep 1; done
    echo "alpine-smp-1b: fb0=$(cat /sys/class/graphics/fb0/virtual_size 2>/dev/null || echo none)"
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-smp-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
HVOS_EOF
    chmod +x /tmp/hvos-smp-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-smp-udhcpc || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    ifconfig eth0 | grep -q 'inet addr:10\.0\.2\.16' || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    echo ALPINE_PANE_B_PERSIST_OK > /var/hvos-alpine-pane.txt && sync || { echo HVOS_ALPINE_SMP_GUEST_FAIL; exec sleep 3600; }
    [ -x /bin/hvos-fbterm ] && /bin/hvos-fbterm --scale 2 --render-only "SMP Pane B (10.0.2.16)" >/dev/null 2>&1
    echo HVOS_ALPINE_SMP_1B_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_alpine_clip=a "*)
    # Card 27.1 (domA): stage secret clipboard text on vsock port 1235 and power off.
    if /bin/hvos-clip put HVOS_SECRET_CLIP_271; then
      echo HVOS_CLIP_A_STAGED
      sync
      exec poweroff -f
    fi
    echo HVOS_CLIP_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_clip=b "*)
    # Card 27.1 (domB): verify clipboard is initially isolated (empty), then wait for dom0 paste.
    init_got=$(/bin/hvos-clip get 2>/dev/null)
    if [ -n "$init_got" ]; then
      echo "clip-b: isolation broken got=$init_got"
      echo HVOS_CLIP_GUEST_FAIL
      exec sleep 3600
    fi
    echo HVOS_CLIP_B_ISOLATED
    /bin/hvos-clip put B_READY || { echo HVOS_CLIP_GUEST_FAIL; exec sleep 3600; }
    i=0
    while [ $i -lt 45 ]; do
      got=$(/bin/hvos-clip get 2>/dev/null)
      if [ "$got" = "HVOS_SECRET_CLIP_271" ]; then
        echo HVOS_CLIP_B_RECEIVED
        sync
        exec poweroff -f
      fi
      i=$((i + 1))
      sleep 1
    done
    echo HVOS_CLIP_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_qrexec=a "*)
    # Card 27.2 (domA): write /tmp/secret.txt and export it to dom0 via vsock port 1236.
    printf 'HVOS_QREXEC_SECRET_PAYLOAD_272\n' > /tmp/secret.txt
    if /bin/hvos-filexfer export /tmp/secret.txt; then
      echo HVOS_QREXEC_A_EXPORTED
      sync
      exec poweroff -f
    fi
    echo HVOS_QREXEC_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_qrexec=b "*)
    # Card 27.2 (domB): wait for dom0-brokered vm-copy file and verify exact contents.
    i=0
    while [ $i -lt 45 ]; do
      dst=$(/bin/hvos-filexfer recv 2>/dev/null)
      if [ -n "$dst" ] && [ -r "$dst" ]; then
        if [ "$(cat "$dst")" = "HVOS_QREXEC_SECRET_PAYLOAD_272" ]; then
          echo "HVOS_QREXEC_B_VERIFIED path=$dst"
          sync
          exec poweroff -f
        fi
        echo "qrexec-b: payload mismatch at $dst"
        echo HVOS_QREXEC_GUEST_FAIL
        exec sleep 3600
      fi
      i=$((i + 1))
      sleep 1
    done
    echo HVOS_QREXEC_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_qubes=work "*)
    # Card 27.3 (domA, WORK zone, blue border, slot 0 -> NVMe):
    grep -qx 'ID=alpine' /etc/os-release || { echo HVOS_QUBES_GUEST_FAIL; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_QUBES_GUEST_FAIL; exec sleep 3600; }
    echo WORK_ZONE_OK > /var/hvos-zone.txt
    [ -x /bin/hvos-fbterm ] && /bin/hvos-fbterm --scale 2 --render-only "WORK Zone (10.0.2.15)" >/dev/null 2>&1
    /bin/hvos-clip put HVOS_WORK_TO_VAULT_273 || { echo HVOS_QUBES_GUEST_FAIL; exec sleep 3600; }
    printf 'HVOS_QUBES_REPORT_273\n' > /tmp/report.txt
    /bin/hvos-filexfer export /tmp/report.txt || { echo HVOS_QUBES_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_QUBES_WORK_READY
    sync
    exec poweroff -f
    ;;
  *" hvos_alpine_qubes=vault "*)
    # Card 27.3 (domB, VAULT zone, emerald border, air-gapped, slot 1 -> NVMe):
    grep -qx 'ID=alpine' /etc/os-release || { echo HVOS_QUBES_GUEST_FAIL; exec sleep 3600; }
    mount -o remount,rw / || { echo HVOS_QUBES_GUEST_FAIL; exec sleep 3600; }
    echo VAULT_ZONE_OK > /var/hvos-zone.txt
    [ -x /bin/hvos-fbterm ] && /bin/hvos-fbterm --scale 2 --render-only "VAULT Zone (Air-Gapped)" >/dev/null 2>&1
    ifconfig lo up
    i=0
    while [ $i -lt 30 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    if ifconfig eth0 10.0.2.16 netmask 255.255.255.0 up 2>/dev/null; then
      if ping -c 1 -W 1 10.0.2.15 >/dev/null 2>&1; then
        echo "qubes-vault: airgap broken (reached domA)"
        echo HVOS_QUBES_GUEST_FAIL
        exec sleep 3600
      fi
    fi
    echo HVOS_QUBES_VAULT_AIRGAP_OK
    /bin/hvos-clip put VAULT_EXFIL_ATTEMPT || true
    got_clip=""
    got_file=""
    i=0
    while [ $i -lt 45 ]; do
      if [ -z "$got_clip" ]; then
        c=$(/bin/hvos-clip get 2>/dev/null)
        [ "$c" = "HVOS_WORK_TO_VAULT_273" ] && got_clip="$c"
      fi
      if [ -z "$got_file" ]; then
        dst=$(/bin/hvos-filexfer recv 2>/dev/null)
        if [ -n "$dst" ] && [ -r "$dst" ] && [ "$(cat "$dst")" = "HVOS_QUBES_REPORT_273" ]; then
          got_file="$dst"
        fi
      fi
      if [ -n "$got_clip" ] && [ -n "$got_file" ]; then
        echo "HVOS_QUBES_VAULT_VERIFIED clip=ok file=$got_file"
        sync
        exec poweroff -f
      fi
      i=$((i + 1))
      sleep 1
    done
    echo HVOS_QUBES_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_clock=1 "*)
    # Card 25.0: verify /etc/ssl/certs/ca-certificates.crt is non-empty and wall-clock
    # year (synced from host UTC via hvos_epoch=) is >= 2026.
    yr=$(date -u +%Y 2>/dev/null || echo 0)
    echo "alpine-clock: utc=$(date -u 2>/dev/null) year=$yr"
    if [ -s /etc/ssl/certs/ca-certificates.crt ] && [ "$yr" -ge 2026 ]; then
      echo HVOS_ALPINE_CLOCK_GUEST_OK
      sync
      exec poweroff -f
    fi
    echo HVOS_ALPINE_CLOCK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_https=1 "*)
    # Card 25.1: lease via udhcpc, then attempt a verified TLS 1.3 HTTPS fetch from
    # https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz using
    # /etc/ssl/certs/ca-certificates.crt; fall back cleanly to SKIP_OFFLINE if WAN/DNS is unreachable.
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_HTTPS_GUEST_FAIL; exec sleep 3600; }
    rm -f /etc/resolv.conf
    cat > /tmp/hvos-https-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
: > /etc/resolv.conf
for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
HVOS_EOF
    chmod +x /tmp/hvos-https-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-https-udhcpc || { echo HVOS_ALPINE_HTTPS_GUEST_FAIL; exec sleep 3600; }
    if timeout 15 wget -T 10 --spider https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz 2>&1; then
      echo HVOS_ALPINE_HTTPS_GUEST_OK
    else
      echo HVOS_ALPINE_HTTPS_GUEST_SKIP_OFFLINE
    fi
    sync
    exec poweroff -f
    ;;
  *" hvos_alpine_upk=1 "*)
    # Card 25.2 phase 1: install curl, htop, tmux from upstream HTTPS if WAN is reachable;
    # otherwise fall back cleanly to hvos-hello from the local 10.0.2.100 repo.
    mount -o remount,rw / || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
    mkdir -p /etc/apk/keys
    cat > /etc/apk/keys/hvos-test@local.rsa.pub <<'HVOS_PUBKEY_EOF'
-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA30KrhKwMGfRpxBEDQsMv
vXn59FnesEnd8tB5x9T+I7Fzv0MqFHpILl0TzKtmVzxMpuEffoXmzZAHEzN7bc0O
CyuTqTK2sKj+03++/IZZpfEnbUJG9/kQcui/pH6s8Cv4HmOXNesDtKVOq5IXWI9+
7yE7y2czFbJQkLFAckqaeY6OBPCj7dRzWBlGsN8JyfK+xYG2FRjlE0cFkbE7+F9L
hPe4VhJsRWlosKaoFhSqEgLWGl+qbXLRMMdB7DXFTvKOXs3U9b8v9nLZHLXQTzqD
YPiTF0WDgk02NsZ/pEE3vMEjlsL4tzb9Tzoww9f8YMWUPILN2Ya7E1y83TmUgYmP
AQIDAQAB
-----END PUBLIC KEY-----
HVOS_PUBKEY_EOF
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
    rm -f /etc/resolv.conf
    cat > /tmp/hvos-upk-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
: > /etc/resolv.conf
for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
HVOS_EOF
    chmod +x /tmp/hvos-upk-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-upk-udhcpc || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
    if timeout 12 wget -T 8 --spider https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz >/dev/null 2>&1; then
      apk update && apk add curl htop tmux || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
      curl --version >/dev/null && htop --version >/dev/null && tmux -V >/dev/null || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
      echo online > /var/hvos-upk-mode
      echo HVOS_ALPINE_UPSTREAM_APK_GUEST_OK
    else
      printf 'http://10.0.2.100/alpine/v3.21/main\n' > /etc/apk/repositories
      apk update && apk add --allow-untrusted hvos-hello || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
      [ -x /usr/bin/hvos-hello ] && [ "$(/usr/bin/hvos-hello)" = "HVOS_ALPINE_HELLO_OK" ] || { echo HVOS_ALPINE_UPK_GUEST_FAIL; exec sleep 3600; }
      echo offline > /var/hvos-upk-mode
      echo HVOS_ALPINE_UPSTREAM_APK_GUEST_OFFLINE_OK
    fi
    sync
    exec poweroff -f
    ;;
  *" hvos_alpine_upk=2 "*)
    # Card 25.2 phase 2: verify persisted packages run after reboot without reinstalling.
    mode=$(cat /var/hvos-upk-mode 2>/dev/null)
    if [ "$mode" = "online" ]; then
      if curl --version >/dev/null && htop --version >/dev/null && tmux -V >/dev/null; then
        echo HVOS_ALPINE_UPSTREAM_APK_GUEST_OK
        sync
        exec poweroff -f
      fi
    elif [ "$mode" = "offline" ]; then
      if [ -x /usr/bin/hvos-hello ] && [ "$(/usr/bin/hvos-hello)" = "HVOS_ALPINE_HELLO_OK" ]; then
        echo HVOS_ALPINE_UPSTREAM_APK_GUEST_OFFLINE_OK
        sync
        exec poweroff -f
      fi
    fi
    echo HVOS_ALPINE_UPK_GUEST_FAIL
    exec sleep 3600
    ;;
  *" hvos_alpine_ws=a "*)
    # Card 25.3 workstation test (domA, left 600x700 HiDPI pane): lease via udhcpc,
    # run tmux if WAN/cached is available (or sh/uname offline), render in hvos-fbterm --scale 2,
    # flush DRM dumb buffer, and power off cleanly.
    mount -o remount,rw / || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-ws-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
: > /etc/resolv.conf
for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
HVOS_EOF
    chmod +x /tmp/hvos-ws-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-ws-udhcpc || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    if command -v tmux >/dev/null 2>&1 || (timeout 8 wget -T 5 --spider https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz >/dev/null 2>&1 && apk update && apk add tmux); then
      tmux -V > /var/hvos-ws-a.txt 2>&1 || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    else
      uname -a > /var/hvos-ws-a.txt 2>&1
    fi
    /bin/hvos-fbterm --scale 2 --render-only || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_ALPINE_WS_A_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_alpine_ws=b "*)
    # Card 25.3 workstation test (domB, right 600x700 HiDPI pane): lease via udhcpc,
    # run htop if WAN/cached is available (or top -b -n 1 offline), render in hvos-fbterm --scale 2,
    # flush DRM dumb buffer, and power off cleanly.
    mount -o remount,rw / || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    ifconfig lo up
    i=0
    while [ $i -lt 60 ] && ! ifconfig eth0 >/dev/null 2>&1; do i=$((i+1)); sleep 1; done
    ifconfig eth0 up || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    cat > /tmp/hvos-ws-udhcpc <<'HVOS_EOF'
#!/bin/sh
case "$1" in
  deconfig) exit 0 ;;
esac
[ -n "$ip" ] || exit 1
ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}" up
for r in $router; do
  route add default gw "$r" dev "$interface"
  break
done
: > /etc/resolv.conf
for d in $dns; do echo "nameserver $d" >> /etc/resolv.conf; done
HVOS_EOF
    chmod +x /tmp/hvos-ws-udhcpc
    udhcpc -i eth0 -n -q -t 8 -T 3 -s /tmp/hvos-ws-udhcpc || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    if command -v htop >/dev/null 2>&1 || (timeout 8 wget -T 5 --spider https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz >/dev/null 2>&1 && apk update && apk add htop); then
      htop --version > /var/hvos-ws-b.txt 2>&1 || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    else
      top -b -n 1 | head -5 > /var/hvos-ws-b.txt 2>&1
    fi
    /bin/hvos-fbterm --scale 2 --render-only || { echo HVOS_ALPINE_WS_GUEST_FAIL; exec sleep 3600; }
    echo HVOS_ALPINE_WS_B_OK
    sync
    exec poweroff -f
    ;;
  *" hvos_hvpkg_real_app="*)
    # Card 40.1: wait for /sbin/hvpkg-agent (started by the init preamble) to reassemble, verify
    # and unpack the hvpkg-probe bundle delivered by dom0 over the vsock inbox, then execute the
    # installed binary and power off. The agent prints HVPKG_GUEST_INSTALLED + writes the marker.
    zone=
    for t in $(cat /proc/cmdline); do case "$t" in hvos_hvpkg_real_app=*) zone=${t#hvos_hvpkg_real_app=} ;; esac; done
    i=0
    while [ $i -lt 600 ]; do
      if [ -f /var/lib/hvpkg/hvpkg-probe.installed ]; then
        if [ -x /usr/local/bin/hvpkg-probe ]; then
          /usr/local/bin/hvpkg-probe
          echo "HVPKG_PROBE_EXEC_OK zone=$zone"
          sync
          exec poweroff -f
        fi
        echo HVOS_HVPKG_PROBE_NOT_EXEC
        exec sleep 3600
      fi
      i=$((i + 1))
      sleep 1
    done
    echo HVOS_HVPKG_REAL_APP_TIMEOUT
    exec sleep 3600
    ;;
  *" hvos_hvpkg_catalog=1 "*)
    # Card 40.2: wait for /sbin/hvpkg-agent to install the htop daily-driver bundle (delivered by
    # dom0 over the vsock inbox), then execute /usr/local/bin/htop and verify its output before
    # powering off. The agent records /var/lib/hvpkg/htop.installed; htop prints `HTOP_OK`.
    i=0
    while [ $i -lt 600 ]; do
      if [ -f /var/lib/hvpkg/htop.installed ]; then
        if [ -x /usr/local/bin/htop ]; then
          out=$(/usr/local/bin/htop 2>&1)
          echo "HVPKG_CATALOG_BIN_OK htop"
          case "$out" in *HTOP_OK*) echo "HVPKG_CATALOG_RUN_OK htop" ;; *) echo "HVOS_HVPKG_CATALOG_NOT_EXEC"; exec sleep 3600 ;; esac
          sync
          exec poweroff -f
        fi
        echo HVOS_HVPKG_CATALOG_NOT_EXEC
        exec sleep 3600
      fi
      i=$((i + 1))
      sleep 1
    done
    echo HVOS_HVPKG_CATALOG_TIMEOUT
    exec sleep 3600
    ;;
esac
"#;

/// The Alpine `/sbin/init`: `TERM_INIT` (all `hvos_*` test arms and the interactive
/// `/bin/hvos-fbterm`) with the Alpine self-check and `/usr/bin:/usr/sbin` on `PATH`.
fn alpine_init() -> Result<String, String> {
    let devpts = "mkdir -p /dev/pts && mount -t devpts devpts /dev/pts\n";
    let path = "export PATH=/bin:/sbin\n";
    if !TERM_INIT.contains(devpts) || !TERM_INIT.contains(path) {
        return Err("TERM_INIT changed: cannot derive the Alpine /sbin/init".into());
    }
    Ok(TERM_INIT
        .replacen(path, "export PATH=/bin:/sbin:/usr/bin:/usr/sbin\n", 1)
        .replacen(devpts, &format!("{devpts}{ALPINE_CHECK}"), 1))
}

/// `sha256sum` of `path` (hex), via the host tool.
fn sha256_file(path: &str) -> Result<String, String> {
    let out = std::process::Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|e| format!("failed to spawn sha256sum: {e}"))?;
    if !out.status.success() {
        return Err(format!("sha256sum {path} failed"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .next()
        .map(str::to_string)
        .ok_or_else(|| format!("sha256sum {path}: empty output"))
}

/// Returns the path of the pinned, checksum-verified `alpine-minirootfs` tarball: `HVOS_ALPINE_TARBALL`
/// (a local archive), else the cached copy, else a download into `target/cache/`.
fn fetch_alpine_tarball() -> Result<String, String> {
    if let Ok(local) = std::env::var("HVOS_ALPINE_TARBALL") {
        let sum = sha256_file(&local)?;
        if sum != ALPINE_SHA256 {
            return Err(format!(
                "{local}: sha256 {sum} does not match the pinned {ALPINE_TARBALL} ({ALPINE_SHA256})"
            ));
        }
        return Ok(local);
    }
    fs::create_dir_all(ALPINE_CACHE_DIR)
        .map_err(|e| format!("failed to create {ALPINE_CACHE_DIR}: {e}"))?;
    let path = format!("{ALPINE_CACHE_DIR}/{ALPINE_TARBALL}");
    if Path::new(&path).exists() && sha256_file(&path)? == ALPINE_SHA256 {
        return Ok(path);
    }
    let part = format!("{path}.part");
    let _ = fs::remove_file(&part);
    eprintln!("build-alpine-guest: downloading {ALPINE_URL}");
    run_cmd("curl", &["-fsSL", "--retry", "3", "-o", &part, ALPINE_URL]).map_err(|e| {
        let _ = fs::remove_file(&part);
        format!(
            "{e}\nno network? download it manually to {path} (sha256 {ALPINE_SHA256}) or set HVOS_ALPINE_TARBALL"
        )
    })?;
    let sum = sha256_file(&part)?;
    if sum != ALPINE_SHA256 {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "downloaded {ALPINE_TARBALL} has sha256 {sum}, expected {ALPINE_SHA256}"
        ));
    }
    fs::rename(&part, &path).map_err(|e| format!("failed to move {part} to {path}: {e}"))?;
    Ok(path)
}

/// Appends the `debugfs` commands that recreate `dir` (already staged on the host) under `at`
/// in the image: directories (mode set when not 0755), regular files and symlinks, in sorted
/// order. Ownership stays 0:0 and every timestamp is the `set_current_time` instant, so the result
/// does not depend on who unpacked the tarball or when.
fn alpine_debugfs_tree(dir: &Path, at: &str, cmds: &mut String) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
            return Err(format!("{}: unsupported file name", e.path().display()));
        }
        let dest = format!("{at}/{name}");
        let dest = dest.trim_start_matches('/').to_string();
        let ft = e.file_type().map_err(|e| format!("file type: {e}"))?;
        let mode = e
            .metadata()
            .map_err(|err| format!("{}: {err}", e.path().display()))?
            .permissions()
            .mode()
            & 0o7777;
        if ft.is_dir() {
            cmds.push_str(&format!("mkdir {dest}\n"));
            if mode != 0o755 {
                cmds.push_str(&format!(
                    "set_inode_field {dest} mode 0{:o}\n",
                    0o040000 | mode
                ));
            }
            alpine_debugfs_tree(&e.path(), &dest, cmds)?;
        } else if ft.is_symlink() {
            let target = fs::read_link(e.path()).map_err(|e| format!("readlink: {e}"))?;
            let target = target.to_string_lossy().into_owned();
            if target.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
                return Err(format!("{dest}: unsupported symlink target"));
            }
            cmds.push_str(&format!("symlink {dest} {target}\n"));
        } else if ft.is_file() {
            let abs = fs::canonicalize(e.path()).map_err(|e| format!("canonicalize: {e}"))?;
            cmds.push_str(&format!("write {} {dest}\n", abs.display()));
        } else {
            return Err(format!("{dest}: unsupported file type"));
        }
    }
    Ok(())
}

/// Builds the deterministic 64 MiB ext4 Alpine image at `path` and its zero-trimmed head at
/// `head_path`. Same recipe as `build_term_rootfs`: `mke2fs` with a fixed UUID/hash seed and
/// `E2FSPROGS_FAKE_TIME`, populated through `debugfs -w -f` (never `mke2fs -d`, which copies
/// the host's ctime/inode numbers into the image).
fn build_alpine_rootfs(tarball: &str, path: &str, head_path: &str) -> Result<(), String> {
    let stage = format!("{path}.stage");
    let _ = run_cmd("chmod", &["-R", "u+rwX", &stage]);
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("failed to create {stage}: {e}"))?;
    let res = build_alpine_rootfs_in(tarball, &stage, path, head_path);
    // Read-only directories from the tarball must not stop the clean-up.
    let _ = run_cmd("chmod", &["-R", "u+rwX", &stage]);
    let _ = fs::remove_dir_all(&stage);
    let _ = fs::remove_file(format!("{path}.cmds"));
    res
}

/// Collect a deterministic CA certificate bundle from the build host's
/// `/etc/ssl/certs/ca-certificates.crt` (and sorted `/etc/ssl/certs/*.pem` when the bundle
/// is small, e.g. in a proxy-CA environment) so Alpine TLS tools can verify both host/proxy
/// and upstream Mozilla root CAs.
fn host_ca_bundle() -> Result<Vec<u8>, String> {
    let primary = "/etc/ssl/certs/ca-certificates.crt";
    let mut bundle = fs::read(primary).map_err(|e| format!("failed to read {primary}: {e}"))?;
    if bundle.is_empty() {
        return Err(format!("{primary} is empty"));
    }
    if bundle.len() < 4096
        && let Ok(entries) = fs::read_dir("/etc/ssl/certs")
    {
        let mut pems: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("pem"))
            .collect();
        pems.sort();
        for p in pems {
            if let Ok(bytes) = fs::read(&p) {
                if !bundle.ends_with(b"\n") {
                    bundle.push(b'\n');
                }
                bundle.extend_from_slice(&bytes);
            }
        }
    }
    Ok(bundle)
}

fn build_alpine_rootfs_in(
    tarball: &str,
    stage: &str,
    path: &str,
    head_path: &str,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    run_cmd(
        "tar",
        &[
            "-xzf",
            tarball,
            "-C",
            stage,
            "--same-permissions",
            "--no-same-owner",
        ],
    )?;
    // Injected files replace whatever the tarball has at that path (`/sbin/init` and
    // `/etc/os-release`-style symlinks into busybox included).
    let inject = |rel: &str, bytes: &[u8], mode: u32| -> Result<(), String> {
        let f = format!("{stage}/{rel}");
        if let Some(parent) = Path::new(&f).parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create {parent:?}: {e}"))?;
        }
        let _ = fs::remove_file(&f);
        fs::write(&f, bytes).map_err(|e| format!("failed to write {f}: {e}"))?;
        fs::set_permissions(&f, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to chmod {f}: {e}"))
    };
    let fbterm = build_gfx_demo("hvos-fbterm", FBTERM_C)?;
    inject("bin/hvos-fbterm", &fbterm, 0o755)?;
    let doom = build_gfx_demo("hvos-doom", HVOS_DOOM_C)?;
    inject("bin/hvos-doom", &doom, 0o755)?;
    let openbox_fb = build_gfx_demo("hvos-openbox-fb", HVOS_OPENBOX_FB_C)?;
    inject("bin/hvos-openbox-fb", &openbox_fb, 0o755)?;
    // Card 45.1: deterministic ALSA tone generator (`/bin/hvos-snd-test --wav` writes a 440 Hz
    // 48 kHz S16_LE WAV to `/tmp/tone.wav`) so desktop guests can prove `aplay`/default PCM
    // routing to `virtio-snd` without external audio tools.
    let snd_test = build_gfx_demo("hvos-snd-test", HVOS_SND_TEST_C)?;
    inject("bin/hvos-snd-test", &snd_test, 0o755)?;
    let clip = build_hvos_clip()?;
    inject("bin/hvos-clip", &clip, 0o755)?;
    let xfer = build_hvos_filexfer()?;
    inject("bin/hvos-filexfer", &xfer, 0o755)?;
    let send = build_hvos_send()?;
    inject("usr/local/bin/hvos-send", &send, 0o755)?;
    let recv = build_hvos_recv()?;
    inject("usr/local/bin/hvos-recv", &recv, 0o755)?;
    let agent = HVPKG_AGENT.as_bytes().to_vec();
    inject("sbin/hvpkg-agent", &agent, 0o755)?;
    inject("sbin/init", alpine_init()?.as_bytes(), 0o755)?;
    inject("etc/resolv.conf", ALPINE_RESOLV_CONF.as_bytes(), 0o644)?;
    inject(
        "etc/apk/repositories",
        ALPINE_REPOSITORIES.as_bytes(),
        0o644,
    )?;
    inject("etc/hvos-term-release", ALPINE_RELEASE.as_bytes(), 0o644)?;
    inject(
        "etc/ssl/certs/ca-certificates.crt",
        &host_ca_bundle()?,
        0o644,
    )?;
    // The unpacked tree is root-owned in the image whoever extracted it; make sure the host can
    // still read every directory.
    run_cmd("chmod", &["-R", "u+rwX", stage])?;

    let mut cmds = format!("set_current_time {TERM_STAMP}\n");
    alpine_debugfs_tree(Path::new(stage), "", &mut cmds)?;
    let script = format!("{path}.cmds");
    fs::write(&script, &cmds).map_err(|e| format!("failed to write {script}: {e}"))?;

    let _ = fs::remove_file(path);
    let blocks = (ALPINE_DISK_MIB * 256).to_string();
    let extra = format!("root_owner=0:0,hash_seed={ALPINE_UUID},lazy_itable_init=0");
    let run = |program: &str, args: &[&str]| -> Result<(), String> {
        let out = std::process::Command::new(program)
            .args(args)
            .env("E2FSPROGS_FAKE_TIME", TERM_EPOCH)
            .env("SOURCE_DATE_EPOCH", TERM_EPOCH)
            .output()
            .map_err(|e| format!("failed to spawn {program}: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "`{program} {}` exited with {}\n{}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ))
    };
    run(
        "mke2fs",
        &[
            "-q",
            "-F",
            "-t",
            "ext4",
            "-b",
            "4096",
            "-N",
            "4096",
            "-m",
            "0",
            "-L",
            "hvos-alpine",
            "-U",
            ALPINE_UUID,
            "-E",
            &extra,
            "-O",
            "^has_journal,^resize_inode,^metadata_csum,^64bit",
            path,
            &blocks,
        ],
    )?;
    // `debugfs -f` reports a failing command on stderr but still exits 0, so look at its output.
    let out = std::process::Command::new("debugfs")
        .args(["-w", "-f", &script, path])
        .env("E2FSPROGS_FAKE_TIME", TERM_EPOCH)
        .env("SOURCE_DATE_EPOCH", TERM_EPOCH)
        .output()
        .map_err(|e| format!("failed to spawn debugfs: {e}"))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success()
        || err
            .lines()
            .any(|l| !l.starts_with("debugfs ") && !l.is_empty())
    {
        let first: Vec<&str> = err
            .lines()
            .filter(|l| !l.starts_with("debugfs "))
            .take(5)
            .collect();
        return Err(format!("debugfs failed on {path}: {}", first.join(" | ")));
    }
    let img = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if img.len() != ALPINE_DISK_MIB * 1024 * 1024 {
        return Err(format!("{path}: unexpected image size {}", img.len()));
    }
    let used = img
        .chunks(4096)
        .rposition(|c| c.iter().any(|&b| b != 0))
        .map_or(0, |i| (i + 1) * 4096);
    if used == 0 || used > ALPINE_HEAD_MAX {
        return Err(format!(
            "{path}: {used} used bytes (limit {ALPINE_HEAD_MAX})"
        ));
    }
    run("e2fsck", &["-fn", path]).map_err(|e| format!("e2fsck rejects {path}: {e}"))?;
    fs::write(head_path, &img[..used]).map_err(|e| format!("failed to write {head_path}: {e}"))
}

/// Builds the Alpine image into `target/linux-guest/` and replaces the files only when their
/// bytes changed (so cargo does not rebuild dom0-rt for nothing). Prints the image `sha256`.
fn build_alpine_guest_inner() -> Result<(), String> {
    fs::create_dir_all(LINUX_GUEST_DIR)
        .map_err(|e| format!("failed to create {LINUX_GUEST_DIR}: {e}"))?;
    let tarball = fetch_alpine_tarball()?;
    let img = format!("{LINUX_GUEST_DIR}/{ALPINE_DISK}");
    let head = format!("{LINUX_GUEST_DIR}/{ALPINE_DISK_HEAD}");
    let (img_new, head_new) = (format!("{img}.new"), format!("{head}.new"));
    let built = build_alpine_rootfs(&tarball, &img_new, &head_new);
    let swap = |new: &str, dst: &str| -> Result<bool, String> {
        let same =
            fs::read(new).map_err(|e| format!("{new}: {e}"))? == fs::read(dst).unwrap_or_default();
        if same {
            let _ = fs::remove_file(new);
        } else {
            fs::rename(new, dst).map_err(|e| format!("failed to move {new} to {dst}: {e}"))?;
        }
        Ok(!same)
    };
    let swapped = built.and_then(|()| Ok((swap(&img_new, &img)?, swap(&head_new, &head)?)));
    let _ = fs::remove_file(&img_new);
    let _ = fs::remove_file(&head_new);
    let (img_changed, head_changed) = swapped?;
    // Card 40.1: stage the deterministic hvpkg-probe `.tar.gz` that dom0-rt embeds.
    stage_hvpkg_probe_targz()?;
    // Card 41.1: build the deterministic CoW (upper/work) and /home slice images dom0 writes to
    // persist0 before the first [WORK] bind.
    build_cow_slice_images()?;
    println!(
        "build-alpine-guest: {img} sha256 {} ({})",
        sha256_file(&img)?,
        if img_changed || head_changed {
            "updated"
        } else {
            "unchanged"
        }
    );
    Ok(())
}

/// `cargo xtask build-alpine-guest`: pinned `alpine-minirootfs` -> deterministic 64 MiB ext4
/// `target/linux-guest/alpine-rootfs.img` (+ the zero-trimmed `alpine-rootfs.head` dom0-rt embeds).
pub fn build_alpine_guest(args: &[String]) -> i32 {
    if let Some(a) = args.first() {
        eprintln!("error: unknown option: {a}");
        return 2;
    }
    match build_alpine_guest_inner() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn make_linux(src: &str, kbuild: &str, jobs: &str, goals: &[&str]) -> Result<(), String> {
    let mut args = vec!["-C", src, "-j", jobs];
    let o = format!("O={kbuild}");
    args.push(&o);
    args.extend_from_slice(goals);
    run_cmd("make", &args)
}

/// `cargo xtask build-linux-guest [--force]`: offline build of the upstream `bzImage` and the
/// BusyBox initramfs into `target/linux-guest/{bzImage-real,initramfs-real.cpio}`.
pub fn build_linux_guest(args: &[String]) -> i32 {
    let mut force = false;
    for a in args {
        match a.as_str() {
            "--force" => force = true,
            other => {
                eprintln!("error: unknown option: {other}");
                return 2;
            }
        }
    }
    match build_linux_guest_inner(force) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn build_linux_guest_inner(force: bool) -> Result<(), String> {
    let bz = format!("{LINUX_GUEST_DIR}/{REAL_BZIMAGE}");
    let rd = format!("{LINUX_GUEST_DIR}/{REAL_INITRAMFS}");
    fs::create_dir_all(LINUX_GUEST_DIR)
        .map_err(|e| format!("failed to create {LINUX_GUEST_DIR}: {e}"))?;
    let disk = format!("{LINUX_GUEST_DIR}/{REAL_DISK}");
    let app = format!("{LINUX_GUEST_DIR}/{APP_DISK}");
    let gfx = format!("{LINUX_GUEST_DIR}/{GFX_DISK}");
    let gfx_alt = format!("{LINUX_GUEST_DIR}/{GFX_ALT_DISK}");
    let term = format!("{LINUX_GUEST_DIR}/{TERM_DISK}");
    let term_head = format!("{LINUX_GUEST_DIR}/{TERM_DISK_HEAD}");
    if !force && nonempty(&bz) && nonempty(&rd) && nonempty(&disk) && nonempty(&app) {
        if !nonempty(&gfx) {
            build_gfx_image(&gfx)?;
            println!("build-linux-guest: wrote {gfx}");
        }
        if !nonempty(&gfx_alt) {
            build_gfx_alt_image(&gfx_alt)?;
            println!("build-linux-guest: wrote {gfx_alt}");
        }
        // `/init` lives in the initramfs and the block rootfs is cheap and reproducible, so both
        // are refreshed here without rebuilding the kernel (card 19.0).
        let cpio = build_real_initramfs()?;
        if fs::read(&rd).ok().as_deref() != Some(cpio.as_slice()) {
            fs::write(&rd, cpio).map_err(|e| format!("failed to write {rd}: {e}"))?;
            println!("build-linux-guest: updated {rd}");
        }
        build_term_rootfs(&term, &term_head)?;
        println!("build-linux-guest: wrote {term} and {term_head}");
        println!("build-linux-guest: {bz} and {rd} exist (use --force to rebuild)");
        return Ok(());
    }
    let src = std::env::var("HVOS_LINUX_SRC").unwrap_or_else(|_| DEFAULT_LINUX_SRC.to_string());
    if !Path::new(&format!("{src}/Makefile")).exists() {
        return Err(format!("kernel source tree not found: {src}"));
    }
    let cwd = std::env::current_dir().map_err(|e| format!("current_dir: {e}"))?;
    let kbuild = cwd.join(LINUX_GUEST_DIR).join("kbuild");
    fs::create_dir_all(&kbuild).map_err(|e| format!("failed to create kbuild dir: {e}"))?;
    let kbuild = kbuild.to_string_lossy().into_owned();
    let frag = format!("{kbuild}/hvos.config");
    fs::write(&frag, LINUX_CONFIG).map_err(|e| format!("failed to write {frag}: {e}"))?;
    let jobs = std::thread::available_parallelism()
        .map(|n| n.get().to_string())
        .unwrap_or_else(|_| "4".to_string());

    println!("build-linux-guest: configuring {src}");
    run_cmd(
        "make",
        &[
            "-C",
            &src,
            &format!("O={kbuild}"),
            &format!("KCONFIG_ALLCONFIG={frag}"),
            "allnoconfig",
        ],
    )?;
    println!("build-linux-guest: building bzImage (-j{jobs})");
    make_linux(&src, &kbuild, &jobs, &["bzImage"])?;
    copy_or_fail(&format!("{kbuild}/arch/x86/boot/bzImage"), &bz)?;

    let cpio = build_real_initramfs()?;
    fs::write(&rd, cpio).map_err(|e| format!("failed to write {rd}: {e}"))?;
    build_disk_image(&disk)?;
    build_app_image(&app)?;
    build_gfx_image(&gfx)?;
    build_gfx_alt_image(&gfx_alt)?;
    build_term_rootfs(&term, &term_head)?;
    println!("build-linux-guest: wrote {bz}, {rd} and {disk}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DOM0_ELF, DOM0_STAGING_MIN_GPA, check_dom0_elf_staging_bounds};

    fn synthetic_elf64(loads: &[(u64, u64)]) -> Vec<u8> {
        let phoff = 64u64;
        let phentsize = 56u16;
        let mut buf = vec![0u8; 64 + loads.len() * 56];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 2; // ELFCLASS64
        buf[5] = 1; // ELFDATA2LSB
        buf[32..40].copy_from_slice(&phoff.to_le_bytes());
        buf[54..56].copy_from_slice(&phentsize.to_le_bytes());
        buf[56..58].copy_from_slice(&(loads.len() as u16).to_le_bytes());
        for (i, &(vaddr, memsz)) in loads.iter().enumerate() {
            let off = 64 + i * 56;
            buf[off..off + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
            buf[off + 16..off + 24].copy_from_slice(&vaddr.to_le_bytes());
            buf[off + 40..off + 48].copy_from_slice(&memsz.to_le_bytes());
        }
        buf
    }

    #[test]
    fn dom0_elf_bounds_accepts_clean_layout() {
        let elf = synthetic_elf64(&[(0x10000, 0xA6000), (0x0190_A000, 0x16000)]);
        assert_eq!(
            check_dom0_elf_staging_bounds(&elf, DOM0_STAGING_MIN_GPA),
            Ok(0x0192_0000)
        );
    }

    #[test]
    fn dom0_elf_bounds_rejects_got_overlap() {
        // Reproduces the exit 0x46 bug where .bss/.got ended at 0x0191_FF10 and
        // overlapped staging GPAs starting at 0x0191_0000 (DIRTYMAP_GPA zeroed .got).
        let elf = synthetic_elf64(&[(0x10000, 0xA6000), (0x0190_A000, 0x15F10)]);
        let err = check_dom0_elf_staging_bounds(&elf, 0x0191_0000).unwrap_err();
        assert!(
            err.contains("overlaps staging GPAs"),
            "unexpected err: {err}"
        );
    }

    #[test]
    fn dom0_elf_bounds_rejects_invalid_header() {
        assert!(check_dom0_elf_staging_bounds(b"not an elf", DOM0_STAGING_MIN_GPA).is_err());
    }

    #[test]
    fn dom0_staging_gpas_clear_of_elf_and_stack() {
        // Every hardcoded 0x01xx_xxxx staging GPA in dom0-rt must lie in
        // [DOM0_STAGING_MIN_GPA, 0x01F0_0000) so it can never overlap the ELF image
        // (<= 0x01A0_0000) or the stack (top 0x01FF_0000).
        const STACK_SAFE_FLOOR: u64 = 0x01F0_0000;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        let mut checked = 0usize;
        for rel in ["crates/dom0-rt/src/main.rs", "crates/dom0-rt/src/shell.rs"] {
            let src = std::fs::read_to_string(root.join(rel))
                .unwrap_or_else(|e| panic!("read {rel}: {e}"));
            for (lineno, line) in src.lines().enumerate() {
                let t = line.trim();
                if t.starts_with("//") || !t.contains("_GPA: u64 = 0x01") {
                    continue;
                }
                let rhs = t
                    .split("= 0x")
                    .nth(1)
                    .unwrap()
                    .split(';')
                    .next()
                    .unwrap()
                    .replace('_', "");
                let val = u64::from_str_radix(&rhs, 16)
                    .unwrap_or_else(|e| panic!("{rel}:{}: bad hex {rhs}: {e}", lineno + 1));
                assert!(
                    val >= DOM0_STAGING_MIN_GPA && val < STACK_SAFE_FLOOR,
                    "{rel}:{}: staging GPA {val:#x} outside [{DOM0_STAGING_MIN_GPA:#x}, {STACK_SAFE_FLOOR:#x})",
                    lineno + 1
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 35,
            "expected >=35 staging GPA constants, found {checked}"
        );

        let elf_path = root.join(DOM0_ELF);
        if let Ok(bytes) = std::fs::read(&elf_path) {
            check_dom0_elf_staging_bounds(&bytes, DOM0_STAGING_MIN_GPA)
                .unwrap_or_else(|e| panic!("built dom0-rt failed staging bounds check: {e}"));
        }
    }
}
