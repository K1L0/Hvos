//! Spawn qemu-system-x86_64, poll the serial log, and decide pass/fail via
//! `crate::verdict`. Always kills and reaps the child before returning.

use std::fs;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::verdict;

pub struct Opts {
    pub image: String,
    pub expects: Vec<String>,
    pub nots: Vec<String>,
    pub timeout_secs: u64,
    pub kvm: bool,
    pub extra: Vec<String>,
    pub name: String,
}

pub struct Result {
    pub ok: bool,
    pub missing: Vec<String>,
    pub forbidden: Vec<String>,
    pub log_path: String,
}

fn build_args(opts: &Opts, log_path: &str) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-display".into(),
        "none".into(),
        "-no-reboot".into(),
        "-m".into(),
        "512M".into(),
        "-serial".into(),
        format!("file:{log_path}"),
        "-device".into(),
        "isa-debug-exit,iobase=0xf4,iosize=0x04".into(),
    ];

    if opts.image.ends_with(".iso") {
        args.push("-cdrom".into());
        args.push(opts.image.clone());
        args.push("-M".into());
        args.push("q35".into());
    } else {
        args.push("-drive".into());
        args.push(format!("format=raw,file={}", opts.image));
    }

    if opts.kvm {
        args.push("-accel".into());
        args.push("kvm".into());
        args.push("-cpu".into());
        args.push("host,+vmx".into());
        args.push("-smp".into());
        args.push("1".into());
    }

    args.extend(opts.extra.iter().cloned());
    args
}

fn read_log(path: &str) -> String {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => String::new(),
    }
}

/// Run QEMU and evaluate the serial log against the expects/nots.
///
/// Returns a `Result`. The child is always killed and reaped before
/// returning. On failure the caller is expected to print the missing /
/// forbidden strings, the last 40 log lines, and the log path.
pub fn run(opts: &Opts) -> Result {
    let log_dir = "target/qemu-test";
    fs::create_dir_all(log_dir).expect("failed to create target/qemu-test");
    let log_path = format!("{log_dir}/{}.log", opts.name);
    let _ = fs::remove_file(&log_path); // delete old log first

    let args = build_args(opts, &log_path);

    let mut child: Child = Command::new("qemu-system-x86_64")
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn qemu-system-x86_64");

    let deadline = Instant::now() + Duration::from_secs(opts.timeout_secs);
    let mut timed_out = false;

    loop {
        // 1. Did the child exit?
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {}
            Err(e) => {
                eprintln!("error waiting for qemu: {e}");
                break;
            }
        }

        // 2. Did we run out of time?
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }

        // 3. Poll the log and check the verdict.
        let log = read_log(&log_path);
        let v = verdict::check(&log, &opts.expects, &opts.nots);
        if v.ok {
            // Success: kill the child and return pass.
            let _ = child.kill();
            let _ = child.wait();
            return Result {
                ok: true,
                missing: Vec::new(),
                forbidden: Vec::new(),
                log_path,
            };
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    // Child exited OR timeout. Do a final check, then always kill + wait.
    let log = read_log(&log_path);
    let v = verdict::check(&log, &opts.expects, &opts.nots);
    let _ = child.kill();
    let _ = child.wait();

    Result {
        ok: v.ok && !timed_out,
        missing: v.missing,
        forbidden: v.forbidden,
        log_path,
    }
}
