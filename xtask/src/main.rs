mod alpine_gui;
mod catalog;
mod debian_trixie;
mod iso;
mod pack_hvpkg;
mod qemu;
mod selftest;
mod shell;
mod usb;
mod verdict;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("help") => {
            println!(
                "usage: cargo xtask <iso|build-usb|stage-usb|build-linux-guest|build-alpine-guest|build-alpine-gui|pack-hvpkg|test-qemu|shell|dom0-shell|live-gui>"
            );
        }
        Some("test-qemu") => {
            let code = test_qemu(&args[1..]);
            std::process::exit(code);
        }
        Some("shell") => {
            let code = shell::run(&args[1..]);
            std::process::exit(code);
        }
        Some("dom0-shell") => {
            let code = shell::run_dom0(&args[1..]);
            std::process::exit(code);
        }
        Some("live-gui") => {
            let code = qemu::run_live_gui(&args[1..]);
            std::process::exit(code);
        }
        Some("build-linux-guest") => {
            let code = iso::build_linux_guest(&args[1..]);
            std::process::exit(code);
        }
        Some("build-alpine-guest") => {
            let code = iso::build_alpine_guest(&args[1..]);
            std::process::exit(code);
        }
        Some("build-alpine-gui") => {
            let code = alpine_gui::run(&args[1..]);
            std::process::exit(code);
        }
        Some("build-alpine-xfce") => {
            let code = alpine_gui::run_xfce(&args[1..]);
            std::process::exit(code);
        }
        Some("build-debian-trixie") => {
            let code = debian_trixie::run(&args[1..]);
            std::process::exit(code);
        }
        Some("iso") => {
            let code = iso::run(&args[1..]);
            std::process::exit(code);
        }
        Some("build-usb") => {
            let code = usb::run(&args[1..]);
            std::process::exit(code);
        }
        Some("stage-usb") => {
            let code = usb::run_stage_usb(&args[1..]);
            std::process::exit(code);
        }
        Some("pack-hvpkg") => {
            let code = pack_hvpkg::run(&args[1..]);
            std::process::exit(code);
        }
        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            std::process::exit(2);
        }
    }
}

/// `test-qemu` subcommand.
///
/// Exit codes: 0 pass, 1 fail, 2 usage error.
fn test_qemu(args: &[String]) -> i32 {
    let mut image: Option<String> = None;
    let mut expects: Vec<String> = Vec::new();
    let mut nots: Vec<String> = Vec::new();
    let mut timeout: u64 = 20;
    let mut kvm = false;
    let mut name = "run".to_string();
    let mut extra: Vec<String> = Vec::new();
    let mut selftest = false;
    let mut input: Option<Vec<u8>> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--image" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--image requires a value");
                    return 2;
                }
                image = Some(args[i].clone());
            }
            "--expect" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--expect requires a value");
                    return 2;
                }
                expects.push(args[i].clone());
            }
            "--not" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--not requires a value");
                    return 2;
                }
                nots.push(args[i].clone());
            }
            "--timeout" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--timeout requires a value");
                    return 2;
                }
                match args[i].parse::<u64>() {
                    Ok(v) => timeout = v,
                    Err(_) => {
                        eprintln!("--timeout must be a non-negative integer");
                        return 2;
                    }
                }
            }
            "--kvm" => kvm = true,
            "--name" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--name requires a value");
                    return 2;
                }
                name = args[i].clone();
            }
            "--qemu-arg" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--qemu-arg requires a value");
                    return 2;
                }
                extra.push(args[i].clone());
            }
            "--input" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--input requires a value");
                    return 2;
                }
                match qemu::decode_input(&args[i]) {
                    Ok(b) => input = Some(b),
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 2;
                    }
                }
            }
            "--selftest" => selftest = true,
            other => {
                eprintln!("unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }

    if selftest {
        let img_dir = "target/qemu-test";
        if let Err(e) = std::fs::create_dir_all(img_dir) {
            eprintln!("failed to create {img_dir}: {e}");
            return 2;
        }
        let img_path = format!("{img_dir}/selftest.img");
        let sector = selftest::boot_sector();
        if let Err(e) = std::fs::write(&img_path, &sector) {
            eprintln!("failed to write {img_path}: {e}");
            return 2;
        }
        image = Some(img_path);
        expects.push("HVOS-SELFTEST-OK".to_string());
    }

    let image = match image {
        Some(p) => p,
        None => {
            eprintln!("error: --image or --selftest is required");
            return 2;
        }
    };

    let opts = qemu::Opts {
        image,
        expects,
        nots,
        timeout_secs: timeout,
        kvm,
        extra,
        name,
        input,
    };

    let result = qemu::run(&opts);

    if result.ok {
        println!("PASS (log: {})", result.log_path);
        0
    } else {
        if !result.missing.is_empty() {
            eprintln!("missing: {:?}", result.missing);
        }
        if !result.forbidden.is_empty() {
            eprintln!("forbidden: {:?}", result.forbidden);
        }
        // Print the last 40 lines of the log.
        if let Ok(log) = std::fs::read_to_string(&result.log_path) {
            let lines: Vec<&str> = log.lines().collect();
            let start = lines.len().saturating_sub(40);
            for line in &lines[start..] {
                eprintln!("{line}");
            }
        }
        eprintln!("log: {}", result.log_path);
        1
    }
}
