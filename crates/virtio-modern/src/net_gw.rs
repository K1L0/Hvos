//! User-space network gateway for `dom0` (card 20.1): answers a guest's Ethernet frames with
//! ARP, DHCP (`DHCPDISCOVER` -> `DHCPOFFER`, `DHCPREQUEST` -> `DHCPACK`) and ICMP Echo.
//!
//! Pure `no_std`, no `alloc`, no dependencies: `dom0-rt` includes this file with `#[path]` (it has
//! no heap). The gateway is stateless apart from its counters: `NetGateway::handle` takes one
//! received frame and builds at most one reply frame in the caller's buffer.
//!
//! Addresses follow QEMU's user-mode network: gateway `10.0.2.2` (MAC `52:54:00:12:35:02`),
//! DNS `10.0.2.3`, netmask `255.255.255.0`, lease `10.0.2.<14 + slot>`.

/// Gateway MAC address. Deliberately outside `52:54:00:12:34:<dom_id>`: domain ids start at 2,
/// so `...:34:02` would be domA's own MAC (20.3).
pub const GW_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x35, 0x02];
/// Gateway (and DHCP server, and DHCP router) IPv4 address.
pub const GW_IP: [u8; 4] = [10, 0, 2, 2];
/// DNS server advertised by DHCP.
pub const DNS_IP: [u8; 4] = [10, 0, 2, 3];
/// Subnet mask advertised by DHCP.
pub const NETMASK: [u8; 4] = [255, 255, 255, 0];
/// Subnet broadcast address advertised by DHCP.
pub const BROADCAST_IP: [u8; 4] = [10, 0, 2, 255];
/// Lease time in seconds.
pub const LEASE_SECS: u32 = 86_400;
/// Largest slot (`10.0.2.<14 + slot>` must stay below the broadcast address).
pub const MAX_SLOT: u8 = 200;

const ETH_HLEN: usize = 14;
const ETH_MIN: usize = 60;
const ETHERTYPE_IPV4: u16 = 0x0800;
const ETHERTYPE_ARP: u16 = 0x0806;
const PROTO_ICMP: u8 = 1;
const PROTO_UDP: u8 = 17;
const PROTO_TCP: u8 = 6;
const TCP_HLEN: usize = 20;
const TCP_FIN: u8 = 0x01;
const TCP_SYN: u8 = 0x02;
const TCP_RST: u8 = 0x04;
const TCP_PSH: u8 = 0x08;
const TCP_ACK: u8 = 0x10;
const TCP_WINDOW: u16 = 8192;
const TCP_MSS: u16 = 1460;
/// Initial send sequence number of the first connection (later ones add `ISS_STEP` each).
const ISS_BASE: u32 = 0x4856_4F53;
const ISS_STEP: u32 = 0x0001_0000;
/// TCP port the gateway listens on.
pub const HTTP_PORT: u16 = 8080;
/// The one response the HTTP listener serves (to `GET / `).
pub const HTTP_RESPONSE: &[u8] = b"HTTP/1.0 200 OK\r\nContent-Length: 16\r\n\r\nHVOS_GW_HTTP_OK\n";
const IP_HLEN: usize = 20;
const UDP_HLEN: usize = 8;
const BOOTP_FIXED: usize = 236;
const DHCP_MAGIC: [u8; 4] = [99, 130, 83, 99];
const DHCP_SERVER_PORT: u16 = 67;
const DHCP_CLIENT_PORT: u16 = 68;

const DHCPDISCOVER: u8 = 1;
const DHCPOFFER: u8 = 2;
const DHCPREQUEST: u8 = 3;
const DHCPACK: u8 = 5;
const DHCPNAK: u8 = 6;

/// Counters of what the gateway answered (and ignored).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GwStats {
    pub arp_replies: u32,
    pub dhcp_offers: u32,
    pub dhcp_acks: u32,
    pub dhcp_naks: u32,
    pub icmp_replies: u32,
    /// SYN-ACKs sent (connections accepted).
    pub tcp_syn_acks: u32,
    /// HTTP responses sent (first transmissions, not retransmissions).
    pub http_responses: u32,
    /// Connections that completed the FIN exchange in both directions.
    pub tcp_closed: u32,
    /// RST segments sent.
    pub tcp_resets: u32,
    /// Frames that produced no reply.
    pub ignored: u32,
}

/// The gateway. `slot` selects the leased address `10.0.2.<14 + slot>`.
#[derive(Clone, Copy, Debug)]
pub struct NetGateway {
    lease: [u8; 4],
    dns_ip: [u8; 4],
    stats: GwStats,
    conn: TcpConn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TcpState {
    Closed,
    /// SYN-ACK sent, waiting for the client's ACK.
    SynRcvd,
    /// Handshake done, waiting for the request.
    Established,
    /// Response + FIN sent, our FIN not yet acknowledged.
    FinSent,
    /// Our FIN was acknowledged, waiting for the client's FIN.
    FinAcked,
}

/// The single bounded TCP connection (no queues: the response is rebuilt on retransmission).
#[derive(Clone, Copy, Debug)]
struct TcpConn {
    state: TcpState,
    mac: [u8; 6],
    port: u16,
    iss: u32,
    /// Next sequence number expected from the client.
    rcv_nxt: u32,
    /// Sequence number of the first request byte (to recognise a retransmitted request).
    req_seq: u32,
    /// Next sequence number we will send (`iss + 1` until the response goes out).
    snd_nxt: u32,
    peer_fin: bool,
    /// Connections accepted so far (varies the ISS).
    count: u32,
}

#[derive(Clone, Copy)]
struct Peer {
    mac: [u8; 6],
    ip: [u8; 4],
    port: u16,
}

impl NetGateway {
    /// Gateway leasing `10.0.2.<14 + slot>` (`slot` is clamped to `MAX_SLOT`).
    pub const fn new(slot: u8) -> Self {
        let slot = if slot > MAX_SLOT { MAX_SLOT } else { slot };
        NetGateway {
            lease: [10, 0, 2, 14 + slot],
            dns_ip: DNS_IP,
            stats: GwStats {
                arp_replies: 0,
                dhcp_offers: 0,
                dhcp_acks: 0,
                dhcp_naks: 0,
                icmp_replies: 0,
                tcp_syn_acks: 0,
                http_responses: 0,
                tcp_closed: 0,
                tcp_resets: 0,
                ignored: 0,
            },
            conn: TcpConn {
                state: TcpState::Closed,
                mac: [0; 6],
                port: 0,
                iss: 0,
                rcv_nxt: 0,
                req_seq: 0,
                snd_nxt: 0,
                peer_fin: false,
                count: 0,
            },
        }
    }

    /// The address this gateway leases.
    pub const fn lease_ip(&self) -> [u8; 4] {
        self.lease
    }

    pub const fn stats(&self) -> GwStats {
        self.stats
    }

    /// Processes one frame received from the guest. Returns the length of the reply written to
    /// `out` (at least 60 bytes, zero padded), or `None` when the frame needs no reply or `out`
    /// is too small (`out.len() >= 600` is always enough).
    pub fn handle(&mut self, frame: &[u8], out: &mut [u8]) -> Option<usize> {
        let r = self.dispatch(frame, out);
        if r.is_none() {
            self.stats.ignored += 1;
        }
        r
    }

    fn dispatch(&mut self, frame: &[u8], out: &mut [u8]) -> Option<usize> {
        if frame.len() < ETH_HLEN || out.len() < ETH_MIN {
            return None;
        }
        let ty = u16::from_be_bytes([frame[12], frame[13]]);
        let body = &frame[ETH_HLEN..];
        let mut src_mac = [0u8; 6];
        src_mac.copy_from_slice(&frame[6..12]);
        match ty {
            ETHERTYPE_ARP => self.arp(body, out),
            ETHERTYPE_IPV4 => self.ipv4(src_mac, body, out),
            _ => None,
        }
    }

    fn arp(&mut self, p: &[u8], out: &mut [u8]) -> Option<usize> {
        // htype 1, ptype IPv4, hlen 6, plen 4, op 1 (request), target IP = gateway.
        if p.len() < 28
            || p[..8] != [0, 1, 8, 0, 6, 4, 0, 1]
            || p[24..28] != GW_IP
            || p[14..18] == [0; 4]
        {
            return None;
        }
        let mut sha = [0u8; 6];
        sha.copy_from_slice(&p[8..14]);
        let mut spa = [0u8; 4];
        spa.copy_from_slice(&p[14..18]);
        out[..ETH_MIN].fill(0);
        eth_header(out, sha, ETHERTYPE_ARP);
        let a = &mut out[ETH_HLEN..];
        a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
        a[8..14].copy_from_slice(&GW_MAC);
        a[14..18].copy_from_slice(&GW_IP);
        a[18..24].copy_from_slice(&sha);
        a[24..28].copy_from_slice(&spa);
        self.stats.arp_replies += 1;
        Some(ETH_MIN)
    }

    fn ipv4(&mut self, src_mac: [u8; 6], p: &[u8], out: &mut [u8]) -> Option<usize> {
        if p.len() < IP_HLEN || p[0] >> 4 != 4 {
            return None;
        }
        let ihl = usize::from(p[0] & 0x0F) * 4;
        let total = usize::from(u16::from_be_bytes([p[2], p[3]]));
        if ihl < IP_HLEN || total < ihl || total > p.len() || checksum(&p[..ihl], 0) != 0 {
            return None;
        }
        // Fragments (MF set or a non-zero offset) are not reassembled.
        if u16::from_be_bytes([p[6], p[7]]) & 0x3FFF != 0 {
            return None;
        }
        let mut src = [0u8; 4];
        src.copy_from_slice(&p[12..16]);
        let mut dst = [0u8; 4];
        dst.copy_from_slice(&p[16..20]);
        let payload = &p[ihl..total];
        match p[9] {
            PROTO_ICMP if dst == GW_IP => self.icmp(src_mac, src, payload, out),
            PROTO_TCP if dst == GW_IP => self.tcp(src_mac, src, payload, out),
            PROTO_UDP if dst == GW_IP || dst == [255; 4] => self.udp(src_mac, payload, out),
            _ => None,
        }
    }

    fn icmp(
        &mut self,
        src_mac: [u8; 6],
        src_ip: [u8; 4],
        m: &[u8],
        out: &mut [u8],
    ) -> Option<usize> {
        // Echo request: type 8, code 0, valid checksum.
        if m.len() < 8 || m[0] != 8 || m[1] != 0 || checksum(m, 0) != 0 {
            return None;
        }
        let total = IP_HLEN + m.len();
        let len = (ETH_HLEN + total).max(ETH_MIN);
        if len > out.len() {
            return None;
        }
        out[..len].fill(0);
        eth_header(out, src_mac, ETHERTYPE_IPV4);
        ip_header(&mut out[ETH_HLEN..], PROTO_ICMP, total, GW_IP, src_ip);
        let r = &mut out[ETH_HLEN + IP_HLEN..ETH_HLEN + total];
        r.copy_from_slice(m);
        r[0] = 0; // Echo Reply
        r[2] = 0;
        r[3] = 0;
        let c = checksum(r, 0);
        r[2..4].copy_from_slice(&c.to_be_bytes());
        self.stats.icmp_replies += 1;
        Some(len)
    }

    fn tcp(
        &mut self,
        src_mac: [u8; 6],
        src_ip: [u8; 4],
        t: &[u8],
        out: &mut [u8],
    ) -> Option<usize> {
        if t.len() < TCP_HLEN {
            return None;
        }
        let doff = usize::from(t[12] >> 4) * 4;
        if doff < TCP_HLEN || doff > t.len() {
            return None;
        }
        let mut pseudo = [0u8; 12];
        pseudo[0..4].copy_from_slice(&src_ip);
        pseudo[4..8].copy_from_slice(&GW_IP);
        pseudo[9] = PROTO_TCP;
        pseudo[10..12].copy_from_slice(&(t.len() as u16).to_be_bytes());
        if checksum(t, checksum_sum(&pseudo, 0)) != 0 {
            return None;
        }
        let sport = u16::from_be_bytes([t[0], t[1]]);
        let dport = u16::from_be_bytes([t[2], t[3]]);
        if dport != HTTP_PORT || src_ip != self.lease {
            return None;
        }
        let seq = u32::from_be_bytes([t[4], t[5], t[6], t[7]]);
        let ack = u32::from_be_bytes([t[8], t[9], t[10], t[11]]);
        let flags = t[13];
        let data = &t[doff..];
        let peer = Peer {
            mac: src_mac,
            ip: src_ip,
            port: sport,
        };
        let c = self.conn;
        let known = c.state != TcpState::Closed && c.port == sport && c.mac == src_mac;

        if flags & TCP_RST != 0 {
            if known {
                self.conn.state = TcpState::Closed;
            }
            return None;
        }
        if flags & TCP_SYN != 0 && flags & TCP_ACK == 0 {
            let retransmit =
                known && c.state == TcpState::SynRcvd && seq.wrapping_add(1) == c.rcv_nxt;
            if !retransmit {
                let iss = ISS_BASE.wrapping_add(c.count.wrapping_mul(ISS_STEP));
                self.conn = TcpConn {
                    state: TcpState::SynRcvd,
                    mac: src_mac,
                    port: sport,
                    iss,
                    rcv_nxt: seq.wrapping_add(1),
                    req_seq: 0,
                    snd_nxt: iss.wrapping_add(1),
                    peer_fin: false,
                    count: c.count.wrapping_add(1),
                };
                self.stats.tcp_syn_acks += 1;
            }
            let c = self.conn;
            return tcp_out(out, peer, TCP_SYN | TCP_ACK, c.iss, c.rcv_nxt, true, &[]);
        }
        if !known {
            self.stats.tcp_resets += 1;
            return if flags & TCP_ACK != 0 {
                tcp_out(out, peer, TCP_RST, ack, 0, false, &[])
            } else {
                let n = data.len() as u32 + u32::from(flags & TCP_FIN != 0);
                tcp_out(
                    out,
                    peer,
                    TCP_RST | TCP_ACK,
                    0,
                    seq.wrapping_add(n),
                    false,
                    &[],
                )
            };
        }
        if flags & TCP_ACK == 0 {
            return None;
        }
        if c.state == TcpState::SynRcvd {
            if ack != c.snd_nxt {
                return None;
            }
            self.conn.state = TcpState::Established;
        }
        // The client acknowledged our FIN.
        if self.conn.state == TcpState::FinSent && ack == self.conn.snd_nxt {
            self.conn.state = TcpState::FinAcked;
        }
        let fin = flags & TCP_FIN != 0;
        let mut reply: Option<usize> = None;
        if !data.is_empty() {
            let c = self.conn;
            if seq == c.rcv_nxt && c.state == TcpState::Established {
                self.conn.rcv_nxt = c.rcv_nxt.wrapping_add(data.len() as u32);
                self.conn.req_seq = seq;
                if data.starts_with(b"GET / ") && find(data, b"\r\n\r\n") {
                    if fin {
                        self.conn.rcv_nxt = self.conn.rcv_nxt.wrapping_add(1);
                        self.conn.peer_fin = true;
                    }
                    self.conn.state = TcpState::FinSent;
                    self.conn.snd_nxt = c.iss.wrapping_add(1 + HTTP_RESPONSE.len() as u32 + 1);
                    self.stats.http_responses += 1;
                    return self.http_response(out, peer);
                } else if data.starts_with(b"GET ") && !find(data, b"\r\n\r\n") {
                    // Partial request: wait for the rest.
                } else {
                    // Anything but `GET /` is refused.
                    self.conn.state = TcpState::Closed;
                    self.stats.tcp_resets += 1;
                    return tcp_out(
                        out,
                        peer,
                        TCP_RST | TCP_ACK,
                        ack,
                        self.conn.rcv_nxt,
                        false,
                        &[],
                    );
                }
            } else if seq == c.req_seq && matches!(c.state, TcpState::FinSent | TcpState::FinAcked)
            {
                // Retransmitted request: resend the response.
                return self.http_response(out, peer);
            }
            let c = self.conn;
            reply = tcp_out(out, peer, TCP_ACK, c.snd_nxt, c.rcv_nxt, false, &[]);
        }
        if fin && !self.conn.peer_fin {
            let c = self.conn;
            if seq.wrapping_add(data.len() as u32) == c.rcv_nxt {
                self.conn.rcv_nxt = c.rcv_nxt.wrapping_add(1);
                self.conn.peer_fin = true;
                if c.state == TcpState::Established {
                    // FIN before any request: just close.
                    self.conn.state = TcpState::FinAcked;
                }
            }
            let c = self.conn;
            reply = tcp_out(out, peer, TCP_ACK, c.snd_nxt, c.rcv_nxt, false, &[]);
        } else if fin && data.is_empty() {
            // Retransmitted FIN: re-ACK it.
            let c = self.conn;
            reply = tcp_out(out, peer, TCP_ACK, c.snd_nxt, c.rcv_nxt, false, &[]);
        }
        if self.conn.state == TcpState::FinAcked && self.conn.peer_fin {
            self.conn.state = TcpState::Closed;
            self.stats.tcp_closed += 1;
        }
        reply
    }

    fn http_response(&self, out: &mut [u8], peer: Peer) -> Option<usize> {
        let c = self.conn;
        tcp_out(
            out,
            peer,
            TCP_PSH | TCP_ACK | TCP_FIN,
            c.iss.wrapping_add(1),
            c.rcv_nxt,
            false,
            HTTP_RESPONSE,
        )
    }

    fn udp(&mut self, src_mac: [u8; 6], u: &[u8], out: &mut [u8]) -> Option<usize> {
        if u.len() < UDP_HLEN {
            return None;
        }
        let sport = u16::from_be_bytes([u[0], u[1]]);
        let dport = u16::from_be_bytes([u[2], u[3]]);
        let ulen = usize::from(u16::from_be_bytes([u[4], u[5]]));
        if sport != DHCP_CLIENT_PORT
            || dport != DHCP_SERVER_PORT
            || ulen < UDP_HLEN
            || ulen > u.len()
        {
            return None;
        }
        self.dhcp(src_mac, &u[UDP_HLEN..ulen], out)
    }

    fn dhcp(&mut self, src_mac: [u8; 6], d: &[u8], out: &mut [u8]) -> Option<usize> {
        if d.len() < BOOTP_FIXED + 4 || d[0] != 1 || d[1] != 1 || d[2] != 6 {
            return None;
        }
        if d[BOOTP_FIXED..BOOTP_FIXED + 4] != DHCP_MAGIC {
            return None;
        }
        let (mut mtype, mut requested, mut server) = (0u8, [0u8; 4], [0u8; 4]);
        let opts = &d[BOOTP_FIXED + 4..];
        let mut i = 0;
        while i < opts.len() {
            let code = opts[i];
            if code == 255 {
                break;
            }
            if code == 0 {
                i += 1;
                continue;
            }
            let l = usize::from(*opts.get(i + 1)?);
            let v = opts.get(i + 2..i + 2 + l)?;
            match (code, l) {
                (53, 1) => mtype = v[0],
                (50, 4) => requested.copy_from_slice(v),
                (54, 4) => server.copy_from_slice(v),
                _ => {}
            }
            i += 2 + l;
        }
        // A request addressed to another server is none of our business.
        if server != [0; 4] && server != GW_IP {
            return None;
        }
        let ciaddr = [d[12], d[13], d[14], d[15]];
        let reply = match mtype {
            DHCPDISCOVER => DHCPOFFER,
            DHCPREQUEST => {
                let want = if requested != [0; 4] {
                    requested
                } else {
                    ciaddr
                };
                if want == [0; 4] || want == self.lease {
                    DHCPACK
                } else {
                    DHCPNAK
                }
            }
            _ => return None,
        };
        let ack = reply != DHCPNAK;

        // Ethernet + IPv4 + UDP + BOOTP + options (max 4+3+6+6+6+6+6+6+1 = 44 bytes).
        let mut opt = [0u8; 48];
        let mut n = 0;
        let mut put = |code: u8, v: &[u8]| {
            opt[n] = code;
            opt[n + 1] = v.len() as u8;
            opt[n + 2..n + 2 + v.len()].copy_from_slice(v);
            n += 2 + v.len();
        };
        put(53, &[reply]);
        put(54, &GW_IP);
        let dns = self.dns_ip;
        if ack {
            put(51, &LEASE_SECS.to_be_bytes());
            put(1, &NETMASK);
            put(3, &GW_IP);
            put(6, &dns);
            put(28, &BROADCAST_IP);
        }
        opt[n] = 255;
        n += 1;

        let udp_len = UDP_HLEN + BOOTP_FIXED + 4 + n;
        let total = IP_HLEN + udp_len;
        let len = (ETH_HLEN + total).max(ETH_MIN);
        if len > out.len() {
            return None;
        }
        out[..len].fill(0);
        eth_header(out, [0xFF; 6], ETHERTYPE_IPV4);
        ip_header(&mut out[ETH_HLEN..], PROTO_UDP, total, GW_IP, [255; 4]);
        let u = &mut out[ETH_HLEN + IP_HLEN..ETH_HLEN + total];
        u[0..2].copy_from_slice(&DHCP_SERVER_PORT.to_be_bytes());
        u[2..4].copy_from_slice(&DHCP_CLIENT_PORT.to_be_bytes());
        u[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
        let b = &mut u[UDP_HLEN..];
        b[0] = 2; // BOOTREPLY
        b[1] = 1;
        b[2] = 6;
        b[4..8].copy_from_slice(&d[4..8]); // xid
        b[10..12].copy_from_slice(&d[10..12]); // flags
        if ack {
            b[16..20].copy_from_slice(&self.lease); // yiaddr
        }
        b[20..24].copy_from_slice(&GW_IP); // siaddr
        b[24..28].copy_from_slice(&d[24..28]); // giaddr
        b[28..44].copy_from_slice(&d[28..44]); // chaddr
        b[BOOTP_FIXED..BOOTP_FIXED + 4].copy_from_slice(&DHCP_MAGIC);
        b[BOOTP_FIXED + 4..BOOTP_FIXED + 4 + n].copy_from_slice(&opt[..n]);
        // UDP checksum over the pseudo header; 0 is transmitted as 0xFFFF.
        let mut pseudo = [0u8; 12];
        pseudo[0..4].copy_from_slice(&GW_IP);
        pseudo[4..8].copy_from_slice(&[255; 4]);
        pseudo[9] = PROTO_UDP;
        pseudo[10..12].copy_from_slice(&(udp_len as u16).to_be_bytes());
        let c = checksum(u, checksum_sum(&pseudo, 0));
        u[6..8].copy_from_slice(&(if c == 0 { 0xFFFF } else { c }).to_be_bytes());
        // Replies go to the broadcast MAC: the client has no address yet. `src_mac` is the
        // client hardware address it used (chaddr); it is not needed for delivery.
        let _ = src_mac;
        if ack && mtype == DHCPREQUEST {
            self.stats.dhcp_acks += 1;
        } else if ack {
            self.stats.dhcp_offers += 1;
        } else {
            self.stats.dhcp_naks += 1;
        }
        Some(len)
    }
}

/// Number of virtual switch ports (one per attached domain).
pub const SWITCH_PORTS: usize = 4;
/// MAC learning table entries.
const MAC_TABLE: usize = 8;
/// Pseudo port number of the host uplink NIC (card 21.1): frames from `ingress(PORT_UPLINK, ..)`
/// came from the uplink, and `deliver(PORT_UPLINK, ..)` must be transmitted on it.
pub const PORT_UPLINK: usize = SWITCH_PORTS;
/// Guest IP -> (port, MAC) entries of the uplink MAC-NAT table.
const NAT_TABLE: usize = 8;
const ETH_MAX: usize = 1518;

/// What the virtual switch did with the frames it saw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwitchStats {
    /// Frames forwarded to exactly one learned port.
    pub unicast: u32,
    /// Frames sent to every other port (broadcast, multicast or unknown destination).
    pub flooded: u32,
    /// Frames the gateway answered (the reply goes back to the ingress port only).
    pub to_gateway: u32,
    /// IPv4 frames sent to the gateway MAC for another port's address, forwarded there.
    pub routed: u32,
    /// Frames dropped (bad source MAC, unattached port, malformed, filtered).
    pub dropped: u32,
    /// MAC table entries created or moved.
    pub learned: u32,
    /// Guest frames sent out of the uplink (source MAC rewritten to the uplink MAC).
    pub uplink_tx: u32,
    /// Uplink frames translated back to the owning guest.
    pub uplink_rx: u32,
    /// ARP requests answered with `GW_MAC` on behalf of off-switch hosts.
    pub proxy_arp: u32,
}

#[derive(Clone, Copy, Debug)]
struct SwitchPort {
    mac: [u8; 6],
    gw: NetGateway,
}

const NO_PORT: Option<SwitchPort> = None;

/// Virtual L2 switch (card 20.3): `SWITCH_PORTS` ports, one per domain, plus the built-in
/// gateway (`GW_IP`/`GW_MAC`). Port `n` leases `10.0.2.<15 + n>` (it owns a
/// `NetGateway::new(n + 1)`, so every domain has its own DHCP/TCP state).
///
/// * The source MAC of every frame is learned (`mac -> port`); a frame whose source differs
///   from the MAC the port was attached with is dropped (no spoofing).
/// * Frames to `GW_MAC` for `GW_IP`, and the ARP/DHCP broadcasts the gateway answers, are
///   handled by the ingress port's gateway; the reply goes back to that port only.
/// * Other broadcast/multicast frames and unknown unicast are flooded to every other port.
/// * Known unicast goes to its port only (never back to the ingress port).
/// * IPv4 sent to `GW_MAC` with another port's lease as destination is routed there
///   (Ethernet addresses rewritten, TTL untouched).
///
/// Heap-free: delivery is a callback, so the caller pushes each frame to the device.
/// Capability bitmask constants mirrored from `hv-abi` for `NetSwitch` port policy (card 27.0).
pub const PORT_CAP_NET_WAN: u64 = 1 << 0;
pub const PORT_CAP_NET_PEER: u64 = 1 << 1;
pub const PORT_CAP_DEFAULT: u64 = PORT_CAP_NET_WAN | PORT_CAP_NET_PEER;

/// Number of concurrent L4 SNAT/DNAT flows tracked across guest tabs (`10.0.2.15..18`).
const SNAT_FLOWS: usize = 128;

#[derive(Clone, Copy, Debug)]
struct SnatFlow {
    proto: u8,
    remote_ip: [u8; 4],
    remote_port: u16,
    local_port: u16,
    guest_ip: [u8; 4],
    guest_dst_ip: [u8; 4],
    port: u8,
    mac: [u8; 6],
}

#[derive(Clone, Debug)]
pub struct NetSwitch {
    ports: [Option<SwitchPort>; SWITCH_PORTS],
    /// Per-port network capability bitmask (`PORT_CAP_NET_WAN`, `PORT_CAP_NET_PEER`).
    port_caps: [u64; SWITCH_PORTS],
    table: [Option<([u8; 6], u8)>; MAC_TABLE],
    next_evict: usize,
    /// MAC of the host uplink NIC; `Some` enables the uplink (see `enable_uplink`).
    pub uplink_mac: Option<[u8; 6]>,
    /// MAC of the next hop behind the uplink (QEMU SLIRP's `GW_IP`); frames are dropped until known.
    pub uplink_gw_mac: Option<[u8; 6]>,
    /// Optional L3 uplink IPv4 address leased via DHCP (card 29.2). When `Some`, egress frames are
    /// SNAT'd to this address and ingress replies are DNAT'd back to the guest's internal lease.
    pub uplink_ip: Option<[u8; 4]>,
    /// Upstream DNS IPv4 propagated to downstream guests in DHCP Option 6 (default `DNS_IP`).
    pub uplink_dns: [u8; 4],
    /// Most recent `(guest_ip, port, guest_mac)` SNAT'd through `uplink_ip` (fallback when a frame
    /// has no L4 port tuple).
    last_snat: Option<([u8; 4], usize, [u8; 6])>,
    /// Per-flow SNAT/DNAT table so concurrent guest tabs (`10.0.2.15` / `.16` / `.17`) sharing
    /// `uplink_ip` demux DNS and TCP/UDP/ICMP replies back to the originating tab.
    snat_flows: [Option<SnatFlow>; SNAT_FLOWS],
    next_snat: usize,
    nat: [Option<([u8; 4], u8, [u8; 6])>; NAT_TABLE],
    next_nat: usize,
    stats: SwitchStats,
    scratch: [u8; ETH_MAX],
}

impl Default for NetSwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl NetSwitch {
    pub const fn new() -> Self {
        NetSwitch {
            ports: [NO_PORT; SWITCH_PORTS],
            port_caps: [PORT_CAP_DEFAULT; SWITCH_PORTS],
            table: [None; MAC_TABLE],
            next_evict: 0,
            uplink_mac: None,
            uplink_gw_mac: None,
            uplink_ip: None,
            uplink_dns: DNS_IP,
            last_snat: None,
            snat_flows: [None; SNAT_FLOWS],
            next_snat: 0,
            nat: [None; NAT_TABLE],
            next_nat: 0,
            stats: SwitchStats {
                unicast: 0,
                flooded: 0,
                to_gateway: 0,
                routed: 0,
                dropped: 0,
                learned: 0,
                uplink_tx: 0,
                uplink_rx: 0,
                proxy_arp: 0,
            },
            scratch: [0; ETH_MAX],
        }
    }

    /// Attaches a domain with `mac` to `port` (replacing any previous attachment). Returns
    /// false for an invalid port or a multicast MAC.
    pub fn attach(&mut self, port: usize, mac: [u8; 6]) -> bool {
        if port >= SWITCH_PORTS || mac[0] & 1 != 0 {
            return false;
        }
        self.detach(port);
        let mut gw = NetGateway::new(port as u8 + 1);
        gw.dns_ip = self.uplink_dns;
        self.ports[port] = Some(SwitchPort { mac, gw });
        true
    }

    /// Set network capability bitmask (`PORT_CAP_NET_WAN`, `PORT_CAP_NET_PEER`) for `port`.
    pub fn set_port_caps(&mut self, port: usize, caps: u64) {
        if port < SWITCH_PORTS {
            self.port_caps[port] = caps;
        }
    }

    /// Return the current network capability bitmask for `port`.
    pub fn port_caps(&self, port: usize) -> u64 {
        self.port_caps.get(port).copied().unwrap_or(0)
    }

    /// Detaches `port` and forgets the MACs learned on it.
    pub fn detach(&mut self, port: usize) {
        if port >= SWITCH_PORTS {
            return;
        }
        self.ports[port] = None;
        for e in self.table.iter_mut() {
            if matches!(e, Some((_, p)) if usize::from(*p) == port) {
                *e = None;
            }
        }
        for e in self.nat.iter_mut() {
            if matches!(e, Some((_, p, _)) if usize::from(*p) == port) {
                *e = None;
            }
        }
        for e in self.snat_flows.iter_mut() {
            if matches!(e, Some(f) if usize::from(f.port) == port) {
                *e = None;
            }
        }
    }

    /// Attaches the host uplink NIC (`mac`, a unicast address) and, when already known, the
    /// MAC of the next hop behind it. Returns false for a multicast `mac`.
    pub fn enable_uplink(&mut self, mac: [u8; 6], gw_mac: Option<[u8; 6]>) -> bool {
        if mac[0] & 1 != 0 {
            return false;
        }
        self.uplink_mac = Some(mac);
        self.uplink_gw_mac = gw_mac;
        true
    }

    /// Detaches the uplink and forgets the NAT table; the switch is local-only again.
    pub fn disable_uplink(&mut self) {
        self.uplink_mac = None;
        self.uplink_gw_mac = None;
        self.uplink_ip = None;
        self.uplink_dns = DNS_IP;
        self.last_snat = None;
        self.snat_flows = [None; SNAT_FLOWS];
        self.next_snat = 0;
        self.nat = [None; NAT_TABLE];
    }

    /// Configures dynamic L3 uplink SNAT/DNAT and upstream DNS propagation (card 29.2).
    pub fn configure_uplink_l3(&mut self, uplink_ip: [u8; 4], dns_ip: [u8; 4]) {
        self.uplink_ip = Some(uplink_ip);
        self.uplink_dns = dns_ip;
        for p in self.ports.iter_mut().flatten() {
            p.gw.dns_ip = dns_ip;
        }
    }

    /// `(port, MAC)` the uplink NAT table maps guest `ip` to.
    pub fn nat_lookup(&self, ip: [u8; 4]) -> Option<(usize, [u8; 6])> {
        self.nat
            .iter()
            .flatten()
            .find(|(i, _, _)| *i == ip)
            .map(|(_, p, m)| (usize::from(*p), *m))
    }

    fn nat_learn(&mut self, ip: [u8; 4], port: usize, mac: [u8; 6]) {
        let e = Some((ip, port as u8, mac));
        let slot = match self
            .nat
            .iter()
            .position(|e| matches!(e, Some((i, _, _)) if *i == ip))
        {
            Some(s) => s,
            None => match self.nat.iter().position(Option::is_none) {
                Some(s) => s,
                None => {
                    let s = self.next_nat;
                    self.next_nat = (s + 1) % NAT_TABLE;
                    s
                }
            },
        };
        self.nat[slot] = e;
    }

    fn is_lease(&self, ip: [u8; 4]) -> bool {
        self.ports.iter().flatten().any(|e| e.gw.lease_ip() == ip)
    }

    fn snat_learn(&mut self, flow: SnatFlow) {
        let slot = match self.snat_flows.iter().position(|e| {
            matches!(
                e,
                Some(f)
                    if f.proto == flow.proto
                        && f.remote_ip == flow.remote_ip
                        && f.remote_port == flow.remote_port
                        && f.local_port == flow.local_port
            )
        }) {
            Some(s) => s,
            None => match self.snat_flows.iter().position(Option::is_none) {
                Some(s) => s,
                None => {
                    let s = self.next_snat;
                    self.next_snat = (s + 1) % SNAT_FLOWS;
                    s
                }
            },
        };
        self.snat_flows[slot] = Some(flow);
    }

    fn snat_lookup(
        &self,
        proto: u8,
        remote_ip: [u8; 4],
        remote_port: u16,
        local_port: u16,
    ) -> Option<SnatFlow> {
        self.snat_flows.iter().flatten().copied().find(|f| {
            f.proto == proto
                && f.remote_ip == remote_ip
                && f.remote_port == remote_port
                && f.local_port == local_port
        })
    }

    /// Uplink handling of a frame from guest `port` (card 21.1). `None` = not for the uplink,
    /// continue with the local switch/gateway rules.
    fn uplink_egress<E>(
        &mut self,
        port: usize,
        mymac: [u8; 6],
        frame: &[u8],
        deliver: &mut dyn FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Option<Result<(), E>> {
        let uplink = self.uplink_mac?;
        if self.port_caps[port] & PORT_CAP_NET_WAN == 0 {
            let ty = u16::from_be_bytes([frame[12], frame[13]]);
            let p = &frame[ETH_HLEN..];
            if ty == ETHERTYPE_IPV4 && frame[0..6] == GW_MAC && p.len() >= IP_HLEN && p[0] >> 4 == 4
            {
                let ihl = usize::from(p[0] & 0x0F) * 4;
                let dst = [p[16], p[17], p[18], p[19]];
                let is_dhcp = p[9] == PROTO_UDP
                    && ihl >= IP_HLEN
                    && p.len() >= ihl + 4
                    && u16::from_be_bytes([p[ihl + 2], p[ihl + 3]]) == DHCP_SERVER_PORT;
                if !is_dhcp
                    && dst != GW_IP
                    && dst != [255; 4]
                    && dst != BROADCAST_IP
                    && !self.is_lease(dst)
                {
                    self.stats.dropped += 1;
                    return Some(Ok(()));
                }
            }
            return None;
        }
        let ty = u16::from_be_bytes([frame[12], frame[13]]);
        let p = &frame[ETH_HLEN..];
        if ty == ETHERTYPE_ARP {
            // Proxy ARP: every off-switch address resolves to GW_MAC (the gateway itself is
            // answered by the port's NetGateway, other domains' leases by flooding).
            if p.len() < 28 || p[..8] != [0, 1, 8, 0, 6, 4, 0, 1] {
                return None;
            }
            let mut spa = [0u8; 4];
            spa.copy_from_slice(&p[14..18]);
            let mut tpa = [0u8; 4];
            tpa.copy_from_slice(&p[24..28]);
            if tpa == GW_IP || spa == [0; 4] || spa == tpa || self.is_lease(tpa) {
                return None;
            }
            let mut sha = [0u8; 6];
            sha.copy_from_slice(&p[8..14]);
            self.scratch[..ETH_MIN].fill(0);
            eth_header(&mut self.scratch, sha, ETHERTYPE_ARP);
            let a = &mut self.scratch[ETH_HLEN..];
            a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
            a[8..14].copy_from_slice(&GW_MAC);
            a[14..18].copy_from_slice(&tpa);
            a[18..24].copy_from_slice(&sha);
            a[24..28].copy_from_slice(&spa);
            self.stats.proxy_arp += 1;
            return Some(deliver(port, &self.scratch[..ETH_MIN]));
        }
        if ty != ETHERTYPE_IPV4 || frame[0..6] != GW_MAC || p.len() < IP_HLEN || p[0] >> 4 != 4 {
            return None;
        }
        let ihl = usize::from(p[0] & 0x0F) * 4;
        if ihl < IP_HLEN || p.len() < ihl {
            return None;
        }
        let dst = [p[16], p[17], p[18], p[19]];
        // DHCP stays with the local gateway; other domains' leases are routed locally.
        if p[9] == PROTO_UDP
            && p.len() >= ihl + 4
            && u16::from_be_bytes([p[ihl + 2], p[ihl + 3]]) == DHCP_SERVER_PORT
        {
            return None;
        }
        if dst == [255; 4] || dst == BROADCAST_IP || self.is_lease(dst) {
            return None;
        }
        let src = [p[12], p[13], p[14], p[15]];
        let owned = self.ports[port]
            .as_ref()
            .is_some_and(|e| e.gw.lease_ip() == src);
        let Some(gw) = self.uplink_gw_mac.filter(|_| owned) else {
            self.stats.dropped += 1;
            return Some(Ok(()));
        };
        self.nat_learn(src, port, mymac);
        let n = frame.len();
        self.scratch[..n].copy_from_slice(frame);
        self.scratch[0..6].copy_from_slice(&gw);
        self.scratch[6..12].copy_from_slice(&uplink);
        let is_dns_dst = dst == DNS_IP
            && (p[9] == PROTO_UDP || p[9] == PROTO_TCP)
            && p.len() >= ihl + 4
            && u16::from_be_bytes([p[ihl + 2], p[ihl + 3]]) == 53;
        let eff_dst = if is_dns_dst && self.uplink_dns != DNS_IP {
            rewrite_ipv4_addr(&mut self.scratch[..n], false, self.uplink_dns);
            self.uplink_dns
        } else {
            dst
        };
        if let Some(up_ip) = self.uplink_ip {
            self.last_snat = Some((src, port, mymac));
            rewrite_ipv4_addr(&mut self.scratch[..n], true, up_ip);
        }
        if (self.uplink_ip.is_some() || eff_dst != dst)
            && let Some((proto, lport, rport)) = l4_flow_ports(p)
        {
            let (remote_port, local_port) = if proto == PROTO_ICMP {
                (lport, 0)
            } else {
                (rport, lport)
            };
            self.snat_learn(SnatFlow {
                proto,
                remote_ip: eff_dst,
                remote_port,
                local_port,
                guest_ip: src,
                guest_dst_ip: dst,
                port: port as u8,
                mac: mymac,
            });
        }
        self.stats.uplink_tx += 1;
        Some(deliver(PORT_UPLINK, &self.scratch[..n]))
    }

    /// A frame received from the uplink NIC: IPv4 for a NAT'd guest IP goes to that guest's
    /// MAC and port; ARP requests for such an IP are answered back out of the uplink.
    fn uplink_ingress<E>(
        &mut self,
        frame: &[u8],
        deliver: &mut dyn FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        let Some(uplink) = self.uplink_mac else {
            self.stats.dropped += 1;
            return Ok(());
        };
        if frame.len() < ETH_HLEN
            || frame.len() > ETH_MAX
            || (frame[0..6] != uplink && frame[0] & 1 == 0)
        {
            self.stats.dropped += 1;
            return Ok(());
        }
        let ty = u16::from_be_bytes([frame[12], frame[13]]);
        let p = &frame[ETH_HLEN..];
        if ty == ETHERTYPE_ARP
            && p.len() >= 28
            && p[..8] == [0, 1, 8, 0, 6, 4, 0, 1]
            && (self.nat_lookup([p[24], p[25], p[26], p[27]]).is_some()
                || self.uplink_ip == Some([p[24], p[25], p[26], p[27]]))
        {
            let mut sha = [0u8; 6];
            sha.copy_from_slice(&p[8..14]);
            let mut spa = [0u8; 4];
            spa.copy_from_slice(&p[14..18]);
            self.scratch[..ETH_MIN].fill(0);
            self.scratch[0..6].copy_from_slice(&sha);
            self.scratch[6..12].copy_from_slice(&uplink);
            self.scratch[12..14].copy_from_slice(&ETHERTYPE_ARP.to_be_bytes());
            let a = &mut self.scratch[ETH_HLEN..];
            a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
            a[8..14].copy_from_slice(&uplink);
            a[14..18].copy_from_slice(&p[24..28]);
            a[18..24].copy_from_slice(&sha);
            a[24..28].copy_from_slice(&spa);
            return deliver(PORT_UPLINK, &self.scratch[..ETH_MIN]);
        }
        if ty == ETHERTYPE_IPV4 && p.len() >= IP_HLEN && p[0] >> 4 == 4 {
            let src_ip = [p[12], p[13], p[14], p[15]];
            let dst = [p[16], p[17], p[18], p[19]];
            if let Some((proto, sp, dp)) = l4_flow_ports(p) {
                let (remote_port, local_port) = if proto == PROTO_ICMP {
                    (sp, 0)
                } else {
                    (sp, dp)
                };
                if let Some(flow) = self.snat_lookup(proto, src_ip, remote_port, local_port) {
                    let port = usize::from(flow.port);
                    if (self.uplink_ip == Some(dst) || flow.guest_ip == dst)
                        && self.ports[port].is_some()
                        && self.port_caps[port] & PORT_CAP_NET_WAN != 0
                    {
                        let n = frame.len();
                        self.scratch[..n].copy_from_slice(frame);
                        self.scratch[0..6].copy_from_slice(&flow.mac);
                        self.scratch[6..12].copy_from_slice(&GW_MAC);
                        if dst != flow.guest_ip {
                            rewrite_ipv4_addr(&mut self.scratch[..n], false, flow.guest_ip);
                        }
                        if flow.guest_dst_ip != flow.remote_ip {
                            rewrite_ipv4_addr(&mut self.scratch[..n], true, flow.guest_dst_ip);
                        }
                        self.stats.uplink_rx += 1;
                        return deliver(port, &self.scratch[..n]);
                    }
                }
            }
            if self.uplink_ip == Some(dst)
                && let Some((guest_ip, port, mac)) = self.last_snat
                && self.ports[port].is_some()
                && self.port_caps[port] & PORT_CAP_NET_WAN != 0
            {
                let n = frame.len();
                self.scratch[..n].copy_from_slice(frame);
                self.scratch[0..6].copy_from_slice(&mac);
                self.scratch[6..12].copy_from_slice(&GW_MAC);
                rewrite_ipv4_addr(&mut self.scratch[..n], false, guest_ip);
                self.stats.uplink_rx += 1;
                return deliver(port, &self.scratch[..n]);
            }
            if let Some((port, mac)) = self.nat_lookup(dst)
                && self.ports[port].is_some()
                && self.port_caps[port] & PORT_CAP_NET_WAN != 0
            {
                let n = frame.len();
                self.scratch[..n].copy_from_slice(frame);
                self.scratch[0..6].copy_from_slice(&mac);
                self.scratch[6..12].copy_from_slice(&GW_MAC);
                self.stats.uplink_rx += 1;
                return deliver(port, &self.scratch[..n]);
            }
        }
        self.stats.dropped += 1;
        Ok(())
    }

    pub const fn stats(&self) -> SwitchStats {
        self.stats
    }

    /// Gateway counters of `port`.
    pub fn gateway_stats(&self, port: usize) -> Option<GwStats> {
        self.ports.get(port)?.as_ref().map(|p| p.gw.stats())
    }

    /// IPv4 address `port` leases.
    pub fn lease_ip(&self, port: usize) -> Option<[u8; 4]> {
        self.ports.get(port)?.as_ref().map(|p| p.gw.lease_ip())
    }

    /// Port the MAC table currently maps `mac` to.
    pub fn lookup(&self, mac: [u8; 6]) -> Option<usize> {
        self.table
            .iter()
            .flatten()
            .find(|(m, _)| *m == mac)
            .map(|(_, p)| usize::from(*p))
    }

    fn learn(&mut self, mac: [u8; 6], port: usize) {
        for e in self.table.iter_mut().flatten() {
            if e.0 == mac {
                if usize::from(e.1) != port {
                    e.1 = port as u8;
                    self.stats.learned += 1;
                }
                return;
            }
        }
        let slot = match self.table.iter().position(Option::is_none) {
            Some(s) => s,
            None => {
                let s = self.next_evict;
                self.next_evict = (s + 1) % MAC_TABLE;
                s
            }
        };
        self.table[slot] = Some((mac, port as u8));
        self.stats.learned += 1;
    }

    /// Port (and MAC) of the attached domain whose lease is the destination of the IPv4
    /// packet `p`, other than `from`.
    fn route_target(&self, from: usize, p: &[u8]) -> Option<(usize, [u8; 6])> {
        if p.len() < IP_HLEN || p[0] >> 4 != 4 {
            return None;
        }
        let dst = [p[16], p[17], p[18], p[19]];
        if dst == GW_IP {
            return None;
        }
        self.ports.iter().enumerate().find_map(|(i, e)| {
            let e = e.as_ref()?;
            (i != from && e.gw.lease_ip() == dst).then_some((i, e.mac))
        })
    }

    /// Lets `port`'s gateway answer `frame`; the reply goes back to `port`. Returns whether
    /// there was one.
    fn try_gateway<E>(
        &mut self,
        port: usize,
        frame: &[u8],
        deliver: &mut dyn FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<bool, E> {
        let Some(Some(p)) = self.ports.get_mut(port) else {
            return Ok(false);
        };
        match p.gw.handle(frame, &mut self.scratch) {
            Some(n) => {
                self.stats.to_gateway += 1;
                deliver(port, &self.scratch[..n])?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn flood<E>(
        &mut self,
        from: usize,
        frame: &[u8],
        deliver: &mut dyn FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        if self.port_caps[from] & PORT_CAP_NET_PEER == 0 {
            self.stats.dropped += 1;
            return Ok(());
        }
        self.stats.flooded += 1;
        for i in 0..SWITCH_PORTS {
            if i != from && self.ports[i].is_some() && self.port_caps[i] & PORT_CAP_NET_PEER != 0 {
                deliver(i, frame)?;
            }
        }
        Ok(())
    }

    /// Switches one frame received from `port`. `deliver(port, frame)` is called once per
    /// frame to hand to a port's receive queue; its first error aborts and is returned.
    pub fn ingress<E>(
        &mut self,
        port: usize,
        frame: &[u8],
        deliver: &mut dyn FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        if port == PORT_UPLINK {
            return self.uplink_ingress(frame, deliver);
        }
        let Some(Some(me)) = self.ports.get(port) else {
            self.stats.dropped += 1;
            return Ok(());
        };
        let mymac = me.mac;
        if frame.len() < ETH_HLEN || frame.len() > ETH_MAX || frame[6..12] != mymac {
            self.stats.dropped += 1;
            return Ok(());
        }
        self.learn(mymac, port);
        if let Some(r) = self.uplink_egress(port, mymac, frame, deliver) {
            return r;
        }
        let mut dst = [0u8; 6];
        dst.copy_from_slice(&frame[0..6]);
        let ty = u16::from_be_bytes([frame[12], frame[13]]);

        if dst == GW_MAC {
            if ty == ETHERTYPE_IPV4
                && let Some((target, mac)) = self.route_target(port, &frame[ETH_HLEN..])
            {
                if self.port_caps[port] & PORT_CAP_NET_PEER == 0
                    || self.port_caps[target] & PORT_CAP_NET_PEER == 0
                {
                    self.stats.dropped += 1;
                    return Ok(());
                }
                let n = frame.len();
                self.scratch[..n].copy_from_slice(frame);
                self.scratch[0..6].copy_from_slice(&mac);
                self.scratch[6..12].copy_from_slice(&GW_MAC);
                self.stats.routed += 1;
                return deliver(target, &self.scratch[..n]);
            }
            if !self.try_gateway(port, frame, deliver)? {
                self.stats.dropped += 1;
            }
            return Ok(());
        }
        if dst[0] & 1 != 0 {
            // Broadcast / multicast: the gateway answers ARP for GW_IP and DHCP; those frames
            // are not flooded. Everything else (e.g. ARP for another domain) is.
            if self.try_gateway(port, frame, deliver)? {
                return Ok(());
            }
            return self.flood(port, frame, deliver);
        }
        match self.lookup(dst) {
            Some(p) if p == port => {
                self.stats.dropped += 1;
                Ok(())
            }
            Some(p) => {
                if self.port_caps[port] & PORT_CAP_NET_PEER == 0
                    || self.port_caps[p] & PORT_CAP_NET_PEER == 0
                {
                    self.stats.dropped += 1;
                    return Ok(());
                }
                self.stats.unicast += 1;
                deliver(p, frame)
            }
            None => self.flood(port, frame, deliver),
        }
    }
}

/// True when `needle` occurs in `hay`.
pub fn find(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Builds an Ethernet + IPv4 + TCP segment to `peer` (from `GW_IP:HTTP_PORT`) in `out`.
fn tcp_out(
    out: &mut [u8],
    peer: Peer,
    flags: u8,
    seq: u32,
    ack: u32,
    mss: bool,
    payload: &[u8],
) -> Option<usize> {
    let hl = if mss { TCP_HLEN + 4 } else { TCP_HLEN };
    let seg = hl + payload.len();
    let total = IP_HLEN + seg;
    let len = (ETH_HLEN + total).max(ETH_MIN);
    if len > out.len() {
        return None;
    }
    out[..len].fill(0);
    eth_header(out, peer.mac, ETHERTYPE_IPV4);
    ip_header(&mut out[ETH_HLEN..], PROTO_TCP, total, GW_IP, peer.ip);
    let t = &mut out[ETH_HLEN + IP_HLEN..ETH_HLEN + total];
    t[0..2].copy_from_slice(&HTTP_PORT.to_be_bytes());
    t[2..4].copy_from_slice(&peer.port.to_be_bytes());
    t[4..8].copy_from_slice(&seq.to_be_bytes());
    t[8..12].copy_from_slice(&ack.to_be_bytes());
    t[12] = ((hl / 4) as u8) << 4;
    t[13] = flags;
    t[14..16].copy_from_slice(&TCP_WINDOW.to_be_bytes());
    if mss {
        t[20..24].copy_from_slice(&[2, 4, (TCP_MSS >> 8) as u8, TCP_MSS as u8]);
    }
    t[hl..].copy_from_slice(payload);
    let mut pseudo = [0u8; 12];
    pseudo[0..4].copy_from_slice(&GW_IP);
    pseudo[4..8].copy_from_slice(&peer.ip);
    pseudo[9] = PROTO_TCP;
    pseudo[10..12].copy_from_slice(&(seg as u16).to_be_bytes());
    let c = checksum(t, checksum_sum(&pseudo, 0));
    t[16..18].copy_from_slice(&c.to_be_bytes());
    Some(len)
}

fn eth_header(out: &mut [u8], dst: [u8; 6], ethertype: u16) {
    out[0..6].copy_from_slice(&dst);
    out[6..12].copy_from_slice(&GW_MAC);
    out[12..14].copy_from_slice(&ethertype.to_be_bytes());
}

/// Writes a 20-byte IPv4 header (DF set, TTL 64, valid checksum) at the start of `p`.
fn ip_header(p: &mut [u8], proto: u8, total: usize, src: [u8; 4], dst: [u8; 4]) {
    p[0] = 0x45;
    p[2..4].copy_from_slice(&(total as u16).to_be_bytes());
    p[6] = 0x40;
    p[8] = 64;
    p[9] = proto;
    p[10] = 0;
    p[11] = 0;
    p[12..16].copy_from_slice(&src);
    p[16..20].copy_from_slice(&dst);
    let c = checksum(&p[..IP_HLEN], 0);
    p[10..12].copy_from_slice(&c.to_be_bytes());
}

fn checksum_sum(data: &[u8], init: u32) -> u32 {
    let mut sum = init;
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(*last) << 8;
    }
    sum
}

/// RFC 1071 Internet checksum of `data` (plus a partial sum `init`). A buffer that already
/// carries its correct checksum sums to 0.
pub fn checksum(data: &[u8], init: u32) -> u16 {
    let mut sum = checksum_sum(data, init);
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x01];
    const CIP: [u8; 4] = [10, 0, 2, 15];

    fn eth(dst: [u8; 6], ty: u16, body: &[u8]) -> ([u8; 700], usize) {
        let mut f = [0u8; 700];
        f[0..6].copy_from_slice(&dst);
        f[6..12].copy_from_slice(&CMAC);
        f[12..14].copy_from_slice(&ty.to_be_bytes());
        f[14..14 + body.len()].copy_from_slice(body);
        (f, 14 + body.len())
    }

    fn arp_req(target: [u8; 4]) -> ([u8; 700], usize) {
        let mut a = [0u8; 28];
        a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
        a[8..14].copy_from_slice(&CMAC);
        a[14..18].copy_from_slice(&CIP);
        a[24..28].copy_from_slice(&target);
        eth([0xFF; 6], ETHERTYPE_ARP, &a)
    }

    fn ipv4(proto: u8, src: [u8; 4], dst: [u8; 4], payload: &[u8]) -> ([u8; 700], usize) {
        let mut b = [0u8; 600];
        let total = IP_HLEN + payload.len();
        ip_header(&mut b, proto, total, src, dst);
        b[IP_HLEN..total].copy_from_slice(payload);
        eth(GW_MAC, ETHERTYPE_IPV4, &b[..total])
    }

    fn echo(id: u16, seq: u16, data: &[u8]) -> ([u8; 64], usize) {
        let mut m = [0u8; 64];
        m[0] = 8;
        m[4..6].copy_from_slice(&id.to_be_bytes());
        m[6..8].copy_from_slice(&seq.to_be_bytes());
        m[8..8 + data.len()].copy_from_slice(data);
        let n = 8 + data.len();
        let c = checksum(&m[..n], 0);
        m[2..4].copy_from_slice(&c.to_be_bytes());
        (m, n)
    }

    fn dhcp_msg(
        mtype: u8,
        requested: Option<[u8; 4]>,
        server: Option<[u8; 4]>,
    ) -> ([u8; 700], usize) {
        let mut d = [0u8; 400];
        d[0] = 1;
        d[1] = 1;
        d[2] = 6;
        d[4..8].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        d[10] = 0x80; // broadcast flag
        d[28..34].copy_from_slice(&CMAC);
        d[236..240].copy_from_slice(&DHCP_MAGIC);
        let mut n = 240;
        d[n..n + 3].copy_from_slice(&[53, 1, mtype]);
        n += 3;
        if let Some(r) = requested {
            d[n..n + 2].copy_from_slice(&[50, 4]);
            d[n + 2..n + 6].copy_from_slice(&r);
            n += 6;
        }
        if let Some(s) = server {
            d[n..n + 2].copy_from_slice(&[54, 4]);
            d[n + 2..n + 6].copy_from_slice(&s);
            n += 6;
        }
        d[n] = 255;
        n += 1;
        let mut u = [0u8; 420];
        u[0..2].copy_from_slice(&68u16.to_be_bytes());
        u[2..4].copy_from_slice(&67u16.to_be_bytes());
        u[4..6].copy_from_slice(&((8 + n) as u16).to_be_bytes());
        u[8..8 + n].copy_from_slice(&d[..n]);
        ipv4(PROTO_UDP, [0; 4], [255; 4], &u[..8 + n])
    }

    fn opt(reply: &[u8], code: u8) -> Option<&[u8]> {
        let mut i = 14 + IP_HLEN + UDP_HLEN + BOOTP_FIXED + 4;
        while i + 1 < reply.len() && reply[i] != 255 {
            let l = usize::from(reply[i + 1]);
            if reply[i] == code {
                return Some(&reply[i + 2..i + 2 + l]);
            }
            i += 2 + l;
        }
        None
    }

    #[test]
    fn arp_reply_for_gateway() {
        let mut gw = NetGateway::new(1);
        let (f, n) = arp_req(GW_IP);
        let mut out = [0u8; 1518];
        let len = gw.handle(&f[..n], &mut out).unwrap();
        assert_eq!(len, 60);
        let r = &out[..len];
        assert_eq!(r[0..6], CMAC);
        assert_eq!(r[6..12], GW_MAC);
        assert_eq!(r[12..14], [8, 6]);
        assert_eq!(r[14..22], [0, 1, 8, 0, 6, 4, 0, 2]);
        assert_eq!(r[22..28], GW_MAC);
        assert_eq!(r[28..32], GW_IP);
        assert_eq!(r[32..38], CMAC);
        assert_eq!(r[38..42], CIP);
        assert_eq!(gw.stats().arp_replies, 1);
    }

    #[test]
    fn arp_for_other_hosts_is_ignored() {
        let mut gw = NetGateway::new(1);
        let (f, n) = arp_req([10, 0, 2, 99]);
        let mut out = [0u8; 1518];
        assert!(gw.handle(&f[..n], &mut out).is_none());
        assert_eq!(gw.stats().ignored, 1);
    }

    #[test]
    fn icmp_echo_reply() {
        let mut gw = NetGateway::new(1);
        let (m, mn) = echo(0x1234, 7, b"hvos-ping-payload-0123456789abcdef");
        let (f, n) = ipv4(PROTO_ICMP, CIP, GW_IP, &m[..mn]);
        let mut out = [0u8; 1518];
        let len = gw.handle(&f[..n], &mut out).unwrap();
        assert_eq!(len, 14 + 20 + mn);
        let r = &out[..len];
        assert_eq!(r[0..6], CMAC);
        assert_eq!(r[6..12], GW_MAC);
        assert_eq!(checksum(&r[14..34], 0), 0, "IPv4 checksum");
        assert_eq!(r[26..30], GW_IP);
        assert_eq!(r[30..34], CIP);
        let icmp = &r[34..];
        assert_eq!(icmp[0], 0);
        assert_eq!(checksum(icmp, 0), 0, "ICMP checksum");
        assert_eq!(icmp[4..8], [0x12, 0x34, 0, 7]);
        assert_eq!(&icmp[8..], b"hvos-ping-payload-0123456789abcdef");
        assert_eq!(gw.stats().icmp_replies, 1);
    }

    #[test]
    fn icmp_odd_length_and_padding() {
        let mut gw = NetGateway::new(1);
        let (m, mn) = echo(1, 1, b"abc");
        let (f, n) = ipv4(PROTO_ICMP, CIP, GW_IP, &m[..mn]);
        let mut out = [0u8; 1518];
        let len = gw.handle(&f[..n], &mut out).unwrap();
        assert_eq!(len, 60);
        assert_eq!(checksum(&out[34..34 + mn], 0), 0);
    }

    #[test]
    fn icmp_bad_input_is_dropped() {
        let mut gw = NetGateway::new(1);
        let mut out = [0u8; 1518];
        // Wrong destination.
        let (m, mn) = echo(1, 1, b"x");
        let (f, n) = ipv4(PROTO_ICMP, CIP, [10, 0, 2, 3], &m[..mn]);
        assert!(gw.handle(&f[..n], &mut out).is_none());
        // Corrupt ICMP checksum.
        let (mut m, mn) = echo(1, 1, b"x");
        m[2] ^= 0xFF;
        let (f, n) = ipv4(PROTO_ICMP, CIP, GW_IP, &m[..mn]);
        assert!(gw.handle(&f[..n], &mut out).is_none());
        // Corrupt IPv4 header checksum.
        let (m, mn) = echo(1, 1, b"x");
        let (mut f, n) = ipv4(PROTO_ICMP, CIP, GW_IP, &m[..mn]);
        f[24] ^= 1;
        assert!(gw.handle(&f[..n], &mut out).is_none());
        // Not an echo request (an echo reply).
        let (mut m, mn) = echo(1, 1, b"x");
        m[0] = 0;
        m[2] = 0;
        m[3] = 0;
        let c = checksum(&m[..mn], 0);
        m[2..4].copy_from_slice(&c.to_be_bytes());
        let (f, n) = ipv4(PROTO_ICMP, CIP, GW_IP, &m[..mn]);
        assert!(gw.handle(&f[..n], &mut out).is_none());
        assert_eq!(gw.stats().icmp_replies, 0);
        assert_eq!(gw.stats().ignored, 4);
    }

    #[test]
    fn dhcp_discover_gets_offer() {
        let mut gw = NetGateway::new(1);
        let (f, n) = dhcp_msg(DHCPDISCOVER, None, None);
        let mut out = [0u8; 1518];
        let len = gw.handle(&f[..n], &mut out).unwrap();
        let r = &out[..len];
        assert_eq!(r[0..6], [0xFF; 6]);
        assert_eq!(r[6..12], GW_MAC);
        assert_eq!(checksum(&r[14..34], 0), 0);
        assert_eq!(r[23], PROTO_UDP);
        assert_eq!(r[34..38], [0, 67, 0, 68]);
        let b = &r[42..];
        assert_eq!(b[0], 2);
        assert_eq!(b[4..8], [0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(b[10], 0x80);
        assert_eq!(b[16..20], [10, 0, 2, 15]);
        assert_eq!(b[20..24], GW_IP);
        assert_eq!(b[28..34], CMAC);
        assert_eq!(b[236..240], DHCP_MAGIC);
        assert_eq!(opt(r, 53), Some(&[DHCPOFFER][..]));
        assert_eq!(opt(r, 54), Some(&GW_IP[..]));
        assert_eq!(opt(r, 1), Some(&[255, 255, 255, 0][..]));
        assert_eq!(opt(r, 3), Some(&[10, 0, 2, 2][..]));
        assert_eq!(opt(r, 6), Some(&[10, 0, 2, 3][..]));
        assert_eq!(opt(r, 51), Some(&LEASE_SECS.to_be_bytes()[..]));
        // UDP checksum verifies over the pseudo header.
        let mut pseudo = [0u8; 12];
        pseudo[0..4].copy_from_slice(&GW_IP);
        pseudo[4..8].copy_from_slice(&[255; 4]);
        pseudo[9] = PROTO_UDP;
        pseudo[10..12].copy_from_slice(&((len - 34) as u16).to_be_bytes());
        let ulen = usize::from(u16::from_be_bytes([r[38], r[39]]));
        assert_eq!(ulen, len - 34 - (len - 34 - ulen));
        assert_eq!(
            checksum(
                &r[34..34 + ulen],
                checksum_sum(&pseudo[..10], 0) + u32::from(ulen as u16)
            ),
            0
        );
        assert_eq!(gw.stats().dhcp_offers, 1);
    }

    #[test]
    fn dhcp_request_gets_ack() {
        let mut gw = NetGateway::new(1);
        let (f, n) = dhcp_msg(DHCPREQUEST, Some([10, 0, 2, 15]), Some(GW_IP));
        let mut out = [0u8; 1518];
        let len = gw.handle(&f[..n], &mut out).unwrap();
        let r = &out[..len];
        assert_eq!(opt(r, 53), Some(&[DHCPACK][..]));
        assert_eq!(r[42 + 16..42 + 20], [10, 0, 2, 15]);
        assert_eq!(opt(r, 6), Some(&[10, 0, 2, 3][..]));
        assert_eq!(gw.stats().dhcp_acks, 1);
    }

    #[test]
    fn dhcp_wrong_address_gets_nak_and_other_server_is_ignored() {
        let mut gw = NetGateway::new(1);
        let mut out = [0u8; 1518];
        let (f, n) = dhcp_msg(DHCPREQUEST, Some([10, 0, 2, 40]), Some(GW_IP));
        let len = gw.handle(&f[..n], &mut out).unwrap();
        assert_eq!(opt(&out[..len], 53), Some(&[DHCPNAK][..]));
        assert_eq!(out[42 + 16..42 + 20], [0; 4]);
        let (f, n) = dhcp_msg(DHCPREQUEST, Some([10, 0, 2, 15]), Some([10, 0, 2, 9]));
        assert!(gw.handle(&f[..n], &mut out).is_none());
        assert_eq!(gw.stats().dhcp_naks, 1);
    }

    #[test]
    fn lease_follows_slot() {
        assert_eq!(NetGateway::new(0).lease_ip(), [10, 0, 2, 14]);
        assert_eq!(NetGateway::new(1).lease_ip(), [10, 0, 2, 15]);
        assert_eq!(NetGateway::new(3).lease_ip(), [10, 0, 2, 17]);
        assert_eq!(NetGateway::new(255).lease_ip(), [10, 0, 2, 14 + MAX_SLOT]);
        let mut gw = NetGateway::new(3);
        let (f, n) = dhcp_msg(DHCPDISCOVER, None, None);
        let mut out = [0u8; 1518];
        let len = gw.handle(&f[..n], &mut out).unwrap();
        assert_eq!(out[42 + 16..42 + 20], [10, 0, 2, 17]);
        assert!(len >= 60);
    }

    #[test]
    fn garbage_never_panics() {
        let mut gw = NetGateway::new(1);
        let mut out = [0u8; 1518];
        let (f, n) = dhcp_msg(DHCPDISCOVER, None, None);
        for cut in 0..n {
            let _ = gw.handle(&f[..cut], &mut out);
        }
        let (f, n) = arp_req(GW_IP);
        for cut in 0..n {
            let _ = gw.handle(&f[..cut], &mut out);
        }
        let mut junk = [0u8; 200];
        for seed in 0..=255u8 {
            for (i, b) in junk.iter_mut().enumerate() {
                *b = seed.wrapping_mul(31).wrapping_add(i as u8);
            }
            junk[12] = 8;
            junk[13] = (seed & 1) * 6;
            let _ = gw.handle(&junk, &mut out);
        }
        assert!(gw.handle(&f[..n], &mut out[..10]).is_none());
    }

    // ---- TCP (card 20.2) ----

    const CPORT: u16 = 40_000;

    /// Client segment CIP:CPORT -> GW_IP:`dport` with a valid TCP checksum.
    fn tcp_seg(dport: u16, flags: u8, seq: u32, ack: u32, data: &[u8]) -> ([u8; 700], usize) {
        let mut t = [0u8; 200];
        let n = TCP_HLEN + data.len();
        t[0..2].copy_from_slice(&CPORT.to_be_bytes());
        t[2..4].copy_from_slice(&dport.to_be_bytes());
        t[4..8].copy_from_slice(&seq.to_be_bytes());
        t[8..12].copy_from_slice(&ack.to_be_bytes());
        t[12] = 5 << 4;
        t[13] = flags;
        t[14..16].copy_from_slice(&64240u16.to_be_bytes());
        t[TCP_HLEN..n].copy_from_slice(data);
        let mut pseudo = [0u8; 12];
        pseudo[0..4].copy_from_slice(&CIP);
        pseudo[4..8].copy_from_slice(&GW_IP);
        pseudo[9] = PROTO_TCP;
        pseudo[10..12].copy_from_slice(&(n as u16).to_be_bytes());
        let c = checksum(&t[..n], checksum_sum(&pseudo, 0));
        t[16..18].copy_from_slice(&c.to_be_bytes());
        ipv4(PROTO_TCP, CIP, GW_IP, &t[..n])
    }

    struct Rep {
        flags: u8,
        seq: u32,
        ack: u32,
        data: [u8; 128],
        dlen: usize,
    }

    /// Parses a gateway TCP reply, checking Ethernet/IP/TCP checksums and addressing.
    fn parse(out: &[u8], len: usize) -> Rep {
        assert!(len >= ETH_MIN);
        assert_eq!(out[0..6], CMAC);
        assert_eq!(out[6..12], GW_MAC);
        let ip = &out[ETH_HLEN..];
        assert_eq!(checksum(&ip[..IP_HLEN], 0), 0);
        assert_eq!(ip[9], PROTO_TCP);
        assert_eq!(ip[12..16], GW_IP);
        assert_eq!(ip[16..20], CIP);
        let total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
        let t = &ip[IP_HLEN..total];
        let mut pseudo = [0u8; 12];
        pseudo[0..4].copy_from_slice(&GW_IP);
        pseudo[4..8].copy_from_slice(&CIP);
        pseudo[9] = PROTO_TCP;
        pseudo[10..12].copy_from_slice(&(t.len() as u16).to_be_bytes());
        assert_eq!(checksum(t, checksum_sum(&pseudo, 0)), 0);
        assert_eq!(u16::from_be_bytes([t[0], t[1]]), HTTP_PORT);
        assert_eq!(u16::from_be_bytes([t[2], t[3]]), CPORT);
        let doff = usize::from(t[12] >> 4) * 4;
        let mut data = [0u8; 128];
        data[..t.len() - doff].copy_from_slice(&t[doff..]);
        Rep {
            flags: t[13],
            seq: u32::from_be_bytes([t[4], t[5], t[6], t[7]]),
            ack: u32::from_be_bytes([t[8], t[9], t[10], t[11]]),
            data,
            dlen: t.len() - doff,
        }
    }

    const REQ: &[u8] = b"GET / HTTP/1.1\r\nHost: 10.0.2.2:8080\r\n\r\n";

    fn send(
        gw: &mut NetGateway,
        dport: u16,
        flags: u8,
        seq: u32,
        ack: u32,
        d: &[u8],
    ) -> Option<Rep> {
        let mut out = [0u8; 1518];
        let (f, n) = tcp_seg(dport, flags, seq, ack, d);
        let len = gw.handle(&f[..n], &mut out)?;
        Some(parse(&out, len))
    }

    fn handshake(gw: &mut NetGateway, isn: u32) -> u32 {
        let r = send(gw, HTTP_PORT, TCP_SYN, isn, 0, &[]).unwrap();
        assert_eq!(r.flags, TCP_SYN | TCP_ACK);
        assert_eq!(r.ack, isn + 1);
        assert!(send(gw, HTTP_PORT, TCP_ACK, isn + 1, r.seq + 1, &[]).is_none());
        r.seq
    }

    #[test]
    fn tcp_full_http_exchange() {
        let mut gw = NetGateway::new(1);
        let iss = handshake(&mut gw, 1000);
        let r = send(&mut gw, HTTP_PORT, TCP_PSH | TCP_ACK, 1001, iss + 1, REQ).unwrap();
        assert_eq!(r.flags, TCP_PSH | TCP_ACK | TCP_FIN);
        assert_eq!(r.seq, iss + 1);
        assert_eq!(r.ack, 1001 + REQ.len() as u32);
        assert_eq!(&r.data[..r.dlen], HTTP_RESPONSE);
        assert_eq!(HTTP_RESPONSE.len(), 55);
        // Client ACKs data + FIN, then sends its own FIN.
        let fin_ack = iss + 2 + HTTP_RESPONSE.len() as u32;
        let seq = 1001 + REQ.len() as u32;
        assert!(send(&mut gw, HTTP_PORT, TCP_ACK, seq, fin_ack, &[]).is_none());
        let r = send(&mut gw, HTTP_PORT, TCP_FIN | TCP_ACK, seq, fin_ack, &[]).unwrap();
        assert_eq!(r.flags, TCP_ACK);
        assert_eq!((r.seq, r.ack), (fin_ack, seq + 1));
        let s = gw.stats();
        assert_eq!(
            (s.tcp_syn_acks, s.http_responses, s.tcp_closed, s.tcp_resets),
            (1, 1, 1, 0)
        );
        // The connection is gone: a stray segment gets a RST.
        let r = send(&mut gw, HTTP_PORT, TCP_ACK, seq + 1, fin_ack, &[]).unwrap();
        assert_eq!(r.flags, TCP_RST);
    }

    #[test]
    fn tcp_client_fin_in_one_segment_with_ack_of_fin() {
        // Client FIN and the ACK of our FIN arrive together (what Linux does).
        let mut gw = NetGateway::new(1);
        let iss = handshake(&mut gw, 7);
        send(&mut gw, HTTP_PORT, TCP_ACK, 8, iss + 1, REQ).unwrap();
        let fin_ack = iss + 2 + HTTP_RESPONSE.len() as u32;
        let seq = 8 + REQ.len() as u32;
        let r = send(&mut gw, HTTP_PORT, TCP_FIN | TCP_ACK, seq, fin_ack, &[]).unwrap();
        assert_eq!((r.flags, r.ack), (TCP_ACK, seq + 1));
        assert_eq!(gw.stats().tcp_closed, 1);
    }

    #[test]
    fn tcp_retransmissions_are_idempotent() {
        let mut gw = NetGateway::new(1);
        let r1 = send(&mut gw, HTTP_PORT, TCP_SYN, 50, 0, &[]).unwrap();
        let r2 = send(&mut gw, HTTP_PORT, TCP_SYN, 50, 0, &[]).unwrap();
        assert_eq!((r1.seq, r1.ack), (r2.seq, r2.ack));
        assert_eq!(gw.stats().tcp_syn_acks, 1);
        send(&mut gw, HTTP_PORT, TCP_ACK, 51, r1.seq + 1, &[]);
        let a = send(&mut gw, HTTP_PORT, TCP_ACK, 51, r1.seq + 1, REQ).unwrap();
        let b = send(&mut gw, HTTP_PORT, TCP_ACK, 51, r1.seq + 1, REQ).unwrap();
        assert_eq!(a.data[..a.dlen], b.data[..b.dlen]);
        assert_eq!((a.seq, a.ack), (b.seq, b.ack));
        assert_eq!(gw.stats().http_responses, 1);
    }

    #[test]
    fn tcp_request_with_fin_and_split_request() {
        let mut gw = NetGateway::new(1);
        let iss = handshake(&mut gw, 100);
        let r = send(&mut gw, HTTP_PORT, TCP_ACK | TCP_FIN, 101, iss + 1, REQ).unwrap();
        assert_eq!(r.flags & TCP_FIN, TCP_FIN);
        assert_eq!(r.ack, 101 + REQ.len() as u32 + 1);
        let fin_ack = iss + 2 + HTTP_RESPONSE.len() as u32;
        assert!(send(&mut gw, HTTP_PORT, TCP_ACK, r.ack, fin_ack, &[]).is_none());
        assert_eq!(gw.stats().tcp_closed, 1);

        let mut gw = NetGateway::new(1);
        let iss = handshake(&mut gw, 100);
        let r = send(&mut gw, HTTP_PORT, TCP_ACK, 101, iss + 1, &REQ[..10]).unwrap();
        assert_eq!((r.flags, r.ack, r.dlen), (TCP_ACK, 111, 0));
        let r = send(&mut gw, HTTP_PORT, TCP_ACK, 111, iss + 1, &REQ[10..]);
        // The tail alone is not a `GET / ` request, so it is refused.
        assert_eq!(r.unwrap().flags & TCP_RST, TCP_RST);
    }

    #[test]
    fn tcp_rejects_bad_traffic() {
        let mut gw = NetGateway::new(1);
        // Closed port: RST|ACK to a SYN.
        let r = send(&mut gw, 81, TCP_SYN, 5, 0, &[]);
        assert!(r.is_none()); // other ports are not ours
        // Unknown connection gets a RST.
        let r = send(&mut gw, HTTP_PORT, TCP_ACK, 5, 9, &[]).unwrap();
        assert_eq!((r.flags, r.seq), (TCP_RST, 9));
        let r = send(&mut gw, HTTP_PORT, TCP_PSH, 5, 0, b"x").unwrap();
        assert_eq!((r.flags, r.ack), (TCP_RST | TCP_ACK, 6));
        // Bad checksum is dropped.
        let mut out = [0u8; 1518];
        let (mut f, n) = tcp_seg(HTTP_PORT, TCP_SYN, 1, 0, &[]);
        f[ETH_HLEN + IP_HLEN + 16] ^= 0xFF;
        assert!(gw.handle(&f[..n], &mut out).is_none());
        // A client that is not the lessee is ignored.
        let mut gw2 = NetGateway::new(2);
        assert!(send(&mut gw2, HTTP_PORT, TCP_SYN, 1, 0, &[]).is_none());
        // RST from the client closes the connection.
        let iss = handshake(&mut gw, 1);
        assert!(send(&mut gw, HTTP_PORT, TCP_RST, 2, iss + 1, &[]).is_none());
        let r = send(&mut gw, HTTP_PORT, TCP_ACK, 2, iss + 1, &[]).unwrap();
        assert_eq!(r.flags, TCP_RST);
        // Non-GET request is refused with RST.
        let iss = handshake(&mut gw, 1);
        let r = send(
            &mut gw,
            HTTP_PORT,
            TCP_ACK,
            2,
            iss + 1,
            b"POST / HTTP/1.0\r\n\r\n",
        )
        .unwrap();
        assert_eq!(r.flags & TCP_RST, TCP_RST);
    }

    #[test]
    fn tcp_new_connection_after_close_uses_new_iss() {
        let mut gw = NetGateway::new(1);
        let a = send(&mut gw, HTTP_PORT, TCP_SYN, 1, 0, &[]).unwrap();
        let b = send(&mut gw, HTTP_PORT, TCP_RST, 2, 0, &[]);
        assert!(b.is_none());
        let b = send(&mut gw, HTTP_PORT, TCP_SYN, 1, 0, &[]).unwrap();
        assert_ne!(a.seq, b.seq);
    }
}

#[cfg(test)]
mod switch_tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    const MA: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x05];
    const MB: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x06];
    const MC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x07];
    const IPA: [u8; 4] = [10, 0, 2, 15];
    const IPB: [u8; 4] = [10, 0, 2, 16];

    type Sent = Vec<(usize, Vec<u8>)>;

    fn frame(dst: [u8; 6], src: [u8; 6], ty: u16, body: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&dst);
        f.extend_from_slice(&src);
        f.extend_from_slice(&ty.to_be_bytes());
        f.extend_from_slice(body);
        while f.len() < ETH_MIN {
            f.push(0);
        }
        f
    }

    fn ip_frame(
        dst_mac: [u8; 6],
        src_mac: [u8; 6],
        proto: u8,
        src: [u8; 4],
        dst: [u8; 4],
        payload: &[u8],
    ) -> Vec<u8> {
        let mut b = vec![0u8; IP_HLEN + payload.len()];
        let total = b.len();
        ip_header(&mut b, proto, total, src, dst);
        b[IP_HLEN..].copy_from_slice(payload);
        frame(dst_mac, src_mac, ETHERTYPE_IPV4, &b)
    }

    fn arp_req(src_mac: [u8; 6], src: [u8; 4], target: [u8; 4]) -> Vec<u8> {
        let mut a = [0u8; 28];
        a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
        a[8..14].copy_from_slice(&src_mac);
        a[14..18].copy_from_slice(&src);
        a[24..28].copy_from_slice(&target);
        frame([0xFF; 6], src_mac, ETHERTYPE_ARP, &a)
    }

    fn run(sw: &mut NetSwitch, port: usize, f: &[u8]) -> Sent {
        let mut sent = Sent::new();
        sw.ingress::<()>(port, f, &mut |p, fr| {
            sent.push((p, fr.to_vec()));
            Ok(())
        })
        .unwrap();
        sent
    }

    fn three() -> NetSwitch {
        let mut sw = NetSwitch::new();
        assert!(sw.attach(0, MA));
        assert!(sw.attach(1, MB));
        assert!(sw.attach(2, MC));
        sw
    }

    fn ports(sent: &Sent) -> Vec<usize> {
        sent.iter().map(|(p, _)| *p).collect()
    }

    #[test]
    fn gateway_mac_never_equals_a_domain_mac() {
        for id in 0..=255u8 {
            assert_ne!(GW_MAC, [0x52, 0x54, 0x00, 0x12, 0x34, id]);
        }
    }

    #[test]
    fn leases_follow_the_port() {
        let sw = three();
        assert_eq!(sw.lease_ip(0), Some(IPA));
        assert_eq!(sw.lease_ip(1), Some(IPB));
        assert_eq!(sw.lease_ip(3), None);
        assert!(!NetSwitch::new().attach(SWITCH_PORTS, MA));
        assert!(!NetSwitch::new().attach(0, [0x01, 0, 0, 0, 0, 1]));
    }

    #[test]
    fn unicast_is_learned_and_not_flooded() {
        let mut sw = three();
        // Nothing learned yet: unknown unicast is flooded to every other port.
        let to_b = frame(MB, MA, 0x88B5, b"hello");
        let s = run(&mut sw, 0, &to_b);
        assert_eq!(ports(&s), [1, 2]);
        assert_eq!(s[0].1, to_b);
        assert_eq!(sw.lookup(MA), Some(0));
        assert_eq!(sw.lookup(MB), None);
        // B answers A: A is known, so only port 0 sees it; B is learned now.
        let to_a = frame(MA, MB, 0x88B5, b"reply");
        let s = run(&mut sw, 1, &to_a);
        assert_eq!(ports(&s), [0]);
        assert_eq!(s[0].1, to_a);
        assert_eq!(sw.lookup(MB), Some(1));
        // A to B again: exactly port 1, byte for byte.
        let s = run(&mut sw, 0, &to_b);
        assert_eq!(ports(&s), [1]);
        assert_eq!(s[0].1, to_b);
        let st = sw.stats();
        assert_eq!((st.unicast, st.flooded, st.learned), (2, 1, 2));
    }

    #[test]
    fn broadcast_floods_everyone_but_the_source() {
        let mut sw = three();
        let f = frame([0xFF; 6], MA, 0x88B5, b"all");
        let s = run(&mut sw, 0, &f);
        assert_eq!(ports(&s), [1, 2]);
        let s = run(&mut sw, 2, &frame([0xFF; 6], MC, 0x88B5, b"x"));
        assert_eq!(ports(&s), [0, 1]);
        // Multicast too.
        let s = run(
            &mut sw,
            1,
            &frame([0x01, 0, 0x5E, 0, 0, 1], MB, 0x88B5, b"m"),
        );
        assert_eq!(ports(&s), [0, 2]);
        assert_eq!(sw.stats().flooded, 3);
        // A detached port gets nothing.
        sw.detach(2);
        let s = run(&mut sw, 0, &f);
        assert_eq!(ports(&s), [1]);
        assert_eq!(sw.lookup(MC), None);
    }

    #[test]
    fn arp_between_domains_is_flooded_not_answered() {
        let mut sw = three();
        let req = arp_req(MA, IPA, IPB);
        let s = run(&mut sw, 0, &req);
        assert_eq!(ports(&s), [1, 2]);
        assert_eq!(s[0].1, req);
        assert_eq!(sw.stats().to_gateway, 0);
        // domB's unicast ARP reply reaches only domA.
        let mut a = [0u8; 28];
        a[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
        a[8..14].copy_from_slice(&MB);
        a[14..18].copy_from_slice(&IPB);
        a[18..24].copy_from_slice(&MA);
        a[24..28].copy_from_slice(&IPA);
        let s = run(&mut sw, 1, &frame(MA, MB, ETHERTYPE_ARP, &a));
        assert_eq!(ports(&s), [0]);
    }

    #[test]
    fn gateway_ip_is_answered_on_the_ingress_port_only() {
        let mut sw = three();
        // ARP for 10.0.2.2: the gateway answers domB, nobody else sees the request.
        let s = run(&mut sw, 1, &arp_req(MB, IPB, GW_IP));
        assert_eq!(ports(&s), [1]);
        assert_eq!(s[0].1[0..6], MB);
        assert_eq!(s[0].1[6..12], GW_MAC);
        assert_eq!(s[0].1[20..22], [0, 2]);
        // ICMP echo to the gateway MAC / IP.
        let mut m = [0u8; 16];
        m[0] = 8;
        let c = checksum(&m, 0);
        m[2..4].copy_from_slice(&c.to_be_bytes());
        let echo = ip_frame(GW_MAC, MA, PROTO_ICMP, IPA, GW_IP, &m);
        let s = run(&mut sw, 0, &echo);
        assert_eq!(ports(&s), [0]);
        assert_eq!(s[0].1[ETH_HLEN + IP_HLEN], 0, "echo reply");
        assert_eq!(s[0].1[ETH_HLEN + 12..ETH_HLEN + 16], GW_IP);
        let (ga, gb) = (sw.gateway_stats(0).unwrap(), sw.gateway_stats(1).unwrap());
        assert_eq!((ga.icmp_replies, ga.arp_replies), (1, 0));
        assert_eq!((gb.icmp_replies, gb.arp_replies), (0, 1));
        assert_eq!(sw.stats().to_gateway, 2);
        assert_eq!(sw.stats().flooded, 0);
    }

    fn dhcp_discover(mac: [u8; 6]) -> Vec<u8> {
        let mut d = vec![0u8; 240 + 4];
        d[0] = 1;
        d[1] = 1;
        d[2] = 6;
        d[10] = 0x80;
        d[28..34].copy_from_slice(&mac);
        d[236..240].copy_from_slice(&DHCP_MAGIC);
        d[240..243].copy_from_slice(&[53, 1, DHCPDISCOVER]);
        d[243] = 255;
        let mut u = vec![0u8; UDP_HLEN];
        u[0..2].copy_from_slice(&68u16.to_be_bytes());
        u[2..4].copy_from_slice(&67u16.to_be_bytes());
        u[4..6].copy_from_slice(&((UDP_HLEN + d.len()) as u16).to_be_bytes());
        u.extend_from_slice(&d);
        ip_frame([0xFF; 6], mac, PROTO_UDP, [0; 4], [255; 4], &u)
    }

    #[test]
    fn dhcp_gives_each_port_its_own_lease() {
        let mut sw = three();
        for (port, mac, ip) in [(0, MA, IPA), (1, MB, IPB)] {
            let s = run(&mut sw, port, &dhcp_discover(mac));
            // Offered only to the asking port, and not flooded to the other domains.
            assert_eq!(ports(&s), [port]);
            let r = &s[0].1;
            assert_eq!(r[ETH_HLEN + IP_HLEN + UDP_HLEN + 16..][..4], ip);
        }
        assert_eq!(sw.stats().flooded, 0);
        assert_eq!(sw.gateway_stats(0).unwrap().dhcp_offers, 1);
        assert_eq!(sw.gateway_stats(1).unwrap().dhcp_offers, 1);
    }

    #[test]
    fn ip_for_another_lease_via_the_gateway_is_routed() {
        let mut sw = three();
        let f = ip_frame(GW_MAC, MA, PROTO_UDP, IPA, IPB, &[0u8; 12]);
        let s = run(&mut sw, 0, &f);
        assert_eq!(ports(&s), [1]);
        let r = &s[0].1;
        assert_eq!(r[0..6], MB);
        assert_eq!(r[6..12], GW_MAC);
        assert_eq!(r[12..], f[12..]);
        assert_eq!(sw.stats().routed, 1);
        // Unknown destination behind the gateway MAC is dropped, not flooded.
        let f = ip_frame(GW_MAC, MA, PROTO_UDP, IPA, [10, 0, 2, 99], &[0u8; 12]);
        assert!(run(&mut sw, 0, &f).is_empty());
        assert_eq!(sw.stats().dropped, 1);
    }

    #[test]
    fn tcp_segments_pass_between_domains_unchanged() {
        let mut sw = three();
        let _ = run(&mut sw, 0, &arp_req(MA, IPA, IPB));
        let _ = run(&mut sw, 1, &frame(MA, MB, ETHERTYPE_ARP, &[0u8; 28]));
        let mut t = [0u8; TCP_HLEN + 14];
        t[0..2].copy_from_slice(&40000u16.to_be_bytes());
        t[2..4].copy_from_slice(&9000u16.to_be_bytes());
        t[12] = 5 << 4;
        t[13] = TCP_PSH | TCP_ACK;
        t[TCP_HLEN..].copy_from_slice(b"INTERVM_PONG\r\n");
        let f = ip_frame(MB, MA, PROTO_TCP, IPA, IPB, &t);
        let s = run(&mut sw, 0, &f);
        assert_eq!(ports(&s), [1]);
        assert_eq!(s[0].1, f);
        assert!(find(&s[0].1, b"INTERVM_PONG"));
        // The gateway never saw it.
        assert_eq!(sw.gateway_stats(0).unwrap().tcp_syn_acks, 0);
        assert_eq!(sw.stats().to_gateway, 0);
    }

    #[test]
    fn spoofed_short_and_unattached_frames_are_dropped() {
        let mut sw = three();
        assert!(run(&mut sw, 0, &frame(MC, MB, 0x88B5, b"spoof")).is_empty());
        assert!(run(&mut sw, 0, &[0u8; 10]).is_empty());
        assert!(run(&mut sw, 3, &frame(MA, MB, 0x88B5, b"")).is_empty());
        assert!(run(&mut sw, 9, &frame(MA, MB, 0x88B5, b"")).is_empty());
        assert!(run(&mut sw, 0, &[0u8; ETH_MAX + 1]).is_empty());
        // A frame to a MAC learned on the same port is filtered.
        let _ = run(&mut sw, 0, &frame(MB, MA, 0x88B5, b"x"));
        assert_eq!(sw.lookup(MA), Some(0));
        sw.attach(0, MC);
        assert!(run(&mut sw, 0, &frame(MC, MC, 0x88B5, b"self")).is_empty());
        assert_eq!(sw.stats().dropped, 6);
    }

    #[test]
    fn delivery_error_is_returned() {
        let mut sw = three();
        let f = frame([0xFF; 6], MA, 0x88B5, b"x");
        let r = sw.ingress(0, &f, &mut |p, _| if p == 1 { Err(p) } else { Ok(()) });
        assert_eq!(r, Err(1));
    }

    #[test]
    fn mac_table_evicts_when_full() {
        let mut sw = NetSwitch::new();
        for i in 0..MAC_TABLE as u8 + 2 {
            sw.learn([0x52, 0x54, 0, 0, 1, i], usize::from(i) % SWITCH_PORTS);
        }
        assert_eq!(sw.table.iter().flatten().count(), MAC_TABLE);
        assert_eq!(
            sw.lookup([0x52, 0x54, 0, 0, 1, MAC_TABLE as u8 + 1]),
            Some(1)
        );
        // A MAC that moves ports follows its newest port.
        sw.learn([0x52, 0x54, 0, 0, 1, 9], 3);
        assert_eq!(sw.lookup([0x52, 0x54, 0, 0, 1, 9]), Some(3));
    }

    const UP: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x36, 0x01];
    const SLIRP: [u8; 6] = [0x52, 0x55, 0x0A, 0x00, 0x02, 0x02];

    fn with_uplink() -> NetSwitch {
        let mut sw = three();
        assert!(sw.enable_uplink(UP, Some(SLIRP)));
        sw
    }

    fn echo_req() -> [u8; 16] {
        let mut m = [0u8; 16];
        m[0] = 8;
        let c = checksum(&m, 0);
        m[2..4].copy_from_slice(&c.to_be_bytes());
        m
    }

    #[test]
    fn local_gateway_still_answers_without_uplink() {
        let mut sw = three();
        let echo = ip_frame(GW_MAC, MA, PROTO_ICMP, IPA, GW_IP, &echo_req());
        let s = run(&mut sw, 0, &echo);
        assert_eq!(ports(&s), [0]);
        assert_eq!(s[0].1[ETH_HLEN + IP_HLEN], 0, "echo reply");
        // Off-link traffic has nowhere to go and is dropped.
        let f = ip_frame(GW_MAC, MA, PROTO_ICMP, IPA, [8, 8, 8, 8], &echo_req());
        assert!(run(&mut sw, 0, &f).is_empty());
        assert_eq!(sw.stats().uplink_tx, 0);
        // Proxy ARP is an uplink feature only: the request is flooded as before.
        let s = run(&mut sw, 0, &arp_req(MA, IPA, DNS_IP));
        assert_eq!(ports(&s), [1, 2]);
        assert_eq!(sw.stats().proxy_arp, 0);
    }

    #[test]
    fn uplink_ping_is_mac_natted_both_ways() {
        let mut sw = with_uplink();
        let echo = ip_frame(GW_MAC, MA, PROTO_ICMP, IPA, GW_IP, &echo_req());
        let s = run(&mut sw, 0, &echo);
        assert_eq!(ports(&s), [PORT_UPLINK]);
        let o = &s[0].1;
        assert_eq!(o[0..6], SLIRP);
        assert_eq!(o[6..12], UP);
        assert_eq!(o[12..], echo[12..]);
        assert_eq!(sw.nat_lookup(IPA), Some((0, MA)));
        // Not answered locally while the uplink is enabled.
        assert_eq!(sw.gateway_stats(0).unwrap().icmp_replies, 0);
        // The reply comes back addressed to the uplink MAC and reaches domA only.
        let reply = ip_frame(UP, SLIRP, PROTO_ICMP, GW_IP, IPA, &[0u8; 16]);
        let s = run(&mut sw, PORT_UPLINK, &reply);
        assert_eq!(ports(&s), [0]);
        assert_eq!(s[0].1[0..6], MA);
        assert_eq!(s[0].1[6..12], GW_MAC);
        assert_eq!(s[0].1[12..], reply[12..]);
        assert_eq!((sw.stats().uplink_tx, sw.stats().uplink_rx), (1, 1));
    }

    #[test]
    fn uplink_replies_follow_the_owning_guest() {
        let mut sw = with_uplink();
        for (port, mac, ip) in [(0, MA, IPA), (1, MB, IPB)] {
            let f = ip_frame(GW_MAC, mac, PROTO_UDP, ip, [8, 8, 8, 8], &[0u8; 12]);
            let s = run(&mut sw, port, &f);
            assert_eq!(s[0].1[6..12], UP);
        }
        let to_b = ip_frame(UP, SLIRP, PROTO_UDP, [8, 8, 8, 8], IPB, &[0u8; 12]);
        let s = run(&mut sw, PORT_UPLINK, &to_b);
        assert_eq!((ports(&s), s[0].1[0..6].to_vec()), (vec![1], MB.to_vec()));
        // Unknown guest IP, wrong MAC and detached owners are dropped.
        let unk = ip_frame(UP, SLIRP, PROTO_UDP, GW_IP, [10, 0, 2, 77], &[0u8; 12]);
        assert!(run(&mut sw, PORT_UPLINK, &unk).is_empty());
        let wrong = ip_frame(MC, SLIRP, PROTO_UDP, GW_IP, IPA, &[0u8; 12]);
        assert!(run(&mut sw, PORT_UPLINK, &wrong).is_empty());
        sw.detach(1);
        assert_eq!(sw.nat_lookup(IPB), None);
        assert!(run(&mut sw, PORT_UPLINK, &to_b).is_empty());
    }

    #[test]
    fn uplink_proxy_arp_resolves_off_switch_hosts_to_gw_mac() {
        let mut sw = with_uplink();
        for target in [DNS_IP, [10, 0, 2, 99]] {
            let s = run(&mut sw, 0, &arp_req(MA, IPA, target));
            assert_eq!(ports(&s), [0]);
            let r = &s[0].1;
            assert_eq!(r[0..6], MA);
            assert_eq!(r[6..12], GW_MAC);
            assert_eq!(r[20..22], [0, 2]);
            assert_eq!(r[22..28], GW_MAC);
            assert_eq!(r[28..32], target);
        }
        assert_eq!(sw.stats().proxy_arp, 2);
        // The gateway itself is still answered by the port's NetGateway, and another
        // domain's lease is still flooded, never proxied.
        let s = run(&mut sw, 0, &arp_req(MA, IPA, GW_IP));
        assert_eq!(
            (ports(&s), s[0].1[22..28].to_vec()),
            (vec![0], GW_MAC.to_vec())
        );
        let s = run(&mut sw, 0, &arp_req(MA, IPA, IPB));
        assert_eq!(ports(&s), [1, 2]);
        assert_eq!(sw.stats().proxy_arp, 2);
    }

    #[test]
    fn uplink_arp_for_a_guest_is_answered_with_the_uplink_mac() {
        let mut sw = with_uplink();
        let _ = run(
            &mut sw,
            0,
            &ip_frame(GW_MAC, MA, PROTO_UDP, IPA, GW_IP, &[0u8; 12]),
        );
        let mut req = arp_req(SLIRP, GW_IP, IPA);
        req[0..6].fill(0xFF);
        let s = run(&mut sw, PORT_UPLINK, &req);
        assert_eq!(ports(&s), [PORT_UPLINK]);
        let r = &s[0].1;
        assert_eq!(
            (r[0..6].to_vec(), r[6..12].to_vec()),
            (SLIRP.to_vec(), UP.to_vec())
        );
        assert_eq!(r[20..22], [0, 2]);
        assert_eq!(r[22..28], UP);
        assert_eq!(r[28..32], IPA);
        // Requests for unknown IPs are ignored.
        assert!(run(&mut sw, PORT_UPLINK, &arp_req(SLIRP, GW_IP, [10, 0, 2, 77])).is_empty());
    }

    #[test]
    fn uplink_keeps_dhcp_local_and_blocks_spoofed_sources() {
        let mut sw = with_uplink();
        let s = run(&mut sw, 0, &dhcp_discover(MA));
        assert_eq!(ports(&s), [0]);
        assert_eq!(sw.gateway_stats(0).unwrap().dhcp_offers, 1);
        // Source IP that is not the port's lease: dropped, nothing learned.
        let f = ip_frame(GW_MAC, MA, PROTO_UDP, IPB, [8, 8, 8, 8], &[0u8; 12]);
        assert!(run(&mut sw, 0, &f).is_empty());
        assert_eq!(sw.nat_lookup(IPB), None);
        // Domain-to-domain routing through GW_MAC is unchanged.
        let f = ip_frame(GW_MAC, MA, PROTO_UDP, IPA, IPB, &[0u8; 12]);
        assert_eq!(ports(&run(&mut sw, 0, &f)), [1]);
        assert_eq!(sw.stats().uplink_tx, 0);
    }

    #[test]
    fn uplink_forwards_udp_dns_query_and_reply() {
        let mut sw = with_uplink();
        // The guest (IPA) sends a DNS query, UDP 41000 -> DNS_IP port 53, to the gateway
        // MAC: it must leave out of the uplink with the MAC-NAT rewrite, payload untouched.
        let mut q = [0u8; 8 + 9];
        q[0..2].copy_from_slice(&41000u16.to_be_bytes());
        q[2..4].copy_from_slice(&53u16.to_be_bytes());
        q[4..6].copy_from_slice(&16u16.to_be_bytes());
        let query = ip_frame(GW_MAC, MA, PROTO_UDP, IPA, DNS_IP, &q);
        let s = run(&mut sw, 0, &query);
        assert_eq!(ports(&s), [PORT_UPLINK]);
        let o = &s[0].1;
        assert_eq!(o[0..6], SLIRP, "dst MAC rewritten to the SLIRP gateway");
        assert_eq!(o[6..12], UP, "src MAC rewritten to the uplink NIC");
        assert_eq!(&o[12..], &query[12..], "UDP DNS payload untouched");
        assert_eq!(sw.nat_lookup(IPA), Some((0, MA)));
        assert_eq!(sw.stats().uplink_tx, 1);
        // The SLIRP reply (DNS_IP port 53 -> guest port 41000) arrives addressed to the
        // uplink MAC and is translated back to domA only, presented from the gateway MAC.
        let mut r = [0u8; 8 + 9];
        r[0..2].copy_from_slice(&53u16.to_be_bytes());
        r[2..4].copy_from_slice(&41000u16.to_be_bytes());
        r[4..6].copy_from_slice(&17u16.to_be_bytes());
        let reply = ip_frame(UP, SLIRP, PROTO_UDP, DNS_IP, IPA, &r);
        let s = run(&mut sw, PORT_UPLINK, &reply);
        assert_eq!(ports(&s), [0]);
        assert_eq!(s[0].1[0..6], MA, "dst MAC restored to the guest");
        assert_eq!(s[0].1[6..12], GW_MAC, "src MAC presented as the gateway");
        assert_eq!(&s[0].1[12..], &reply[12..], "UDP DNS reply untouched");
        assert_eq!((sw.stats().uplink_tx, sw.stats().uplink_rx), (1, 1));
        // The local gateway never answered or saw the DNS traffic.
        assert_eq!(sw.stats().to_gateway, 0);
        assert_eq!(sw.gateway_stats(0).unwrap().dhcp_offers, 0);
    }

    #[test]
    fn uplink_without_gateway_mac_drops_and_disable_restores_local_mode() {
        let mut sw = three();
        assert!(sw.enable_uplink(UP, None));
        let f = ip_frame(GW_MAC, MA, PROTO_ICMP, IPA, GW_IP, &echo_req());
        assert!(run(&mut sw, 0, &f).is_empty());
        sw.uplink_gw_mac = Some(SLIRP);
        assert_eq!(ports(&run(&mut sw, 0, &f)), [PORT_UPLINK]);
        assert!(!sw.enable_uplink([0x01, 0, 0, 0, 0, 0], None));
        sw.disable_uplink();
        assert_eq!(sw.nat_lookup(IPA), None);
        assert_eq!(ports(&run(&mut sw, 0, &f)), [0]);
        let echo_back = ip_frame(UP, SLIRP, PROTO_ICMP, GW_IP, IPA, &[0u8; 16]);
        assert!(run(&mut sw, PORT_UPLINK, &echo_back).is_empty());
    }

    #[test]
    fn uplink_forwards_wan_tcp_tls_preserving_ip_and_tcp_headers() {
        let mut sw = three();
        assert!(sw.enable_uplink(UP, Some(SLIRP)));
        let wan_ip = [151, 101, 2, 132];
        // Guest (10.0.2.15) sends TCP SYN (20-byte header + TLS-like payload) to WAN IP:443.
        let mut tcp_syn = [0u8; 32];
        tcp_syn[0..2].copy_from_slice(&54321u16.to_be_bytes());
        tcp_syn[2..4].copy_from_slice(&443u16.to_be_bytes());
        tcp_syn[12] = 0x50;
        tcp_syn[13] = 0x02; // SYN
        tcp_syn[16..18].copy_from_slice(&0xABCDu16.to_be_bytes()); // TCP checksum
        let syn = ip_frame(GW_MAC, MA, PROTO_TCP, IPA, wan_ip, &tcp_syn);
        let out = run(&mut sw, 0, &syn);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, PORT_UPLINK);
        assert_eq!(out[0].1[0..6], SLIRP);
        assert_eq!(out[0].1[6..12], UP);
        assert_eq!(&out[0].1[12..], &syn[12..], "IPv4 + TCP bytes preserved");

        // Multi-segment TLS 1.3 ServerHello + Cert burst returns from WAN IP:443 via SLIRP.
        let mut seg1_pay = [0x16u8; 64];
        seg1_pay[0..2].copy_from_slice(&443u16.to_be_bytes());
        seg1_pay[2..4].copy_from_slice(&54321u16.to_be_bytes());
        seg1_pay[12] = 0x50;
        seg1_pay[13] = 0x18; // PSH|ACK
        let seg1 = ip_frame(UP, SLIRP, PROTO_TCP, wan_ip, IPA, &seg1_pay);
        let seg2 = ip_frame(UP, SLIRP, PROTO_TCP, wan_ip, IPA, &seg1_pay);
        let d1 = run(&mut sw, PORT_UPLINK, &seg1);
        let d2 = run(&mut sw, PORT_UPLINK, &seg2);
        assert_eq!((d1.len(), d2.len()), (1, 1));
        assert_eq!(d1[0].0, 0);
        assert_eq!(d2[0].0, 0);
        assert_eq!(d1[0].1[0..6], MA);
        assert_eq!(d1[0].1[6..12], GW_MAC);
        assert_eq!(&d1[0].1[12..], &seg1[12..]);
        assert_eq!((sw.stats().uplink_tx, sw.stats().uplink_rx), (1, 2));
    }

    #[test]
    fn port_caps_enforce_wan_and_peer_isolation() {
        let mut sw = NetSwitch::new();
        sw.attach(0, MA);
        sw.attach(1, MB);
        sw.enable_uplink(UP, Some(SLIRP));

        // Revoke CAP_NET_WAN on port 0: WAN IPv4 frame is dropped.
        sw.set_port_caps(0, PORT_CAP_NET_PEER);
        let syn = ip_frame(GW_MAC, MA, PROTO_TCP, IPA, [151, 101, 1, 91], &[0u8; 20]);
        let out = run(&mut sw, 0, &syn);
        assert!(out.is_empty());
        assert_eq!(sw.stats().uplink_tx, 0);
        assert_eq!(sw.stats().dropped, 1);

        // Revoke CAP_NET_PEER on port 0: routed peer IPv4 frame to port 1 is dropped.
        sw.set_port_caps(0, PORT_CAP_NET_WAN);
        let peer_pkt = ip_frame(GW_MAC, MA, PROTO_TCP, IPA, IPB, &[0u8; 20]);
        let out2 = run(&mut sw, 0, &peer_pkt);
        assert!(out2.is_empty());
        assert_eq!(sw.stats().routed, 0);
        assert_eq!(sw.stats().dropped, 2);

        // Restore CAP_NET_PEER on port 0: peer frame now routes to port 1.
        sw.set_port_caps(0, PORT_CAP_DEFAULT);
        let out3 = run(&mut sw, 0, &peer_pkt);
        assert_eq!(out3.len(), 1);
        assert_eq!(out3[0].0, 1);
        assert_eq!(sw.stats().routed, 1);
    }

    #[test]
    fn uplink_l3_snat_dnat_on_custom_subnet() {
        let mut sw = NetSwitch::new();
        sw.enable_uplink(UP, Some(SLIRP));
        let up_ip = [192, 168, 76, 50];
        let up_dns = [192, 168, 76, 3];
        let remote = [192, 168, 76, 100];
        sw.configure_uplink_l3(up_ip, up_dns);
        sw.attach(0, MA);

        // Egress from guest 10.0.2.15 -> 192.168.76.100 is SNAT'd to 192.168.76.50.
        let syn = ip_frame(GW_MAC, MA, PROTO_TCP, IPA, remote, &[0u8; 20]);
        let out = run(&mut sw, 0, &syn);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, PORT_UPLINK);
        assert_eq!(&out[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &up_ip);
        assert_eq!(&out[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &remote);
        assert_eq!(checksum(&out[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);

        // Ingress reply 192.168.76.100 -> 192.168.76.50 is DNAT'd back to 10.0.2.15.
        let reply = ip_frame(UP, SLIRP, PROTO_TCP, remote, up_ip, &[0u8; 20]);
        let back = run(&mut sw, PORT_UPLINK, &reply);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].0, 0);
        assert_eq!(&back[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &IPA);
        assert_eq!(checksum(&back[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);
    }

    #[test]
    fn uplink_forwards_dns_and_public_tcp_and_demuxes_multitab_replies() {
        let mut sw = NetSwitch::new();
        assert!(sw.enable_uplink(UP, Some(SLIRP)));
        let up_ip = [203, 0, 113, 15];
        let up_dns = [203, 0, 113, 3];
        sw.configure_uplink_l3(up_ip, up_dns);
        assert!(sw.attach(0, MA)); // 10.0.2.15
        assert!(sw.attach(1, MB)); // 10.0.2.16
        assert!(sw.attach(2, MC)); // 10.0.2.17
        let ipc = [10, 0, 2, 17];

        // 1. Port 0 (10.0.2.15) sends UDP DNS query to 10.0.2.3:53.
        let mut dns_q = [0u8; 20];
        dns_q[0..2].copy_from_slice(&51000u16.to_be_bytes());
        dns_q[2..4].copy_from_slice(&53u16.to_be_bytes());
        dns_q[4..6].copy_from_slice(&20u16.to_be_bytes());
        let q_frame = ip_frame(GW_MAC, MA, PROTO_UDP, IPA, DNS_IP, &dns_q);
        let out_dns = run(&mut sw, 0, &q_frame);
        assert_eq!(out_dns.len(), 1);
        assert_eq!(out_dns[0].0, PORT_UPLINK);
        assert_eq!(out_dns[0].1[0..6], SLIRP);
        assert_eq!(out_dns[0].1[6..12], UP);
        assert_eq!(&out_dns[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &up_ip);
        assert_eq!(&out_dns[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &up_dns);
        assert_eq!(checksum(&out_dns[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);

        // 2. Port 0 (10.0.2.15) sends TCP SYN to 1.1.1.1:443.
        let cf = [1, 1, 1, 1];
        let mut syn_a = [0u8; 20];
        syn_a[0..2].copy_from_slice(&44001u16.to_be_bytes());
        syn_a[2..4].copy_from_slice(&443u16.to_be_bytes());
        syn_a[12] = 0x50;
        syn_a[13] = 0x02;
        let syn_a_frame = ip_frame(GW_MAC, MA, PROTO_TCP, IPA, cf, &syn_a);
        let out_syn_a = run(&mut sw, 0, &syn_a_frame);
        assert_eq!(out_syn_a.len(), 1);
        assert_eq!(out_syn_a[0].0, PORT_UPLINK);
        assert_eq!(out_syn_a[0].1[0..6], SLIRP);
        assert_eq!(out_syn_a[0].1[6..12], UP);
        assert_eq!(&out_syn_a[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &up_ip);
        assert_eq!(&out_syn_a[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &cf);

        // 3. Concurrently, Port 1 (10.0.2.16) and Port 2 (10.0.2.17) also send TCP SYN to 1.1.1.1:443.
        let mut syn_b = syn_a;
        syn_b[0..2].copy_from_slice(&44002u16.to_be_bytes());
        let out_syn_b = run(
            &mut sw,
            1,
            &ip_frame(GW_MAC, MB, PROTO_TCP, IPB, cf, &syn_b),
        );
        assert_eq!(ports(&out_syn_b), [PORT_UPLINK]);
        let mut syn_c = syn_a;
        syn_c[0..2].copy_from_slice(&44003u16.to_be_bytes());
        let out_syn_c = run(
            &mut sw,
            2,
            &ip_frame(GW_MAC, MC, PROTO_TCP, ipc, cf, &syn_c),
        );
        assert_eq!(ports(&out_syn_c), [PORT_UPLINK]);

        // 4. Replies arrive out of order from SLIRP and must demux to each originating guest tab.
        let mut dns_r = [0u8; 20];
        dns_r[0..2].copy_from_slice(&53u16.to_be_bytes());
        dns_r[2..4].copy_from_slice(&51000u16.to_be_bytes());
        dns_r[4..6].copy_from_slice(&20u16.to_be_bytes());
        let back_dns = run(
            &mut sw,
            PORT_UPLINK,
            &ip_frame(UP, SLIRP, PROTO_UDP, up_dns, up_ip, &dns_r),
        );
        assert_eq!(ports(&back_dns), [0]);
        assert_eq!(back_dns[0].1[0..6], MA);
        assert_eq!(back_dns[0].1[6..12], GW_MAC);
        assert_eq!(&back_dns[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &DNS_IP);
        assert_eq!(&back_dns[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &IPA);
        assert_eq!(checksum(&back_dns[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);

        for (port, mac, ip, lport) in [
            (0, MA, IPA, 44001u16),
            (1, MB, IPB, 44002),
            (2, MC, ipc, 44003),
        ] {
            let mut synack = [0u8; 20];
            synack[0..2].copy_from_slice(&443u16.to_be_bytes());
            synack[2..4].copy_from_slice(&lport.to_be_bytes());
            synack[12] = 0x50;
            synack[13] = 0x12;
            let back = run(
                &mut sw,
                PORT_UPLINK,
                &ip_frame(UP, SLIRP, PROTO_TCP, cf, up_ip, &synack),
            );
            assert_eq!(ports(&back), [port]);
            assert_eq!(back[0].1[0..6], mac);
            assert_eq!(back[0].1[6..12], GW_MAC);
            assert_eq!(&back[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &cf);
            assert_eq!(&back[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &ip);
            assert_eq!(checksum(&back[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);
        }
    }

    #[test]
    fn uplink_slirp_10_0_2_3_arp_and_dns_multitab() {
        // Default QEMU SLIRP network: sys-net leases 10.0.2.15 with DNS 10.0.2.3 (same
        // address as `DNS_IP`). Guests on ports 0..3 (`10.0.2.15`/`.16`/`.17`) treat
        // `10.0.2.3` as on-link: they ARP for `10.0.2.3`, send UDP/53 to `GW_MAC`, and
        // receive SLIRP's DNS replies demuxed back to each originating guest.
        let mut sw = NetSwitch::new();
        assert!(sw.enable_uplink(UP, Some(SLIRP)));
        let up_ip = [10, 0, 2, 15];
        sw.configure_uplink_l3(up_ip, DNS_IP);
        assert!(sw.attach(0, MA)); // 10.0.2.15
        assert!(sw.attach(1, MB)); // 10.0.2.16
        assert!(sw.attach(2, MC)); // 10.0.2.17
        let ipc = [10, 0, 2, 17];

        for (port, mac, ip, lport) in [
            (0, MA, IPA, 52001u16),
            (1, MB, IPB, 52002),
            (2, MC, ipc, 52003),
        ] {
            // 1. Guest ARPs for on-link 10.0.2.3 and must receive an ARP reply with GW_MAC.
            let arp_replies = run(&mut sw, port, &arp_req(mac, ip, DNS_IP));
            assert_eq!(ports(&arp_replies), [port]);
            let r = &arp_replies[0].1;
            assert_eq!(&r[0..6], &mac);
            assert_eq!(&r[6..12], &GW_MAC);
            assert_eq!(&r[12..14], &ETHERTYPE_ARP.to_be_bytes());
            assert_eq!(&r[ETH_HLEN..ETH_HLEN + 8], &[0, 1, 8, 0, 6, 4, 0, 2]);
            assert_eq!(&r[ETH_HLEN + 8..ETH_HLEN + 14], &GW_MAC);
            assert_eq!(&r[ETH_HLEN + 14..ETH_HLEN + 18], &DNS_IP);
            assert_eq!(&r[ETH_HLEN + 18..ETH_HLEN + 24], &mac);
            assert_eq!(&r[ETH_HLEN + 24..ETH_HLEN + 28], &ip);

            // 2. Guest sends UDP DNS query to 10.0.2.3:53 addressed to GW_MAC; it must exit
            //    PORT_UPLINK rewritten to gateway_mac (SLIRP), src_mac = UP, src_ip = up_ip,
            //    and dst_ip = 10.0.2.3.
            let mut dns_q = [0u8; 20];
            dns_q[0..2].copy_from_slice(&lport.to_be_bytes());
            dns_q[2..4].copy_from_slice(&53u16.to_be_bytes());
            dns_q[4..6].copy_from_slice(&20u16.to_be_bytes());
            let q_frame = ip_frame(GW_MAC, mac, PROTO_UDP, ip, DNS_IP, &dns_q);
            let out_dns = run(&mut sw, port, &q_frame);
            assert_eq!(ports(&out_dns), [PORT_UPLINK]);
            assert_eq!(&out_dns[0].1[0..6], &SLIRP);
            assert_eq!(&out_dns[0].1[6..12], &UP);
            assert_eq!(&out_dns[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &up_ip);
            assert_eq!(&out_dns[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &DNS_IP);
            assert_eq!(checksum(&out_dns[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);
        }

        // 3. SLIRP replies from 10.0.2.3:53 to 10.0.2.15:<lport> must demux back to each
        //    requesting guest (10.0.2.15 / .16 / .17) in any order.
        for (port, mac, ip, lport) in [
            (2, MC, ipc, 52003u16),
            (1, MB, IPB, 52002),
            (0, MA, IPA, 52001),
        ] {
            let mut dns_r = [0u8; 20];
            dns_r[0..2].copy_from_slice(&53u16.to_be_bytes());
            dns_r[2..4].copy_from_slice(&lport.to_be_bytes());
            dns_r[4..6].copy_from_slice(&20u16.to_be_bytes());
            let back = run(
                &mut sw,
                PORT_UPLINK,
                &ip_frame(UP, SLIRP, PROTO_UDP, DNS_IP, up_ip, &dns_r),
            );
            assert_eq!(ports(&back), [port]);
            assert_eq!(&back[0].1[0..6], &mac);
            assert_eq!(&back[0].1[6..12], &GW_MAC);
            assert_eq!(&back[0].1[ETH_HLEN + 12..ETH_HLEN + 16], &DNS_IP);
            assert_eq!(&back[0].1[ETH_HLEN + 16..ETH_HLEN + 20], &ip);
            assert_eq!(checksum(&back[0].1[ETH_HLEN..ETH_HLEN + IP_HLEN], 0), 0);
        }
    }
}

/// Extracts `(proto, src_port_or_icmp_id, dst_port)` from an IPv4 packet for per-flow SNAT/DNAT.
fn l4_flow_ports(p: &[u8]) -> Option<(u8, u16, u16)> {
    if p.len() < IP_HLEN || p[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(p[0] & 0x0F) * 4;
    if ihl < IP_HLEN || p.len() < ihl {
        return None;
    }
    let proto = p[9];
    match proto {
        PROTO_TCP | PROTO_UDP if p.len() >= ihl + 4 => {
            let sp = u16::from_be_bytes([p[ihl], p[ihl + 1]]);
            let dp = u16::from_be_bytes([p[ihl + 2], p[ihl + 3]]);
            Some((proto, sp, dp))
        }
        PROTO_ICMP if p.len() >= ihl + 8 => {
            let id = u16::from_be_bytes([p[ihl + 4], p[ihl + 5]]);
            Some((proto, id, 0))
        }
        _ => None,
    }
}

/// Rewrites IPv4 source (`is_src = true`) or destination (`is_src = false`) address in `frame`
/// and recomputes the IPv4 header checksum plus TCP/UDP transport checksums (card 29.2).
fn rewrite_ipv4_addr(frame: &mut [u8], is_src: bool, new_ip: [u8; 4]) {
    if frame.len() < ETH_HLEN + IP_HLEN {
        return;
    }
    let ip = &mut frame[ETH_HLEN..];
    let ihl = usize::from(ip[0] & 0x0F) * 4;
    if ihl < IP_HLEN || ip.len() < ihl {
        return;
    }
    let total_len = usize::from(u16::from_be_bytes([ip[2], ip[3]])).min(ip.len());
    if total_len < ihl {
        return;
    }
    let off = if is_src { 12 } else { 16 };
    ip[off..off + 4].copy_from_slice(&new_ip);
    ip[10] = 0;
    ip[11] = 0;
    let ip_sum = checksum(&ip[..ihl], 0);
    ip[10..12].copy_from_slice(&ip_sum.to_be_bytes());

    let proto = ip[9];
    let l4_len = total_len - ihl;
    let mut pseudo = [0u8; 12];
    pseudo[0..4].copy_from_slice(&ip[12..16]);
    pseudo[4..8].copy_from_slice(&ip[16..20]);
    pseudo[9] = proto;
    pseudo[10..12].copy_from_slice(&(l4_len as u16).to_be_bytes());
    let mut pseudo_sum = 0u32;
    for c in pseudo.chunks_exact(2) {
        pseudo_sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }

    if proto == PROTO_TCP && l4_len >= 20 {
        ip[ihl + 16] = 0;
        ip[ihl + 17] = 0;
        let sum = checksum(&ip[ihl..total_len], pseudo_sum);
        ip[ihl + 16..ihl + 18].copy_from_slice(&sum.to_be_bytes());
    } else if proto == PROTO_UDP && l4_len >= 8 {
        if ip[ihl + 6] != 0 || ip[ihl + 7] != 0 {
            ip[ihl + 6] = 0;
            ip[ihl + 7] = 0;
            let sum = checksum(&ip[ihl..total_len], pseudo_sum);
            let sum = if sum == 0 { 0xFFFF } else { sum };
            ip[ihl + 6..ihl + 8].copy_from_slice(&sum.to_be_bytes());
        }
    }
}

/// Capacity of the fixed-size FIFO direction ring tracking in-flight `sys-vpn` async relay frames
/// (card 47.3).
pub const VPN_RELAY_QUEUE_CAP: usize = 32;
/// Direction tag for an egress WireGuard frame staged into `sys-vpn`.
pub const VPN_DIR_TX: u8 = 1;
/// Direction tag for an ingress WireGuard frame staged into `sys-vpn`.
pub const VPN_DIR_RX: u8 = 2;

/// Pure, zero-`alloc` state machine for the non-blocking Core 1 service-domain pump (card 47.3).
///
/// Tracks bounded pending frame counts for `sys-firewall` and direction tags for `sys-vpn`
/// (`hvchan` relays preserve strict FIFO order) plus telemetry counters so `dom0` can exchange
/// frames via lock-free SPSC rings and kick service domains asynchronously without ever calling
/// synchronous `Hc::DomUnpause` on Core 0's compositor tick.
#[derive(Clone, Copy, Debug)]
pub struct AsyncSvcPumpState {
    vpn_dirs: [u8; VPN_RELAY_QUEUE_CAP],
    vpn_head: u8,
    vpn_len: u8,
    fw_pending: u16,
    pub kicks_sn: u64,
    pub kicks_fw: u64,
    pub kicks_vpn: u64,
    pub tx_frames: u64,
    pub rx_frames: u64,
}

impl Default for AsyncSvcPumpState {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncSvcPumpState {
    pub const fn new() -> Self {
        Self {
            vpn_dirs: [0; VPN_RELAY_QUEUE_CAP],
            vpn_head: 0,
            vpn_len: 0,
            fw_pending: 0,
            kicks_sn: 0,
            kicks_fw: 0,
            kicks_vpn: 0,
            tx_frames: 0,
            rx_frames: 0,
        }
    }

    /// True when the VPN direction ring has room for another in-flight relay frame.
    pub const fn can_push_vpn(&self) -> bool {
        (self.vpn_len as usize) < VPN_RELAY_QUEUE_CAP
    }

    /// Record one frame enqueued into `sys-vpn` with direction `dir` (`VPN_DIR_TX` or `VPN_DIR_RX`).
    /// Returns `false` when the bounded ring is full (caller must drop rather than block Core 0).
    pub fn push_vpn_dir(&mut self, dir: u8) -> bool {
        if !self.can_push_vpn() {
            return false;
        }
        let idx = (usize::from(self.vpn_head) + usize::from(self.vpn_len)) % VPN_RELAY_QUEUE_CAP;
        self.vpn_dirs[idx] = dir;
        self.vpn_len += 1;
        true
    }

    /// Pop the direction tag for the next completed frame drained from `sys-vpn`'s RX ring.
    pub fn pop_vpn_dir(&mut self) -> Option<u8> {
        if self.vpn_len == 0 {
            return None;
        }
        let dir = self.vpn_dirs[usize::from(self.vpn_head)];
        self.vpn_head = ((usize::from(self.vpn_head) + 1) % VPN_RELAY_QUEUE_CAP) as u8;
        self.vpn_len -= 1;
        Some(dir)
    }

    /// Number of in-flight frames awaiting echo from `sys-vpn`.
    pub const fn vpn_pending(&self) -> u8 {
        self.vpn_len
    }

    /// Record one allowed egress frame enqueued into `sys-firewall`.
    pub fn on_fw_tx(&mut self) {
        self.fw_pending = self.fw_pending.saturating_add(1);
    }

    /// Record one echoed frame drained from `sys-firewall`.
    pub fn on_fw_rx(&mut self) {
        self.fw_pending = self.fw_pending.saturating_sub(1);
    }

    /// Number of in-flight frames awaiting echo from `sys-firewall`.
    pub const fn fw_pending(&self) -> u16 {
        self.fw_pending
    }

    /// True when `sys-firewall` should be kicked asynchronously on Core 1.
    pub const fn need_fw_kick(&self) -> bool {
        self.fw_pending > 0
    }

    /// True when `sys-vpn` should be kicked asynchronously on Core 1.
    pub const fn need_vpn_kick(&self) -> bool {
        self.vpn_len > 0
    }

    /// Reset transient in-flight queue counters (e.g. on VPN toggle or teardown), preserving
    /// cumulative telemetry counters.
    pub fn clear_in_flight(&mut self) {
        self.vpn_head = 0;
        self.vpn_len = 0;
        self.fw_pending = 0;
    }
}

/// Decoded DNS A-record response returned by [`parse_diag_dns_reply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagDnsReply {
    pub rcode: u8,
    pub answer_ip: Option<[u8; 4]>,
}

/// Decoded TCP segment header/payload span returned by [`parse_diag_tcp_frame`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagTcpReply {
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub payload_off: usize,
    pub payload_len: usize,
}

pub const DIAG_TCP_FIN: u8 = TCP_FIN;
pub const DIAG_TCP_SYN: u8 = TCP_SYN;
pub const DIAG_TCP_RST: u8 = TCP_RST;
pub const DIAG_TCP_PSH: u8 = TCP_PSH;
pub const DIAG_TCP_ACK: u8 = TCP_ACK;

/// Build an Ethernet + IPv4 + UDP DNS A-record query frame for `domain` (e.g. `"example.com"`).
pub fn build_diag_dns_query(
    src_mac: [u8; 6],
    dst_mac: [u8; 6],
    src_ip: [u8; 4],
    dns_ip: [u8; 4],
    src_port: u16,
    txid: u16,
    domain: &str,
    out: &mut [u8],
) -> Option<usize> {
    let mut dns = [0u8; 128];
    dns[0..2].copy_from_slice(&txid.to_be_bytes());
    dns[2..4].copy_from_slice(&0x0100u16.to_be_bytes()); // standard query, RD=1
    dns[4..6].copy_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    let mut pos = 12usize;
    for label in domain.split('.') {
        let lb = label.as_bytes();
        if lb.is_empty() || lb.len() > 63 || pos + 1 + lb.len() + 5 > dns.len() {
            return None;
        }
        dns[pos] = lb.len() as u8;
        pos += 1;
        dns[pos..pos + lb.len()].copy_from_slice(lb);
        pos += lb.len();
    }
    dns[pos] = 0; // root label
    pos += 1;
    dns[pos..pos + 2].copy_from_slice(&1u16.to_be_bytes()); // QTYPE=A
    dns[pos + 2..pos + 4].copy_from_slice(&1u16.to_be_bytes()); // QCLASS=IN
    pos += 4;

    let udp_len = UDP_HLEN + pos;
    let ip_total = IP_HLEN + udp_len;
    let frame_len = (ETH_HLEN + ip_total).max(ETH_MIN);
    if out.len() < frame_len {
        return None;
    }
    out[..frame_len].fill(0);
    out[0..6].copy_from_slice(&dst_mac);
    out[6..12].copy_from_slice(&src_mac);
    out[12..14].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
    ip_header(&mut out[ETH_HLEN..], PROTO_UDP, ip_total, src_ip, dns_ip);
    let u = &mut out[ETH_HLEN + IP_HLEN..ETH_HLEN + IP_HLEN + udp_len];
    u[0..2].copy_from_slice(&src_port.to_be_bytes());
    u[2..4].copy_from_slice(&53u16.to_be_bytes());
    u[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    u[6..8].copy_from_slice(&0u16.to_be_bytes());
    u[UDP_HLEN..].copy_from_slice(&dns[..pos]);
    let pseudo =
        checksum_sum(&src_ip, 0) + checksum_sum(&dns_ip, 0) + u32::from(PROTO_UDP) + udp_len as u32;
    let sum = checksum(u, pseudo);
    let sum = if sum == 0 { 0xFFFF } else { sum };
    u[6..8].copy_from_slice(&sum.to_be_bytes());
    Some(frame_len)
}

fn skip_dns_name(dns: &[u8], mut off: usize) -> Option<usize> {
    let mut jumps = 0usize;
    while off < dns.len() && jumps < 64 {
        let len = dns[off];
        if len == 0 {
            return Some(off + 1);
        }
        if (len & 0xC0) == 0xC0 {
            if off + 2 > dns.len() {
                return None;
            }
            return Some(off + 2);
        }
        off = off.checked_add(1 + usize::from(len))?;
        jumps += 1;
    }
    None
}

/// Parse an Ethernet + IPv4 + UDP DNS reply matching `(dns_ip, dst_port, txid)`.
pub fn parse_diag_dns_reply(
    frame: &[u8],
    dns_ip: [u8; 4],
    dst_port: u16,
    txid: u16,
) -> Option<DiagDnsReply> {
    if frame.len() < ETH_HLEN + IP_HLEN + UDP_HLEN + 12
        || frame[12..14] != ETHERTYPE_IPV4.to_be_bytes()
    {
        return None;
    }
    let ip = &frame[ETH_HLEN..];
    if (ip[0] >> 4) != 4 || ip[9] != PROTO_UDP {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0F) * 4;
    let ip_total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if ihl < IP_HLEN || ip_total < ihl + UDP_HLEN + 12 || ip.len() < ip_total {
        return None;
    }
    if ip[12..16] != dns_ip {
        return None;
    }
    let udp = &ip[ihl..ip_total];
    let sport = u16::from_be_bytes([udp[0], udp[1]]);
    let dport = u16::from_be_bytes([udp[2], udp[3]]);
    if sport != 53 || dport != dst_port {
        return None;
    }
    let ulen = usize::from(u16::from_be_bytes([udp[4], udp[5]])).min(udp.len());
    if ulen < UDP_HLEN + 12 {
        return None;
    }
    let dns = &udp[UDP_HLEN..ulen];
    if u16::from_be_bytes([dns[0], dns[1]]) != txid {
        return None;
    }
    if (dns[2] & 0x80) == 0 {
        return None; // not a response
    }
    let rcode = dns[3] & 0x0F;
    let qdcount = u16::from_be_bytes([dns[4], dns[5]]);
    let ancount = u16::from_be_bytes([dns[6], dns[7]]);
    let mut off = 12usize;
    for _ in 0..qdcount {
        off = skip_dns_name(dns, off)?;
        off = off.checked_add(4)?;
        if off > dns.len() {
            return None;
        }
    }
    let mut answer_ip = None;
    for _ in 0..ancount {
        off = skip_dns_name(dns, off)?;
        if off + 10 > dns.len() {
            break;
        }
        let rtype = u16::from_be_bytes([dns[off], dns[off + 1]]);
        let rclass = u16::from_be_bytes([dns[off + 2], dns[off + 3]]);
        let rdlen = usize::from(u16::from_be_bytes([dns[off + 8], dns[off + 9]]));
        off += 10;
        if off + rdlen > dns.len() {
            break;
        }
        if rtype == 1 && rclass == 1 && rdlen == 4 && answer_ip.is_none() {
            answer_ip = Some([dns[off], dns[off + 1], dns[off + 2], dns[off + 3]]);
        }
        off += rdlen;
    }
    Some(DiagDnsReply { rcode, answer_ip })
}

/// Build an Ethernet + IPv4 + 20-byte TCP frame for the `net-diag` HTTP HEAD probe.
#[allow(clippy::too_many_arguments)]
pub fn build_diag_tcp_frame(
    src_mac: [u8; 6],
    dst_mac: [u8; 6],
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let tcp_len = TCP_HLEN + payload.len();
    let ip_total = IP_HLEN + tcp_len;
    let frame_len = (ETH_HLEN + ip_total).max(ETH_MIN);
    if frame_len > ETH_MAX || out.len() < frame_len {
        return None;
    }
    out[..frame_len].fill(0);
    out[0..6].copy_from_slice(&dst_mac);
    out[6..12].copy_from_slice(&src_mac);
    out[12..14].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
    ip_header(&mut out[ETH_HLEN..], PROTO_TCP, ip_total, src_ip, dst_ip);
    let t = &mut out[ETH_HLEN + IP_HLEN..ETH_HLEN + IP_HLEN + tcp_len];
    t[0..2].copy_from_slice(&src_port.to_be_bytes());
    t[2..4].copy_from_slice(&dst_port.to_be_bytes());
    t[4..8].copy_from_slice(&seq.to_be_bytes());
    t[8..12].copy_from_slice(&ack.to_be_bytes());
    t[12] = (TCP_HLEN as u8 / 4) << 4;
    t[13] = flags;
    t[14..16].copy_from_slice(&TCP_WINDOW.to_be_bytes());
    t[TCP_HLEN..].copy_from_slice(payload);
    let pseudo =
        checksum_sum(&src_ip, 0) + checksum_sum(&dst_ip, 0) + u32::from(PROTO_TCP) + tcp_len as u32;
    let sum = checksum(t, pseudo);
    t[16..18].copy_from_slice(&sum.to_be_bytes());
    Some(frame_len)
}

/// Parse an Ethernet + IPv4 + TCP segment matching `(peer_ip, peer_port, local_port)`.
pub fn parse_diag_tcp_frame(
    frame: &[u8],
    peer_ip: [u8; 4],
    peer_port: u16,
    local_port: u16,
) -> Option<DiagTcpReply> {
    if frame.len() < ETH_HLEN + IP_HLEN + TCP_HLEN || frame[12..14] != ETHERTYPE_IPV4.to_be_bytes()
    {
        return None;
    }
    let ip = &frame[ETH_HLEN..];
    if (ip[0] >> 4) != 4 || ip[9] != PROTO_TCP {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0F) * 4;
    let ip_total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if ihl < IP_HLEN || ip_total < ihl + TCP_HLEN || ip.len() < ip_total {
        return None;
    }
    if ip[12..16] != peer_ip {
        return None;
    }
    let tcp = &ip[ihl..ip_total];
    let sport = u16::from_be_bytes([tcp[0], tcp[1]]);
    let dport = u16::from_be_bytes([tcp[2], tcp[3]]);
    if sport != peer_port || dport != local_port {
        return None;
    }
    let data_off = usize::from(tcp[12] >> 4) * 4;
    if data_off < TCP_HLEN || data_off > tcp.len() {
        return None;
    }
    Some(DiagTcpReply {
        seq: u32::from_be_bytes([tcp[4], tcp[5], tcp[6], tcp[7]]),
        ack: u32::from_be_bytes([tcp[8], tcp[9], tcp[10], tcp[11]]),
        flags: tcp[13],
        payload_off: ETH_HLEN + ihl + data_off,
        payload_len: tcp.len() - data_off,
    })
}

/// Extract the first `HTTP/1.x ...` status line from a raw TCP payload (trimmed of `\r\n`).
pub fn extract_http_status_line(payload: &[u8]) -> Option<&[u8]> {
    if !payload.starts_with(b"HTTP/") {
        return None;
    }
    let end = payload
        .iter()
        .position(|&b| b == b'\r' || b == b'\n')
        .unwrap_or(payload.len())
        .min(64);
    Some(&payload[..end])
}

/// Returns `true` when non-zero IPv4 `a` and `b` share the same subnet under `mask`.
#[inline]
pub const fn same_ipv4_subnet(a: [u8; 4], b: [u8; 4], mask: [u8; 4]) -> bool {
    if mask[0] == 0 && mask[1] == 0 && mask[2] == 0 && mask[3] == 0 {
        return false;
    }
    (a[0] & mask[0]) == (b[0] & mask[0])
        && (a[1] & mask[1]) == (b[1] & mask[1])
        && (a[2] & mask[2]) == (b[2] & mask[2])
        && (a[3] & mask[3]) == (b[3] & mask[3])
}

/// Build a 60-byte broadcast Ethernet ARP `who-has target_ip tell src_ip` request frame.
pub fn build_diag_arp_request(
    src_mac: [u8; 6],
    src_ip: [u8; 4],
    target_ip: [u8; 4],
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < ETH_MIN {
        return None;
    }
    out[..ETH_MIN].fill(0);
    out[0..6].copy_from_slice(&[0xFF; 6]);
    out[6..12].copy_from_slice(&src_mac);
    out[12..14].copy_from_slice(&ETHERTYPE_ARP.to_be_bytes());
    let a = &mut out[ETH_HLEN..];
    a[0..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
    a[8..14].copy_from_slice(&src_mac);
    a[14..18].copy_from_slice(&src_ip);
    a[24..28].copy_from_slice(&target_ip);
    Some(ETH_MIN)
}

/// Parse an Ethernet ARP reply (`op == 2`) from `target_ip` and return its 6-byte sender MAC.
pub fn parse_diag_arp_reply(frame: &[u8], target_ip: [u8; 4]) -> Option<[u8; 6]> {
    if frame.len() < ETH_HLEN + 28 || frame[12..14] != ETHERTYPE_ARP.to_be_bytes() {
        return None;
    }
    let a = &frame[ETH_HLEN..];
    if a[0..8] != [0, 1, 8, 0, 6, 4, 0, 2] || a[14..18] != target_ip {
        return None;
    }
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&a[8..14]);
    if (mac[0] & 1) != 0 || mac == [0; 6] {
        return None;
    }
    Some(mac)
}

/// If `frame` is an ARP request (`op == 1`) asking for `local_ip`, build a 60-byte unicast ARP
/// reply (`local_ip is-at local_mac`) into `out` so routers / on-link DNS servers can resolve our
/// leased IP while `NetSwitch` is paused at the `dom0>` prompt (`net-diag`).
pub fn maybe_build_diag_arp_reply(
    frame: &[u8],
    local_mac: [u8; 6],
    local_ip: [u8; 4],
    out: &mut [u8],
) -> Option<usize> {
    if frame.len() < ETH_HLEN + 28
        || out.len() < ETH_MIN
        || frame[12..14] != ETHERTYPE_ARP.to_be_bytes()
    {
        return None;
    }
    let req = &frame[ETH_HLEN..];
    if req[0..8] != [0, 1, 8, 0, 6, 4, 0, 1] || req[24..28] != local_ip {
        return None;
    }
    let mut sha = [0u8; 6];
    sha.copy_from_slice(&req[8..14]);
    if (sha[0] & 1) != 0 || sha == [0; 6] {
        return None;
    }
    let mut spa = [0u8; 4];
    spa.copy_from_slice(&req[14..18]);
    out[..ETH_MIN].fill(0);
    out[0..6].copy_from_slice(&sha);
    out[6..12].copy_from_slice(&local_mac);
    out[12..14].copy_from_slice(&ETHERTYPE_ARP.to_be_bytes());
    let rep = &mut out[ETH_HLEN..];
    rep[0..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
    rep[8..14].copy_from_slice(&local_mac);
    rep[14..18].copy_from_slice(&local_ip);
    rep[18..24].copy_from_slice(&sha);
    rep[24..28].copy_from_slice(&spa);
    Some(ETH_MIN)
}

#[cfg(test)]
mod async_pump_tests {
    use super::*;

    #[test]
    fn diag_dns_and_tcp_http_roundtrip() {
        let mut q = [0u8; 256];
        let qlen = build_diag_dns_query(
            [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
            [0x02, 0x00, 0x00, 0x00, 0x00, 0x02],
            [192, 168, 1, 50],
            [192, 168, 1, 1],
            53001,
            0x1234,
            "example.com",
            &mut q,
        )
        .unwrap();
        assert!(qlen >= ETH_MIN);
        assert_eq!(q[12..14], [0x08, 0x00]);
        assert_eq!(q[ETH_HLEN + 9], PROTO_UDP);

        // Synthesize a compressed DNS A-record response (`0xC0 0x0C -> 93.184.216.34`).
        let mut r = [0u8; 256];
        let dns_resp: &[u8] = &[
            0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 7, b'e', b'x',
            b'a', b'm', b'p', b'l', b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1, 0xC0, 0x0C, 0, 1, 0,
            1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34,
        ];
        let udp_len = UDP_HLEN + dns_resp.len();
        let ip_total = IP_HLEN + udp_len;
        r[12..14].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        ip_header(
            &mut r[ETH_HLEN..],
            PROTO_UDP,
            ip_total,
            [192, 168, 1, 1],
            [192, 168, 1, 50],
        );
        let u = &mut r[ETH_HLEN + IP_HLEN..ETH_HLEN + IP_HLEN + udp_len];
        u[0..2].copy_from_slice(&53u16.to_be_bytes());
        u[2..4].copy_from_slice(&53001u16.to_be_bytes());
        u[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
        u[UDP_HLEN..].copy_from_slice(dns_resp);
        let parsed =
            parse_diag_dns_reply(&r[..ETH_HLEN + ip_total], [192, 168, 1, 1], 53001, 0x1234)
                .unwrap();
        assert_eq!(parsed.rcode, 0);
        assert_eq!(parsed.answer_ip, Some([93, 184, 216, 34]));

        // TCP HTTP HEAD response parsing.
        let mut t = [0u8; 256];
        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let tlen = build_diag_tcp_frame(
            [0x02, 0x00, 0x00, 0x00, 0x00, 0x02],
            [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
            [93, 184, 216, 34],
            [192, 168, 1, 50],
            80,
            40123,
            100,
            200,
            DIAG_TCP_ACK | DIAG_TCP_PSH,
            resp,
            &mut t,
        )
        .unwrap();
        let tr = parse_diag_tcp_frame(&t[..tlen], [93, 184, 216, 34], 80, 40123).unwrap();
        assert_eq!(tr.seq, 100);
        assert_eq!(tr.ack, 200);
        assert_eq!(
            extract_http_status_line(&t[tr.payload_off..tr.payload_off + tr.payload_len]),
            Some(&b"HTTP/1.1 200 OK"[..])
        );

        // Subnet check + ARP request/reply helpers for `dom0> net-diag`.
        assert!(same_ipv4_subnet(
            [192, 168, 1, 64],
            [192, 168, 1, 2],
            [255, 255, 255, 0]
        ));
        assert!(!same_ipv4_subnet(
            [192, 168, 1, 64],
            [1, 1, 1, 1],
            [255, 255, 255, 0]
        ));
        let mut arp_req_buf = [0u8; 64];
        let alen = build_diag_arp_request(
            [0x52, 0x54, 0x00, 0x12, 0x34, 0x56],
            [192, 168, 1, 64],
            [192, 168, 1, 1],
            &mut arp_req_buf,
        )
        .unwrap();
        assert_eq!(alen, 60);
        let mut arp_rep_buf = [0u8; 64];
        let rlen = maybe_build_diag_arp_reply(
            &arp_req_buf[..alen],
            [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff],
            [192, 168, 1, 1],
            &mut arp_rep_buf,
        )
        .unwrap();
        assert_eq!(
            parse_diag_arp_reply(&arp_rep_buf[..rlen], [192, 168, 1, 1]),
            Some([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff])
        );
    }

    #[test]
    fn vpn_dir_fifo_preserves_order_and_bounds_capacity() {
        let mut st = AsyncSvcPumpState::new();
        assert!(!st.need_vpn_kick());
        assert_eq!(st.pop_vpn_dir(), None);

        for i in 0..VPN_RELAY_QUEUE_CAP {
            let dir = if i % 2 == 0 { VPN_DIR_TX } else { VPN_DIR_RX };
            assert!(st.push_vpn_dir(dir));
        }
        // Bounded: rejects overflow instead of blocking or panicking.
        assert!(!st.can_push_vpn());
        assert!(!st.push_vpn_dir(VPN_DIR_TX));
        assert!(st.need_vpn_kick());
        assert_eq!(st.vpn_pending() as usize, VPN_RELAY_QUEUE_CAP);

        // Drain half, wrap around, and verify strict FIFO ordering.
        for i in 0..16 {
            let expected = if i % 2 == 0 { VPN_DIR_TX } else { VPN_DIR_RX };
            assert_eq!(st.pop_vpn_dir(), Some(expected));
        }
        assert!(st.push_vpn_dir(VPN_DIR_RX));
        assert!(st.push_vpn_dir(VPN_DIR_TX));
        for i in 16..VPN_RELAY_QUEUE_CAP {
            let expected = if i % 2 == 0 { VPN_DIR_TX } else { VPN_DIR_RX };
            assert_eq!(st.pop_vpn_dir(), Some(expected));
        }
        assert_eq!(st.pop_vpn_dir(), Some(VPN_DIR_RX));
        assert_eq!(st.pop_vpn_dir(), Some(VPN_DIR_TX));
        assert_eq!(st.pop_vpn_dir(), None);
        assert!(!st.need_vpn_kick());
    }

    #[test]
    fn fw_pending_tracks_kicks_and_quiesces_on_drain() {
        let mut st = AsyncSvcPumpState::new();
        assert!(!st.need_fw_kick());
        st.on_fw_tx();
        st.on_fw_tx();
        assert_eq!(st.fw_pending(), 2);
        assert!(st.need_fw_kick());
        st.on_fw_rx();
        assert!(st.need_fw_kick());
        st.on_fw_rx();
        assert!(!st.need_fw_kick());
        // Extra drain saturates cleanly at 0.
        st.on_fw_rx();
        assert_eq!(st.fw_pending(), 0);
    }

    #[test]
    fn clear_in_flight_resets_queues_but_keeps_telemetry() {
        let mut st = AsyncSvcPumpState::new();
        st.on_fw_tx();
        assert!(st.push_vpn_dir(VPN_DIR_TX));
        st.kicks_sn = 12;
        st.kicks_fw = 5;
        st.tx_frames = 9;
        st.rx_frames = 7;

        st.clear_in_flight();
        assert_eq!(st.fw_pending(), 0);
        assert_eq!(st.vpn_pending(), 0);
        assert!(!st.need_fw_kick());
        assert!(!st.need_vpn_kick());
        assert_eq!(
            (st.kicks_sn, st.kicks_fw, st.tx_frames, st.rx_frames),
            (12, 5, 9, 7)
        );
    }
}
