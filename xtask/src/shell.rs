//! `cargo xtask shell [--dry-run] [--no-kvm]`: build the shell kernel + ISO and run QEMU interactively.

use std::fs::OpenOptions;
use std::process::Command;

const CARGO_ARGS: [&str; 7] = [
    "build",
    "-p",
    "hvos-kernel",
    "--target",
    "x86_64-unknown-none",
    "--release",
    "--features",
];

fn kvm_usable() -> bool {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok()
}

fn qemu_args(kvm: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "-M",
        "q35",
        "-m",
        "512M",
        "-rtc",
        "base=utc",
        "-smp",
        "1",
        "-display",
        "none",
        "-serial",
        "mon:stdio",
        "-device",
        "isa-debug-exit,iobase=0xf4,iosize=0x04",
        "-no-reboot",
        "-cdrom",
        "target/hvos.iso",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if kvm {
        a.extend(["-accel", "kvm", "-cpu", "host"].map(String::from));
    }
    a
}

/// `cargo xtask dom0-shell [--dry-run] [--no-kvm]`: build the dom0 kernel, stage the ISO with the
/// `dom0-rt` shell feature and run QEMU interactively at the `dom0> ` prompt.
pub fn run_dom0(args: &[String]) -> i32 {
    let mut dry = false;
    let mut no_kvm = false;
    for a in args {
        match a.as_str() {
            "--dry-run" => dry = true,
            "--no-kvm" => no_kvm = true,
            other => {
                eprintln!("error: unknown option: {other}");
                return 2;
            }
        }
    }
    let kvm = !no_kvm && kvm_usable();
    let qargs = qemu_args(kvm);
    if dry {
        println!("cargo {} dom0", CARGO_ARGS.join(" "));
        println!("cargo xtask iso --dom0-shell");
        println!("qemu-system-x86_64 {}", qargs.join(" "));
        return 0;
    }
    match Command::new("cargo").args(CARGO_ARGS).arg("dom0").status() {
        Ok(s) if s.success() => {}
        _ => {
            eprintln!("error: kernel build failed");
            return 1;
        }
    }
    let iso_code = crate::iso::run(&["--dom0-shell".to_string()]);
    if iso_code != 0 {
        return iso_code;
    }
    println!("type 'help'; 'quit' exits; Ctrl-A then X also stops QEMU");
    match Command::new("qemu-system-x86_64").args(&qargs).status() {
        Ok(s) if s.success() || s.code() == Some(33) => 0,
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: failed to spawn qemu-system-x86_64: {e}");
            1
        }
    }
}

pub fn run(args: &[String]) -> i32 {
    let mut dry = false;
    let mut no_kvm = false;
    for a in args {
        match a.as_str() {
            "--dry-run" => dry = true,
            "--no-kvm" => no_kvm = true,
            other => {
                eprintln!("error: unknown option: {other}");
                return 2;
            }
        }
    }
    let kvm = !no_kvm && kvm_usable();
    let qargs = qemu_args(kvm);

    if dry {
        println!("cargo {} shell", CARGO_ARGS.join(" "));
        println!("cargo xtask iso");
        println!("qemu-system-x86_64 {}", qargs.join(" "));
        return 0;
    }

    match Command::new("cargo").args(CARGO_ARGS).arg("shell").status() {
        Ok(s) if s.success() => {}
        _ => {
            eprintln!("error: kernel build failed");
            return 1;
        }
    }
    let iso_code = crate::iso::run(&[]);
    if iso_code != 0 {
        return iso_code;
    }
    println!("type 'help'; 'quit' exits; Ctrl-A then X also stops QEMU");
    match Command::new("qemu-system-x86_64").args(&qargs).status() {
        // isa-debug-exit 0x10 makes QEMU exit with status 33; treat it as success.
        Ok(s) if s.success() || s.code() == Some(33) => 0,
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: failed to spawn qemu-system-x86_64: {e}");
            1
        }
    }
}
