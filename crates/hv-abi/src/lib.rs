#![no_std]

/// Pure ACPI FADT + DSDT AML `\_S5_` soft-off parser.
pub mod acpi_s5;
/// Pure static asymmetric core-pinning policy (card 47.2).
pub mod affinity;
/// Pure bare-metal boot-cmdline flag parsing and NVMe safety policy (Batch 51).
pub mod boot_policy;
/// Pure CMOS RTC register decoding shared with `dom0-rt` (card 45.0).
pub mod rtc;
/// Pure AMD Zen 4 side-channel mitigation decoding and SMT sibling checks (Batch 48B).
pub mod spec;

pub const ABI_VERSION: u32 = 1;
pub const HV_VERSION: u32 = 1;

pub const fn version_word(abi: u32, hv: u32) -> u64 {
    ((abi as u64) << 16) | hv as u64
}

pub const fn split_version(w: u64) -> (u32, u32) {
    ((w >> 16) as u32, (w & 0xffff) as u32)
}

#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hc {
    Version = 0,
    ConsoleWrite = 1,
    ConsoleRead = 2,
    SchedYield = 3,
    SysInfo = 4,
    DomCreate = 16,
    DomBuild = 17,
    DomUnpause = 18,
    DomPause = 19,
    DomDestroy = 20,
    DomList = 21,
    GrantOffer = 22,
    GrantMap = 23,
    GrantUnmap = 24,
    GrantRevoke = 25,
    EventBind = 27,
    EventSend = 28,
    VirqInject = 29,
    DomLoadLinux = 30,
    Shutdown = 31,
    DomConsoleInput = 32,
    DomSetViewport = 33,
    DomSetFocus = 34,
    DomSendInput = 35,
    DomNetIo = 36,
    HostNetIo = 37,
    HostBlkIo = 38,
    DomSetDisk = 39,
    DomGpuMode = 40,
    SmpInfo = 41,
    DomSmpRun = 42,
    DomSetCaps = 43,
    DomClipboard = 44,
    DomFileXfer = 45,
    DomSetVcpus = 46,
    DomClipboardOp = 47,
    DomFileDiodeOp = 48,
    DomSnapshotOp = 49,
    DomPkgOp = 50,
    DomTemplateOp = 51,
    DomUsbOp = 52,
    /// dom0-only: expose a modern `virtio-net` (`00:06.0`, BAR4) on the target domain (card 45.0).
    NetAttach = 53,
}

impl Hc {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::Version,
            1 => Self::ConsoleWrite,
            2 => Self::ConsoleRead,
            3 => Self::SchedYield,
            4 => Self::SysInfo,
            16 => Self::DomCreate,
            17 => Self::DomBuild,
            18 => Self::DomUnpause,
            19 => Self::DomPause,
            20 => Self::DomDestroy,
            21 => Self::DomList,
            22 => Self::GrantOffer,
            23 => Self::GrantMap,
            24 => Self::GrantUnmap,
            25 => Self::GrantRevoke,
            27 => Self::EventBind,
            28 => Self::EventSend,
            29 => Self::VirqInject,
            30 => Self::DomLoadLinux,
            31 => Self::Shutdown,
            32 => Self::DomConsoleInput,
            33 => Self::DomSetViewport,
            34 => Self::DomSetFocus,
            35 => Self::DomSendInput,
            36 => Self::DomNetIo,
            37 => Self::HostNetIo,
            38 => Self::HostBlkIo,
            39 => Self::DomSetDisk,
            40 => Self::DomGpuMode,
            41 => Self::SmpInfo,
            42 => Self::DomSmpRun,
            43 => Self::DomSetCaps,
            44 => Self::DomClipboard,
            45 => Self::DomFileXfer,
            46 => Self::DomSetVcpus,
            47 => Self::DomClipboardOp,
            48 => Self::DomFileDiodeOp,
            49 => Self::DomSnapshotOp,
            50 => Self::DomPkgOp,
            51 => Self::DomTemplateOp,
            52 => Self::DomUsbOp,
            53 => Self::NetAttach,
            _ => return None,
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Version => "Version",
            Self::ConsoleWrite => "ConsoleWrite",
            Self::ConsoleRead => "ConsoleRead",
            Self::SchedYield => "SchedYield",
            Self::SysInfo => "SysInfo",
            Self::DomCreate => "DomCreate",
            Self::DomBuild => "DomBuild",
            Self::DomUnpause => "DomUnpause",
            Self::DomPause => "DomPause",
            Self::DomDestroy => "DomDestroy",
            Self::DomList => "DomList",
            Self::GrantOffer => "GrantOffer",
            Self::GrantMap => "GrantMap",
            Self::GrantUnmap => "GrantUnmap",
            Self::GrantRevoke => "GrantRevoke",
            Self::EventBind => "EventBind",
            Self::EventSend => "EventSend",
            Self::VirqInject => "VirqInject",
            Self::DomLoadLinux => "DomLoadLinux",
            Self::Shutdown => "Shutdown",
            Self::DomConsoleInput => "DomConsoleInput",
            Self::DomSetViewport => "DomSetViewport",
            Self::DomSetFocus => "DomSetFocus",
            Self::DomSendInput => "DomSendInput",
            Self::DomNetIo => "DomNetIo",
            Self::HostNetIo => "HostNetIo",
            Self::HostBlkIo => "HostBlkIo",
            Self::DomSetDisk => "DomSetDisk",
            Self::DomGpuMode => "DomGpuMode",
            Self::SmpInfo => "SmpInfo",
            Self::DomSmpRun => "DomSmpRun",
            Self::DomSetCaps => "DomSetCaps",
            Self::DomClipboard => "DomClipboard",
            Self::DomFileXfer => "DomFileXfer",
            Self::DomSetVcpus => "DomSetVcpus",
            Self::DomClipboardOp => "DomClipboardOp",
            Self::DomFileDiodeOp => "DomFileDiodeOp",
            Self::DomSnapshotOp => "DomSnapshotOp",
            Self::DomPkgOp => "DomPkgOp",
            Self::DomTemplateOp => "DomTemplateOp",
            Self::DomUsbOp => "DomUsbOp",
            Self::NetAttach => "NetAttach",
        }
    }

    pub fn name_from_u64(v: u64) -> &'static str {
        Self::from_u64(v).map(Self::name).unwrap_or("unknown")
    }
}

#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardOp {
    /// Stage payload into domain-private staging slot (max 64 KiB, zero-padded on clear).
    ClipboardCopy = 0,
    /// dom0-only: promotes a source domain's staged buffer into the global clipboard slot
    /// with src_dom_id and src_zone metadata.
    ClipboardLatch = 1,
    /// Copies the global clipboard into the target domain's receive buffer only if dom0
    /// granted a single-use paste token for (src_zone -> dst_zone), and clears the
    /// global buffer immediately on consumption.
    ClipboardPaste = 2,
    /// dom0-only: zeroes both the global clipboard slot and per-domain staging buffers.
    ClipboardWipe = 3,
    /// Returns byte length, src_dom_id, src_zone, latch count, paste count, and denied-attempt count.
    ClipboardStats = 4,
}

impl ClipboardOp {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::ClipboardCopy,
            1 => Self::ClipboardLatch,
            2 => Self::ClipboardPaste,
            3 => Self::ClipboardWipe,
            4 => Self::ClipboardStats,
            _ => return None,
        })
    }
}

/// Sub-operations for `Hc::DomFileDiodeOp` (card 37.2).
///
/// The diode is a `qvm-copy`-style one-way file transfer staged in the hypervisor, mediated by
/// `dom0` trust-zone policy. Payload bytes, filename, source/destination domain ids, source
/// trust zone, and a SHA-256 digest are held in a bounded, heap-free staging slot (spinlock
/// protected). A successful receive verifies the digest, copies the payload to the authorized
/// destination domain, emits `TRACE_DIODE`, and immediately zeroes the staging buffer.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDiodeOp {
    /// Stage a payload (bytes + filename + source metadata) into the hypervisor staging slot.
    DiodeStage = 0,
    /// dom0-only: record an explicit authorization token for a directional `(src_zone -> dst_zone)`
    /// transfer (needed for `WORK -> VAULT` backbone moves).
    DiodeAuthorize = 1,
    /// Verify the SHA-256 digest and copy the staged payload to the authorized destination
    /// domain, then single-use wipe the staging buffer.
    DiodeReceive = 2,
    /// dom0-only: unconditionally zero the staging buffer and reset counters.
    DiodeWipe = 3,
    /// Return diode staging statistics (length, src/dst domains/zones, counters, digest).
    DiodeStats = 4,
}

impl FileDiodeOp {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::DiodeStage,
            1 => Self::DiodeAuthorize,
            2 => Self::DiodeReceive,
            3 => Self::DiodeWipe,
            4 => Self::DiodeStats,
            _ => return None,
        })
    }
}

/// Maximum file-diode payload size in bytes (256 KiB).
pub const DIODE_STAGING_MAX: usize = 262_144;
/// Maximum sanitized filename length (bytes), excluding the NUL terminator.
pub const DIODE_FILENAME_MAX: usize = 127;
/// `SHA-256` digest length in bytes.
pub const DIODE_SHA256_LEN: usize = 32;

/// `Hc::DomFileDiodeOp` `FileDiodeOp` opcode aliases.
pub const DIODE_STAGE: u64 = FileDiodeOp::DiodeStage as u64;
pub const DIODE_AUTHORIZE: u64 = FileDiodeOp::DiodeAuthorize as u64;
pub const DIODE_RECEIVE: u64 = FileDiodeOp::DiodeReceive as u64;
pub const DIODE_WIPE: u64 = FileDiodeOp::DiodeWipe as u64;
pub const DIODE_STATS: u64 = FileDiodeOp::DiodeStats as u64;

/// `DiodeAuthorize` target-zone override: allow the otherwise-forbidden
/// `DISPOSABLE -> VAULT` transfer (`--force-override`).
pub const DIODE_ALLOW_DISPOSABLE_TO_VAULT: u64 = 1 << 0;

/// File-diode staging statistics returned by `DIODE_STATS` (64 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiodeStats {
    /// Valid payload byte length in the staging buffer (0 = empty).
    pub byte_len: u32,
    /// Source domain id (0 when empty).
    pub src_dom_id: u32,
    /// Destination domain id (0 when not yet authorized for a destination).
    pub dst_dom_id: u32,
    /// Source trust zone (`TrustZone`).
    pub src_zone: u8,
    /// Destination trust zone (`TrustZone`).
    pub dst_zone: u8,
    /// Number of successful stages.
    pub stage_count: u32,
    /// Number of successful receives.
    pub receive_count: u32,
    /// Number of denied receive attempts (policy or digest mismatch).
    pub deny_count: u32,
    /// SHA-256 digest of the currently-staged payload (zeroed when empty).
    pub sha256: [u8; DIODE_SHA256_LEN],
}

/// Request struct for `Hc::DomFileDiodeOp` `DIODE_STAGE` (read from `dom0` RAM at `rdx`). Packs the
/// `dom0`-supplied transfer metadata (filename, trust zones, destination domain, payload GPA/len,
/// and the `--force-override` flag) into a single bounded structure.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiodeStageReq {
    /// Source domain id.
    pub src_dom_id: u32,
    /// Source trust zone (`TrustZone`).
    pub src_zone: u8,
    /// Destination domain id.
    pub dst_dom_id: u32,
    /// Destination trust zone (`TrustZone`).
    pub dst_zone: u8,
    /// `DIODE_ALLOW_DISPOSABLE_TO_VAULT` override (`--force-override`).
    pub flags: u64,
    /// `dom0` GPA of the payload bytes.
    pub payload_gpa: u64,
    /// Payload byte length (<= `DIODE_STAGING_MAX`).
    pub payload_len: u64,
    /// Sanitized filename (NUL-terminated).
    pub filename: [u8; DIODE_FILENAME_MAX],
}

/// Sub-operations for `Hc::DomSnapshotOp` (card 38.0).
///
/// VM checkpoint/restore and dirty-page migration: a privileged `dom0` drives the state machine.
/// `SnapQuiesce`/`SnapResume` pause and unpause domain vCPUs at a clean VMEXIT boundary;
/// `SnapCapture`/`SnapRestore` serialize and restore full vCPU + device state; `SnapDirtyArm` /
/// `SnapDirtySync` enable NPT/EPT write tracking and harvest the dirty guest-physical bitmap.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotOp {
    /// Pause the target domain's vCPUs at a clean VMEXIT boundary.
    SnapQuiesce = 0,
    /// Unpause the target domain's vCPUs.
    SnapResume = 1,
    /// Serialize vCPU architectural/control state + LAPIC/PIC/PIT + guest physical page list +
    /// SHA-256 digest into a caller-supplied staging buffer.
    SnapCapture = 2,
    /// Validate magic/version/SHA-256, allocate physical frames, map NPT/EPT pages, and hydrate
    /// vCPU + device state from the staging buffer.
    SnapRestore = 3,
    /// Enable NPT/EPT write-tracking / dirty-bitmap scan for incremental migration.
    SnapDirtyArm = 4,
    /// Harvest the dirty GPA bitmap and reset write-protect bits.
    SnapDirtySync = 5,
}

impl SnapshotOp {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::SnapQuiesce,
            1 => Self::SnapResume,
            2 => Self::SnapCapture,
            3 => Self::SnapRestore,
            4 => Self::SnapDirtyArm,
            5 => Self::SnapDirtySync,
            _ => return None,
        })
    }
}

/// `Hc::DomSnapshotOp` `SnapshotOp` opcode aliases.
pub const SNAP_QUIESCE: u64 = SnapshotOp::SnapQuiesce as u64;
pub const SNAP_RESUME: u64 = SnapshotOp::SnapResume as u64;
pub const SNAP_CAPTURE: u64 = SnapshotOp::SnapCapture as u64;
pub const SNAP_RESTORE: u64 = SnapshotOp::SnapRestore as u64;
pub const SNAP_DIRTY_ARM: u64 = SnapshotOp::SnapDirtyArm as u64;
pub const SNAP_DIRTY_SYNC: u64 = SnapshotOp::SnapDirtySync as u64;

/// VM snapshot header magic: `b"HVSNAP01"`.
pub const SNAPSHOT_MAGIC: [u8; 8] = *b"HVSNAP01";
/// Snapshot format version (card 38.0).
pub const SNAPSHOT_VERSION: u32 = 1;

/// On-disk (caller-staged) snapshot header (`#[repr(C)]`, card 38.0). Immediately precedes the
/// serialized vCPU state blob (`vcpu_state_offset`) and the guest physical memory image
/// (`mem_offset`). The 32-byte `sha256` covers everything after this header.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotHeader {
    /// Magic `b"HVSNAP01"`.
    pub magic: [u8; 8],
    /// Snapshot format version (`SNAPSHOT_VERSION`).
    pub version: u32,
    /// Domain id this snapshot belongs to.
    pub dom_id: u32,
    /// Trust zone the domain belongs to (`TrustZone`).
    pub trust_zone: u8,
    /// Padding to keep the following fields 8-byte aligned.
    pub _pad: [u8; 7],
    /// Number of vCPUs serialized.
    pub vcpu_count: u32,
    /// Guest physical memory page count.
    pub mem_pages: u64,
    /// Byte offset of the vCPU state blob from the start of the header.
    pub vcpu_state_offset: u64,
    /// Byte offset of the guest physical memory image from the start of the header.
    pub mem_offset: u64,
    /// SHA-256 digest of the serialized vCPU + memory payload (everything after this header).
    pub sha256: [u8; 32],
}

impl SnapshotHeader {
    /// Validate magic and version. Returns `None` when either does not match.
    pub fn is_valid(&self) -> bool {
        self.magic == SNAPSHOT_MAGIC && self.version == SNAPSHOT_VERSION
    }
}

impl Default for SnapshotHeader {
    fn default() -> Self {
        Self {
            magic: SNAPSHOT_MAGIC,
            version: SNAPSHOT_VERSION,
            dom_id: 0,
            trust_zone: TrustZone::Work as u8,
            _pad: [0u8; 7],
            vcpu_count: 0,
            mem_pages: 0,
            vcpu_state_offset: 0,
            mem_offset: 0,
            sha256: [0u8; 32],
        }
    }
}

/// Serialized per-vCPU architectural state (`#[repr(C)]`, card 38.0). Captures the guest general
/// purpose registers, control registers relevant to SVM, segment selectors/bases/limits/attrs,
/// GDTR/IDTR, LAPIC base/SVR/TPR, and pending-interrupt state so a snapshot can be restored to an
/// exactly-resumable vCPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VcpuSnapshotState {
    /// vCPU id within the domain (`0..vcpu_count`).
    pub vcpu_id: u32,
    /// vCPU lifecycle state (`VCPU_STATE_*`).
    pub state: u32,
    /// General purpose registers.
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    /// Instruction pointer.
    pub rip: u64,
    /// Stack pointer.
    pub rsp: u64,
    /// RFLAGS.
    pub rflags: u64,
    /// Control registers.
    pub cr0: u64,
    pub cr2: u64,
    pub cr3: u64,
    pub cr4: u64,
    /// Extended feature enable register.
    pub efer: u64,
    /// Code segment selector.
    pub cs_sel: u16,
    /// Data segment selector (DS).
    pub ds_sel: u16,
    /// Extended segment selector (ES).
    pub es_sel: u16,
    /// Stack segment selector (SS).
    pub ss_sel: u16,
    /// Stack segment selector (FS).
    pub fs_sel: u16,
    /// Stack segment selector (GS).
    pub gs_sel: u16,
    /// Padding to keep 8-byte alignment of the following `u64`.
    pub _pad: [u8; 4],
    /// GS base (mirrors `IA32_GS_BASE`).
    pub gs_base: u64,
    /// FS base (mirrors `IA32_FS_BASE`).
    pub fs_base: u64,
    /// Kernel GS base (mirrors `IA32_KERNEL_GS_BASE`).
    pub kernel_gs_base: u64,
    /// GDTR base.
    pub gdtr_base: u64,
    /// IDTR base.
    pub idtr_base: u64,
    /// GDTR limit.
    pub gdtr_limit: u16,
    /// IDTR limit.
    pub idtr_limit: u16,
    /// Padding to keep 8-byte alignment of the following `u64`.
    pub _pad2: [u8; 4],
    /// Task register selector.
    pub tr_sel: u16,
    /// Local descriptor table selector.
    pub ldtr_sel: u16,
    /// Padding to keep 8-byte alignment of the following `u64`.
    pub _pad3: [u8; 4],
    /// LAPIC base address.
    pub lapic_base: u64,
    /// LAPIC spurious-vector register.
    pub lapic_svr: u32,
    /// LAPIC task-priority register.
    pub lapic_tpr: u32,
    /// Interrupt request register (pending interrupts).
    pub irr: u32,
    /// In-service register (interrupts being serviced).
    pub isr: u32,
}

/// `Hc::DomSnapshotOp` structured status returned by `SnapCapture` / `SnapRestore` and consulted
/// by `dom0`. Pending the kernel snapshot module (card 38.1), only `SnapQuiesce` / `SnapResume`
/// (domain pause state) are implemented and the remaining ops return `-ENOSYS`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotStatus {
    /// Result code (`0` = success, otherwise a negative `errno`).
    pub result: i32,
    /// `SnapshotOp` that produced this status.
    pub op: u32,
    /// Domain id the operation targeted.
    pub dom_id: u32,
    /// Padding to keep 8-byte alignment of the following `u64`.
    pub _pad: u32,
    /// Total snapshot size in bytes (vCPU state + memory), when a capture succeeded.
    pub total_bytes: u64,
    /// Number of vCPUs captured.
    pub vcpu_count: u32,
    /// Dirty GPA page count harvested by the last `SnapDirtySync`.
    pub dirty_pages: u32,
    /// Padding to keep the struct 8-byte aligned.
    pub _pad2: [u8; 8],
}

/// Sub-operations for `Hc::DomPkgOp` (card 39.0): the privileged `hvpkg` package registry.
///
/// `dom0` registers an `HVPKG01` manifest on behalf of a domain, verifies a staged payload
/// against a registered manifest, audits the registry, and removes entries. Entries are keyed by
/// `(owner_dom_id, name)` and dropped with the domain on `dom_destroy`.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PkgOp {
    /// Validate an `HVPKG01` manifest + payload digest and insert a registry entry.
    Register = 0,
    /// Look up a registry entry by name and copy its `PkgInfo` to the caller.
    Query = 1,
    /// Re-validate a payload against its registered manifest SHA-256 (`-EINVAL` on tamper).
    Verify = 2,
    /// Report registry counters (`PkgAudit`).
    Audit = 3,
    /// Drop a registry entry by name.
    Remove = 4,
}

impl PkgOp {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::Register,
            1 => Self::Query,
            2 => Self::Verify,
            3 => Self::Audit,
            4 => Self::Remove,
            _ => return None,
        })
    }
}

/// `Hc::DomPkgOp` `PkgOp` opcode aliases.
pub const PKG_REGISTER: u64 = PkgOp::Register as u64;
pub const PKG_QUERY: u64 = PkgOp::Query as u64;
pub const PKG_VERIFY: u64 = PkgOp::Verify as u64;
pub const PKG_AUDIT: u64 = PkgOp::Audit as u64;
pub const PKG_REMOVE: u64 = PkgOp::Remove as u64;

/// `hvpkg` manifest magic `b"HVPKG01\0"` (8 bytes, NUL-padded).
pub const PKG_MAGIC: [u8; 8] = *b"HVPKG01\0";
/// `hvpkg` manifest format version (card 39.0).
pub const PKG_VERSION: u32 = 1;
/// Manifest `name` field capacity (NUL-padded).
pub const PKG_NAME_MAX: usize = 32;
/// Manifest `pkg_version` field capacity (NUL-padded).
pub const PKG_VERSION_MAX: usize = 16;
/// Largest package payload (`Hc::DomPkgOp` `Register`/`Verify`) the registry accepts.
pub const PKG_PAYLOAD_MAX: usize = 262_144;

/// Payload format code for a byte-exact (already-archive/raw) payload (`card 40.0`).
pub const PKG_FMT_RAW: u32 = 0;
/// Payload format code for a `.tar.gz` overlay archive (`card 40.0`).
pub const PKG_FMT_TAR_GZ: u32 = 1;
/// Payload format code for an Alpine `.apk` bundle (`card 40.0`).
pub const PKG_FMT_APK: u32 = 2;
/// Bit mask covering the payload-format code (`PkgHeader.flags` bits `0..=3`, `card 40.0`).
pub const PKG_FMT_MASK: u32 = 0xF;
/// Request that the guest unpack agent run the package's post-install hook (`PkgHeader.flags`
/// bit `4`, `card 40.0`).
pub const PKG_FLAG_RUN_HOOK: u32 = 1 << 4;

/// Trust-zone bit for packages usable by `[WORK]` domains.
pub const PKG_ZONE_WORK: u32 = 1 << 0;
/// Trust-zone bit for packages usable by `[VAULT]` domains.
pub const PKG_ZONE_VAULT: u32 = 1 << 1;
/// Trust-zone bit for packages usable by `[DISP]` (disposable) domains.
pub const PKG_ZONE_DISP: u32 = 1 << 2;
/// Every trust-zone bit (`PKG_ZONE_WORK | PKG_ZONE_VAULT | PKG_ZONE_DISP`).
pub const PKG_ZONE_ALL: u32 = PKG_ZONE_WORK | PKG_ZONE_VAULT | PKG_ZONE_DISP;

/// Bit position in a `PkgHeader.allowed_zones_mask` for a `TrustZone` value (`0..=3`).
///
/// `TrustZone::Dev` (3) has no package bit: a manifest cannot authorize packages for the
/// unprivileged driver domain.
pub const fn pkg_zone_bit(zone: u8) -> u32 {
    match zone {
        0 => PKG_ZONE_WORK,
        1 => PKG_ZONE_VAULT,
        2 => PKG_ZONE_DISP,
        _ => 0,
    }
}

/// `hvpkg` package manifest header (`104 bytes`, `#[repr(C)]`, card 39.0).
///
/// Followed immediately by `payload_len` bytes of payload; `sha256` covers exactly those bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PkgHeader {
    /// Magic `b"HVPKG01\0"`.
    pub magic: [u8; 8],
    /// Manifest format version (`PKG_VERSION`).
    pub version: u32,
    /// Package flags (`PKG_FMT_*` in bits `0..=3`, `PKG_FLAG_RUN_HOOK` in bit `4`).
    pub flags: u32,
    /// Bitmask of trust zones allowed to load the package (`PKG_ZONE_*`).
    pub allowed_zones_mask: u32,
    /// Payload byte length (`<= PKG_PAYLOAD_MAX`).
    pub payload_len: u32,
    /// Package name (NUL-padded).
    pub name: [u8; PKG_NAME_MAX],
    /// Package version string (NUL-padded).
    pub pkg_version: [u8; PKG_VERSION_MAX],
    /// SHA-256 digest of the `payload_len` payload bytes.
    pub sha256: [u8; 32],
}

impl PkgHeader {
    /// Magic and format version both match.
    pub fn is_valid(&self) -> bool {
        self.magic == PKG_MAGIC && self.version == PKG_VERSION
    }

    /// The allowed-zone mask is non-empty and carries no bits outside `PKG_ZONE_ALL`.
    pub fn zones_valid(&self) -> bool {
        self.allowed_zones_mask != 0 && (self.allowed_zones_mask & !PKG_ZONE_ALL) == 0
    }

    /// A domain in `zone` may load this package.
    pub fn zone_allows(&self, zone: u8) -> bool {
        let bit = pkg_zone_bit(zone);
        bit != 0 && (self.allowed_zones_mask & bit) != 0
    }

    /// NUL-padded name with trailing NULs stripped (first `PKG_NAME_MAX` bytes).
    pub fn name_bytes(&self) -> &[u8] {
        let end = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(PKG_NAME_MAX);
        &self.name[..end]
    }

    /// NUL-padded version string with trailing NULs stripped.
    pub fn pkg_version_bytes(&self) -> &[u8] {
        let end = self
            .pkg_version
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(PKG_VERSION_MAX);
        &self.pkg_version[..end]
    }

    /// `payload` is exactly `payload_len` bytes and its SHA-256 equals `sha256`.
    pub fn sha256_matches(&self, payload: &[u8]) -> bool {
        payload.len() == self.payload_len as usize && sha256(payload) == self.sha256
    }

    /// The payload-format code carried in `flags` bits `0..=3` (`PKG_FMT_RAW`, `PKG_FMT_TAR_GZ`
    /// or `PKG_FMT_APK`).
    pub fn pkg_format(&self) -> u32 {
        self.flags & PKG_FMT_MASK
    }

    /// Whether `PKG_FLAG_RUN_HOOK` (run the post-install hook) is set in `flags`.
    pub fn has_run_hook(&self) -> bool {
        self.flags & PKG_FLAG_RUN_HOOK != 0
    }

    /// Full structural validation: magic/version, non-empty valid zone mask, bounded payload
    /// length, non-empty name, and a matching payload digest.
    pub fn validate(&self, payload: &[u8]) -> bool {
        self.is_valid()
            && self.zones_valid()
            && (self.payload_len as usize) <= PKG_PAYLOAD_MAX
            && self.name.iter().any(|&b| b != 0)
            && self.sha256_matches(payload)
    }
}

impl Default for PkgHeader {
    fn default() -> Self {
        Self {
            magic: PKG_MAGIC,
            version: PKG_VERSION,
            flags: 0,
            allowed_zones_mask: PKG_ZONE_ALL,
            payload_len: 0,
            name: [0u8; PKG_NAME_MAX],
            pkg_version: [0u8; PKG_VERSION_MAX],
            sha256: [0u8; 32],
        }
    }
}

/// Registry entry snapshot returned by `Hc::DomPkgOp` `Query` (`96 bytes`, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PkgInfo {
    /// Registered package name (NUL-padded).
    pub name: [u8; PKG_NAME_MAX],
    /// Registered package version (NUL-padded).
    pub pkg_version: [u8; PKG_VERSION_MAX],
    /// Trust-zone mask the manifest allows.
    pub allowed_zones_mask: u32,
    /// Registered payload byte length.
    pub payload_len: u32,
    /// Registered payload digest.
    pub sha256: [u8; 32],
    /// Domain that owns the registry entry.
    pub owner_dom: u32,
    /// Number of successful `Verify` calls since registration.
    pub verify_count: u32,
}

/// Registry counters returned by `Hc::DomPkgOp` `Audit` (`32 bytes`, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PkgAudit {
    /// Entries currently registered.
    pub registered: u32,
    /// Successful `Verify` calls since boot.
    pub verified: u32,
    /// Rejected `Register`/`Verify` calls (bad magic/digest/zone) since boot.
    pub rejected: u32,
    /// `Remove` calls that dropped an entry since boot.
    pub removed: u32,
    /// Total registered payload bytes across live entries.
    pub total_bytes: u64,
    /// Zone-mask denials (`-EPERM`) since boot.
    pub deny_count: u32,
    /// Padding to keep the struct 8-byte aligned.
    pub _pad: u32,
}

/// Sub-operations for `Hc::DomTemplateOp` (card 41.0): TemplateVM & copy-on-write overlay slices.
///
/// `dom0` binds an immutable OS template + writable CoW/`/home` block slices to an AppVM, queries
/// the binding, resets a domain's CoW root delta (without touching `/home`) and unbinds it. The
/// kernel rejects overlapping persistent slices across live domains, so two AppVMs can never share
/// the same writable `persist0` extent.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateOp {
    /// Bind a template lineage + CoW/`/home` slice bounds to a domain (idempotent re-bind).
    Bind = 0,
    /// Read back the domain's `TemplateInfo` (`-ENOENT` when no template is bound).
    Query = 1,
    /// Discard the CoW root delta: bump `cow_generations` and keep `/home` intact.
    ResetCow = 2,
    /// Drop the domain's template binding.
    Unbind = 3,
    /// Active template binding count.
    Stats = 4,
}

impl TemplateOp {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::Bind,
            1 => Self::Query,
            2 => Self::ResetCow,
            3 => Self::Unbind,
            4 => Self::Stats,
            _ => return None,
        })
    }
}

/// `Hc::DomTemplateOp` `TemplateOp` opcode aliases.
pub const TEMPLATE_BIND: u64 = TemplateOp::Bind as u64;
pub const TEMPLATE_QUERY: u64 = TemplateOp::Query as u64;
pub const TEMPLATE_RESET_COW: u64 = TemplateOp::ResetCow as u64;
pub const TEMPLATE_UNBIND: u64 = TemplateOp::Unbind as u64;
pub const TEMPLATE_STATS: u64 = TemplateOp::Stats as u64;

/// Overlay mode of a template binding (`TemplateInfo.mode`, card 41.0).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateMode {
    /// Immutable read-only template rootfs; no writable slice is attached.
    ReadOnlyBase = 0,
    /// Persistent CoW upperdir + `/home` slice (`[WORK]`/`[VAULT]`, `persist0` LBAs).
    CowPersist = 1,
    /// Volatile in-RAM CoW overlay (`[DISP]`); every LBA field must be zero.
    CowVolatile = 2,
}

impl TemplateMode {
    pub fn from_u32(v: u32) -> Option<Self> {
        Some(match v {
            0 => Self::ReadOnlyBase,
            1 => Self::CowPersist,
            2 => Self::CowVolatile,
            _ => return None,
        })
    }
}

/// Template binding snapshot (`80 bytes`, `#[repr(C)]`).
///
/// `Bind` reads one of these from guest memory; `Query` writes one back. `TemplateInfo` carries no
/// trust zone — the caller passes `TrustZone` in `r9` (same convention as `Hc::DomPkgOp`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TemplateInfo {
    /// Stable template lineage id (0 = no template).
    pub template_id: u32,
    /// Overlay mode (`TemplateMode` as `u32`).
    pub mode: u32,
    /// First `persist0` LBA of the CoW upperdir slice (`CowPersist` only).
    pub cow_start_lba: u64,
    /// Length of the CoW upperdir slice in 512-byte sectors (`CowPersist` only).
    pub cow_sectors: u64,
    /// First `persist0` LBA of the `/home` slice (`CowPersist` only).
    pub home_start_lba: u64,
    /// Length of the `/home` slice in 512-byte sectors (`CowPersist` only).
    pub home_sectors: u64,
    /// CoW root-delta generation (`ResetCow` increments it; `/home` is untouched).
    pub cow_generations: u64,
    /// Template name (NUL-padded).
    pub name: [u8; 32],
}

impl TemplateInfo {
    /// Decoded overlay mode; `None` for an unknown value.
    pub fn mode(&self) -> Option<TemplateMode> {
        TemplateMode::from_u32(self.mode)
    }
}

/// Sub-operations for `Hc::DomUsbOp` (card 44.1): `sys-usb` USB passthrough compartment.
///
/// `sys-usb` (an unprivileged domain holding `CAP_USB_DRV`) is the only compartment that
/// enumerates the host xHCI/EHCI controller and parses raw USB descriptors; it records every
/// enumerated device in the hypervisor USB registry. `dom0` brokers `usb-attach`/`usb-detach`
/// against the target domain's trust zone (`[VAULT]`/`[WORK]` allowed, `[DISP]` denied unless
/// explicitly permitted), logging every decision to the kernel security audit ring as
/// `USB_AUDIT_ATTACH`/`USB_AUDIT_DETACH`/`USB_AUDIT_DENY`.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbOp {
    /// Register an enumerated USB device (called by `sys-usb`; DOM0-only hypercall). `rsi` = GPA of
    /// a `UsbDeviceReq`; `r10` = reply GPA where an 8-byte `UsbRegistryAck` is written.
    UsbRegister = 0,
    /// Assign/release a USB device: `rsi` = packed `(bus<<8)|dev` (`UsbDeviceId`), `rdx` = target
    /// dom_id (`0` = return to `sys-usb`), `r10` = target trust zone (`TrustZone` value). Returns
    /// the new `attached_dom` (`0` on detach). `-EPERM` when the zone is not allowed (audited).
    UsbAttach = 1,
    /// Read back one USB registry entry (`rsi` = packed `(bus<<8)|dev`, `rdx` = GPA of `UsbDevice`).
    UsbQuery = 2,
    /// Copy up to `r10` `UsbDevice` entries into `rdx` (in registration order). Returns the count.
    UsbList = 3,
    /// Drop the device's attachment (revoke from any AppVM, return to `sys-usb`). Returns 0.
    UsbDetach = 4,
    /// Active USB registry entry count / attachment count -> `rdx` = GPA of a `UsbStats` struct.
    UsbStats = 5,
    /// Clear the registry (called by `sys-usb-restart` before respawn). Returns 0.
    UsbReset = 6,
}

impl UsbOp {
    pub fn from_u64(v: u64) -> Option<Self> {
        Some(match v {
            0 => Self::UsbRegister,
            1 => Self::UsbAttach,
            2 => Self::UsbQuery,
            3 => Self::UsbList,
            4 => Self::UsbDetach,
            5 => Self::UsbStats,
            6 => Self::UsbReset,
            _ => return None,
        })
    }
}

/// `Hc::DomUsbOp` `UsbOp` opcode aliases.
pub const USB_REGISTER: u64 = UsbOp::UsbRegister as u64;
pub const USB_ATTACH: u64 = UsbOp::UsbAttach as u64;
pub const USB_QUERY: u64 = UsbOp::UsbQuery as u64;
pub const USB_LIST: u64 = UsbOp::UsbList as u64;
pub const USB_DETACH: u64 = UsbOp::UsbDetach as u64;
pub const USB_STATS: u64 = UsbOp::UsbStats as u64;
pub const USB_RESET: u64 = UsbOp::UsbReset as u64;

/// Maximum number of USB devices tracked by the hypervisor registry.
pub const USB_MAX_DEVICES: usize = 16;
/// Largest raw USB descriptor blob accepted per registry entry.
pub const USB_DESC_MAX: usize = 256;
/// Kernel security audit `op_code`: device attached to a domain.
pub const USB_AUDIT_ATTACH: u32 = 0x4401;
/// Kernel security audit `op_code`: device detached / access revoked.
pub const USB_AUDIT_DETACH: u32 = 0x4402;
/// Kernel security audit `op_code`: attachment denied by trust-zone policy.
pub const USB_AUDIT_DENY: u32 = 0x4403;

/// `SecAuditEntry.op_code` for at-rest encryption events (card 44.2).
/// `CRYPT_AUDIT_LOCKED` records a fail-closed access to an encrypted slice while locked.
pub const CRYPT_AUDIT_LOCKED: u32 = 0x4501;
/// `CRYPT_AUDIT_UNLOCK` records a successful `crypt-unlock` (volume key derived).
pub const CRYPT_AUDIT_UNLOCK: u32 = 0x4502;
/// `CRYPT_AUDIT_LOCK` records a successful `crypt-lock` (key zeroized).
pub const CRYPT_AUDIT_LOCK: u32 = 0x4503;
/// `CRYPT_AUDIT_TAMPER` records a Poly1305 tag mismatch on an encrypted slice sector.
pub const CRYPT_AUDIT_TAMPER: u32 = 0x4504;

/// Packed USB device identity `(bus << 8) | dev` (bus/port pair as reported by `sys-usb`).
pub const fn usb_device_id(bus: u8, dev: u8) -> u64 {
    ((bus as u64) << 8) | dev as u64
}

/// Request to register one enumerated USB device (`UsbRegister`, `#[repr(C)]`, 320 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbDeviceReq {
    /// Bus number (`bBusNumber`, 1..=127) and root-port/device address (`bDeviceAddress`, 1..=127).
    pub bus: u8,
    pub dev: u8,
    /// USB device class (base class byte, `bDeviceClass` / first interface class).
    pub class: u8,
    /// Compact kind code (0 = security key, 1 = mass-storage, 2 = HID, 3 = hub, 4 = other).
    pub kind: u8,
    /// USB descriptor `idVendor` / `idProduct`.
    pub vendor_id: u16,
    pub product_id: u16,
    /// `bDeviceClass` from the device descriptor (0 = per-interface).
    pub dev_class: u8,
    /// `_pad` to align the descriptor length.
    pub desc_len: u16,
    /// Raw USB descriptor blob (device + configuration/interface descriptors).
    pub descriptors: [u8; USB_DESC_MAX],
    /// ASCII description (`"FIDO2/U2F security key"`, ...), NUL-padded.
    pub name: [u8; 24],
    /// Length of the description string in `name`.
    pub name_len: u8,
    pub _pad2: [u8; 3],
}

impl Default for UsbDeviceReq {
    fn default() -> Self {
        Self {
            bus: 0,
            dev: 0,
            class: 0,
            kind: 0,
            vendor_id: 0,
            product_id: 0,
            dev_class: 0,
            desc_len: 0,
            descriptors: [0u8; USB_DESC_MAX],
            name: [0u8; 24],
            name_len: 0,
            _pad2: [0u8; 3],
        }
    }
}

/// Registry entry snapshot returned by `UsbQuery`/`UsbList` (`#[repr(C)]`, 320 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbDevice {
    pub bus: u8,
    pub dev: u8,
    pub class: u8,
    pub kind: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    /// Domain the device is currently attached to (`0` = held by `sys-usb`).
    pub attached_dom: u32,
    /// Trust zone of `attached_dom` (0 when unattached).
    pub attached_zone: u8,
    pub desc_len: u16,
    pub name_len: u8,
    pub _pad: [u8; 2],
    pub descriptors: [u8; USB_DESC_MAX],
    pub name: [u8; 24],
}

impl Default for UsbDevice {
    fn default() -> Self {
        Self {
            bus: 0,
            dev: 0,
            class: 0,
            kind: 0,
            vendor_id: 0,
            product_id: 0,
            attached_dom: 0,
            attached_zone: 0,
            desc_len: 0,
            name_len: 0,
            _pad: [0u8; 2],
            descriptors: [0u8; USB_DESC_MAX],
            name: [0u8; 24],
        }
    }
}

/// USB registry counters returned by `UsbStats` (16 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbStats {
    /// Registered devices.
    pub devices: u32,
    /// Currently attached devices (`attached_dom != 0`).
    pub attached: u32,
    /// Successful attach calls since boot.
    pub attaches: u32,
    /// Denied attach calls since boot.
    pub denies: u32,
}

#[repr(i64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errno {
    Perm = -1,
    NoEnt = -2,
    NoMem = -12,
    Fault = -14,
    Busy = -16,
    Exist = -17,
    Inval = -22,
    NoSys = -38,
}

impl Errno {
    pub fn from_i64(v: i64) -> Option<Self> {
        Some(match v {
            -1 => Self::Perm,
            -2 => Self::NoEnt,
            -12 => Self::NoMem,
            -14 => Self::Fault,
            -16 => Self::Busy,
            -17 => Self::Exist,
            -22 => Self::Inval,
            -38 => Self::NoSys,
            _ => return None,
        })
    }

    pub const fn reason(self) -> &'static str {
        match self {
            Self::Perm => "perm",
            Self::NoEnt => "noent",
            Self::NoMem => "nomem",
            Self::Fault => "fault",
            Self::Busy => "busy",
            Self::Exist => "exist",
            Self::Inval => "inval",
            Self::NoSys => "nosys",
        }
    }

    pub fn reason_i64(v: i64) -> &'static str {
        Self::from_i64(v).map(Self::reason).unwrap_or("unknown")
    }
}

pub type HvResult = Result<u64, Errno>;

pub fn encode(r: HvResult) -> i64 {
    match r {
        Ok(v) => v as i64,
        Err(e) => e as i64,
    }
}

pub fn decode(v: i64) -> HvResult {
    if v >= 0 {
        Ok(v as u64)
    } else {
        Err(Errno::from_i64(v).unwrap_or(Errno::Inval))
    }
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Elf64 = 0,
    Flat = 1,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomState {
    Created = 0,
    Running = 1,
    Paused = 2,
    Dying = 3,
}

impl DomState {
    pub fn from_u32(v: u32) -> Option<Self> {
        Some(match v {
            0 => Self::Created,
            1 => Self::Running,
            2 => Self::Paused,
            3 => Self::Dying,
            _ => return None,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SysInfo {
    pub abi: u32,
    pub hv_version: u32,
    pub nr_cpus: u32,
    pub nr_domains: u32,
    pub total_pages: u64,
    pub pool_free_pages: u64,
    pub tsc_khz: u64,
    pub vendor: [u8; 12],
    pub _pad: u32,
    pub brand: [u8; 48],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DomInfo {
    pub id: u32,
    pub state: u32,
    pub flags: u32,
    pub nr_vcpus: u32,
    pub mem_pages: u64,
    pub cpu_time_ns: u64,
    pub name: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DomCreate {
    pub abi: u32,
    pub flags: u32,
    pub mem_pages: u64,
    pub nr_vcpus: u32,
    pub _pad: u32,
    pub name: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DomBuild {
    pub domid: u32,
    pub kind: u32,
    pub src_gpa: u64,
    pub src_len: u64,
    pub load_gpa: u64,
}

/// Request struct for `Hc::DomSetViewport` (read from the caller's memory at `rsi`): the
/// host-framebuffer rectangle a domain's scanout is scaled into plus its 4 px trust border.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportReq {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub border_argb: u32,
    /// Bit 0: visible.
    pub flags: u32,
}

/// `ViewportReq.flags` bit: the viewport is shown.
pub const VIEWPORT_VISIBLE: u32 = 1 << 0;

/// `ViewportReq.flags` bit: do not change the viewport; return the target's non-zero flushed pixel count.
pub const VIEWPORT_QUERY: u32 = 1 << 1;
/// `Hc::DomSetDisk` op (rsi), card 22.0: `rdi` = dom_id, `rdx` = argument. Set the target's
/// virtio-blk mode: `rdx` 1 = writable (default; no `VIRTIO_BLK_F_RO`), 0 = read-only
/// (`VIRTIO_BLK_F_RO` offered, `T_OUT` / `T_FLUSH` refused). Returns 0.
pub const DISK_SET_WRITABLE: u64 = 0;
/// `Hc::DomSetDisk` op: returns the number of dirty 512-byte sectors (guest writes since attach
/// or the last `DISK_CLEAR_DIRTY`).
pub const DISK_DIRTY_COUNT: u64 = 1;
/// `Hc::DomSetDisk` op: copy the dirty bitset (`DISK_DIRTY_BITMAP_BYTES` bytes, bit `s % 8` of
/// byte `s / 8` is sector `s`) to the caller's GPA in `rdx`. Returns the dirty sector count.
pub const DISK_DIRTY_BITMAP: u64 = 2;
/// `Hc::DomSetDisk` op: clear the dirty bitset. Returns the count that was cleared.
pub const DISK_CLEAR_DIRTY: u64 = 3;
/// `Hc::DomSetDisk` op (card 22.1): move the target's frame-backed disk out of its frame log into
/// persistent slot `rdx` (0..`DISK_SLOTS`), so `DomDestroy` no longer frees it. The target keeps
/// using it until destroyed. `Exist` if the slot is taken, `Inval` if the target has no owned disk.
pub const DISK_PERSIST: u64 = 4;
/// `Hc::DomSetDisk` op: serve the target's virtio-blk from slot `rdx` instead of its own disk
/// (which stays owned by the target and is freed with it). `NoEnt` for an empty slot, `Busy` while
/// the slot's previous owner is still alive. Clears the dirty bitset; the target becomes the owner.
pub const DISK_ATTACH: u64 = 5;
/// `Hc::DomSetDisk` op: free slot `rdx`'s frames. `NoEnt` if empty, `Busy` while its owner lives.
pub const DISK_RELEASE: u64 = 6;
/// Number of persistent disk slots.
pub const DISK_SLOTS: u64 = 4;
/// `Hc::DomSetDisk` op (card 22.2): copy 512-byte sector `r10` of the target's frame-backed disk
/// to the caller's GPA in `rdx`. Returns 512. `Inval` for no owned disk or a sector past its end.
pub const DISK_READ_SECTOR: u64 = 7;
/// `Hc::DomSetDisk` op (card 26.3): copy 512-byte sector from caller's GPA in `rdx` into sector
/// `r10` of the target's frame-backed disk (used for NVMe persistence restore). Returns 512.
pub const DISK_WRITE_SECTOR: u64 = 8;
/// `Hc::DomSetDisk` op (card 32.0): attach the host read-only `gui-rootfs.ext4` image as the
/// target domain's secondary `virtio-blk` device (`00:07.0` -> `/dev/vdb`, BAR0 `0xC0C1`, GSI 10,
/// `VIRTIO_BLK_F_RO`). Returns the disk capacity in 512-byte sectors, or `NoEnt` if absent.
pub const DISK_ATTACH_GUI_RO: u64 = 9;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 33.0): attach a virtual `virtio-snd` PCI audio
/// controller (`00:08.0`, `1AF4:1019`, Class `0x040100`, BAR0 `0xC0E1`, `SND_GSI = 12`) to the
/// target domain. Returns `0` on success.
pub const SND_ATTACH: u64 = 10;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 33.1): query `virtio-snd` stream & TX ring stats for
/// domain `rdi`. If `rdx != 0`, copies a 40-byte [`SndStats`] struct to `dom0` GPA `rdx`.
/// Returns `total_tx_frames`.
pub const SND_STATS: u64 = 11;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 33.1): drain up to `r10` bytes (capped at 65536) from
/// domain `rdi`'s `virtio-snd` 64 KiB PCM ring buffer into `dom0` GPA `rdx`. Returns bytes copied.
pub const SND_DRAIN: u64 = 12;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 33.2): pump all domains' `virtio-snd` PCM ring buffers
/// through the focus-gated host audio bridge (`host_audio_pump`). `rdi` = focused `dom_id` (or
/// `FOCUS_NONE` to use the kernel's active focus), `rdx` = optional GPA for [`HostAudioStats`]
/// (48 bytes), `r10` = flags (bit 0 = reset cumulative host audio counters before pumping).
/// Returns cumulative focused bytes submitted to the host audio sink.
pub const SND_PUMP: u64 = 13;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 45.1): control the desktop audio mixer state.
/// `rdi` = `FOCUS_NONE` (mixer is global, not per-domain), `rdx` = optional GPA for
/// [`AudioMixerStats`] (32 bytes), `r10` = mixer op (`AUDIO_MIX_OP_*`):
/// - `AUDIO_MIX_OP_QUERY` (`0`) — copy [`AudioMixerStats`] to `rdx` (if non-zero), return 0
/// - `AUDIO_MIX_OP_SET_MUTE` (`1`) — `r8` = `0` unmute / `1` mute; returns the new mute state
/// - `AUDIO_MIX_OP_TOGGLE_MUTE` (`2`) — flip mute; returns the new mute state
pub const AUDIO_MIX_OP: u64 = 16;
/// Mixer op codes for `AUDIO_MIX_OP` (`r10`). See [`AUDIO_MIX_OP`].
pub const AUDIO_MIX_OP_QUERY: u64 = 0;
pub const AUDIO_MIX_OP_SET_MUTE: u64 = 1;
pub const AUDIO_MIX_OP_TOGGLE_MUTE: u64 = 2;
/// Copy [`HostAudioStatus`] (200 bytes, including detected class `0x040300` PCI HDA devices,
/// codec/NID routing, `LPIB`, `corb_err`, and frame/byte counters) to `rdx` and return the
/// active `AUDIO_BACKEND_*` code.
pub const AUDIO_MIX_OP_STATUS: u64 = 3;

/// Maximum number of host PCI class `0x040300` HDA controllers recorded in [`HostAudioStatus`].
pub const HOST_AUDIO_PCI_MAX: usize = 8;

/// One discovered host PCI High Definition Audio controller (`class=0x04, sub=0x03, if=0x00`, 16 B).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostAudioPciDev {
    pub bar0: u64,
    pub vendor: u16,
    pub device: u16,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub rev: u8,
}

/// Detailed host audio backend, codec/stream state, diagnostic counters, and PCI HDA inventory
/// returned by `AUDIO_MIX_OP_STATUS` (200 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostAudioStatus {
    /// Active backend (`AUDIO_BACKEND_NONE`, `AUDIO_BACKEND_AC97`, `AUDIO_BACKEND_HDA`).
    pub backend: u32,
    /// Live DMA playback byte position (`SD_LPIB` on HDA, `CIV * 2048` on AC97, `0` on null).
    pub lpib: u32,
    pub vendor: u16,
    pub device: u16,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub rev: u8,
    /// Bound HDA codec address (`0..=14`, or `0xFF` when not HDA).
    pub codec_addr: u8,
    /// Primary HDA Audio Output (DAC) widget NID (`0` when not HDA).
    pub dac_nid: u8,
    /// Primary HDA output Pin Complex widget NID (`0` when not HDA).
    pub pin_nid: u8,
    /// Primary HDA output Pin default device code (`0`=line-out, `1`=speaker, `2`=hp, `5`=hdmi).
    pub pin_dev: u8,
    /// Number of active HDA output pin routes enabled on Stream 1.
    pub routes: u8,
    /// `1` when DMA output stream is currently running.
    pub running: u8,
    /// `1` when the global desktop mixer is muted.
    pub muted: u8,
    /// Number of valid entries in `pci_devs` (`0..=HOST_AUDIO_PCI_MAX`).
    pub pci_count: u8,
    /// Total stereo 48 kHz frames submitted to the active host audio sink.
    pub frames_submitted: u64,
    pub focused_bytes: u64,
    pub muted_bg_bytes: u64,
    /// Cumulative HDA CORB/RIRB verb timeout/error count.
    pub corb_err: u64,
    pub dma_submits: u64,
    /// Bound HDA codec Vendor:Device ID (`0` when AC97 or null).
    pub codec_id: u32,
    /// Configured HDA stream format (`0x0011` = 48 kHz 16-bit stereo).
    pub stream_fmt: u16,
    pub _pad: u16,
    pub pci_devs: [HostAudioPciDev; HOST_AUDIO_PCI_MAX],
}
/// Desktop audio mixer snapshot returned by `AUDIO_MIX_OP` (32 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioMixerStats {
    /// Focused domain receiving host audio (`FOCUS_NONE` when none).
    pub focused_dom: u32,
    /// `1` when the global mixer is muted (all taps silenced).
    pub muted: u32,
    /// Number of tabs tracked by the mixer.
    pub active_tabs: u32,
    /// `1` when the focused domain has a running `virtio-snd` stream.
    pub stream_active: u32,
    /// Total S16_LE stereo 48 kHz frames delivered to the host sink (focused, unmuted).
    pub frames_played: u64,
    /// Total bytes discarded from background or muted tabs.
    pub muted_bytes: u64,
}
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 41.1): expose the target domain's persistent CoW
/// upperdir slice (`TemplateInfo.cow_start_lba..cow_start_lba+cow_sectors`, from its `DomTemplateOp
/// Bind` binding) as a writable slice-offset `virtio-blk` device (`00:09.0` -> `/dev/vdc`, BAR0
/// `0xC101`). Requires a `CowPersist` binding; returns the slice capacity in 512-byte sectors,
/// `NoEnt` when unbound, `Inval` for a non-`CowPersist` binding.
pub const DISK_ATTACH_COW_SLICE: u64 = 14;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 41.1): expose the target domain's persistent `/home`
/// slice (`TemplateInfo.home_start_lba..home_start_lba+home_sectors`) as a writable slice-offset
/// `virtio-blk` device (`00:0A.0` -> `/dev/vdd`, BAR0 `0xC121`). Returns the slice capacity in
/// 512-byte sectors (same error conditions as `DISK_ATTACH_COW_SLICE`).
pub const DISK_ATTACH_HOME_SLICE: u64 = 15;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): query at-rest encryption lock state for
/// `persist0` slices (returns `1` when locked, `0` when unlocked). `rdi` ignored.
pub const CRYPT_POLICY: u64 = 20;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): derive the 256-bit volume key from the
/// passphrase at `rdx` (`r10` bytes, 1..=128) and unlock the encrypted `persist0` slices.
pub const CRYPT_UNLOCK: u64 = 21;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): zeroize the in-memory volume key and re-engage
/// the locked-by-default state.
pub const CRYPT_LOCK: u64 = 22;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): copy a [`CryptStatus`] struct to the dom0 GPA
/// in `rdx` and return `0`.
pub const CRYPT_STATUS: u64 = 23;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): verify the volume header at start LBA `rdx`
/// (`r10` sectors) under the active key and register the encrypted slice range. Returns `0` or
/// `-EPERM` when locked / wrong passphrase / bad header MAC.
pub const CRYPT_ENABLE_SLICE: u64 = 24;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2, gate-only): flip a byte in the raw `persist0`
/// sector at LBA `rdx` so the gate can prove tamper detection rejects modified ciphertext.
pub const CRYPT_TAMPER_SECTOR: u64 = 25;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): turn a plain slice at LBA `rdx` (`r10`
/// sectors) into an encrypted slice in place: seal every data sector with the active key and
/// write the volume header (`HVOSCRYPTV01`, salt, slice id, MAC) at sector 0. Requires an
/// unlocked volume (the derived key) and copies the header at `r8` (16-byte slice id) if given.
pub const CRYPT_FORMAT_SLICE: u64 = 26;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op (card 44.2): verify the Poly1305 tag of the raw encrypted
/// sector at LBA `rdx` under the active key. Returns `0` when valid, `-EPERM` when tampered /
/// corrupt / locked (fail closed, increments `failed`), `-ENOENT` when the LBA is not inside an
/// encrypted slice range.
pub const CRYPT_VERIFY_SECTOR: u64 = 27;
/// `Hc::DomSetDisk` (`DomDevCtrl`) op: bind a persisted `HVOSCAT1` catalog image directly as the
/// target domain's primary `virtio-blk` (`/dev/vda`) backing store mapped to
/// `[start_lba, start_lba + sector_count)` with zero RAM copy.
/// `rdi` = `dom_id`, `rdx` = GPA of 80-byte [`ImgOpReq`] (`name`, `flags`: `IMG_OP_RW` requests
/// writable access for `PERSIST` images; rejected with `-EPERM` when the catalog entry is `RO`
/// or host `safe_ro == 1`). Returns `sector_count` on success.
pub const DISK_ATTACH_CATALOG_IMG: u64 = 28;
/// Slice ID selector for `CRYPT_FORMAT_SLICE` (`r8`): `0` = `/home` slice, `1` = CoW slice.
pub const CRYPT_SLICE_HOME: u64 = 0;
pub const CRYPT_SLICE_COW: u64 = 1;
/// At-rest encryption status reported by `Hc::DomSetDisk(CRYPT_STATUS)` (card 44.2).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct CryptStatus {
    /// `1` = locked (no key), `0` = unlocked.
    pub locked: u32,
    /// Number of active encrypted slice ranges.
    pub active_slices: u32,
    /// Sectors verified (decrypted or sealed) this boot.
    pub verified: u64,
    /// Sectors rejected by Poly1305 tag verification this boot.
    pub failed: u64,
    /// `1` = volume key present in memory, `0` = zeroized.
    pub key_present: u32,
    pub _pad: u32,
}
/// Host audio backend identifiers reported in [`HostAudioStats::backend`].
pub const AUDIO_BACKEND_NONE: u32 = 0;
pub const AUDIO_BACKEND_AC97: u32 = 1;
pub const AUDIO_BACKEND_HDA: u32 = 2;
/// Size of the dirty bitset: 262144 sectors (128 MiB, the largest disk) / 8.
pub const DISK_DIRTY_BITMAP_BYTES: usize = 32768;
/// Maximum number of CPUs reported by `Hc::SmpInfo`.
pub const SMP_MAX_CPUS: usize = 32;

/// `Hc::DomSetFocus` op (rsi): make `rdi` the focused domain (`FOCUS_NONE` clears focus).
pub const FOCUS_SET: u64 = 0;
/// `Hc::DomSetFocus` op: inject the synthetic key sequence; only the focused domain gets it.
/// Returns the number of events delivered (rdi ignored).
pub const FOCUS_INJECT: u64 = 1;
/// `Hc::DomSetFocus` op: events delivered so far to the virtio-input device of domain `rdi`.
pub const FOCUS_QUERY: u64 = 2;
/// `Hc::DomSendInput` op (rdx): pointer move to normalized `(rdi, rsi)` in `0..=32767`:
/// `EV_ABS ABS_X`, `EV_ABS ABS_Y`, `EV_SYN SYN_REPORT`.
pub const INPUT_PTR_MOVE: u64 = 0;
/// `Hc::DomSendInput` op: move + `EV_KEY BTN_LEFT` value 1 (press) + `SYN_REPORT`.
pub const INPUT_PTR_PRESS: u64 = 1;
/// `Hc::DomSendInput` op: move + `EV_KEY BTN_LEFT` value 0 (release) + `SYN_REPORT`.
pub const INPUT_PTR_RELEASE: u64 = 2;
/// `Hc::DomSendInput` op: key press of Linux `KEY_*` code `rdi` (`EV_KEY` value 1 + `SYN_REPORT`).
pub const INPUT_KEY_PRESS: u64 = 3;
/// `Hc::DomSendInput` op: key release of Linux `KEY_*` code `rdi` (`EV_KEY` value 0 + `SYN_REPORT`).
pub const INPUT_KEY_RELEASE: u64 = 4;
/// `Hc::DomSendInput` op (pointer device): relative motion `rdi = dx`, `rsi = dy` (low 32 bits,
/// two's complement) -> `EV_REL REL_X`, `EV_REL REL_Y`, `EV_SYN SYN_REPORT`.
pub const INPUT_PTR_REL: u64 = 5;
/// `Hc::DomSendInput` op (pointer device): press mouse button `rdi` (`BTN_LEFT/RIGHT/MIDDLE`)
/// -> `EV_KEY` value 1 + `SYN_REPORT`.
pub const INPUT_PTR_BTN_PRESS: u64 = 6;
/// `Hc::DomSendInput` op (pointer device): release mouse button `rdi` -> `EV_KEY` value 0 + `SYN_REPORT`.
pub const INPUT_PTR_BTN_RELEASE: u64 = 7;
/// `Hc::DomSetFocus` op (dom0-only): pop one byte from the host i8042 output buffer. Returns
/// `byte | 1 << 8` when it came from the mouse (aux) port, `byte` for the keyboard, `NoEnt`
/// when nothing is pending.
pub const FOCUS_POLL_HID: u64 = 3;
/// `Hc::DomSetFocus` op (dom0-only): render the top status bar (rows 0..36) on the host
/// framebuffer. `rdi` = left pane domain id, `rdx` = right pane domain id (`FOCUS_NONE` = no
/// badge); the focused domain is the compositor's. Returns the non-zero pixels written, or
/// `NoEnt` without a host framebuffer.
pub const FOCUS_DRAW_BAR: u64 = 4;
/// `Hc::DomSetFocus` op (dom0-only): 32-bit checksum of host framebuffer rows `rdi..height`
/// (`NoEnt` without a host framebuffer), so dom0 can prove a region was left untouched.
pub const FOCUS_FB_SUM: u64 = 5;
/// `Hc::DomSetFocus` op (dom0-only): move/hide the compositor cursor sprite (12x19 arrow). `rdi` =
/// packed position `(cy << 16) | cx`, `rdx` = 1 show at that position (the old backing pixels
/// are restored first), 0 hide (backing restored, `rdi` ignored). Returns 0, or `NoEnt`
/// without a host framebuffer. Host flushes and bar redraws keep the cursor intact.
pub const FOCUS_DRAW_CURSOR: u64 = 6;
/// `Hc::DomSetFocus` op (dom0-only): host framebuffer size, returned as `(width << 32) | height`
/// (`NoEnt` without a host framebuffer).
pub const FOCUS_FB_INFO: u64 = 7;
/// `Hc::DomSetFocus` op (card 28.0 / 34.0, dom0-only): render the Cyber-Druid multi-tab top bar
/// (rows 0..32) from a `TabBarReq` at `dom0` GPA `rdi`. Returns non-zero pixels written, or
/// `NoEnt` without a host framebuffer.
pub const FOCUS_DRAW_TABS: u64 = 8;
/// `Hc::DomSetFocus` op (card 34.1, dom0-only): flush `dom_id`'s accumulated dirty bounding box
/// (or full viewport when `rdx != 0`) to the host framebuffer. Returns blitted pixels.
pub const FOCUS_BLIT_SURFACE: u64 = 9;
/// `Hc::DomSetFocus` op (card 34.1, dom0-only): write `PerfStats` (48 bytes) for `dom_id` (`rdi`)
/// to `dom0` GPA `rdx`. Returns `0` on success.
pub const FOCUS_PERF_STATS: u64 = 10;
/// `Hc::DomSetFocus` op (card 34.2, dom0-only): render the centered Cyber-Druid `[+ TAB]`
/// launcher modal overlay (`rdi = selected row 0..=3` or `u64::MAX` for none). Returns pixels written.
pub const FOCUS_DRAW_LAUNCHER: u64 = 11;

/// Per-domain compositor & VMEXIT performance counters returned by `FOCUS_PERF_STATS` (48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PerfStats {
    /// Total `RESOURCE_FLUSH` calls processed on this domain's scanout.
    pub flushes: u64,
    /// Partial/dirty-rect `RESOURCE_FLUSH` calls.
    pub dirty_flushes: u64,
    /// Equivalent cumulative pixels if every flush had blitted the entire viewport.
    pub full_equiv_px: u64,
    /// Exact cumulative pixels actually copied/blitted into the host framebuffer.
    pub actual_blitted_px: u64,
    /// Cumulative fast-path xAPIC EOI/TPR MMIO VMEXITs handled without `DOM_DEV_LOCKS`.
    pub fast_apic_exits: u64,
    /// Non-zero when invariant `RDTSC` passthrough (`INTERCEPT_RDTSC = 0`) is active.
    pub rdtsc_passthrough: u64,
    /// Pending guest damage bounding box `(x, y, w, h)` since the last
    /// `FOCUS_TAKE_DIRTY_RECT` (card 42.1). `w`/`h` are `0` when nothing is pending.
    pub dirty_x: u32,
    pub dirty_y: u32,
    pub dirty_w: u32,
    pub dirty_h: u32,
    /// Monotonic count of guest damage events observed on this scanout (card 42.1).
    pub dirty_seq: u32,
}
/// Maximum number of active browser-style tabs rendered in the top bar (card 28.0).
pub const TAB_BAR_MAX: usize = 4;
/// `Hc::DomSetFocus` op (card 35.1): copy 64-byte `HwInfo` (ACPI RSDP/MADT/MCFG/HPET,
/// calibrated TSC frequency/source, and host PCIe scan counts) into `dom0` GPA `rdi`. Returns 0.
pub const FOCUS_HW_INFO: u64 = 12;
/// `Hc::DomSetFocus` op (card 35.2): copy 128-byte `HwReport` (CPU/SVM capability flags, RAM,
/// ACPI/PCIe ECAM, NVMe controller + safeguard status, and NIC controller + MAC/link) into
/// `dom0` GPA `rdi`. Returns 0.
pub const FOCUS_HW_REPORT: u64 = 13;
/// `Hc::DomSetFocus` op (card 36.0, dom0-only): dump the per-CPU flight recorder ring buffers
/// (last 64 entries per active CPU) to the host serial console. Returns the number of CPUs dumped.
pub const FOCUS_TRACE_DUMP: u64 = 14;
/// `Hc::DomSetFocus` op (card 36.0, dom0-only): clear all per-CPU flight recorder ring buffers.
/// Returns 0.
pub const FOCUS_TRACE_CLEAR: u64 = 15;
/// `Hc::DomSetFocus` op (card 38.3, dom0-only): render a `dom0` boot-splash message inside the
/// rectangle carried by `SplashReq` (`rdi` = GPA of a 24-byte `SplashReq`). Used by the tabbed
/// workstation to show `Booting [<label>] desktop...` inside any tab whose guest has not flushed
/// a single GPU scanout yet, so the user never stares at a blank pane while Xorg initializes.
pub const FOCUS_DRAW_SPLASH: u64 = 16;
/// `Hc::DomSetFocus` op (card 42.1, dom0-only): 1:1 clipped sub-rectangle blit of `dom_id`'s
/// scanout into the host framebuffer (`rdi` = GPA of a 28-byte `FocusBlitRect`). Unlike
/// `FOCUS_BLIT_SURFACE` (which copies the whole dirty bounding box), this copies exactly the
/// requested rectangle, clipped to both the guest scanout and the host framebuffer. Returns the
/// number of pixels copied; `-EINVAL` for empty/invalid rectangles, `-ENOENT` for unknown
/// domains or when there is no host framebuffer.
pub const FOCUS_BLIT_RECT: u64 = 17;
/// `Hc::DomSetFocus` op (card 42.1, dom0-only): consume `dom_id`'s pending guest damage
/// rectangle. `rdi` = dom_id, `rdx` = `dom0` GPA for a 24-byte `DirtyBounds`; returns the dirty
/// area in pixels (`0` when nothing is pending). Does not blit anything.
pub const FOCUS_TAKE_DIRTY_RECT: u64 = 18;
/// `Hc::DomSetFocus` op (dom0-only): query (`rdx = 0`) or update (`rdx = 1`) the host framebuffer
/// integer scale factor (`rdi = 0` for `auto`, `1..=3` for fixed integer scale). Returns packed
/// `(scale << 32) | (dst_x << 16) | dst_y`, or `NoEnt` without a host framebuffer.
pub const FOCUS_SET_FB_SCALE: u64 = 19;
/// `Hc::DomSetFocus` op (dom0-only): query the last exit/fault reason and captured `ttyS0`
/// diagnostic line for `rdi = dom_id`, copying up to `r10` bytes (UTF-8) into `rdx = dst_gpa`.
/// Returns bytes written (`0` if none recorded yet), or `NoEnt` for an unknown domain.
pub const FOCUS_DOM_DIAG: u64 = 20;

/// Request for `Hc::DomSetFocus` op `FOCUS_BLIT_RECT = 17` (28 bytes, `#[repr(C)]`).
///
/// `src_x`/`src_y` address the guest scanout resource; `dst_x`/`dst_y` address the host
/// framebuffer. The copy is 1:1 (no scaling); `width`/`height` are shared by both sides and are
/// clipped against the guest scanout and the framebuffer edges.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FocusBlitRect {
    pub dom_id: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub dst_x: u32,
    pub dst_y: u32,
    pub width: u32,
    pub height: u32,
}

/// Pending guest damage bounding box returned by `FOCUS_TAKE_DIRTY_RECT = 18` (24 bytes,
/// `#[repr(C)]`). `seq` is a monotonic counter of damage events observed on the scanout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyBounds {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub seq: u64,
}

/// Boot-splash request for `Hc::DomSetFocus` op `FOCUS_DRAW_SPLASH = 16` (24 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SplashReq {
    /// Drainable region top-left (`x`, `y`) inside the host framebuffer (the tab's viewport).
    pub x: u32,
    pub y: u32,
    /// Drainable region size (`w`, `h`); the message is centered in this rect.
    pub w: u32,
    pub h: u32,
    /// Short ASCII tab label (e.g. `"GUI"`, `"VAULT"`, `"DISP"`), zero-padded.
    pub label: [u8; 12],
    /// Valid byte count in `label` (`0..=12`).
    pub label_len: u8,
    /// `1` renders the halted form (`[<label>] domain halted (check serial log)`) instead of the
    /// booting form (`Booting [<label>] desktop...`); `0` is the booting form (card 38.4).
    pub halted: u8,
    pub _pad: [u8; 2],
}

/// `HwReport.cpu_flags` bit 0: AMD SVM supported (`CPUID 0x8000_0001 ECX[2]`).
pub const HW_CPU_SVM: u32 = 1 << 0;
/// `HwReport.cpu_flags` bit 1: Nested Page Tables (`CPUID 0x8000_000A EDX[0]`).
pub const HW_CPU_NPT: u32 = 1 << 1;
/// `HwReport.cpu_flags` bit 2: NextRIP save (`CPUID 0x8000_000A EDX[3]`).
pub const HW_CPU_NRIPS: u32 = 1 << 2;
/// `HwReport.cpu_flags` bit 3: Invariant TSC (`CPUID 0x8000_0007 EDX[8]`).
pub const HW_CPU_INVARIANT_TSC: u32 = 1 << 3;
/// `HwReport.cpu_flags` bit 4: AMD AVIC (`CPUID 0x8000_000A EDX[13]`).
pub const HW_CPU_AVIC: u32 = 1 << 4;

/// `HwReport.nic_backend` codes.
pub const HW_NIC_NONE: u8 = 0;
pub const HW_NIC_VIRTIO: u8 = 1;
pub const HW_NIC_E1000E: u8 = 2;
pub const HW_NIC_PCI_OTHER: u8 = 3;
pub const HW_NIC_R8125: u8 = 4;

/// Live bare-metal hardware diagnostics report returned by `FOCUS_HW_REPORT` (128 bytes,
/// `#[repr(C)]`, card 35.2).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwReport {
    pub cpu_flags: u32,
    pub svm_asids: u32,
    pub tsc_khz: u32,
    /// `0` = fallback, `1` = pit, `2` = hpet, `3` = cpuid.
    pub tsc_source: u8,
    pub rsdp_rev: u8,
    pub nr_cpus: u16,
    pub total_ram_mib: u64,
    pub free_ram_mib: u64,
    pub mcfg_base: u64,
    pub pci_devices: u16,
    pub bridge_vendor: u16,
    pub bridge_device: u16,
    pub lapic_count: u16,
    pub nvme_present: u8,
    pub nvme_bus: u8,
    pub nvme_dev: u8,
    pub nvme_func: u8,
    pub nvme_vendor: u16,
    pub nvme_device: u16,
    pub nvme_sectors: u64,
    pub nvme_safeguard_flags: u64,
    pub nic_present: u8,
    pub nic_bus: u8,
    pub nic_dev: u8,
    pub nic_func: u8,
    pub nic_vendor: u16,
    pub nic_device: u16,
    pub nic_mac: [u8; 6],
    pub nic_link_up: u8,
    pub nic_backend: u8,
    pub rsdp_phys: u64,
    pub hpet_phys: u64,
    pub ioapic_phys: u64,
    pub _reserved: [u8; 16],
}

/// Flight recorder event (24 bytes, `#[repr(C)]`, card 36.0).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraceEvent {
    /// Invariant TSC at record time.
    pub tsc: u64,
    /// Domain ID that generated the event.
    pub dom_id: u16,
    /// vCPU ID within the domain.
    pub vcpu_id: u8,
    /// Physical host CPU ID that recorded the event.
    pub cpu_id: u8,
    /// Event kind (`TRACE_*`).
    pub kind: u16,
    /// Event-specific flags.
    pub flags: u16,
    /// First argument (meaning depends on `kind`).
    pub arg0: u32,
    /// Second argument (meaning depends on `kind`).
    pub arg1: u32,
}

/// Trace event kinds (`TraceEvent.kind`).
pub const TRACE_VMEXIT: u16 = 1;
/// Trace event kind: hypercall (`TRACE_HYPERCALL = 2`).
pub const TRACE_HYPERCALL: u16 = 2;
/// Trace event kind: virtio-snd TX (`TRACE_VIRTIO_SND_TX = 3`).
pub const TRACE_VIRTIO_SND_TX: u16 = 3;
/// Trace event kind: SND_PUMP cycle (`TRACE_SND_PUMP = 4`).
pub const TRACE_SND_PUMP: u16 = 4;
/// Trace event kind: GPU blit flush (`TRACE_GPU_BLIT = 5`).
pub const TRACE_GPU_BLIT: u16 = 5;
/// Trace event kind: IRQ injection (`TRACE_IRQ_INJECT = 6`).
pub const TRACE_IRQ_INJECT: u16 = 6;
/// Trace event kind: fault (#PF, #GP, etc.) (`TRACE_FAULT = 7`).
pub const TRACE_FAULT: u16 = 7;
/// Trace event kind: clipboard operation (`TRACE_CLIPBOARD = 8`).
pub const TRACE_CLIPBOARD: u16 = 8;
/// Trace event kind: file diode operation (`TRACE_DIODE = 9`).
pub const TRACE_DIODE: u16 = 9;
/// Trace event kind: VM snapshot operation (`TRACE_SNAPSHOT = 10`).
pub const TRACE_SNAPSHOT: u16 = 10;
/// Trace event kind: `hvpkg` package registry operation (`TRACE_PKG = 11`, card 39.0).
pub const TRACE_PKG: u16 = 11;
/// Trace event kind: TemplateVM / CoW overlay operation (`TRACE_TEMPLATE = 12`, card 41.0).
pub const TRACE_TEMPLATE: u16 = 12;

/// Platform hardware discovery report returned by `FOCUS_HW_INFO` (64 bytes, `#[repr(C)]`, card 35.1).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwInfo {
    pub rsdp_phys: u64,
    pub mcfg_base: u64,
    pub lapic_phys: u64,
    pub ioapic_phys: u64,
    pub hpet_phys: u64,
    pub tsc_khz: u32,
    pub rsdp_rev: u8,
    pub invariant_tsc: u8,
    pub pci_devices: u16,
    pub lapic_count: u16,
    pub ioapic_count: u16,
    pub mcfg_count: u16,
    pub bridge_vendor: u16,
    pub bridge_device: u16,
    /// `0` = fallback, `1` = pit, `2` = hpet, `3` = cpuid.
    pub tsc_source: u8,
    pub _pad: u8,
    pub _pad2: u32,
}
/// `TabBarReq.view_mode` value for maximized single-tab view (`[TAB]`).
pub const TAB_VIEW_TABBED: u32 = 0;
/// `TabBarReq.view_mode` value for side-by-side split view (`[SPLIT]`).
pub const TAB_VIEW_SPLIT: u32 = 1;

/// One tab pill descriptor inside `TabBarReq` (24 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabPillReq {
    /// Domain ID backing this tab (0 = unused).
    pub dom_id: u32,
    /// Accent color (`0x00RRGGBB`) for the tab's trust zone.
    pub accent_rgb: u32,
    /// Short ASCII tab label (e.g. `\"WORK\"`, `\"VAULT\"`, `\"DEV\"`), zero-padded.
    pub label: [u8; 12],
    /// Valid byte count in `label` (`0..=12`).
    pub label_len: u8,
    /// Non-zero if this tab is a disposable VM (`@dispvm`).
    pub is_disposable: u8,
    pub _pad: [u8; 2],
}

/// Bit 31 of `TabBarReq.hud_telemetry` marks live Cyber-Druid HUD fields as valid (card 34.0).
pub const TAB_HUD_VALID: u32 = 1 << 31;
/// Bit 24 of `TabBarReq.hud_telemetry` indicates focused-tab audio is active (`SND:ON`).
pub const TAB_HUD_AUDIO_ON: u32 = 1 << 24;
/// Bit 25 of `TabBarReq.hud_telemetry` marks live compartment badges as valid (card 45.2).
pub const TAB_HUD_COMP_VALID: u32 = 1 << 25;
/// Bit 26 of `TabBarReq.hud_telemetry`: `sys-net` uplink is active (`NET:UP`).
pub const TAB_HUD_NET_UP: u32 = 1 << 26;
/// Bit 27 of `TabBarReq.hud_telemetry`: `sys-firewall` is active (`FW:ON`).
pub const TAB_HUD_FW_UP: u32 = 1 << 27;
/// Bit 28 of `TabBarReq.hud_telemetry`: `sys-vpn` tunnel is up (`VPN:UP`).
pub const TAB_HUD_VPN_UP: u32 = 1 << 28;
/// Bit 29 of `TabBarReq.hud_telemetry`: a `sys-usb` device is attached to a tab (`USB:ON`).
pub const TAB_HUD_USB_ATTACHED: u32 = 1 << 29;
/// Bit 30 of `TabBarReq.hud_telemetry`: `persist0` encryption is unlocked (`CRYPT:OPEN`).
pub const TAB_HUD_CRYPT_OPEN: u32 = 1 << 30;
/// `sec-audit` op codes for interactive `sys-vpn` tunnel state transitions (card 45.2).
pub const VPN_AUDIT_UP: u32 = 0x4520;
pub const VPN_AUDIT_DOWN: u32 = 0x4521;

/// `sec-audit` op codes for `dom0`-brokered `qrexec` clipboard & single-file copy (Batch 50).
/// `SecAuditEntry.missing_cap` carries `pack_qrexec_audit(src_dom, dst_dom, bytes_or_reason)`.
pub const QREXEC_AUDIT_CLIP_COPY: u32 = 0x5001;
pub const QREXEC_AUDIT_CLIP_PASTE: u32 = 0x5002;
pub const QREXEC_AUDIT_CLIP_DENY: u32 = 0x5003;
pub const QREXEC_AUDIT_FILE_COPY: u32 = 0x5010;
pub const QREXEC_AUDIT_FILE_DENY: u32 = 0x5011;

/// Packs `(src_dom, dst_dom, bytes_or_reason)` into `SecAuditEntry.missing_cap` (Batch 50).
pub const fn pack_qrexec_audit(src_dom: u16, dst_dom: u16, bytes_or_reason: u32) -> u64 {
    ((src_dom as u64) << 48) | ((dst_dom as u64) << 32) | (bytes_or_reason as u64)
}

/// Unpacks `(src_dom, dst_dom, bytes_or_reason)` from `SecAuditEntry.missing_cap` (Batch 50).
pub const fn unpack_qrexec_audit(meta: u64) -> (u16, u16, u32) {
    (
        ((meta >> 48) & 0xFFFF) as u16,
        ((meta >> 32) & 0xFFFF) as u16,
        (meta & 0xFFFF_FFFF) as u32,
    )
}

/// Pack live compositor HUD telemetry into `TabBarReq.hud_telemetry` (card 34.0).
pub const fn pack_tab_hud(active_vcpus: u8, free_ram_mib: u16, audio_on: bool) -> u32 {
    TAB_HUD_VALID
        | if audio_on { TAB_HUD_AUDIO_ON } else { 0 }
        | ((active_vcpus as u32) << 16)
        | (free_ram_mib as u32)
}

/// Pack live compositor HUD telemetry + compartment status badges into `TabBarReq.hud_telemetry`
/// (card 45.2). Backward-compatible with [`unpack_tab_hud`].
#[allow(clippy::too_many_arguments)]
pub const fn pack_tab_hud_comp(
    active_vcpus: u8,
    free_ram_mib: u16,
    audio_on: bool,
    net_up: bool,
    fw_up: bool,
    vpn_up: bool,
    usb_attached: bool,
    crypt_open: bool,
) -> u32 {
    pack_tab_hud(active_vcpus, free_ram_mib, audio_on)
        | TAB_HUD_COMP_VALID
        | if net_up { TAB_HUD_NET_UP } else { 0 }
        | if fw_up { TAB_HUD_FW_UP } else { 0 }
        | if vpn_up { TAB_HUD_VPN_UP } else { 0 }
        | if usb_attached {
            TAB_HUD_USB_ATTACHED
        } else {
            0
        }
        | if crypt_open { TAB_HUD_CRYPT_OPEN } else { 0 }
}

/// Unpack `TabBarReq.hud_telemetry` into `(active_vcpus, free_ram_mib, audio_on)`.
/// Returns `None` when `TAB_HUD_VALID` is clear (legacy callers).
pub const fn unpack_tab_hud(word: u32) -> Option<(u8, u16, bool)> {
    if word & TAB_HUD_VALID == 0 {
        return None;
    }
    let active_vcpus = ((word >> 16) & 0xFF) as u8;
    let free_ram_mib = (word & 0xFFFF) as u16;
    let audio_on = (word & TAB_HUD_AUDIO_ON) != 0;
    Some((active_vcpus, free_ram_mib, audio_on))
}

/// Unpack compartment status badge bits from `TabBarReq.hud_telemetry` (card 45.2):
/// `(net_up, fw_up, vpn_up, usb_attached, crypt_open)`. Returns `None` when `TAB_HUD_COMP_VALID`
/// is clear.
pub const fn unpack_tab_hud_comp(word: u32) -> Option<(bool, bool, bool, bool, bool)> {
    if word & TAB_HUD_COMP_VALID == 0 {
        return None;
    }
    Some((
        (word & TAB_HUD_NET_UP) != 0,
        (word & TAB_HUD_FW_UP) != 0,
        (word & TAB_HUD_VPN_UP) != 0,
        (word & TAB_HUD_USB_ATTACHED) != 0,
        (word & TAB_HUD_CRYPT_OPEN) != 0,
    ))
}

/// Request struct for `Hc::DomSetFocus` op `FOCUS_DRAW_TABS = 8` (112 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabBarReq {
    /// Active tab count in `tabs[..count]` (`0..=TAB_BAR_MAX`).
    pub count: u32,
    /// 0-based active tab index (`u32::MAX` if none).
    pub active_idx: u32,
    /// `TAB_VIEW_TABBED` (0) or `TAB_VIEW_SPLIT` (1).
    pub view_mode: u32,
    /// Packed live telemetry (`pack_tab_hud`); `0` omits the HUD strip.
    pub hud_telemetry: u32,
    pub tabs: [TabPillReq; TAB_BAR_MAX],
}
/// `Hc::DomNetIo` op (dom0-only; rdi = dom_id, rdx = GPA of a dom0 buffer): pop the oldest
/// Ethernet frame the guest transmitted (virtio-net header already stripped) into the buffer,
/// which must hold `NET_FRAME_MAX` bytes. Returns the frame length, or `NoEnt` when none is queued.
pub const NET_TX_POP: u64 = 1;
/// `Hc::DomNetIo` op: inject the Ethernet frame of `r10` bytes at `rdx` (14..=`NET_FRAME_MAX`)
/// towards the guest's receive queue and raise its virtio-net IRQ. Returns 0; `Busy` when the
/// RX ring is full, `Inval` for a bad length.
pub const NET_RX_PUSH: u64 = 2;
/// `Hc::DomNetIo` op: write a `NetStats` to `rdx`; returns 0.
pub const NET_STATS: u64 = 3;
/// `Hc::HostNetIo` op (dom0-only; rdi = op, rsi = GPA of a dom0 buffer, rdx = frame length for
/// `HOST_NET_TX`): write the host uplink NIC's 6-byte hardware MAC to the buffer and return 6.
/// Every op returns `NoSys` when no uplink `virtio-net` NIC was found at boot.
pub const HOST_NET_INFO: u64 = 0;
/// `Hc::HostNetIo` op: transmit the Ethernet frame of `rdx` bytes (14..=`NET_FRAME_MAX`) at `rsi`
/// out of the host uplink NIC. Returns 0; `Busy` while the single TX buffer is still in flight,
/// `Inval` for a bad length, `Fault` for a bad buffer.
pub const HOST_NET_TX: u64 = 1;
/// `Hc::HostNetIo` op: pop the oldest received Ethernet frame into the buffer at `rsi`, which must
/// hold `NET_FRAME_MAX` bytes. Returns the frame length, or `NoEnt` when none is pending.
pub const HOST_NET_RX: u64 = 2;
/// `Hc::HostNetIo` op: write a [`HostNetStatus`] snapshot (active host NIC backend, VID:DID, MAC,
/// live link state, RX/TX counters, and all discovered class `0x020000` PCI Ethernet controllers)
/// to `rsi` and return `0`. Always succeeds for `dom0` even when no host NIC is bound.
pub const HOST_NET_STATUS: u64 = 3;
/// `Hc::HostNetIo` op: write a [`HostNetRxDiag`] snapshot (live controller RX register readback,
/// RX descriptor `opts1` words, and hardware RX error count) to `rsi` and return `0`.
pub const HOST_NET_RX_DIAG: u64 = 4;
/// `Hc::HostNetIo` op: discard any stale buffered RX descriptors on the active host NIC, verify
/// receiver enable / MAC filter registers, clear overflow status latches, and return the number
/// of recycled descriptors (`0..`).
pub const HOST_NET_RX_FLUSH: u64 = 5;

/// Maximum number of host PCI class `0x020000` Ethernet controllers recorded in [`HostNetStatus`].
pub const HOST_NET_PCI_MAX: usize = 8;

/// One discovered host PCI Ethernet controller (`class=0x02, subclass=0x00, prog_if=0x00`, 24 B).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostNetPciDev {
    pub bar: u64,
    pub vendor: u16,
    pub device: u16,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub rev: u8,
    pub bar_idx: u8,
    pub bar_is_io: u8,
    pub _pad: [u8; 6],
}

/// Host networking status & PCI Ethernet controller inventory returned by `HOST_NET_STATUS`
/// (248 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostNetStatus {
    /// Active backend (`HW_NIC_NONE`, `HW_NIC_VIRTIO`, `HW_NIC_E1000E`, `HW_NIC_R8125`).
    pub backend: u8,
    /// `1` when a supported host NIC driver initialized cleanly.
    pub present: u8,
    /// Live link state (`1` = up, `0` = down / no NIC).
    pub link_up: u8,
    /// Number of valid entries in `pci_devs` (`0..=HOST_NET_PCI_MAX`).
    pub pci_count: u8,
    pub vendor: u16,
    pub device: u16,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub rev: u8,
    pub mac: [u8; 6],
    /// Negotiated link speed in Mbps (`0` if unknown/down, `10`/`100`/`1000`/`2500`).
    pub speed_mbps: u16,
    pub _pad: u32,
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_errors: u64,
    pub rx_errors: u64,
    pub pci_devs: [HostNetPciDev; HOST_NET_PCI_MAX],
}

/// Live host NIC RX register & descriptor diagnostic snapshot returned by `HOST_NET_RX_DIAG`
/// (40 bytes, `#[repr(C)]`, zero implicit padding).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostNetRxDiag {
    pub backend: u8,
    pub chip_cmd: u8,
    pub rx_cur: u16,
    pub rms: u16,
    pub cplus_cmd: u16,
    pub rcr: u32,
    pub misc: u32,
    pub isr0: u32,
    pub cur_opts1: u32,
    pub last_ok_opts1: u32,
    pub last_err_opts1: u32,
    pub hw_rx_errors: u64,
}
/// `Hc::NetAttach` (rdi = dom_id): expose the virtual `virtio-net` NIC (`00:06.0`, BAR4
/// `0xFE00_8004`, GSI 15) on the target domain (card 45.0). Returns `0`; the guest reads the
/// MAC (`52:54:00:12:34:<dom_id>`) from device configuration space.
/// `Hc::HostBlkIo` op (card 22.2, dom0-only; rdi = op, rsi = GPA of a dom0 buffer, rdx = first
/// sector, r10 = sector count): write the host disk's capacity in 512-byte sectors as a
/// little-endian u64 to the buffer and return it. Every op returns `NoSys` when no host
/// `virtio-blk` disk (`1af4:1001`) was found at boot.
pub const HOST_BLK_INFO: u64 = 0;
/// `Hc::HostBlkIo` op: read `r10` sectors (1..=`HOST_BLK_MAX_SECTORS`) starting at sector `rdx`
/// into the buffer. Returns the sector count; `Inval` for a bad range, `Busy` if the device
/// timed out, `Fault` for a bad buffer or a device I/O error.
pub const HOST_BLK_READ: u64 = 1;
/// `Hc::HostBlkIo` op: write `r10` sectors from the buffer to the host disk at sector `rdx`.
/// Same returns as `HOST_BLK_READ`.
pub const HOST_BLK_WRITE: u64 = 2;
/// `Hc::HostBlkIo` op: flush the host disk's write cache (rsi/rdx/r10 ignored). Returns 0.
pub const HOST_BLK_FLUSH: u64 = 3;
/// `Hc::HostBlkIo` op (card 35.0): query NVMe safe-probe guard status bitflags.
/// Bit 0 = `HOST_BLK_FLAG_IS_NVME`, bit 1 = `HOST_BLK_FLAG_SAFE_RO`, bit 2 = `HOST_BLK_FLAG_HAS_MAGIC`.
pub const HOST_BLK_SAFEGUARD_STATUS: u64 = 4;
/// `Hc::HostBlkIo` op (card 35.0): write the 512-byte `HVOSNVME` signature header to LBA 0 and
/// unlock writes on the physical NVMe namespace. Requires `rdx == HOST_BLK_FORMAT_CONFIRM_MAGIC`,
/// else returns `Perm`.
pub const HOST_BLK_NVME_FORMAT: u64 = 5;
/// `Hc::HostBlkIo` op (card 35.0): toggle `safe_ro` on the NVMe namespace (`rdx = 1` enables
/// read-only safeguard; `rdx = 0` unlocks only if `HVOSNVME` magic is present or
/// `r10 == HOST_BLK_UNSAFE_OVERRIDE_MAGIC`, else returns `Perm`).
pub const HOST_BLK_NVME_SET_SAFE_RO: u64 = 6;
/// `Hc::HostBlkIo` op (card 38.3, dom0-only): report the sector count of the attached read-only
/// `gui-rootfs.ext4` drive (`HOST_BLK` `VIRTIO_BLK_F_RO`), or `NoEnt` when none is attached. Lets
/// `dom0` detect a GUI workstation host (NVMe + `gui-rootfs`) without spawning a guest probe.
pub const HOST_BLK_GUI_INFO: u64 = 7;
/// `Hc::HostBlkIo` op: copy 128-byte [`AhciInfo`] into `buf_gpa` (`rsi`). Returns `1` when an
/// active AHCI SATA disk is bound, `0` when absent (still writes zeroed `AhciInfo` with
/// `present = 0`). Always callable even if no primary host block backend is active.
pub const HOST_BLK_AHCI_INFO: u64 = 8;
/// `Hc::HostBlkIo` op: write the 512-byte `HVOSAHCI` persistent disk header to LBA 0 of the
/// attached AHCI SATA disk, flush, verify readback, and unlock writes (`safe_ro = 0`). Requires
/// `rdx == HOST_BLK_AHCI_FORMAT_CONFIRM_MAGIC` and a 64-byte [`AhciFormatReq`] at `buf_gpa`
/// whose `confirm_magic`, `expected_port`, and `model_filter` match the live AHCI disk.
pub const HOST_BLK_AHCI_FORMAT: u64 = 9;
/// `Hc::HostBlkIo` op: toggle `safe_ro` on the attached AHCI SATA disk (`rdx = 1` enables
/// read-only safeguard; `rdx = 0` unlocks only if a valid `HVOSAHCI` header is present or
/// `r10 == HOST_BLK_UNSAFE_OVERRIDE_MAGIC`, else returns `Perm`).
pub const HOST_BLK_AHCI_SET_SAFE_RO: u64 = 10;
/// `Hc::HostBlkIo` op: list Limine `stage:` boot modules and persisted `HVOSCAT1` catalog entries
/// into [`ImgListResp`] at `buf_gpa` (`rsi`). Always succeeds with `0` even if no AHCI disk is
/// bound (reports `disk_sectors = 0` plus any staged modules).
pub const HOST_BLK_IMG_LIST: u64 = 11;
/// `Hc::HostBlkIo` op: import one `stage:<name>` Limine module (or all with `IMG_OP_ALL`) onto
/// the AHCI image pool in 128 KiB DMA chunks, flush, readback-verify FNV-1a64, and commit the
/// alternate `HVOSCAT1` A/B block. `rsi` = GPA of 80-byte [`ImgOpReq`]. Returns count imported.
pub const HOST_BLK_IMG_IMPORT: u64 = 12;
/// `Hc::HostBlkIo` op: stream back a catalog image in 128 KiB chunks and verify its FNV-1a64
/// digest against the catalog entry. `rsi` = GPA of [`ImgOpReq`]; optional `rdx` = GPA for
/// 72-byte [`ImgCatalogInfo`] output. Returns `0` on match, `-EFAULT` on hash mismatch.
pub const HOST_BLK_IMG_VERIFY: u64 = 13;
/// `Hc::HostBlkIo` op: on-disk 128 KiB chunked clone from `src` (`name`) to `dst` (`dst_name`),
/// flush, verify FNV-1a64, and commit `HVOSCAT1`. `rsi` = GPA of [`ImgOpReq`]. Returns `0`.
pub const HOST_BLK_IMG_CLONE: u64 = 14;
/// `Hc::HostBlkIo` op: clear `VALID` on a catalog image and commit `HVOSCAT1`. Requires
/// `req.confirm_magic == HOST_BLK_IMG_RM_CONFIRM_MAGIC`. `rsi` = GPA of [`ImgOpReq`]. Returns `0`.
pub const HOST_BLK_IMG_RM: u64 = 15;
/// `Hc::HostBlkIo` op: bind, clear, or query a kernel template-slot override (`gui0` / `deb0`)
/// pointing at an `HVOSCAT1` entry. `rsi` = GPA of [`ImgOpReq`] (`flags` selects slot via
/// `IMG_BIND_SLOT_GUI0`/`IMG_BIND_SLOT_DEB0` and optional `IMG_BIND_CLEAR`/`IMG_BIND_QUERY`;
/// `name` holds the target catalog entry name); optional `rdx` = GPA for [`ImgCatalogInfo`].
/// Returns the resolved sector count (`0` when cleared or unbound on query).
pub const HOST_BLK_IMG_BIND: u64 = 16;
/// `Hc::HostBlkIo` op: safely seed the pre-formatted ext4 CoW (`43000..47096`, 4096 sectors) and
/// `/home` (`47096..55288`, 8192 sectors) slices from `HVOSCAT1` (or `stage:`) entries. Requires
/// `safe_ro == 0` and `req.confirm_magic == HOST_BLK_SLICES_SEED_CONFIRM_MAGIC`. `rsi` = GPA of
/// [`ImgOpReq`] (`name` = CoW image, `dst_name` = `/home` image). Flushes with `FLUSH CACHE EXT`
/// and validates ext4 superblock magic (`0xEF53`) at offset `1024 + 56` plus readback FNV-1a64.
pub const HOST_BLK_SLICES_SEED: u64 = 17;
/// Confirmation magic (`"HVOSIMGR"`) required by `HOST_BLK_IMG_RM`.
pub const HOST_BLK_IMG_RM_CONFIRM_MAGIC: u64 = 0x4856_4F53_494D_4752;
/// Confirmation magic (`"HVOSSLIC"`) required by `HOST_BLK_SLICES_SEED`.
pub const HOST_BLK_SLICES_SEED_CONFIRM_MAGIC: u64 = 0x4856_4F53_534C_4943;
/// `HOST_BLK_IMG_BIND` slot selector in `ImgOpReq.flags`: `gui0` (`DISK_ATTACH_GUI_RO` arg=0).
pub const IMG_BIND_SLOT_GUI0: u32 = 0;
/// `HOST_BLK_IMG_BIND` slot selector in `ImgOpReq.flags`: `deb0` (`DISK_ATTACH_GUI_RO` arg=1).
pub const IMG_BIND_SLOT_DEB0: u32 = 1;
/// `HOST_BLK_IMG_BIND` flag bit: clear the explicit override for the selected slot (revert to auto).
pub const IMG_BIND_CLEAR: u32 = 1 << 8;
/// `HOST_BLK_IMG_BIND` flag bit: query the currently resolved catalog image for the selected slot.
pub const IMG_BIND_QUERY: u32 = 1 << 9;
/// `ImgOpReq.flags` bit 0: import/clone/attach read-only (`CAT_FLAG_RO`).
pub const IMG_OP_RO: u32 = 1 << 0;
/// `ImgOpReq.flags` bit 1: import/clone/attach writable (`CAT_FLAG_PERSIST`).
pub const IMG_OP_RW: u32 = 1 << 1;
/// `ImgOpReq.flags` bit 2: replace an existing catalog entry with the same name.
pub const IMG_OP_REPLACE: u32 = 1 << 2;
/// `ImgOpReq.flags` bit 3: import every staged `stage:` Limine module (`img-import --all`).
pub const IMG_OP_ALL: u32 = 1 << 3;
/// Maximum catalog/staged image name length in bytes.
pub const IMG_NAME_MAX: usize = 32;
/// Maximum staged `stage:` modules reported in [`ImgListResp`].
pub const IMG_STAGED_MAX: usize = 16;
/// Maximum `HVOSCAT1` catalog entries reported in [`ImgListResp`].
pub const IMG_CATALOG_MAX: usize = 31;
/// Status flag bit 0: active host block backend is bare-metal NVMe.
pub const HOST_BLK_FLAG_IS_NVME: u64 = 1 << 0;
/// Status flag bit 1: safe-probe guard is active (`safe_ro = true`, writes blocked with `-EPERM`).
pub const HOST_BLK_FLAG_SAFE_RO: u64 = 1 << 1;
/// Status flag bit 2: LBA 0 carries a valid hvOS signature header (`HVOSNVME` or `HVOSAHCI`).
pub const HOST_BLK_FLAG_HAS_MAGIC: u64 = 1 << 2;
/// Status flag bit 3: active host block backend is bare-metal AHCI (SATA).
pub const HOST_BLK_FLAG_IS_AHCI: u64 = 1 << 3;
/// Status flag bit 4: hard read-only lock (`hvos_safe_ro=1` on an unformatted drive).
pub const HOST_BLK_FLAG_HARD_LOCKED_RO: u64 = 1 << 4;
/// Confirmation magic (`\"HVOSNVME\"` big-endian) required by `HOST_BLK_NVME_FORMAT`.
pub const HOST_BLK_FORMAT_CONFIRM_MAGIC: u64 = 0x4856_4F53_4E56_4D45;
/// Confirmation magic (`\"HVOSAHCI\"` big-endian) required by `HOST_BLK_AHCI_FORMAT`.
pub const HOST_BLK_AHCI_FORMAT_CONFIRM_MAGIC: u64 = 0x4856_4F53_4148_4349;
/// Explicit override magic (`\"UNSAFENV\"` big-endian) for `--unsafe-nvme` unlock.
pub const HOST_BLK_UNSAFE_OVERRIDE_MAGIC: u64 = 0x554E_5341_4645_4E56;
/// 8-byte signature magic written at LBA 0 offset 0 by `nvme-format-hvos --confirm`.
pub const HVOS_NVME_MAGIC: [u8; 8] = *b"HVOSNVME";
/// 8-byte signature magic written at LBA 0 offset 0 by `ahci-format-hvos --confirm`.
pub const HVOS_AHCI_MAGIC: [u8; 8] = *b"HVOSAHCI";

/// Bare-metal AHCI controller and active SATA disk descriptor returned by `HOST_BLK_AHCI_INFO`
/// (128 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciInfo {
    /// `1` when an active SATA ATA disk was identified on an AHCI controller, `0` otherwise.
    pub present: u8,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    /// Active AHCI port index (`0..32`).
    pub port: u8,
    /// Valid ASCII byte length in `model`.
    pub model_len: u8,
    /// Valid ASCII byte length in `serial`.
    pub serial_len: u8,
    /// `1` when AHCI is the active `host_blk` persistence backend, `0` otherwise.
    pub active_backend: u8,
    pub vendor: u16,
    pub device: u16,
    /// AHCI `VS` register value (e.g. `0x0001_0301` for AHCI 1.3.1).
    pub version: u32,
    /// Physical base address of ABAR (BAR5).
    pub abar_phys: u64,
    /// Total 512-byte sectors reported by `IDENTIFY DEVICE`.
    pub sectors: u64,
    /// Safeguard status flags (`HOST_BLK_FLAG_IS_AHCI | SAFE_RO | HAS_MAGIC | HARD_LOCKED_RO`).
    pub safeguard_flags: u64,
    /// Trimmed ASCII model string from `IDENTIFY DEVICE`.
    pub model: [u8; 40],
    /// Trimmed ASCII serial string from `IDENTIFY DEVICE`.
    pub serial: [u8; 20],
    /// HBA `PI` (Ports Implemented) bitmask.
    pub ports_impl: u32,
    pub _reserved: [u8; 24],
}

impl Default for AhciInfo {
    fn default() -> Self {
        Self {
            present: 0,
            bus: 0,
            dev: 0,
            func: 0,
            port: 0,
            model_len: 0,
            serial_len: 0,
            active_backend: 0,
            vendor: 0,
            device: 0,
            version: 0,
            abar_phys: 0,
            sectors: 0,
            safeguard_flags: 0,
            model: [0; 40],
            serial: [0; 20],
            ports_impl: 0,
            _reserved: [0; 24],
        }
    }
}

/// Request structure passed in `buf_gpa` (`rsi`) to `HOST_BLK_AHCI_FORMAT` (64 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciFormatReq {
    /// Must equal [`HOST_BLK_AHCI_FORMAT_CONFIRM_MAGIC`].
    pub confirm_magic: u64,
    /// Expected AHCI port index (`0..32`), or `0xFF` to match any active port.
    pub expected_port: u8,
    /// Length of ASCII substring in `model_filter` (`0..=48`).
    pub model_filter_len: u8,
    pub _pad: [u8; 6],
    /// Optional ASCII substring that must appear in the drive's IDENTIFY model string.
    pub model_filter: [u8; 48],
}

impl Default for AhciFormatReq {
    fn default() -> Self {
        Self {
            confirm_magic: 0,
            expected_port: 0xFF,
            model_filter_len: 0,
            _pad: [0; 6],
            model_filter: [0; 48],
        }
    }
}
/// Most sectors one `HOST_BLK_READ` / `HOST_BLK_WRITE` moves.
pub const HOST_BLK_MAX_SECTORS: u64 = 8;

/// Request structure for `HOST_BLK_IMG_{IMPORT,VERIFY,CLONE,RM}` and `DISK_ATTACH_CATALOG_IMG`
/// (80 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImgOpReq {
    /// Source or target image name (NUL-padded ASCII, 1..=32 bytes).
    pub name: [u8; IMG_NAME_MAX],
    /// Destination image name for `HOST_BLK_IMG_CLONE` (NUL-padded ASCII).
    pub dst_name: [u8; IMG_NAME_MAX],
    /// Operation option flags (`IMG_OP_RO`, `IMG_OP_RW`, `IMG_OP_REPLACE`, `IMG_OP_ALL`).
    pub flags: u32,
    pub _pad: u32,
    /// Confirmation magic for destructive operations (`HOST_BLK_IMG_RM_CONFIRM_MAGIC`).
    pub confirm_magic: u64,
}

/// One staged `stage:<name>` Limine boot module descriptor inside [`ImgListResp`] (40 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImgStagedInfo {
    pub name: [u8; IMG_NAME_MAX],
    pub byte_size: u64,
}

/// One persisted `HVOSCAT1` catalog entry descriptor inside [`ImgListResp`] (72 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImgCatalogInfo {
    pub name: [u8; IMG_NAME_MAX],
    pub start_lba: u64,
    pub sector_count: u64,
    pub byte_size: u64,
    pub fnv1a64: u64,
    pub flags: u32,
    pub _pad: u32,
}

/// Snapshot returned by `HOST_BLK_IMG_LIST` (2928 bytes, fits in one 4 KiB staging page).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImgListResp {
    pub staged_count: u32,
    pub catalog_count: u32,
    pub generation: u64,
    pub pool_start_lba: u64,
    pub next_free_lba: u64,
    pub disk_sectors: u64,
    pub free_sectors: u64,
    /// Active A/B copy slot (`0 = none/empty, 1 = A, 2 = B`).
    pub active_slot: u32,
    /// `1` when one A/B copy was corrupt and loading fell back to the other valid copy.
    pub fallback_used: u32,
    pub staged: [ImgStagedInfo; IMG_STAGED_MAX],
    pub entries: [ImgCatalogInfo; IMG_CATALOG_MAX],
}

impl Default for ImgListResp {
    fn default() -> Self {
        Self {
            staged_count: 0,
            catalog_count: 0,
            generation: 0,
            pool_start_lba: 0,
            next_free_lba: 0,
            disk_sectors: 0,
            free_sectors: 0,
            active_slot: 0,
            fallback_used: 0,
            staged: [ImgStagedInfo::default(); IMG_STAGED_MAX],
            entries: [ImgCatalogInfo::default(); IMG_CATALOG_MAX],
        }
    }
}
/// Largest Ethernet frame `Hc::DomNetIo` moves.
pub const NET_FRAME_MAX: usize = 1518;

/// `Hc::DomNetIo` `NET_STATS` result (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetStats {
    pub tx_frames: u64,
    pub rx_frames: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub rx_dropped: u32,
    pub tx_dropped: u32,
    /// Frames waiting for `NET_TX_POP`.
    pub tx_queued: u32,
    /// Injected frames the guest has not received yet.
    pub rx_queued: u32,
    /// virtio `device_status` (bit 2 = DRIVER_OK: the guest driver is running).
    pub status: u32,
    /// The domain's MAC, `52:54:00:12:34:<dom_id>`.
    pub mac: [u8; 6],
    pub _pad: [u8; 6],
}

/// Domain id meaning \"no focused domain\" (input is not focus-gated).
pub const FOCUS_NONE: u32 = u32::MAX;

/// `GrantOffer` flag: the grantee may map the page read-write (otherwise read-only).
pub const GRANT_FLAG_WRITE: u64 = 1 << 0;

/// Request struct for `Hc::GrantMap` (read from the caller's memory at `rdi`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantMapReq {
    pub owner_domid: u32,
    pub grant_ref: u32,
    pub local_gpa: u64,
}

/// Pure, `no_std` SHA-256 (FIPS 180-4) digest over a byte slice, shared by the kernel diode and
/// `dom0` so both compute identical digests for end-to-end verification (card 37.2). No heap,
/// no external crates; the 64-entry message schedule is a stack-local array.
pub fn sha256(input: &[u8]) -> [u8; DIODE_SHA256_LEN] {
    let mut st = Sha256::new();
    st.update(input);
    st.finalize()
}

/// Streaming SHA-256 state.
#[derive(Clone, Copy)]
pub struct Sha256 {
    h: [u32; 8],
    len_bytes: u64,
    block: [u8; 64],
    block_len: usize,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    /// Initial hash state (FIPS 180-4 §5.3.3).
    pub const fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            len_bytes: 0,
            block: [0u8; 64],
            block_len: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let j = i * 4;
            w[i] = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h2) = (
            self.h[0], self.h[1], self.h[2], self.h[3], self.h[4], self.h[5], self.h[6], self.h[7],
        );
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h2
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h2 = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(h2);
    }

    /// Feed arbitrary bytes into the digest.
    pub fn update(&mut self, mut data: &[u8]) {
        self.len_bytes = self.len_bytes.wrapping_add(data.len() as u64);
        if self.block_len > 0 {
            let take = (64 - self.block_len).min(data.len());
            self.block[self.block_len..self.block_len + take].copy_from_slice(&data[..take]);
            self.block_len += take;
            data = &data[take..];
            if self.block_len == 64 {
                let block = self.block;
                self.compress(&block);
                self.block_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.block[..data.len()].copy_from_slice(data);
            self.block_len = data.len();
        }
    }

    /// Finish and return the 32-byte digest.
    pub fn finalize(&mut self) -> [u8; DIODE_SHA256_LEN] {
        let bit_len = self.len_bytes.wrapping_mul(8);
        self.update(&[0x80]);
        // Pad with zeros until we have 8 bytes left for the length field.
        while self.block_len != 56 {
            self.update(&[0x00]);
        }
        self.update(&bit_len.to_be_bytes());
        debug_assert_eq!(self.block_len, 0);
        let mut out = [0u8; DIODE_SHA256_LEN];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
mod grant_tests {
    use super::*;

    #[test]
    fn grant_hypercall_numbers() {
        assert_eq!(Hc::from_u64(22), Some(Hc::GrantOffer));
        assert_eq!(Hc::from_u64(23), Some(Hc::GrantMap));
        assert_eq!(Hc::from_u64(24), Some(Hc::GrantUnmap));
        assert_eq!(Hc::from_u64(25), Some(Hc::GrantRevoke));
        assert_eq!(Hc::from_u64(26), None);
    }

    #[test]
    fn grant_map_req_layout() {
        assert_eq!(core::mem::size_of::<GrantMapReq>(), 16);
        assert_eq!(core::mem::align_of::<GrantMapReq>(), 8);
        assert_eq!(GRANT_FLAG_WRITE, 1);
    }
}

/// Request struct for `Hc::EventBind` (read from the caller's memory at `rdi`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventBindReq {
    pub peer_domid: u32,
    pub vector: u8,
    pub _pad: [u8; 3],
}

#[cfg(test)]
mod event_tests {
    use super::*;

    #[test]
    fn event_hypercall_numbers() {
        assert_eq!(Hc::from_u64(27), Some(Hc::EventBind));
        assert_eq!(Hc::from_u64(28), Some(Hc::EventSend));
        assert_eq!(Hc::from_u64(29), Some(Hc::VirqInject));
    }

    #[test]
    fn event_bind_req_layout() {
        assert_eq!(core::mem::size_of::<EventBindReq>(), 8);
    }
}

/// Request struct for `Hc::DomLoadLinux` (read from the caller's memory at `rdi`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinuxLoadReq {
    pub dom_id: u32,
    /// Virtio-blk capacity in MiB (card 19.0). `0`: capacity = `disk_len`. Otherwise the disk is
    /// `disk_cap_mib` MiB: `disk_len` bytes are copied to its start and the rest reads as zeroes,
    /// so a mostly-empty image can be embedded trimmed (must be `>= disk_len`, at most 32).
    pub disk_cap_mib: u32,
    pub bzimage_gpa: u64,
    pub bzimage_len: u64,
    pub initrd_gpa: u64,
    pub initrd_len: u64,
    pub cmdline_gpa: u64,
    pub cmdline_len: u64,
    /// Optional read-only disk image served by the guest's virtio-blk (`disk_len == 0`: none).
    pub disk_gpa: u64,
    pub disk_len: u64,
}

/// `Hc::DomSmpRun` (`rdi`) operation: submit a built `Ready` domain (`rsi = dom_id`) to the SMP
/// ready queue so an idle Application Processor runs it concurrently.
pub const SMP_RUN_SUBMIT: u64 = 0;
/// `Hc::DomSmpRun` (`rdi`) operation: poll whether a submitted domain (`rsi = dom_id`) has
/// finished; returns `Err(Busy)` while running, or `Ok(last_apic_id)` once complete.
pub const SMP_RUN_POLL: u64 = 1;
/// `Hc::DomSmpRun` (`rdi`) operation: submit a built `Ready` domain (`rsi = dom_id`) to run one
/// preemption-budgeted slice (`UNPAUSE_PREEMPT_BUDGET`) on an idle AP concurrently.
pub const SMP_RUN_SUBMIT_SLICE: u64 = 2;

/// Per-domain capability bitflags (`DomCaps`, card 27.0).
pub const CAP_NET_WAN: u64 = 1 << 0;
pub const CAP_NET_PEER: u64 = 1 << 1;
pub const CAP_CLIPBOARD_OUT: u64 = 1 << 2;
pub const CAP_CLIPBOARD_IN: u64 = 1 << 3;
pub const CAP_FILE_XFER: u64 = 1 << 4;
pub const CAP_GRANT_OFFER: u64 = 1 << 5;
/// Delegated host NIC driver capability (`Hc::HostNetIo`, card 29.0); excluded from `CAP_ALL`
/// and granted explicitly by `dom0` to `sys-net`.
pub const CAP_NET_DRV: u64 = 1 << 6;
/// Template/CoW management capability (`Hc::DomTemplateOp`, card 41.0): a non-`dom0` domain
/// holding it may bind/query/reset its own template slices. Excluded from `CAP_ALL`.
pub const CAP_DOM_MANAGE: u64 = 1 << 7;
pub const CAP_ALL: u64 = 0x3F;

/// `Hc::DomSetCaps` (`rdi`) op: set domain `rsi`'s capability mask to `rdx & CAP_ALL`.
pub const CAPS_SET: u64 = 0;
/// `Hc::DomSetCaps` (`rdi`) op: query domain `rsi`'s capability mask.
pub const CAPS_GET: u64 = 1;
/// `Hc::DomSetCaps` (`rdi`) op: copy security audit ring entries into `dom0` buffer GPA `rdx`.
pub const CAPS_AUDIT_READ: u64 = 2;
/// `Hc::DomSetCaps` (`rdi`) op: clear the kernel security audit ring buffer.
pub const CAPS_AUDIT_CLEAR: u64 = 3;
/// `Hc::DomSetCaps` (`rdi`) op (card 43.1): append a firewall egress denial to the kernel
/// security audit ring. `rsi` = source domain id (recorded as `dom_id`), `rdx` = `op_code`
/// (`FW_AUDIT_DENY`), `r10` = packed packet metadata (`dst_ip << 32 | zone << 24 | proto << 16 | port`).
pub const CAPS_AUDIT_LOG: u64 = 4;

/// Maximum number of entries retained in the kernel security audit ring buffer.
pub const SEC_AUDIT_MAX: usize = 64;

/// One security audit record written on capability/policy denial (32 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecAuditEntry {
    pub seq: u64,
    pub tsc: u64,
    pub dom_id: u32,
    pub op_code: u32,
    pub missing_cap: u64,
}

/// Maximum clipboard payload size in bytes (4 KiB).
pub const CLIPBOARD_MAX: usize = 4096;
/// `Hc::DomClipboard` (`rdi`) op: pull domain `rsi`'s staged `clip_out` buffer into `dom0` GPA
/// `rdx` (checking `CAP_CLIPBOARD_OUT`). Returns byte count copied.
pub const CLIP_PULL: u64 = 0;
/// `Hc::DomClipboard` (`rdi`) op: push `r10` bytes from `dom0` GPA `rdx` into domain `rsi`'s
/// `clip_in` buffer (checking `CAP_CLIPBOARD_IN`). Returns byte count pushed.
pub const CLIP_PUSH: u64 = 1;
/// `Hc::DomClipboard` (`rdi`) op: update the status bar `[CLIP: dom<rsi> <rdx>B]` indicator
/// (`rdx = 0` clears the indicator; `rsi = CLIP_BAR_CLEARED, rdx = 0` flashes `[CLIP: CLEARED]`).
pub const CLIP_BAR_SET: u64 = 2;
/// `Hc::DomClipboard` (`rdi`) op (Batch 53): signal domain `rsi`'s guest X11 clipboard bridge
/// (`hvos-xclip` on vsock port 1235) to grab `CLIPBOARD`/`PRIMARY` and push via `PUT64`.
/// Returns `1` if a listener was signaled, `0` otherwise.
pub const CLIP_REQ_PULL: u64 = 3;
/// `Hc::DomClipboard` (`rdi`) op (Batch 53): signal domain `rsi`'s guest X11 clipboard bridge
/// to pull `clip_in` via `GET64` and load it into X11 `CLIPBOARD`. Returns `1` if signaled, `0` otherwise.
pub const CLIP_REQ_PUSH: u64 = 4;
/// `Hc::DomClipboard` (`rdi`) op (Batch 53): poll whether domain `rsi` completed the pending
/// `CLIP_REQ_PULL` grab (`1` = ready, `0` = pending).
pub const CLIP_POLL_READY: u64 = 5;
/// Sentinel `src_id` for `CLIP_BAR_SET` with `bytes = 0` to flash `[CLIP: CLEARED]` (Batch 53).
pub const CLIP_BAR_CLEARED: u64 = 0xFFFF_FFFF;
/// Flag bit in `CLIP_OP_PASTE` `r10` (Batch 53): keep the global clipboard latched after paste
/// so multi-tab pastes work without re-latching until `Ctrl+Shift+X` / `clipboard wipe`.
pub const CLIP_PASTE_KEEP: u64 = 1 << 49;

/// Maximum `dom0`-brokered file transfer payload size (32 KiB, fits in `DIRTYMAP_GPA`).
pub const FILE_XFER_MAX: usize = 32768;
/// `Hc::DomFileXfer` (`rdi`) op: pull domain `rsi`'s staged `xfer_out` buffer into `dom0` GPA `rdx`
/// (checking `CAP_FILE_XFER`). Returns byte count copied.
pub const XFER_PULL: u64 = 0;
/// `Hc::DomFileXfer` (`rdi`) op: push `r10` bytes from `dom0` GPA `rdx` into domain `rsi`'s
/// `xfer_in` buffer (checking `CAP_FILE_XFER`). Returns byte count pushed.
pub const XFER_PUSH: u64 = 1;
/// `Hc::DomFileXfer` (`rdi`) op: record a `qrexec` policy denial for source domain `rsi` in
/// the kernel security audit ring.
pub const XFER_AUDIT_POLICY: u64 = 2;

/// Maximum number of virtual CPUs supported per domain (card 31.0).
pub const MAX_VCPUS_PER_DOM: u32 = 4;

/// Per-vCPU lifecycle states reported by `Hc::DomSetVcpus` (`VCPU_OP_QUERY`).
pub const VCPU_STATE_OFFLINE: u32 = 0;
pub const VCPU_STATE_RUNNABLE: u32 = 1;
pub const VCPU_STATE_WAIT_SIPI: u32 = 2;
pub const VCPU_STATE_HALTED: u32 = 3;
pub const VCPU_STATE_DEAD: u32 = 4;

/// `Hc::DomSetVcpus` (`rdi`) op: configure domain `rsi` to have `rdx` vCPUs
/// (`1..=MAX_VCPUS_PER_DOM`), allocating dedicated 4 KiB VMCB frames for APs (`1..N-1`)
/// initialized in `VCPU_STATE_WAIT_SIPI`. Returns the configured vCPU count.
pub const VCPU_OP_SET_COUNT: u64 = 0;
/// `Hc::DomSetVcpus` (`rdi`) op: query vCPU `rdx` (`0..nr_vcpus`) of domain `rsi`.
/// If `r10 != 0`, writes a `VcpuInfo` struct (32 bytes) to `dom0` GPA `r10`.
/// Returns the vCPU's `VCPU_STATE_*`.
pub const VCPU_OP_QUERY: u64 = 1;
/// `Hc::DomSetVcpus` (`rdi`) op: copy the guest ACPI MADT table from guest GPA
/// `0xE0200` (`ACPI_BASE_GPA + MADT_OFF`) of domain `rsi` into `dom0` GPA `rdx`
/// (up to `r10` bytes). Returns the MADT byte length.
pub const VCPU_OP_READ_MADT: u64 = 2;

/// Per-vCPU metadata returned by `Hc::DomSetVcpus` (`VCPU_OP_QUERY`, 32 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VcpuInfo {
    pub vcpu_id: u32,
    pub apic_id: u32,
    pub state: u32,
    pub nr_vcpus: u32,
    pub vmcb_pa: u64,
    pub rip: u64,
}

/// `virtio-snd` PCM stream & TX ring statistics returned by `SND_STATS` (40 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SndStats {
    pub total_tx_bytes: u64,
    pub total_tx_frames: u64,
    pub nonzero_samples: u64,
    pub buffered_bytes: u32,
    pub state: u32,
    pub rate_hz: u32,
    pub channels: u32,
}

/// Focus-gated host audio sink statistics returned by `SND_PUMP` (48 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostAudioStats {
    pub focused_bytes: u64,
    pub focused_nonzero: u64,
    pub muted_bg_bytes: u64,
    pub muted_bg_samples: u64,
    pub dma_submits: u64,
    pub backend: u32,
    pub focused_dom: u32,
}

/// Clipboard operation opcodes for `Hc::DomClipboardOp`.
/// `rdi` = op (`ClipboardOp`), `rsi` = src/dst dom_id, `rdx` = buffer GPA, `r10` = len/flags.
pub const CLIP_OP_COPY: u64 = ClipboardOp::ClipboardCopy as u64;
pub const CLIP_OP_LATCH: u64 = ClipboardOp::ClipboardLatch as u64;
pub const CLIP_OP_PASTE: u64 = ClipboardOp::ClipboardPaste as u64;
pub const CLIP_OP_WIPE: u64 = ClipboardOp::ClipboardWipe as u64;
pub const CLIP_OP_STATS: u64 = ClipboardOp::ClipboardStats as u64;

/// Maximum clipboard staging buffer size (64 KiB).
pub const CLIPBOARD_STAGING_MAX: usize = 65536;

/// Trust zone enumeration for clipboard ACLs.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustZone {
    Work = 0,
    Vault = 1,
    Disposable = 2,
    Dev = 3,
}

/// Clipboard policy token for single-use paste (src_zone -> dst_zone).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipboardToken {
    pub src_zone: u8,
    pub dst_zone: u8,
    pub used: u8,
    pub _pad: u8,
    pub src_dom_id: u32,
    pub dst_dom_id: u32,
}

/// Clipboard stats returned by `CLIP_OP_STATS` (48 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipboardStats {
    pub byte_len: u32,
    pub src_dom_id: u32,
    pub src_zone: u8,
    pub latch_count: u32,
    pub paste_count: u32,
    pub deny_count: u32,
    pub _pad: [u8; 24],
}

/// Clipboard ACL flag: allow downgrade/upgrade (Disposable -> Vault).
pub const CLIPBOARD_ALLOW_DOWNGRADE_UPGRADE: u64 = 1 << 0;

#[cfg(test)]
mod linux_abi_tests {
    use super::*;

    #[test]
    fn dom_load_linux_number() {
        assert_eq!(Hc::from_u64(30), Some(Hc::DomLoadLinux));
        assert_eq!(Hc::DomLoadLinux as u64, 30);
    }

    #[test]
    fn dom_console_input_number() {
        assert_eq!(Hc::from_u64(32), Some(Hc::DomConsoleInput));
        assert_eq!(Hc::DomConsoleInput as u64, 32);
    }

    #[test]
    fn dom_set_viewport_number() {
        assert_eq!(Hc::from_u64(33), Some(Hc::DomSetViewport));
        assert_eq!(Hc::DomSetViewport as u64, 33);
        assert_eq!(Hc::from_u64(39), Some(Hc::DomSetDisk));
        assert_eq!(Hc::DomSetDisk as u64, 39);
        assert_eq!(Hc::from_u64(38), Some(Hc::HostBlkIo));
        assert_eq!(Hc::HostBlkIo as u64, 38);
        assert_eq!(Hc::from_u64(40), Some(Hc::DomGpuMode));
        assert_eq!(Hc::DomGpuMode as u64, 40);
        assert_eq!(Hc::from_u64(41), Some(Hc::SmpInfo));
        assert_eq!(Hc::SmpInfo as u64, 41);
        assert_eq!(Hc::from_u64(42), Some(Hc::DomSmpRun));
        assert_eq!(Hc::DomSmpRun as u64, 42);
        assert_eq!(Hc::from_u64(43), Some(Hc::DomSetCaps));
        assert_eq!(Hc::DomSetCaps as u64, 43);
        assert_eq!(Hc::from_u64(44), Some(Hc::DomClipboard));
        assert_eq!(Hc::DomClipboard as u64, 44);
        assert_eq!(Hc::from_u64(45), Some(Hc::DomFileXfer));
        assert_eq!(Hc::DomFileXfer as u64, 45);
        assert_eq!(Hc::from_u64(46), Some(Hc::DomSetVcpus));
        assert_eq!(Hc::DomSetVcpus as u64, 46);
        assert_eq!(Hc::from_u64(47), Some(Hc::DomClipboardOp));
        assert_eq!(Hc::DomClipboardOp as u64, 47);
        assert_eq!(Hc::from_u64(48), Some(Hc::DomFileDiodeOp));
        assert_eq!(Hc::DomFileDiodeOp as u64, 48);
        assert_eq!(Hc::from_u64(49), Some(Hc::DomSnapshotOp));
        assert_eq!(Hc::DomSnapshotOp as u64, 49);
        assert_eq!(Hc::from_u64(50), Some(Hc::DomPkgOp));
        assert_eq!(Hc::from_u64(51), Some(Hc::DomTemplateOp));
        assert_eq!(Hc::from_u64(52), Some(Hc::DomUsbOp));
        assert_eq!(Hc::from_u64(53), Some(Hc::NetAttach));
        assert_eq!(Hc::NetAttach as u64, 53);
        assert_eq!(Hc::from_u64(54), None);
        assert_eq!(SND_ATTACH, 10);
        assert_eq!(SND_STATS, 11);
        assert_eq!(SND_DRAIN, 12);
        assert_eq!(SND_PUMP, 13);
        assert_eq!(AUDIO_MIX_OP, 16);
        assert_eq!(AUDIO_MIX_OP_QUERY, 0);
        assert_eq!(AUDIO_MIX_OP_SET_MUTE, 1);
        assert_eq!(AUDIO_MIX_OP_TOGGLE_MUTE, 2);
        assert_eq!(core::mem::size_of::<SndStats>(), 40);
        assert_eq!(core::mem::size_of::<HostAudioStats>(), 48);
        assert_eq!(core::mem::size_of::<AudioMixerStats>(), 32);
        assert_eq!(core::mem::size_of::<VcpuInfo>(), 32);
        assert_eq!(core::mem::size_of::<SecAuditEntry>(), 32);
        assert_eq!(core::mem::size_of::<ViewportReq>(), 24);
        assert_eq!(core::mem::size_of::<TabPillReq>(), 24);
        assert_eq!(core::mem::size_of::<TabBarReq>(), 112);
        assert_eq!(FOCUS_BLIT_SURFACE, 9);
        assert_eq!(FOCUS_PERF_STATS, 10);
        assert_eq!(FOCUS_DRAW_LAUNCHER, 11);
        assert_eq!(FOCUS_HW_INFO, 12);
        assert_eq!(FOCUS_HW_REPORT, 13);
        assert_eq!(FOCUS_TRACE_DUMP, 14);
        assert_eq!(FOCUS_TRACE_CLEAR, 15);
        assert_eq!(FOCUS_DRAW_SPLASH, 16);
        assert_eq!(FOCUS_BLIT_RECT, 17);
        assert_eq!(FOCUS_TAKE_DIRTY_RECT, 18);
        assert_eq!(FOCUS_SET_FB_SCALE, 19);
        assert_eq!(core::mem::size_of::<FocusBlitRect>(), 28);
        assert_eq!(core::mem::size_of::<DirtyBounds>(), 24);
        assert_eq!(core::mem::size_of::<PerfStats>(), 72);
        assert_eq!(core::mem::size_of::<HwInfo>(), 64);
        assert_eq!(core::mem::size_of::<HwReport>(), 128);
        assert_eq!(core::mem::size_of::<AhciInfo>(), 128);
        assert_eq!(core::mem::size_of::<AhciFormatReq>(), 64);
        assert_eq!(HOST_BLK_AHCI_INFO, 8);
        assert_eq!(HOST_BLK_AHCI_FORMAT, 9);
        assert_eq!(HOST_BLK_AHCI_SET_SAFE_RO, 10);
        assert_eq!(HOST_BLK_FLAG_IS_AHCI, 1 << 3);
        assert_eq!(HOST_BLK_FLAG_HARD_LOCKED_RO, 1 << 4);
        assert_eq!(HOST_BLK_IMG_LIST, 11);
        assert_eq!(HOST_BLK_IMG_IMPORT, 12);
        assert_eq!(HOST_BLK_IMG_VERIFY, 13);
        assert_eq!(HOST_BLK_IMG_CLONE, 14);
        assert_eq!(HOST_BLK_IMG_RM, 15);
        assert_eq!(HOST_BLK_IMG_BIND, 16);
        assert_eq!(HOST_BLK_SLICES_SEED, 17);
        assert_eq!(DISK_ATTACH_CATALOG_IMG, 28);
        assert_eq!(core::mem::size_of::<ImgOpReq>(), 80);
        assert_eq!(core::mem::size_of::<ImgStagedInfo>(), 40);
        assert_eq!(core::mem::size_of::<ImgCatalogInfo>(), 72);
        assert_eq!(core::mem::size_of::<ImgListResp>(), 2928);
        assert!(core::mem::size_of::<ImgListResp>() <= 4096);
        // TraceEvent tests (card 36.0)
        assert_eq!(core::mem::size_of::<TraceEvent>(), 24);
        assert_eq!(core::mem::align_of::<TraceEvent>(), 8);
        assert_eq!(TRACE_VMEXIT, 1);
        assert_eq!(TRACE_HYPERCALL, 2);
        assert_eq!(TRACE_VIRTIO_SND_TX, 3);
        assert_eq!(TRACE_SND_PUMP, 4);
        assert_eq!(TRACE_GPU_BLIT, 5);
        assert_eq!(TRACE_IRQ_INJECT, 6);
        assert_eq!(TRACE_FAULT, 7);
        assert_eq!(TRACE_CLIPBOARD, 8);
        assert_eq!(TRACE_DIODE, 9);
        assert_eq!(VPN_AUDIT_UP, 0x4520);
        assert_eq!(VPN_AUDIT_DOWN, 0x4521);
        assert_eq!(QREXEC_AUDIT_CLIP_COPY, 0x5001);
        assert_eq!(QREXEC_AUDIT_CLIP_PASTE, 0x5002);
        assert_eq!(QREXEC_AUDIT_CLIP_DENY, 0x5003);
        assert_eq!(QREXEC_AUDIT_FILE_COPY, 0x5010);
        assert_eq!(QREXEC_AUDIT_FILE_DENY, 0x5011);
        assert_eq!(CLIP_REQ_PULL, 3);
        assert_eq!(CLIP_REQ_PUSH, 4);
        assert_eq!(CLIP_POLL_READY, 5);
        assert_eq!(CLIP_BAR_CLEARED, 0xFFFF_FFFF);
        assert_eq!(CLIP_PASTE_KEEP, 1 << 49);
        assert_eq!(unpack_qrexec_audit(pack_qrexec_audit(0, 14, 8)), (0, 14, 8));
        let packed = pack_qrexec_audit(2, 5, 65_536);
        assert_eq!(unpack_qrexec_audit(packed), (2, 5, 65_536));
        let legacy = pack_tab_hud(2, 1024, true);
        assert_eq!(unpack_tab_hud(legacy), Some((2, 1024, true)));
        assert_eq!(unpack_tab_hud_comp(legacy), None);
        let full = pack_tab_hud_comp(4, 512, false, true, true, false, true, false);
        assert_eq!(unpack_tab_hud(full), Some((4, 512, false)));
        assert_eq!(
            unpack_tab_hud_comp(full),
            Some((true, true, false, true, false))
        );
    }

    #[test]
    fn dom_set_focus_number() {
        assert_eq!(Hc::from_u64(34), Some(Hc::DomSetFocus));
        assert_eq!(Hc::DomSetFocus as u64, 34);
    }

    #[test]
    fn dom_send_input_number() {
        assert_eq!(Hc::from_u64(35), Some(Hc::DomSendInput));
        assert_eq!(Hc::DomSendInput as u64, 35);
        assert_eq!(Hc::from_u64(36), Some(Hc::DomNetIo));
        assert_eq!(Hc::DomNetIo as u64, 36);
        assert_eq!(Hc::from_u64(37), Some(Hc::HostNetIo));
        assert_eq!(Hc::HostNetIo as u64, 37);
        assert_eq!(Hc::from_u64(38), Some(Hc::HostBlkIo));
        assert_eq!(Hc::HostBlkIo as u64, 38);
        assert_eq!(Hc::from_u64(46), Some(Hc::DomSetVcpus));
        assert_eq!(Hc::from_u64(47), Some(Hc::DomClipboardOp));
        assert_eq!(Hc::from_u64(48), Some(Hc::DomFileDiodeOp));
        assert_eq!(Hc::from_u64(49), Some(Hc::DomSnapshotOp));
        assert_eq!(Hc::DomSnapshotOp as u64, 49);
        assert_eq!(Hc::from_u64(52), Some(Hc::DomUsbOp));
        assert_eq!(Hc::from_u64(53), Some(Hc::NetAttach));
        assert_eq!(Hc::from_u64(54), None);
    }

    #[test]
    fn linux_load_req_layout() {
        assert_eq!(core::mem::size_of::<LinuxLoadReq>(), 72);
        assert_eq!(core::mem::size_of::<NetStats>(), 64);
    }

    #[test]
    fn tab_hud_telemetry_pack_unpack() {
        assert_eq!(unpack_tab_hud(0), None);
        let on = pack_tab_hud(2, 1448, true);
        assert_eq!(unpack_tab_hud(on), Some((2, 1448, true)));
        let mute = pack_tab_hud(1, 512, false);
        assert_eq!(unpack_tab_hud(mute), Some((1, 512, false)));
    }

    #[test]
    fn clipboard_op_numbers() {
        assert_eq!(ClipboardOp::from_u64(0), Some(ClipboardOp::ClipboardCopy));
        assert_eq!(ClipboardOp::from_u64(1), Some(ClipboardOp::ClipboardLatch));
        assert_eq!(ClipboardOp::from_u64(2), Some(ClipboardOp::ClipboardPaste));
        assert_eq!(ClipboardOp::from_u64(3), Some(ClipboardOp::ClipboardWipe));
        assert_eq!(ClipboardOp::from_u64(4), Some(ClipboardOp::ClipboardStats));
        assert_eq!(ClipboardOp::from_u64(5), None);
        assert_eq!(ClipboardOp::ClipboardCopy as u64, 0);
        assert_eq!(ClipboardOp::ClipboardLatch as u64, 1);
        assert_eq!(ClipboardOp::ClipboardPaste as u64, 2);
        assert_eq!(ClipboardOp::ClipboardWipe as u64, 3);
        assert_eq!(ClipboardOp::ClipboardStats as u64, 4);
    }

    #[test]
    fn clipboard_structs_layout() {
        assert_eq!(core::mem::size_of::<ClipboardToken>(), 12);
        assert_eq!(core::mem::align_of::<ClipboardToken>(), 4);
        assert_eq!(core::mem::size_of::<ClipboardStats>(), 48);
        assert_eq!(core::mem::align_of::<ClipboardStats>(), 4);
        assert_eq!(CLIPBOARD_STAGING_MAX, 65536);
        assert_eq!(CLIPBOARD_ALLOW_DOWNGRADE_UPGRADE, 1);
    }

    #[test]
    fn diode_op_numbers() {
        assert_eq!(FileDiodeOp::from_u64(0), Some(FileDiodeOp::DiodeStage));
        assert_eq!(FileDiodeOp::from_u64(1), Some(FileDiodeOp::DiodeAuthorize));
        assert_eq!(FileDiodeOp::from_u64(2), Some(FileDiodeOp::DiodeReceive));
        assert_eq!(FileDiodeOp::from_u64(3), Some(FileDiodeOp::DiodeWipe));
        assert_eq!(FileDiodeOp::from_u64(4), Some(FileDiodeOp::DiodeStats));
        assert_eq!(FileDiodeOp::from_u64(5), None);
        assert_eq!(FileDiodeOp::DiodeStage as u64, 0);
        assert_eq!(FileDiodeOp::DiodeAuthorize as u64, 1);
        assert_eq!(FileDiodeOp::DiodeReceive as u64, 2);
        assert_eq!(FileDiodeOp::DiodeWipe as u64, 3);
        assert_eq!(FileDiodeOp::DiodeStats as u64, 4);
        assert_eq!(Hc::from_u64(48), Some(Hc::DomFileDiodeOp));
        assert_eq!(Hc::DomFileDiodeOp as u64, 48);
        assert_eq!(TRACE_DIODE, 9);
    }

    #[test]
    fn diode_structs_layout() {
        assert_eq!(DIODE_STAGING_MAX, 262_144);
        assert_eq!(DIODE_FILENAME_MAX, 127);
        assert_eq!(DIODE_SHA256_LEN, 32);
        assert_eq!(core::mem::size_of::<DiodeStats>(), 60);
        assert_eq!(core::mem::align_of::<DiodeStats>(), 4);
        assert_eq!(DIODE_ALLOW_DISPOSABLE_TO_VAULT, 1);
        // DiodeStageReq: src_dom_id(4)+src_zone(1)+pad(3)+dst_dom_id(4)+dst_zone(1)+pad(7)
        // +flags(8)+payload_gpa(8)+payload_len(8)+filename(127) = 168 (8-aligned tail padding).
        assert_eq!(core::mem::size_of::<DiodeStageReq>(), 168);
        assert_eq!(core::mem::align_of::<DiodeStageReq>(), 8);
    }

    #[test]
    fn trust_zone_order() {
        assert_eq!(TrustZone::Work as u8, 0);
        assert_eq!(TrustZone::Vault as u8, 1);
        assert_eq!(TrustZone::Disposable as u8, 2);
        assert_eq!(TrustZone::Dev as u8, 3);
    }

    #[test]
    fn snapshot_op_numbers() {
        assert_eq!(SnapshotOp::from_u64(0), Some(SnapshotOp::SnapQuiesce));
        assert_eq!(SnapshotOp::from_u64(1), Some(SnapshotOp::SnapResume));
        assert_eq!(SnapshotOp::from_u64(2), Some(SnapshotOp::SnapCapture));
        assert_eq!(SnapshotOp::from_u64(3), Some(SnapshotOp::SnapRestore));
        assert_eq!(SnapshotOp::from_u64(4), Some(SnapshotOp::SnapDirtyArm));
        assert_eq!(SnapshotOp::from_u64(5), Some(SnapshotOp::SnapDirtySync));
        assert_eq!(SnapshotOp::from_u64(6), None);
        assert_eq!(SnapshotOp::SnapQuiesce as u64, 0);
        assert_eq!(SnapshotOp::SnapResume as u64, 1);
        assert_eq!(SnapshotOp::SnapCapture as u64, 2);
        assert_eq!(SnapshotOp::SnapRestore as u64, 3);
        assert_eq!(SnapshotOp::SnapDirtyArm as u64, 4);
        assert_eq!(SnapshotOp::SnapDirtySync as u64, 5);
        assert_eq!(SNAP_QUIESCE, 0);
        assert_eq!(SNAP_RESUME, 1);
        assert_eq!(SNAP_CAPTURE, 2);
        assert_eq!(SNAP_RESTORE, 3);
        assert_eq!(SNAP_DIRTY_ARM, 4);
        assert_eq!(SNAP_DIRTY_SYNC, 5);
        assert_eq!(Hc::from_u64(49), Some(Hc::DomSnapshotOp));
        assert_eq!(TRACE_SNAPSHOT, 10);
    }

    #[test]
    fn snapshot_header_layout_and_validation() {
        // magic(8) + version(4) + dom_id(4) + trust_zone(1) + _pad(7) + vcpu_count(4) + _pad(4)
        // + mem_pages(8) + vcpu_state_offset(8) + mem_offset(8) + sha256(32)
        // = 8 + 4 + 4 + 1 + 7 + 4 + 4 + 8 + 8 + 8 + 32 = 88 bytes, 8-aligned.
        assert_eq!(core::mem::size_of::<SnapshotHeader>(), 88);
        assert_eq!(core::mem::align_of::<SnapshotHeader>(), 8);

        let mut hdr = SnapshotHeader::default();
        assert!(hdr.is_valid());
        assert_eq!(&hdr.magic, b"HVSNAP01");
        assert_eq!(hdr.version, 1);

        // A default header carries the canonical magic/version and validates.
        hdr.dom_id = 0x42;
        hdr.trust_zone = TrustZone::Vault as u8;
        assert!(hdr.is_valid());

        // Corrupted magic / wrong version must fail validation.
        let mut bad_magic = hdr;
        bad_magic.magic = *b"BOGUS001";
        assert!(!bad_magic.is_valid());
        let mut bad_version = hdr;
        bad_version.version = 99;
        assert!(!bad_version.is_valid());
    }

    #[test]
    fn vcpu_snapshot_state_layout() {
        assert_eq!(core::mem::align_of::<VcpuSnapshotState>(), 8);
        assert_eq!(core::mem::size_of::<VcpuSnapshotState>(), 288);
        assert_eq!(core::mem::size_of::<VcpuSnapshotState>() % 8, 0);
        let s = VcpuSnapshotState::default();
        assert_eq!(s.vcpu_id, 0);
        assert_eq!(s.state, 0);
        assert_eq!(s.cr3, 0);
    }

    #[test]
    fn snapshot_status_layout() {
        assert_eq!(core::mem::align_of::<SnapshotStatus>(), 8);
        assert_eq!(core::mem::size_of::<SnapshotStatus>() % 8, 0);
        let s = SnapshotStatus::default();
        assert_eq!(s.result, 0);
        assert_eq!(s.dom_id, 0);
        assert_eq!(s.total_bytes, 0);
        assert_eq!(s.dirty_pages, 0);
    }

    #[test]
    fn snapshot_header_round_trip() {
        // Byte round-trip: serialize a header to a byte buffer and read it back, verifying every
        // field survives (card 38.0 "round-trip header serialization" requirement).
        let hdr = SnapshotHeader {
            magic: SNAPSHOT_MAGIC,
            version: SNAPSHOT_VERSION,
            dom_id: 7,
            trust_zone: TrustZone::Disposable as u8,
            _pad: [0u8; 7],
            vcpu_count: 2,
            mem_pages: 16384,
            vcpu_state_offset: 88,
            mem_offset: 88 + 2 * core::mem::size_of::<VcpuSnapshotState>() as u64,
            sha256: [0xABu8; 32],
        };
        // SAFETY: `SnapshotHeader` is `#[repr(C)]` plain data with fully initialized fields.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&hdr as *const SnapshotHeader).cast::<u8>(),
                core::mem::size_of::<SnapshotHeader>(),
            )
        };
        // SAFETY: `bytes` is a valid, aligned, fully-initialized `SnapshotHeader` image.
        let round = unsafe { core::ptr::read_unaligned(bytes.as_ptr().cast::<SnapshotHeader>()) };
        assert_eq!(round, hdr);
        assert!(round.is_valid());
        assert_eq!(round.dom_id, 7);
        assert_eq!(round.trust_zone, TrustZone::Disposable as u8);
        assert_eq!(round.vcpu_count, 2);
    }

    fn pkg_header(payload: &[u8], zones: u32) -> PkgHeader {
        let mut hdr = PkgHeader::default();
        hdr.allowed_zones_mask = zones;
        hdr.payload_len = payload.len() as u32;
        hdr.name[..7].copy_from_slice(b"hvos-gt");
        hdr.pkg_version[..3].copy_from_slice(b"1.0");
        hdr.sha256 = sha256(payload);
        hdr
    }

    #[test]
    fn pkg_op_numbers() {
        assert_eq!(PkgOp::from_u64(0), Some(PkgOp::Register));
        assert_eq!(PkgOp::from_u64(1), Some(PkgOp::Query));
        assert_eq!(PkgOp::from_u64(2), Some(PkgOp::Verify));
        assert_eq!(PkgOp::from_u64(3), Some(PkgOp::Audit));
        assert_eq!(PkgOp::from_u64(4), Some(PkgOp::Remove));
        assert_eq!(PkgOp::from_u64(5), None);
        assert_eq!(PKG_REGISTER, 0);
        assert_eq!(PKG_QUERY, 1);
        assert_eq!(PKG_VERIFY, 2);
        assert_eq!(PKG_AUDIT, 3);
        assert_eq!(PKG_REMOVE, 4);
        assert_eq!(Hc::DomPkgOp as u64, 50);
        assert_eq!(Hc::from_u64(50), Some(Hc::DomPkgOp));
        assert_eq!(TRACE_PKG, 11);
        assert_eq!(&PKG_MAGIC, b"HVPKG01\0");
        assert_eq!(PKG_VERSION, 1);
        assert_eq!(PKG_ZONE_WORK, 1);
        assert_eq!(PKG_ZONE_VAULT, 2);
        assert_eq!(PKG_ZONE_DISP, 4);
        assert_eq!(PKG_ZONE_ALL, 7);
        assert_eq!(pkg_zone_bit(TrustZone::Work as u8), PKG_ZONE_WORK);
        assert_eq!(pkg_zone_bit(TrustZone::Vault as u8), PKG_ZONE_VAULT);
        assert_eq!(pkg_zone_bit(TrustZone::Disposable as u8), PKG_ZONE_DISP);
        assert_eq!(pkg_zone_bit(TrustZone::Dev as u8), 0);
    }

    #[test]
    fn pkg_header_layout_and_validation() {
        // magic(8) + version(4) + flags(4) + allowed_zones_mask(4) + payload_len(4)
        // + name(32) + pkg_version(16) + sha256(32) = 104 bytes, 4-aligned.
        assert_eq!(core::mem::size_of::<PkgHeader>(), 104);
        assert_eq!(core::mem::align_of::<PkgHeader>(), 4);
        assert_eq!(core::mem::size_of::<PkgInfo>(), 96);
        assert_eq!(core::mem::align_of::<PkgInfo>(), 4);
        assert_eq!(core::mem::size_of::<PkgAudit>(), 32);
        assert_eq!(core::mem::align_of::<PkgAudit>(), 8);

        let payload = b"HVOS_PKG_PAYLOAD";
        let hdr = pkg_header(payload, PKG_ZONE_WORK | PKG_ZONE_VAULT);
        assert!(hdr.is_valid());
        assert!(hdr.zones_valid());
        assert!(hdr.zone_allows(TrustZone::Work as u8));
        assert!(hdr.zone_allows(TrustZone::Vault as u8));
        assert!(!hdr.zone_allows(TrustZone::Disposable as u8));
        assert!(!hdr.zone_allows(TrustZone::Dev as u8));
        assert_eq!(hdr.name_bytes(), b"hvos-gt");
        assert_eq!(hdr.pkg_version_bytes(), b"1.0");
        assert!(hdr.sha256_matches(payload));
        assert!(hdr.validate(payload));

        // Bad magic / wrong version fail structural validation.
        let mut bad = hdr;
        bad.magic = *b"HVPKG02\0";
        assert!(!bad.is_valid());
        assert!(!bad.validate(payload));
        let mut bad = hdr;
        bad.version = 2;
        assert!(!bad.is_valid());

        // Empty or out-of-range zone masks are rejected.
        let mut bad = hdr;
        bad.allowed_zones_mask = 0;
        assert!(!bad.zones_valid());
        assert!(!bad.validate(payload));
        let mut bad = hdr;
        bad.allowed_zones_mask = 1 << 7;
        assert!(!bad.zones_valid());

        // Tampered payload / length / digest all fail the digest check.
        assert!(!hdr.sha256_matches(b"hvos_pkg_payload"));
        assert!(!hdr.validate(b"HVOS_PKG_PAYLOA"));
        let mut bad = hdr;
        bad.sha256[0] ^= 0xFF;
        assert!(!bad.validate(payload));

        // A header with no name is not registrable.
        let mut bad = hdr;
        bad.name = [0u8; PKG_NAME_MAX];
        assert!(!bad.validate(payload));
    }

    #[test]
    fn pkg_header_round_trip() {
        let payload = b"manifest-round-trip";
        let hdr = pkg_header(payload, PKG_ZONE_ALL);
        // SAFETY: `PkgHeader` is `#[repr(C)]` plain data with fully initialized fields.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&hdr as *const PkgHeader).cast::<u8>(),
                core::mem::size_of::<PkgHeader>(),
            )
        };
        // SAFETY: `bytes` is a valid, fully-initialized `PkgHeader` image (4-aligned).
        let round = unsafe { core::ptr::read_unaligned(bytes.as_ptr().cast::<PkgHeader>()) };
        assert_eq!(round, hdr);
        assert!(round.validate(payload));
    }

    #[test]
    fn pkg_format_and_hook_flags() {
        // Format codes and the hook flag occupy disjoint bit ranges.
        assert_eq!(PKG_FMT_RAW, 0);
        assert_eq!(PKG_FMT_TAR_GZ, 1);
        assert_eq!(PKG_FMT_APK, 2);
        assert_eq!(PKG_FMT_MASK, 0xF);
        assert_eq!(PKG_FLAG_RUN_HOOK, 1 << 4);

        // Default header has no format bit or hook flag set.
        let mut hdr = PkgHeader::default();
        assert_eq!(hdr.pkg_format(), PKG_FMT_RAW);
        assert!(!hdr.has_run_hook());

        // Setting format bits is read back through `pkg_format()`; the hook flag does not leak
        // into the format field and vice-versa.
        hdr.flags = PKG_FMT_APK;
        assert_eq!(hdr.pkg_format(), PKG_FMT_APK);
        assert!(!hdr.has_run_hook());
        assert_eq!(hdr.flags & PKG_FLAG_RUN_HOOK, 0);

        hdr.flags = PKG_FMT_TAR_GZ | PKG_FLAG_RUN_HOOK;
        assert_eq!(hdr.pkg_format(), PKG_FMT_TAR_GZ);
        assert!(hdr.has_run_hook());

        // An unknown format code (3..=15) is still faithfully reported and does not set the hook.
        hdr.flags = 0xB;
        assert_eq!(hdr.pkg_format(), 0xB);
        assert!(!hdr.has_run_hook());
        assert_eq!(hdr.flags & PKG_FMT_MASK, 0xB);
    }

    #[test]
    fn template_op_numbers() {
        assert_eq!(TemplateOp::from_u64(0), Some(TemplateOp::Bind));
        assert_eq!(TemplateOp::from_u64(1), Some(TemplateOp::Query));
        assert_eq!(TemplateOp::from_u64(2), Some(TemplateOp::ResetCow));
        assert_eq!(TemplateOp::from_u64(3), Some(TemplateOp::Unbind));
        assert_eq!(TemplateOp::from_u64(4), Some(TemplateOp::Stats));
        assert_eq!(TemplateOp::from_u64(5), None);
        assert_eq!(TEMPLATE_BIND, 0);
        assert_eq!(TEMPLATE_QUERY, 1);
        assert_eq!(TEMPLATE_RESET_COW, 2);
        assert_eq!(TEMPLATE_UNBIND, 3);
        assert_eq!(TEMPLATE_STATS, 4);
        assert_eq!(Hc::DomTemplateOp as u64, 51);
        assert_eq!(Hc::from_u64(51), Some(Hc::DomTemplateOp));
        assert_eq!(Hc::from_u64(52), Some(Hc::DomUsbOp));
        assert_eq!(Hc::DomUsbOp as u64, 52);
        assert_eq!(Hc::from_u64(53), Some(Hc::NetAttach));
        assert_eq!(Hc::from_u64(54), None);
        assert_eq!(TRACE_TEMPLATE, 12);
        // A dedicated management capability that stays out of the default `CAP_ALL` mask.
        assert_eq!(CAP_DOM_MANAGE, 1 << 7);
        assert_eq!(CAP_ALL & CAP_DOM_MANAGE, 0);
    }

    #[test]
    fn usb_op_numbers_and_layout() {
        assert_eq!(UsbOp::from_u64(0), Some(UsbOp::UsbRegister));
        assert_eq!(UsbOp::from_u64(1), Some(UsbOp::UsbAttach));
        assert_eq!(UsbOp::from_u64(2), Some(UsbOp::UsbQuery));
        assert_eq!(UsbOp::from_u64(3), Some(UsbOp::UsbList));
        assert_eq!(UsbOp::from_u64(4), Some(UsbOp::UsbDetach));
        assert_eq!(UsbOp::from_u64(5), Some(UsbOp::UsbStats));
        assert_eq!(UsbOp::from_u64(6), Some(UsbOp::UsbReset));
        assert_eq!(UsbOp::from_u64(7), None);
        assert_eq!(USB_REGISTER, 0);
        assert_eq!(USB_ATTACH, 1);
        assert_eq!(USB_DETACH, 4);
        assert_eq!(USB_RESET, 6);
        assert_eq!(usb_device_id(1, 2), 0x0102);
        assert_eq!(USB_AUDIT_ATTACH, 0x4401);
        assert_eq!(USB_AUDIT_DETACH, 0x4402);
        assert_eq!(USB_AUDIT_DENY, 0x4403);
        // `UsbDeviceReq` is repr(C) plain data with no padding holes (4 + 2+2 + 1+1 + 256 + 24 + 4).
        assert_eq!(core::mem::size_of::<UsbDeviceReq>(), 296);
        assert_eq!(core::mem::size_of::<UsbDevice>(), 300);
        assert_eq!(core::mem::size_of::<UsbStats>(), 16);
        let req = UsbDeviceReq {
            bus: 1,
            dev: 2,
            vendor_id: 0x096e,
            product_id: 0x0853,
            ..Default::default()
        };
        assert_eq!(req.bus, 1);
        let dev = UsbDevice::default();
        assert_eq!(dev.attached_dom, 0);
    }

    #[test]
    fn template_mode_numbers() {
        assert_eq!(TemplateMode::ReadOnlyBase as u32, 0);
        assert_eq!(TemplateMode::CowPersist as u32, 1);
        assert_eq!(TemplateMode::CowVolatile as u32, 2);
        assert_eq!(TemplateMode::from_u32(0), Some(TemplateMode::ReadOnlyBase));
        assert_eq!(TemplateMode::from_u32(1), Some(TemplateMode::CowPersist));
        assert_eq!(TemplateMode::from_u32(2), Some(TemplateMode::CowVolatile));
        assert_eq!(TemplateMode::from_u32(3), None);
    }

    #[test]
    fn template_info_layout_and_round_trip() {
        // template_id(4) + mode(4) + 5 x u64 (40) + name(32) = 80 bytes, 8-aligned.
        assert_eq!(core::mem::size_of::<TemplateInfo>(), 80);
        assert_eq!(core::mem::align_of::<TemplateInfo>(), 8);

        let mut name = [0u8; 32];
        name[..10].copy_from_slice(b"gui-rootfs");
        let info = TemplateInfo {
            template_id: 7,
            mode: TemplateMode::CowPersist as u32,
            cow_start_lba: 43_000,
            cow_sectors: 2_048,
            home_start_lba: 45_048,
            home_sectors: 4_096,
            cow_generations: 3,
            name,
        };
        assert_eq!(info.mode(), Some(TemplateMode::CowPersist));
        // SAFETY: `TemplateInfo` is `#[repr(C)]` plain data with fully initialized fields.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (&info as *const TemplateInfo).cast::<u8>(),
                core::mem::size_of::<TemplateInfo>(),
            )
        };
        // SAFETY: `bytes` is a valid, aligned, fully-initialized `TemplateInfo` image.
        let round = unsafe { core::ptr::read_unaligned(bytes.as_ptr().cast::<TemplateInfo>()) };
        assert_eq!(round, info);
        assert_eq!(round.cow_start_lba, 43_000);
        assert_eq!(round.cow_start_lba + round.cow_sectors, 45_048);
        assert_eq!(round.home_start_lba + round.home_sectors, 49_144);
        assert_eq!(&round.name[..10], b"gui-rootfs");

        // An unknown mode value decodes to `None` rather than panicking.
        let mut bad = info;
        bad.mode = 9;
        assert_eq!(bad.mode(), None);
    }
}

#[cfg(test)]
mod sha256_tests {
    use super::*;

    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

    fn hex(digest: &[u8; DIODE_SHA256_LEN]) -> [u8; 64] {
        let mut out = [0u8; 64];
        for (i, &b) in digest.iter().enumerate() {
            out[i * 2] = HEX_DIGITS[(b >> 4) as usize];
            out[i * 2 + 1] = HEX_DIGITS[(b & 0xF) as usize];
        }
        out
    }

    #[test]
    fn empty_input() {
        // SHA-256 of the empty string (well-known FIPS 180-4 test vector).
        assert_eq!(
            &hex(&sha256(b"")),
            b"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn abc_input() {
        // SHA-256 of "abc".
        assert_eq!(
            &hex(&sha256(b"abc")),
            b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn streaming_matches_one_shot() {
        let data = b"the quick brown fox jumps over the lazy dog".repeat(100);
        let one_shot = sha256(&data);
        let mut st = Sha256::new();
        for chunk in data.chunks(37) {
            st.update(chunk);
        }
        assert_eq!(st.finalize(), one_shot);
    }

    #[test]
    fn known_block_boundary() {
        // Exactly 64 bytes: exercises the single full block / no residual path.
        let data = [0x41u8; 64];
        assert_eq!(
            &hex(&sha256(&data)),
            b"d53eda7a637c99cc7fb566d96e9fa109bf15c478410a3f5eb4d4c4e26cd081f6"
        );
    }

    #[test]
    fn host_net_status_layout() {
        assert_eq!(core::mem::size_of::<HostNetPciDev>(), 24);
        assert_eq!(core::mem::align_of::<HostNetPciDev>(), 8);
        assert_eq!(core::mem::size_of::<HostNetStatus>(), 248);
        assert_eq!(core::mem::align_of::<HostNetStatus>(), 8);
        assert_eq!(HOST_NET_STATUS, 3);
        assert_eq!(HOST_NET_RX_DIAG, 4);
        assert_eq!(core::mem::size_of::<HostNetRxDiag>(), 40);
        assert_eq!(core::mem::align_of::<HostNetRxDiag>(), 8);
        assert_eq!(HW_NIC_R8125, 4);
    }

    #[test]
    fn host_audio_status_layout() {
        assert_eq!(core::mem::size_of::<HostAudioPciDev>(), 16);
        assert_eq!(core::mem::align_of::<HostAudioPciDev>(), 8);
        assert_eq!(core::mem::size_of::<HostAudioStatus>(), 200);
        assert_eq!(core::mem::align_of::<HostAudioStatus>(), 8);
        assert_eq!(AUDIO_MIX_OP_STATUS, 3);
    }

    #[test]
    fn hc_and_errno_names() {
        assert_eq!(Hc::GrantMap.name(), "GrantMap");
        assert_eq!(Hc::name_from_u64(23), "GrantMap");
        assert_eq!(Hc::name_from_u64(999), "unknown");
        assert_eq!(Errno::Exist.reason(), "exist");
        assert_eq!(Errno::reason_i64(-17), "exist");
        assert_eq!(Errno::reason_i64(-14), "fault");
        assert_eq!(Errno::reason_i64(-38), "nosys");
        assert_eq!(Errno::reason_i64(-999), "unknown");
    }
}
