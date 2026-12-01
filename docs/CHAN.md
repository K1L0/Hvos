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
- Operates over a single 4 KiB (`4096`-byte) shared page (`RING_PAGE_SIZE = 4096`):
  - Header (`64` bytes, cache-line aligned):
    - `magic: u32` (`0x4856_4348`, `"HVCH"`)
    - `capacity: u32` (`4096 - 64 = 4032` bytes)
    - `head: AtomicU32` (written only by consumer, read with `Acquire` by producer)
    - `tail: AtomicU32` (written only by producer, read with `Acquire` by consumer)
    - `_pad: [u32; 12]`
  - Payload ring buffer: `3968` or `4032` bytes (`DATA_CAP = 4096 - 64 = 4032`).
- **TOCTOU Safety:** Producer and consumer load `head` and `tail` once into local variables, mask/bound against `DATA_CAP`, and never trust shared-memory indices directly as slice offsets without bounds checks.
- **Bidirectional IPC over 1 page:** Split the 4 KiB grant page into two 2048-byte `Ring` halves:
  - Offset `0x000..0x800`: Request ring (`dom0` producer -> `domU` consumer, `DATA_CAP = 1984`).
  - Offset `0x800..0x1000`: Response ring (`domU` producer -> `dom0` consumer, `DATA_CAP = 1984`).

## 3. `dom0>` Commands & Gate Expectations (`7.3`–`7.4`)
- `vm-create echo-svc [name]`: creates a `domU` running the `echo-svc` payload, which offers a 4 KiB grant page at GPA `0x0008_0000` (`GrantOffer` with `GRANT_FLAG_WRITE`), reports its `grant_ref` via `ConsoleWrite` (`[echo-svc] grant_ref=<n>`), and loops reading requests from the request ring and writing `"echo: <msg>"` to the response ring.
- `chan-ping <id> <text>`: maps domain `<id>`'s grant page at `dom0` foreign GPA `0x0020_0000`, sends `<text>`, unpauses `<id>` for one service slice, reads the reply, unmaps `0x0020_0000`, and prints `chan-ping reply: echo: <text>`.
- Gate `7.4` runs `chan-ping 2 hello-ipc`, then immediately kills domain `2` while testing grant cleanup, and verifies `mem` reports the exact initial `free=` page count.
