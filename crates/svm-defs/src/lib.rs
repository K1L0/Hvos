//! SVM (AMD Secure Virtual Machine) definitions: VMCB layout, intercept /
//! exit-code constants, and pure decoders. No hardware access here — this is
//! the single source of truth for the VMCB byte layout and the bit-level
//! decode helpers used by the hypervisor.
//!
//! All `OFF_*` are byte offsets into a 4 KiB VMCB page (`pub const usize`).
//! Segment attrib constants are `u16`; W3/W4 intercept bits are `u32`;
//! exit codes are `u64`; event kinds are `u64`.

#![no_std]

// ---------------------------------------------------------------------------
// VMCB control-area offsets
// ---------------------------------------------------------------------------
pub const OFF_INTERCEPT_CR: usize = 0x000;
pub const OFF_INTERCEPT_DR: usize = 0x004;
pub const OFF_INTERCEPT_EXC: usize = 0x008;
pub const OFF_INTERCEPT_W3: usize = 0x00C;
pub const OFF_INTERCEPT_W4: usize = 0x010;
pub const OFF_IOPM_BASE: usize = 0x040;
pub const OFF_MSRPM_BASE: usize = 0x048;
pub const OFF_TSC_OFFSET: usize = 0x050;
pub const OFF_ASID: usize = 0x058;
pub const OFF_TLB_CTL: usize = 0x05C;
pub const OFF_INT_CTL: usize = 0x060;
pub const OFF_INT_VECTOR: usize = 0x064;
pub const OFF_INT_STATE: usize = 0x068;
pub const OFF_EXIT_CODE: usize = 0x070;
pub const OFF_EXIT_INFO1: usize = 0x078;
pub const OFF_EXIT_INFO2: usize = 0x080;
pub const OFF_EXIT_INT_INFO: usize = 0x088;
pub const OFF_NESTED_CTL: usize = 0x090;
pub const OFF_EVENT_INJ: usize = 0x0A8;
pub const OFF_NESTED_CR3: usize = 0x0B0;
pub const OFF_CLEAN: usize = 0x0C0;
pub const OFF_NEXT_RIP: usize = 0x0C8;
pub const OFF_INSN_LEN: usize = 0x0D0;
pub const OFF_INSN_BYTES: usize = 0x0D1;

/// INT_CTL bit 8: a virtual interrupt is pending (`V_IRQ`).
pub const INT_CTL_V_IRQ: u32 = 1 << 8;
/// INT_CTL bits 19:16: `V_INTR_PRIO` (shift).
pub const INT_CTL_V_INTR_PRIO_SHIFT: u32 = 16;
/// INT_STATE bit 0: interrupt shadow.
pub const INT_STATE_SHADOW: u32 = 1 << 0;
/// RFLAGS bit 9: interrupt flag.
pub const RFLAGS_IF: u64 = 1 << 9;
/// EVENT_INJ bit 31: valid.
pub const EVENT_INJ_VALID: u32 = 1 << 31;
/// INT_CTL bit 24: virtual interrupt masking.
pub const INT_CTL_V_INTR_MASKING: u32 = 1 << 24;

/// NESTED_CTL bit 0: enable nested paging.
pub const NESTED_CTL_NP_ENABLE: u64 = 1;

// ---------------------------------------------------------------------------
// VMCB state-save-area offsets
// ---------------------------------------------------------------------------
pub const OFF_ES: usize = 0x400;
pub const OFF_CS: usize = 0x410;
pub const OFF_SS: usize = 0x420;
pub const OFF_DS: usize = 0x430;
pub const OFF_FS: usize = 0x440;
pub const OFF_GS: usize = 0x450;
pub const OFF_GDTR: usize = 0x460;
pub const OFF_LDTR: usize = 0x470;
pub const OFF_IDTR: usize = 0x480;
pub const OFF_TR: usize = 0x490;
pub const OFF_CPL: usize = 0x4CB;
pub const OFF_EFER: usize = 0x4D0;
pub const OFF_CR4: usize = 0x548;
pub const OFF_CR3: usize = 0x550;
pub const OFF_CR0: usize = 0x558;
pub const OFF_DR7: usize = 0x560;
pub const OFF_DR6: usize = 0x568;
pub const OFF_RFLAGS: usize = 0x570;
pub const OFF_RIP: usize = 0x578;
pub const OFF_RSP: usize = 0x5D8;
pub const OFF_RAX: usize = 0x5F8;
pub const OFF_STAR: usize = 0x600;
pub const OFF_LSTAR: usize = 0x608;
pub const OFF_CSTAR: usize = 0x610;
pub const OFF_SFMASK: usize = 0x618;
pub const OFF_KERNEL_GS_BASE: usize = 0x620;
pub const OFF_SYSENTER_CS: usize = 0x628;
pub const OFF_SYSENTER_ESP: usize = 0x630;
pub const OFF_SYSENTER_EIP: usize = 0x638;
pub const OFF_CR2: usize = 0x640;
pub const OFF_G_PAT: usize = 0x668;
pub const OFF_DBGCTL: usize = 0x670;

// ---------------------------------------------------------------------------
// Segment attribute constants (12 bits: type 0-3, S 4, DPL 5-6, P 7, AVL 8,
// L 9, D/B 10, G 11)
// ---------------------------------------------------------------------------
/// 64-bit code segment (L=1, D/B=0, P=1, S=1, type 10b).
pub const ATTR_CODE64: u16 = 0x29B;
/// 64-bit data segment (L=1, P=1, S=1, type 00b).
pub const ATTR_DATA: u16 = 0x093;
/// Busy 64-bit TSS (L=1, P=1, type 11b).
pub const ATTR_TSS_BUSY: u16 = 0x08B;
/// 64-bit LDTR (L=1, type 10b, not present).
pub const ATTR_LDTR: u16 = 0x082;

// ---------------------------------------------------------------------------
// Intercept word 3 (32-bit) bits
// ---------------------------------------------------------------------------
pub const W3_INTR: u32 = 1 << 0;
pub const W3_NMI: u32 = 1 << 1;
pub const W3_VINTR: u32 = 1 << 4;
pub const W3_CPUID: u32 = 1 << 18;
pub const W3_HLT: u32 = 1 << 24;
pub const W3_IOIO: u32 = 1 << 27;
pub const W3_MSR: u32 = 1 << 28;
pub const W3_SHUTDOWN: u32 = 1 << 31;

// ---------------------------------------------------------------------------
// Intercept word 4 (32-bit) bits
// ---------------------------------------------------------------------------
pub const W4_VMRUN: u32 = 1 << 0;
pub const W4_VMMCALL: u32 = 1 << 1;
pub const W4_VMLOAD: u32 = 1 << 2;
pub const W4_VMSAVE: u32 = 1 << 3;
pub const W4_STGI: u32 = 1 << 4;
pub const W4_CLGI: u32 = 1 << 5;
pub const W4_SKINIT: u32 = 1 << 6;
pub const W4_XSETBV: u32 = 1 << 13;

// ---------------------------------------------------------------------------
// Exit codes
// ---------------------------------------------------------------------------
/// Base of the exception exit range (0x40 + vector).
pub const EXIT_EXCP_BASE: u64 = 0x40;
pub const EXIT_INTR: u64 = 0x60;
pub const EXIT_NMI: u64 = 0x61;
pub const EXIT_VINTR: u64 = 0x64;
pub const EXIT_CPUID: u64 = 0x72;
pub const VMEXIT_CPUID: u64 = EXIT_CPUID;
pub const EXIT_HLT: u64 = 0x78;
pub const EXIT_IOIO: u64 = 0x7B;
pub const EXIT_MSR: u64 = 0x7C;
pub const EXIT_SHUTDOWN: u64 = 0x7F;
pub const EXIT_VMRUN: u64 = 0x80;
pub const EXIT_VMMCALL: u64 = 0x81;
pub const EXIT_NPF: u64 = 0x400;
/// Invalid-VMCB exit (code -1).
pub const EXIT_INVALID: u64 = u64::MAX;

pub const fn normalize_exit_code(raw: u64) -> u64 {
    // Nested KVM may report VMEXIT_INVALID using only the low 32 bits.
    if raw as u32 == u32::MAX {
        EXIT_INVALID
    } else {
        raw
    }
}

#[cfg(test)]
mod normalize_exit_tests {
    use super::*;

    #[test]
    fn canonicalizes_invalid_exit_encodings() {
        for raw in [u64::MAX, u32::MAX as u64, 0x1234_5678_ffff_ffff] {
            assert_eq!(normalize_exit_code(raw), EXIT_INVALID);
        }
    }

    #[test]
    fn preserves_other_exit_codes() {
        for raw in [
            0,
            EXIT_EXCP_BASE + 6,
            EXIT_CPUID,
            EXIT_VMMCALL,
            EXIT_HLT,
            EXIT_NPF,
            0xffff_fffe,
            0xffff_ffff_0000_0072,
        ] {
            assert_eq!(normalize_exit_code(raw), raw);
        }
    }
}

/// Human-readable name for an exit code.
pub fn exit_name(code: u64) -> &'static str {
    match code {
        EXIT_INVALID => "INVALID",
        EXIT_INTR => "INTR",
        EXIT_NMI => "NMI",
        EXIT_VINTR => "VINTR",
        EXIT_CPUID => "CPUID",
        EXIT_HLT => "HLT",
        EXIT_IOIO => "IOIO",
        EXIT_MSR => "MSR",
        EXIT_SHUTDOWN => "SHUTDOWN",
        EXIT_VMRUN => "VMRUN",
        EXIT_VMMCALL => "VMMCALL",
        EXIT_NPF => "NPF",
        _ if code >= EXIT_EXCP_BASE && code < EXIT_EXCP_BASE + 32 => "EXCEPTION",
        _ => "UNKNOWN",
    }
}

/// If `code` is an exception exit (0x40..0x60), return the vector; else None.
pub fn exception_vector(code: u64) -> Option<u8> {
    if code >= EXIT_EXCP_BASE && code < EXIT_EXCP_BASE + 32 {
        Some((code - EXIT_EXCP_BASE) as u8)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// VMCB byte view
// ---------------------------------------------------------------------------

/// A view over a single 4 KiB VMCB page, providing little-endian field
/// access. Panics on construction if the page is not exactly 4096 bytes, and
/// on any field access that would run past the end of the page.
pub struct VmcbView<'a> {
    page: &'a mut [u8],
}

impl<'a> VmcbView<'a> {
    /// Wrap a 4 KiB page. Panics unless `page.len() == 4096`.
    pub fn new(page: &'a mut [u8]) -> Self {
        if page.len() != 4096 {
            panic!("VmcbView::new requires exactly 4096 bytes");
        }
        VmcbView { page }
    }

    fn check(&self, off: usize, size: usize) {
        if off
            .checked_add(size)
            .map_or(true, |end| end > self.page.len())
        {
            panic!("VmcbView access out of range: off={off} size={size}");
        }
    }

    /// Read a little-endian u16 at `off`.
    pub fn u16_at(&self, off: usize) -> u16 {
        self.check(off, 2);
        u16::from_le_bytes([self.page[off], self.page[off + 1]])
    }

    /// Read a little-endian u32 at `off`.
    pub fn u32_at(&self, off: usize) -> u32 {
        self.check(off, 4);
        u32::from_le_bytes([
            self.page[off],
            self.page[off + 1],
            self.page[off + 2],
            self.page[off + 3],
        ])
    }

    /// Read a little-endian u64 at `off`.
    pub fn u64_at(&self, off: usize) -> u64 {
        self.check(off, 8);
        u64::from_le_bytes([
            self.page[off],
            self.page[off + 1],
            self.page[off + 2],
            self.page[off + 3],
            self.page[off + 4],
            self.page[off + 5],
            self.page[off + 6],
            self.page[off + 7],
        ])
    }

    /// Write a little-endian u16 at `off`.
    pub fn set_u16(&mut self, off: usize, v: u16) {
        self.check(off, 2);
        let b = v.to_le_bytes();
        self.page[off] = b[0];
        self.page[off + 1] = b[1];
    }

    /// Write a little-endian u32 at `off`.
    pub fn set_u32(&mut self, off: usize, v: u32) {
        self.check(off, 4);
        let b = v.to_le_bytes();
        self.page[off] = b[0];
        self.page[off + 1] = b[1];
        self.page[off + 2] = b[2];
        self.page[off + 3] = b[3];
    }

    /// Write a little-endian u64 at `off`.
    pub fn set_u64(&mut self, off: usize, v: u64) {
        self.check(off, 8);
        let b = v.to_le_bytes();
        for i in 0..8 {
            self.page[off + i] = b[i];
        }
    }

    /// Write a segment record: sel u16 @+0, attrib u16 @+2, limit u32 @+4,
    /// base u64 @+8.
    pub fn set_seg(&mut self, off: usize, sel: u16, attrib: u16, limit: u32, base: u64) {
        self.set_u16(off, sel);
        self.set_u16(off + 2, attrib);
        self.set_u32(off + 4, limit);
        self.set_u64(off + 8, base);
    }

    /// Read a segment record as `(sel, attrib, limit, base)`.
    pub fn seg(&self, off: usize) -> (u16, u16, u32, u64) {
        (
            self.u16_at(off),
            self.u16_at(off + 2),
            self.u32_at(off + 4),
            self.u64_at(off + 8),
        )
    }
}

// ---------------------------------------------------------------------------
// IOIO exit decode
// ---------------------------------------------------------------------------

/// Decoded IO/IO exit information.
pub struct IoioInfo {
    pub port: u16,
    pub is_in: bool,
    pub string: bool,
    pub rep: bool,
    pub size: u8,
    pub next_rip: u64,
}

impl IoioInfo {
    /// Decode from EXITINFO1 / EXITINFO2.
    ///
    /// info1: bits 31:16 = port, bit0 = IN, bit2 = STR, bit3 = REP,
    /// bits 6:4 = size (bit4 -> 1, bit5 -> 2, bit6 -> 4).
    /// info2 = next RIP.
    pub fn decode(info1: u64, info2: u64) -> Self {
        let port = ((info1 >> 16) & 0xFFFF) as u16;
        let is_in = info1 & (1 << 0) != 0;
        let string = info1 & (1 << 2) != 0;
        let rep = info1 & (1 << 3) != 0;
        let size = if info1 & (1 << 6) != 0 {
            4
        } else if info1 & (1 << 5) != 0 {
            2
        } else if info1 & (1 << 4) != 0 {
            1
        } else {
            0
        };
        IoioInfo {
            port,
            is_in,
            string,
            rep,
            size,
            next_rip: info2,
        }
    }
}

// ---------------------------------------------------------------------------
// NPF (nested page fault) exit decode
// ---------------------------------------------------------------------------

/// Decoded nested-page-fault information.
pub struct NpfInfo {
    pub present: bool,
    pub write: bool,
    pub user: bool,
    pub reserved: bool,
    pub fetch: bool,
    pub gpa: u64,
}

impl NpfInfo {
    /// Decode from EXITINFO1 (error code) and the guest physical address.
    ///
    /// info1 bits: 0 = present, 1 = write, 2 = user, 3 = reserved, 4 = fetch.
    pub fn decode(info1: u64, gpa: u64) -> Self {
        NpfInfo {
            present: info1 & (1 << 0) != 0,
            write: info1 & (1 << 1) != 0,
            user: info1 & (1 << 2) != 0,
            reserved: info1 & (1 << 3) != 0,
            fetch: info1 & (1 << 4) != 0,
            gpa,
        }
    }
}

// ---------------------------------------------------------------------------
// Event injection
// ---------------------------------------------------------------------------
pub const EVT_EXT_INTR: u64 = 0;
pub const EVT_NMI: u64 = 2;
pub const EVT_EXCEPTION: u64 = 3;
pub const EVT_SOFT: u64 = 4;

/// Build the 64-bit EVENT_INJ value.
///
/// Low 32 bits: `vector | kind<<8 | (err.is_some())<<11 | 1<<31`.
/// High 32 bits: the error code (0 when `err` is None).
pub fn event_inj(vector: u8, kind: u64, err: Option<u32>) -> u64 {
    let low = (vector as u64) | (kind << 8) | ((err.is_some() as u64) << 11) | (1 << 31);
    let high = err.unwrap_or(0) as u64;
    low | (high << 32)
}

// ---------------------------------------------------------------------------
// MSRPM / IOPM bit positions
// ---------------------------------------------------------------------------
/// MSRPM is 8 KiB (2 bits per MSR: read, write).
pub const MSRPM_SIZE: usize = 8192;
/// IOPM is 12 KiB (1 bit per I/O port).
pub const IOPM_SIZE: usize = 12288;

/// Ranges of MSRs covered by the MSRPM (per docs/SVM.md):
///   0x0000_0000 - 0x0000_1FFF  -> base 0x000
///   0xC000_0000 - 0xC000_1FFF  -> base 0x800
///   0xC001_0000 - 0xC001_1FFF  -> base 0x1000
///
/// Returns `(byte_index, bit)` for the read/write bit of `msr`, or None if
/// the MSR is outside every covered range.
pub fn msrpm_bit(msr: u32, write: bool) -> Option<(usize, u8)> {
    let (start, base) = if (0x0000_0000..=0x0000_1FFF).contains(&msr) {
        (0x0000_0000u32, 0x000usize)
    } else if (0xC000_0000..=0xC000_1FFF).contains(&msr) {
        (0xC000_0000u32, 0x800usize)
    } else if (0xC001_0000..=0xC001_1FFF).contains(&msr) {
        (0xC001_0000u32, 0x1000usize)
    } else {
        return None;
    };
    let bit_index = ((msr - start) as usize) * 2 + write as usize;
    let byte = base + bit_index / 8;
    let bit = (bit_index % 8) as u8;
    Some((byte, bit))
}

/// Returns `(byte_index, bit)` for the I/O port in the IOPM (1 bit per port).
pub fn iopm_bit(port: u16) -> (usize, u8) {
    (port as usize / 8, (port % 8) as u8)
}

// ---------------------------------------------------------------------------
// VMRUN consistency precheck
// ---------------------------------------------------------------------------

/// Check the VMRUN consistency rules (illegal -> exit code -1). Returns
/// `Ok(())` if all checks pass, else the first failing rule in this order:
///   "efer.svme clear", "vmrun not intercepted", "asid zero",
///   "cr0 cd=0 nw=1", "cr0 high bits", "lme+pg without pae",
///   "lme+pg+pae without pe", "cs.l and cs.d".
pub fn vmrun_precheck(
    efer: u64,
    cr0: u64,
    cr4: u64,
    cs_attrib: u16,
    intercept_w4: u32,
    asid: u32,
) -> Result<(), &'static str> {
    const SVME: u64 = 1 << 12;
    const LME: u64 = 1 << 8;
    const LMA: u64 = 1 << 10;
    const CR0_PE: u64 = 1 << 0;
    const CR0_NW: u64 = 1 << 29;
    const CR0_CD: u64 = 1 << 30;
    const CR0_PG: u64 = 1 << 31;
    const CR4_PAE: u64 = 1 << 5;

    if efer & SVME == 0 {
        return Err("efer.svme clear");
    }
    if intercept_w4 & W4_VMRUN == 0 {
        return Err("vmrun not intercepted");
    }
    if asid == 0 {
        return Err("asid zero");
    }
    if cr0 & CR0_CD == 0 && cr0 & CR0_NW != 0 {
        return Err("cr0 cd=0 nw=1");
    }
    if cr0 >> 32 != 0 {
        return Err("cr0 high bits");
    }
    if efer & LME != 0 && cr0 & CR0_PG != 0 && cr4 & CR4_PAE == 0 {
        return Err("lme+pg without pae");
    }
    if efer & LME != 0 && cr0 & CR0_PG != 0 && cr4 & CR4_PAE != 0 && cr0 & CR0_PE == 0 {
        return Err("lme+pg+pae without pe");
    }
    if efer & LMA != 0 && cs_attrib & (1 << 9) != 0 && cs_attrib & (1 << 10) != 0 {
        return Err("cs.l and cs.d");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Instruction-length fallback decoder
// ---------------------------------------------------------------------------

/// Fallback instruction-length decoder for the handful of SVM instructions we
/// emulate: `0F A2` (cpuid) -> 2, `0F 01 D9` (vmmcall) -> 3, `F4` (hlt) -> 1,
/// else None.
pub fn insn_len_fallback(bytes: &[u8]) -> Option<u64> {
    if bytes.len() >= 2 && bytes[0] == 0x0F && bytes[1] == 0xA2 {
        Some(2)
    } else if bytes.len() >= 3 && bytes[0] == 0x0F && bytes[1] == 0x01 && bytes[2] == 0xD9 {
        Some(3)
    } else if bytes.len() >= 1 && bytes[0] == 0xF4 {
        Some(1)
    } else {
        None
    }
}
