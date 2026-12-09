# Batch 20 reference — VirtIO-Net, User-Space Gateway (DHCP/ARP/ICMP) & Inter-VM Networking

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or `dom0` shell:
  HVOS_NET_PROBE_OK       (20.0) printed after a Linux microVM probes the modern PCI `virtio-net` device (`1af4:1041`), reads its deterministic domain MAC (`52:54:00:12:34:<dom_id>`), brings `eth0` UP, and exchanges raw Ethernet frames with `dom0` via `Hc::DomNetIo = 36`
  HVOS_NET_DHCP_PING_OK   (20.1) printed after `dom0`'s user-space gateway responds to guest DHCP discovery (`10.0.2.15` lease, gateway `10.0.2.2`, DNS `10.0.2.3`), ARP resolution for `10.0.2.2`, and ICMP Echo Request (`ping -c 2 10.0.2.2`) inside a Linux guest
  HVOS_NET_TCP_HTTP_OK    (20.2) printed after `dom0`'s user-space TCP/IP stack terminates an inbound TCP connection from the guest to `10.0.2.2:8080` (`HTTP/1.0 200 OK` / `HVOS_GW_HTTP_OK`), proving end-to-end TCP handshake, payload transfer, and FIN teardown over `virtio-net`
  HVOS_NET_INTERVM_OK     (20.3) printed after `vm-net-desktop` launches two networked microVMs (`domA` at `10.0.2.15` and `domB` at `10.0.2.16`) bridged through `dom0`'s virtual L2 switch, runs an HTTP/TCP responder on `domB:9000` queried by `domA`, and destroys both domains with zero leaked frames

## Architecture notes
- **Modern PCI `virtio-net` (`1af4:1041`, 20.0):** Implemented in `crates/virtio-modern/src/net.rs` with 2 queues (`0 = rxq`, `1 = txq`), `VIRTIO_NET_F_MAC` (`bit 5`) + `VIRTIO_NET_F_STATUS` (`bit 16`), 12-byte `virtio_net_hdr_v1` header stripping/prepending, and deterministic per-domain MAC `52:54:00:12:34:<dom_id>`. Exposed to `dom0` via `Hc::DomNetIo = 36` (`NET_TX_POP` / `NET_RX_PUSH` / `NET_STATS`).
- **User-Space Gateway Stack (`crates/virtio-modern/src/net_gw.rs`, 20.1–20.2):** Pure `no_std`, heap-free (`#[path]`-included in `dom0-rt`) Ethernet/ARP/IPv4/ICMP/UDP/DHCP + minimal single-connection TCP state machine answering `10.0.2.2` (`52:54:00:12:35:02` since 20.3; domain MACs are `52:54:00:12:34:<dom_id>` and dom ids start at 2):
  - **DHCP (`UDP 67/68`):** Assigns `10.0.2.<14 + slot>` (`/24`), router `10.0.2.2`, DNS `10.0.2.3`.
  - **ARP & ICMP:** Answers ARP `who-has 10.0.2.2` and ICMP Echo Request (`ping`).
  - **TCP (`10.0.2.2:8080`):** Completes 3-way handshake (`SYN`/`SYN-ACK`/`ACK`), responds to `GET /` with `HTTP/1.0 200 OK\r\nContent-Length: 16\r\n\r\nHVOS_GW_HTTP_OK\n`, and handles `FIN` cleanly.
- **Virtual L2 Switch & `vm-net-desktop` (20.3):** `dom0` maintains a 4-port MAC learning/forwarding table across active domains + the `10.0.2.2` gateway so two microVMs (`10.0.2.15` and `10.0.2.16`) can communicate directly over standard IPv4/TCP sockets.
  - Implementation: `NetSwitch` in `net_gw.rs` (per-port `NetGateway`, learned MAC table, flood/unicast/gateway/route rules, host unit tests); dom0's `NetFabric` pumps `Hc::DomNetIo` frames through it. `vm-net-desktop` (interactive: two networked `hvos-fbterm` panes until `Ctrl+Alt+Q`; `--self-test`: `domA` fetches `INTERVM_PONG` from `domB` `nc -l -p 9000`). See docs/DECISIONS.md (20.3).

## Commands (dom0> shell)
- `vm-net-probe` (20.0): boots the Linux microVM, `/bin/net-probe` exchanges raw AF_PACKET frames over `Hc::DomNetIo = 36`; prints `HVOS_NET_PROBE_OK`.
- `vm-net-ping` (20.1): guest `udhcpc` leases 10.0.2.15 from `NetGateway`, ARPs 10.0.2.2 and runs `ping -c 2 10.0.2.2`; dom0 needs a clean poweroff plus gateway counters (offer, ack, arp, 2 echo replies); prints `HVOS_NET_DHCP_PING_OK`.
- `vm-net-http` (20.2): guest `wget -q -O - http://10.0.2.2:8080/` must return `HVOS_GW_HTTP_OK`; dom0 also checks the SYN-ACK/HTTP/close counters; prints `HVOS_NET_TCP_HTTP_OK`.
- `vm-net-desktop [--self-test]` (20.3): two networked `term-rootfs.img` guests, `domA` (10.0.2.15, left) and `domB` (10.0.2.16, right), on the `NetSwitch` + `NetFabric`. `--self-test` runs `domB` `nc -l -p 9000` serving `INTERVM_PONG` and `domA` fetching it, then destroys both domains and prints `HVOS_NET_INTERVM_OK`.
- Test status: interactive `vm-net-desktop` (without `--self-test`) is only smoke-tested (it boots and both panes lease via DHCP); it has not been verified by a human. All other Batch 20 commands are covered by gates 20.0-20.3 and the 20.4 parallel regression (p200-p203, plus p190/p193).
- Host tests: `NetGateway` (10 tests) and `NetSwitch` (11 tests) live in `crates/virtio-modern/src/net_gw.rs`.
- Regression (20.4): `scripts/gate-20.4.sh` checks that NET/GUI_TERM/COMPOSITOR/VIRTIO/ABI/DOM0 mention Batch 20 and runs p190, p193, p200-p203 three at a time against one ISO.
- Uplink (21.1): `NetSwitch::enable_uplink(mac, gw_mac)` adds `PORT_UPLINK`; guest IPv4 to `GW_MAC` leaves via the host NIC with source MAC rewritten and `guest_ip -> (port, mac)` recorded, ARP for off-switch IPs is proxied with `GW_MAC`, replies are translated back. `vm-uplink-ping` (guest `hvos_uplink_ping=1`) pings `10.0.2.2` through it. Uplink off = behaviour above unchanged. See docs/UPLINK.md, docs/DECISIONS.md (21.1).

## Batch 21: host uplink (cards 21.0-21.3)
- Batch 21 adds an optional host uplink to the `NetSwitch`: `PORT_UPLINK` in `crates/virtio-modern/src/net_gw.rs` does L2 MAC-NAT (guest source MAC rewritten to the uplink NIC MAC, `guest_ip -> (port, mac)` table of 8 entries) plus proxy ARP (`GW_MAC`) for off-switch IPs. The uplink is a legacy `virtio-net` PCI NIC (`1af4:1000`) driven by the hypervisor (`crates/kernel/src/host_net.rs`) and reached from dom0 with `Hc::HostNetIo = 37`; QEMU provides it with `-netdev user,id=net0` plus a `guestfwd=tcp:...:80` host responder (`xtask/src/qemu.rs`).
- Commands: `host-net-probe`, `vm-uplink-ping`, `vm-uplink-http`, `vm-net-desktop [--self-test|--uplink-test]`. Interactive `vm-net-desktop` without flags is not verified by hand. Details: docs/UPLINK.md.
- Regression (21.4): `scripts/gate-21.4.sh` runs p201, p203, p210-p213 three at a time.

## Batch 24: Alpine networking, DNS & local `apk` repository
- `vm-alpine-dns-test` (24.1) and `vm-alpine-apk-test` (24.2) run Alpine's `udhcpc` with an `ifconfig`/`route` hook over `NetSwitch` + QEMU SLIRP uplink (`Hc::HostNetIo = 37`), resolving DNS via `10.0.2.3` and fetching `APKINDEX.tar.gz` + `hvos-hello-1.0.0-r0.apk` from `xtask/src/qemu.rs`'s `HttpResponder` at `10.0.2.100:80` (kept open for HTTP/1.1 over SLIRP's single persistent `guestfwd` chardev).
- `vm-alpine-desktop --self-test` (24.3) verifies both Alpine panes (`10.0.2.15` and `10.0.2.16`) over `NetSwitch` + SLIRP uplink and inter-VM TCP (`PING`/`INTERVM_PONG` on port `9000`).

## Batch 25: Outbound WAN TCP/TLS & upstream `apk` repositories
- `NetSwitch` L2 MAC-NAT preserves IPv4/TCP headers and checksums for arbitrary public WAN IPs (`uplink_forwards_wan_tcp_tls_preserving_ip_and_tcp_headers`), enabling Alpine `wget` + `/usr/bin/ssl_client` (`libssl.so.3`) to complete TLS 1.3 handshakes over QEMU SLIRP (`vm-alpine-https-test`, `vm-alpine-upstream-apk-test`).
