# ABI (single source of truth)
## Hypercalls
VMMCALL at CPL 0: RAX = number; RDI, RSI, RDX, R10, R8 = arguments; RAX = result.
CPL != 0 injects #GP(0) without advancing RIP (not yet automatically tested).
Results are nonnegative values or negative errno; unknown negative results decode as Inval.
ABI_VERSION = 1, HV_VERSION = 1. Version word = (ABI << 16) | HV; HV occupies 16 bits.

| Number | Name |
|---|---|
| 0 | Version |
| 1 | ConsoleWrite |
| 2 | ConsoleRead |
| 3 | SchedYield |
| 4 | SysInfo |
| 16 | DomCreate |
| 17 | DomBuild |
| 18 | DomUnpause |
| 19 | DomPause |
| 20 | DomDestroy |
| 21 | DomList |
| 22 | GrantOffer |
| 23 | GrantMap |
| 24 | GrantUnmap |
| 25 | GrantRevoke |
| 31 | Shutdown |

Errno: Perm=-1, NoEnt=-2, NoMem=-12, Fault=-14, Busy=-16, Exist=-17, Inval=-22, NoSys=-38.
Reserved numbers decode to None; defining a number does not imply its handler is implemented.

## Structs
All structures use repr(C), little-endian integer fields and 8-byte alignment on x86_64.
Offsets below are bytes; buffers in calls are guest-physical addresses, never host pointers.

| Structure | Size | Fields in order (offset:type) |
|---|---|---|
| SysInfo | 104 | abi 0:u32, hv_version 4:u32, nr_cpus 8:u32, nr_domains 12:u32, total_pages 16:u64, pool_free_pages 24:u64, tsc_khz 32:u64, vendor 40:[u8;12], _pad 52:u32, brand 56:[u8;48] |
| DomInfo | 48 | id 0:u32, state 4:u32, flags 8:u32, nr_vcpus 12:u32, mem_pages 16:u64, cpu_time_ns 24:u64, name 32:[u8;16] |
| DomCreate | 40 | abi 0:u32, flags 4:u32, mem_pages 8:u64, nr_vcpus 16:u32, _pad 20:u32, name 24:[u8;16] |
| GrantMapReq | 16 | owner_domid 0:u32, grant_ref 4:u32, local_gpa 8:u64 |
| DomBuild | 32 | domid 0:u32, kind 4:u32, src_gpa 8:u64, src_len 16:u64, load_gpa 24:u64 |

ImageKind (u32): Elf64=0, Flat=1. DomState (u32): Created=0, Running=1, Paused=2, Dying=3.
Padding must be initialized before copying a structure to a guest.
## GPA map
Batch 3 guest layout (all guests; NPT maps only GPA 0..1 MiB, 256 contiguous host frames):
- 0x0000_1000: guest code (payload entry).
- 0x0000_2000..0x0008_0000: guest page-table pool (bump allocated; PML4 root = 0x2000).
- 0x000F_0000: stack top (unused by payloads).
- Guest page tables identity-map VA 0..1 GiB with 2 MiB pages.
- Anything outside 0..1 MiB (e.g. 0x1000_0000) is a nested page fault, info2 = faulting GPA.
dom0 layout (`--features dom0`; 512 contiguous host frames, GPA 0..0x0020_0000 = 2 MiB):
- 0x0001_0000: ELF load base (dom0-rt segments).
- 0x0018_0000: stack top.
- 0x0019_0000: hypercall/image staging buffer (child guest images for DomBuild).
- Guest page tables identity-map VA 0..1 GiB with 2 MiB pages.
Test-only hypercall 0x7f00 "report": prints "[hc] report 0x{rdi:x}" and returns; not part of hv-abi.
## Preemption (Batch 6)
- The host LAPIC timer (vector 0x20, periodic) runs while a guest executes. Guest VMCBs set INTR intercept and V_INTR_MASKING, so a physical timer interrupt causes VMEXIT code 0x60 (EXIT_INTR). The interrupt is not injected into the guest.
- The scheduler treats EXIT_INTR as a yield: the active domain stays Ready and the next runnable domain gets the CPU. A guest that never yields (e.g. `spin`) can no longer hang the system.
- `DomUnpause` runs the child for a bounded number of preemption slices (UNPAUSE_PREEMPT_BUDGET = 16). If the child halts or dies first, the call returns 0 with the domain finished. If the budget runs out, the call also returns 0, the child stays Ready/Paused, and the caller may `DomDestroy` it. Plain SchedYield exits do not consume the budget.
## Grants (Batch 7)
- GrantOffer(rdi=gpa, rsi=flags) -> grant_ref (nonzero, unique per boot). gpa must be 4 KiB aligned and inside the caller's RAM. GRANT_FLAG_WRITE = 1<<0 (grantee maps RW; otherwise R). Other flag bits -> Inval; unmapped gpa -> Fault; table full -> NoMem.
- GrantMap(rdi=GPA of a GrantMapReq) -> 0. local_gpa must be 4 KiB aligned and OUTSIDE the caller's RAM, and not already mapped (Exist). Unknown or revoked grant -> NoEnt; own grant or bad alignment/range -> Inval.
- GrantUnmap(rdi=local_gpa) -> 0. Only mappings made by GrantMap; otherwise NoEnt. Frees empty NPT tables that the map created.
- GrantRevoke(rdi=grant_ref) -> 0. Owner only (else NoEnt). New maps fail at once; returns Busy while the grant is still mapped (the revoked flag stays set).
- Teardown: DomDestroy first removes every mapping of the victim's grants from other domains' NPTs (TLB flushed) and every mapping the victim held, then frees the victim's frames. mem free-frame count returns to its initial value.
- Grant hypercalls are available to every domain (not privileged-only). Channel layout: see docs/CHAN.md.
## hvgui protocol
