# ACPI, Legacy PIC, IOAPIC & Timer Calibration (Batch 12)

## Guest Physical Memory Map Additions
- `0x000E_0000..=0x000E_0FFF`: Guest ACPI tables (`RSDP`, `XSDT`, `FADT`, `MADT`), exposed via `BootParams.acpi_rsdp_addr = 0x000E_0000` and E820 `ACPI Reclaimable` (`type = 3`) over `0x000E_0000..0x000F_0000`.
- `0xFEC0_0000..=0xFEC0_0FFF`: Emulated 24-pin IOAPIC (`IOREGSEL` at `+0x00`, `IOWIN` at `+0x10`) trapped via `#NPF`.

## I/O Ports & CPUID
- `0x0020..=0x0021`, `0x00A0..=0x00A1`: Masked/ACK-able dual 8259A PIC stubs for Linux early IRQ initialization.
- `0x0042..=0x0043`, `0x0061`: PIT Channel 2 countdown + Port B speaker/gate status (`bit 5` OUT2 high on expiry) for TSC calibration.
- `CPUID 0x40000000` / `0x40000010`: Hypervisor max leaf (`0x40000001` with signature `HvosHvosHvos`) and TSC / LAPIC bus frequencies in kHz (`EAX = 2_500_000`, `EBX = 1_000_000`).
