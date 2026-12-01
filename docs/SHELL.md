# Batch 4 reference: the control shell
Goal: type commands on the serial console and manage domains. The shell lives INSIDE the hypervisor for now
(not yet a dom0 guest). The `hvsh` crate has no kernel dependencies, so it can move into a dom0 guest later.

## Build modes
- Default build: unchanged. Boots, runs Phase 1 to 3, exits QEMU. All Batch 0 to 3 gates use it.
- `--features shell`: after Phase 3 completes, run the interactive shell instead of exiting. `quit` exits QEMU (isa-debug-exit 0x10).
- `--features selftest-echo` (card 4.1): a raw serial echo test, runs after "[hvos] Phase 1 complete" and before Phase 2.
- `cargo xtask shell` builds with `--features shell`, builds the ISO, and runs QEMU interactively (KVM when /dev/kvm is usable).

## Serial input
- COM1 0x3F8: line status register at +5, bit 0 = data ready, receive buffer at +0. Poll it (no interrupts yet).
- Terminals send Enter as '\r'; the line editor accepts '\r', '\n' and "\r\n".
- Output uses the existing serial_print!/serial_println! ("\n" becomes "\r\n").

## Scripted input in tests
- `cargo xtask test-qemu --input '<text>'`: writes the text to target/qemu-test/<name>.in and gives QEMU
  `-chardev file,id=ser0,path=<log>,input-path=<in>` and `-serial chardev:ser0` (QEMU >= 8.1; not available on Windows hosts).
- Escapes understood in <text>: \r, \n, \\ . Every script MUST start with three \r: bytes arriving before the kernel
  initializes the UART are dropped, and the shell ignores empty lines.
- Bytes are fed as the guest drains the UART (16-byte FIFO); the file is not consumed faster than the kernel reads it.
- Gates use `expect_after_prompt <log> <string>...` from scripts/lib.sh (ordered, only after the first "hvos> ").

## Shell behavior
- Prompt is exactly "hvos> ". Builtins: help, echo, quit (alias exit). Backend commands come from Backend::commands().
- `quit` prints "bye" then exits QEMU.
- Output formats that gates depend on (print EXACTLY these):
    sys-info:
      hvos    : 0.1
      cpu     : <CPU brand string>
      svm     : nrips=<bool> npt=<bool> asids=<n>
      frames  : <free> free of <total>
    mem:                       mem: free=<free frames> total=<total frames>
    vm-create <hello|npf> [name]:   created domain <id> (<name>) payload=<payload>
    vm-list:                   header line "ID NAME STATE PAYLOAD", then one line per domain "<id> <name> <state> <payload>";
                               "no domains" when empty. States: ready, halted, died.
    vm-run [id]:               runs ready domains (all, or the given id) with the Batch 3 cooperative scheduler, printing the
                               guest output "[hc] (d<id>) hello tick N" and "[hvos] scheduler: all domains finished";
                               "nothing to run" if none is ready.
    vm-kill <id>:              killed domain <id>     (unknown id: error "no such domain")
- Domain ids start at 1 and are never reused within a boot. Default name is "d<id>". At most 8 live domains.
- Payloads: hello = payloads::hello() (three ticks, yields), npf = payloads::npf() (dies with a nested page fault).
- vm-* commands need nested paging. Without it (plain QEMU) they fail with error "nested paging unavailable (use KVM)".
- A guest that never yields hangs the shell (no preemption yet). The provided payloads all yield or die.

## Memory accounting (card 4.4)
- Every host frame allocated for a domain (guest RAM, NPT tables, VMCB, host-save page, IOPM, MSRPM) must be recorded and
  freed by vm-kill. `mem` must report the same free-frame count before create and after kill.

## Log hygiene (earlier gates still run these code paths)
- New log lines never contain the substrings "UNHANDLED", "KERNEL PANIC" or "[exc] #".
- Existing Phase 1 to 3 behavior, log lines and gates must not change in the default build.
- Single CPU: global state may use a Mutex wrapper with `unsafe impl Send` and a SAFETY comment.

## Try it
Needs /dev/kvm for the vm-* commands. Start the shell:

    cargo xtask shell

Example session (type each line at the "hvos> " prompt):

    help
    sys-info
    mem
    vm-create hello
    vm-create hello web
    vm-list
    vm-run
    vm-kill 1
    quit

`mem` should report the same free-frame count before vm-create and after vm-kill.
