# Batch 21 reference — Host Uplink NIC (`virtio-net-pci`), `NetSwitch` Uplink & Outbound Internet

## Frozen markers
Every gate checks for fixed marker strings printed to ttyS0 by the guest or `dom0` shell:
  HVOS_UPLINK_NIC_OK      (21.0) printed after `dom0` initializes the host-facing PCI `virtio-net` uplink device (`1af4:1000` / `0x1041` attached via QEMU `-netdev user,id=net0 -device virtio-net-pci,netdev=net0`), reads its hardware MAC, and exchanges a DHCP/ARP frame with QEMU's host SLIRP gateway (`10.0.2.2`) via `Hc::HostNetIo = 37`
  HVOS_UPLINK_PING_OK     (21.1) printed after `NetSwitch` forwards guest (`10.0.2.15`) non-local traffic onto the host uplink (with L2 MAC-NAT / ARP proxy so QEMU SLIRP accepts frames from the uplink NIC's MAC and routes replies back to `domA`) and a Linux guest pings QEMU's upstream DNS/gateway (`10.0.2.3` / `10.0.2.2`) with `0% packet loss`
  HVOS_UPLINK_HTTP_OK     (21.2) printed after a Linux guest fetches an HTTP response (`HVOS_HOST_HTTP_OK`) from a host-side TCP/HTTP endpoint (`10.0.2.2:<port>` served by QEMU SLIRP / `xtask test-qemu` hostforward or guestfwd) over `virtio-net` -> `NetSwitch` -> host `virtio-net-pci` uplink
  HVOS_UPLINK_DESKTOP_OK  (21.3) printed after `vm-net-desktop --uplink-test` runs two networked containers (`domA` `10.0.2.15` and `domB` `10.0.2.16`) simultaneously, verifying both direct inter-VM TCP (`domA` <-> `domB:9000`) and concurrent outbound uplink HTTP/ping without interference or leaked frames

## Architecture notes
- **Host-Facing `virtio-net` PCI Driver (`crates/kernel/src/host_net.rs`, 21.0):** Discovers the QEMU-provided PCI `virtio-net` device (`vendor 0x1af4`, `device 0x1000` legacy or `0x1041` modern) on bus 0, initializes `rxq` (queue 0) and `txq` (queue 1) using DMA-safe physical pages, reads the device MAC from BAR0/MMIO config, and exposes `Hc::HostNetIo = 37` (`HOST_NET_INFO = 0`, `HOST_NET_TX = 1`, `HOST_NET_RX = 2`) to `dom0`.
- **QEMU User-Net Uplink (`xtask/src/qemu.rs`, 21.0):** `xtask test-qemu` attaches `-netdev user,id=net0` + `-device virtio-net-pci,netdev=net0,disable-modern=on` (or modern, matching the kernel driver) so `dom0` has an isolated host uplink without requiring root or host TAP bridges.
- **`NetSwitch` Uplink Port & L2 MAC-NAT (`crates/virtio-modern/src/net_gw.rs`, 21.1):** Adds an uplink port (`PORT_UPLINK`) to `NetSwitch`. Because QEMU SLIRP only learns one guest MAC per `-netdev user` NIC, `NetSwitch` rewrites source MACs of guest frames exiting to `PORT_UPLINK` to the uplink NIC's MAC (recording `(guest_ip -> guest_mac, port)` in a small ARP/NAT table) and rewrites destination MACs on ingress replies back to the owning `DomU`, while keeping `10.0.2.2:8080` local gateway intercept intact when no external route is requested.

21.1 status: implemented. `vm-uplink-ping` prints `HVOS_UPLINK_PING_OK` (guest `ping -c 2 10.0.2.2`, 0% loss) over `NetSwitch` proxy ARP + L2 MAC-NAT and `Hc::HostNetIo`; gate `scripts/gate-21.1.sh`.
