# Batch 5 reference: ELF64 loader, domain hypercalls, and `dom0-rt`
Goal: promote the control plane out of ring-0 hypervisor code into a privileged `dom0-rt` guest loaded as a Limine module.

## Build modes
- Default build: unchanged. Boots, runs Phase 1 to 3, exits QEMU. All Batch 0 to 4 gates stay green.
- `--features shell`: unchanged from Batch 4 (in-hypervisor serial shell).
- `--features selftest-cpl` (card 5.1): runs a ring-3 user-mode guest payload that executes `VMMCALL` and verifies `#GP(0)` injection.
- `--features dom0` (card 5.4): after Phase 3 completes, loads `boot/dom0.elf` from the Limine module list into Domain 1 (`dom0`, privileged) and runs the scheduler until `dom0` issues `Hc::Shutdown`.

## Privilege model
- Domain 1 when booted under `--features dom0` is `dom0` (`privileged = true`).
- Unprivileged domains (`privileged = false`, such as `domU` guests spawned by `dom0`) receive `Errno::Perm` (-1) on `DomCreate`, `DomBuild`, `DomUnpause`, `DomPause`, `DomDestroy`, `DomList`, and `Shutdown`.
- Both `dom0` and `domU` may call `Version`, `ConsoleWrite`, `ConsoleRead`, `SchedYield`, and `SysInfo`.
- Any `VMMCALL` executed with guest `CPL != 0` injects `#GP(0)` (`event_inj(13, EVT_EXCEPTION, Some(0))`) without advancing `RIP`.

## `dom0-rt` memory map & Limine module
- `xtask iso` builds `crates/dom0-rt` (`x86_64-unknown-none`, release) and copies the resulting ELF binary to `iso_root/boot/dom0.elf` alongside a `module_path: boot():/boot/dom0.elf` entry in `limine.conf`.
- `dom0` is allocated 2 MiB (512 contiguous host frames, GPA `0..0x0020_0000`) so it has room for its ELF segments (`0x0001_0000`+), stack (`0x0018_0000`), and staging buffer (`0x0019_0000`) for child guest images.
- `dom0` sets up its own 4-level page tables identity-mapping `0..1 GiB` (2 MiB pages) before paging or runs with paging enabled using its mapped RAM.

## Exact log strings required by Batch 5 gates
- Card 5.1 (`--features selftest-cpl`):
  - `[svm] guest exception vec=13` (or `[sched] d1 died: exception vec=13`)
  - `[hvos] cpl selftest ok`
- Card 5.3 / 5.4 (`--features dom0`):
  - `[hvos] dom0 module found (`
  - `[hc] (d1) [dom0] online abi=1 hv=1`
  - `[hc] (d1) [dom0] sysinfo cpus=`
  - `[hc] (d1) [dom0] spawned dom2`
  - `[hc] (d2) hello tick 0`
  - `[hc] (d2) hello tick 2`
  - `[hc] (d1) [dom0] destroyed dom2`
  - `[hvos] dom0 shutdown`

## Log hygiene
- New log lines must never contain `"UNHANDLED"`, `"KERNEL PANIC"`, or `"[exc] #"`.
- Default build and `--features shell` behavior must not change.
