#![no_std]

//! Linux x86-64 bzImage parser, BootParams (zero-page), and E820 definitions.

pub const BOOT_FLAG_OFFSET: usize = 0x1FE;
pub const BOOT_FLAG_MAGIC: u16 = 0xAA55;
pub const HEADER_MAGIC_OFFSET: usize = 0x202;
pub const HEADER_MAGIC: u32 = 0x5372_6448; // "HdrS"

pub const E820_MAX_ENTRIES: usize = 128;
pub const E820_RAM: u32 = 1;
pub const E820_RESERVED: u32 = 2;

pub const LOADER_TYPE_UNDEFINED: u8 = 0xFF;

pub const GUEST_GDT_GPA: u64 = 0x0000_1000;
pub const GUEST_PML4_GPA: u64 = 0x0000_2000;
pub const GUEST_PDPT_GPA: u64 = 0x0000_3000;
pub const GUEST_PD_GPA: u64 = 0x0000_4000;
pub const GUEST_STACK_TOP: u64 = 0x0000_6FF0;
pub const GUEST_BOOT_PARAMS_GPA: u64 = 0x0000_7000;
pub const GUEST_CMDLINE_GPA: u64 = 0x0000_8000;
pub const GUEST_KERNEL_GPA: u64 = 0x0010_0000;
pub const GUEST_INITRD_GPA: u64 = 0x0080_0000;
pub const LINUX_GUEST_RAM_BYTES: usize = 16 * 1024 * 1024;

#[repr(C, packed)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct E820Entry {
    pub addr: u64,
    pub size: u64,
    pub entry_type: u32,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct SetupHeader {
    pub setup_sects: u8,
    pub root_flags: u16,
    pub syssize: u32,
    pub ram_size: u16,
    pub vid_mode: u16,
    pub root_dev: u16,
    pub boot_flag: u16,
    pub jump: u16,
    pub header: u32,
    pub version: u16,
    pub realmode_swtch: u32,
    pub start_sys_seg: u16,
    pub kernel_version: u16,
    pub type_of_loader: u8,
    pub loadflags: u8,
    pub setup_move_size: u16,
    pub code32_start: u32,
    pub ramdisk_image: u32,
    pub ramdisk_size: u32,
    pub bootsect_kludge: u32,
    pub heap_end_ptr: u16,
    pub ext_loader_ver: u8,
    pub ext_loader_type: u8,
    pub cmd_line_ptr: u32,
    pub initrd_addr_max: u32,
    pub kernel_alignment: u32,
    pub relocatable_kernel: u8,
    pub min_alignment: u8,
    pub xloadflags: u16,
    pub cmdline_size: u32,
    pub hardware_subarch: u32,
    pub hardware_subarch_data: u64,
    pub payload_offset: u32,
    pub payload_length: u32,
    pub setup_data: u64,
    pub pref_address: u64,
    pub init_size: u32,
    pub handover_offset: u32,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct BootParams {
    pub _screen_info: [u8; 0x40],
    pub _apm_bios_info: [u8; 0x14],
    pub _pad2: [u8; 4],
    pub tboot_addr: u64,
    pub ist_info: [u8; 0x10],
    pub _pad3: [u8; 0x10],
    pub hd0_info: [u8; 0x10],
    pub hd1_info: [u8; 0x10],
    pub _sys_desc_table: [u8; 0x10],
    pub _olpc_ofw_header: [u8; 0x10],
    pub ext_ramdisk_image: u32,
    pub ext_ramdisk_size: u32,
    pub ext_cmd_line_ptr: u32,
    pub _pad4: [u8; 0x74],
    pub edid_info: [u8; 0x80],
    pub efi_info: [u8; 0x20],
    pub alt_mem_k: u32,
    pub scratch: u32,
    pub e820_entries: u8,
    pub eddbuf_entries: u8,
    pub edd_mbr_sig_buf_entries: u8,
    pub kbd_status: u8,
    pub secure_boot: u8,
    pub _pad5: [u8; 2],
    pub sentinel: u8,
    pub _pad6: [u8; 1],
    pub hdr: SetupHeader,
    pub _pad7: [u8; 0x290 - 0x1f1 - core::mem::size_of::<SetupHeader>()],
    pub edd_mbr_sig_buffer: [u32; 16],
    pub e820_table: [E820Entry; E820_MAX_ENTRIES],
    pub _pad8: [u8; 0x30],
    pub eddbuf: [u8; 0x1ec],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootParseError {
    TooSmall,
    BadBootFlag,
    BadHeaderMagic,
    UnsupportedProtocol,
    TruncatedPayload,
}

#[derive(Clone, Copy, Debug)]
pub struct ParsedBzImage<'a> {
    pub setup_sects: usize,
    pub protocol_version: u16,
    pub code32_start: u32,
    pub entry64_gpa: u64,
    pub protected_mode: &'a [u8],
}

pub fn parse_bzimage(image: &[u8]) -> Result<ParsedBzImage<'_>, BootParseError> {
    if image.len() < 0x268 {
        return Err(BootParseError::TooSmall);
    }
    let boot_flag = u16::from_le_bytes([image[BOOT_FLAG_OFFSET], image[BOOT_FLAG_OFFSET + 1]]);
    if boot_flag != BOOT_FLAG_MAGIC {
        return Err(BootParseError::BadBootFlag);
    }
    let magic = u32::from_le_bytes([
        image[HEADER_MAGIC_OFFSET],
        image[HEADER_MAGIC_OFFSET + 1],
        image[HEADER_MAGIC_OFFSET + 2],
        image[HEADER_MAGIC_OFFSET + 3],
    ]);
    if magic != HEADER_MAGIC {
        return Err(BootParseError::BadHeaderMagic);
    }
    let version = u16::from_le_bytes([image[0x206], image[0x207]]);
    if version < 0x0206 {
        return Err(BootParseError::UnsupportedProtocol);
    }
    let raw_sects = image[0x1F1];
    let setup_sects = if raw_sects == 0 { 4 } else { raw_sects as usize };
    let payload_off = (setup_sects + 1) * 512;
    if image.len() <= payload_off {
        return Err(BootParseError::TruncatedPayload);
    }
    let code32_start = u32::from_le_bytes([image[0x214], image[0x215], image[0x216], image[0x217]]);
    let load_base = if code32_start == 0 {
        GUEST_KERNEL_GPA
    } else {
        code32_start as u64
    };
    Ok(ParsedBzImage {
        setup_sects,
        protocol_version: version,
        code32_start,
        entry64_gpa: load_base + 0x200,
        protected_mode: &image[payload_off..],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn boot_params_layout_matches_linux_abi() {
        assert_eq!(size_of::<BootParams>(), 4096);
        assert_eq!(offset_of!(BootParams, e820_entries), 0x1E8);
        assert_eq!(offset_of!(BootParams, hdr), 0x1F1);
        assert_eq!(offset_of!(BootParams, e820_table), 0x2D0);
    }

    #[test]
    fn parse_valid_bzimage() {
        let mut img = [0u8; 5 * 512 + 64];
        img[0x1F1] = 4;
        img[0x1FE..0x200].copy_from_slice(&BOOT_FLAG_MAGIC.to_le_bytes());
        img[0x202..0x206].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
        img[0x206..0x208].copy_from_slice(&0x020Fu16.to_le_bytes());
        img[0x214..0x218].copy_from_slice(&0x0010_0000u32.to_le_bytes());
        let parsed = parse_bzimage(&img).expect("valid bzImage");
        assert_eq!(parsed.setup_sects, 4);
        assert_eq!(parsed.entry64_gpa, 0x0010_0200);
        assert_eq!(parsed.protected_mode.len(), 64);
    }
}
