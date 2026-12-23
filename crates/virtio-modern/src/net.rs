//! Modern (VirtIO 1.0) PCI `virtio-net` pieces that do not need hypervisor state: identity,
//! feature bits, device configuration bytes, the 12-byte `virtio_net_hdr_v1` handling and the
//! fixed-size Ethernet frame rings that decouple the guest's queues from `dom0`.
//!
//! The device has two queues, `rxq = 0` (device -> driver) and `txq = 1` (driver -> device).
//! Every buffer the driver posts starts with a 12-byte `virtio_net_hdr_v1`: the device strips it
//! from transmitted buffers and prepends an all-zero one (`num_buffers = 1`) to received frames.
//! The frame rings allocate their storage once at construction; pushing, popping and header
//! handling never allocate.

use alloc::boxed::Box;
use alloc::vec;

/// PCI device ID of the modern (non-transitional) virtio-net: `0x1040 + 1`.
pub const PCI_DEVICE_ID: u16 = 0x1041;
/// PCI class code: network controller, Ethernet (base 0x02, sub 0x00, prog-if 0x00).
pub const PCI_CLASS: u32 = 0x020000;
/// PCI subsystem device ID (virtio device type 1 = network).
pub const PCI_SUBSYSTEM_ID: u16 = 0x0001;

/// `VIRTIO_NET_F_MAC`: the device supplies a MAC address in its configuration space.
pub const F_MAC: u64 = 1 << 5;
/// `VIRTIO_NET_F_STATUS`: the configuration space has a `status` word (link up).
pub const F_STATUS: u64 = 1 << 16;
/// Everything the device offers: `VIRTIO_F_VERSION_1`, MAC and status.
pub const DEVICE_FEATURES: u64 = crate::VIRTIO_F_VERSION_1 | F_MAC | F_STATUS;

/// Queue indexes.
pub const RXQ: usize = 0;
pub const TXQ: usize = 1;
/// Number of virtqueues.
pub const NUM_QUEUES: usize = 2;

/// `VIRTIO_NET_S_LINK_UP` bit of the configuration `status` word.
pub const S_LINK_UP: u16 = 1;
/// Length of the device configuration space this device exposes (`mac[6]`, `status`).
pub const CONFIG_LEN: usize = 8;

/// Size of `struct virtio_net_hdr_v1` (also `virtio_net_hdr_mrg_rxbuf`).
pub const HDR_LEN: usize = 12;
/// Ethernet header: destination MAC, source MAC, EtherType.
pub const ETH_HDR_LEN: usize = 14;
/// Largest Ethernet frame accepted (1500 byte payload + header + 4 bytes of VLAN tag).
pub const FRAME_MAX: usize = 1518;
/// A header plus the largest frame: the biggest buffer content in either direction.
pub const BUF_MAX: usize = HDR_LEN + FRAME_MAX;
/// Frames each ring (RX and TX) can hold (matches `QUEUE_MAX = 64` for high-rate bursts).
pub const RING_FRAMES: usize = 64;

/// Deterministic MAC of a domain's virtio-net: `52:54:00:12:34:<dom_id>`.
pub const fn mac_for_domain(dom_id: u32) -> [u8; 6] {
    [0x52, 0x54, 0x00, 0x12, 0x34, dom_id as u8]
}

/// Byte `off` of the device configuration space (`mac[0..6]`, `status` LE at 6..8); 0 elsewhere.
/// The link is always up.
pub fn config_byte(mac: &[u8; 6], off: u32) -> u8 {
    match off {
        0..=5 => mac[off as usize],
        6 => S_LINK_UP as u8,
        _ => 0,
    }
}

/// Why a frame was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Shorter than an Ethernet header or longer than [`FRAME_MAX`] (or the buffer has no header).
    BadLength,
    /// The ring has no free slot.
    Full,
}

/// Write the header the device prepends to a received frame: all flags and offloads zero,
/// `num_buffers = 1`.
pub fn rx_header() -> [u8; HDR_LEN] {
    let mut h = [0u8; HDR_LEN];
    h[10] = 1; // num_buffers (u16 LE at offset 10)
    h
}

/// The Ethernet frame inside a buffer taken from the transmit queue (header stripped), or `None`
/// when the buffer is shorter than a header + Ethernet header or the frame is oversized.
pub fn strip_header(buf: &[u8]) -> Option<&[u8]> {
    let frame = buf.get(HDR_LEN..)?;
    (ETH_HDR_LEN..=FRAME_MAX)
        .contains(&frame.len())
        .then_some(frame)
}

/// Build `header + frame` into `out`; returns the byte count, or `None` for a bad frame length.
pub fn prepend_header(frame: &[u8], out: &mut [u8; BUF_MAX]) -> Option<usize> {
    if !(ETH_HDR_LEN..=FRAME_MAX).contains(&frame.len()) {
        return None;
    }
    out[..HDR_LEN].copy_from_slice(&rx_header());
    out[HDR_LEN..HDR_LEN + frame.len()].copy_from_slice(frame);
    Some(HDR_LEN + frame.len())
}

#[derive(Clone, Copy)]
struct Slot {
    len: u16,
    data: [u8; FRAME_MAX],
}

/// Bounded FIFO of Ethernet frames in preallocated slots.
pub struct FrameRing {
    slots: Box<[Slot]>,
    head: usize,
    len: usize,
}

impl FrameRing {
    /// A ring of `cap` (at least 1) frames; this is the only allocation it ever makes.
    pub fn new(cap: usize) -> Self {
        let empty = Slot {
            len: 0,
            data: [0; FRAME_MAX],
        };
        Self {
            slots: vec![empty; cap.max(1)].into_boxed_slice(),
            head: 0,
            len: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is_full(&self) -> bool {
        self.len == self.slots.len()
    }

    /// Drop every queued frame.
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// Append a copy of `frame`.
    pub fn push(&mut self, frame: &[u8]) -> Result<(), FrameError> {
        if !(ETH_HDR_LEN..=FRAME_MAX).contains(&frame.len()) {
            return Err(FrameError::BadLength);
        }
        if self.is_full() {
            return Err(FrameError::Full);
        }
        let at = (self.head + self.len) % self.slots.len();
        let s = &mut self.slots[at];
        s.data[..frame.len()].copy_from_slice(frame);
        s.len = frame.len() as u16;
        self.len += 1;
        Ok(())
    }

    /// The oldest frame, without removing it.
    pub fn front(&self) -> Option<&[u8]> {
        (self.len != 0).then(|| {
            let s = &self.slots[self.head];
            &s.data[..s.len as usize]
        })
    }

    /// Drop the oldest frame; false when the ring is empty.
    pub fn discard(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.head = (self.head + 1) % self.slots.len();
        self.len -= 1;
        true
    }

    /// Copy the oldest frame into `out` and remove it. `None` when the ring is empty or `out`
    /// is too small (the frame stays queued).
    pub fn pop_into(&mut self, out: &mut [u8]) -> Option<usize> {
        let n = self.front()?.len();
        if out.len() < n {
            return None;
        }
        out[..n].copy_from_slice(self.front()?);
        self.discard();
        Some(n)
    }
}

/// Counters the device keeps (`Hc::DomNetIo` `NET_STATS`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetCounters {
    /// Frames the guest transmitted and the device queued for dom0.
    pub tx_frames: u64,
    pub tx_bytes: u64,
    /// Frames dom0 injected that the guest has received.
    pub rx_frames: u64,
    pub rx_bytes: u64,
    /// Received frames dropped because the guest's buffer was too small.
    pub rx_dropped: u32,
    /// Transmit buffers dropped as malformed (no header, bad frame length, unreadable).
    pub tx_dropped: u32,
}

/// The two frame rings plus counters: everything about `virtio-net` that needs no guest memory.
pub struct NetCore {
    /// Frames from the guest, waiting for dom0 (`NET_TX_POP`).
    pub tx: FrameRing,
    /// Frames from dom0, waiting for a guest receive buffer.
    pub rx: FrameRing,
    pub stats: NetCounters,
}

impl NetCore {
    pub fn new() -> Self {
        Self {
            tx: FrameRing::new(RING_FRAMES),
            rx: FrameRing::new(RING_FRAMES),
            stats: NetCounters::default(),
        }
    }

    /// Queue a transmit buffer (`header + frame`) from the guest. Malformed buffers are counted
    /// and reported as `BadLength`; `Full` means the caller should leave the chain queued.
    pub fn guest_transmit(&mut self, buf: &[u8]) -> Result<(), FrameError> {
        let Some(frame) = strip_header(buf) else {
            self.stats.tx_dropped += 1;
            return Err(FrameError::BadLength);
        };
        self.tx.push(frame)?;
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    /// Device reset: forget queued frames (the counters keep running).
    pub fn reset(&mut self) {
        self.tx.clear();
        self.rx.clear();
    }

    /// dom0 injects `frame` towards the guest.
    pub fn host_inject(&mut self, frame: &[u8]) -> Result<(), FrameError> {
        self.rx.push(frame)
    }

    /// The oldest pending received frame as `header + frame` in `out` (not yet consumed).
    pub fn rx_buffer(&self, out: &mut [u8; BUF_MAX]) -> Option<usize> {
        prepend_header(self.rx.front()?, out)
    }

    /// The guest received the oldest pending frame (`delivered`) or had no buffer big enough
    /// for it (`!delivered`, counted as dropped). Either way the frame leaves the ring.
    pub fn rx_complete(&mut self, delivered: bool) {
        if let Some(n) = self.rx.front().map(<[u8]>::len) {
            if delivered {
                self.stats.rx_frames += 1;
                self.stats.rx_bytes += n as u64;
            } else {
                self.stats.rx_dropped += 1;
            }
            self.rx.discard();
        }
    }
}

impl Default for NetCore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize, fill: u8) -> alloc::vec::Vec<u8> {
        vec![fill; len]
    }

    #[test]
    fn identity_and_features() {
        assert_eq!(PCI_DEVICE_ID, 0x1041);
        assert_eq!(PCI_CLASS, 0x020000);
        assert_eq!(F_MAC, 1 << 5);
        assert_eq!(F_STATUS, 1 << 16);
        assert_eq!(DEVICE_FEATURES, (1 << 32) | (1 << 5) | (1 << 16));
        assert_eq!((RXQ, TXQ, NUM_QUEUES), (0, 1, 2));
        assert_eq!(HDR_LEN, 12);
    }

    #[test]
    fn mac_is_per_domain() {
        assert_eq!(mac_for_domain(2), [0x52, 0x54, 0x00, 0x12, 0x34, 0x02]);
        assert_eq!(mac_for_domain(0x1AB)[5], 0xAB);
        let mac = mac_for_domain(7);
        let mut cfg = [0u8; CONFIG_LEN + 2];
        for (i, b) in cfg.iter_mut().enumerate() {
            *b = config_byte(&mac, i as u32);
        }
        assert_eq!(&cfg[..6], &mac);
        assert_eq!(u16::from_le_bytes([cfg[6], cfg[7]]), S_LINK_UP);
        assert_eq!(&cfg[8..], &[0, 0]);
    }

    #[test]
    fn header_strip_and_prepend() {
        let mut buf = [0u8; HDR_LEN + 60];
        buf[0] = 0xFF; // header content is ignored on transmit
        buf[HDR_LEN..].fill(0xAB);
        assert_eq!(strip_header(&buf).unwrap().len(), 60);
        assert_eq!(strip_header(&buf).unwrap()[0], 0xAB);
        // No header, or a frame shorter than an Ethernet header, or oversized.
        assert!(strip_header(&buf[..8]).is_none());
        assert!(strip_header(&buf[..HDR_LEN + ETH_HDR_LEN - 1]).is_none());
        assert!(strip_header(&buf[..HDR_LEN + ETH_HDR_LEN]).is_some());
        assert!(strip_header(&frame(HDR_LEN + FRAME_MAX, 1)).is_some());
        assert!(strip_header(&frame(HDR_LEN + FRAME_MAX + 1, 1)).is_none());

        let mut out = [0xEEu8; BUF_MAX];
        let f = frame(64, 0x5A);
        let n = prepend_header(&f, &mut out).unwrap();
        assert_eq!(n, HDR_LEN + 64);
        assert_eq!(&out[..10], &[0; 10]);
        assert_eq!(u16::from_le_bytes([out[10], out[11]]), 1, "num_buffers");
        assert_eq!(&out[HDR_LEN..n], &f[..]);
        assert!(prepend_header(&f[..13], &mut out).is_none());
        assert!(prepend_header(&frame(FRAME_MAX + 1, 0), &mut out).is_none());
    }

    #[test]
    fn ring_is_fifo_and_bounded() {
        let mut r = FrameRing::new(3);
        assert_eq!(r.capacity(), 3);
        assert!(r.is_empty());
        assert_eq!(r.push(&frame(13, 0)), Err(FrameError::BadLength));
        assert_eq!(r.push(&frame(FRAME_MAX + 1, 0)), Err(FrameError::BadLength));
        for i in 1..=3u8 {
            r.push(&frame(14 + i as usize, i)).unwrap();
        }
        assert!(r.is_full());
        assert_eq!(r.push(&frame(14, 9)), Err(FrameError::Full));
        let mut out = [0u8; FRAME_MAX];
        assert_eq!(
            r.pop_into(&mut out[..10]),
            None,
            "too small keeps it queued"
        );
        assert_eq!(r.len(), 3);
        assert_eq!(r.pop_into(&mut out), Some(15));
        assert_eq!(out[0], 1);
        // Wrap around the end of the slot array.
        r.push(&frame(20, 4)).unwrap();
        assert_eq!(r.pop_into(&mut out), Some(16));
        assert_eq!(out[0], 2);
        assert_eq!(r.pop_into(&mut out), Some(17));
        assert_eq!(r.pop_into(&mut out), Some(20));
        assert_eq!(out[0], 4);
        assert_eq!(r.pop_into(&mut out), None);
        assert!(!r.discard());
    }

    #[test]
    fn max_frame_roundtrips() {
        let mut r = FrameRing::new(1);
        let f: alloc::vec::Vec<u8> = (0..FRAME_MAX).map(|i| i as u8).collect();
        r.push(&f).unwrap();
        let mut out = [0u8; FRAME_MAX];
        assert_eq!(r.pop_into(&mut out), Some(FRAME_MAX));
        assert_eq!(&out[..], &f[..]);
    }

    #[test]
    fn guest_transmit_counts_and_backpressure() {
        let mut n = NetCore::new();
        let mut buf = [0u8; HDR_LEN + 42];
        buf[HDR_LEN..].fill(7);
        assert_eq!(n.guest_transmit(&buf[..5]), Err(FrameError::BadLength));
        assert_eq!(n.stats.tx_dropped, 1);
        for _ in 0..RING_FRAMES {
            n.guest_transmit(&buf).unwrap();
        }
        assert_eq!(n.guest_transmit(&buf), Err(FrameError::Full));
        assert_eq!(n.stats.tx_frames, RING_FRAMES as u64);
        assert_eq!(n.stats.tx_bytes, 42 * RING_FRAMES as u64);
        let mut out = [0u8; FRAME_MAX];
        assert_eq!(n.tx.pop_into(&mut out), Some(42));
        assert_eq!(out[0], 7);
        assert_eq!(n.guest_transmit(&buf), Ok(()));
    }

    #[test]
    fn host_inject_to_guest_buffer() {
        let mut n = NetCore::new();
        let mut buf = [0u8; BUF_MAX];
        assert_eq!(n.rx_buffer(&mut buf), None);
        let f = frame(60, 0x11);
        n.host_inject(&f).unwrap();
        assert_eq!(n.host_inject(&f[..3]), Err(FrameError::BadLength));
        let len = n.rx_buffer(&mut buf).unwrap();
        assert_eq!(len, HDR_LEN + 60);
        assert_eq!(&buf[HDR_LEN..len], &f[..]);
        // Peeking does not consume.
        assert_eq!(n.rx.len(), 1);
        n.rx_complete(true);
        assert!(n.rx.is_empty());
        assert_eq!((n.stats.rx_frames, n.stats.rx_bytes), (1, 60));
        n.host_inject(&f).unwrap();
        n.rx_complete(false);
        assert_eq!((n.stats.rx_frames, n.stats.rx_dropped), (1, 1));
        n.rx_complete(true); // nothing pending: no effect
        assert_eq!(n.stats.rx_frames, 1);
        for _ in 0..RING_FRAMES {
            n.host_inject(&f).unwrap();
        }
        assert_eq!(n.host_inject(&f), Err(FrameError::Full));
    }
}
