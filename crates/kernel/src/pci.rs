//! Per-domain virtual PCI bus (config mechanism #1, ports 0xCF8..=0xCFF).
//!
//! Bus 0 hosts seven devices (function 0 only): a host bridge, a virtio-console,
//! a virtio-blk, a virtio-vsock, a modern virtio-gpu, a modern virtio-input and a modern
//! virtio-net. Everything else reads as all-ones.

use virtio_defs::{VIRTIO_DEV_BLK, VIRTIO_DEV_CONSOLE, VIRTIO_VENDOR_ID, decode_pci_addr};

/// First and last port of the PCI configuration window.
pub const PCI_PORT_FIRST: u16 = 0x0CF8;
pub const PCI_PORT_LAST: u16 = 0x0CFF;

/// IOAPIC GSI wired to virtio-blk's INTA# line.
pub const BLK_GSI: u8 = 10;
/// IOAPIC GSI wired to virtio-console's INTA# line.
pub const CONSOLE_GSI: u8 = 11;

/// IOAPIC GSI wired to virtio-vsock's INTA# line.
pub const VSOCK_GSI: u8 = 12;

/// IOAPIC GSI wired to virtio-gpu's INTA# line.
pub const GPU_GSI: u8 = 13;

/// IOAPIC GSI wired to virtio-input's INTA# line.
pub const INPUT_GSI: u8 = 14;

/// IOAPIC GSI wired to virtio-net's INTA# line.
pub const NET_GSI: u8 = 15;

/// IOAPIC GSI wired to the secondary read-only virtio-blk (`/dev/vdb`, card 32.0).
/// Uses GSI 11 (`CONSOLE_GSI`), which already has an active-low level MADT override and is idle
/// in Linux guests (which use COM1 `ttyS0` on IRQ 4), avoiding GSI 10 contention with `/dev/vda`.
pub const BLK2_GSI: u8 = CONSOLE_GSI;

/// IOAPIC GSI wired to `virtio-snd` (`00:08.0`, card 33.0).
/// Shares GSI 12 (`VSOCK_GSI`), which already has an active-low level MADT override.
pub const SND_GSI: u8 = VSOCK_GSI;
/// IOAPIC GSIs wired to the writable overlay-slice `virtio-blk` devices (card 41.1): the CoW
/// upperdir (`/dev/vdc`, `00:09.0`) and the `/home` partition (`/dev/vdd`, `00:0A.0`). The DSDT
/// `_PRT` only routes slots 1..6, so — exactly like `blk2` (shares GSI 11 / `CONSOLE_GSI`) and
/// `snd` (shares GSI 12 / `VSOCK_GSI`) — the overlay slices reuse the level-triggered GSIs already
/// carried in `_PRT`, avoiding any DSDT change: the CoW slice shares the console GSI (11) and the
/// `/home` slice shares the vsock GSI (12). Linux treats both pins as shared level IRQs.
pub const COW_GSI: u8 = CONSOLE_GSI;
pub const HOME_GSI: u8 = VSOCK_GSI;

/// PCI device ID of the modern (non-transitional) virtio-gpu: 0x1040 + virtio type 16.
const VIRTIO_DEV_GPU: u16 = 0x1050;

/// Reset value of BAR4 of the virtio-gpu: 64-bit memory BAR (type bits `0b100`) at 0xFE00_0000.
const GPU_BAR4_RESET: u32 = 0xFE00_0004;
/// BAR4 decodes 16 KiB.
const GPU_BAR4_MASK: u32 = !(virtio_modern::BAR_SIZE as u32 - 1);

/// Reset value of the virtio-input BAR4 (64-bit memory BAR right behind the gpu's).
const INPUT_BAR4_RESET: u32 = 0xFE00_4004;
/// Reset value of the dedicated virtio-input pointer BAR4 (`00:0B.0`), after virtio-snd's window.
const INPUT_PTR_BAR4_RESET: u32 = 0xFE01_0004;
/// Reset value of the virtio-net BAR4 (right behind the input device's).
const NET_BAR4_RESET: u32 = 0xFE00_8004;
/// Reset value of the virtio-snd BAR4 (transitional VirtIO 1.0 MMIO window, right behind net's).
const SND_BAR4_RESET: u32 = 0xFE00_C004;

/// PCI device ID of the legacy virtio-vsock (virtio device type 19 = subsystem ID 0x0013).
const VIRTIO_DEV_VSOCK: u16 = 0x1012;
/// PCI device ID of the transitional virtio-snd (virtio device type 25 = subsystem ID 0x0019).
const VIRTIO_DEV_SND: u16 = 0x1019;

/// BAR0 of the legacy virtio devices (slots 1..=3) is a 64-byte I/O BAR (bit 0 = I/O space).
const BAR_IO_MASK: u32 = 0xFFFF_FFC0;
/// BAR0 of slots 7 (`blk2`) and 8 (`snd`) is a 32-byte I/O BAR (`0xC0C0..=0xC0DF`, `0xC0E0..=0xC0FF`).
const BAR_IO_MASK_32: u32 = 0xFFFF_FFE0;

#[derive(Clone, Copy)]
struct DevInfo {
    vendor: u16,
    device: u16,
    subsys_vendor: u16,
    subsys_id: u16,
    class: u32, // 24-bit class code (base, sub, prog-if)
    has_bar0: bool,
    /// Modern virtio-pci device (capability list, BAR4, revision 1).
    modern: bool,
    irq_line: u8,
}

const HOST_BRIDGE: DevInfo = DevInfo {
    vendor: 0x8086,
    device: 0x1237,
    subsys_vendor: 0,
    subsys_id: 0,
    class: 0x060000,
    has_bar0: false,
    modern: false,
    irq_line: 0,
};

const VIRTIO_CONSOLE: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: VIRTIO_DEV_CONSOLE,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x0003,
    class: 0x078000,
    has_bar0: true,
    modern: false,
    irq_line: 0x41,
};

const VIRTIO_BLK: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: VIRTIO_DEV_BLK,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x0002,
    class: 0x018000,
    has_bar0: true,
    modern: false,
    irq_line: 0x42,
};

/// Reset values of BAR0 for the legacy virtio devices.
const CONSOLE_BAR0: u32 = 0xC001;
const BLK_BAR0: u32 = 0xC041;
const VSOCK_BAR0: u32 = 0xC081;
const BLK2_BAR0: u32 = 0xC0C1;
const SND_BAR0: u32 = 0xC0E1;
const BLK3_BAR0: u32 = 0xC101;
const BLK4_BAR0: u32 = 0xC121;

const VIRTIO_VSOCK: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: VIRTIO_DEV_VSOCK,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x0013,
    class: 0x028000,
    has_bar0: true,
    modern: false,
    irq_line: 0x43,
};

const VIRTIO_GPU: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: VIRTIO_DEV_GPU,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x1100,
    class: 0x038000, // display controller, other
    has_bar0: false,
    modern: true,
    irq_line: 0x44,
};

const VIRTIO_INPUT: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: virtio_modern::input::PCI_DEVICE_ID,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x1100,
    class: 0x098000, // input device controller, other
    has_bar0: false,
    modern: true,
    irq_line: 0x45,
};

/// Dedicated relative pointer `virtio-input` function (`00:0B.0`): same device ID/class as the
/// keyboard, different subsystem/name so Linux registers a second evdev device (`event1`).
const VIRTIO_INPUT_PTR: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: virtio_modern::input::PCI_DEVICE_ID,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x1101,
    class: 0x098000,
    has_bar0: false,
    modern: true,
    irq_line: 0x4B,
};

const VIRTIO_NET: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: virtio_modern::net::PCI_DEVICE_ID,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: virtio_modern::net::PCI_SUBSYSTEM_ID,
    class: virtio_modern::net::PCI_CLASS,
    has_bar0: false,
    modern: true,
    irq_line: 0x46,
};

const VIRTIO_SND: DevInfo = DevInfo {
    vendor: VIRTIO_VENDOR_ID,
    device: VIRTIO_DEV_SND,
    subsys_vendor: VIRTIO_VENDOR_ID,
    subsys_id: 0x0019, // VIRTIO_ID_SOUND (25)
    class: 0x040100,   // Multimedia Audio controller
    has_bar0: true,
    modern: true,
    irq_line: 0x48,
};

/// One domain's virtual PCI bus.
pub struct PciBus {
    /// Last value written to `0x0CF8`.
    pub config_addr: u32,
    /// BAR0 of `00:01.0` (virtio-console).
    pub console_bar0: u32,
    /// BAR0 of `00:02.0` (virtio-blk).
    pub blk_bar0: u32,
    /// BAR0 of `00:03.0` (virtio-vsock).
    pub vsock_bar0: u32,
    /// BAR0 of `00:07.0` (secondary read-only virtio-blk `/dev/vdb`, card 32.0).
    pub blk2_bar0: u32,
    /// Whether `00:07.0` (`/dev/vdb` read-only `gui-rootfs.ext4`) is exposed on this domain's bus.
    blk2_present: bool,
    /// BAR0 of `00:08.0` (`virtio-snd`, card 33.0).
    pub snd_bar0: u32,
    /// Whether `00:08.0` (`virtio-snd`) is exposed on this domain's bus (`SND_ATTACH`).
    snd_present: bool,
    /// BAR0 of `00:09.0` (writable CoW slice `/dev/vdc`, card 41.1).
    pub blk3_bar0: u32,
    /// Whether `00:09.0` (CoW upperdir slice) is exposed (`DISK_ATTACH_COW_SLICE`).
    blk3_present: bool,
    /// BAR0 of `00:0A.0` (writable `/home` slice `/dev/vdd`, card 41.1).
    pub blk4_bar0: u32,
    /// Whether `00:0A.0` (`/home` slice) is exposed (`DISK_ATTACH_HOME_SLICE`).
    blk4_present: bool,
    /// BAR4 (low and high dword of the 64-bit memory BAR) of `00:04.0` (virtio-gpu).
    gpu_bar4: u32,
    gpu_bar5: u32,
    /// BAR4 of `00:05.0` (virtio-input).
    input_bar4: u32,
    input_bar5: u32,
    /// BAR4 of `00:0B.0` (virtio-input pointer function).
    input_ptr_bar4: u32,
    input_ptr_bar5: u32,
    /// BAR4 of `00:06.0` (virtio-net).
    net_bar4: u32,
    net_bar5: u32,
    /// Whether `00:06.0` (`virtio-net`) is exposed on this domain's bus (`NetAttach`, card 45.0).
    net_present: bool,
    /// BAR4 of `00:08.0` (virtio-snd).
    snd_bar4: u32,
    snd_bar5: u32,
    /// Command register of each device (host bridge, console, blk, vsock, gpu, input, net, blk2, snd, blk3, blk4, input pointer).
    command: [u16; 12],
    /// Linux-loaded domain: Interrupt Line (0x3C) reports the IOAPIC GSI (10/11/12) instead of the
    /// legacy vectors 0x41/0x42 that `pci-ls` (gate-9.4) pins for synthetic domains.
    linux_irq_lines: bool,
}

impl PciBus {
    pub const fn new() -> Self {
        Self {
            config_addr: 0,
            console_bar0: CONSOLE_BAR0,
            blk_bar0: BLK_BAR0,
            vsock_bar0: VSOCK_BAR0,
            blk2_bar0: BLK2_BAR0,
            blk2_present: false,
            snd_bar0: SND_BAR0,
            snd_present: false,
            blk3_bar0: BLK3_BAR0,
            blk3_present: false,
            blk4_bar0: BLK4_BAR0,
            blk4_present: false,
            gpu_bar4: GPU_BAR4_RESET,
            gpu_bar5: 0,
            input_bar4: INPUT_BAR4_RESET,
            input_bar5: 0,
            input_ptr_bar4: INPUT_PTR_BAR4_RESET,
            input_ptr_bar5: 0,
            net_bar4: NET_BAR4_RESET,
            net_bar5: 0,
            net_present: false,
            snd_bar4: SND_BAR4_RESET,
            snd_bar5: 0,
            command: [0; 12],
            linux_irq_lines: false,
        }
    }

    /// Expose slot `00:07.0` (secondary read-only `virtio-blk` `/dev/vdb`, card 32.0).
    pub fn enable_blk2(&mut self) {
        self.blk2_present = true;
    }

    /// Expose slot `00:08.0` (`virtio-snd` audio controller, card 33.0).
    pub fn enable_snd(&mut self) {
        self.snd_present = true;
    }

    /// Expose slot `00:09.0` (writable CoW upperdir slice `/dev/vdc`, card 41.1).
    pub fn enable_blk3(&mut self) {
        self.blk3_present = true;
    }

    /// Expose slot `00:0A.0` (writable `/home` slice `/dev/vdd`, card 41.1).
    pub fn enable_blk4(&mut self) {
        self.blk4_present = true;
    }

    /// Expose slot `00:06.0` (modern `virtio-net`, card 45.0).
    pub fn enable_net(&mut self) {
        self.net_present = true;
    }

    /// Report GSI numbers in the Interrupt Line register (used by `DomLoadLinux` domains).
    pub fn set_linux_irq_lines(&mut self) {
        self.linux_irq_lines = true;
    }

    fn irq_line(&self, slot: u8, d: &DevInfo) -> u8 {
        if !self.linux_irq_lines {
            return d.irq_line;
        }
        match slot {
            1 => CONSOLE_GSI,
            2 => BLK_GSI,
            3 => VSOCK_GSI,
            4 => GPU_GSI,
            5 => INPUT_GSI,
            6 => NET_GSI,
            7 => BLK2_GSI,
            8 => SND_GSI,
            9 => COW_GSI,
            10 => HOME_GSI,
            11 => INPUT_GSI,
            _ => d.irq_line,
        }
    }

    fn device(&self, dev: u8) -> Option<DevInfo> {
        match dev {
            0 => Some(HOST_BRIDGE),
            1 => Some(VIRTIO_CONSOLE),
            2 => Some(VIRTIO_BLK),
            3 => Some(VIRTIO_VSOCK),
            4 => Some(VIRTIO_GPU),
            5 => Some(VIRTIO_INPUT),
            6 => Some(VIRTIO_NET),
            7 if self.blk2_present => Some(VIRTIO_BLK),
            8 if self.snd_present => Some(VIRTIO_SND),
            9 if self.blk3_present => Some(VIRTIO_BLK),
            10 if self.blk4_present => Some(VIRTIO_BLK),
            11 => Some(VIRTIO_INPUT_PTR),
            _ => None,
        }
    }

    /// Currently selected (device slot, register offset), if it names a populated function.
    fn selected(&self) -> Option<(u8, DevInfo, u8)> {
        let (bus, dev, func, reg) = decode_pci_addr(self.config_addr)?;
        if bus != 0 || func != 0 {
            return None;
        }
        self.device(dev).map(|d| (dev, d, reg))
    }

    fn bar0(&self, dev: u8) -> u32 {
        match dev {
            1 => self.console_bar0,
            2 => self.blk_bar0,
            3 => self.vsock_bar0,
            7 => self.blk2_bar0,
            8 => self.snd_bar0,
            9 => self.blk3_bar0,
            10 => self.blk4_bar0,
            _ => 0,
        }
    }

    /// 32-bit read of config dword `reg` (already 4-byte aligned) of the selected device.
    fn cfg_read32(&self) -> u32 {
        let Some((slot, d, reg)) = self.selected() else {
            return 0xFFFF_FFFF;
        };
        match reg {
            0x00 => (d.device as u32) << 16 | d.vendor as u32,
            // Status bit 4 = capability list (modern devices only).
            0x04 => self.command[slot as usize] as u32 | if d.modern { 0x0010 << 16 } else { 0 },
            0x08 => d.class << 8 | d.modern as u32, // revision 1 for VirtIO 1.0 devices
            0x0C => 0,                              // single-function, header type 0
            0x10 if d.has_bar0 => self.bar0(slot),
            0x20 if d.modern => match slot {
                5 => self.input_bar4,
                6 => self.net_bar4,
                8 => self.snd_bar4,
                11 => self.input_ptr_bar4,
                _ => self.gpu_bar4,
            },
            0x24 if d.modern => match slot {
                5 => self.input_bar5,
                6 => self.net_bar5,
                8 => self.snd_bar5,
                11 => self.input_ptr_bar5,
                _ => self.gpu_bar5,
            },
            0x2C => (d.subsys_id as u32) << 16 | d.subsys_vendor as u32,
            0x34 if d.modern => virtio_modern::CAP_START as u32,
            0x40..=0x80 if d.modern => virtio_modern::cap_dword(reg),
            0x3C if d.has_bar0 || d.modern => 0x0100 | self.irq_line(slot, &d) as u32, // pin INTA#
            _ => 0,
        }
    }

    fn cfg_write32(&mut self, val: u32) {
        let Some((slot, d, reg)) = self.selected() else {
            return;
        };
        match reg {
            0x04 => self.command[slot as usize] = val as u16,
            0x10 if d.has_bar0 => {
                let mask = if slot == 7 || slot == 8 || slot == 9 || slot == 10 {
                    BAR_IO_MASK_32
                } else {
                    BAR_IO_MASK
                };
                let new = (val & mask) | 1;
                match slot {
                    1 => self.console_bar0 = new,
                    2 => self.blk_bar0 = new,
                    3 => self.vsock_bar0 = new,
                    7 => self.blk2_bar0 = new,
                    8 => self.snd_bar0 = new,
                    9 => self.blk3_bar0 = new,
                    10 => self.blk4_bar0 = new,
                    _ => {}
                }
            }
            0x20 if d.modern => {
                let new = (val & GPU_BAR4_MASK) | (GPU_BAR4_RESET & 0xF);
                match slot {
                    5 => self.input_bar4 = new,
                    6 => self.net_bar4 = new,
                    8 => self.snd_bar4 = new,
                    11 => self.input_ptr_bar4 = new,
                    _ => self.gpu_bar4 = new,
                }
            }
            0x24 if d.modern => match slot {
                5 => self.input_bar5 = val,
                6 => self.net_bar5 = val,
                8 => self.snd_bar5 = val,
                11 => self.input_ptr_bar5 = val,
                _ => self.gpu_bar5 = val,
            },
            _ => {}
        }
    }

    /// Guest-physical base of the virtio-gpu BAR4 window.
    pub fn gpu_bar4_base(&self) -> u64 {
        ((self.gpu_bar5 as u64) << 32) | (self.gpu_bar4 & GPU_BAR4_MASK) as u64
    }

    /// Offset inside the virtio-gpu BAR4 window when `gpa` falls into it.
    pub fn gpu_bar4_offset(&self, gpa: u64) -> Option<u32> {
        let base = self.gpu_bar4_base();
        (gpa >= base && gpa - base < virtio_modern::BAR_SIZE).then(|| (gpa - base) as u32)
    }

    /// Offset inside the virtio-input BAR4 window when `gpa` falls into it.
    pub fn input_bar4_offset(&self, gpa: u64) -> Option<u32> {
        let base = ((self.input_bar5 as u64) << 32) | (self.input_bar4 & GPU_BAR4_MASK) as u64;
        (gpa >= base && gpa - base < virtio_modern::BAR_SIZE).then(|| (gpa - base) as u32)
    }

    /// Offset inside the dedicated virtio-input pointer BAR4 window (`00:0B.0`).
    pub fn input_ptr_bar4_offset(&self, gpa: u64) -> Option<u32> {
        let base =
            ((self.input_ptr_bar5 as u64) << 32) | (self.input_ptr_bar4 & GPU_BAR4_MASK) as u64;
        (gpa >= base && gpa - base < virtio_modern::BAR_SIZE).then(|| (gpa - base) as u32)
    }

    /// Offset inside the virtio-net BAR4 window when `gpa` falls into it.
    pub fn net_bar4_offset(&self, gpa: u64) -> Option<u32> {
        let base = ((self.net_bar5 as u64) << 32) | (self.net_bar4 & GPU_BAR4_MASK) as u64;
        (gpa >= base && gpa - base < virtio_modern::BAR_SIZE).then(|| (gpa - base) as u32)
    }

    /// Offset inside the virtio-snd BAR4 window when `snd_present` and `gpa` falls into it.
    pub fn snd_bar4_offset(&self, gpa: u64) -> Option<u32> {
        if !self.snd_present {
            return None;
        }
        let base = ((self.snd_bar5 as u64) << 32) | (self.snd_bar4 & GPU_BAR4_MASK) as u64;
        (gpa >= base && gpa - base < virtio_modern::BAR_SIZE).then(|| (gpa - base) as u32)
    }

    /// Handle an `IN` (`is_in`) or `OUT` of `size` bytes (1, 2 or 4) on `port`
    /// (`0x0CF8..=0x0CFF`). `val` is the OUT data. Returns the IN result,
    /// zero-extended to 32 bits (0 for OUT).
    pub fn handle_io(&mut self, port: u16, size: u8, is_in: bool, val: u32) -> u32 {
        let bits = (size as u32) * 8;
        let size_mask: u32 = if bits >= 32 {
            u32::MAX
        } else {
            (1u32 << bits) - 1
        };
        let shift = ((port & 3) as u32) * 8;
        let in_data = port >= PCI_PORT_FIRST + 4;
        let cur = if in_data {
            self.cfg_read32()
        } else {
            self.config_addr
        };
        if is_in {
            // Bytes past the end of the dword (e.g. a 32-bit access at 0xCFE) read as ones.
            let v = ((cur as u64) | (u64::MAX << 32)) >> shift;
            (v as u32) & size_mask
        } else {
            let wmask = (((size_mask as u64) << shift) & 0xFFFF_FFFF) as u32;
            let new = (cur & !wmask) | (val.wrapping_shl(shift) & wmask);
            if in_data {
                self.cfg_write32(new);
            } else {
                self.config_addr = new;
            }
            0
        }
    }
}

// ============================================================================
// Host PCIe ECAM (MCFG) / Legacy CF8 Enumeration & Platform Hardware Summary (Card 35.1)
// ============================================================================

static HOST_HW_INFO: crate::smp::IrqSpinLock<hv_abi::HwInfo> =
    crate::smp::IrqSpinLock::new(hv_abi::HwInfo {
        rsdp_phys: 0,
        mcfg_base: 0,
        lapic_phys: 0,
        ioapic_phys: 0,
        hpet_phys: 0,
        tsc_khz: 0,
        rsdp_rev: 0,
        invariant_tsc: 0,
        pci_devices: 0,
        lapic_count: 0,
        ioapic_count: 0,
        mcfg_count: 0,
        bridge_vendor: 0,
        bridge_device: 0,
        tsc_source: 0,
        _pad: 0,
        _pad2: 0,
    });

#[derive(Clone, Copy, Default)]
struct PciDevLoc {
    present: bool,
    bus: u8,
    dev: u8,
    func: u8,
    vendor: u16,
    device: u16,
}

static HOST_NVME_PCI: crate::smp::IrqSpinLock<PciDevLoc> =
    crate::smp::IrqSpinLock::new(PciDevLoc {
        present: false,
        bus: 0,
        dev: 0,
        func: 0,
        vendor: 0,
        device: 0,
    });
static HOST_NIC_PCI: crate::smp::IrqSpinLock<PciDevLoc> = crate::smp::IrqSpinLock::new(PciDevLoc {
    present: false,
    bus: 0,
    dev: 0,
    func: 0,
    vendor: 0,
    device: 0,
});
static HOST_ECAM: crate::smp::IrqSpinLock<(u64, u64, u8, u8)> =
    crate::smp::IrqSpinLock::new((0, 0, 0, 0));

/// Read a 32-bit dword from host PCI/PCIe configuration space, using ACPI `MCFG` ECAM when
/// available and falling back to legacy `0x0CF8`/`0x0CFC` otherwise.
pub fn host_cfg_read(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    let (hhdm, mcfg_base, start_bus, end_bus) = *HOST_ECAM.lock();
    if mcfg_base != 0 && bus >= start_bus && bus <= end_bus {
        let paddr = mcfg_base
            + ((u64::from(bus) << 20)
                | (u64::from(dev) << 15)
                | (u64::from(func) << 12)
                | u64::from(off & !3));
        if crate::nvme::map_mmio_2m(hhdm, paddr) {
            // SAFETY: `paddr` is inside the ACPI MCFG ECAM window mapped uncached at `hhdm + paddr`.
            return unsafe { core::ptr::read_volatile((hhdm + paddr) as *const u32) };
        }
    }
    host_cf8_read(bus, dev, func, off)
}

/// Write a 32-bit dword to host PCI/PCIe configuration space, using ACPI `MCFG` ECAM when
/// available and falling back to legacy `0x0CF8`/`0x0CFC` otherwise.
pub fn host_cfg_write(bus: u8, dev: u8, func: u8, off: u8, val: u32) {
    let (hhdm, mcfg_base, start_bus, end_bus) = *HOST_ECAM.lock();
    if mcfg_base != 0 && bus >= start_bus && bus <= end_bus {
        let paddr = mcfg_base
            + ((u64::from(bus) << 20)
                | (u64::from(dev) << 15)
                | (u64::from(func) << 12)
                | u64::from(off & !3));
        if crate::nvme::map_mmio_2m(hhdm, paddr) {
            // SAFETY: `paddr` is inside the ACPI MCFG ECAM window mapped uncached at `hhdm + paddr`.
            unsafe { core::ptr::write_volatile((hhdm + paddr) as *mut u32, val) };
            return;
        }
    }
    host_cf8_write(bus, dev, func, off, val);
}

/// Return the host PCIe MCFG bus range `(mcfg_base, start_bus, end_bus)`.
pub fn host_ecam_range() -> (u64, u8, u8) {
    let (_, mcfg_base, start_bus, end_bus) = *HOST_ECAM.lock();
    (mcfg_base, start_bus, end_bus)
}

/// Return the boot-time platform hardware summary (ACPI RSDP/MADT/MCFG/HPET, TSC, host PCIe).
pub fn hw_info() -> hv_abi::HwInfo {
    *HOST_HW_INFO.lock()
}

/// Assemble a live 128-byte bare-metal hardware diagnostics report (`HwReport`, card 35.2).
pub fn hw_report() -> hv_abi::HwReport {
    let hw = *HOST_HW_INFO.lock();
    let nvme_pci = *HOST_NVME_PCI.lock();
    let nic_pci = *HOST_NIC_PCI.lock();
    let (cpu_flags, svm_asids) = crate::cpuid::svm_caps();
    let (free_pages, total_pages) = {
        let g = crate::memory::FRAMES.lock();
        match g.as_ref() {
            Some(f) => (f.free_frames() as u64, f.total_frames() as u64),
            None => (0, 0),
        }
    };
    let nvme_online = crate::nvme::present();
    let nvme_sectors = crate::nvme::sectors().unwrap_or(0);
    let nvme_safeguard_flags = crate::nvme::safeguard_status().unwrap_or(0);

    let net = crate::host_net::status();
    let (nic_backend, nic_link_up, nic_mac, nic_loc) = if net.backend != hv_abi::HW_NIC_NONE {
        (
            net.backend,
            net.link_up,
            net.mac,
            PciDevLoc {
                present: true,
                bus: net.bus,
                dev: net.dev,
                func: net.func,
                vendor: net.vendor,
                device: net.device,
            },
        )
    } else if nic_pci.present {
        (hv_abi::HW_NIC_PCI_OTHER, 0u8, [0; 6], nic_pci)
    } else {
        (hv_abi::HW_NIC_NONE, 0u8, [0; 6], nic_pci)
    };

    hv_abi::HwReport {
        cpu_flags,
        svm_asids,
        tsc_khz: crate::cpuid::tsc_khz(),
        tsc_source: crate::cpuid::tsc_source(),
        rsdp_rev: hw.rsdp_rev,
        nr_cpus: crate::smp::online_cpus() as u16,
        total_ram_mib: (total_pages * 4) / 1024,
        free_ram_mib: (free_pages * 4) / 1024,
        mcfg_base: hw.mcfg_base,
        pci_devices: hw.pci_devices,
        bridge_vendor: hw.bridge_vendor,
        bridge_device: hw.bridge_device,
        lapic_count: hw.lapic_count,
        nvme_present: u8::from(nvme_online || nvme_pci.present),
        nvme_bus: nvme_pci.bus,
        nvme_dev: nvme_pci.dev,
        nvme_func: nvme_pci.func,
        nvme_vendor: nvme_pci.vendor,
        nvme_device: nvme_pci.device,
        nvme_sectors,
        nvme_safeguard_flags,
        nic_present: u8::from(nic_backend != hv_abi::HW_NIC_NONE),
        nic_bus: nic_loc.bus,
        nic_dev: nic_loc.dev,
        nic_func: nic_loc.func,
        nic_vendor: nic_loc.vendor,
        nic_device: nic_loc.device,
        nic_mac,
        nic_link_up,
        nic_backend,
        rsdp_phys: hw.rsdp_phys,
        hpet_phys: hw.hpet_phys,
        ioapic_phys: hw.ioapic_phys,
        _reserved: [0; 16],
    }
}

fn host_cf8_read(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    let addr: u32 = 0x8000_0000
        | (u32::from(bus) << 16)
        | (u32::from(dev) << 11)
        | (u32::from(func) << 8)
        | u32::from(off & !3);
    // SAFETY: PCI configuration mechanism #1 ports 0x0CF8/0x0CFC are standard x86 I/O ports.
    unsafe {
        let v: u32;
        core::arch::asm!("out dx, eax", in("dx") PCI_PORT_FIRST, in("eax") addr, options(nomem, nostack));
        core::arch::asm!("in eax, dx", out("eax") v, in("dx") PCI_PORT_FIRST + 4, options(nomem, nostack));
        v
    }
}

fn host_cf8_write(bus: u8, dev: u8, func: u8, off: u8, val: u32) {
    let addr: u32 = 0x8000_0000
        | (u32::from(bus) << 16)
        | (u32::from(dev) << 11)
        | (u32::from(func) << 8)
        | u32::from(off & !3);
    // SAFETY: PCI configuration mechanism #1 ports 0x0CF8/0x0CFC are standard x86 I/O ports.
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") PCI_PORT_FIRST, in("eax") addr, options(nomem, nostack));
        core::arch::asm!("out dx, eax", in("dx") PCI_PORT_FIRST + 4, in("eax") val, options(nomem, nostack));
    }
}

/// Probe host PCIe buses using ACPI `MCFG` ECAM when available (Q35 / AMD Zen) with automatic
/// fallback to legacy `0x0CF8`/`0x0CFC` (i440fx `-M pc`), and record the platform `HwInfo`.
pub fn host_init(hhdm: u64, acpi: arch_x86_64::acpi::AcpiHwInfo) {
    *HOST_ECAM.lock() = (hhdm, acpi.mcfg_base, acpi.mcfg_start_bus, acpi.mcfg_end_bus);
    let use_ecam = acpi.mcfg_base != 0 && crate::nvme::map_mmio_2m(hhdm, acpi.mcfg_base);
    let read_cfg = |bus: u8, dev: u8, func: u8, off: u8| -> u32 {
        if use_ecam && bus < 2 {
            let paddr = acpi.mcfg_base
                + ((u64::from(bus) << 20)
                    | (u64::from(dev) << 15)
                    | (u64::from(func) << 12)
                    | u64::from(off & !3));
            // SAFETY: `mcfg_base` for buses `0..2` (2 MiB) was mapped uncached via `map_mmio_2m`.
            unsafe { core::ptr::read_volatile((hhdm + paddr) as *const u32) }
        } else {
            host_cf8_read(bus, dev, func, off)
        }
    };

    let mut count = 0u16;
    let mut nvme_loc = PciDevLoc::default();
    let mut nic_loc = PciDevLoc::default();
    let bridge_id = read_cfg(0, 0, 0, 0x00);
    let bridge_vendor = (bridge_id & 0xFFFF) as u16;
    let bridge_device = (bridge_id >> 16) as u16;

    for bus in 0..8u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let id = read_cfg(bus, dev, func, 0x00);
                if id == 0xFFFF_FFFF || (id & 0xFFFF) == 0xFFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                count = count.saturating_add(1);
                let vendor = (id & 0xFFFF) as u16;
                let device = (id >> 16) as u16;
                let class_reg = read_cfg(bus, dev, func, 0x08);
                let class = (class_reg >> 24) & 0xFF;
                let subclass = (class_reg >> 16) & 0xFF;
                let prog_if = (class_reg >> 8) & 0xFF;
                if class == 0x01 && subclass == 0x08 && prog_if == 0x02 && !nvme_loc.present {
                    nvme_loc = PciDevLoc {
                        present: true,
                        bus,
                        dev,
                        func,
                        vendor,
                        device,
                    };
                }
                if class == 0x02 {
                    let is_e1000e = vendor == 0x8086 && (device == 0x10D3 || device == 0x100E);
                    if !nic_loc.present || is_e1000e {
                        nic_loc = PciDevLoc {
                            present: true,
                            bus,
                            dev,
                            func,
                            vendor,
                            device,
                        };
                    }
                }
                if func == 0 {
                    let hdr = (read_cfg(bus, dev, 0, 0x0C) >> 16) & 0xFF;
                    if hdr & 0x80 == 0 {
                        break;
                    }
                }
            }
        }
    }
    *HOST_NVME_PCI.lock() = nvme_loc;
    *HOST_NIC_PCI.lock() = nic_loc;

    let info = hv_abi::HwInfo {
        rsdp_phys: acpi.rsdp_phys,
        mcfg_base: acpi.mcfg_base,
        lapic_phys: acpi.lapic_phys,
        ioapic_phys: acpi.ioapic_phys,
        hpet_phys: acpi.hpet_phys,
        tsc_khz: crate::cpuid::tsc_khz(),
        rsdp_rev: acpi.rsdp_rev,
        invariant_tsc: u8::from(crate::cpuid::has_invariant_tsc()),
        pci_devices: count,
        lapic_count: acpi.lapic_count,
        ioapic_count: acpi.ioapic_count,
        mcfg_count: acpi.mcfg_count,
        bridge_vendor,
        bridge_device,
        tsc_source: crate::cpuid::tsc_source(),
        _pad: 0,
        _pad2: 0,
    };
    *HOST_HW_INFO.lock() = info;
    arch_x86_64::serial_println!(
        "[pci] host scan: mode={} mcfg={:#x} bridge={:04x}:{:04x} devices={}",
        if use_ecam { "ecam" } else { "cf8" },
        acpi.mcfg_base,
        bridge_vendor,
        bridge_device,
        count
    );
}
