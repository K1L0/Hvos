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
