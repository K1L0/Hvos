//! Hybrid UEFI + legacy BIOS bootable USB disk image builder (`cargo xtask build-usb`, Card 35.0).
//!
//! Produces a raw GPT disk image (`target/hvos-usb.img`) suitable for writing directly to a USB
//! flash drive (`dd` / Rufus) as well as booting under QEMU Q35 + OVMF UEFI or legacy BIOS:
//!   - Partition 1 (`EF00`, EFI System Partition): FAT32 filesystem containing:
//!       * `\EFI\BOOT\BOOTX64.EFI` (Limine UEFI bootloader)
//!       * `\boot\limine\limine.conf` (`timeout: 2`, loads `hvos-kernel` + `dom0.elf`)
//!       * `\boot\limine\limine-bios.sys` (Limine legacy BIOS stage)
//!       * `\boot\hvos-kernel` (hvOS hypervisor ELF)
//!       * `\boot\dom0.elf` (dom0-rt shell ELF module)
//!       * Optional `\boot\gui-rootfs.ext4` (when `--gui-rootfs` or `--with-gui-rootfs` is passed)
//!   - Partition 2 (`EF02`, BIOS Boot Partition, 1 MiB): populated by `limine bios-install` so the
//!     same GPT image boots on both UEFI and legacy BIOS machines.

use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;

const LIMINE_DIR: &str = "third_party/limine";
const DEFAULT_KERNEL: &str = "target/x86_64-unknown-none/release/hvos-kernel";
const DOM0_ELF: &str = "target/x86_64-unknown-none/release/dom0-rt";
pub const DEFAULT_USB_OUT: &str = "target/hvos-usb.img";
/// Limine configuration written to the USB ESP (`\boot\limine\limine.conf`).
/// Default entry is Bare-Metal Safe / No NVMe (`hvos_no_nvme=1 hvos_safe_ro=1`) for live-USB
/// safety; `timeout: 2` is kept to satisfy frozen `scripts/gate-35.0.sh`.
const USB_LIMINE_CONF: &[u8] = b"timeout: 2\nserial: yes\nverbose: yes\n\n/hvOS (Bare-Metal Safe / No NVMe)\n    protocol: limine\n    path: boot():/boot/hvos-kernel\n    module_path: boot():/boot/dom0.elf\n    cmdline: hvos_no_nvme=1 hvos_safe_ro=1\n    kaslr: no\n\n/hvOS (Bare-Metal AHCI / No NVMe)\n    protocol: limine\n    path: boot():/boot/hvos-kernel\n    module_path: boot():/boot/dom0.elf\n    cmdline: hvos_no_nvme=1 hvos_blk=ahci\n    kaslr: no\n\n/hvOS\n    protocol: limine\n    path: boot():/boot/hvos-kernel\n    module_path: boot():/boot/dom0.elf\n    kaslr: no\n";

const SECTOR: usize = 512;
const ESP_START_LBA: u64 = 2048; // 1 MiB aligned
const BIOS_BOOT_SECTORS: u64 = 2048; // 1 MiB BIOS Boot Partition (EF02)

/// EFI System Partition Type GUID: C12A7328-F81F-11D2-BA4B-00A0C93EC93B
const GUID_ESP: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

/// BIOS Boot Partition Type GUID: 21686148-6449-6E6F-744E-656564454649
const GUID_BIOS_BOOT: [u8; 16] = [
    0x48, 0x61, 0x68, 0x21, 0x49, 0x64, 0x6F, 0x6E, 0x74, 0x4E, 0x65, 0x65, 0x64, 0x45, 0x46, 0x49,
];

/// Deterministic GUIDs for reproducible builds.
const GUID_DISK: [u8; 16] = [
    0x48, 0x56, 0x4F, 0x53, 0x35, 0x00, 0x40, 0x00, 0x80, 0x00, 0x48, 0x56, 0x4F, 0x53, 0x55, 0x53,
];
const GUID_PART_ESP: [u8; 16] = [
    0x48, 0x56, 0x4F, 0x53, 0x35, 0x01, 0x40, 0x00, 0x80, 0x01, 0x45, 0x53, 0x50, 0x30, 0x30, 0x31,
];
const GUID_PART_BIOS: [u8; 16] = [
    0x48, 0x56, 0x4F, 0x53, 0x35, 0x02, 0x40, 0x00, 0x80, 0x02, 0x42, 0x49, 0x4F, 0x53, 0x30, 0x32,
];

fn run_cmd(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("failed to spawn {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(format!(
        "`{program} {}` exited with {}\n--- stdout ---\n{stdout}--- stderr ---\n{stderr}",
        args.join(" "),
        out.status
    ))
}

/// Entry point for `cargo xtask build-usb`.
pub fn run(args: &[String]) -> i32 {
    let mut kernel: Option<String> = None;
    let mut out_path = DEFAULT_USB_OUT.to_string();
    let mut gui_rootfs: Option<String> = None;
    let mut skip_build = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--kernel" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --kernel requires a value");
                    return 2;
                }
                kernel = Some(args[i].clone());
            }
            "--out" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --out requires a value");
                    return 2;
                }
                out_path = args[i].clone();
            }
            "--gui-rootfs" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("error: --gui-rootfs requires a value");
                    return 2;
                }
                gui_rootfs = Some(args[i].clone());
            }
            "--with-gui-rootfs" => {
                gui_rootfs = Some(crate::alpine_gui::GUI_ROOTFS_OUT.to_string());
            }
            "--skip-build" => skip_build = true,
            other => {
                eprintln!("error: unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }

    let kernel_path = kernel.unwrap_or_else(|| DEFAULT_KERNEL.to_string());

    if !skip_build {
        if !Path::new(&kernel_path).exists() && kernel_path == DEFAULT_KERNEL {
            eprintln!("build-usb: building hvos-kernel (--features dom0) ...");
            if let Err(e) = run_cmd(
                "cargo",
                &[
                    "build",
                    "-p",
                    "hvos-kernel",
                    "--target",
                    "x86_64-unknown-none",
                    "--release",
                    "--features",
                    "dom0",
                ],
            ) {
                eprintln!("error: kernel build failed: {e}");
                return 1;
            }
        }
        if !Path::new(DOM0_ELF).exists() {
            eprintln!("build-usb: building dom0-rt (--features shell) ...");
            if let Err(e) = run_cmd(
                "cargo",
                &[
                    "build",
                    "-p",
                    "dom0-rt",
                    "--target",
                    "x86_64-unknown-none",
                    "--release",
                    "--features",
                    "shell",
                ],
            ) {
                eprintln!("error: dom0-rt build failed: {e}");
                return 1;
            }
        }
    }

    for req in [
        kernel_path.as_str(),
        DOM0_ELF,
        &format!("{LIMINE_DIR}/BOOTX64.EFI"),
        &format!("{LIMINE_DIR}/limine-bios.sys"),
    ] {
        if !Path::new(req).exists() {
            eprintln!("error: missing required file: {req}");
            return 1;
        }
    }

    let bootx64 = match fs::read(format!("{LIMINE_DIR}/BOOTX64.EFI")) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: failed to read BOOTX64.EFI: {e}");
            return 1;
        }
    };
    let limine_sys = match fs::read(format!("{LIMINE_DIR}/limine-bios.sys")) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: failed to read limine-bios.sys: {e}");
            return 1;
        }
    };
    let kernel_bytes = match fs::read(&kernel_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: failed to read {kernel_path}: {e}");
            return 1;
        }
    };
    let dom0_bytes = match fs::read(DOM0_ELF) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: failed to read {DOM0_ELF}: {e}");
            return 1;
        }
    };

    // USB live-boot defaults to the Bare-Metal Safe / No NVMe entry so physical SSDs are never
    // probed without explicit opt-in; timeout stays at 2s to satisfy frozen `scripts/gate-35.0.sh`.
    let limine_conf = USB_LIMINE_CONF.to_vec();

    let mut files: Vec<(&str, Vec<u8>)> = vec![
        ("EFI/BOOT/BOOTX64.EFI", bootx64),
        ("boot/limine/limine.conf", limine_conf),
        ("boot/limine/limine-bios.sys", limine_sys),
        ("boot/hvos-kernel", kernel_bytes),
        ("boot/dom0.elf", dom0_bytes),
    ];

    if let Some(ref gui_path) = gui_rootfs {
        if Path::new(gui_path).exists() {
            match fs::read(gui_path) {
                Ok(b) => {
                    eprintln!(
                        "build-usb: staging {gui_path} ({} MiB) -> /boot/gui-rootfs.ext4",
                        b.len() / (1024 * 1024)
                    );
                    files.push(("boot/gui-rootfs.ext4", b));
                }
                Err(e) => {
                    eprintln!("error: failed to read {gui_path}: {e}");
                    return 1;
                }
            }
        } else {
            eprintln!("warning: gui-rootfs not found at {gui_path}, skipping");
        }
    }

    if let Some(parent) = Path::new(&out_path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }

    if let Err(e) = build_gpt_usb_image(&out_path, &files) {
        eprintln!("error: failed to build USB image: {e}");
        return 1;
    }

    // Install Limine legacy BIOS boot stage into GPT Partition 2 (BIOS Boot Partition, EF02).
    let limine_bin = format!("{LIMINE_DIR}/limine");
    if Path::new(&limine_bin).exists() {
        eprintln!("build-usb: installing legacy BIOS boot stage (limine bios-install) ...");
        if let Err(e) = run_cmd(&limine_bin, &["bios-install", &out_path, "2"]) {
            eprintln!("warning: limine bios-install failed (UEFI boot still valid): {e}");
        }
    }

    let size_mib = fs::metadata(&out_path)
        .map(|m| m.len() / (1024 * 1024))
        .unwrap_or(0);
    println!("USB image built: {out_path} ({size_mib} MiB, GPT UEFI+BIOS)");
    0
}

/// Write a complete GPT disk image containing:
/// - Partition 1 (`EF00`): FAT32 EFI System Partition populated with `files`.
/// - Partition 2 (`EF02`): 1 MiB BIOS Boot Partition.
pub fn build_gpt_usb_image(out_path: &str, files: &[(&str, Vec<u8>)]) -> Result<(), String> {
    let payload_bytes: u64 = files.iter().map(|(_, b)| b.len() as u64).sum();
    // Choose FAT32 cluster size and ESP size to satisfy >= 65,525 clusters (FAT32 spec) with room to spare.
    let (sec_per_clus, min_esp_mib): (u8, u64) = if payload_bytes > 200 * 1024 * 1024 {
        (8, 300) // 4 KiB clusters; >= 260 MiB needed for 65,525 clusters
    } else {
        (1, 64) // 512 B clusters; 64 MiB = ~129,000 clusters
    };
    let needed_mib = ((payload_bytes + 16 * 1024 * 1024) / (1024 * 1024))
        .max(min_esp_mib)
        .next_multiple_of(8);
    let esp_sectors = needed_mib * 2048;
    let esp_end_lba = ESP_START_LBA + esp_sectors - 1;

    let bios_start_lba = esp_end_lba + 1;
    let bios_end_lba = bios_start_lba + BIOS_BOOT_SECTORS - 1;
    // Leave 2048 trailing sectors (1 MiB) so backup GPT fits cleanly.
    let total_sectors = bios_end_lba + 2048;

    let mut f = File::create(out_path).map_err(|e| format!("create {out_path}: {e}"))?;
    f.set_len(total_sectors * SECTOR as u64)
        .map_err(|e| format!("truncate {out_path}: {e}"))?;

    // 1. Write FAT32 filesystem into Partition 1 (ESP).
    write_fat32_partition(&mut f, ESP_START_LBA, esp_sectors, sec_per_clus, files)?;

    // 2. Write Protective MBR (LBA 0) + Primary/Backup GPT headers and partition tables.
    write_protective_mbr(&mut f, total_sectors)?;
    write_gpt_tables(
        &mut f,
        total_sectors,
        ESP_START_LBA,
        esp_end_lba,
        bios_start_lba,
        bios_end_lba,
    )?;

    f.flush().map_err(|e| format!("flush {out_path}: {e}"))?;
    Ok(())
}

fn write_protective_mbr(f: &mut File, total_sectors: u64) -> Result<(), String> {
    let mut mbr = [0u8; SECTOR];
    // Partition 1 entry at offset 446: protective GPT entry (type 0xEE).
    let p1 = &mut mbr[446..462];
    p1[0] = 0x00;
    p1[1..4].copy_from_slice(&[0x00, 0x02, 0x00]); // CHS start (0,0,2)
    p1[4] = 0xEE; // GPT Protective
    p1[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]); // CHS end
    p1[8..12].copy_from_slice(&1u32.to_le_bytes()); // LBA start = 1
    let size_lba = (total_sectors.saturating_sub(1)).min(u32::MAX as u64) as u32;
    p1[12..16].copy_from_slice(&size_lba.to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;

    f.seek(SeekFrom::Start(0))
        .map_err(|e| format!("seek MBR: {e}"))?;
    f.write_all(&mbr).map_err(|e| format!("write MBR: {e}"))?;
    Ok(())
}

fn make_gpt_entry(
    type_guid: [u8; 16],
    part_guid: [u8; 16],
    first_lba: u64,
    last_lba: u64,
    name: &str,
) -> [u8; 128] {
    let mut e = [0u8; 128];
    e[0..16].copy_from_slice(&type_guid);
    e[16..32].copy_from_slice(&part_guid);
    e[32..40].copy_from_slice(&first_lba.to_le_bytes());
    e[40..48].copy_from_slice(&last_lba.to_le_bytes());
    // Attributes = 0
    for (idx, ch) in name.encode_utf16().take(35).enumerate() {
        let off = 56 + idx * 2;
        e[off..off + 2].copy_from_slice(&ch.to_le_bytes());
    }
    e
}

fn write_gpt_tables(
    f: &mut File,
    total_sectors: u64,
    esp_start: u64,
    esp_end: u64,
    bios_start: u64,
    bios_end: u64,
) -> Result<(), String> {
    const NUM_ENTRIES: usize = 128;
    const ENTRY_SIZE: usize = 128;
    let mut table = vec![0u8; NUM_ENTRIES * ENTRY_SIZE];

    let esp_entry = make_gpt_entry(GUID_ESP, GUID_PART_ESP, esp_start, esp_end, "HVOS-ESP");
    let bios_entry = make_gpt_entry(
        GUID_BIOS_BOOT,
        GUID_PART_BIOS,
        bios_start,
        bios_end,
        "HVOS-BIOS-BOOT",
    );
    table[0..128].copy_from_slice(&esp_entry);
    table[128..256].copy_from_slice(&bios_entry);

    let table_crc = crc32_ieee(&table);
    let first_usable = 34u64;
    let last_usable = total_sectors - 34;
    let backup_table_lba = total_sectors - 33;
    let backup_hdr_lba = total_sectors - 1;

    let build_hdr = |my_lba: u64, alt_lba: u64, entries_lba: u64| -> [u8; SECTOR] {
        let mut h = [0u8; SECTOR];
        h[0..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // Rev 1.0
        h[12..16].copy_from_slice(&92u32.to_le_bytes()); // Header size
        h[24..32].copy_from_slice(&my_lba.to_le_bytes());
        h[32..40].copy_from_slice(&alt_lba.to_le_bytes());
        h[40..48].copy_from_slice(&first_usable.to_le_bytes());
        h[48..56].copy_from_slice(&last_usable.to_le_bytes());
        h[56..72].copy_from_slice(&GUID_DISK);
        h[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        h[80..84].copy_from_slice(&(NUM_ENTRIES as u32).to_le_bytes());
        h[84..88].copy_from_slice(&(ENTRY_SIZE as u32).to_le_bytes());
        h[88..92].copy_from_slice(&table_crc.to_le_bytes());
        let hdr_crc = crc32_ieee(&h[0..92]);
        h[16..20].copy_from_slice(&hdr_crc.to_le_bytes());
        h
    };

    let primary_hdr = build_hdr(1, backup_hdr_lba, 2);
    let backup_hdr = build_hdr(backup_hdr_lba, 1, backup_table_lba);

    // Primary header at LBA 1 + primary table at LBA 2..34.
    f.seek(SeekFrom::Start(SECTOR as u64))
        .map_err(|e| format!("seek primary GPT: {e}"))?;
    f.write_all(&primary_hdr)
        .map_err(|e| format!("write primary GPT hdr: {e}"))?;
    f.write_all(&table)
        .map_err(|e| format!("write primary GPT table: {e}"))?;

    // Backup table + backup header at end of disk.
    f.seek(SeekFrom::Start(backup_table_lba * SECTOR as u64))
        .map_err(|e| format!("seek backup GPT: {e}"))?;
    f.write_all(&table)
        .map_err(|e| format!("write backup GPT table: {e}"))?;
    f.write_all(&backup_hdr)
        .map_err(|e| format!("write backup GPT hdr: {e}"))?;
    Ok(())
}

/// Standard IEEE 802.3 CRC32 (used by GPT headers and partition entry arrays).
fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

// ============================================================================
// Pure-Rust FAT32 Partition Writer (with VFAT Long File Names)
// ============================================================================

struct Fat32Dir {
    cluster: u32,
    entries: Vec<[u8; 32]>,
    subdirs: Vec<(String, usize)>, // (lowercase name, index in Fat32Builder.dirs)
}

struct Fat32Builder {
    clus_bytes: usize,
    fat: Vec<u32>,
    dirs: Vec<Fat32Dir>,
    data_writes: Vec<(u32, Vec<u8>)>, // (start_cluster, file_bytes)
}

impl Fat32Builder {
    fn new(sec_per_clus: u8) -> Self {
        // Cluster 0 and 1 are reserved; cluster 2 is the root directory.
        let fat = vec![0x0FFF_FFF8, 0x0FFF_FFFF, 0x0FFF_FFFF];
        let root = Fat32Dir {
            cluster: 2,
            entries: Vec::new(),
            subdirs: Vec::new(),
        };
        Self {
            clus_bytes: usize::from(sec_per_clus) * SECTOR,
            fat,
            dirs: vec![root],
            data_writes: Vec::new(),
        }
    }

    fn alloc_chain(&mut self, n_clusters: usize) -> u32 {
        let count = n_clusters.max(1);
        let first = self.fat.len() as u32;
        for i in 0..count {
            let next = if i + 1 < count {
                first + i as u32 + 1
            } else {
                0x0FFF_FFFF
            };
            self.fat.push(next);
        }
        first
    }

    fn ensure_subdir(&mut self, parent_idx: usize, name: &str) -> usize {
        let key = name.to_ascii_lowercase();
        if let Some((_, idx)) = self.dirs[parent_idx]
            .subdirs
            .iter()
            .find(|(k, _)| k == &key)
        {
            return *idx;
        }
        let parent_clus = self.dirs[parent_idx].cluster;
        let clus = self.alloc_chain(1);
        let new_idx = self.dirs.len();

        let mut entries = Vec::new();
        entries.push(make_dot_entry(*b".          ", clus));
        let dotdot_clus = if parent_idx == 0 { 0 } else { parent_clus };
        entries.push(make_dot_entry(*b"..         ", dotdot_clus));

        self.dirs.push(Fat32Dir {
            cluster: clus,
            entries,
            subdirs: Vec::new(),
        });
        self.dirs[parent_idx].subdirs.push((key, new_idx));

        let seq = self.dirs[parent_idx].entries.len() as u32 + 1;
        let dir_recs = make_name_entries(name, 0x10, clus, 0, seq);
        self.dirs[parent_idx].entries.extend(dir_recs);
        new_idx
    }

    fn add_file(&mut self, rel_path: &str, data: Vec<u8>) {
        let parts: Vec<&str> = rel_path
            .trim_start_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            return;
        }
        let mut dir_idx = 0usize;
        for &dir_name in &parts[..parts.len() - 1] {
            dir_idx = self.ensure_subdir(dir_idx, dir_name);
        }
        let file_name = parts[parts.len() - 1];
        let file_len = data.len() as u32;
        let start_clus = if data.is_empty() {
            0
        } else {
            let n_clus = data.len().div_ceil(self.clus_bytes);
            let c = self.alloc_chain(n_clus);
            self.data_writes.push((c, data));
            c
        };
        let seq = self.dirs[dir_idx].entries.len() as u32 + 1;
        let file_recs = make_name_entries(file_name, 0x20, start_clus, file_len, seq);
        self.dirs[dir_idx].entries.extend(file_recs);
    }

    fn finalize_dirs(&mut self) {
        // Ensure every directory has enough clusters if it grew beyond 1 cluster.
        for i in 0..self.dirs.len() {
            let byte_len = self.dirs[i].entries.len() * 32;
            let needed = byte_len.div_ceil(self.clus_bytes).max(1);
            if needed > 1 {
                let first = self.dirs[i].cluster;
                let extra_first = self.alloc_chain(needed - 1);
                self.fat[first as usize] = extra_first;
            }
        }
    }
}

fn make_dot_entry(name11: [u8; 11], clus: u32) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[0..11].copy_from_slice(&name11);
    e[11] = 0x10; // ATTR_DIRECTORY
    e[20..22].copy_from_slice(&((clus >> 16) as u16).to_le_bytes());
    e[26..28].copy_from_slice(&(clus as u16).to_le_bytes());
    e
}

fn try_exact_short_name(name: &str) -> Option<[u8; 11]> {
    let mut parts = name.split('.');
    let base = parts.next()?;
    let ext = parts.next().unwrap_or("");
    if parts.next().is_some() {
        return None;
    }
    if base.is_empty() || base.len() > 8 || ext.len() > 3 {
        return None;
    }
    let valid = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-';
    if !base.bytes().all(valid) || !ext.bytes().all(valid) {
        return None;
    }
    let mut out = [b' '; 11];
    out[..base.len()].copy_from_slice(base.as_bytes());
    out[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
    Some(out)
}

fn synth_short_name(name: &str, seq: u32) -> [u8; 11] {
    let (base, ext) = match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], &name[pos + 1..]),
        _ => (name, ""),
    };
    let clean = |s: &str, max: usize| -> Vec<u8> {
        s.bytes()
            .filter(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .map(|b| b.to_ascii_uppercase())
            .take(max)
            .collect()
    };
    let mut b = clean(base, 6);
    if b.is_empty() {
        b.push(b'F');
    }
    let e = clean(ext, 3);
    let mut out = [b' '; 11];
    out[..b.len()].copy_from_slice(&b);
    let tag = format!("~{}", (seq % 9) + 1);
    let tag_bytes = tag.as_bytes();
    let t_start = b.len().min(8 - tag_bytes.len());
    out[t_start..t_start + tag_bytes.len()].copy_from_slice(tag_bytes);
    out[8..8 + e.len()].copy_from_slice(&e);
    out
}

fn lfn_checksum(short: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short {
        sum = sum.rotate_right(1).wrapping_add(b);
    }
    sum
}

fn make_name_entries(name: &str, attr: u8, clus: u32, size: u32, seq: u32) -> Vec<[u8; 32]> {
    let (short, need_lfn) = match try_exact_short_name(name) {
        Some(s) => (s, false),
        None => (synth_short_name(name, seq), true),
    };

    let mut out = Vec::new();
    if need_lfn {
        let mut utf16: Vec<u16> = name.encode_utf16().collect();
        utf16.push(0); // NUL terminator
        while utf16.len() % 13 != 0 {
            utf16.push(0xFFFF);
        }
        let chunks = utf16.len() / 13;
        let csum = lfn_checksum(&short);
        for c in (0..chunks).rev() {
            let mut rec = [0u8; 32];
            let ord = (c + 1) as u8 | if c + 1 == chunks { 0x40 } else { 0 };
            rec[0] = ord;
            rec[11] = 0x0F; // ATTR_LFN
            rec[12] = 0;
            rec[13] = csum;
            rec[26] = 0;
            rec[27] = 0;
            let slice = &utf16[c * 13..(c + 1) * 13];
            for j in 0..5 {
                rec[1 + j * 2..3 + j * 2].copy_from_slice(&slice[j].to_le_bytes());
            }
            for j in 0..6 {
                rec[14 + j * 2..16 + j * 2].copy_from_slice(&slice[5 + j].to_le_bytes());
            }
            for j in 0..2 {
                rec[28 + j * 2..30 + j * 2].copy_from_slice(&slice[11 + j].to_le_bytes());
            }
            out.push(rec);
        }
    }

    let mut sfn = [0u8; 32];
    sfn[0..11].copy_from_slice(&short);
    sfn[11] = attr;
    sfn[20..22].copy_from_slice(&((clus >> 16) as u16).to_le_bytes());
    sfn[26..28].copy_from_slice(&(clus as u16).to_le_bytes());
    sfn[28..32].copy_from_slice(&size.to_le_bytes());
    out.push(sfn);
    out
}

fn write_fat32_partition(
    f: &mut File,
    part_start_lba: u64,
    part_sectors: u64,
    sec_per_clus: u8,
    files: &[(&str, Vec<u8>)],
) -> Result<(), String> {
    let rsvd_sec: u32 = 32;
    let num_fats: u32 = 2;
    let spc = u32::from(sec_per_clus);

    // Compute FAT size iteratively so data_sectors / spc fits cleanly inside FAT.
    let tmp1 = part_sectors as u32 - rsvd_sec;
    let tmp2 = 256 * spc + num_fats;
    let fat_sz = (tmp1 + tmp2 - 1) / (tmp2 / 2);
    let data_start_sec = rsvd_sec + num_fats * fat_sz;
    let total_clusters = (part_sectors as u32 - data_start_sec) / spc;
    if total_clusters < 65_525 {
        return Err(format!(
            "FAT32 requires >= 65525 clusters, got {total_clusters}"
        ));
    }

    let mut builder = Fat32Builder::new(sec_per_clus);
    for (path, bytes) in files {
        builder.add_file(path, bytes.clone());
    }
    builder.finalize_dirs();

    let used_clusters = builder.fat.len() as u32;
    if used_clusters > total_clusters + 2 {
        return Err(format!(
            "ESP overflow: used {used_clusters} clusters > {total_clusters}"
        ));
    }

    // 1. Boot Sector (BPB) at sector 0 (and backup at sector 6).
    let mut bpb = [0u8; SECTOR];
    bpb[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    bpb[3..11].copy_from_slice(b"HVOSFAT3");
    bpb[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    bpb[13] = sec_per_clus;
    bpb[14..16].copy_from_slice(&(rsvd_sec as u16).to_le_bytes());
    bpb[16] = num_fats as u8;
    bpb[21] = 0xF8; // Fixed disk
    bpb[24..26].copy_from_slice(&63u16.to_le_bytes());
    bpb[26..28].copy_from_slice(&255u16.to_le_bytes());
    bpb[28..32].copy_from_slice(&(part_start_lba as u32).to_le_bytes());
    bpb[32..36].copy_from_slice(&(part_sectors as u32).to_le_bytes());
    bpb[36..40].copy_from_slice(&fat_sz.to_le_bytes());
    bpb[44..48].copy_from_slice(&2u32.to_le_bytes()); // RootClus = 2
    bpb[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo = 1
    bpb[50..52].copy_from_slice(&6u16.to_le_bytes()); // BkBootSec = 6
    bpb[64] = 0x80;
    bpb[66] = 0x29;
    bpb[67..71].copy_from_slice(&0x4856_4F53u32.to_le_bytes());
    bpb[71..82].copy_from_slice(b"HVOS_USB   ");
    bpb[82..90].copy_from_slice(b"FAT32   ");
    bpb[510] = 0x55;
    bpb[511] = 0xAA;

    // 2. FSInfo at sector 1 (and backup at sector 7).
    let mut fsi = [0u8; SECTOR];
    fsi[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    fsi[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    let free_clus = (total_clusters + 2).saturating_sub(used_clusters);
    fsi[488..492].copy_from_slice(&free_clus.to_le_bytes());
    fsi[492..496].copy_from_slice(&used_clusters.to_le_bytes());
    fsi[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());

    let part_base = part_start_lba * SECTOR as u64;
    for (sec, buf) in [(0u64, &bpb), (1, &fsi), (6, &bpb), (7, &fsi)] {
        f.seek(SeekFrom::Start(part_base + sec * SECTOR as u64))
            .map_err(|e| format!("seek BPB/FSI: {e}"))?;
        f.write_all(buf)
            .map_err(|e| format!("write BPB/FSI: {e}"))?;
    }

    // 3. Write FAT1 and FAT2.
    let mut fat_bytes = vec![0u8; fat_sz as usize * SECTOR];
    for (idx, &val) in builder.fat.iter().enumerate() {
        let off = idx * 4;
        fat_bytes[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }
    for fat_idx in 0..num_fats {
        let off = part_base + u64::from(rsvd_sec + fat_idx * fat_sz) * SECTOR as u64;
        f.seek(SeekFrom::Start(off))
            .map_err(|e| format!("seek FAT{fat_idx}: {e}"))?;
        f.write_all(&fat_bytes)
            .map_err(|e| format!("write FAT{fat_idx}: {e}"))?;
    }

    let cluster_offset = |clus: u32| -> u64 {
        let lba = part_start_lba + u64::from(data_start_sec) + u64::from(clus - 2) * u64::from(spc);
        lba * SECTOR as u64
    };

    // 4. Write directories along their FAT chains.
    for dir in &builder.dirs {
        let mut raw = Vec::with_capacity(dir.entries.len() * 32);
        for rec in &dir.entries {
            raw.extend_from_slice(rec);
        }
        let mut cur = dir.cluster;
        let mut pos = 0usize;
        while pos < raw.len() || pos == 0 {
            let mut clus_buf = vec![0u8; builder.clus_bytes];
            let take = (raw.len().saturating_sub(pos)).min(builder.clus_bytes);
            if take > 0 {
                clus_buf[..take].copy_from_slice(&raw[pos..pos + take]);
            }
            f.seek(SeekFrom::Start(cluster_offset(cur)))
                .map_err(|e| format!("seek dir cluster {cur}: {e}"))?;
            f.write_all(&clus_buf)
                .map_err(|e| format!("write dir cluster {cur}: {e}"))?;
            pos += builder.clus_bytes;
            let next = builder.fat[cur as usize];
            if next >= 0x0FFF_FFF8 {
                break;
            }
            cur = next;
        }
    }

    // 5. Write file payloads (each file occupies a contiguous cluster chain).
    for (start_clus, data) in &builder.data_writes {
        f.seek(SeekFrom::Start(cluster_offset(*start_clus)))
            .map_err(|e| format!("seek file cluster {start_clus}: {e}"))?;
        f.write_all(data)
            .map_err(|e| format!("write file cluster {start_clus}: {e}"))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpt_and_fat32_image_valid() {
        let tmp = std::env::temp_dir().join("hvos-usb-unit-test.img");
        let tmp_str = tmp.to_string_lossy().to_string();
        let efi_payload = b"MZ_FAKE_BOOTX64_EFI_PAYLOAD".to_vec();
        let conf_payload = b"timeout: 2\n/hvOS\n".to_vec();
        let kernel_payload = vec![0x7Fu8; 8192];

        build_gpt_usb_image(
            &tmp_str,
            &[
                ("EFI/BOOT/BOOTX64.EFI", efi_payload.clone()),
                ("boot/limine/limine.conf", conf_payload.clone()),
                ("boot/hvos-kernel", kernel_payload),
            ],
        )
        .expect("build_gpt_usb_image");

        let img = fs::read(&tmp).expect("read test img");
        let _ = fs::remove_file(&tmp);

        // Verify Protective MBR.
        assert_eq!(&img[510..512], &[0x55, 0xAA]);
        assert_eq!(img[446 + 4], 0xEE);

        // Verify Primary GPT header + CRC32.
        let hdr = &img[SECTOR..2 * SECTOR];
        assert_eq!(&hdr[0..8], b"EFI PART");
        let stored_crc = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
        let mut hdr_zero_crc = hdr[0..92].to_vec();
        hdr_zero_crc[16..20].fill(0);
        assert_eq!(stored_crc, crc32_ieee(&hdr_zero_crc));

        // Verify Partition 1 = ESP (EF00) and Partition 2 = BIOS Boot (EF02).
        let p1 = &img[2 * SECTOR..2 * SECTOR + 128];
        let p2 = &img[2 * SECTOR + 128..2 * SECTOR + 256];
        assert_eq!(&p1[0..16], &GUID_ESP);
        assert_eq!(&p2[0..16], &GUID_BIOS_BOOT);

        // Verify FAT32 BPB at ESP_START_LBA.
        let esp_off = ESP_START_LBA as usize * SECTOR;
        assert_eq!(&img[esp_off + 82..esp_off + 90], b"FAT32   ");
        assert_eq!(&img[esp_off + 510..esp_off + 512], &[0x55, 0xAA]);

        // Verify BOOTX64.EFI payload is present inside the FAT32 data area.
        assert!(
            img[esp_off..]
                .windows(efi_payload.len())
                .any(|w| w == efi_payload.as_slice()),
            "BOOTX64.EFI payload missing from FAT32 ESP"
        );
        assert!(
            img[esp_off..]
                .windows(conf_payload.len())
                .any(|w| w == conf_payload.as_slice()),
            "limine.conf missing from FAT32 ESP"
        );
    }

    #[test]
    fn usb_limine_defaults_to_bare_metal_safe() {
        let s = std::str::from_utf8(USB_LIMINE_CONF).unwrap();
        assert!(s.contains("timeout: 2\n"));
        let safe_pos = s.find("/hvOS (Bare-Metal Safe / No NVMe)").unwrap();
        let std_pos = s.find("\n/hvOS\n").unwrap();
        assert!(
            safe_pos < std_pos,
            "USB live-boot must default to Bare-Metal Safe entry"
        );
    }
}
