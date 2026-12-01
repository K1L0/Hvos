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
const DEFAULT_KERNEL: &str = "target/x86_64-unknown-none/release/hvos-kernel";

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
        if let Err(e) = write_linux_guest() {
            eprintln!("error: {e}");
            return 1;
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
    if let Err(e) = copy_or_fail(DOM0_ELF, &format!("{ISO_ROOT}/boot/dom0.elf")) {
        eprintln!("error: {e}");
        return 1;
    }
    let mut conf = match fs::read_to_string("boot/limine.conf") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: failed to read boot/limine.conf: {e}");
            return 1;
        }
    };
    if !conf.ends_with('\n') {
        conf.push('\n');
    }
    conf.push_str("    module_path: boot():/boot/dom0.elf\n");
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

/// Build a conformant boot-protocol 2.15 `bzImage`: 4 setup sectors + boot sector, then the
/// protected-mode kernel whose 64-bit entry is at offset 0x200.
fn build_bzimage() -> Vec<u8> {
    let mut img = vec![0u8; 5 * 512];
    img[0x1F1] = 4; // setup_sects
    img[0x1FE..0x200].copy_from_slice(&0xAA55u16.to_le_bytes());
    img[0x202..0x206].copy_from_slice(b"HdrS");
    img[0x206..0x208].copy_from_slice(&0x020Fu16.to_le_bytes());
    img[0x214..0x218].copy_from_slice(&0x0010_0000u32.to_le_bytes()); // code32_start
    img.resize(5 * 512 + 0x200, 0xF4); // 32-bit entry area: never executed
    img.extend_from_slice(&STARTUP_64);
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

/// Write the deterministic guest boot artifacts that `dom0-rt` embeds with `include_bytes!`.
fn write_linux_guest() -> Result<(), String> {
    fs::create_dir_all(LINUX_GUEST_DIR)
        .map_err(|e| format!("failed to create {LINUX_GUEST_DIR}: {e}"))?;
    for (name, bytes) in [
        ("bzImage", build_bzimage()),
        ("initramfs.cpio", build_initramfs()),
    ] {
        let path = format!("{LINUX_GUEST_DIR}/{name}");
        fs::write(&path, bytes).map_err(|e| format!("failed to write {path}: {e}"))?;
    }
    Ok(())
}
