//! The instrument process's answers' pipe, as the audio thread waits on it
//! (TODO-8086): a wait until something has come, with a time limit to the
//! microsecond, and a read of what has come that never blocks.
//!
//! On Linux and macOS the audio thread waits on the pipe itself
//! (`confine::wait_readable`), and reads it only once it is readable,
//! looked at again with the reading lock held, so that the reader of the
//! trusted core, which reads the same pipe for a start's answer, cannot
//! have emptied it between the wait and the read.
//!
//! On Windows an anonymous pipe cannot be waited on with a time limit
//! (`WaitForSingleObject` on a pipe's handle returns at once, and
//! overlapped reads need a named pipe opened for them, which the broker
//! does not make), so a thread of the link's copies the pipe's bytes as
//! they come into a bounded queue and the audio thread waits on that queue
//! with a condition variable, whose time limit Windows keeps in whole
//! milliseconds. The bytes are decoded on the audio thread as on the other
//! systems.

use std::fs::File;
use std::io;
use std::time::Duration;

/// What a link is made over: the reading end of the instrument process's
/// standard output.
#[cfg(unix)]
pub type ReplyEnd = std::os::fd::OwnedFd;
/// What a link is made over: the reading end of the instrument process's
/// standard output.
#[cfg(windows)]
pub type ReplyEnd = std::os::windows::io::OwnedHandle;

#[cfg(windows)]
pub(super) use copied::Replies;
#[cfg(unix)]
pub(super) use direct::Replies;

#[cfg(unix)]
mod direct {
    use std::io::Read as _;
    use std::os::fd::AsFd as _;

    use super::{Duration, File, io};

    /// The answers' pipe, waited on and read directly.
    pub(in super::super) struct Replies {
        pipe: File,
    }

    impl Replies {
        pub(in super::super) const fn new(pipe: File) -> Self {
            Self { pipe }
        }

        /// Waits until something has come, or the pipe has ended, for
        /// `timeout` at most: whether it has.
        pub(in super::super) fn wait(&self, timeout: Duration) -> io::Result<bool> {
            confine::wait_readable(self.pipe.as_fd(), timeout)
        }

        /// Reads what has come into `into`, without waiting: `None` when
        /// nothing has, `Some(0)` at the pipe's end. Called with the
        /// reading lock held, so no other reader empties the pipe between
        /// this look and the read.
        pub(in super::super) fn read_now(&self, into: &mut [u8]) -> io::Result<Option<usize>> {
            if !confine::wait_readable(self.pipe.as_fd(), Duration::ZERO)? {
                return Ok(None);
            }
            loop {
                match (&self.pipe).read(into) {
                    Ok(read) => return Ok(Some(read)),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
}

#[cfg(windows)]
mod copied {
    use std::collections::VecDeque;
    use std::io::Read as _;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::Instant;

    use protocol::instruments::MAX_FROM_INSTRUMENTS_FRAME;

    use super::{Duration, File, io};

    /// The bytes the copying thread reads at once.
    const CHUNK_BYTES: usize = MAX_FROM_INSTRUMENTS_FRAME;
    /// The bytes waiting in the queue at most: the answers to every
    /// request the process may owe (`HELD_BLOCKS`), framed. The copying
    /// thread waits for room beyond it, as the pipe would hold the
    /// process.
    const QUEUED_BYTES: usize = super::super::HELD_BLOCKS * MAX_FROM_INSTRUMENTS_FRAME;

    /// The bytes copied and not yet read, and whether the pipe ended.
    struct Queue {
        bytes: VecDeque<u8>,
        ended: bool,
    }

    /// The answers' pipe, copied by a thread of the link's.
    pub(in super::super) struct Replies {
        queue: Arc<(Mutex<Queue>, Condvar)>,
    }

    impl Replies {
        pub(in super::super) fn new(mut pipe: File) -> Self {
            let queue = Arc::new((Mutex::new(Queue { bytes: VecDeque::with_capacity(QUEUED_BYTES), ended: false }), Condvar::new()));
            let copied = Arc::clone(&queue);
            std::thread::spawn(move || {
                let (lock, changed) = &*copied;
                let mut chunk = [0_u8; CHUNK_BYTES];
                loop {
                    let read = pipe.read(&mut chunk).unwrap_or(0);
                    let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    while read != 0 && queue.bytes.len().saturating_add(read) > QUEUED_BYTES {
                        queue = changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
                    }
                    queue.bytes.extend(chunk.get(..read).unwrap_or_default());
                    queue.ended |= read == 0;
                    let ended = queue.ended;
                    drop(queue);
                    changed.notify_all();
                    if ended {
                        return;
                    }
                }
            });
            Self { queue }
        }

        /// Waits until something has come, or the pipe has ended, for
        /// `timeout` at most: whether it has.
        #[expect(clippy::unnecessary_wraps, reason = "one signature on every platform: Unix's wait on the pipe can fail")]
        pub(in super::super) fn wait(&self, timeout: Duration) -> io::Result<bool> {
            let (lock, changed) = &*self.queue;
            let deadline = Instant::now().checked_add(timeout).unwrap_or_else(Instant::now);
            let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
            while queue.bytes.is_empty() && !queue.ended {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(false);
                }
                queue = changed.wait_timeout(queue, left).unwrap_or_else(PoisonError::into_inner).0;
            }
            Ok(true)
        }

        /// Reads what has come into `into`, without waiting: `None` when
        /// nothing has, `Some(0)` at the pipe's end.
        #[expect(clippy::unnecessary_wraps, reason = "one signature on every platform: Unix's wait on the pipe can fail")]
        pub(in super::super) fn read_now(&self, into: &mut [u8]) -> io::Result<Option<usize>> {
            let (lock, changed) = &*self.queue;
            let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
            if queue.bytes.is_empty() {
                return Ok(queue.ended.then_some(0));
            }
            let read = into.len().min(queue.bytes.len());
            for (place, byte) in into.iter_mut().zip(queue.bytes.drain(..read)) {
                *place = byte;
            }
            drop(queue);
            changed.notify_all();
            Ok(Some(read))
        }
    }
}
