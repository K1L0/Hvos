//! Spawn qemu-system-x86_64, poll the serial log, and decide pass/fail via
//! `crate::verdict`. Always kills and reaps the child before returning.

use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::result::Result as Result2;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// Decoded scripted serial input (only with `--input`).
    pub input: Option<Vec<u8>>,
}

/// Exact bytes the host HTTP responder (card 21.2) sends for every connection.
pub const HOST_HTTP_RESPONSE: &[u8] =
    b"HTTP/1.0 200 OK\r\nContent-Length: 18\r\n\r\nHVOS_HOST_HTTP_OK\n";

/// Address inside QEMU's SLIRP network that the guest connects to (port 80) to reach the host
/// responder through `guestfwd`.
pub const GUESTFWD_ADDR: &str = "10.0.2.100";

/// Deterministic local HTTP responder bound on `127.0.0.1:0` (an ephemeral port, so parallel
/// `test-qemu` runs never collide). Every accepted connection is served on its own thread, so any
/// number of sequential or concurrent connections get the same fixed response.
struct HttpResponder {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn serve_conn(mut s: TcpStream) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    // Read the request head first so closing never resets a connection with unread data.
    let mut req = Vec::new();
    let mut buf = [0u8; 512];
    while req.len() < 8192 && !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    if s.write_all(HOST_HTTP_RESPONSE).is_ok() {
        let _ = s.flush();
        let _ = s.shutdown(Shutdown::Write);
        // Drain until the peer closes (bounded by the read timeout) for a clean FIN exchange.
        while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
    }
}

impl HttpResponder {
    fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        std::thread::spawn(move || serve_conn(s));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        Ok(Self {
            port,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for HttpResponder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub struct Result {
    pub ok: bool,
    pub missing: Vec<String>,
    pub forbidden: Vec<String>,
    pub log_path: String,
}

/// Decode the escapes `\r`, `\n` and `\\` in `--input` text.
/// Any other escape (or a trailing backslash) is an error.
pub fn decode_input(text: &str) -> Result2<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('\\') => out.push(b'\\'),
            Some(o) => return Err(format!("unknown escape \\{o} in --input")),
            None => return Err("trailing backslash in --input".to_string()),
        }
    }
    Ok(out)
}

/// Size of the per-run host persistence disk (card 22.2).
pub const PERSIST_DISK_BYTES: u64 = 32 * 1024 * 1024;

/// Create (or truncate back to zeros) the per-run persistence disk image `path`: a sparse raw
/// file of `PERSIST_DISK_BYTES` zero bytes. The name embeds `--name`, so parallel workers never
/// share an image.
fn create_persist_image(path: &str) -> std::io::Result<()> {
    let _ = fs::remove_file(path);
    let f = fs::File::create(path)?;
    f.set_len(PERSIST_DISK_BYTES)
}

fn build_args(
    opts: &Opts,
    log_path: &str,
    in_path: Option<&str>,
    http_port: u16,
    persist_path: &str,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-display".into(),
        "none".into(),
        "-no-reboot".into(),
        "-m".into(),
        "512M".into(),
    ];
    match in_path {
        Some(inp) => {
            args.push("-chardev".into());
            args.push(format!("file,id=ser0,path={log_path},input-path={inp}"));
            args.push("-serial".into());
            args.push("chardev:ser0".into());
        }
        None => {
            args.push("-serial".into());
            args.push(format!("file:{log_path}"));
        }
    }
    args.push("-device".into());
    args.push("isa-debug-exit,iobase=0xf4,iosize=0x04".into());

    if opts.image.ends_with(".iso") {
        args.push("-cdrom".into());
        args.push(opts.image.clone());
        args.push("-M".into());
        args.push("q35".into());
    } else {
        args.push("-drive".into());
        args.push(format!("format=raw,file={}", opts.image));
    }

    // Host uplink NIC (card 21.0): legacy virtio-net on QEMU user networking (SLIRP); each QEMU
    // process gets its own private 10.0.2.0/24 network. Card 21.2 adds a `guestfwd` so the guest
    // reaches the host HTTP responder at 10.0.2.100:80; the only host port involved is the
    // responder's ephemeral 127.0.0.1 listener, so `-P 3` runs cannot collide (no `hostfwd`).
    args.push("-netdev".into());
    args.push(format!(
        "user,id=net0,guestfwd=tcp:{GUESTFWD_ADDR}:80-tcp:127.0.0.1:{http_port}"
    ));
    args.push("-device".into());
    args.push("virtio-net-pci,netdev=net0,disable-modern=on".into());

    // Host persistence disk (card 22.2): legacy virtio-blk the hypervisor drives itself
    // (`Hc::HostBlkIo`), backed by this run's private raw image.
    args.push("-drive".into());
    args.push(format!(
        "file={persist_path},if=none,id=persist0,format=raw"
    ));
    args.push("-device".into());
    args.push("virtio-blk-pci,drive=persist0,disable-modern=on".into());

    if opts.kvm {
        args.push("-accel".into());
        args.push("kvm".into());
        args.push("-cpu".into());
        args.push("host".into());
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

    let in_path = opts.input.as_ref().map(|bytes| {
        let p = format!("{log_dir}/{}.in", opts.name);
        fs::write(&p, bytes).expect("failed to write scripted input file");
        p
    });
    let persist_path = format!("{log_dir}/{}-persist.img", opts.name);
    create_persist_image(&persist_path).expect("failed to create persistence disk image");
    let responder = HttpResponder::start().expect("failed to bind host HTTP responder");
    let args = build_args(
        opts,
        &log_path,
        in_path.as_deref(),
        responder.port,
        &persist_path,
    );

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

#[cfg(test)]
mod tests {
    use super::decode_input;

    #[test]
    fn persist_image_is_zeroed_32_mib_and_retruncated() {
        let p = std::env::temp_dir().join(format!("hvos-persist-{}.img", std::process::id()));
        let path = p.to_str().unwrap();
        super::create_persist_image(path).unwrap();
        std::fs::write(&p, b"dirty").unwrap();
        super::create_persist_image(path).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(bytes.len() as u64, super::PERSIST_DISK_BYTES);
        assert!(bytes.iter().all(|&b| b == 0));
    }

    #[test]
    fn decodes_known_escapes() {
        assert_eq!(decode_input("\\r\\r\\rhi\\n").unwrap(), b"\r\r\rhi\n");
        assert_eq!(decode_input("a\\\\b").unwrap(), b"a\\b");
        assert_eq!(decode_input("plain").unwrap(), b"plain");
    }

    #[test]
    fn uplink_nic_args_present_without_host_ports() {
        let opts = super::Opts {
            image: "x.iso".into(),
            expects: Vec::new(),
            nots: Vec::new(),
            timeout_secs: 1,
            kvm: false,
            extra: Vec::new(),
            name: "t".into(),
            input: None,
        };
        let args = super::build_args(&opts, "t.log", None, 4242, "t-persist.img").join(" ");
        assert!(args.contains(
            "-netdev user,id=net0,guestfwd=tcp:10.0.2.100:80-tcp:127.0.0.1:4242 -device virtio-net-pci,netdev=net0,disable-modern=on"
        ));
        assert!(!args.contains("hostfwd"));
        assert!(args.contains(
            "-drive file=t-persist.img,if=none,id=persist0,format=raw -device virtio-blk-pci,drive=persist0,disable-modern=on"
        ));
    }

    #[test]
    fn responder_serves_sequential_and_concurrent_connections() {
        use std::io::{Read, Write};
        let r = super::HttpResponder::start().unwrap();
        let port = r.port;
        let fetch = move || {
            let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            c.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
            let mut got = Vec::new();
            c.read_to_end(&mut got).unwrap();
            got
        };
        for _ in 0..3 {
            assert_eq!(fetch(), super::HOST_HTTP_RESPONSE);
        }
        let hs: Vec<_> = (0..4).map(|_| std::thread::spawn(fetch)).collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), super::HOST_HTTP_RESPONSE);
        }
    }

    #[test]
    fn rejects_unknown_or_trailing_escape() {
        assert!(decode_input("\\t").is_err());
        assert!(decode_input("abc\\").is_err());
    }
}
