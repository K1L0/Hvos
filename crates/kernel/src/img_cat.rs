//! Kernel-backed crash-safe `HVOSCAT1` AHCI image catalog and Limine `stage:` module importer.
//!
//! All streaming DMA writes (128 KiB chunks), FNV-1a64 readback verification, ping-pong A/B
//! catalog commits (LBA `1..=8` and `9..=16`), and direct LBA-windowed guest disk lookups live
//! here so `dom0-rt` stays well below its `0x01A0_0000` ELF headroom limit.

use alloc::vec;
use hv_abi::{
    Errno, IMG_CATALOG_MAX, IMG_NAME_MAX, IMG_OP_REPLACE, IMG_OP_RO, IMG_OP_RW, IMG_STAGED_MAX,
    ImgCatalogInfo, ImgListResp, ImgStagedInfo,
};
use virtio_modern::ahci::{
    CAT_FLAG_PERSIST, CAT_FLAG_RO, CATALOG_BYTES, CATALOG_LBA_A, CATALOG_LBA_B,
    CATALOG_POOL_START_LBA, COW_SLICE_SECTORS, COW_SLICE_START_LBA, Catalog, CatalogEntry,
    CatalogErr, CatalogLoadResult, CatalogSlot, Fnv1a64, HOME_SLICE_SECTORS, HOME_SLICE_START_LBA,
    template_slot_candidates, validate_image_name, validate_slice_seed_range,
    verify_ext4_superblock,
};

use crate::smp::IrqSpinLock;

const SECTOR: usize = 512;
const CHUNK_BYTES: usize = crate::ahci::BULK_BYTES; // 128 KiB (256 sectors)

#[derive(Clone, Copy)]
struct StagedModule {
    name: [u8; IMG_NAME_MAX],
    name_len: u8,
    ptr: *const u8,
    len: usize,
}

impl StagedModule {
    const fn empty() -> Self {
        Self {
            name: [0; IMG_NAME_MAX],
            name_len: 0,
            ptr: core::ptr::null(),
            len: 0,
        }
    }

    fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.name_len)]).unwrap_or("")
    }

    /// Borrow the Limine-mapped module payload.
    ///
    /// # Safety
    /// Limine maps `MEMMAP_EXECUTABLE_AND_MODULES` immutably in HHDM for the lifetime of the
    /// kernel, and `memory::init` never hands those frames out to `FRAMES`.
    unsafe fn as_slice(&self) -> &'static [u8] {
        // SAFETY: validated at `init(hhdm)` against non-null HHDM pointer and non-overflowing len.
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

// SAFETY: `StagedModule::ptr` points into immutable Limine module memory mapped in the HHDM for
// the entire lifetime of the kernel, and access is synchronized by `STAGED`.
unsafe impl Send for StagedModule {}

struct StagedTable {
    count: usize,
    items: [StagedModule; IMG_STAGED_MAX],
}

impl StagedTable {
    const fn new() -> Self {
        Self {
            count: 0,
            items: [StagedModule::empty(); IMG_STAGED_MAX],
        }
    }
}

static STAGED: IrqSpinLock<StagedTable> = IrqSpinLock::new(StagedTable::new());

#[derive(Clone, Copy)]
struct SlotOverride {
    name: [u8; IMG_NAME_MAX],
    len: u8,
}

impl SlotOverride {
    const fn empty() -> Self {
        Self {
            name: [0; IMG_NAME_MAX],
            len: 0,
        }
    }

    fn as_str(&self) -> Option<&str> {
        if self.len == 0 {
            return None;
        }
        core::str::from_utf8(&self.name[..usize::from(self.len)]).ok()
    }

    fn set(&mut self, name: &str) {
        self.name.fill(0);
        let n = name.len().min(IMG_NAME_MAX);
        self.name[..n].copy_from_slice(&name.as_bytes()[..n]);
        self.len = n as u8;
    }

    fn clear(&mut self) {
        self.name.fill(0);
        self.len = 0;
    }
}

struct SlotBindings {
    gui0: SlotOverride,
    deb0: SlotOverride,
}

impl SlotBindings {
    const fn new() -> Self {
        Self {
            gui0: SlotOverride::empty(),
            deb0: SlotOverride::empty(),
        }
    }

    fn slot(&self, slot: u32) -> Option<&SlotOverride> {
        match slot {
            0 => Some(&self.gui0),
            1 => Some(&self.deb0),
            _ => None,
        }
    }

    fn slot_mut(&mut self, slot: u32) -> Option<&mut SlotOverride> {
        match slot {
            0 => Some(&mut self.gui0),
            1 => Some(&mut self.deb0),
            _ => None,
        }
    }
}

static SLOT_BINDINGS: IrqSpinLock<SlotBindings> = IrqSpinLock::new(SlotBindings::new());

/// Scan Limine boot modules whose `module_string` / `module_cmdline` starts with `stage:` and
/// record their HHDM pointers without copying payloads or allocating frames.
pub fn init(hhdm: u64) {
    #[cfg(feature = "dom0")]
    {
        let Some(resp) = crate::boot::MODULES.response() else {
            return;
        };
        let mut tbl = STAGED.lock();
        for file in resp.modules() {
            let cmd = file.cmdline().trim();
            let Some(rest) = cmd.strip_prefix("stage:") else {
                continue;
            };
            let name = rest.trim();
            if !validate_image_name(name) {
                arch_x86_64::serial_println!(
                    "[stage] ignoring module with invalid stage name: \"{}\"",
                    cmd
                );
                continue;
            }
            let data = file.data();
            let va = data.as_ptr() as u64;
            let len = data.len();
            if len == 0 || va < hhdm || va.checked_add(len as u64).is_none() {
                arch_x86_64::serial_println!(
                    "[stage] ignoring module \"{}\" with invalid mapping va={:#x} len={}",
                    name,
                    va,
                    len
                );
                continue;
            }
            if tbl.items[..tbl.count].iter().any(|m| m.name_str() == name) {
                arch_x86_64::serial_println!(
                    "[stage] ignoring duplicate staged module \"{}\"",
                    name
                );
                continue;
            }
            if tbl.count >= IMG_STAGED_MAX {
                arch_x86_64::serial_println!(
                    "[stage] table full (max={}), skipping \"{}\"",
                    IMG_STAGED_MAX,
                    name
                );
                continue;
            }
            let mut name_buf = [0u8; IMG_NAME_MAX];
            name_buf[..name.len()].copy_from_slice(name.as_bytes());
            let idx = tbl.count;
            tbl.items[idx] = StagedModule {
                name: name_buf,
                name_len: name.len() as u8,
                ptr: data.as_ptr(),
                len,
            };
            tbl.count += 1;
            let pa = va - hhdm;
            arch_x86_64::serial_println!(
                "[stage] captured \"{}\" bytes={} ({} MiB) pa={:#x}",
                name,
                len,
                len / (1024 * 1024),
                pa
            );
        }
    }
    #[cfg(not(feature = "dom0"))]
    let _ = hhdm;
}

fn map_cat_err(e: CatalogErr) -> Errno {
    match e {
        CatalogErr::DuplicateName => Errno::Exist,
        CatalogErr::NotFound => Errno::NoEnt,
        CatalogErr::TableFull | CatalogErr::NoSpace => Errno::NoMem,
        CatalogErr::InvalidName
        | CatalogErr::InvalidFlags
        | CatalogErr::InvalidSize
        | CatalogErr::BadAlignment
        | CatalogErr::OutOfBounds => Errno::Inval,
        CatalogErr::BadMagic
        | CatalogErr::BadVersion
        | CatalogErr::BadChecksum
        | CatalogErr::BadEntryCount => Errno::Fault,
    }
}

fn entry_to_info(e: &CatalogEntry) -> ImgCatalogInfo {
    ImgCatalogInfo {
        name: e.name,
        start_lba: e.start_lba,
        sector_count: e.sector_count,
        byte_size: e.byte_size,
        fnv1a64: e.fnv1a64,
        flags: e.flags,
        _pad: 0,
    }
}

fn load_catalog() -> Result<(CatalogLoadResult, u64), Errno> {
    let disk_sectors = crate::host_blk::sectors().ok_or(Errno::NoSys)?;
    if disk_sectors <= CATALOG_LBA_B + 8 {
        return Err(Errno::Inval);
    }
    let mut copy_a = [0u8; CATALOG_BYTES];
    let mut copy_b = [0u8; CATALOG_BYTES];
    crate::host_blk::read_sectors(CATALOG_LBA_A, &mut copy_a)?;
    crate::host_blk::read_sectors(CATALOG_LBA_B, &mut copy_b)?;
    let res = Catalog::load_ab(&copy_a, &copy_b, disk_sectors, CATALOG_POOL_START_LBA);
    if res.fallback_used {
        let (bad, good) = match res.active_slot {
            CatalogSlot::A => ("B", "A"),
            CatalogSlot::B => ("A", "B"),
            CatalogSlot::None => ("A+B", "none"),
        };
        arch_x86_64::serial_println!(
            "[imgcat] A/B fallback: copy {} corrupt, recovered from copy {} gen={}",
            bad,
            good,
            res.catalog.generation
        );
    }
    Ok((res, disk_sectors))
}

fn commit_catalog(cat: &Catalog, prev_slot: CatalogSlot) -> Result<CatalogSlot, Errno> {
    let target_lba = prev_slot.next_commit_lba();
    let next_slot = prev_slot.next_commit_slot();
    let raw = cat.encode();
    crate::host_blk::write_sectors(target_lba, &raw)?;
    crate::host_blk::flush()?;

    // Read back the newly committed catalog block to confirm media persistence.
    let mut rb = [0u8; CATALOG_BYTES];
    crate::host_blk::read_sectors(target_lba, &mut rb)?;
    if rb != raw {
        arch_x86_64::serial_println!("[imgcat] catalog readback mismatch on lba={}", target_lba);
        return Err(Errno::Fault);
    }
    let slot_ch = match next_slot {
        CatalogSlot::A => "A",
        CatalogSlot::B => "B",
        CatalogSlot::None => "?",
    };
    arch_x86_64::serial_println!(
        "[imgcat] committed copy {} lba={} gen={} entries={} next_free={}",
        slot_ch,
        target_lba,
        cat.generation,
        cat.entry_count,
        cat.next_free_lba
    );
    Ok(next_slot)
}

fn hash_disk_range(start_lba: u64, byte_size: u64, buf: &mut [u8]) -> Result<u64, Errno> {
    let mut hasher = Fnv1a64::new();
    let mut remaining = byte_size;
    let mut lba = start_lba;
    while remaining > 0 {
        let take_bytes = remaining.min(buf.len() as u64) as usize;
        let read_bytes = take_bytes.div_ceil(SECTOR) * SECTOR;
        crate::host_blk::read_sectors(lba, &mut buf[..read_bytes])?;
        hasher.update(&buf[..take_bytes]);
        remaining -= take_bytes as u64;
        lba += (read_bytes / SECTOR) as u64;
    }
    Ok(hasher.finish())
}

fn find_staged(name: &str) -> Option<&'static [u8]> {
    let tbl = STAGED.lock();
    for m in &tbl.items[..tbl.count] {
        if m.name_str() == name {
            // SAFETY: Limine module memory lives for the kernel lifetime.
            return Some(unsafe { m.as_slice() });
        }
    }
    None
}

/// Snapshot all staged `stage:` Limine modules and persisted `HVOSCAT1` catalog entries.
pub fn list() -> ImgListResp {
    let mut resp = ImgListResp::default();
    {
        let tbl = STAGED.lock();
        resp.staged_count = tbl.count as u32;
        for (i, m) in tbl.items[..tbl.count].iter().enumerate() {
            resp.staged[i] = ImgStagedInfo {
                name: m.name,
                byte_size: m.len as u64,
            };
        }
    }
    if let Ok((load, disk_sectors)) = load_catalog() {
        resp.generation = load.catalog.generation;
        resp.pool_start_lba = load.catalog.pool_start_lba;
        resp.next_free_lba = load.catalog.next_free_lba;
        resp.disk_sectors = disk_sectors;
        resp.free_sectors = load.catalog.free_sectors(disk_sectors);
        resp.active_slot = load.active_slot.as_u32();
        resp.fallback_used = u32::from(load.fallback_used);
        let mut out_idx = 0usize;
        for e in &load.catalog.entries {
            if e.is_valid() && out_idx < IMG_CATALOG_MAX {
                resp.entries[out_idx] = entry_to_info(e);
                out_idx += 1;
            }
        }
        resp.catalog_count = out_idx as u32;
    }
    resp
}

/// Import one Limine `stage:<name>` module into the AHCI `HVOSCAT1` catalog.
pub fn import_one(name: &str, req_flags: u32) -> Result<ImgCatalogInfo, Errno> {
    if !crate::host_blk::present() {
        return Err(Errno::NoSys);
    }
    if crate::host_blk::is_safe_ro() {
        return Err(Errno::Perm);
    }
    if (req_flags & IMG_OP_RO) != 0 && (req_flags & IMG_OP_RW) != 0 {
        return Err(Errno::Inval);
    }
    let cat_flags = if (req_flags & IMG_OP_RW) != 0 {
        CAT_FLAG_PERSIST
    } else {
        CAT_FLAG_RO
    };
    let replace = (req_flags & IMG_OP_REPLACE) != 0;

    let payload = find_staged(name).ok_or(Errno::NoEnt)?;
    let byte_size = payload.len() as u64;

    let (mut load, disk_sectors) = load_catalog()?;
    let plan = load
        .catalog
        .plan_import(name, byte_size, cat_flags, replace, disk_sectors)
        .map_err(map_cat_err)?;

    let mut chunk_buf = vec![0u8; CHUNK_BYTES];
    let mut src_hasher = Fnv1a64::new();
    let mut offset = 0usize;
    let mut lba = plan.start_lba;

    while offset < payload.len() {
        let take = (payload.len() - offset).min(CHUNK_BYTES);
        let aligned = take.div_ceil(SECTOR) * SECTOR;
        chunk_buf[..take].copy_from_slice(&payload[offset..offset + take]);
        if aligned > take {
            chunk_buf[take..aligned].fill(0);
        }
        src_hasher.update(&chunk_buf[..take]);
        crate::host_blk::write_sectors(lba, &chunk_buf[..aligned])?;
        offset += take;
        lba += (aligned / SECTOR) as u64;
    }
    crate::host_blk::flush()?;

    let expected_hash = src_hasher.finish();
    let readback_hash = hash_disk_range(plan.start_lba, byte_size, &mut chunk_buf)?;
    if readback_hash != expected_hash {
        arch_x86_64::serial_println!(
            "[imgcat] import readback hash mismatch for \"{}\": expected={:#018x} got={:#018x}",
            name,
            expected_hash,
            readback_hash
        );
        return Err(Errno::Fault);
    }

    load.catalog
        .apply_import(plan, byte_size, cat_flags, expected_hash);
    let _ = commit_catalog(&load.catalog, load.active_slot)?;

    let info = entry_to_info(&load.catalog.entries[plan.slot_idx]);
    let mode = if (cat_flags & CAT_FLAG_RO) != 0 {
        "RO"
    } else {
        "PERSIST"
    };
    arch_x86_64::serial_println!(
        "[imgcat] imported \"{}\" bytes={} lba={}..{} fnv1a64={:#018x} mode={} reused={}",
        name,
        byte_size,
        plan.start_lba,
        plan.start_lba + plan.sector_count,
        expected_hash,
        mode,
        u8::from(plan.reused_existing)
    );
    Ok(info)
}

/// Import every staged `stage:` Limine module into the AHCI catalog.
pub fn import_all(req_flags: u32) -> Result<u64, Errno> {
    let mut names = [([0u8; IMG_NAME_MAX], 0u8); IMG_STAGED_MAX];
    let count = {
        let tbl = STAGED.lock();
        for (i, m) in tbl.items[..tbl.count].iter().enumerate() {
            names[i] = (m.name, m.name_len);
        }
        tbl.count
    };
    if count == 0 {
        return Err(Errno::NoEnt);
    }
    let mut imported = 0u64;
    for &(name_buf, name_len) in &names[..count] {
        let name =
            core::str::from_utf8(&name_buf[..usize::from(name_len)]).map_err(|_| Errno::Inval)?;
        let _ = import_one(name, req_flags)?;
        imported += 1;
    }
    Ok(imported)
}

/// Stream a persisted catalog image from disk and verify its FNV-1a64 digest matches the catalog.
pub fn verify(name: &str) -> Result<ImgCatalogInfo, Errno> {
    let (load, _) = load_catalog()?;
    let (_, entry) = load.catalog.find(name).ok_or(Errno::NoEnt)?;
    let entry_copy = *entry;
    let mut chunk_buf = vec![0u8; CHUNK_BYTES];
    let computed = hash_disk_range(entry_copy.start_lba, entry_copy.byte_size, &mut chunk_buf)?;
    if computed != entry_copy.fnv1a64 {
        arch_x86_64::serial_println!(
            "[imgcat] verify FAILED \"{}\": expected={:#018x} got={:#018x}",
            name,
            entry_copy.fnv1a64,
            computed
        );
        return Err(Errno::Fault);
    }
    arch_x86_64::serial_println!(
        "[imgcat] verify OK \"{}\" bytes={} fnv1a64={:#018x}",
        name,
        entry_copy.byte_size,
        computed
    );
    Ok(entry_to_info(&entry_copy))
}

/// Clone an existing catalog image on disk in 128 KiB DMA chunks (default `RO -> PERSIST`),
/// flush, verify readback FNV-1a64, and commit the alternate A/B catalog block.
pub fn clone_image(src: &str, dst: &str, req_flags: u32) -> Result<ImgCatalogInfo, Errno> {
    if !crate::host_blk::present() {
        return Err(Errno::NoSys);
    }
    if crate::host_blk::is_safe_ro() {
        return Err(Errno::Perm);
    }
    if (req_flags & IMG_OP_RO) != 0 && (req_flags & IMG_OP_RW) != 0 {
        return Err(Errno::Inval);
    }
    // Clone defaults to writable `PERSIST` unless `--ro` was explicitly requested.
    let dst_flags = if (req_flags & IMG_OP_RO) != 0 {
        CAT_FLAG_RO
    } else {
        CAT_FLAG_PERSIST
    };
    let replace = (req_flags & IMG_OP_REPLACE) != 0;

    let (mut load, disk_sectors) = load_catalog()?;
    let (_, src_entry_ref) = load.catalog.find(src).ok_or(Errno::NoEnt)?;
    let src_entry = *src_entry_ref;

    let plan = load
        .catalog
        .plan_import(dst, src_entry.byte_size, dst_flags, replace, disk_sectors)
        .map_err(map_cat_err)?;
    if plan.start_lba == src_entry.start_lba {
        return Err(Errno::Exist);
    }

    let mut chunk_buf = vec![0u8; CHUNK_BYTES];
    let mut remaining = src_entry.byte_size;
    let mut src_lba = src_entry.start_lba;
    let mut dst_lba = plan.start_lba;

    while remaining > 0 {
        let take_bytes = remaining.min(CHUNK_BYTES as u64) as usize;
        let xfer_bytes = take_bytes.div_ceil(SECTOR) * SECTOR;
        crate::host_blk::read_sectors(src_lba, &mut chunk_buf[..xfer_bytes])?;
        if xfer_bytes > take_bytes {
            chunk_buf[take_bytes..xfer_bytes].fill(0);
        }
        crate::host_blk::write_sectors(dst_lba, &chunk_buf[..xfer_bytes])?;
        remaining -= take_bytes as u64;
        let step = (xfer_bytes / SECTOR) as u64;
        src_lba += step;
        dst_lba += step;
    }
    crate::host_blk::flush()?;

    let dst_hash = hash_disk_range(plan.start_lba, src_entry.byte_size, &mut chunk_buf)?;
    if dst_hash != src_entry.fnv1a64 {
        arch_x86_64::serial_println!(
            "[imgcat] clone verify FAILED \"{}\" -> \"{}\": expected={:#018x} got={:#018x}",
            src,
            dst,
            src_entry.fnv1a64,
            dst_hash
        );
        return Err(Errno::Fault);
    }

    load.catalog
        .apply_import(plan, src_entry.byte_size, dst_flags, dst_hash);
    let _ = commit_catalog(&load.catalog, load.active_slot)?;

    let info = entry_to_info(&load.catalog.entries[plan.slot_idx]);
    arch_x86_64::serial_println!(
        "[imgcat] cloned \"{}\" -> \"{}\" bytes={} lba={}..{} fnv1a64={:#018x}",
        src,
        dst,
        src_entry.byte_size,
        plan.start_lba,
        plan.start_lba + plan.sector_count,
        dst_hash
    );
    Ok(info)
}

/// Clear `CAT_FLAG_VALID` on `name` and commit the alternate A/B catalog block.
pub fn remove(name: &str) -> Result<(), Errno> {
    if !crate::host_blk::present() {
        return Err(Errno::NoSys);
    }
    if crate::host_blk::is_safe_ro() {
        return Err(Errno::Perm);
    }
    let (mut load, _) = load_catalog()?;
    let _ = load.catalog.remove(name).map_err(map_cat_err)?;
    let _ = commit_catalog(&load.catalog, load.active_slot)?;
    arch_x86_64::serial_println!("[imgcat] removed \"{}\"", name);
    Ok(())
}

/// Resolve a catalog image for direct LBA-windowed guest `virtio-blk` attachment.
///
/// Returns `(start_lba, sector_count, read_only)`. Refuses writable binding (`want_rw == true`)
/// with `-EPERM` if the catalog entry carries `CAT_FLAG_RO` or host `safe_ro == 1`.
pub fn lookup_for_bind(name: &str, want_rw: bool) -> Result<(u64, u64, bool), Errno> {
    let (load, disk_sectors) = load_catalog()?;
    let (_, entry) = load.catalog.find(name).ok_or(Errno::NoEnt)?;
    let end = entry
        .start_lba
        .checked_add(entry.sector_count)
        .ok_or(Errno::Inval)?;
    if end > disk_sectors {
        return Err(Errno::Inval);
    }
    if want_rw {
        if entry.is_ro() {
            arch_x86_64::serial_println!(
                "[imgcat] refused writable guest bind on RO catalog image \"{}\"",
                name
            );
            return Err(Errno::Perm);
        }
        if crate::host_blk::is_safe_ro() {
            return Err(Errno::Perm);
        }
        Ok((entry.start_lba, entry.sector_count, false))
    } else {
        Ok((entry.start_lba, entry.sector_count, true))
    }
}

fn slot_label(slot: u32) -> &'static str {
    if slot == 1 { "deb0" } else { "gui0" }
}

/// Explicitly bind `gui0` (`slot=0`) or `deb0` (`slot=1`) to an existing `HVOSCAT1` catalog entry.
pub fn bind_slot(slot: u32, name: &str) -> Result<ImgCatalogInfo, Errno> {
    if slot > 1 {
        return Err(Errno::Inval);
    }
    let (load, disk_sectors) = load_catalog()?;
    let (_, entry) = load.catalog.find(name).ok_or(Errno::NoEnt)?;
    let end = entry
        .start_lba
        .checked_add(entry.sector_count)
        .ok_or(Errno::Inval)?;
    if entry.sector_count == 0 || end > disk_sectors {
        return Err(Errno::Inval);
    }
    let info = entry_to_info(entry);
    {
        let mut b = SLOT_BINDINGS.lock();
        if let Some(s) = b.slot_mut(slot) {
            s.set(name);
        }
    }
    arch_x86_64::serial_println!(
        "[imgcat] bound slot={} -> \"{}\" lba={}..{} sectors={}",
        slot_label(slot),
        name,
        info.start_lba,
        info.start_lba + info.sector_count,
        info.sector_count
    );
    Ok(info)
}

/// Clear the explicit `img-bind` override for `gui0` (`slot=0`) or `deb0` (`slot=1`).
pub fn clear_slot(slot: u32) -> Result<(), Errno> {
    if slot > 1 {
        return Err(Errno::Inval);
    }
    {
        let mut b = SLOT_BINDINGS.lock();
        if let Some(s) = b.slot_mut(slot) {
            s.clear();
        }
    }
    arch_x86_64::serial_println!(
        "[imgcat] cleared slot={} override (auto-discovery active)",
        slot_label(slot)
    );
    Ok(())
}

/// Resolve `gui0` (`slot=0`) or `deb0` (`slot=1`) to an `HVOSCAT1` entry.
///
/// Honors an explicit `img-bind` override first, then auto-discovers:
/// - `gui0`: `xfce` -> `gui` when `prefer_xfce`, else `gui` -> `xfce`.
/// - `deb0`: `trixie` -> `debian`.
pub fn resolve_template_slot_info(slot: u32, prefer_xfce: bool) -> Result<ImgCatalogInfo, Errno> {
    if slot > 1 {
        return Err(Errno::Inval);
    }
    if !crate::host_blk::present() {
        return Err(Errno::NoEnt);
    }
    let (load, disk_sectors) = load_catalog().map_err(|_| Errno::NoEnt)?;
    let override_copy = {
        let b = SLOT_BINDINGS.lock();
        b.slot(slot).copied().unwrap_or_else(SlotOverride::empty)
    };
    if let Some(bound_name) = override_copy.as_str()
        && let Some((_, entry)) = load.catalog.find(bound_name)
        && entry.sector_count > 0
        && entry
            .start_lba
            .checked_add(entry.sector_count)
            .is_some_and(|end| end <= disk_sectors)
    {
        return Ok(entry_to_info(entry));
    }
    for &cand in template_slot_candidates(slot, prefer_xfce) {
        if let Some((_, entry)) = load.catalog.find(cand)
            && entry.sector_count > 0
            && entry
                .start_lba
                .checked_add(entry.sector_count)
                .is_some_and(|end| end <= disk_sectors)
        {
            return Ok(entry_to_info(entry));
        }
    }
    Err(Errno::NoEnt)
}

/// Resolve `gui0` (`slot=0`) or `deb0` (`slot=1`) to `(start_lba, sector_count)` in `HVOSCAT1`.
pub fn resolve_template_slot(slot: u32, prefer_xfce: bool) -> Result<(u64, u64), Errno> {
    let info = resolve_template_slot_info(slot, prefer_xfce)?;
    Ok((info.start_lba, info.sector_count))
}

#[derive(Clone, Copy)]
enum SliceSource {
    Catalog { start_lba: u64, byte_size: u64 },
    Staged(&'static [u8]),
}

impl SliceSource {
    fn byte_size(self) -> u64 {
        match self {
            Self::Catalog { byte_size, .. } => byte_size,
            Self::Staged(s) => s.len() as u64,
        }
    }

    fn read_first_4k(self, dst: &mut [u8; 4096]) -> Result<(), Errno> {
        match self {
            Self::Catalog { start_lba, .. } => crate::host_blk::read_sectors(start_lba, dst),
            Self::Staged(s) => {
                if s.len() < 4096 {
                    return Err(Errno::Inval);
                }
                dst.copy_from_slice(&s[..4096]);
                Ok(())
            }
        }
    }
}

fn resolve_slice_source(
    cat: &Catalog,
    disk_sectors: u64,
    name: &str,
) -> Result<SliceSource, Errno> {
    if let Some((_, e)) = cat.find(name) {
        let end = e
            .start_lba
            .checked_add(e.sector_count)
            .ok_or(Errno::Inval)?;
        if end <= disk_sectors {
            return Ok(SliceSource::Catalog {
                start_lba: e.start_lba,
                byte_size: e.byte_size,
            });
        }
    }
    if let Some(s) = find_staged(name) {
        return Ok(SliceSource::Staged(s));
    }
    Err(Errno::NoEnt)
}

fn stream_seed_slice(
    src: SliceSource,
    dst_start_lba: u64,
    dst_sectors: u64,
    chunk_buf: &mut [u8],
) -> Result<u64, Errno> {
    let total_bytes = src.byte_size();
    let mut hasher = Fnv1a64::new();
    let mut done_bytes = 0u64;
    let mut dst_lba = dst_start_lba;

    match src {
        SliceSource::Catalog { start_lba, .. } => {
            let mut src_lba = start_lba;
            while done_bytes < total_bytes {
                let take = (total_bytes - done_bytes).min(chunk_buf.len() as u64) as usize;
                let aligned = take.div_ceil(SECTOR) * SECTOR;
                crate::host_blk::read_sectors(src_lba, &mut chunk_buf[..aligned])?;
                if aligned > take {
                    chunk_buf[take..aligned].fill(0);
                }
                hasher.update(&chunk_buf[..take]);
                crate::host_blk::write_sectors(dst_lba, &chunk_buf[..aligned])?;
                done_bytes += take as u64;
                let step = (aligned / SECTOR) as u64;
                src_lba += step;
                dst_lba += step;
            }
        }
        SliceSource::Staged(data) => {
            let mut off = 0usize;
            while off < data.len() {
                let take = (data.len() - off).min(chunk_buf.len());
                let aligned = take.div_ceil(SECTOR) * SECTOR;
                chunk_buf[..take].copy_from_slice(&data[off..off + take]);
                if aligned > take {
                    chunk_buf[take..aligned].fill(0);
                }
                hasher.update(&chunk_buf[..take]);
                crate::host_blk::write_sectors(dst_lba, &chunk_buf[..aligned])?;
                off += take;
                dst_lba += (aligned / SECTOR) as u64;
            }
        }
    }

    // Zero-pad any remaining sectors inside the fixed slice window.
    let end_lba = dst_start_lba + dst_sectors;
    if dst_lba < end_lba {
        chunk_buf.fill(0);
        while dst_lba < end_lba {
            let rem_sectors = (end_lba - dst_lba).min((chunk_buf.len() / SECTOR) as u64);
            let bytes = (rem_sectors as usize) * SECTOR;
            crate::host_blk::write_sectors(dst_lba, &chunk_buf[..bytes])?;
            dst_lba += rem_sectors;
        }
    }
    Ok(hasher.finish())
}

/// Safely seed the fixed CoW (`43000..47096`, 4096 sectors) and `/home` (`47096..55288`, 8192
/// sectors) ext4 slices from `HVOSCAT1` (or `stage:`) entries. Refuses if `safe_ro != 0`,
/// validates both source ext4 superblocks (`0xEF53` at offset `1024 + 56`) before writing any
/// sector, streams strictly into the two fixed LBA ranges, issues `FLUSH CACHE EXT`, and
/// readback-verifies both ext4 superblocks and full FNV-1a64 digests.
pub fn seed_slices(cow_name: &str, home_name: &str) -> Result<(), Errno> {
    if !crate::host_blk::present() {
        return Err(Errno::NoSys);
    }
    if crate::host_blk::is_safe_ro() {
        arch_x86_64::serial_println!("[slices] refused seed: safe_ro=1");
        return Err(Errno::Perm);
    }
    let (load, disk_sectors) = load_catalog()?;
    let cow_src = resolve_slice_source(&load.catalog, disk_sectors, cow_name)?;
    let home_src = resolve_slice_source(&load.catalog, disk_sectors, home_name)?;

    validate_slice_seed_range(
        COW_SLICE_START_LBA,
        COW_SLICE_SECTORS,
        cow_src.byte_size(),
        disk_sectors,
    )
    .map_err(map_cat_err)?;
    validate_slice_seed_range(
        HOME_SLICE_START_LBA,
        HOME_SLICE_SECTORS,
        home_src.byte_size(),
        disk_sectors,
    )
    .map_err(map_cat_err)?;

    let mut hdr = [0u8; 4096];
    cow_src.read_first_4k(&mut hdr)?;
    if !verify_ext4_superblock(&hdr) {
        arch_x86_64::serial_println!(
            "[slices] refused seed: \"{}\" lacks valid ext4 superblock magic 0xEF53",
            cow_name
        );
        return Err(Errno::Inval);
    }
    home_src.read_first_4k(&mut hdr)?;
    if !verify_ext4_superblock(&hdr) {
        arch_x86_64::serial_println!(
            "[slices] refused seed: \"{}\" lacks valid ext4 superblock magic 0xEF53",
            home_name
        );
        return Err(Errno::Inval);
    }

    let mut chunk_buf = vec![0u8; CHUNK_BYTES];
    let cow_hash = stream_seed_slice(
        cow_src,
        COW_SLICE_START_LBA,
        COW_SLICE_SECTORS,
        &mut chunk_buf,
    )?;
    let home_hash = stream_seed_slice(
        home_src,
        HOME_SLICE_START_LBA,
        HOME_SLICE_SECTORS,
        &mut chunk_buf,
    )?;
    crate::host_blk::flush()?;

    // Post-flush readback verification of both ext4 superblocks and full slice digests.
    crate::host_blk::read_sectors(COW_SLICE_START_LBA, &mut hdr)?;
    if !verify_ext4_superblock(&hdr) {
        arch_x86_64::serial_println!("[slices] post-flush CoW superblock verification FAILED");
        return Err(Errno::Fault);
    }
    crate::host_blk::read_sectors(HOME_SLICE_START_LBA, &mut hdr)?;
    if !verify_ext4_superblock(&hdr) {
        arch_x86_64::serial_println!("[slices] post-flush /home superblock verification FAILED");
        return Err(Errno::Fault);
    }
    let cow_rb = hash_disk_range(COW_SLICE_START_LBA, cow_src.byte_size(), &mut chunk_buf)?;
    let home_rb = hash_disk_range(HOME_SLICE_START_LBA, home_src.byte_size(), &mut chunk_buf)?;
    if cow_rb != cow_hash || home_rb != home_hash {
        arch_x86_64::serial_println!(
            "[slices] post-flush readback hash mismatch (cow={:#x}/{:#x} home={:#x}/{:#x})",
            cow_rb,
            cow_hash,
            home_rb,
            home_hash
        );
        return Err(Errno::Fault);
    }
    arch_x86_64::serial_println!(
        "[slices] seeded cow=\"{}\" lba={}..{} (ext4=0xef53 fnv1a={:#018x}) home=\"{}\" lba={}..{} (ext4=0xef53 fnv1a={:#018x})",
        cow_name,
        COW_SLICE_START_LBA,
        COW_SLICE_START_LBA + COW_SLICE_SECTORS,
        cow_hash,
        home_name,
        HOME_SLICE_START_LBA,
        HOME_SLICE_START_LBA + HOME_SLICE_SECTORS,
        home_hash
    );
    Ok(())
}
