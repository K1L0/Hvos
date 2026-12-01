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
