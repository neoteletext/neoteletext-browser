//! The interface core of `docs/native-interface-design.md` section 4.1:
//! the browser window's state, layout, animation, hit-testing and input
//! handling,
//! written once for every target. It draws only through [`canvas::Canvas`],
//! so the same code runs over the processor back end's own rasteriser on a
//! desktop or a phone and over
//! `embedded-graphics` on a microcontroller.
//!
//! It needs no standard library, only an allocator, and reads no clock: the
//! host passes the time in milliseconds.

#![no_std]
// No panicking constructs: the window draws what the trusted core sends
// (titles, addresses, views of the library, a phone's code), and the
// interface's own list does not reach this library (finding F-105). The
// same list is in each crate that reads input from outside its process;
// scripts/check.sh checks that they agree.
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

extern crate alloc;

/// The notice the About panel and the settings show, on the owner's word
/// (25 October 2026): who holds the copyright, and how to reach him.
pub const COPYRIGHT: &str = "Copyright \u{00A9} 2026 Andrew Stuart, andrew.stuart@supercoders.com.au";

/// The unit of the wheel's amounts in an intent (`input::Intent::Wheel`):
/// 1/120th of a line, a line being at least a notch of a wheel that moves
/// in notches (DOC-1938). The trusted core keeps it to the script host,
/// which gives a script wheel steps with their fractions (script-api.md
/// section 4.2). Here and not in `input`, which typing's feature gates,
/// because the script host reads it without that feature.
pub const WHEEL_UNITS_PER_LINE: i32 = 120;

pub mod browser;
pub mod canvas;
pub mod channel;
pub mod console;
pub mod controls;
pub mod editor;
pub mod geometry;
#[cfg(feature = "interaction")]
pub mod input;
pub mod library;
#[cfg(feature = "links")]
pub mod links;
pub mod picture;
pub mod regis;
mod session;
pub mod settings;
pub mod size;
pub mod surface;
#[cfg(test)]
mod test_canvas;
pub mod text;
pub mod theme;
#[cfg(feature = "interaction")]
pub mod trace;
pub mod tween;
pub mod viewer_state;
pub mod wall;
pub mod wheel_cursor;
