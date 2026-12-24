//! RFC 2131 DHCPv4 client & dynamic ARP gateway resolution for `sys-net` (card 29.2).
//!
//! Executes `DHCPDISCOVER -> DHCPOFFER -> DHCPREQUEST -> DHCPACK` over `sys-net`'s
//! `hvchan`-backed uplink NIC (`e1000e` or `virtio-net`), parses Options 1 (subnet mask),
//! 3 (router), 6 (DNS), 51 (lease time), and 54 (server ID), and resolves the upstream
//! router's Ethernet MAC via ARP.
#![allow(dead_code)]

use hv_abi::{Hc, NET_FRAME_MAX, SysInfo};
use hvsh::CmdError;

use super::sys_net::NetVmSession;
use super::{SYSINFO_GPA, hc};

const ETH_HLEN: usize = 14;
const IP_HLEN: usize = 20;
const UDP_HLEN: usize = 8;
const BOOTP_FIXED: usize = 236;
/// RFC 1542 §2.1 minimum BOOTP/DHCP payload length (236-byte header + 64-byte vendor/options).
/// Many home routers (`dnsmasq`, `udhcpd`, `isc-dhcpd`) silently drop shorter DHCP frames.
const DHCP_MIN_PAYLOAD: usize = 300;
const DHCP_COOKIE: [u8; 4] = [99, 130, 83, 99];

const DHCP_DISCOVER: u8 = 1;
const DHCP_OFFER: u8 = 2;
const DHCP_REQUEST: u8 = 3;
const DHCP_ACK: u8 = 5;

const DHCP_ATTEMPTS: usize = 4;
const DHCP_WAIT_MS: u64 = 1_500;
const ARP_ATTEMPTS: usize = 3;
const ARP_WAIT_MS: u64 = 1_000;

/// Packet counters and first dropped RX frame sample captured during a DHCP/ARP exchange.
#[derive(Clone, Copy, Debug, Default)]
pub struct DhcpDiag {
    pub tx_dhcp: u32,
    pub tx_arp: u32,
    pub rx_total: u32,
    pub rx_arp: u32,
    pub rx_udp: u32,
    pub rx_dhcp: u32,
    pub rx_dropped: u32,
    pub drop_len: u16,
    pub drop_ethertype: u16,
    pub drop_head: [u8; 16],
    drop_was_dhcp: bool,
}

/// Dynamic IPv4 lease and resolved router MAC acquired by [`DhcpClient`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DhcpLease {
    pub ip: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub server_id: [u8; 4],
    pub lease_secs: u32,
    pub gateway_mac: [u8; 6],
    /// Optional WireGuard UDP peer port advertised via SLIRP BOOTP `bootfile=wg:<port>` (card 45.3).
    pub wg_peer_port: Option<u16>,
}

/// Stateless/bounded RFC 2131 DHCPv4 client for `sys-net`.
pub struct DhcpClient {
    mac: [u8; 6],
    xid: u32,
}

impl DhcpClient {
    pub const fn new(mac: [u8; 6], xid: u32) -> Self {
        Self { mac, xid }
    }

    fn tsc_khz() -> u64 {
        if hc(Hc::SysInfo, SYSINFO_GPA, 0) == 0 {
            // SAFETY: `SYSINFO_GPA` is identity-mapped dom0 staging RAM populated by `Hc::SysInfo`.
            let si = unsafe { core::ptr::read_volatile(SYSINFO_GPA as *const SysInfo) };
            if si.tsc_khz >= 100_000 {
                return si.tsc_khz;
            }
        }
        2_500_000
    }

    #[inline]
    fn rdtsc() -> u64 {
        // SAFETY: `rdtsc` is unprivileged and always available on x86_64.
        unsafe { core::arch::x86_64::_rdtsc() }
    }

    /// Runs `DHCPDISCOVER -> DHCPOFFER -> DHCPREQUEST -> DHCPACK` and resolves `lease.gateway`
    /// to `lease.gateway_mac` via ARP over `sys_net`.
    pub fn acquire(&self, sys_net: &NetVmSession) -> Result<DhcpLease, CmdError> {
        self.acquire_with_diag(sys_net).0
    }

    /// Runs `DHCPDISCOVER -> DHCPOFFER -> DHCPREQUEST -> DHCPACK` + gateway ARP and returns both
    /// the lease result and detailed TX/RX/drop counters (`net-dhcp-test`).
    pub fn acquire_with_diag(
        &self,
        sys_net: &NetVmSession,
    ) -> (Result<DhcpLease, CmdError>, DhcpDiag) {
        let mut diag = DhcpDiag::default();
        let mut tx = [0u8; 512];
        let mut rx = [0u8; NET_FRAME_MAX];
        let tsc_khz = Self::tsc_khz();

        // Drain any stale pre-existing LAN / detached-session RX backlog from `sys-net` and the
        // host NIC RX ring before transmitting `DHCPDISCOVER` so `r8125` starts un-throttled.
        if let Err(e) = sys_net.drain_stale_rx() {
            return (Err(e), diag);
        }

        // 1. DHCPDISCOVER -> DHCPOFFER (instant on SLIRP; up to 4 * 1.5s on real home routers).
        let mut offer = None;
        for attempt in 0..DHCP_ATTEMPTS {
            let secs = (attempt as u16).saturating_mul(2);
            let dlen = self.build_discover(secs, &mut tx);
            match sys_net.tx_frame_retry(&tx[..dlen]) {
                Ok(true) => diag.tx_dhcp = diag.tx_dhcp.saturating_add(1),
                Ok(false) => {}
                Err(e) => return (Err(e), diag),
            }
            let deadline = Self::rdtsc().wrapping_add(tsc_khz.saturating_mul(DHCP_WAIT_MS));
            let mut steps = 0u32;
            while steps < 16 || (Self::rdtsc().wrapping_sub(deadline) as i64) < 0 {
                if let Err(e) = sys_net.step() {
                    return (Err(e), diag);
                }
                steps = steps.saturating_add(1);
                while let Some(n) = sys_net.rx_frame(&mut rx) {
                    let is_dhcp = Self::classify_rx(&mut diag, &rx[..n]);
                    if let Some(o) = self.parse_reply(&rx[..n], DHCP_OFFER) {
                        offer = Some(o);
                        break;
                    }
                    Self::record_drop(&mut diag, &rx[..n], is_dhcp);
                }
                if offer.is_some() {
                    break;
                }
            }
            if offer.is_some() {
                break;
            }
        }
        let Some(offer) = offer else {
            return (
                Err(CmdError::Msg("dhcp-client: no DHCPOFFER received")),
                diag,
            );
        };

        // 2. DHCPREQUEST -> DHCPACK
        let mut ack = None;
        for attempt in 0..DHCP_ATTEMPTS {
            let secs = (attempt as u16).saturating_mul(2);
            let rlen = self.build_request(&offer, secs, &mut tx);
            match sys_net.tx_frame_retry(&tx[..rlen]) {
                Ok(true) => diag.tx_dhcp = diag.tx_dhcp.saturating_add(1),
                Ok(false) => {}
                Err(e) => return (Err(e), diag),
            }
            let deadline = Self::rdtsc().wrapping_add(tsc_khz.saturating_mul(DHCP_WAIT_MS));
            let mut steps = 0u32;
            while steps < 16 || (Self::rdtsc().wrapping_sub(deadline) as i64) < 0 {
                if let Err(e) = sys_net.step() {
                    return (Err(e), diag);
                }
                steps = steps.saturating_add(1);
                while let Some(n) = sys_net.rx_frame(&mut rx) {
                    let is_dhcp = Self::classify_rx(&mut diag, &rx[..n]);
                    if let Some(a) = self.parse_reply(&rx[..n], DHCP_ACK) {
                        ack = Some(a);
                        break;
                    }
                    Self::record_drop(&mut diag, &rx[..n], is_dhcp);
                }
                if ack.is_some() {
                    break;
                }
            }
            if ack.is_some() {
                break;
            }
        }
        let Some(mut lease) = ack else {
            return (Err(CmdError::Msg("dhcp-client: no DHCPACK received")), diag);
        };
        if lease.gateway == [0; 4] {
            lease.gateway = offer.gateway;
        }
        if lease.gateway == [0; 4] {
            lease.gateway = lease.server_id;
        }
        if lease.dns == [0; 4] {
            lease.dns = offer.dns;
        }
        if lease.dns == [0; 4] {
            lease.dns = lease.gateway;
        }
        if lease.mask == [0; 4] {
            lease.mask = offer.mask;
        }
        if lease.mask == [0; 4] {
            lease.mask = [255, 255, 255, 0];
        }
        if lease.lease_secs == 0 {
            lease.lease_secs = offer.lease_secs;
        }
        if lease.wg_peer_port.is_none() {
            lease.wg_peer_port = offer.wg_peer_port;
        }

        // 3. Dynamically resolve upstream router MAC via ARP.
        let alen = self.build_arp_request(lease.ip, lease.gateway, &mut tx);
        let mut gw_mac = None;
        for _ in 0..ARP_ATTEMPTS {
            match sys_net.tx_frame_retry(&tx[..alen]) {
                Ok(true) => diag.tx_arp = diag.tx_arp.saturating_add(1),
                Ok(false) => {}
                Err(e) => return (Err(e), diag),
            }
            let deadline = Self::rdtsc().wrapping_add(tsc_khz.saturating_mul(ARP_WAIT_MS));
            let mut steps = 0u32;
            while steps < 16 || (Self::rdtsc().wrapping_sub(deadline) as i64) < 0 {
                if let Err(e) = sys_net.step() {
                    return (Err(e), diag);
                }
                steps = steps.saturating_add(1);
                while let Some(n) = sys_net.rx_frame(&mut rx) {
                    let is_dhcp = Self::classify_rx(&mut diag, &rx[..n]);
                    if let Some(m) = Self::parse_arp_reply(&rx[..n], lease.gateway) {
                        gw_mac = Some(m);
                        break;
                    }
                    Self::record_drop(&mut diag, &rx[..n], is_dhcp);
                }
                if gw_mac.is_some() {
                    break;
                }
            }
            if gw_mac.is_some() {
                break;
            }
        }
        let Some(gw_mac) = gw_mac else {
            return (
                Err(CmdError::Msg(
                    "dhcp-client: failed to resolve gateway MAC via ARP",
                )),
                diag,
            );
        };
        lease.gateway_mac = gw_mac;
        (Ok(lease), diag)
    }

    fn classify_rx(diag: &mut DhcpDiag, frame: &[u8]) -> bool {
        diag.rx_total = diag.rx_total.saturating_add(1);
        if frame.len() < ETH_HLEN {
            return false;
        }
        let et = u16::from_be_bytes([frame[12], frame[13]]);
        if et == 0x0806 {
            diag.rx_arp = diag.rx_arp.saturating_add(1);
            return false;
        }
        if et == 0x0800 && frame.len() >= ETH_HLEN + IP_HLEN {
            let ip = &frame[ETH_HLEN..];
            let ihl = usize::from(ip[0] & 0x0F) * 4;
            if (ip[0] >> 4) == 4 && ihl >= IP_HLEN && ip[9] == 17 && ip.len() >= ihl + UDP_HLEN {
                diag.rx_udp = diag.rx_udp.saturating_add(1);
                let udp = &ip[ihl..];
                let sport = u16::from_be_bytes([udp[0], udp[1]]);
                let dport = u16::from_be_bytes([udp[2], udp[3]]);
                if (sport == 67 && dport == 68) || (sport == 68 && dport == 67) {
                    diag.rx_dhcp = diag.rx_dhcp.saturating_add(1);
                    return true;
                }
            }
        }
        false
    }

    fn record_drop(diag: &mut DhcpDiag, frame: &[u8], is_dhcp: bool) {
        let first = diag.rx_dropped == 0;
        diag.rx_dropped = diag.rx_dropped.saturating_add(1);
        if first || (is_dhcp && !diag.drop_was_dhcp) {
            diag.drop_len = frame.len().min(u16::MAX as usize) as u16;
            diag.drop_ethertype = if frame.len() >= ETH_HLEN {
                u16::from_be_bytes([frame[12], frame[13]])
            } else {
                0
            };
            diag.drop_head = [0; 16];
            let copy = frame.len().min(diag.drop_head.len());
            diag.drop_head[..copy].copy_from_slice(&frame[..copy]);
            diag.drop_was_dhcp = is_dhcp;
        }
    }

    fn build_discover(&self, secs: u16, out: &mut [u8]) -> usize {
        let mut opts = [0u8; 64];
        let mut n = 0;
        // Option 53: DHCP Message Type = DISCOVER (1)
        opts[n..n + 3].copy_from_slice(&[53, 1, DHCP_DISCOVER]);
        n += 3;
        // Option 61: Client Identifier (type 1 = Ethernet + 6-byte MAC)
        opts[n..n + 3].copy_from_slice(&[61, 7, 1]);
        opts[n + 3..n + 9].copy_from_slice(&self.mac);
        n += 9;
        // Option 55: Parameter Request List (1=mask, 3=router, 6=dns, 51=lease)
        opts[n..n + 6].copy_from_slice(&[55, 4, 1, 3, 6, 51]);
        n += 6;
        opts[n] = 255;
        n += 1;
        self.build_dhcp_frame(&opts[..n], secs, out)
    }

    fn build_request(&self, offer: &DhcpLease, secs: u16, out: &mut [u8]) -> usize {
        let mut opts = [0u8; 64];
        let mut n = 0;
        // Option 53: DHCP Message Type = REQUEST (3)
        opts[n..n + 3].copy_from_slice(&[53, 1, DHCP_REQUEST]);
        n += 3;
        // Option 61: Client Identifier (type 1 = Ethernet + 6-byte MAC)
        opts[n..n + 3].copy_from_slice(&[61, 7, 1]);
        opts[n + 3..n + 9].copy_from_slice(&self.mac);
        n += 9;
        // Option 50: Requested IP Address
        opts[n..n + 2].copy_from_slice(&[50, 4]);
        opts[n + 2..n + 6].copy_from_slice(&offer.ip);
        n += 6;
        // Option 54: Server Identifier
        if offer.server_id != [0; 4] {
            opts[n..n + 2].copy_from_slice(&[54, 4]);
            opts[n + 2..n + 6].copy_from_slice(&offer.server_id);
            n += 6;
        }
        // Option 55: Parameter Request List
        opts[n..n + 6].copy_from_slice(&[55, 4, 1, 3, 6, 51]);
        n += 6;
        opts[n] = 255;
        n += 1;
        self.build_dhcp_frame(&opts[..n], secs, out)
    }

    fn build_dhcp_frame(&self, opts: &[u8], secs: u16, out: &mut [u8]) -> usize {
        let dhcp_len = (BOOTP_FIXED + 4 + opts.len()).max(DHCP_MIN_PAYLOAD);
        let udp_len = UDP_HLEN + dhcp_len;
        let ip_len = IP_HLEN + udp_len;
        let total = ETH_HLEN + ip_len;
        out[..total].fill(0);

        // Ethernet header: broadcast dst, our mac src, IPv4 ethertype.
        out[0..6].copy_from_slice(&[0xFF; 6]);
        out[6..12].copy_from_slice(&self.mac);
        out[12..14].copy_from_slice(&0x0800u16.to_be_bytes());

        // IPv4 header: 0.0.0.0 -> 255.255.255.255, UDP (17).
        let src_ip = [0u8; 4];
        let dst_ip = [255u8; 4];
        let ip = &mut out[ETH_HLEN..ETH_HLEN + IP_HLEN];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
        ip[8] = 64;
        ip[9] = 17;
        ip[12..16].copy_from_slice(&src_ip);
        ip[16..20].copy_from_slice(&dst_ip);
        let csum = ipv4_checksum(ip);
        ip[10..12].copy_from_slice(&csum.to_be_bytes());

        // BOOTP + DHCP options (zero-padded to at least 300 bytes per RFC 1542 §2.1).
        let udp_off = ETH_HLEN + IP_HLEN;
        {
            let b = &mut out[udp_off + UDP_HLEN..total];
            b[0] = 1; // BOOTREQUEST
            b[1] = 1; // Ethernet
            b[2] = 6; // MAC len
            b[4..8].copy_from_slice(&self.xid.to_be_bytes());
            b[8..10].copy_from_slice(&secs.to_be_bytes());
            b[10..12].copy_from_slice(&0x8000u16.to_be_bytes()); // broadcast flag
            b[28..34].copy_from_slice(&self.mac);
            b[BOOTP_FIXED..BOOTP_FIXED + 4].copy_from_slice(&DHCP_COOKIE);
            b[BOOTP_FIXED + 4..BOOTP_FIXED + 4 + opts.len()].copy_from_slice(opts);
        }

        // UDP header: sport 68 -> dport 67 with computed RFC 768 checksum.
        out[udp_off..udp_off + 2].copy_from_slice(&68u16.to_be_bytes());
        out[udp_off + 2..udp_off + 4].copy_from_slice(&67u16.to_be_bytes());
        out[udp_off + 4..udp_off + 6].copy_from_slice(&(udp_len as u16).to_be_bytes());
        let ucsum = udp_ipv4_checksum(src_ip, dst_ip, &out[udp_off..total]);
        out[udp_off + 6..udp_off + 8].copy_from_slice(&ucsum.to_be_bytes());

        total
    }

    fn parse_reply(&self, frame: &[u8], expect_type: u8) -> Option<DhcpLease> {
        if frame.len() < ETH_HLEN + IP_HLEN + UDP_HLEN + BOOTP_FIXED + 4 {
            return None;
        }
        if u16::from_be_bytes([frame[12], frame[13]]) != 0x0800 {
            return None;
        }
        let ip = &frame[ETH_HLEN..];
        let ihl = usize::from(ip[0] & 0x0F) * 4;
        if ip[0] >> 4 != 4
            || ihl < IP_HLEN
            || ip[9] != 17
            || ip.len() < ihl + UDP_HLEN + BOOTP_FIXED + 4
        {
            return None;
        }
        let udp = &ip[ihl..];
        let sport = u16::from_be_bytes([udp[0], udp[1]]);
        let dport = u16::from_be_bytes([udp[2], udp[3]]);
        if sport != 67 || dport != 68 {
            return None;
        }
        let b = &udp[UDP_HLEN..];
        if b[0] != 2
            || u32::from_be_bytes([b[4], b[5], b[6], b[7]]) != self.xid
            || b[28..34] != self.mac
            || b[BOOTP_FIXED..BOOTP_FIXED + 4] != DHCP_COOKIE
        {
            return None;
        }
        let yiaddr = [b[16], b[17], b[18], b[19]];
        let siaddr = [b[20], b[21], b[22], b[23]];
        let wg_peer_port = parse_wg_bootfile_port(&b[108..236]);
        let mut msg_type = 0u8;
        let mut mask = [0u8; 4];
        let mut gateway = [0u8; 4];
        let mut dns = [0u8; 4];
        let mut server_id = siaddr;
        let mut lease_secs = 0u32;

        let mut i = BOOTP_FIXED + 4;
        while i < b.len() {
            let code = b[i];
            i += 1;
            if code == 0 {
                continue;
            }
            if code == 255 {
                break;
            }
            if i >= b.len() {
                break;
            }
            let len = usize::from(b[i]);
            i += 1;
            if i + len > b.len() {
                break;
            }
            let val = &b[i..i + len];
            match code {
                53 if len == 1 => msg_type = val[0],
                1 if len >= 4 => mask.copy_from_slice(&val[..4]),
                3 if len >= 4 => gateway.copy_from_slice(&val[..4]),
                6 if len >= 4 => dns.copy_from_slice(&val[..4]),
                51 if len >= 4 => lease_secs = u32::from_be_bytes([val[0], val[1], val[2], val[3]]),
                54 if len >= 4 => server_id.copy_from_slice(&val[..4]),
                _ => {}
            }
            i += len;
        }
        if msg_type != expect_type || yiaddr == [0; 4] {
            return None;
        }
        Some(DhcpLease {
            ip: yiaddr,
            mask,
            gateway,
            dns,
            server_id,
            lease_secs,
            gateway_mac: [0; 6],
            wg_peer_port,
        })
    }

    fn build_arp_request(&self, src_ip: [u8; 4], target_ip: [u8; 4], out: &mut [u8]) -> usize {
        out[..60].fill(0);
        out[0..6].copy_from_slice(&[0xFF; 6]);
        out[6..12].copy_from_slice(&self.mac);
        out[12..14].copy_from_slice(&[0x08, 0x06]);
        out[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
        out[22..28].copy_from_slice(&self.mac);
        out[28..32].copy_from_slice(&src_ip);
        out[38..42].copy_from_slice(&target_ip);
        60
    }

    fn parse_arp_reply(frame: &[u8], target_ip: [u8; 4]) -> Option<[u8; 6]> {
        if frame.len() >= 42
            && frame[12..14] == [0x08, 0x06]
            && frame[20..22] == [0, 2]
            && frame[28..32] == target_ip
        {
            let mut m = [0u8; 6];
            m.copy_from_slice(&frame[22..28]);
            Some(m)
        } else {
            None
        }
    }
}

fn parse_wg_bootfile_port(bp_file: &[u8]) -> Option<u16> {
    if bp_file.len() < 4 || &bp_file[..3] != b"wg:" {
        return None;
    }
    let mut port: u32 = 0;
    let mut digits = 0usize;
    for &b in &bp_file[3..] {
        if b == 0 || b == b' ' || b == b'\n' || b == b'\r' {
            break;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        port = port * 10 + u32::from(b - b'0');
        if port > u32::from(u16::MAX) {
            return None;
        }
        digits += 1;
    }
    if digits == 0 || port == 0 {
        return None;
    }
    Some(port as u16)
}

fn ipv4_checksum(hdr: &[u8]) -> u16 {
    let mut sum = 0u32;
    for c in hdr.chunks_exact(2) {
        sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn udp_ipv4_checksum(src: [u8; 4], dst: [u8; 4], udp_seg: &[u8]) -> u16 {
    let mut sum = 0u32;
    sum += u32::from(u16::from_be_bytes([src[0], src[1]]));
    sum += u32::from(u16::from_be_bytes([src[2], src[3]]));
    sum += u32::from(u16::from_be_bytes([dst[0], dst[1]]));
    sum += u32::from(u16::from_be_bytes([dst[2], dst[3]]));
    sum += 17u32;
    sum += (udp_seg.len() as u16) as u32;
    let mut chunks = udp_seg.chunks_exact(2);
    for c in &mut chunks {
        sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += u32::from(last) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    let c = !(sum as u16);
    if c == 0 { 0xFFFF } else { c }
}
