//! Inter-domain event channels: a global binding table plus vIRQ delivery helpers.

use alloc::vec::Vec;
use hv_abi::Errno;

use crate::domain::{Domain, TABLE};

/// One directed notification port: `sender_domid` may notify `target_domid` at `vector`.
#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub id: u32,
    pub sender_domid: u32,
    pub target_domid: u32,
    pub vector: u8,
}

pub struct EventTable {
    pub bindings: Vec<Binding>,
    pub next_id: u32,
}

pub static EVENTS: spin::Mutex<EventTable> = spin::Mutex::new(EventTable {
    bindings: Vec::new(),
    next_id: 1,
});

/// Bind (or rebind) the port `sender_domid -> target_domid`; returns its port id.
pub fn bind(sender_domid: u32, target_domid: u32, vector: u8) -> Result<u64, Errno> {
    if vector < 32 || sender_domid == target_domid {
        return Err(Errno::Inval);
    }
    let mut t = EVENTS.lock();
    if let Some(b) = t
        .bindings
        .iter_mut()
        .find(|b| b.sender_domid == sender_domid && b.target_domid == target_domid)
    {
        b.vector = vector;
        return Ok(u64::from(b.id));
    }
    let id = t.next_id;
    t.next_id += 1;
    t.bindings.push(Binding {
        id,
        sender_domid,
        target_domid,
        vector,
    });
    Ok(u64::from(id))
}

/// Queue `vector` on a domain and wake it. Uses `target_dom` when it is the right domain,
/// otherwise looks `target_domid` up in the global domain table.
fn deliver(target_domid: u32, vector: u8, target_dom: Option<&mut Domain>) -> Result<u64, Errno> {
    let apply = |d: &mut Domain| {
        d.pending_virq = Some(vector);
        d.halted = false;
    };
    match target_dom {
        Some(d) if d.id == target_domid => apply(d),
        _ => {
            let mut t = TABLE.lock();
            let d = t
                .doms
                .iter_mut()
                .find(|d| d.id == target_domid)
                .ok_or(Errno::NoEnt)?;
            apply(d);
        }
    }
    Ok(0)
}

/// `caller_domid` notifies `peer_domid` through an existing binding.
pub fn send(
    caller_domid: u32,
    peer_domid: u32,
    target_dom: Option<&mut Domain>,
) -> Result<u64, Errno> {
    let vector = EVENTS
        .lock()
        .bindings
        .iter()
        .find(|b| b.sender_domid == caller_domid && b.target_domid == peer_domid)
        .map(|b| b.vector)
        .ok_or(Errno::NoEnt)?;
    deliver(peer_domid, vector, target_dom)
}

/// Direct injection (privileged at the hypercall layer).
pub fn inject(
    target_domid: u32,
    vector: u8,
    target_dom: Option<&mut Domain>,
) -> Result<u64, Errno> {
    if vector < 32 {
        return Err(Errno::Inval);
    }
    deliver(target_domid, vector, target_dom)
}

/// Drop every binding that involves `victim_id`.
pub fn cleanup_domain(victim_id: u32) {
    EVENTS
        .lock()
        .bindings
        .retain(|b| b.sender_domid != victim_id && b.target_domid != victim_id);
}
