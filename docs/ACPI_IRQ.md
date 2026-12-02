# ACPI, 8259 PIC, IOAPIC & Timer Calibration (Batch 12)
(Audited against crates/linux-boot/src/acpi.rs, crates/ioapic/src/lib.rs, crates/kernel/src/{cpuid,sched,uart16550}.rs.)

## Guest Physical Memory Map Additions
- `0x000E_0000..=0x000E_0FFF` (`ACPI_BLOB_BYTES` = 4096): guest ACPI tables built by `acpi::build_tables`. Exposed via `BootParams.acpi_rsdp_addr = 0x000E_0000` and E820 `ACPI Reclaimable` (`type = 3`) over `0x000E_0000..0x000F_0000` (`ACPI_REGION_BYTES` = 64 KiB). E820 stays at exactly 3 entries (RAM / ACPI / RAM), so the old reserved `0x9FC00..0x10_0000` entry is now a hole.
- Table layout inside the blob (OEM ID `HVOS  `, OEM table ID `HVOSVM  `, creator `HVOS`; all checksums valid):
  - `+0x000` RSDP, 36 bytes, revision 2 (`RSD PTR `), `xsdt_address` = `0x000E_0040`; checksum over the first 20 bytes plus the extended checksum over all 36.
  - `+0x040` XSDT (`XSDT`, rev 1, 52 bytes): two entries, FADT then MADT. No RSDT.
  - `+0x100` FADT (`FACP`, rev 3, 244 bytes): `SCI_INT` = 9, `PM_TMR_BLK` = `0x608` (`PM_TMR_PORT`), `PM_TMR_LEN` = 4, `IAPC_BOOT_ARCH` = legacy devices present, flags `WBINVD | PROC_C1`. No DSDT, no FACS, no reset register.
  - `+0x200` MADT (`APIC`, rev 3, 74 bytes): local APIC address `0xFEE0_0000`, flags `PCAT_COMPAT`; one Processor Local APIC (ACPI ID 0, APIC ID 0, enabled); one I/O APIC (ID 0, address `0xFEC0_0000`, GSI base 0); one Interrupt Source Override (bus 0, ISA IRQ 0 -> GSI 2, flags 0).
- `0xFEC0_0000..=0xFEC0_0FFF`: emulated 24-pin IOAPIC (`crates/ioapic`), outside guest RAM, so each access is an `#NPF` that `sched.rs::handle_ioapic_mmio` decodes (32-bit `mov` load/store/store-imm only, like the vLAPIC).
  - `IOREGSEL` at `+0x00` (low 8 bits kept), `IOWIN` at `+0x10`. Other offsets read 0 and ignore writes.
  - Registers reached through `IOREGSEL`: `0x00` ID (only bits 27:24 writable), `0x01` VER = `0x0017_0011` (version `0x11`, max redirection entry `0x17` = 23; read-only), `0x02` ARB, `0x10..=0x3F` redirection table (pin n at `0x10 + 2n` low / `0x11 + 2n` high dword, mask bit 16).
  - The IOAPIC only stores routing. `route_gsi(gsi)` returns the programmed vector (low 8 bits) when the pin is unmasked, else `None`. There is no EOI register or remote-IRR logic. Only two sources consult it: PIT channel 0 (GSI 2, below) and COM1 (GSI 4, docs/LINUX_GUEST.md).

## I/O Ports
- `0x0020..=0x0021` (master) and `0x00A0..=0x00A1` (slave): `Pic8259` in `crates/ioapic`, an ICW1..ICW4 / OCW1 (IMR) / OCW2 (EOI) state machine. Reset IMR is `0xFF`; ICW2 sets the vector base (Linux programs `0x20` / `0x28`); IMR reads back what was written. The PIC does not raise interrupts itself; it only supplies the vector base and mask for IRQ 0 when the IOAPIC route for GSI 2 is masked.
- `0x0040..=0x0043`, `0x0061`, `0x0070..=0x0071`, `0x0080` go to `PitCh2` (`cpuid.rs`); unmodelled ports in this set read 0 and ignore writes. Other unclaimed ports float high (reads return all ones).
- PIT channel 2 / port `0x61` (TSC calibration): armed by a mode command on `0x43` (channel 2, access lo / hi / lo+hi) plus reload bytes on `0x42`; reload 0 means `0x1_0000`. The counter only runs while port `0x61` bit 0 (gate) is set. It is not time based: each guest read of `0x61` or `0x42` removes `PIT_STEP` = 256 counts, and at zero `OUT2` goes high. A latch command (`0x43`, access bits 0) freezes the count for the next `0x42` reads. Port `0x61` writes keep bits 0..1; reads return `bits 0..1 | refresh toggle (bit 4, flips per read) | OUT2 (bit 5)`.
- PIT channel 0 (system tick): `0x40` reload (lo, hi or lo+hi per the channel 0 command on `0x43`); the first load starts the tick, reload 0 means `0x1_0000`. It is TSC-timed: period = `reload * TSC_KHZ * 1000 / 1_193_182` host TSC cycles (`ch0_period_tsc`). `sched.rs::pit0_tick` raises IRQ 0 once that many cycles have elapsed (phase kept; if the guest is more than 4 periods late the schedule resyncs), and only while no vIRQ is pending. Routing: IOAPIC GSI 2 if its redirection entry is unmasked (that vector), else the master PIC vector base if IMR bit 0 is clear, else the tick is dropped.
- The 16 ms host LAPIC tick is slower than a Linux guest's HZ, so the first channel 0 programming makes `sched.rs` shorten the host tick to `INITIAL_COUNT / 32` (`arch_x86_64::lapic::set_initial_count`); the next `lapic::init` restores the default.
- `0x0608` (`PM_TMR_PORT`, ACPI PM timer, read-only): free-running 24-bit counter at 3.579545 MHz (`PM_TMR_HZ`) derived from the host TSC as `tsc * 3_579_545 / (TSC_KHZ * 1000)`, masked to `0xFF_FFFF`. 1/2/4-byte reads return the low bytes; writes are ignored.
- The vLAPIC timer (`0xFEE0_0000`, docs/VLAPIC_MSR.md) is also TSC-timed: `vlapic_sync` converts elapsed host TSC into timer counts (shifted by the divide configuration) before each vLAPIC access and VM entry.

## CPUID
- `CPUID 0x4000_0000`: unchanged (`EAX = 0x4000_0001`, signature `HvosHvosHvos`; kept so gate-8.4 still matches `sig=HvosHvosHvos max=0x40000001`). `0x4000_0001`: `EAX` = `HV#1`.
- `CPUID 0x4000_0010` (timing, `cpuid.rs`): `EAX = TSC_KHZ = 2_500_000` (2.5 GHz virtual TSC), `EBX = APIC_BUS_KHZ = 1_000_000` (1.0 GHz LAPIC bus), `ECX = EDX = 0`. The same `TSC_KHZ` drives PIT channel 0 and the PM timer, so all guest time sources agree. Other leaves in `0x4000_0002..=0x4FFF_FFFF` read 0.
- Leaf 1: `ECX` bit 31 (hypervisor) set; VMX (bit 5) cleared; TSC-deadline (bit 24) masked, so guests use the MMIO vLAPIC timer; XSAVE/OSXSAVE/AVX/F16C/FMA (bits 26..29, 12) cleared. Leaf 0 max is clamped to `0x0D`.
