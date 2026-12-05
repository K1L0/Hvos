//! User-space network gateway for `dom0` (card 20.1): answers a guest's Ethernet frames with
//! ARP, DHCP (`DHCPDISCOVER` -> `DHCPOFFER`, `DHCPREQUEST` -> `DHCPACK`) and ICMP Echo.
//!
//! Pure `no_std`, no `alloc`, no dependencies: `dom0-rt` includes this file with `#[path]` (it has
//! no heap). The gateway is stateless apart from its counters: `NetGateway::handle` takes one
//! received frame and builds at most one reply frame in the caller's buffer.
//!
//! Addresses follow QEMU's user-mode network: gateway `10.0.2.2` (MAC `52:54:00:12:34:02`),
//! DNS `10.0.2.3`, netmask `255.255.255.0`, lease `10.0.2.<14 + slot>`.

/// Gateway MAC address.
pub const GW_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x02];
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
        if ack {
            put(51, &LEASE_SECS.to_be_bytes());
            put(1, &NETMASK);
            put(3, &GW_IP);
            put(6, &DNS_IP);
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

fn find(hay: &[u8], needle: &[u8]) -> bool {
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
