//! The processes' sandboxes (requirements 3.3, 3.4, 3.6 and 3.7; decision
//! 52): every helper of the trusted core runs with only what it is for,
//! on every platform, by the platform's own means.
//!
//! - **macOS:** the trusted core starts each helper under a `sandbox-exec`
//!   profile that starts from "deny everything" (`macos`).
//! - **Windows:** the broker starts each helper in a job object, with the
//!   process mitigation policies, and in an `AppContainer` with no
//!   capabilities, the interface in a container of its own (decision 90,
//!   DEC-983), the network processes given their sockets by the broker
//!   (DEC-7502 items 6 and 8) (`windows`).
//! - **Linux:** each helper confines itself first thing: an empty network
//!   namespace for those without the network, Landlock and a seccomp
//!   system-call filter (`linux`).
//!
//! Every layer is required (decision 58: security is paramount, and is
//! never weakened or downgraded). A machine that cannot give a process
//! every layer its role names gets an error and no process, never a
//! process with less; there is no fallback and no switch to one.
//!
//! The two halves are [`spawn`], the parent's side, and [`apply`], a
//! process's own side; each is a no-op on the platforms where the other
//! does the work. The helpers receive everything over their pipes, so no
//! sandbox here has to let anything through on request: they only deny.
//!
//! The parent is the broker (decision 56, `broker`): the one unconfined
//! process, which starts the trusted core confined and every helper for
//! it, so that the core too is confined on every platform.

#![deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]

pub mod broker;
mod environment;
mod identity;
mod image;
pub mod instance;
#[cfg(target_os = "linux")]
mod linux;
mod machine;
#[cfg(target_os = "macos")]
mod macos;
mod process;
#[cfg(any(unix, windows))]
mod relay;
mod role;
mod spawn;
mod time;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

pub use environment::environment;
#[cfg(windows)]
pub use identity::opened_path;
pub use identity::{FileIdentity, file_identity, file_links};
pub use image::{SHARED_IMAGE_VARIABLE, SharedImage};
#[cfg(target_os = "linux")]
pub use linux::REFUSED_EXIT;
#[cfg(target_os = "linux")]
pub use linux::display;
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use linux::probe;
#[cfg(target_os = "linux")]
pub use linux::scheduling;
pub use machine::physical_memory;
#[cfg(target_os = "macos")]
pub use macos::realtime::own_time_constraint;

/// Gives the calling thread, the instrument process's render thread,
/// real-time precedence for a wake every `period`, where the platform lets
/// a confined process give it to itself (DEC-8106): a time-constraint
/// thread on macOS, the multimedia class scheduler's "Pro Audio" task on
/// Windows. On Linux the broker gives it, as it starts the process.
///
/// # Errors
/// When the system refuses.
#[cfg(any(target_os = "macos", windows))]
pub fn raise_render_thread(period: std::time::Duration) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    return macos::realtime::time_constraint(period);
    #[cfg(windows)]
    {
        let _ = period;
        windows::realtime::pro_audio()
    }
}
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub use macos::{probe, probe_command};
pub use process::{Input, MemoryStop, Output, Process};
pub use role::{
    DECODER_MEMORY_BYTES, DECODER_PICTURE_MEMORY_BYTES, PICTURE_ARGUMENT, Report, Role, SCRIPT_MEMORY_BYTES, SERVICE_MEMORY_BYTES, WEB_CLIENT_ARGUMENT,
    WEB_CLIENT_MEMORY_BYTES,
};
pub use spawn::{Spawn, apply, spawn, start_beside_helpers};
pub use time::{LocalTime, MAX_OFFSET, local_time, processor_time};
#[cfg(unix)]
pub use unix::wait_readable;
#[cfg(unix)]
pub use unix::{DESCRIPTORS_NEEDED, TERMINATION_SIGNALS, raise_descriptor_limit, termination_requests};
#[cfg(unix)]
pub use unix::{Opening, create_in, open_without_links, opened_path};
#[cfg(windows)]
pub use windows::{grant_packages_read, pointer_in_window, remove_containers};

/// On Windows, the security identifier of the fetcher's `AppContainer` as
/// text (`S-1-15-2-...`): a fetcher reaches this computer's own addresses
/// only once an administrator exempts that container from Windows'
/// loopback isolation, a command that names it (decision 78). Elsewhere,
/// and when Windows cannot derive it, none.
#[must_use]
pub fn fetcher_container() -> Option<String> {
    #[cfg(windows)]
    return windows::fetcher_container_sid().ok();
    #[cfg(not(windows))]
    None
}
