//! Global grant table: a domain offers one of its 4 KiB pages, another domain maps it
//! into its own NPT outside its RAM (docs/CHAN.md).

use alloc::vec::Vec;
use hv_abi::Errno;
use npt::{NptError, PageSize, Perm};

use crate::domain::{Domain, TABLE};
use crate::mem3::{HostTables, RecTables, Recorder};

/// Upper bounds so a guest cannot exhaust hypervisor heap with offers/mappings.
const MAX_OFFERS: usize = 64;
const MAX_MAPS: usize = 64;

pub struct Offer {
    pub grant_ref: u32,
    pub owner_domid: u32,
    #[allow(dead_code)]
    pub gpa: u64,
    pub hpa: u64,
    pub writable: bool,
    pub revoked: bool,
    pub map_count: u32,
}

pub struct ActiveMap {
    pub mapper_domid: u32,
    pub local_gpa: u64,
    pub owner_domid: u32,
    pub grant_ref: u32,
}

pub struct GrantTable {
    pub offers: Vec<Offer>,
    pub maps: Vec<ActiveMap>,
    pub next_ref: u32,
}

pub static GRANTS: spin::Mutex<GrantTable> = spin::Mutex::new(GrantTable {
    offers: Vec::new(),
    maps: Vec::new(),
    next_ref: 1,
});

fn flush(dom: &Domain) {
    dom.vcpu.view().set_u32(svm_defs::OFF_TLB_CTL, 1);
}

/// After a foreign unmap, free now-empty intermediate NPT tables that were recorded in
/// `dom.allocs` (by `map`), so frame accounting returns to its pre-map value. Tables not
/// recorded there (the domain's initial tables) are never touched.
fn reclaim_tables(hhdm: u64, dom: &mut Domain, gpa: u64) {
    use npt::{ADDR_MASK, LARGE, P};
    let mut path = [(0u64, 0usize); 4];
    let mut table = dom.npt.root();
    let mut mem = HostTables { hhdm };
    for (i, level) in (1..=4u32).rev().enumerate() {
        let idx = ((gpa >> (12 + 9 * (level - 1))) & 0x1ff) as usize;
        path[i] = (table, idx);
        if level == 1 {
            break;
        }
        let e = npt::TableMem::table(&mut mem, table)[idx];
        if e & P == 0 || e & LARGE != 0 {
            return;
        }
        table = e & ADDR_MASK;
    }
    // path[3] is the PT, path[2] the PD, path[1] the PDPT; path[0] (root) is never freed.
    for i in (1..4).rev() {
        let (tbl, _) = path[i];
        if npt::TableMem::table(&mut mem, tbl).iter().any(|&e| e != 0) {
            return;
        }
        let Some(pos) = dom
            .allocs
            .iter()
            .position(|a| a.addr == tbl && a.frames == 1 && !a.contiguous)
        else {
            return;
        };
        let (parent, pidx) = path[i - 1];
        npt::TableMem::table(&mut mem, parent)[pidx] = 0;
        let a = dom.allocs.remove(pos);
        crate::mem3::free_all(&[a]);
    }
}

/// `GrantOffer`: offer the caller's 4 KiB page at `gpa`. Returns the new grant_ref.
pub fn offer(hhdm: u64, dom: &mut Domain, gpa: u64, flags: u64) -> Result<u64, Errno> {
    if gpa & 0xFFF != 0
        || !dom.extents.contains(gpa, 4096)
        || flags & !hv_abi::GRANT_FLAG_WRITE != 0
    {
        return Err(Errno::Inval);
    }
    let tr = dom
        .npt
        .translate(&mut HostTables { hhdm }, gpa)
        .ok_or(Errno::Fault)?;
    let mut g = GRANTS.lock();
    if g.offers.len() >= MAX_OFFERS {
        return Err(Errno::NoMem);
    }
    let grant_ref = g.next_ref;
    g.next_ref = grant_ref.checked_add(1).ok_or(Errno::NoMem)?;
    g.offers.push(Offer {
        grant_ref,
        owner_domid: dom.id,
        gpa,
        hpa: tr.hpa,
        writable: flags & hv_abi::GRANT_FLAG_WRITE != 0,
        revoked: false,
        map_count: 0,
    });
    Ok(grant_ref as u64)
}

/// `GrantMap`: map the granted page at `req.local_gpa` in the caller's NPT.
pub fn map(hhdm: u64, dom: &mut Domain, req: hv_abi::GrantMapReq) -> Result<u64, Errno> {
    let local = req.local_gpa;
    if local & 0xFFF != 0 || dom.extents.contains(local, 4096) {
        return Err(Errno::Inval);
    }
    let mut g = GRANTS.lock();
    if g.maps.len() >= MAX_MAPS {
        return Err(Errno::NoMem);
    }
    let idx = g
        .offers
        .iter()
        .position(|o| o.owner_domid == req.owner_domid && o.grant_ref == req.grant_ref)
        .ok_or(Errno::NoEnt)?;
    let (hpa, writable, revoked, owner) = {
        let o = &g.offers[idx];
        (o.hpa, o.writable, o.revoked, o.owner_domid)
    };
    if revoked {
        return Err(Errno::NoEnt);
    }
    if owner == dom.id {
        return Err(Errno::Inval);
    }
    if dom.npt.translate(&mut HostTables { hhdm }, local).is_some()
        || g.maps
            .iter()
            .any(|m| m.mapper_domid == dom.id && m.local_gpa == local)
    {
        return Err(Errno::Exist);
    }
    let perm = if writable { Perm::RW } else { Perm::R };
    // Intermediate table frames are recorded on the mapper so teardown frees them.
    let mut rec = Recorder::new();
    let r = dom.npt.map(
        &mut RecTables {
            hhdm,
            rec: &mut rec,
        },
        local,
        hpa,
        PageSize::Size4K,
        perm,
    );
    dom.allocs.extend(rec.log);
    r.map_err(|e| match e {
        NptError::OutOfMemory => Errno::NoMem,
        NptError::AlreadyMapped => Errno::Exist,
        _ => Errno::Inval,
    })?;
    g.offers[idx].map_count += 1;
    g.maps.push(ActiveMap {
        mapper_domid: dom.id,
        local_gpa: local,
        owner_domid: req.owner_domid,
        grant_ref: req.grant_ref,
    });
    flush(dom);
    Ok(0)
}

/// `GrantUnmap`: remove a foreign mapping previously made by the caller at `local_gpa`.
pub fn unmap(hhdm: u64, dom: &mut Domain, local_gpa: u64) -> Result<u64, Errno> {
    let mut g = GRANTS.lock();
    // Only mappings created by GrantMap may be removed (never the caller's own RAM).
    let i = g
        .maps
        .iter()
        .position(|m| m.mapper_domid == dom.id && m.local_gpa == local_gpa)
        .ok_or(Errno::NoEnt)?;
    dom.npt
        .unmap_4k(&mut HostTables { hhdm }, local_gpa)
        .map_err(|_| Errno::Inval)?;
    reclaim_tables(hhdm, dom, local_gpa);
    let m = g.maps.remove(i);
    if let Some(o) = g
        .offers
        .iter_mut()
        .find(|o| o.owner_domid == m.owner_domid && o.grant_ref == m.grant_ref)
    {
        o.map_count = o.map_count.saturating_sub(1);
    }
    flush(dom);
    Ok(0)
}

/// `GrantRevoke`: stop new maps of the caller's grant; `Busy` while it is still mapped.
pub fn revoke(dom: &Domain, grant_ref: u64) -> Result<u64, Errno> {
    let mut g = GRANTS.lock();
    let o = g
        .offers
        .iter_mut()
        .find(|o| o.owner_domid == dom.id && o.grant_ref as u64 == grant_ref)
        .ok_or(Errno::NoEnt)?;
    o.revoked = true;
    if o.map_count > 0 {
        return Err(Errno::Busy);
    }
    Ok(0)
}

/// Drop every grant relationship of `victim_id`; call BEFORE the victim's frames are freed.
/// Mappings the victim held are unmapped; mappings of the victim's pages held by other
/// domains (`caller` or any domain in `TABLE`) are unmapped and their TLB flushed.
pub fn cleanup_domain(hhdm: u64, victim_id: u32, mut caller: Option<&mut Domain>) {
    let mut g = GRANTS.lock();
    let all = core::mem::take(&mut g.maps);
    let (dead, keep): (Vec<ActiveMap>, Vec<ActiveMap>) = all
        .into_iter()
        .partition(|m| m.mapper_domid == victim_id || m.owner_domid == victim_id);
    g.maps = keep;
    for m in dead {
        let mut undo = |d: &mut Domain| {
            let _ = d.npt.unmap_4k(&mut HostTables { hhdm }, m.local_gpa);
            reclaim_tables(hhdm, d, m.local_gpa);
            flush(d);
        };
        match caller.as_deref_mut() {
            Some(c) if c.id == m.mapper_domid => undo(c),
            _ => {
                if let Some(d) = TABLE
                    .lock()
                    .doms
                    .iter_mut()
                    .find(|d| d.id == m.mapper_domid)
                {
                    undo(d);
                }
            }
        }
        if let Some(o) = g
            .offers
            .iter_mut()
            .find(|o| o.owner_domid == m.owner_domid && o.grant_ref == m.grant_ref)
        {
            o.map_count = o.map_count.saturating_sub(1);
        }
    }
    g.offers.retain(|o| o.owner_domid != victim_id);
}
