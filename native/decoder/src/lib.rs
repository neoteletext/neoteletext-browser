//! The teletext engine as the decoder process uses it. Bytes of any format
//! the browser opens (T42 recordings and TTI page files, DEC-1762) go
//! through its format detection and readers into its decoder and page
//! store; pages are composed at the presentation level of
//! the engine's default profile and rendered by its row renderer, in the
//! engine's compiled Noto Teletext font, into palette indices.
//!
//! Everything here reads untrusted bytes, which is why it runs in a process
//! of its own with no network and no files (design section 5).

// No panicking constructs: this crate reads input from outside the
// process. The same list is in each such crate; scripts/check.sh checks
// that they agree.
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

pub mod animation;
mod changes;
mod engine;
mod flash;
pub mod fonts;
pub mod frame_lock;
#[cfg(feature = "interaction")]
mod input_records;
#[cfg(feature = "links")]
pub mod links;
pub mod naplps;
pub mod netscape;
mod page_cache;
mod parts;
mod picture;
pub mod process;
mod provided;
pub mod regis;
pub mod rules;
pub mod sample;
pub mod scripts;
pub mod snapshot;
mod title;
pub mod view_source;
mod voice_sink;
mod work_meter;

pub use changes::Changed;
#[cfg(feature = "links")]
pub use engine::Found;
pub use engine::script::{NotApplied, ScriptPage};
pub use engine::script_reports::ScriptHit;
pub use engine::{ChannelLog, Engine, Exported, Rendered};
pub use flash::{FlashRates, Flashing};
#[cfg(feature = "interaction")]
pub use input_records::InputRecords;
pub use page_cache::{CACHED_PAGE_LIFETIME_US, MAX_CACHED_PAGES, PageCache};
pub use voice_sink::ScriptStreamSink;

const _: () = assert!(protocol::decoder::MAX_CHANNEL_LOG == neoteletext_formats::log::MAX_LOG_TEXT_BYTES, "a log line's bound is the engine's");
