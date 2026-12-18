//! Limine boot-protocol requests.
//!
//! The statics are placed in the `.requests` section (bounded by the start/end
//! markers) so Limine can find and fill them in before jumping to `_start`.

use limine::request::{
    ExecutableCmdlineRequest, ExecutableFileRequest, FramebufferRequest, HhdmRequest,
    MemmapRequest, RsdpRequest,
};
use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};

/// Request base revision 6 (the crate's `MAX_SUPPORTED`).
#[used]
#[unsafe(link_section = ".requests")]
pub static BASE_REVISION: BaseRevision = BaseRevision::new();

/// Request a 256 KiB boot stack (Limine's default is 64 KiB): since card 24.0 the 64 MiB-disk
/// dirty bitset makes `Domain` 8 KiB larger, and the Phase 3 stages hold several on the stack.
#[used]
#[unsafe(link_section = ".requests")]
pub static STACK_SIZE: limine::request::StackSizeRequest =
    limine::request::StackSizeRequest::new(256 * 1024);

/// Request the Higher-Half Direct Map offset.
#[used]
#[unsafe(link_section = ".requests")]
pub static HHDM: HhdmRequest = HhdmRequest::new();

/// Request the physical memory map.
#[used]
#[unsafe(link_section = ".requests")]
pub static MEMMAP: MemmapRequest = MemmapRequest::new();

/// Request the ACPI RSDP address.
///
/// NOTE: For base revision 3 only, the response is a physical address; other
/// revisions use a virtual (HHDM) address. `acpi::list_tables` handles both.
#[used]
#[unsafe(link_section = ".requests")]
pub static RSDP: RsdpRequest = RsdpRequest::new();

/// Request the Limine module list (the `dom0` ELF).
#[cfg(feature = "dom0")]
#[used]
#[unsafe(link_section = ".requests")]
pub static MODULES: limine::request::ModulesRequest = limine::request::ModulesRequest::new();

/// Request the host framebuffer (the target of virtio-gpu scanout flushes).
#[used]
#[unsafe(link_section = ".requests")]
pub static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();

/// Request the kernel command line supplied by `limine.conf` (`cmdline:`).
#[used]
#[unsafe(link_section = ".requests")]
pub static EXECUTABLE_CMDLINE: ExecutableCmdlineRequest = ExecutableCmdlineRequest::new();

/// Request the loaded executable file descriptor (fallback source for `cmdline()`).
#[used]
#[unsafe(link_section = ".requests")]
pub static EXECUTABLE_FILE: ExecutableFileRequest = ExecutableFileRequest::new();

/// Return the Limine kernel command line string, or `""` if none was provided.
pub fn cmdline() -> &'static str {
    if let Some(resp) = EXECUTABLE_CMDLINE.response() {
        return resp.cmdline();
    }
    if let Some(resp) = EXECUTABLE_FILE.response() {
        return resp.executable_file().cmdline();
    }
    ""
}

/// Parse bare-metal safety flags from the Limine kernel command line.
pub fn boot_flags() -> hv_abi::boot_policy::BootFlags {
    hv_abi::boot_policy::BootFlags::parse(cmdline())
}

/// Limine must ignore requests before this marker.
#[used]
#[unsafe(link_section = ".requests_start_marker")]
pub static REQUESTS_START_MARKER: RequestsStartMarker = RequestsStartMarker::new();

/// Limine must ignore requests after this marker.
#[used]
#[unsafe(link_section = ".requests_end_marker")]
pub static REQUESTS_END_MARKER: RequestsEndMarker = RequestsEndMarker::new();
