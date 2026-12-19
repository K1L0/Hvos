//! `qrexec`-style `dom0`-brokered clipboard & single-file transfer policy core (Batch 50).
//!
//! Pure, `#![no_std]`, zero-`alloc` module shared between `virtio-modern` unit tests and
//! `dom0-rt`:
//!   * Strict 64 KiB (`CLIP_MAX_BYTES`) text cap for brokered clipboard copy/paste;
//!   * Full ANSI CSI/OSC/DCS/APC/PM/SOS/ESC/C0/C1 control-sequence stripping when pasting
//!     into a terminal tab (`[2: WORK]` / CLI tabs);
//!   * Single-file validation (`validate_source_path`, `validate_file_stat`, `sanitize_basename`,
//!     `build_incoming_path`) rejecting symlinks, devices/FIFOs/sockets/dirs, `..` path
//!     traversal, control characters, and files exceeding 16 MiB (`QVM_COPY_MAX_BYTES`);
//!   * Wire framing helpers (`QVM1` single-chunk, `QVM0`/`QVMC` multi-chunk, `QVMREQ`/`QVMACK`/
//!     `QVMERR`/`QVMDST`), volatile buffer zeroization, and a pure [`QrexecBroker`] state
//!     machine proving hotkey-gated clipboard isolation, uninvolved-tab denial, and
//!     automatic staging-buffer wipe on completion or error.
#![allow(dead_code)]

use core::fmt;

/// Strict clipboard text size cap (64 KiB, matches `hv_abi::CLIPBOARD_STAGING_MAX`).
pub const CLIP_MAX_BYTES: usize = 65_536;
/// Strict single-file copy size cap (16 MiB).
pub const QVM_COPY_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Maximum payload bytes carried in a single vsock transfer chunk (30 KiB, fits in 32 KiB frame).
pub const QVM_COPY_CHUNK_MAX: usize = 30 * 1024;
/// Maximum sanitized filename length (matches `hv_abi::DIODE_FILENAME_MAX`).
pub const QVM_FILENAME_MAX: usize = 127;
/// Maximum full destination incoming path length.
pub const QVM_DST_PATH_MAX: usize = 240;

/// POSIX `st_mode` file-type mask & constants.
pub const S_IFMT: u32 = 0o170_000;
pub const S_IFREG: u32 = 0o100_000;
pub const S_IFLNK: u32 = 0o120_000;
pub const S_IFCHR: u32 = 0o020_000;
pub const S_IFBLK: u32 = 0o060_000;
pub const S_IFIFO: u32 = 0o010_000;
pub const S_IFSOCK: u32 = 0o140_000;
pub const S_IFDIR: u32 = 0o040_000;

/// Audit deny reason codes packed into `SecAuditEntry.missing_cap` low 32 bits.
pub const DENY_PATH_TRAVERSAL: u32 = 1;
pub const DENY_SYMLINK: u32 = 2;
pub const DENY_NON_REGULAR: u32 = 3;
pub const DENY_OVERSIZED: u32 = 4;
pub const DENY_BAD_FILENAME: u32 = 5;
pub const DENY_POLICY: u32 = 6;
pub const DENY_SHA_MISMATCH: u32 = 7;
/// Batch 53: explicit clipboard paste deny reasons for `QREXEC_AUDIT_CLIP_DENY`.
pub const DENY_CLIP_EMPTY: u32 = 8;
pub const DENY_CLIP_ZONE_POLICY: u32 = 9;
pub const DENY_CLIP_CAP_MISSING: u32 = 10;
pub const DENY_CLIP_TOO_LARGE: u32 = 11;

/// Errors returned by `qrexec` clipboard and single-file copy validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QrexecError {
    ClipboardEmpty,
    ClipboardTooLarge,
    ClipboardBufferTooSmall,
    NotAuthorized,
    PathEmpty,
    PathTraversal,
    PathUnsafeChars,
    PathSystemDevice,
    SymlinkRejected,
    NotRegularFile,
    FileTooLarge,
    BadFilename,
    BufferTooSmall,
    MalformedFrame,
    ShaMismatch,
}

impl QrexecError {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ClipboardEmpty => "clipboard empty",
            Self::ClipboardTooLarge => "clipboard exceeds 64 KiB cap",
            Self::ClipboardBufferTooSmall => "clipboard output buffer too small",
            Self::NotAuthorized => "operation not authorized by dom0 hotkey",
            Self::PathEmpty => "empty path",
            Self::PathTraversal => "path traversal (..) rejected",
            Self::PathUnsafeChars => "unsafe characters in path",
            Self::PathSystemDevice => "system/device path rejected",
            Self::SymlinkRejected => "symlink rejected",
            Self::NotRegularFile => "non-regular file rejected",
            Self::FileTooLarge => "file exceeds 16 MiB cap",
            Self::BadFilename => "invalid filename",
            Self::BufferTooSmall => "buffer too small",
            Self::MalformedFrame => "malformed qrexec frame",
            Self::ShaMismatch => "sha256 digest mismatch",
        }
    }

    pub const fn deny_reason(&self) -> u32 {
        match self {
            Self::PathTraversal | Self::PathUnsafeChars => DENY_PATH_TRAVERSAL,
            Self::SymlinkRejected => DENY_SYMLINK,
            Self::NotRegularFile | Self::PathSystemDevice => DENY_NON_REGULAR,
            Self::FileTooLarge => DENY_OVERSIZED,
            Self::ClipboardTooLarge => DENY_CLIP_TOO_LARGE,
            Self::ClipboardEmpty => DENY_CLIP_EMPTY,
            Self::PathEmpty | Self::BadFilename => DENY_BAD_FILENAME,
            Self::ShaMismatch => DENY_SHA_MISMATCH,
            _ => DENY_POLICY,
        }
    }
}

/// Returns a short human-readable name for a `DENY_*` reason code (for `sec-audit`).
pub const fn deny_reason_name(code: u32) -> &'static str {
    match code {
        DENY_PATH_TRAVERSAL => "path-traversal",
        DENY_SYMLINK => "symlink",
        DENY_NON_REGULAR => "non-regular",
        DENY_OVERSIZED => "oversized",
        DENY_BAD_FILENAME => "bad-filename",
        DENY_POLICY => "policy",
        DENY_SHA_MISMATCH => "sha256-mismatch",
        DENY_CLIP_EMPTY => "empty",
        DENY_CLIP_ZONE_POLICY => "zone_policy",
        DENY_CLIP_CAP_MISSING => "cap_missing",
        DENY_CLIP_TOO_LARGE => "too_large",
        _ => "denied",
    }
}

/// Classify a clipboard paste denial into an explicit `DENY_CLIP_*` reason code (Batch 53):
/// - `cap_missing` (target domain lacks `CAP_CLIPBOARD_IN`) -> `DENY_CLIP_CAP_MISSING` (`"cap_missing"`)
/// - `paste_errno == -2` (`Errno::NoEnt`) or `src_dom == 0` -> `DENY_CLIP_EMPTY` (`"empty"`)
/// - `paste_errno == -22` (`Errno::Inval`) -> `DENY_CLIP_TOO_LARGE` (`"too_large"`)
/// - `paste_errno == -1` (`Errno::Perm`) -> `DENY_CLIP_ZONE_POLICY` (`"zone_policy"`)
/// - anything else -> `DENY_POLICY` (`"policy"`)
pub const fn classify_clip_deny_reason(src_dom: u32, paste_errno: i64, cap_missing: bool) -> u32 {
    if cap_missing {
        DENY_CLIP_CAP_MISSING
    } else if paste_errno == -2 || src_dom == 0 {
        DENY_CLIP_EMPTY
    } else if paste_errno == -22 {
        DENY_CLIP_TOO_LARGE
    } else if paste_errno == -1 {
        DENY_CLIP_ZONE_POLICY
    } else {
        DENY_POLICY
    }
}

/// Zeroizes a byte slice using volatile writes so the compiler cannot elide clearing secrets.
pub fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned mutable reference to a byte inside `buf`.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

// ---------------------------------------------------------------------------
// Clipboard Validation & Terminal Control-Sequence Sanitization
// ---------------------------------------------------------------------------

/// Enforces the strict 64 KiB clipboard cap.
pub const fn validate_clipboard_len(len: usize) -> Result<(), QrexecError> {
    if len > CLIP_MAX_BYTES {
        Err(QrexecError::ClipboardTooLarge)
    } else {
        Ok(())
    }
}

/// Sanitizes clipboard text destined for a terminal tab (`[2: WORK]` / CLI tabs):
///   * Rejects payloads > `CLIP_MAX_BYTES` (64 KiB);
///   * Strips ANSI CSI (`ESC [` ... final), OSC (`ESC ]` ... BEL/ST), DCS/SOS/PM/APC
///     (`ESC P`/`X`/`^`/`_` ... ST), 8-bit C1 controls (`0x80..=0x9F` and UTF-8 `U+0080..=U+009F`),
///     2-byte ESC sequences, C0 control chars (`0x00..=0x1F`) and DEL (`0x7F`);
///   * Preserves printable ASCII (`0x20..=0x7E`), `\t`, `\n` (normalizing `\r\n` -> `\n` and
///     dropping bare `\r`), and valid non-C1 multi-byte UTF-8 sequences.
///
/// Returns the sanitized byte length written into `out`.
pub fn sanitize_terminal_clipboard(input: &[u8], out: &mut [u8]) -> Result<usize, QrexecError> {
    validate_clipboard_len(input.len())?;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Normal,
        Esc,
        Csi,
        Osc,
        OscEsc,
        StringSeq,
        StringSeqEsc,
    }

    let mut mode = Mode::Normal;
    let mut w = 0usize;
    let mut i = 0usize;

    while i < input.len() {
        let b = input[i];
        match mode {
            Mode::Normal => {
                if b == 0x1B {
                    mode = Mode::Esc;
                    i += 1;
                } else if b == 0x9B {
                    // 8-bit C1 CSI
                    mode = Mode::Csi;
                    i += 1;
                } else if b == 0x9D {
                    // 8-bit C1 OSC
                    mode = Mode::Osc;
                    i += 1;
                } else if matches!(b, 0x90 | 0x98 | 0x9E | 0x9F) {
                    // 8-bit C1 DCS / SOS / PM / APC
                    mode = Mode::StringSeq;
                    i += 1;
                } else if b == b'\r' {
                    // Normalize CRLF -> LF; drop bare CR so it cannot spoof terminal lines.
                    if i + 1 < input.len() && input[i + 1] == b'\n' {
                        if w >= out.len() {
                            return Err(QrexecError::ClipboardBufferTooSmall);
                        }
                        out[w] = b'\n';
                        w += 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                } else if b == b'\n' || b == b'\t' || (0x20..=0x7E).contains(&b) {
                    if w >= out.len() {
                        return Err(QrexecError::ClipboardBufferTooSmall);
                    }
                    out[w] = b;
                    w += 1;
                    i += 1;
                } else if b < 0x20 || b == 0x7F || (0x80..=0x9F).contains(&b) {
                    // Strip C0, DEL, and stray C1 control bytes.
                    i += 1;
                } else if b >= 0xC2 {
                    // Preserve valid multi-byte UTF-8 except UTF-8 encoded C1 (U+0080..=U+009F = C2 80..9F).
                    let seq_len = if b <= 0xDF {
                        2
                    } else if b <= 0xEF {
                        3
                    } else if b <= 0xF4 {
                        4
                    } else {
                        0
                    };
                    if seq_len >= 2
                        && i + seq_len <= input.len()
                        && input[i + 1..i + seq_len]
                            .iter()
                            .all(|&c| (c & 0xC0) == 0x80)
                    {
                        let is_utf8_c1 =
                            seq_len == 2 && b == 0xC2 && (0x80..=0x9F).contains(&input[i + 1]);
                        if !is_utf8_c1 {
                            if w + seq_len > out.len() {
                                return Err(QrexecError::ClipboardBufferTooSmall);
                            }
                            out[w..w + seq_len].copy_from_slice(&input[i..i + seq_len]);
                            w += seq_len;
                        }
                        i += seq_len;
                    } else {
                        // Invalid/truncated UTF-8 byte: drop.
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            Mode::Esc => {
                match b {
                    b'[' => mode = Mode::Csi,
                    b']' => mode = Mode::Osc,
                    b'P' | b'X' | b'^' | b'_' => mode = Mode::StringSeq,
                    // 2-byte ESC sequence (or intermediate followed by final; drop next byte too if intermediate).
                    0x20..=0x2F => {
                        // Stay in Esc to consume final byte of nF sequence.
                    }
                    _ => mode = Mode::Normal,
                }
                i += 1;
            }
            Mode::Csi => {
                // Parameter bytes 0x30..=0x3F and intermediate bytes 0x20..=0x2F continue CSI;
                // final byte 0x40..=0x7E terminates CSI. Any other byte aborts CSI safely.
                if (0x20..=0x3F).contains(&b) {
                    i += 1;
                } else {
                    mode = Mode::Normal;
                    i += 1;
                }
            }
            Mode::Osc => {
                if b == 0x07 || b == 0x9C {
                    mode = Mode::Normal;
                } else if b == 0x1B {
                    mode = Mode::OscEsc;
                }
                i += 1;
            }
            Mode::OscEsc => {
                if b == b'\\' {
                    mode = Mode::Normal;
                } else {
                    mode = Mode::Osc;
                }
                i += 1;
            }
            Mode::StringSeq => {
                if b == 0x9C {
                    mode = Mode::Normal;
                } else if b == 0x1B {
                    mode = Mode::StringSeqEsc;
                }
                i += 1;
            }
            Mode::StringSeqEsc => {
                if b == b'\\' {
                    mode = Mode::Normal;
                } else {
                    mode = Mode::StringSeq;
                }
                i += 1;
            }
        }
    }

    Ok(w)
}

// ---------------------------------------------------------------------------
// Single-File Path, Stat & Basename Validation (`qvm-copy`)
// ---------------------------------------------------------------------------

/// Validates a source file path supplied to `qvm-copy <src> <dst> <path>`:
///   * Rejects empty paths, NUL/control characters, backslashes, trailing `/`;
///   * Rejects any `..` traversal component or final `.` component;
///   * Rejects `/dev/`, `/proc/`, `/sys/` device/pseudo-FS prefixes;
///   * Returns the raw basename slice (after the final `/`).
pub fn validate_source_path(path: &str) -> Result<&str, QrexecError> {
    if path.is_empty() {
        return Err(QrexecError::PathEmpty);
    }
    if path.ends_with('/') {
        return Err(QrexecError::BadFilename);
    }
    for b in path.bytes() {
        if b < 0x20 || b == 0x7F || b == b'\\' {
            return Err(QrexecError::PathUnsafeChars);
        }
    }
    if path == "/dev"
        || path.starts_with("/dev/")
        || path == "/proc"
        || path.starts_with("/proc/")
        || path == "/sys"
        || path.starts_with("/sys/")
    {
        return Err(QrexecError::PathSystemDevice);
    }
    let mut last = "";
    for comp in path.split('/') {
        if comp == ".." {
            return Err(QrexecError::PathTraversal);
        }
        if !comp.is_empty() {
            last = comp;
        }
    }
    if last.is_empty() || last == "." || last == ".." {
        return Err(QrexecError::BadFilename);
    }
    Ok(last)
}

/// Validates POSIX `st_mode` and byte `size` for single-file transfer:
///   * Explicitly rejects symlinks (`S_IFLNK`), devices (`S_IFCHR`/`S_IFBLK`), FIFOs, sockets, dirs;
///   * Accepts regular files (`S_IFREG`) only with `size <= QVM_COPY_MAX_BYTES` (16 MiB).
pub const fn validate_file_stat(mode: u32, size: u64) -> Result<(), QrexecError> {
    let ftype = mode & S_IFMT;
    if ftype == S_IFLNK {
        return Err(QrexecError::SymlinkRejected);
    }
    if ftype != S_IFREG {
        return Err(QrexecError::NotRegularFile);
    }
    if size > QVM_COPY_MAX_BYTES as u64 {
        return Err(QrexecError::FileTooLarge);
    }
    Ok(())
}

/// Sanitizes a filename into a safe single basename (`[A-Za-z0-9._-]`, <= `QVM_FILENAME_MAX`).
/// Rejects empty names, `.`, `..`, path separators, NUL/control chars, and hidden leading `..`.
pub fn sanitize_basename(raw: &str, out: &mut [u8]) -> Result<usize, QrexecError> {
    if raw.is_empty() || raw == "." || raw == ".." {
        return Err(QrexecError::BadFilename);
    }
    if raw.contains('/') || raw.contains('\\') || raw.contains("..") {
        return Err(QrexecError::PathTraversal);
    }
    let mut w = 0usize;
    let mut has_alnum = false;
    for b in raw.bytes() {
        if b < 0x20 || b == 0x7F {
            zeroize_bytes(&mut out[..w]);
            return Err(QrexecError::PathUnsafeChars);
        }
        if w >= QVM_FILENAME_MAX || w >= out.len() {
            zeroize_bytes(&mut out[..w]);
            return Err(QrexecError::BadFilename);
        }
        let safe = if b.is_ascii_alphanumeric() {
            has_alnum = true;
            b
        } else if matches!(b, b'.' | b'_' | b'-') {
            b
        } else {
            b'_'
        };
        out[w] = safe;
        w += 1;
    }
    if w == 0 || !has_alnum || out[0] == b'.' && w == 1 {
        return Err(QrexecError::BadFilename);
    }
    // Reject leading `.` followed by `.` or pure dots.
    if out[..w].iter().all(|&b| b == b'.') {
        return Err(QrexecError::PathTraversal);
    }
    Ok(w)
}

/// Builds the quarantined destination path `/home/user/QubesIncoming/<src>/<sanitized_basename>`
/// into `out`, returning its byte length.
pub fn build_incoming_path(
    src_label: &str,
    sanitized_basename: &str,
    out: &mut [u8],
) -> Result<usize, QrexecError> {
    // Re-verify basename safety defensively.
    let mut base_check = [0u8; QVM_FILENAME_MAX];
    let blen = sanitize_basename(sanitized_basename, &mut base_check)?;
    if src_label.is_empty() || src_label.len() > 32 {
        return Err(QrexecError::BadFilename);
    }
    let mut src_clean = [0u8; 32];
    let mut slen = 0usize;
    for b in src_label.bytes() {
        let c = if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            b.to_ascii_lowercase()
        } else {
            continue;
        };
        src_clean[slen] = c;
        slen += 1;
    }
    if slen == 0 {
        return Err(QrexecError::BadFilename);
    }
    const PREFIX: &[u8] = b"/home/user/QubesIncoming/";
    let total = PREFIX.len() + slen + 1 + blen;
    if total > QVM_DST_PATH_MAX || total > out.len() {
        return Err(QrexecError::BufferTooSmall);
    }
    let mut p = 0;
    out[p..p + PREFIX.len()].copy_from_slice(PREFIX);
    p += PREFIX.len();
    out[p..p + slen].copy_from_slice(&src_clean[..slen]);
    p += slen;
    out[p] = b'/';
    p += 1;
    out[p..p + blen].copy_from_slice(&base_check[..blen]);
    p += blen;
    Ok(p)
}

// ---------------------------------------------------------------------------
// Wire Framing Helpers (`QVM1` / `QVM0` / `QVMC` / `QVMERR`)
// ---------------------------------------------------------------------------

/// Parsed header of a guest-exported `qvm-copy` file frame (`QVM1` or `QVM0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QvmFileHeader<'a> {
    /// True if all payload bytes are contained in this single frame (`QVM1`),
    /// false if additional `QVMC` continuation chunks follow (`QVM0`).
    pub single_chunk: bool,
    /// POSIX `st_mode` reported by guest `fstat()`.
    pub mode: u32,
    /// Total file size in bytes.
    pub total_size: u64,
    /// Source path reported by the guest.
    pub path: &'a str,
    /// Payload bytes present in this frame.
    pub body: &'a [u8],
}

fn parse_u32_hex(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 8 {
        return None;
    }
    let mut v = 0u32;
    for b in s.bytes() {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return None,
        };
        v = v.checked_mul(16)?.checked_add(u32::from(d))?;
    }
    Some(v)
}

fn parse_u64_dec(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 20 {
        return None;
    }
    let mut v = 0u64;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(v)
}

/// Parses a guest `xfer_out` frame starting with `QVM1 <mode_hex> <size_dec> <path>\n<body>`,
/// `QVM0 <mode_hex> <size_dec> <path>\n<body>`, or `QVMERR <reason>\n`.
pub fn parse_qvm_export_frame(frame: &[u8]) -> Result<QvmFileHeader<'_>, QrexecError> {
    let nl = frame
        .iter()
        .position(|&b| b == b'\n')
        .ok_or(QrexecError::MalformedFrame)?;
    let hdr = core::str::from_utf8(&frame[..nl]).map_err(|_| QrexecError::MalformedFrame)?;
    let body = &frame[nl + 1..];

    if let Some(reason) = hdr.strip_prefix("QVMERR ") {
        return Err(match reason.trim() {
            "symlink" => QrexecError::SymlinkRejected,
            "nonreg" => QrexecError::NotRegularFile,
            "traversal" => QrexecError::PathTraversal,
            "oversized" => QrexecError::FileTooLarge,
            "badname" => QrexecError::BadFilename,
            _ => QrexecError::NotRegularFile,
        });
    }

    let (single_chunk, rest) = if let Some(r) = hdr.strip_prefix("QVM1 ") {
        (true, r)
    } else if let Some(r) = hdr.strip_prefix("QVM0 ") {
        (false, r)
    } else {
        return Err(QrexecError::MalformedFrame);
    };

    let (mode_s, rest) = rest.split_once(' ').ok_or(QrexecError::MalformedFrame)?;
    let (size_s, path) = rest.split_once(' ').ok_or(QrexecError::MalformedFrame)?;
    let mode = parse_u32_hex(mode_s).ok_or(QrexecError::MalformedFrame)?;
    let total_size = parse_u64_dec(size_s).ok_or(QrexecError::MalformedFrame)?;

    validate_source_path(path)?;
    validate_file_stat(mode, total_size)?;
    if single_chunk && body.len() as u64 != total_size {
        return Err(QrexecError::MalformedFrame);
    }
    if body.len() as u64 > total_size {
        return Err(QrexecError::FileTooLarge);
    }

    Ok(QvmFileHeader {
        single_chunk,
        mode,
        total_size,
        path,
        body,
    })
}

/// Parses a continuation chunk frame `QVMC <offset_dec>\n<body>`.
pub fn parse_qvm_chunk_frame(frame: &[u8]) -> Result<(u64, &[u8]), QrexecError> {
    let nl = frame
        .iter()
        .position(|&b| b == b'\n')
        .ok_or(QrexecError::MalformedFrame)?;
    let hdr = core::str::from_utf8(&frame[..nl]).map_err(|_| QrexecError::MalformedFrame)?;
    let off_s = hdr
        .strip_prefix("QVMC ")
        .ok_or(QrexecError::MalformedFrame)?;
    let offset = parse_u64_dec(off_s).ok_or(QrexecError::MalformedFrame)?;
    Ok((offset, &frame[nl + 1..]))
}

/// Formats a 32-byte SHA-256 digest as 64 lowercase hex ASCII bytes.
pub fn format_sha256_hex(digest: &[u8; 32], out: &mut [u8; 64]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (i, &b) in digest.iter().enumerate() {
        out[i * 2] = HEX[(b >> 4) as usize];
        out[i * 2 + 1] = HEX[(b & 0x0F) as usize];
    }
}

/// Formats a compact redacted clipboard audit summary (`src_dom`, `dst_dom`, `bytes` only —
/// NEVER clipboard contents).
pub fn fmt_clip_audit(
    w: &mut dyn fmt::Write,
    verb: &str,
    src_dom: u32,
    dst_dom: u32,
    bytes: usize,
) -> fmt::Result {
    if dst_dom == 0 {
        write!(w, "[sec-audit] {verb} src=d{src_dom} bytes={bytes}")
    } else {
        write!(
            w,
            "[sec-audit] {verb} src=d{src_dom} dst=d{dst_dom} bytes={bytes}"
        )
    }
}

// ---------------------------------------------------------------------------
// Pure `QrexecBroker` State Machine (host-testable clipboard & file staging)
// ---------------------------------------------------------------------------

/// Pure, zero-`alloc` `dom0` clipboard & file-transfer broker state machine.
///
/// Enforces:
///   * Explicit `dom0`-hotkey-only copy (`latch_copy`) and single-use paste (`paste_to`);
///   * Strict 64 KiB clipboard cap + terminal control-sequence stripping for terminal tabs;
///   * An uninvolved third tab calling `read_without_hotkey` always gets `NotAuthorized`;
///   * Volatile zeroization of clipboard and file staging buffers on consumption, wipe, or error.
pub struct QrexecBroker {
    clip_buf: [u8; CLIP_MAX_BYTES],
    clip_len: usize,
    clip_src_dom: u32,
    file_stage: [u8; QVM_COPY_CHUNK_MAX],
    file_stage_len: usize,
    file_src_dom: u32,
    file_dst_dom: u32,
    file_expected_size: u64,
    file_transferred: u64,
    pub clip_copies: u64,
    pub clip_pastes: u64,
    pub clip_denies: u64,
    pub file_copies: u64,
    pub file_denies: u64,
}

impl Default for QrexecBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl QrexecBroker {
    pub const fn new() -> Self {
        Self {
            clip_buf: [0u8; CLIP_MAX_BYTES],
            clip_len: 0,
            clip_src_dom: 0,
            file_stage: [0u8; QVM_COPY_CHUNK_MAX],
            file_stage_len: 0,
            file_src_dom: 0,
            file_dst_dom: 0,
            file_expected_size: 0,
            file_transferred: 0,
            clip_copies: 0,
            clip_pastes: 0,
            clip_denies: 0,
            file_copies: 0,
            file_denies: 0,
        }
    }

    pub const fn clip_state(&self) -> (u32, usize) {
        (self.clip_src_dom, self.clip_len)
    }

    /// Hotkey-triggered `Ctrl+Shift+C`: latches `src_dom`'s text into the broker's global slot.
    pub fn latch_copy(&mut self, src_dom: u32, payload: &[u8]) -> Result<usize, QrexecError> {
        if payload.is_empty() {
            return Err(QrexecError::ClipboardEmpty);
        }
        if payload.len() > CLIP_MAX_BYTES {
            self.clip_denies += 1;
            return Err(QrexecError::ClipboardTooLarge);
        }
        zeroize_bytes(&mut self.clip_buf[..self.clip_len]);
        self.clip_buf[..payload.len()].copy_from_slice(payload);
        self.clip_len = payload.len();
        self.clip_src_dom = src_dom;
        self.clip_copies += 1;
        Ok(payload.len())
    }

    /// Any unprompted guest read without `dom0`'s `Ctrl+Shift+V` hotkey is unconditionally denied.
    pub fn guest_poll_without_hotkey(&mut self, _dom_id: u32) -> Result<usize, QrexecError> {
        self.clip_denies += 1;
        Err(QrexecError::NotAuthorized)
    }

    /// Hotkey-triggered `Ctrl+Shift+V` (Batch 53): pastes into `dst_dom` (sanitizing ANSI/control
    /// sequences when `dst_is_terminal` is true), returns `(src_dom, pasted_len)`, and keeps the
    /// global buffer latched for multi-tab pastes until explicit `wipe_clipboard()` (`Ctrl+Shift+X`).
    pub fn paste_to(
        &mut self,
        _dst_dom: u32,
        dst_is_terminal: bool,
        out: &mut [u8],
    ) -> Result<(u32, usize), QrexecError> {
        if self.clip_len == 0 {
            self.clip_denies += 1;
            return Err(QrexecError::ClipboardEmpty);
        }
        let src = self.clip_src_dom;
        let res = if dst_is_terminal {
            sanitize_terminal_clipboard(&self.clip_buf[..self.clip_len], out)
        } else if out.len() < self.clip_len {
            Err(QrexecError::ClipboardBufferTooSmall)
        } else {
            out[..self.clip_len].copy_from_slice(&self.clip_buf[..self.clip_len]);
            Ok(self.clip_len)
        };
        match res {
            Ok(n) => {
                self.clip_pastes += 1;
                Ok((src, n))
            }
            Err(e) => {
                self.clip_denies += 1;
                Err(e)
            }
        }
    }

    /// Explicitly wipes and zeroizes the global clipboard slot (`Ctrl+Shift+X`).
    pub fn wipe_clipboard(&mut self) {
        if self.clip_len > 0 {
            zeroize_bytes(&mut self.clip_buf[..self.clip_len]);
        }
        self.clip_len = 0;
        self.clip_src_dom = 0;
    }

    /// Begins a brokered single-file transfer, validating path, mode, size cap (16 MiB),
    /// and sanitizing the basename. Zeroizes staging buffer on any error.
    pub fn begin_file_copy(
        &mut self,
        src_dom: u32,
        dst_dom: u32,
        path: &str,
        mode: u32,
        total_size: u64,
        sanitized_out: &mut [u8],
    ) -> Result<usize, QrexecError> {
        self.clear_file_staging();
        let raw_base = match validate_source_path(path) {
            Ok(b) => b,
            Err(e) => {
                self.file_denies += 1;
                return Err(e);
            }
        };
        if let Err(e) = validate_file_stat(mode, total_size) {
            self.file_denies += 1;
            return Err(e);
        }
        let blen = match sanitize_basename(raw_base, sanitized_out) {
            Ok(n) => n,
            Err(e) => {
                self.file_denies += 1;
                return Err(e);
            }
        };
        self.file_src_dom = src_dom;
        self.file_dst_dom = dst_dom;
        self.file_expected_size = total_size;
        self.file_transferred = 0;
        Ok(blen)
    }

    /// Stages one file chunk, validates total transferred size <= expected & 16 MiB, copies
    /// into `dst_chunk`, and immediately zeroizes the internal staging buffer.
    pub fn forward_file_chunk(
        &mut self,
        chunk: &[u8],
        dst_chunk: &mut [u8],
    ) -> Result<usize, QrexecError> {
        if chunk.len() > QVM_COPY_CHUNK_MAX || chunk.len() > dst_chunk.len() {
            self.clear_file_staging();
            self.file_denies += 1;
            return Err(QrexecError::BufferTooSmall);
        }
        let next = self.file_transferred.saturating_add(chunk.len() as u64);
        if next > self.file_expected_size || next > QVM_COPY_MAX_BYTES as u64 {
            self.clear_file_staging();
            self.file_denies += 1;
            return Err(QrexecError::FileTooLarge);
        }
        self.file_stage[..chunk.len()].copy_from_slice(chunk);
        self.file_stage_len = chunk.len();
        dst_chunk[..chunk.len()].copy_from_slice(&self.file_stage[..chunk.len()]);
        zeroize_bytes(&mut self.file_stage[..self.file_stage_len]);
        self.file_stage_len = 0;
        self.file_transferred = next;
        Ok(chunk.len())
    }

    /// Completes the file transfer, verifying exact byte count and clearing/zeroizing all state.
    pub fn finish_file_copy(&mut self) -> Result<u64, QrexecError> {
        let got = self.file_transferred;
        let expect = self.file_expected_size;
        self.clear_file_staging();
        if got != expect {
            self.file_denies += 1;
            return Err(QrexecError::MalformedFrame);
        }
        self.file_copies += 1;
        Ok(got)
    }

    /// Zeroizes and resets all file-copy staging state (called on completion or any error).
    pub fn clear_file_staging(&mut self) {
        zeroize_bytes(&mut self.file_stage);
        self.file_stage_len = 0;
        self.file_src_dom = 0;
        self.file_dst_dom = 0;
        self.file_expected_size = 0;
        self.file_transferred = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StackStr<const N: usize> {
        buf: [u8; N],
        len: usize,
    }
    impl<const N: usize> StackStr<N> {
        fn new() -> Self {
            Self {
                buf: [0u8; N],
                len: 0,
            }
        }
        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap()
        }
    }
    impl<const N: usize> core::fmt::Write for StackStr<N> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let b = s.as_bytes();
            if self.len + b.len() > N {
                return Err(core::fmt::Error);
            }
            self.buf[self.len..self.len + b.len()].copy_from_slice(b);
            self.len += b.len();
            Ok(())
        }
    }

    #[test]
    fn clipboard_size_cap_and_terminal_sanitization() {
        // Exact 64 KiB cap accepted; 64 KiB + 1 rejected.
        let exact = [b'A'; CLIP_MAX_BYTES];
        let mut out = [0u8; CLIP_MAX_BYTES];
        assert_eq!(
            sanitize_terminal_clipboard(&exact, &mut out),
            Ok(CLIP_MAX_BYTES)
        );
        let oversized = [b'X'; CLIP_MAX_BYTES + 1];
        assert_eq!(
            sanitize_terminal_clipboard(&oversized, &mut out),
            Err(QrexecError::ClipboardTooLarge)
        );

        // Strip CSI color/bracketed-paste, OSC 52 exfil, DCS, C0, DEL, bare CR, C1, UTF-8 C1;
        // preserve printable ASCII, tabs, LF (normalized from CRLF), and normal UTF-8.
        let hostile = b"hello\x1b[31mRED\x1b[0m \x1b]52;c;ZXZpbA==\x07world\x1b[201~!\r\n\t\x00\x07\x08\x7f\x9b2J\x1bPignored\x1b\\ok\r\xc2\x9b\xc3\xa9";
        let mut clean = [0u8; 256];
        let n = sanitize_terminal_clipboard(hostile, &mut clean).unwrap();
        assert_eq!(&clean[..n], b"helloRED world!\n\tok\xc3\xa9");
    }

    #[test]
    fn path_traversal_symlink_device_and_size_cap_rejection() {
        // Path traversal, control chars, backslashes, system/device paths rejected.
        assert_eq!(validate_source_path(""), Err(QrexecError::PathEmpty));
        assert_eq!(
            validate_source_path("/home/user/../etc/passwd"),
            Err(QrexecError::PathTraversal)
        );
        assert_eq!(
            validate_source_path("../../secret"),
            Err(QrexecError::PathTraversal)
        );
        assert_eq!(
            validate_source_path("/tmp/foo/.."),
            Err(QrexecError::PathTraversal)
        );
        assert_eq!(
            validate_source_path("/tmp/foo/."),
            Err(QrexecError::BadFilename)
        );
        assert_eq!(
            validate_source_path("/tmp/dir/"),
            Err(QrexecError::BadFilename)
        );
        assert_eq!(
            validate_source_path("/tmp/bad\nname"),
            Err(QrexecError::PathUnsafeChars)
        );
        assert_eq!(
            validate_source_path("/tmp/bad\\name"),
            Err(QrexecError::PathUnsafeChars)
        );
        assert_eq!(
            validate_source_path("/dev/sda"),
            Err(QrexecError::PathSystemDevice)
        );
        assert_eq!(
            validate_source_path("/proc/self/mem"),
            Err(QrexecError::PathSystemDevice)
        );
        assert_eq!(
            validate_source_path("/sys/kernel/notes"),
            Err(QrexecError::PathSystemDevice)
        );
        assert_eq!(
            validate_source_path("/home/user/report-2026.txt"),
            Ok("report-2026.txt")
        );

        // Stat mode checks: regular file <= 16 MiB allowed; symlink/char/blk/fifo/dir/>16MiB rejected.
        assert_eq!(validate_file_stat(S_IFREG | 0o644, 0), Ok(()));
        assert_eq!(
            validate_file_stat(S_IFREG | 0o600, QVM_COPY_MAX_BYTES as u64),
            Ok(())
        );
        assert_eq!(
            validate_file_stat(S_IFREG | 0o644, QVM_COPY_MAX_BYTES as u64 + 1),
            Err(QrexecError::FileTooLarge)
        );
        assert_eq!(
            validate_file_stat(S_IFLNK | 0o777, 16),
            Err(QrexecError::SymlinkRejected)
        );
        assert_eq!(
            validate_file_stat(S_IFCHR | 0o666, 0),
            Err(QrexecError::NotRegularFile)
        );
        assert_eq!(
            validate_file_stat(S_IFBLK | 0o660, 0),
            Err(QrexecError::NotRegularFile)
        );
        assert_eq!(
            validate_file_stat(S_IFIFO | 0o600, 0),
            Err(QrexecError::NotRegularFile)
        );
        assert_eq!(
            validate_file_stat(S_IFSOCK | 0o600, 0),
            Err(QrexecError::NotRegularFile)
        );
        assert_eq!(
            validate_file_stat(S_IFDIR | 0o755, 4096),
            Err(QrexecError::NotRegularFile)
        );
    }

    #[test]
    fn filename_sanitization_and_incoming_path() {
        let mut base = [0u8; QVM_FILENAME_MAX];
        let n = sanitize_basename("my report;rm -rf.txt", &mut base).unwrap();
        assert_eq!(&base[..n], b"my_report_rm_-rf.txt");

        let mut bad = [0u8; QVM_FILENAME_MAX];
        assert_eq!(
            sanitize_basename("..", &mut bad),
            Err(QrexecError::BadFilename)
        );
        assert_eq!(
            sanitize_basename("a..b", &mut bad),
            Err(QrexecError::PathTraversal)
        );
        assert_eq!(
            sanitize_basename("a/b", &mut bad),
            Err(QrexecError::PathTraversal)
        );
        assert_eq!(
            sanitize_basename("...", &mut bad),
            Err(QrexecError::PathTraversal)
        );
        assert_eq!(
            sanitize_basename("foo\x00bar", &mut bad),
            Err(QrexecError::PathUnsafeChars)
        );
        assert!(bad[..4].iter().all(|&b| b == 0));

        let mut dst = [0u8; QVM_DST_PATH_MAX];
        let dn = build_incoming_path("GUI", core::str::from_utf8(&base[..n]).unwrap(), &mut dst)
            .unwrap();
        assert_eq!(
            &dst[..dn],
            b"/home/user/QubesIncoming/gui/my_report_rm_-rf.txt"
        );
    }

    #[test]
    fn broker_hotkey_isolation_and_zeroization() {
        let mut broker = QrexecBroker::new();
        let secret = b"TOP_SECRET_CLIP\x1b[31m!";
        assert_eq!(broker.latch_copy(2, secret), Ok(secret.len()));
        assert_eq!(broker.clip_state(), (2, secret.len()));

        // Third uninvolved tab cannot read clipboard without explicit dom0 paste hotkey.
        assert_eq!(
            broker.guest_poll_without_hotkey(4),
            Err(QrexecError::NotAuthorized)
        );
        // Buffer remains latched until paste hotkey or wipe.
        assert_eq!(broker.clip_state(), (2, secret.len()));

        // Paste into terminal tab (dom 3) sanitizes ANSI sequence and keeps buffer latched
        // (Batch 53) so multi-tab pastes work without re-latching.
        let mut pasted = [0u8; 64];
        let (src, n) = broker.paste_to(3, true, &mut pasted).unwrap();
        assert_eq!(src, 2);
        assert_eq!(&pasted[..n], b"TOP_SECRET_CLIP!");
        assert_eq!(broker.clip_state(), (2, secret.len()));

        // Second paste into another tab (dom 4, graphical) succeeds without re-latching.
        let (src2, n2) = broker.paste_to(4, false, &mut pasted).unwrap();
        assert_eq!(src2, 2);
        assert_eq!(&pasted[..n2], secret);

        // Explicit Ctrl+Shift+X wipe zeroizes the buffer and clears state.
        broker.wipe_clipboard();
        assert_eq!(broker.clip_state(), (0, 0));
        assert!(broker.clip_buf[..secret.len()].iter().all(|&b| b == 0));

        // Paste after wipe fails closed (ClipboardEmpty) and increments clip_denies.
        let denies_before = broker.clip_denies;
        assert_eq!(
            broker.paste_to(4, false, &mut pasted),
            Err(QrexecError::ClipboardEmpty)
        );
        assert_eq!(broker.clip_denies, denies_before + 1);
        assert_eq!(broker.clip_copies, 1);
        assert_eq!(broker.clip_pastes, 2);

        // Audit formatting never contains clipboard payload.
        let mut audit = StackStr::<128>::new();
        fmt_clip_audit(&mut audit, "clip-paste", src, 3, n).unwrap();
        assert!(audit.as_str().contains("src=d2 dst=d3 bytes=16"));
        assert!(!audit.as_str().contains("TOP_SECRET"));

        // File copy staging zeroizes on both success and failure.
        let mut sname = [0u8; QVM_FILENAME_MAX];
        let blen = broker
            .begin_file_copy(2, 3, "/tmp/demo.bin", S_IFREG | 0o600, 12, &mut sname)
            .unwrap();
        assert_eq!(&sname[..blen], b"demo.bin");
        let mut out_chunk = [0u8; 32];
        assert_eq!(broker.forward_file_chunk(b"hello-", &mut out_chunk), Ok(6));
        assert!(broker.file_stage[..6].iter().all(|&b| b == 0));
        assert_eq!(broker.forward_file_chunk(b"world!", &mut out_chunk), Ok(6));
        assert_eq!(broker.finish_file_copy(), Ok(12));
        assert_eq!(broker.file_copies, 1);

        // Symlink rejection increments deny count and leaves staging cleared.
        assert_eq!(
            broker.begin_file_copy(2, 3, "/tmp/link", S_IFLNK | 0o777, 10, &mut sname),
            Err(QrexecError::SymlinkRejected)
        );
        assert_eq!(broker.file_denies, 1);

        // Export frame parser validates QVM1 and rejects QVMERR symlink.
        let hdr = parse_qvm_export_frame(b"QVM1 8180 5 /tmp/a.txt\nhello").unwrap();
        assert!(hdr.single_chunk);
        assert_eq!(hdr.total_size, 5);
        assert_eq!(hdr.body, b"hello");
        assert_eq!(
            parse_qvm_export_frame(b"QVMERR symlink\n"),
            Err(QrexecError::SymlinkRejected)
        );
    }

    #[test]
    fn explicit_clip_deny_reason_encoding_and_decoding() {
        assert_eq!(deny_reason_name(DENY_CLIP_EMPTY), "empty");
        assert_eq!(deny_reason_name(DENY_CLIP_ZONE_POLICY), "zone_policy");
        assert_eq!(deny_reason_name(DENY_CLIP_CAP_MISSING), "cap_missing");
        assert_eq!(deny_reason_name(DENY_CLIP_TOO_LARGE), "too_large");

        // Empty clipboard (`src_dom == 0` or `-ENOENT`) -> `empty`.
        assert_eq!(classify_clip_deny_reason(0, -2, false), DENY_CLIP_EMPTY);
        assert_eq!(classify_clip_deny_reason(2, -2, false), DENY_CLIP_EMPTY);
        assert_eq!(classify_clip_deny_reason(0, -1, false), DENY_CLIP_EMPTY);

        // Cross-zone ACL denial (`-EPERM` with valid source) -> `zone_policy`.
        assert_eq!(
            classify_clip_deny_reason(4, -1, false),
            DENY_CLIP_ZONE_POLICY
        );

        // Missing `CAP_CLIPBOARD_IN` -> `cap_missing`.
        assert_eq!(
            classify_clip_deny_reason(2, -1, true),
            DENY_CLIP_CAP_MISSING
        );

        // Oversized payload (`-EINVAL`) -> `too_large`.
        assert_eq!(
            classify_clip_deny_reason(2, -22, false),
            DENY_CLIP_TOO_LARGE
        );

        assert_eq!(QrexecError::ClipboardEmpty.deny_reason(), DENY_CLIP_EMPTY);
        assert_eq!(
            QrexecError::ClipboardTooLarge.deny_reason(),
            DENY_CLIP_TOO_LARGE
        );
    }

    #[test]
    fn ctrl_shift_x_hotkey_wipe_state_transitions() {
        use crate::input::{Hotkeys, KeyAction, KeyEvent};
        let mut hk = Hotkeys::new();
        // Press LCtrl (29), LShift (42), X (45) -> KeyAction::ClipWipe.
        assert!(matches!(
            hk.on_key(KeyEvent {
                code: 29,
                down: true
            }),
            KeyAction::Forward(_)
        ));
        assert!(matches!(
            hk.on_key(KeyEvent {
                code: 42,
                down: true
            }),
            KeyAction::Forward(_)
        ));
        assert_eq!(
            hk.on_key(KeyEvent {
                code: 45,
                down: true
            }),
            KeyAction::ClipWipe
        );
        // Release X -> Swallowed (never leaked to guest).
        assert_eq!(
            hk.on_key(KeyEvent {
                code: 45,
                down: false
            }),
            KeyAction::Swallow
        );
    }
}
