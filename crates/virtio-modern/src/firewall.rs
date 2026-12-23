//! Declarative per-zone egress firewall policy (card 43.1).
//!
//! Pure, heap-free policy table used by `dom0`'s `sys-firewall` boundary. Rules match on the
//! source trust zone (or explicit `dom_id`), destination IPv4 CIDR, destination protocol
//! (`tcp`/`udp`/`any`) and destination port. Built-in zone rules are seeded by [`FwPolicy::reset`];
//! custom rules appended by `fw-rule add` take precedence over the built-in defaults, and a
//! packet that matches no allow rule is denied (default-deny).
#![allow(dead_code)]

/// Trust-zone codes used by the egress policy.
pub const ZONE_WORK: u8 = 0;
pub const ZONE_VAULT: u8 = 1;
pub const ZONE_DISP: u8 = 2;
pub const ZONE_DEV: u8 = 3;
pub const ZONE_GUI: u8 = 4;

pub const PROTO_ANY: u8 = 0;
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;

/// Maximum rules retained in the policy table (built-in defaults + custom overrides).
pub const MAX_RULES: usize = 128;

/// Kernel security audit `op_code` used for firewall egress denials.
pub const FW_AUDIT_DENY: u32 = 0x4301;
/// Kernel security audit `op_code` used for `sys-vpn` kill-switch leak denials (card 43.2):
/// a VPN-routed-zone frame attempted to reach `sys-firewall`/`sys-net` while the tunnel was
/// down / unconfigured. `missing_cap` packs the same `(dst_ip << 32 | zone << 24 | proto << 16 | port)`
/// metadata as [`FW_AUDIT_DENY`].
pub const VPN_AUDIT_DENY: u32 = 0x4302;

/// Rule source selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwSrc {
    Zone(u8),
    Dom(u32),
}

/// One egress firewall rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwRule {
    pub used: bool,
    pub builtin: bool,
    /// True for dynamic DHCP-leased DNS rules managed by [`FwPolicy::set_leased_dns`].
    pub dynamic_dns: bool,
    pub src: FwSrc,
    pub allow: bool,
    pub proto: u8,
    pub dst: [u8; 4],
    pub prefix: u8,
    pub port: u16,
}

impl FwRule {
    pub const EMPTY: Self = Self {
        used: false,
        builtin: false,
        dynamic_dns: false,
        src: FwSrc::Zone(ZONE_WORK),
        allow: false,
        proto: PROTO_ANY,
        dst: [0; 4],
        prefix: 0,
        port: 0,
    };
}

/// Decoded IPv4 egress packet fields relevant to the firewall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwPacket {
    pub proto: u8,
    pub dst: [u8; 4],
    pub port: u16,
}

impl FwPacket {
    /// Parses an Ethernet frame carrying IPv4 + TCP/UDP. Returns `None` for non-IPv4 or
    /// malformed frames (which the caller treats as denied).
    pub fn from_ethernet(frame: &[u8]) -> Option<Self> {
        if frame.len() < 14 + 20 || frame[12] != 0x08 || frame[13] != 0x00 {
            return None;
        }
        let ip = &frame[14..];
        if ip[0] >> 4 != 4 {
            return None;
        }
        let ihl = usize::from(ip[0] & 0x0F) * 4;
        if ihl < 20 || ip.len() < ihl {
            return None;
        }
        let proto = ip[9];
        let dst = [ip[16], ip[17], ip[18], ip[19]];
        let port = if (proto == PROTO_TCP || proto == PROTO_UDP) && ip.len() >= ihl + 4 {
            u16::from_be_bytes([ip[ihl + 2], ip[ihl + 3]])
        } else {
            0
        };
        Some(Self { proto, dst, port })
    }
}

/// Policy evaluation result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwDecision {
    pub allow: bool,
    /// Index (0-based in the rule slice) of the decisive rule, or `None` for implicit
    /// default-deny.
    pub rule: Option<usize>,
}

/// Fixed-capacity egress rule table.
pub struct FwPolicy {
    rules: [FwRule; MAX_RULES],
    count: usize,
}

impl Default for FwPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl FwPolicy {
    /// Creates a policy seeded with the default per-zone rules.
    pub fn new() -> Self {
        let mut p = Self {
            rules: [FwRule::EMPTY; MAX_RULES],
            count: 0,
        };
        p.reset();
        p
    }

    pub fn clear(&mut self) {
        self.rules = [FwRule::EMPTY; MAX_RULES];
        self.count = 0;
    }

    /// Resets the policy to the built-in default-deny per-zone rule set.
    pub fn reset(&mut self) {
        self.clear();
        for zone in [ZONE_WORK, ZONE_GUI, ZONE_DEV, ZONE_DISP] {
            // Gateway DNS/DHCP exception (10.0.2.2/31 covers the QEMU SLIRP gateway .2 and
            // DNS resolver .3; DHCP is normally answered locally by NetSwitch).
            for (proto, port) in [
                (PROTO_UDP, 53u16),
                (PROTO_TCP, 53),
                (PROTO_UDP, 67),
                (PROTO_UDP, 68),
            ] {
                self.push_builtin(zone, true, proto, [10, 0, 2, 2], 31, port);
            }
            // Block RFC1918 LAN destinations (except the gateway exception above).
            for (dst, prefix) in [
                ([10, 0, 0, 0], 8u8),
                ([172, 16, 0, 0], 12),
                ([192, 168, 0, 0], 16),
            ] {
                self.push_builtin(zone, false, PROTO_ANY, dst, prefix, 0);
            }
            // External DNS and HTTP/HTTPS baseline.
            self.push_builtin(zone, true, PROTO_UDP, [0; 4], 0, 53);
            self.push_builtin(zone, true, PROTO_TCP, [0; 4], 0, 53);
            self.push_builtin(zone, true, PROTO_TCP, [0; 4], 0, 80);
            self.push_builtin(zone, true, PROTO_TCP, [0; 4], 0, 443);
            // Daily-driver per-zone defaults (evaluated after RFC1918 denies above).
            match zone {
                ZONE_GUI => {
                    // QUIC/HTTP/3, alt HTTP (e.g., speed tests), and NTP.
                    self.push_builtin(zone, true, PROTO_UDP, [0; 4], 0, 443);
                    self.push_builtin(zone, true, PROTO_TCP, [0; 4], 0, 8080);
                    self.push_builtin(zone, true, PROTO_UDP, [0; 4], 0, 123);
                }
                ZONE_DISP => {
                    // QUIC/HTTP/3 for disposable browser tabs (RFC1918/link-local still denied).
                    self.push_builtin(zone, true, PROTO_UDP, [0; 4], 0, 443);
                }
                ZONE_WORK | ZONE_DEV => {
                    // NTP and external ICMP diagnostics.
                    self.push_builtin(zone, true, PROTO_UDP, [0; 4], 0, 123);
                    self.push_builtin(zone, true, PROTO_ICMP, [0; 4], 0, 0);
                }
                _ => {}
            }
        }
        // `[VAULT]` is strictly air-gapped: explicit deny-all rule.
        self.push_builtin(ZONE_VAULT, false, PROTO_ANY, [0; 4], 0, 0);
    }

    /// Removes any previously inserted dynamic DHCP-leased DNS rules while preserving all
    /// built-in and custom rules in order.
    pub fn clear_leased_dns(&mut self) {
        let mut write = 0usize;
        for read in 0..self.count {
            if !self.rules[read].dynamic_dns {
                self.rules[write] = self.rules[read];
                write += 1;
            }
        }
        for slot in &mut self.rules[write..self.count] {
            *slot = FwRule::EMPTY;
        }
        self.count = write;
    }

    /// Updates dynamic DHCP-leased DNS allow rules for `GUI`, `WORK`, `DEV`, and `DISP`.
    ///
    /// - Always removes any prior dynamic DNS rules first (no duplicates on lease renewal or
    ///   `sys-net` restart).
    /// - When `dns_ip` is unspecified (`0.0.0.0`), link-local (`169.254.0.0/16`), or already
    ///   covered by the built-in `10.0.2.2/31` QEMU SLIRP exception, inserts nothing.
    /// - Otherwise inserts `allow udp <dns_ip>/32 53` and `allow tcp <dns_ip>/32 53` ahead of
    ///   the built-in RFC1918 deny rules for `GUI`, `WORK`, `DEV`, and `DISP`.
    /// - Never adds any rule for `ZONE_VAULT`.
    pub fn set_leased_dns(&mut self, dns_ip: [u8; 4]) -> usize {
        self.clear_leased_dns();
        if dns_ip == [0; 4]
            || in_cidr(dns_ip, [10, 0, 2, 2], 31)
            || in_cidr(dns_ip, [169, 254, 0, 0], 16)
        {
            return 0;
        }
        const ZONES: [u8; 4] = [ZONE_GUI, ZONE_WORK, ZONE_DEV, ZONE_DISP];
        const PROTOS: [u8; 2] = [PROTO_UDP, PROTO_TCP];
        let needed = ZONES.len() * PROTOS.len();
        if self.count + needed > MAX_RULES {
            return 0;
        }
        // Shift existing rules right so dynamic DNS rules sit ahead of built-in RFC1918 denies
        // while custom (`!builtin`) rules still override everything in `check()`.
        let old_count = self.count;
        for i in (0..old_count).rev() {
            self.rules[i + needed] = self.rules[i];
        }
        let mut idx = 0usize;
        for zone in ZONES {
            for proto in PROTOS {
                self.rules[idx] = FwRule {
                    used: true,
                    builtin: true,
                    dynamic_dns: true,
                    src: FwSrc::Zone(zone),
                    allow: true,
                    proto,
                    dst: dns_ip,
                    prefix: 32,
                    port: 53,
                };
                idx += 1;
            }
        }
        self.count = old_count + needed;
        needed
    }

    fn push_builtin(
        &mut self,
        zone: u8,
        allow: bool,
        proto: u8,
        dst: [u8; 4],
        prefix: u8,
        port: u16,
    ) {
        if self.count >= MAX_RULES {
            return;
        }
        self.rules[self.count] = FwRule {
            used: true,
            builtin: true,
            dynamic_dns: false,
            src: FwSrc::Zone(zone),
            allow,
            proto,
            dst,
            prefix,
            port,
        };
        self.count += 1;
    }

    /// Appends a custom rule. Returns its 1-based `fw-rule list` index.
    pub fn add(
        &mut self,
        src: FwSrc,
        allow: bool,
        proto: u8,
        dst: [u8; 4],
        prefix: u8,
        port: u16,
    ) -> Result<usize, &'static str> {
        if self.count >= MAX_RULES {
            return Err("fw-rule table full");
        }
        if prefix > 32 {
            return Err("fw-rule: bad prefix length");
        }
        self.rules[self.count] = FwRule {
            used: true,
            builtin: false,
            dynamic_dns: false,
            src,
            allow,
            proto,
            dst,
            prefix,
            port,
        };
        self.count += 1;
        Ok(self.count)
    }

    /// Deletes the 1-based rule index (`fw-rule del <idx>`).
    pub fn del(&mut self, idx1: usize) -> Result<(), &'static str> {
        if idx1 == 0 || idx1 > self.count {
            return Err("fw-rule: no such rule index");
        }
        let i = idx1 - 1;
        for j in i..self.count - 1 {
            self.rules[j] = self.rules[j + 1];
        }
        self.count -= 1;
        self.rules[self.count] = FwRule::EMPTY;
        Ok(())
    }

    /// All active rules in list order.
    pub fn rules(&self) -> &[FwRule] {
        &self.rules[..self.count]
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn rule_matches(rule: &FwRule, zone: u8, dom_id: u32, pkt: &FwPacket) -> bool {
        let src_ok = match rule.src {
            FwSrc::Zone(z) => z == zone,
            FwSrc::Dom(d) => d == dom_id,
        };
        if !src_ok {
            return false;
        }
        if rule.proto != PROTO_ANY && rule.proto != pkt.proto {
            return false;
        }
        if rule.port != 0 && rule.port != pkt.port {
            return false;
        }
        in_cidr(pkt.dst, rule.dst, rule.prefix)
    }

    /// Evaluates `pkt` for source `(zone, dom_id)`. Custom rules (added after the built-in
    /// defaults) are checked newest-first and override the defaults; built-in defaults are
    /// checked in list order; anything unmatched is denied.
    pub fn check(&self, zone: u8, dom_id: u32, pkt: &FwPacket) -> FwDecision {
        let mut i = self.count;
        while i > 0 {
            i -= 1;
            let r = &self.rules[i];
            if !r.used || r.builtin {
                continue;
            }
            if Self::rule_matches(r, zone, dom_id, pkt) {
                return FwDecision {
                    allow: r.allow,
                    rule: Some(i),
                };
            }
        }
        // Deny link-local (`169.254.0.0/16`) by default before evaluating built-in allow rules
        // (keeps the 45 built-in rule table indices intact for `fw-rule list` / `gate-43.3`).
        if in_cidr(pkt.dst, [169, 254, 0, 0], 16) {
            return FwDecision {
                allow: false,
                rule: None,
            };
        }
        for (i, r) in self.rules[..self.count].iter().enumerate() {
            if !r.used || !r.builtin {
                continue;
            }
            if Self::rule_matches(r, zone, dom_id, pkt) {
                return FwDecision {
                    allow: r.allow,
                    rule: Some(i),
                };
            }
        }
        FwDecision {
            allow: false,
            rule: None,
        }
    }

    /// Evaluates an Ethernet frame for source `(zone, dom_id)`.
    pub fn check_frame(
        &self,
        zone: u8,
        dom_id: u32,
        frame: &[u8],
    ) -> (FwDecision, Option<FwPacket>) {
        match FwPacket::from_ethernet(frame) {
            Some(pkt) => (self.check(zone, dom_id, &pkt), Some(pkt)),
            None => (
                FwDecision {
                    allow: false,
                    rule: None,
                },
                None,
            ),
        }
    }
}

fn ipv4_u32(ip: [u8; 4]) -> u32 {
    u32::from_be_bytes(ip)
}

fn prefix_mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else if prefix >= 32 {
        u32::MAX
    } else {
        u32::MAX << (32 - prefix)
    }
}

/// True when `ip` is inside `net/prefix`.
pub fn in_cidr(ip: [u8; 4], net: [u8; 4], prefix: u8) -> bool {
    if prefix > 32 {
        return false;
    }
    let mask = prefix_mask(prefix);
    (ipv4_u32(ip) & mask) == (ipv4_u32(net) & mask)
}

/// Parses a trust-zone name (case-insensitive).
pub fn parse_zone(s: &str) -> Option<u8> {
    if s.eq_ignore_ascii_case("work") {
        Some(ZONE_WORK)
    } else if s.eq_ignore_ascii_case("vault") {
        Some(ZONE_VAULT)
    } else if s.eq_ignore_ascii_case("disp")
        || s.eq_ignore_ascii_case("disposable")
        || s.eq_ignore_ascii_case("dispvm")
    {
        Some(ZONE_DISP)
    } else if s.eq_ignore_ascii_case("dev") {
        Some(ZONE_DEV)
    } else if s.eq_ignore_ascii_case("gui") || s.eq_ignore_ascii_case("guiwork") {
        Some(ZONE_GUI)
    } else {
        None
    }
}

/// Zone display name.
pub fn zone_name(zone: u8) -> &'static str {
    match zone {
        ZONE_WORK => "WORK",
        ZONE_VAULT => "VAULT",
        ZONE_DISP => "DISP",
        ZONE_DEV => "DEV",
        ZONE_GUI => "GUI",
        _ => "?",
    }
}

/// Parses `tcp` / `udp` / `icmp` / `any`.
pub fn parse_proto(s: &str) -> Option<u8> {
    if s.eq_ignore_ascii_case("any") {
        Some(PROTO_ANY)
    } else if s.eq_ignore_ascii_case("icmp") {
        Some(PROTO_ICMP)
    } else if s.eq_ignore_ascii_case("tcp") {
        Some(PROTO_TCP)
    } else if s.eq_ignore_ascii_case("udp") {
        Some(PROTO_UDP)
    } else {
        None
    }
}

pub fn proto_name(proto: u8) -> &'static str {
    match proto {
        PROTO_ICMP => "icmp",
        PROTO_TCP => "tcp",
        PROTO_UDP => "udp",
        PROTO_ANY => "any",
        _ => "?",
    }
}

/// Parses a dotted-quad IPv4 address.
pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split('.');
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 {
            return None;
        }
        *slot = part.parse::<u8>().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

/// Parses `<a.b.c.d>[/<prefix>]` or `any` (returns `0.0.0.0/0`).
pub fn parse_cidr(s: &str) -> Option<([u8; 4], u8)> {
    if s.eq_ignore_ascii_case("any") || s == "*" {
        return Some(([0; 4], 0));
    }
    if let Some((ip, p)) = s.split_once('/') {
        let ip = parse_ipv4(ip)?;
        let prefix = p.parse::<u8>().ok()?;
        if prefix > 32 {
            return None;
        }
        Some((ip, prefix))
    } else {
        Some((parse_ipv4(s)?, 32))
    }
}

/// Packs denial metadata for `Hc::DomSetCaps(CAPS_AUDIT_LOG)`:
/// `dst_ip << 32 | zone << 24 | proto << 16 | port`.
pub fn pack_audit_meta(zone: u8, pkt: &FwPacket) -> u64 {
    (u64::from(ipv4_u32(pkt.dst)) << 32)
        | (u64::from(zone) << 24)
        | (u64::from(pkt.proto) << 16)
        | u64::from(pkt.port)
}

/// Unpacks `(zone, proto, dst_ip, port)` from a firewall audit `missing_cap` payload.
pub fn unpack_audit_meta(meta: u64) -> (u8, u8, [u8; 4], u16) {
    let dst_u32 = (meta >> 32) as u32;
    let zone = ((meta >> 24) & 0xFF) as u8;
    let proto = ((meta >> 16) & 0xFF) as u8;
    let port = (meta & 0xFFFF) as u16;
    (zone, proto, dst_u32.to_be_bytes(), port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(proto: u8, dst: [u8; 4], port: u16) -> FwPacket {
        FwPacket { proto, dst, port }
    }

    #[test]
    fn defaults_allow_web_and_dns_to_external() {
        let p = FwPolicy::new();
        for zone in [ZONE_WORK, ZONE_GUI, ZONE_DEV, ZONE_DISP] {
            assert!(
                p.check(zone, 2, &pkt(PROTO_TCP, [93, 184, 216, 34], 80))
                    .allow
            );
            assert!(
                p.check(zone, 2, &pkt(PROTO_TCP, [93, 184, 216, 34], 443))
                    .allow
            );
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, [1, 1, 1, 1], 53)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_TCP, [1, 1, 1, 1], 53)).allow);
            // Non-web port denied by default.
            assert!(
                !p.check(zone, 2, &pkt(PROTO_TCP, [93, 184, 216, 34], 22))
                    .allow
            );
            assert!(
                !p.check(zone, 2, &pkt(PROTO_TCP, [93, 184, 216, 34], 9999))
                    .allow
            );
        }
    }

    #[test]
    fn defaults_block_rfc1918_except_gateway_dns_dhcp() {
        let p = FwPolicy::new();
        for zone in [ZONE_WORK, ZONE_GUI, ZONE_DEV, ZONE_DISP] {
            for dst in [
                [10, 0, 2, 100],
                [10, 1, 2, 3],
                [172, 16, 4, 4],
                [192, 168, 1, 1],
            ] {
                assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dst, 80)).allow);
                assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dst, 443)).allow);
                assert!(!p.check(zone, 2, &pkt(PROTO_UDP, dst, 53)).allow);
            }
            // Gateway DNS/DHCP exception.
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, [10, 0, 2, 3], 53)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_TCP, [10, 0, 2, 3], 53)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, [10, 0, 2, 2], 67)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, [10, 0, 2, 2], 68)).allow);
            // ...but not HTTP through the gateway's RFC1918 address.
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, [10, 0, 2, 2], 80)).allow);
            // Link-local (`169.254.0.0/16`) is also default-denied even on web/DNS ports.
            assert!(
                !p.check(zone, 2, &pkt(PROTO_TCP, [169, 254, 169, 254], 80))
                    .allow
            );
            assert!(
                !p.check(zone, 2, &pkt(PROTO_TCP, [169, 254, 169, 254], 443))
                    .allow
            );
            assert!(
                !p.check(zone, 2, &pkt(PROTO_UDP, [169, 254, 1, 1], 53))
                    .allow
            );
        }
        assert_eq!(p.len(), 53);
    }

    #[test]
    fn zone_gui_dns_to_slirp_allowed_and_rfc1918_denied() {
        let p = FwPolicy::new();
        assert_eq!(p.len(), 53);
        // `[1: GUI]` (`ZONE_GUI`) may query SLIRP DNS (`10.0.2.3:53` UDP/TCP) before the
        // `10.0.0.0/8` RFC1918 deny rule, matching `ZONE_WORK`.
        assert!(
            p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, [10, 0, 2, 3], 53))
                .allow
        );
        assert!(
            p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, [10, 0, 2, 3], 53))
                .allow
        );
        // Other RFC1918 and link-local destinations remain denied for `ZONE_GUI`.
        assert!(
            !p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, [10, 0, 2, 100], 80))
                .allow
        );
        assert!(
            !p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, [10, 0, 2, 100], 53))
                .allow
        );
        assert!(
            !p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, [172, 16, 0, 1], 443))
                .allow
        );
        assert!(
            !p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, [192, 168, 1, 1], 80))
                .allow
        );
        assert!(
            !p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, [169, 254, 169, 254], 80))
                .allow
        );
    }

    #[test]
    fn vault_is_air_gapped() {
        let p = FwPolicy::new();
        assert!(
            !p.check(ZONE_VAULT, 2, &pkt(PROTO_TCP, [93, 184, 216, 34], 443))
                .allow
        );
        assert!(
            !p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, [1, 1, 1, 1], 53))
                .allow
        );
        assert!(
            !p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, [10, 0, 2, 3], 53))
                .allow
        );
    }

    #[test]
    fn custom_rule_overrides_default_and_reset_restores_deny() {
        let mut p = FwPolicy::new();
        let d = pkt(PROTO_TCP, [10, 0, 2, 100], 22);
        assert!(!p.check(ZONE_DISP, 4, &d).allow);
        let idx = p
            .add(
                FwSrc::Zone(ZONE_DISP),
                true,
                PROTO_TCP,
                [10, 0, 2, 100],
                32,
                22,
            )
            .unwrap();
        assert_eq!(idx, p.len());
        assert!(p.check(ZONE_DISP, 4, &d).allow);
        // A different zone is still denied.
        assert!(!p.check(ZONE_WORK, 2, &d).allow);
        p.reset();
        assert!(!p.check(ZONE_DISP, 4, &d).allow);
    }

    #[test]
    fn dom_id_rule_matches_only_that_domain() {
        let mut p = FwPolicy::new();
        let d = pkt(PROTO_TCP, [203, 0, 113, 10], 22);
        p.add(FwSrc::Dom(7), true, PROTO_TCP, [203, 0, 113, 0], 24, 22)
            .unwrap();
        assert!(p.check(ZONE_DISP, 7, &d).allow);
        assert!(!p.check(ZONE_DISP, 8, &d).allow);
    }

    #[test]
    fn del_shifts_and_validates_index() {
        let mut p = FwPolicy::new();
        let before = p.len();
        let idx = p
            .add(
                FwSrc::Zone(ZONE_WORK),
                true,
                PROTO_TCP,
                [1, 2, 3, 4],
                32,
                25,
            )
            .unwrap();
        assert_eq!(p.len(), before + 1);
        p.del(idx).unwrap();
        assert_eq!(p.len(), before);
        assert!(p.del(before + 1).is_err());
        assert!(p.del(0).is_err());
    }

    #[test]
    fn parses_cidr_proto_zone_and_ethernet() {
        assert_eq!(parse_cidr("any"), Some(([0; 4], 0)));
        assert_eq!(parse_cidr("10.0.2.0/24"), Some(([10, 0, 2, 0], 24)));
        assert_eq!(parse_cidr("203.0.113.10"), Some(([203, 0, 113, 10], 32)));
        assert_eq!(parse_cidr("10.0.2.0/33"), None);
        assert_eq!(parse_proto("TCP"), Some(PROTO_TCP));
        assert_eq!(parse_proto("udp"), Some(PROTO_UDP));
        assert_eq!(parse_proto("any"), Some(PROTO_ANY));
        assert_eq!(parse_zone("DISP"), Some(ZONE_DISP));
        assert_eq!(parse_zone("vault"), Some(ZONE_VAULT));
        assert_eq!(parse_zone("GUI"), Some(ZONE_GUI));
        assert_eq!(parse_zone("bogus"), None);

        let mut f = [0u8; 14 + 20 + 4];
        f[12..14].copy_from_slice(&[0x08, 0x00]);
        let ip = &mut f[14..];
        ip[0] = 0x45;
        ip[9] = PROTO_TCP;
        ip[16..20].copy_from_slice(&[93, 184, 216, 34]);
        ip[22..24].copy_from_slice(&443u16.to_be_bytes());
        let parsed = FwPacket::from_ethernet(&f).unwrap();
        assert_eq!(parsed.dst, [93, 184, 216, 34]);
        assert_eq!(parsed.proto, PROTO_TCP);
        assert_eq!(parsed.port, 443);
    }

    #[test]
    fn audit_meta_round_trips() {
        let p = pkt(PROTO_TCP, [203, 0, 113, 10], 22);
        let meta = pack_audit_meta(ZONE_DISP, &p);
        let (zone, proto, dst, port) = unpack_audit_meta(meta);
        assert_eq!(zone, ZONE_DISP);
        assert_eq!(proto, PROTO_TCP);
        assert_eq!(dst, [203, 0, 113, 10]);
        assert_eq!(port, 22);
    }

    #[test]
    fn daily_driver_defaults_and_vault_airgap() {
        let p = FwPolicy::new();
        let ext = [93, 184, 216, 34];
        let lan = [192, 168, 1, 50];

        // GUI: allows external 8080/tcp and 123/udp, denies ICMP and all RFC1918.
        assert!(p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, ext, 8080)).allow);
        assert!(p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, ext, 123)).allow);
        assert!(!p.check(ZONE_GUI, 2, &pkt(PROTO_ICMP, ext, 0)).allow);
        assert!(!p.check(ZONE_GUI, 2, &pkt(PROTO_TCP, lan, 8080)).allow);
        assert!(!p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, lan, 123)).allow);

        // WORK / DEV: allow external 123/udp and ICMP, deny 8080/tcp and all RFC1918.
        for zone in [ZONE_WORK, ZONE_DEV] {
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, ext, 123)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_ICMP, ext, 0)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, ext, 8080)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_UDP, lan, 123)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_ICMP, lan, 0)).allow);
        }

        // DISP: keeps baseline 53/80/443 only (no 8080, 123, or ICMP).
        assert!(!p.check(ZONE_DISP, 2, &pkt(PROTO_TCP, ext, 8080)).allow);
        assert!(!p.check(ZONE_DISP, 2, &pkt(PROTO_UDP, ext, 123)).allow);
        assert!(!p.check(ZONE_DISP, 2, &pkt(PROTO_ICMP, ext, 0)).allow);

        // VAULT: strictly denied on everything.
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_TCP, ext, 8080)).allow);
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, ext, 123)).allow);
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_ICMP, ext, 0)).allow);

        assert_eq!(parse_proto("icmp"), Some(PROTO_ICMP));
        assert_eq!(proto_name(PROTO_ICMP), "icmp");
    }

    #[test]
    fn dynamic_leased_dns_allows_lan_dns_replaces_on_renewal_and_preserves_vault_airgap() {
        let mut p = FwPolicy::new();
        let base_len = p.len();

        // Add a custom rule to ensure lease updates preserve operator overrides.
        p.add(
            FwSrc::Zone(ZONE_WORK),
            true,
            PROTO_TCP,
            [203, 0, 113, 10],
            32,
            2222,
        )
        .unwrap();
        let with_custom = p.len();
        assert_eq!(with_custom, base_len + 1);

        // SLIRP 10.0.2.3 is already covered by 10.0.2.2/31: no dynamic rules added.
        assert_eq!(p.set_leased_dns([10, 0, 2, 3]), 0);
        assert_eq!(p.len(), with_custom);

        // Real-LAN DHCP lease returns RFC1918 DNS 192.168.1.1.
        let dns1 = [192, 168, 1, 1];
        assert_eq!(p.set_leased_dns(dns1), 8);
        assert_eq!(p.len(), with_custom + 8);

        for zone in [ZONE_GUI, ZONE_WORK, ZONE_DEV, ZONE_DISP] {
            // Leased DNS UDP/TCP 53 is allowed ahead of RFC1918 deny.
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, dns1, 53)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_TCP, dns1, 53)).allow);
            // Non-DNS ports on the leased DNS IP remain denied.
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dns1, 80)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dns1, 443)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dns1, 22)).allow);
            // Other RFC1918 IPs remain denied even on port 53.
            assert!(
                !p.check(zone, 2, &pkt(PROTO_UDP, [192, 168, 1, 2], 53))
                    .allow
            );
            assert!(!p.check(zone, 2, &pkt(PROTO_UDP, [10, 1, 2, 3], 53)).allow);
            assert!(
                !p.check(zone, 2, &pkt(PROTO_TCP, [172, 16, 0, 1], 443))
                    .allow
            );
        }

        // VAULT remains strictly denied on leased DNS and all other IPs/ports.
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, dns1, 53)).allow);
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_TCP, dns1, 53)).allow);
        assert!(
            !p.check(ZONE_VAULT, 2, &pkt(PROTO_TCP, [1, 1, 1, 1], 443))
                .allow
        );

        // Lease renewal / sys-net restart replaces old DNS without rule accumulation.
        let dns2 = [192, 168, 76, 3];
        assert_eq!(p.set_leased_dns(dns2), 8);
        assert_eq!(p.len(), with_custom + 8);
        // Repeating the same lease is idempotent (no duplicates).
        assert_eq!(p.set_leased_dns(dns2), 8);
        assert_eq!(p.len(), with_custom + 8);

        for zone in [ZONE_GUI, ZONE_WORK, ZONE_DEV, ZONE_DISP] {
            assert!(!p.check(zone, 2, &pkt(PROTO_UDP, dns1, 53)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dns1, 53)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, dns2, 53)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_TCP, dns2, 53)).allow);
            assert!(!p.check(zone, 2, &pkt(PROTO_TCP, dns2, 80)).allow);
        }
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, dns2, 53)).allow);
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_TCP, dns2, 53)).allow);
        // Operator custom rule survived lease updates.
        assert!(
            p.check(ZONE_WORK, 2, &pkt(PROTO_TCP, [203, 0, 113, 10], 2222))
                .allow
        );

        // Returning to SLIRP 10.0.2.3 removes the dynamic rules cleanly.
        assert_eq!(p.set_leased_dns([10, 0, 2, 3]), 0);
        assert_eq!(p.len(), with_custom);
        assert!(!p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, dns2, 53)).allow);
    }

    #[test]
    fn quic_udp_443_allowed_for_gui_and_disp_denied_for_vault_and_rfc1918() {
        let mut p = FwPolicy::new();
        let ext = [1, 1, 1, 1];
        let ext2 = [93, 184, 216, 34];

        // GUI and DISP allow external QUIC/HTTP/3 (UDP 443).
        for zone in [ZONE_GUI, ZONE_DISP] {
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, ext, 443)).allow);
            assert!(p.check(zone, 2, &pkt(PROTO_UDP, ext2, 443)).allow);
            // RFC1918 and link-local remain strictly denied even on UDP 443.
            for lan in [
                [10, 0, 2, 100],
                [10, 1, 2, 3],
                [172, 16, 0, 1],
                [192, 168, 1, 1],
                [169, 254, 169, 254],
            ] {
                assert!(!p.check(zone, 2, &pkt(PROTO_UDP, lan, 443)).allow);
            }
        }

        // VAULT strictly denies UDP 443 (and everything else), before and after DHCP DNS update.
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, ext, 443)).allow);
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_TCP, ext, 443)).allow);
        assert_eq!(p.set_leased_dns([192, 168, 1, 1]), 8);
        assert!(
            p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, [192, 168, 1, 1], 53))
                .allow
        );
        assert!(
            !p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, [192, 168, 1, 1], 443))
                .allow
        );
        assert!(p.check(ZONE_GUI, 2, &pkt(PROTO_UDP, ext, 443)).allow);
        assert!(!p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, ext, 443)).allow);
        assert!(
            !p.check(ZONE_VAULT, 2, &pkt(PROTO_UDP, [192, 168, 1, 1], 53))
                .allow
        );
    }
}
