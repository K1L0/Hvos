# Cross-Domain Grant Tables & SPSC Ring Channels (`hvchan`)

## 1. Grant Table Hypercalls (`crates/hv-abi`)
- `Hc::GrantOffer = 22`: `(rdi = gpa, rsi = flags) -> grant_ref (u64)`
  - `gpa` must be 4 KiB-aligned (`gpa & 0xFFF == 0`) and lie within the caller's owned RAM extents (`dom.extents`).
  - `flags`: `GRANT_FLAG_WRITE = 1 << 0` (if unset, foreign mapping is read-only `npt::Perm::R`; if set, `npt::Perm::RW`).
  - Allocates a monotonically increasing non-zero `grant_ref` owned by the calling domain.
- `Hc::GrantMap = 23`: `(rdi = req_gpa, rsi = 0) -> 0`
  - Reads `GrantMapReq` (`#[repr(C)]`: `owner_domid: u32`, `grant_ref: u32`, `local_gpa: u64`) from the caller's memory.
  - Validates that `owner_domid` exists, owns `grant_ref`, and has not revoked it; validates `local_gpa` is 4 KiB-aligned, outside the caller's own RAM extents (`!dom.extents.contains(local_gpa, 4096)`), and not already mapped in the caller's NPT.
  - Translates `owner`'s `gpa` to its host physical address (`hpa`) and maps `local_gpa -> hpa` into the caller's NPT with `Perm::RW` (if `GRANT_FLAG_WRITE` is set) or `Perm::R`, then sets `OFF_TLB_CTL = 1` on the caller's VMCB.
- `Hc::GrantUnmap = 24`: `(rdi = local_gpa, rsi = 0) -> 0`
  - Unmaps a foreign grant page previously mapped at `local_gpa` in the caller's NPT, decrements the grant's active map count, and flushes the caller's VMCB TLB (`OFF_TLB_CTL = 1`).
- `Hc::GrantRevoke = 25`: `(rdi = grant_ref, rsi = 0) -> 0`
  - Marks `grant_ref` (owned by caller) as revoked so future `GrantMap` calls fail with `Errno::NoEnt`. If currently mapped (`map_count > 0`), returns `Errno::Busy` until unmapped (or force-unmaps on `DomDestroy`).
- **Domain Teardown Safety (`DomDestroy`):**
  - Before freeing a victim domain's host frames (`victim.destroy()`), the hypervisor force-unmaps every active foreign mapping pointing to `victim`'s grants from every live domain's NPT (setting `OFF_TLB_CTL = 1` on those domains) and removes any foreign mappings `victim` itself held.

## 2. SPSC Ring Channel (`crates/hvchan`)
- A channel is one 4 KiB grant page (`PAGE_SIZE = 4096`) holding two rings of `HALF_SIZE = 2048` bytes each. Each ring is:
  - Header (`HEADER_SIZE = 64` bytes, `RingHeader`, `repr(C)`):
    - `magic: u32` at +0 (`0x4856_4348`, "HVCH")
    - `cap: u32` at +4 (data capacity, `DATA_CAP = 2048 - 64 = 1984`)
    - `head: AtomicU32` at +8 (written only by the consumer)
    - `tail: AtomicU32` at +12 (written only by the producer)
    - `_pad: [u32; 12]` (to 64 bytes)
  - Data area: `DATA_CAP = 1984` bytes. Messages are framed with a 2-byte little-endian length prefix; a message must fit in the ring (`MsgTooLarge` otherwise, `Full` when no space, `Corrupt` on bad indices/framing).
- **TOCTOU Safety:** head/tail are loaded once into locals and bounds-checked against `DATA_CAP`; the peer-writable `magic`/`cap` are re-validated before use.
- **Bidirectional IPC over 1 page** (`Channel::from_page`):
  - Offset `0x000..0x800`: request ring (`dom0` producer -> `domU` consumer).
  - Offset `0x800..0x1000`: response ring (`domU` producer -> `dom0` consumer).
  - echo-svc initialises both headers itself (magic, cap=1984, head=0, tail=0) before `GrantOffer`.

## 3. `dom0>` Commands & Gate Expectations (`7.3`–`7.4`)
- `vm-create echo-svc [name]`: creates a `domU` running the `echo-svc` payload, which offers a 4 KiB grant page at GPA `0x0008_0000` (`GrantOffer` with `GRANT_FLAG_WRITE`), reports its `grant_ref` via `ConsoleWrite` (`[echo-svc] grant_ref=<n>`), and loops reading requests from the request ring and writing `"echo: <msg>"` to the response ring.
- `chan-ping <id> <text>`: maps domain `<id>`'s grant page at `dom0` foreign GPA `0x0200_0000` (`FOREIGN_GPA`, just above dom0's 32 MiB RAM), sends `<text>`, unpauses `<id>` for one service slice, reads the reply, unmaps `0x0200_0000`, and prints `chan-ping reply: echo: <text>`.
- Gate `7.4` runs `chan-ping 2 hello-ipc`, then immediately kills domain `2` while testing grant cleanup, and verifies `mem` reports the exact initial `free=` page count.
