//! Pure `#![no_std]` zero-alloc Custom VM Template specification, INI/key=value parser, and
//! fixed-capacity template registry for Batch 52 (`dom0> vm-conf` & `dom0> vm-launch`).
//!
//! Shared between host unit tests (`cargo test -p virtio-modern`) and `crates/dom0-rt` (via
//! `#[path = "../../virtio-modern/src/vm_conf.rs"]`). Must stay strictly allocation-free.

use core::fmt;

/// Maximum length in bytes of a custom VM template name (matches `hv_abi::DomCreate::name`).
pub const VM_NAME_MAX: usize = 16;
/// Maximum length in bytes of optional extra guest kernel cmdline arguments.
pub const VM_CMDLINE_MAX: usize = 128;
/// Minimum allowed guest RAM in MiB.
pub const VM_RAM_MIN_MIB: u16 = 32;
/// Maximum allowed guest RAM in MiB.
pub const VM_RAM_MAX_MIB: u16 = 1536;
/// Minimum allowed guest vCPU count.
pub const VM_VCPUS_MIN: u8 = 1;
/// Maximum allowed guest vCPU count.
pub const VM_VCPUS_MAX: u8 = 2;
/// Maximum number of stored custom VM templates in `dom0`.
pub const VM_MAX_TEMPLATES: usize = 8;
/// Staging buffer size in bytes for `vm-conf begin|line|commit`.
pub const VM_STAGE_MAX: usize = 512;
/// Minimum free-frame reserve (16 MiB = 4096 4 KiB pages) kept for NPT tables, VMCBs, and devices.
pub const VM_RAM_RESERVE_PAGES: u64 = 4096;

/// Rootfs image profile backing a custom VM template.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VmRootfs {
    /// Read-only `gui0` (`xfce-rootfs.ext4` / `gui-rootfs.ext4`) + Alpine base + audio.
    Gui,
    /// Read-only `deb0` (`trixie-rootfs.ext4`) Debian 13 glibc template.
    Deb,
    /// Lightweight framebuffer terminal (`hvos-fbterm` on `term-rootfs` / Alpine).
    Fbterm,
    /// Disposable `fbDOOM` profile (`gui0` + audio).
    Doom,
}

impl VmRootfs {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gui => "gui",
            Self::Deb => "deb",
            Self::Fbterm => "fbterm",
            Self::Doom => "doom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("gui") {
            Some(Self::Gui)
        } else if s.eq_ignore_ascii_case("deb") {
            Some(Self::Deb)
        } else if s.eq_ignore_ascii_case("fbterm") {
            Some(Self::Fbterm)
        } else if s.eq_ignore_ascii_case("doom") {
            Some(Self::Doom)
        } else {
            None
        }
    }
}

/// Persistence policy for a custom VM template.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VmPersist {
    /// Ephemeral domain: never binds a `PersistDisk` slot and never flushes to NVMe/persist0.
    Disposable,
    /// Persistent domain: binds a `PersistDisk` slot and flushes dirty sectors on teardown.
    Persistent,
}

impl VmPersist {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disposable => "disposable",
            Self::Persistent => "persistent",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("disposable") {
            Some(Self::Disposable)
        } else if s.eq_ignore_ascii_case("persistent") {
            Some(Self::Persistent)
        } else {
            None
        }
    }
}

/// Validated custom VM template specification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VmTemplate {
    name: [u8; VM_NAME_MAX],
    name_len: u8,
    pub ram_mib: u16,
    pub vcpus: u8,
    pub net: bool,
    pub persist: VmPersist,
    pub rootfs: VmRootfs,
    cmdline: [u8; VM_CMDLINE_MAX],
    cmdline_len: u8,
}

impl VmTemplate {
    /// Template name as UTF-8 `&str` (guaranteed ASCII alphanumeric/`-`/`_`, `1..=16` bytes).
    pub fn name(&self) -> &str {
        // SAFETY: parser validates all bytes in `name[..name_len]` are printable ASCII.
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }

    /// Template name bytes.
    pub fn name_bytes(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }

    /// Optional sanitized extra guest kernel cmdline arguments (empty if omitted).
    pub fn cmdline(&self) -> &str {
        core::str::from_utf8(&self.cmdline[..self.cmdline_len as usize]).unwrap_or("")
    }

    /// Guest RAM in 4 KiB pages.
    pub const fn ram_pages(&self) -> u64 {
        (self.ram_mib as u64) * 256
    }

    /// Format a single-line human-readable summary of this template.
    pub fn fmt_summary(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        write!(
            out,
            "name={} rootfs={} ram_mib={} vcpus={} net={} persist={}",
            self.name(),
            self.rootfs.as_str(),
            self.ram_mib,
            self.vcpus,
            if self.net { "on" } else { "off" },
            self.persist.as_str(),
        )?;
        if self.cmdline_len > 0 {
            write!(out, " cmdline=\"{}\"", self.cmdline())?;
        }
        Ok(())
    }
}

/// Parse and validation errors returned by [`parse_vm_conf`] and runtime pre-flight helpers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VmConfError {
    Empty,
    MalformedLine,
    UnknownKey,
    DuplicateKey,
    MissingName,
    MissingRam,
    MissingRootfs,
    InvalidName,
    ReservedName,
    InvalidRam,
    InvalidVcpus,
    InvalidNet,
    InvalidPersist,
    InvalidRootfs,
    InvalidCmdline,
    CmdlineTooLong,
    InsufficientRam,
    VcpusExceedHost,
}

impl VmConfError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty vm-conf",
            Self::MalformedLine => "malformed line (expected key=value)",
            Self::UnknownKey => "unknown key",
            Self::DuplicateKey => "duplicate key",
            Self::MissingName => "missing required field: name",
            Self::MissingRam => "missing required field: ram_mib",
            Self::MissingRootfs => "missing required field: rootfs",
            Self::InvalidName => "invalid name (1..=16 ASCII [A-Za-z0-9_-])",
            Self::ReservedName => "reserved domain name (dom0/sys-*)",
            Self::InvalidRam => "invalid ram_mib (must be 32..=1536)",
            Self::InvalidVcpus => "invalid vcpus (must be 1..=2)",
            Self::InvalidNet => "invalid net (expected on|off)",
            Self::InvalidPersist => "invalid persist (expected disposable|persistent)",
            Self::InvalidRootfs => "invalid rootfs (expected gui|deb|fbterm|doom)",
            Self::InvalidCmdline => "invalid or forbidden cmdline token",
            Self::CmdlineTooLong => "cmdline exceeds 128 bytes",
            Self::InsufficientRam => "insufficient free host frames for requested ram_mib",
            Self::VcpusExceedHost => "requested vcpus exceed host guest core partition",
        }
    }
}

/// Reserved control-plane and service-domain names that custom templates may not impersonate
/// (matches `hv_abi::affinity::classify_role`).
fn is_reserved_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("dom0")
        || name.eq_ignore_ascii_case("sys-net")
        || name.eq_ignore_ascii_case("sys-firewall")
        || name.eq_ignore_ascii_case("sys-vpn")
        || name.eq_ignore_ascii_case("sys-usb")
}

/// Validate a template name (`1..=16` bytes of ASCII `[A-Za-z0-9_-]`, non-reserved).
fn validate_name(raw: &str) -> Result<([u8; VM_NAME_MAX], u8), VmConfError> {
    let b = raw.as_bytes();
    if b.is_empty() || b.len() > VM_NAME_MAX {
        return Err(VmConfError::InvalidName);
    }
    for &c in b {
        if !(c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return Err(VmConfError::InvalidName);
        }
    }
    if is_reserved_name(raw) {
        return Err(VmConfError::ReservedName);
    }
    let mut out = [0u8; VM_NAME_MAX];
    out[..b.len()].copy_from_slice(b);
    Ok((out, b.len() as u8))
}

/// Kernel cmdline prefixes that a custom template's extra `cmdline` may not override, so extra
/// args cannot hijack guest init, root block device, template selection, or live-net identity.
const FORBIDDEN_CMDLINE_PREFIXES: &[&str] = &[
    "init=",
    "rdinit=",
    "root=",
    "hvos_blk_root=",
    "hvos_gui=",
    "hvos_tpl=",
    "hvos_cow=",
    "hvos_live_net=",
    "hvos_net_ip=",
    "hvos_rtc=",
    "hvos_epoch=",
];

/// Sanitize and copy optional extra guest kernel arguments into a fixed buffer.
fn validate_cmdline(raw: &str) -> Result<([u8; VM_CMDLINE_MAX], u8), VmConfError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(([0u8; VM_CMDLINE_MAX], 0));
    }
    if trimmed.len() > VM_CMDLINE_MAX {
        return Err(VmConfError::CmdlineTooLong);
    }
    for &c in trimmed.as_bytes() {
        if !(0x20..=0x7E).contains(&c) || c == b'"' || c == b'\'' || c == b';' || c == b'`' {
            return Err(VmConfError::InvalidCmdline);
        }
    }
    // Collapse whitespace and check every token against forbidden override prefixes.
    let mut out = [0u8; VM_CMDLINE_MAX];
    let mut pos = 0usize;
    for tok in trimmed.split_ascii_whitespace() {
        for &prefix in FORBIDDEN_CMDLINE_PREFIXES {
            if tok.len() >= prefix.len()
                && tok.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
            {
                return Err(VmConfError::InvalidCmdline);
            }
        }
        if pos > 0 {
            if pos >= VM_CMDLINE_MAX {
                return Err(VmConfError::CmdlineTooLong);
            }
            out[pos] = b' ';
            pos += 1;
        }
        let tb = tok.as_bytes();
        if pos + tb.len() > VM_CMDLINE_MAX {
            return Err(VmConfError::CmdlineTooLong);
        }
        out[pos..pos + tb.len()].copy_from_slice(tb);
        pos += tb.len();
    }
    Ok((out, pos as u8))
}

fn parse_u16_decimal(s: &str) -> Option<u16> {
    if s.is_empty() || s.len() > 5 {
        return None;
    }
    let mut val = 0u32;
    for &c in s.as_bytes() {
        if !c.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(c - b'0');
    }
    u16::try_from(val).ok()
}

/// Parse an INI / `key=value` custom VM template specification into a validated [`VmTemplate`].
///
/// Blank lines and `#`/`;` comments are ignored. An optional `[VM]` or `[Template]` section
/// header is accepted. Required fields: `name`, `ram_mib`, `rootfs`. Defaults: `vcpus=1`,
/// `net=off`, `persist=disposable`, `cmdline=""`.
pub fn parse_vm_conf(text: &str) -> Result<VmTemplate, VmConfError> {
    let mut name: Option<([u8; VM_NAME_MAX], u8)> = None;
    let mut ram_mib: Option<u16> = None;
    let mut vcpus: Option<u8> = None;
    let mut net: Option<bool> = None;
    let mut persist: Option<VmPersist> = None;
    let mut rootfs: Option<VmRootfs> = None;
    let mut cmdline: Option<([u8; VM_CMDLINE_MAX], u8)> = None;
    let mut saw_entry = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let sec = line[1..line.len() - 1].trim();
            if sec.eq_ignore_ascii_case("vm") || sec.eq_ignore_ascii_case("template") {
                continue;
            }
            return Err(VmConfError::MalformedLine);
        }
        let Some((raw_k, raw_v)) = line.split_once('=') else {
            return Err(VmConfError::MalformedLine);
        };
        let key = raw_k.trim();
        let val = raw_v.trim();
        if key.is_empty() {
            return Err(VmConfError::MalformedLine);
        }
        saw_entry = true;

        if key.eq_ignore_ascii_case("name") {
            if name.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            name = Some(validate_name(val)?);
        } else if key.eq_ignore_ascii_case("ram_mib") {
            if ram_mib.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            let r = parse_u16_decimal(val).ok_or(VmConfError::InvalidRam)?;
            if !(VM_RAM_MIN_MIB..=VM_RAM_MAX_MIB).contains(&r) {
                return Err(VmConfError::InvalidRam);
            }
            ram_mib = Some(r);
        } else if key.eq_ignore_ascii_case("vcpus") {
            if vcpus.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            let v = parse_u16_decimal(val)
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(VmConfError::InvalidVcpus)?;
            if !(VM_VCPUS_MIN..=VM_VCPUS_MAX).contains(&v) {
                return Err(VmConfError::InvalidVcpus);
            }
            vcpus = Some(v);
        } else if key.eq_ignore_ascii_case("net") {
            if net.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            let n = if val.eq_ignore_ascii_case("on") {
                true
            } else if val.eq_ignore_ascii_case("off") {
                false
            } else {
                return Err(VmConfError::InvalidNet);
            };
            net = Some(n);
        } else if key.eq_ignore_ascii_case("persist") {
            if persist.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            persist = Some(VmPersist::parse(val).ok_or(VmConfError::InvalidPersist)?);
        } else if key.eq_ignore_ascii_case("rootfs") {
            if rootfs.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            rootfs = Some(VmRootfs::parse(val).ok_or(VmConfError::InvalidRootfs)?);
        } else if key.eq_ignore_ascii_case("cmdline") {
            if cmdline.is_some() {
                return Err(VmConfError::DuplicateKey);
            }
            cmdline = Some(validate_cmdline(val)?);
        } else {
            return Err(VmConfError::UnknownKey);
        }
    }

    if !saw_entry {
        return Err(VmConfError::Empty);
    }
    let (name_buf, name_len) = name.ok_or(VmConfError::MissingName)?;
    let ram_mib = ram_mib.ok_or(VmConfError::MissingRam)?;
    let rootfs = rootfs.ok_or(VmConfError::MissingRootfs)?;
    let (cmd_buf, cmd_len) = cmdline.unwrap_or(([0u8; VM_CMDLINE_MAX], 0));

    Ok(VmTemplate {
        name: name_buf,
        name_len,
        ram_mib,
        vcpus: vcpus.unwrap_or(1),
        net: net.unwrap_or(false),
        persist: persist.unwrap_or(VmPersist::Disposable),
        rootfs,
        cmdline: cmd_buf,
        cmdline_len: cmd_len,
    })
}

/// Maximum guest vCPUs available in the asymmetric core partition for `host_cpus` online CPUs
/// (Card 47.2: 1..=3 CPUs expose 1 guest core; 4+ CPUs expose `host_cpus - 2`, capped at
/// [`VM_VCPUS_MAX`]).
pub const fn max_guest_vcpus(host_cpus: u32) -> u8 {
    let guest_cores = if host_cpus >= 4 { host_cpus - 2 } else { 1 };
    if guest_cores >= VM_VCPUS_MAX as u32 {
        VM_VCPUS_MAX
    } else {
        guest_cores as u8
    }
}

/// Validate a template's requested `vcpus` against the online host guest core partition.
pub const fn validate_vcpus_for_host(requested: u8, host_cpus: u32) -> Result<u8, VmConfError> {
    if requested < VM_VCPUS_MIN || requested > VM_VCPUS_MAX {
        return Err(VmConfError::InvalidVcpus);
    }
    let max_v = max_guest_vcpus(host_cpus);
    if requested > max_v {
        return Err(VmConfError::VcpusExceedHost);
    }
    Ok(requested)
}

/// Check that the host pool has enough free 4 KiB frames for `ram_mib` + `disk_pages` +
/// [`VM_RAM_RESERVE_PAGES`]. Returns the total required pages on success.
pub const fn validate_ram_budget(
    ram_mib: u16,
    disk_pages: u64,
    free_pages: u64,
) -> Result<u64, VmConfError> {
    if ram_mib < VM_RAM_MIN_MIB || ram_mib > VM_RAM_MAX_MIB {
        return Err(VmConfError::InvalidRam);
    }
    let need = (ram_mib as u64) * 256 + disk_pages + VM_RAM_RESERVE_PAGES;
    if free_pages < need {
        return Err(VmConfError::InsufficientRam);
    }
    Ok(need)
}

/// Errors returned by [`VmTemplateTable`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VmTableError {
    DuplicateName,
    TableFull,
}

impl VmTableError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DuplicateName => "vm-conf: duplicate template name",
            Self::TableFull => "vm-conf: template table full (max 8)",
        }
    }
}

/// Fixed-capacity registry of committed custom VM templates stored in `dom0`.
#[derive(Clone, Copy, Debug)]
pub struct VmTemplateTable {
    slots: [Option<VmTemplate>; VM_MAX_TEMPLATES],
}

impl Default for VmTemplateTable {
    fn default() -> Self {
        Self::new()
    }
}

impl VmTemplateTable {
    pub const fn new() -> Self {
        Self {
            slots: [None; VM_MAX_TEMPLATES],
        }
    }

    pub fn insert(&mut self, tpl: VmTemplate) -> Result<(), VmTableError> {
        let mut free_idx: Option<usize> = None;
        for (i, slot) in self.slots.iter().enumerate() {
            match slot {
                Some(existing) if existing.name() == tpl.name() => {
                    return Err(VmTableError::DuplicateName);
                }
                None if free_idx.is_none() => free_idx = Some(i),
                _ => {}
            }
        }
        let idx = free_idx.ok_or(VmTableError::TableFull)?;
        self.slots[idx] = Some(tpl);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&VmTemplate> {
        self.slots.iter().flatten().find(|tpl| tpl.name() == name)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        for slot in self.slots.iter_mut() {
            if slot.as_ref().is_some_and(|t| t.name() == name) {
                *slot = None;
                return true;
            }
        }
        false
    }

    pub fn clear(&mut self) {
        for slot in self.slots.iter_mut() {
            *slot = None;
        }
    }

    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &VmTemplate> {
        self.slots.iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_minimal_fbterm_disposable_defaults() {
        let cfg = parse_vm_conf(
            "\
# disposable terminal box
name = scratch-1
ram_mib = 128
rootfs = fbterm
",
        )
        .unwrap();
        assert_eq!(cfg.name(), "scratch-1");
        assert_eq!(cfg.ram_mib, 128);
        assert_eq!(cfg.ram_pages(), 128 * 256);
        assert_eq!(cfg.vcpus, 1);
        assert!(!cfg.net);
        assert_eq!(cfg.persist, VmPersist::Disposable);
        assert_eq!(cfg.rootfs, VmRootfs::Fbterm);
        assert_eq!(cfg.cmdline(), "");
    }

    #[test]
    fn parse_valid_full_ini_all_fields() {
        let cfg = parse_vm_conf(
            "\
[VM]
name = work_dev_01
ram_mib = 512
vcpus = 2
net = on
persist = persistent
rootfs = deb
cmdline = quiet   hvos_font_scale=2
",
        )
        .unwrap();
        assert_eq!(cfg.name(), "work_dev_01");
        assert_eq!(cfg.ram_mib, 512);
        assert_eq!(cfg.vcpus, 2);
        assert!(cfg.net);
        assert_eq!(cfg.persist, VmPersist::Persistent);
        assert_eq!(cfg.rootfs, VmRootfs::Deb);
        assert_eq!(cfg.cmdline(), "quiet hvos_font_scale=2");
    }

    #[test]
    fn parse_all_rootfs_variants_and_persist_modes() {
        for (rf, exp_rf) in [
            ("gui", VmRootfs::Gui),
            ("GUI", VmRootfs::Gui),
            ("deb", VmRootfs::Deb),
            ("fbterm", VmRootfs::Fbterm),
            ("doom", VmRootfs::Doom),
        ] {
            let mut s = alloc::format!(
                "name=box-{rf}\nram_mib=64\nrootfs={rf}\npersist=disposable\nnet=off\n"
            );
            let c = parse_vm_conf(&s).unwrap();
            assert_eq!(c.rootfs, exp_rf);
            assert_eq!(c.persist, VmPersist::Disposable);

            s = alloc::format!(
                "name=box-{rf}\nram_mib=64\nrootfs={rf}\npersist=persistent\nnet=on\n"
            );
            let c2 = parse_vm_conf(&s).unwrap();
            assert_eq!(c2.persist, VmPersist::Persistent);
            assert!(c2.net);
        }
    }

    #[test]
    fn reject_missing_required_fields() {
        assert_eq!(parse_vm_conf(""), Err(VmConfError::Empty));
        assert_eq!(parse_vm_conf("# comment only\n\n"), Err(VmConfError::Empty));
        assert_eq!(
            parse_vm_conf("ram_mib=128\nrootfs=fbterm\n"),
            Err(VmConfError::MissingName)
        );
        assert_eq!(
            parse_vm_conf("name=a\nrootfs=fbterm\n"),
            Err(VmConfError::MissingRam)
        );
        assert_eq!(
            parse_vm_conf("name=a\nram_mib=128\n"),
            Err(VmConfError::MissingRootfs)
        );
    }

    #[test]
    fn reject_bad_ram_and_vcpu_bounds() {
        for bad in ["0", "31", "1537", "99999", "-64", "abc"] {
            let s = alloc::format!("name=t\nram_mib={bad}\nrootfs=fbterm\n");
            assert_eq!(parse_vm_conf(&s), Err(VmConfError::InvalidRam), "ram={bad}");
        }
        assert!(parse_vm_conf("name=t\nram_mib=32\nrootfs=fbterm\n").is_ok());
        assert!(parse_vm_conf("name=t\nram_mib=1536\nrootfs=fbterm\n").is_ok());

        for bad in ["0", "3", "4", "abc"] {
            let s = alloc::format!("name=t\nram_mib=128\nvcpus={bad}\nrootfs=fbterm\n");
            assert_eq!(
                parse_vm_conf(&s),
                Err(VmConfError::InvalidVcpus),
                "vcpus={bad}"
            );
        }
    }

    #[test]
    fn reject_invalid_rootfs_net_persist_and_unknown_keys() {
        assert_eq!(
            parse_vm_conf("name=t\nram_mib=128\nrootfs=windows\n"),
            Err(VmConfError::InvalidRootfs)
        );
        assert_eq!(
            parse_vm_conf("name=t\nram_mib=128\nrootfs=fbterm\nnet=maybe\n"),
            Err(VmConfError::InvalidNet)
        );
        assert_eq!(
            parse_vm_conf("name=t\nram_mib=128\nrootfs=fbterm\npersist=tmp\n"),
            Err(VmConfError::InvalidPersist)
        );
        assert_eq!(
            parse_vm_conf("name=t\nram_mib=128\nrootfs=fbterm\nfoo=bar\n"),
            Err(VmConfError::UnknownKey)
        );
        assert_eq!(
            parse_vm_conf("name=t\nname=t2\nram_mib=128\nrootfs=fbterm\n"),
            Err(VmConfError::DuplicateKey)
        );
        assert_eq!(
            parse_vm_conf("not_a_kv_line\n"),
            Err(VmConfError::MalformedLine)
        );
    }

    #[test]
    fn reject_invalid_and_reserved_names() {
        for bad in ["", "a b", "bad/name", "toolongname123456", "foo.bar"] {
            let s = alloc::format!("name={bad}\nram_mib=128\nrootfs=fbterm\n");
            assert_eq!(
                parse_vm_conf(&s),
                Err(VmConfError::InvalidName),
                "name={bad}"
            );
        }
        for res in [
            "dom0",
            "DOM0",
            "sys-net",
            "sys-firewall",
            "sys-vpn",
            "sys-usb",
        ] {
            let s = alloc::format!("name={res}\nram_mib=128\nrootfs=fbterm\n");
            assert_eq!(
                parse_vm_conf(&s),
                Err(VmConfError::ReservedName),
                "reserved={res}"
            );
        }
    }

    #[test]
    fn sanitize_and_reject_dangerous_cmdline() {
        for bad in [
            "init=/bin/sh",
            "rdinit=/evil",
            "root=/dev/sda1",
            "hvos_gui=xfce",
            "hvos_live_net=1",
            "hvos_net_ip=2",
            "quiet;reboot",
            "foo=\"bar\"",
        ] {
            let s = alloc::format!("name=t\nram_mib=128\nrootfs=fbterm\ncmdline={bad}\n");
            assert_eq!(
                parse_vm_conf(&s),
                Err(VmConfError::InvalidCmdline),
                "cmdline={bad}"
            );
        }
        let long = "a".repeat(VM_CMDLINE_MAX + 1);
        let s = alloc::format!("name=t\nram_mib=128\nrootfs=fbterm\ncmdline={long}\n");
        assert_eq!(parse_vm_conf(&s), Err(VmConfError::CmdlineTooLong));
    }

    #[test]
    fn template_table_rejects_duplicates_and_overflow() {
        let mut tbl = VmTemplateTable::new();
        for i in 0..VM_MAX_TEMPLATES {
            let s = alloc::format!("name=vm{i}\nram_mib=64\nrootfs=fbterm\n");
            let t = parse_vm_conf(&s).unwrap();
            assert_eq!(tbl.insert(t), Ok(()));
        }
        let dup = parse_vm_conf("name=vm0\nram_mib=128\nrootfs=fbterm\n").unwrap();
        assert_eq!(tbl.insert(dup), Err(VmTableError::DuplicateName));
        let extra = parse_vm_conf("name=vm99\nram_mib=64\nrootfs=fbterm\n").unwrap();
        assert_eq!(tbl.insert(extra), Err(VmTableError::TableFull));
        assert!(tbl.remove("vm3"));
        assert_eq!(tbl.insert(extra), Ok(()));
        assert_eq!(tbl.get("vm99").unwrap().name(), "vm99");
        assert_eq!(tbl.len(), VM_MAX_TEMPLATES);
    }

    #[test]
    fn ram_budget_and_host_vcpu_validation() {
        assert!(validate_ram_budget(128, 4096, 128 * 256 + 4096 + VM_RAM_RESERVE_PAGES).is_ok());
        assert_eq!(
            validate_ram_budget(128, 4096, 128 * 256),
            Err(VmConfError::InsufficientRam)
        );
        assert_eq!(max_guest_vcpus(1), 1);
        assert_eq!(max_guest_vcpus(2), 1);
        assert_eq!(max_guest_vcpus(3), 1);
        assert_eq!(max_guest_vcpus(4), 2);
        assert_eq!(validate_vcpus_for_host(2, 4), Ok(2));
        assert_eq!(
            validate_vcpus_for_host(2, 2),
            Err(VmConfError::VcpusExceedHost)
        );
    }
}
