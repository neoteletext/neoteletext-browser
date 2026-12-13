//! Waiting until a pipe has something to read, for no longer than a time
//! given to the microsecond: the sound helper's audio thread waits on its
//! instrument process's answers itself, with no reader thread between
//! them, and until no later than the device needs its samples (TODO-8086).
//! `poll(2)` takes its time in whole milliseconds, a third of a device
//! buffer of 256 frames, so Linux waits with `ppoll(2)`, to the
//! nanosecond, and macOS, which has no `ppoll`, with `select(2)`, to the
//! microsecond.

#![expect(unsafe_code, reason = "ppoll(2) and select(2), which the standard library does not offer (requirement 10.12)")]

use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd};
use std::time::Duration;

/// Waits until `pipe` has something to read, or its writer has closed it,
/// for `timeout` at most: whether it has (a read then returns at once,
/// with bytes or with the end), or `false` when the time passed or a
/// signal came first, which the caller's own deadline answers.
///
/// # Errors
/// When the system cannot wait on the descriptor.
pub fn wait_readable(pipe: BorrowedFd<'_>, timeout: Duration) -> io::Result<bool> {
    let ready = platform_wait(pipe.as_raw_fd(), timeout);
    match ready {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(false),
        other => other,
    }
}

#[cfg(target_os = "linux")]
fn platform_wait(descriptor: libc::c_int, timeout: Duration) -> io::Result<bool> {
    let mut entry = libc::pollfd { fd: descriptor, events: libc::POLLIN, revents: 0 };
    #[cfg_attr(
        target_pointer_width = "64",
        expect(clippy::unnecessary_fallible_conversions, reason = "a 32-bit Linux's c_long is 32 bits, which does not hold every u32")
    )]
    let nanoseconds = libc::c_long::try_from(timeout.subsec_nanos()).unwrap_or(0);
    let time = libc::timespec { tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX), tv_nsec: nanoseconds };
    // SAFETY: one pollfd and one timespec, live locals for the call, and no
    // signal mask (a null mask leaves the thread's own).
    let result = unsafe { libc::ppoll(&raw mut entry, 1, &raw const time, std::ptr::null()) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    // Readable, ended (`POLLHUP`) or failed (`POLLERR`, `POLLNVAL`): a read
    // says which.
    Ok(result > 0)
}

#[cfg(target_os = "macos")]
fn platform_wait(descriptor: libc::c_int, timeout: Duration) -> io::Result<bool> {
    /// Nanoseconds in a microsecond, for `select`'s time.
    const NANOSECONDS_PER_MICROSECOND: u128 = 1_000;
    /// Microseconds in a second.
    const MICROSECONDS_PER_SECOND: u128 = 1_000_000;
    // `select` sees only descriptors below `FD_SETSIZE`; the browser's
    // processes hold a few dozen.
    if usize::try_from(descriptor).ok().is_none_or(|descriptor| descriptor >= libc::FD_SETSIZE) {
        return Err(io::Error::other("a descriptor past what select can watch"));
    }
    // Rounded up, so a wait never ends before its time and is looked at
    // again with nothing left to wait.
    let micros = timeout.as_nanos().div_ceil(NANOSECONDS_PER_MICROSECOND);
    let mut time = libc::timeval {
        tv_sec: libc::time_t::try_from(micros / MICROSECONDS_PER_SECOND).unwrap_or(libc::time_t::MAX),
        // Under a million, which every `suseconds_t` holds.
        tv_usec: libc::suseconds_t::try_from(micros % MICROSECONDS_PER_SECOND).unwrap_or(0),
    };
    let mut set = std::mem::MaybeUninit::<libc::fd_set>::uninit();
    // SAFETY: `FD_ZERO` writes the whole set, which is then initialised;
    // `FD_SET` sets one bit of it, the descriptor being below `FD_SETSIZE`.
    let mut set = unsafe {
        libc::FD_ZERO(set.as_mut_ptr());
        let mut set = set.assume_init();
        libc::FD_SET(descriptor, &raw mut set);
        set
    };
    // SAFETY: one set and one time, live locals for the call; no set to
    // write to or for errors.
    let result = unsafe { libc::select(descriptor.saturating_add(1), &raw mut set, std::ptr::null_mut(), std::ptr::null_mut(), &raw mut time) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result > 0)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::fd::AsFd as _;
    use std::time::Instant;

    use super::*;

    /// TODO-8086: a wait on an empty pipe lasts its time and no more,
    /// below a millisecond too; one on a pipe written to ends at once; and
    /// one whose writer has gone ends at once, for the read to find the
    /// end. Fails on the code before it, which had no such wait (it does
    /// not compile there).
    #[test]
    fn a_wait_ends_when_the_pipe_is_readable_or_its_time_is_up() {
        let (reader, mut writer) = io::pipe().unwrap();
        let short = Duration::from_micros(300);
        let began = Instant::now();
        assert!(!wait_readable(reader.as_fd(), short).unwrap(), "nothing written");
        let waited = began.elapsed();
        assert!(waited >= short, "waited {waited:?} of {short:?}");
        writer.write_all(&[1]).unwrap();
        assert!(wait_readable(reader.as_fd(), Duration::from_secs(5)).unwrap(), "a byte written");
        drop(writer);
        let mut byte = [0_u8; 1];
        io::Read::read_exact(&mut &reader, &mut byte).unwrap();
        let began = Instant::now();
        assert!(wait_readable(reader.as_fd(), Duration::from_secs(5)).unwrap(), "the writer gone");
        assert!(began.elapsed() < Duration::from_secs(1), "at once");
    }
}
