//! Lock-free SPSC ring channel over shared memory (one 4096-byte grant page = two rings).
#![no_std]

use core::sync::atomic::{AtomicU32, Ordering};

pub const MAGIC: u32 = 0x4856_4348;
pub const HALF_SIZE: usize = 2048;
pub const HEADER_SIZE: usize = 64;
pub const DATA_CAP: usize = HALF_SIZE - HEADER_SIZE;
pub const PAGE_SIZE: usize = 4096;
/// Length prefix size (u16 little-endian).
const LEN_PREFIX: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChanError {
    /// Not enough free space in the ring right now.
    Full,
    /// Message does not fit the ring / output buffer is too small.
    MsgTooLarge,
    /// Shared-memory indices or framing are invalid.
    Corrupt,
}

#[repr(C)]
pub struct RingHeader {
    magic: u32,
    cap: u32,
    head: AtomicU32,
    tail: AtomicU32,
    _pad: [u32; 12],
}

const _: () = assert!(core::mem::size_of::<RingHeader>() == HEADER_SIZE);

/// One direction of a channel. Single producer, single consumer.
pub struct Ring {
    base: *mut u8,
}

// SAFETY: Ring only holds a pointer to shared memory; all cross-thread access goes through
// atomics (head/tail) and the SPSC protocol guarantees disjoint data regions.
unsafe impl Send for Ring {}

/// Initialise a ring (header + zeroed indices) at `ptr`.
///
/// # Safety
/// `ptr` must be valid for reads/writes of `HALF_SIZE` bytes and 4-byte aligned.
pub unsafe fn init_in_place(ptr: *mut u8) {
    let hdr = ptr as *mut RingHeader;
    // SAFETY: caller guarantees `ptr` is valid and aligned for HALF_SIZE bytes.
    unsafe {
        core::ptr::write_volatile(&raw mut (*hdr).magic, MAGIC);
        core::ptr::write_volatile(&raw mut (*hdr).cap, DATA_CAP as u32);
        (*hdr).head.store(0, Ordering::Relaxed);
        (*hdr).tail.store(0, Ordering::Release);
    }
}

/// Attach to an already-initialised ring; `None` if magic/cap do not match.
///
/// # Safety
/// `ptr` must be valid for reads/writes of `HALF_SIZE` bytes and 4-byte aligned.
pub unsafe fn attach(ptr: *mut u8) -> Option<Ring> {
    let hdr = ptr as *const RingHeader;
    // SAFETY: caller guarantees `ptr` is valid and aligned for HALF_SIZE bytes.
    let (magic, cap) = unsafe {
        (
            core::ptr::read_volatile(&raw const (*hdr).magic),
            core::ptr::read_volatile(&raw const (*hdr).cap),
        )
    };
    if magic == MAGIC && cap == DATA_CAP as u32 {
        Some(Ring { base: ptr })
    } else {
        None
    }
}

/// A bidirectional channel: two rings in one page.
pub struct Channel;

impl Channel {
    /// Initialise both halves of the page at `base`.
    ///
    /// # Safety
    /// `base` must be valid for `PAGE_SIZE` bytes and 4-byte aligned.
    pub unsafe fn init_page(base: *mut u8) {
        // SAFETY: caller guarantees the whole page is valid; halves are disjoint.
        unsafe {
            init_in_place(base);
            init_in_place(base.add(HALF_SIZE));
        }
    }

    /// Attach to both halves: `(tx_or_req, rx_or_resp)` = (first half, second half).
    ///
    /// # Safety
    /// `base` must be valid for `PAGE_SIZE` bytes and 4-byte aligned.
    pub unsafe fn from_page(base: *mut u8) -> Option<(Ring, Ring)> {
        // SAFETY: caller guarantees the whole page is valid; halves are disjoint.
        unsafe {
            let a = attach(base)?;
            let b = attach(base.add(HALF_SIZE))?;
            Some((a, b))
        }
    }
}

impl Ring {
    #[inline]
    fn hdr(&self) -> *const RingHeader {
        self.base as *const RingHeader
    }

    #[inline]
    fn data(&self) -> *mut u8 {
        // SAFETY: the data area starts HEADER_SIZE bytes into the half, which is in bounds.
        unsafe { self.base.add(HEADER_SIZE) }
    }

    /// Validate the header constants (peer could rewrite shared memory).
    fn check_cap(&self) -> Result<(), ChanError> {
        // SAFETY: base points to a valid header (established by attach).
        let cap = unsafe { core::ptr::read_volatile(&raw const (*self.hdr()).cap) };
        if cap == DATA_CAP as u32 {
            Ok(())
        } else {
            Err(ChanError::Corrupt)
        }
    }

    fn write_wrapped(&self, mut pos: usize, bytes: &[u8]) -> usize {
        let d = self.data();
        for &b in bytes {
            // SAFETY: pos < DATA_CAP always (wrapped below); d has DATA_CAP bytes.
            unsafe { core::ptr::write_volatile(d.add(pos), b) };
            pos += 1;
            if pos == DATA_CAP {
                pos = 0;
            }
        }
        pos
    }

    fn read_wrapped(&self, mut pos: usize, out: &mut [u8]) -> usize {
        let d = self.data();
        for o in out.iter_mut() {
            // SAFETY: pos < DATA_CAP always (wrapped below); d has DATA_CAP bytes.
            *o = unsafe { core::ptr::read_volatile(d.add(pos)) };
            pos += 1;
            if pos == DATA_CAP {
                pos = 0;
            }
        }
        pos
    }

    /// Producer side: send one framed message.
    pub fn try_send(&self, msg: &[u8]) -> Result<(), ChanError> {
        self.check_cap()?;
        if msg.len() > u16::MAX as usize || msg.len() + LEN_PREFIX > DATA_CAP - 1 {
            return Err(ChanError::MsgTooLarge);
        }
        // SAFETY: header is valid (attach); atomics are only accessed through shared refs.
        let hdr = unsafe { &*self.hdr() };
        let head = hdr.head.load(Ordering::Acquire);
        let tail = hdr.tail.load(Ordering::Relaxed);
        if head >= DATA_CAP as u32 || tail >= DATA_CAP as u32 {
            return Err(ChanError::Corrupt);
        }
        let (head, tail) = (head as usize, tail as usize);
        // One byte is kept free so that head == tail means empty.
        let used = (tail + DATA_CAP - head) % DATA_CAP;
        let free = DATA_CAP - 1 - used;
        let need = LEN_PREFIX + msg.len();
        if need > free {
            return Err(ChanError::Full);
        }
        let len = (msg.len() as u16).to_le_bytes();
        let pos = self.write_wrapped(tail, &len);
        let pos = self.write_wrapped(pos, msg);
        hdr.tail.store(pos as u32, Ordering::Release);
        Ok(())
    }

    /// Consumer side: receive one message into `out`. `Ok(None)` when empty.
    /// If `out` is too small, the message stays queued and `MsgTooLarge` is returned.
    pub fn try_recv(&self, out: &mut [u8]) -> Result<Option<usize>, ChanError> {
        self.check_cap()?;
        // SAFETY: header is valid (attach); atomics are only accessed through shared refs.
        let hdr = unsafe { &*self.hdr() };
        let tail = hdr.tail.load(Ordering::Acquire);
        let head = hdr.head.load(Ordering::Relaxed);
        if head >= DATA_CAP as u32 || tail >= DATA_CAP as u32 {
            return Err(ChanError::Corrupt);
        }
        let (head, tail) = (head as usize, tail as usize);
        if head == tail {
            return Ok(None);
        }
        let avail = (tail + DATA_CAP - head) % DATA_CAP;
        if avail < LEN_PREFIX {
            return Err(ChanError::Corrupt);
        }
        let mut lb = [0u8; LEN_PREFIX];
        let pos = self.read_wrapped(head, &mut lb);
        let len = u16::from_le_bytes(lb) as usize;
        if len + LEN_PREFIX > avail {
            return Err(ChanError::Corrupt);
        }
        if len > out.len() {
            return Err(ChanError::MsgTooLarge);
        }
        let pos = self.read_wrapped(pos, &mut out[..len]);
        hdr.head.store(pos as u32, Ordering::Release);
        Ok(Some(len))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[repr(C, align(4096))]
    struct Page([u8; PAGE_SIZE]);

    fn page() -> std::boxed::Box<Page> {
        std::boxed::Box::new(Page([0; PAGE_SIZE]))
    }

    fn hdr_of(r: &Ring) -> &RingHeader {
        unsafe { &*r.hdr() }
    }

    #[test]
    fn init_attach() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        assert!(unsafe { attach(base) }.is_none());
        unsafe { Channel::init_page(base) };
        let (a, b) = unsafe { Channel::from_page(base) }.unwrap();
        let mut buf = [0u8; 16];
        assert_eq!(a.try_recv(&mut buf), Ok(None));
        assert_eq!(b.try_recv(&mut buf), Ok(None));
        assert_eq!(core::mem::size_of::<RingHeader>(), HEADER_SIZE);
        assert_eq!(DATA_CAP, 1984);
    }

    #[test]
    fn attach_rejects_bad_cap() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { init_in_place(base) };
        p.0[4] ^= 1;
        assert!(unsafe { attach(base) }.is_none());
    }

    #[test]
    fn roundtrip_and_directions_independent() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { Channel::init_page(base) };
        let (a, b) = unsafe { Channel::from_page(base) }.unwrap();
        a.try_send(b"hello").unwrap();
        b.try_send(b"world!").unwrap();
        let mut buf = [0u8; 32];
        assert_eq!(b.try_recv(&mut buf), Ok(Some(6)));
        assert_eq!(&buf[..6], b"world!");
        assert_eq!(a.try_recv(&mut buf), Ok(Some(5)));
        assert_eq!(&buf[..5], b"hello");
        assert_eq!(a.try_send(b""), Ok(()));
        assert_eq!(a.try_recv(&mut buf), Ok(Some(0)));
    }

    #[test]
    fn wraparound_many_messages() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { Channel::init_page(base) };
        let (a, _b) = unsafe { Channel::from_page(base) }.unwrap();
        let mut buf = [0u8; 300];
        for i in 0..500u32 {
            let len = (i as usize * 37) % 250 + 1;
            let msg: std::vec::Vec<u8> = (0..len).map(|j| (i as usize + j) as u8).collect();
            a.try_send(&msg).unwrap();
            assert_eq!(a.try_recv(&mut buf), Ok(Some(len)));
            assert_eq!(&buf[..len], &msg[..]);
        }
        // indices must have wrapped past DATA_CAP at least once
        assert!(hdr_of(&a).tail.load(Ordering::Relaxed) < DATA_CAP as u32);
    }

    #[test]
    fn full_ring_backpressure() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { Channel::init_page(base) };
        let (a, _b) = unsafe { Channel::from_page(base) }.unwrap();
        let msg = [0xAAu8; 98]; // 100 bytes framed
        let mut n = 0;
        loop {
            match a.try_send(&msg) {
                Ok(()) => n += 1,
                Err(e) => {
                    assert_eq!(e, ChanError::Full);
                    break;
                }
            }
        }
        assert_eq!(n, (DATA_CAP - 1) / 100);
        let mut buf = [0u8; 128];
        assert_eq!(a.try_recv(&mut buf), Ok(Some(98)));
        assert_eq!(a.try_send(&msg), Ok(()));
    }

    #[test]
    fn buffer_too_small() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { Channel::init_page(base) };
        let (a, _b) = unsafe { Channel::from_page(base) }.unwrap();
        a.try_send(b"0123456789").unwrap();
        let mut small = [0u8; 4];
        assert_eq!(a.try_recv(&mut small), Err(ChanError::MsgTooLarge));
        let mut ok = [0u8; 10];
        assert_eq!(a.try_recv(&mut ok), Ok(Some(10)));
        assert_eq!(&ok, b"0123456789");
        let huge = [0u8; DATA_CAP];
        assert_eq!(a.try_send(&huge), Err(ChanError::MsgTooLarge));
    }

    #[test]
    fn corrupt_indices_rejected() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { Channel::init_page(base) };
        let (a, _b) = unsafe { Channel::from_page(base) }.unwrap();
        let mut buf = [0u8; 16];
        hdr_of(&a).head.store(DATA_CAP as u32, Ordering::Relaxed);
        assert_eq!(a.try_send(b"x"), Err(ChanError::Corrupt));
        assert_eq!(a.try_recv(&mut buf), Err(ChanError::Corrupt));
        hdr_of(&a).head.store(0, Ordering::Relaxed);
        hdr_of(&a).tail.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(a.try_send(b"x"), Err(ChanError::Corrupt));
        assert_eq!(a.try_recv(&mut buf), Err(ChanError::Corrupt));
    }

    #[test]
    fn corrupt_length_prefix_rejected() {
        let mut p = page();
        let base = p.0.as_mut_ptr();
        unsafe { Channel::init_page(base) };
        let (a, _b) = unsafe { Channel::from_page(base) }.unwrap();
        a.try_send(b"abc").unwrap();
        // forge a huge length prefix
        p.0[HEADER_SIZE] = 0xFF;
        p.0[HEADER_SIZE + 1] = 0xFF;
        let mut buf = [0u8; 16];
        assert_eq!(a.try_recv(&mut buf), Err(ChanError::Corrupt));
    }
}
