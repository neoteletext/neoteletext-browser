//! A channel's NAPLPS as the decoder takes it: NAPLPS stream records, sheet
//! records and PAINT values for two sub-pages, in any order, with the
//! presentation clock, repaints, pointer picks and the viewer's settings
//! between them. Reaches the NAPLPS renderer's parser, its replay and its
//! composer through `NaplpsPages`, which the renderer's own property tests
//! and the browser's `engine` target do not reach with coverage guidance.
#![no_main]

use decoder::animation::frames::Paint;
use decoder::naplps::NaplpsPages;
use libfuzzer_sys::fuzz_target;
use neoteletext_core::types::{PageAddress, SubCode};
use neoteletext_web::records::regis::{MAX_DATA, RegisRecord};
use protocol::regis::RegisViewer;

/// The page every record names: one page, two sub-pages, so that a sheet,
/// a stream and a PAINT meet on the same sub-page often.
const PAGE: u16 = 0x100;
const MAX_COMMANDS: usize = 96;
/// One presentation tick, in microseconds (a 50 Hz field).
const TICK_US: u64 = 20_000;

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    fn word(&mut self) -> u16 {
        u16::from_le_bytes([self.byte(), self.byte()])
    }

    /// A piece of the input: its length is the next byte times eight.
    fn piece(&mut self) -> &'a [u8] {
        let wanted = (usize::from(self.byte()) * 8).min(MAX_DATA).min(self.0.len());
        let (piece, rest) = self.0.split_at(wanted);
        self.0 = rest;
        piece
    }
}

#[derive(Default, Clone, Copy)]
struct Stream {
    generation: u16,
    next: u32,
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let flags = input.byte();
    let mut pages = NaplpsPages::default();
    pages.set_gradual(flags & 1 != 0);
    pages.set_reduced(flags & 2 != 0);
    let page = PageAddress::from_mpp(PAGE).expect("page 100");
    let mut streams = [Stream::default(); 2];
    let mut sheets = [Stream::default(); 2];
    let mut tick = 0_u32;
    let mut now_us = 0_u64;
    for _ in 0..MAX_COMMANDS {
        if input.0.is_empty() {
            break;
        }
        let command = input.byte();
        let sub = u16::from(command >> 7);
        let shown = if command & 0x40 == 0 { Some(sub) } else { None };
        match command % 10 {
            0..=2 => {
                // A stream record: the next bytes of the sub-page's stream,
                // its first again, or the first of a new generation.
                let stream = &mut streams[usize::from(sub)];
                match (command >> 4) & 3 {
                    0 => {
                        stream.generation = stream.generation.wrapping_add(1);
                        stream.next = 0;
                    }
                    1 => stream.next = 0,
                    _ => {}
                }
                let bytes = input.piece();
                let record = RegisRecord { page, subcode: SubCode::new(sub), generation: stream.generation, offset: stream.next, data: bytes };
                pages.read(&record);
                stream.next = stream.next.saturating_add(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
            }
            3 => {
                let sheet = &mut sheets[usize::from(sub)];
                if command & 0x10 == 0 {
                    sheet.generation = sheet.generation.wrapping_add(1);
                    sheet.next = 0;
                }
                let bytes = input.piece();
                pages.read_sheet(PAGE, sub, sheet.generation, sheet.next, bytes);
                sheet.next = sheet.next.saturating_add(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
            }
            4 => {
                // PAINT values for the stream's next generation or this one,
                // within the ranges the engine's reader allows.
                let speed = u32::from(input.word()).max(1);
                let rate = input.word();
                let generation = streams[usize::from(sub)].generation.wrapping_add(u16::from(command & 0x10 != 0));
                let paint = Paint { line_speed: (command & 0x20 != 0).then_some(speed), default_rate: (rate & 1 != 0).then_some(rate >> 1) };
                pages.read_paint(PAGE, sub, generation, paint);
            }
            5 => {
                tick = tick.wrapping_add(u32::from(input.byte()));
                pages.advance(PAGE, shown, tick);
                let _ = pages.next_tick(PAGE, shown, tick);
            }
            6 => {
                now_us = now_us.saturating_add(u64::from(input.byte()) * TICK_US);
                if let Some(drawn) = pages.take(PAGE, shown) {
                    core::hint::black_box(drawn);
                }
                let _ = pages.take_counters(PAGE, shown);
                let _ = pages.take_notes();
            }
            7 => {
                let (x, y) = (input.word(), input.word());
                // The engine's MAX_POINTER_OBJECTS, which the decoder
                // asserts equal to the ReGIS renderer's nesting depth.
                let mut objects = [0_u16; regis::limits::MAX_DRAWING_DEPTH];
                let _ = pages.objects_at(PAGE, shown, x, y, &mut objects);
                let _ = pages.target_state(PAGE, shown, input.word());
                let _ = pages.title(PAGE);
                let _ = pages.labels(PAGE, sub);
            }
            8 => {
                let viewer = RegisViewer { hovered: input.word(), pressed: input.word(), typing: command & 0x10 != 0 };
                pages.set_viewer(PAGE, sub, viewer);
                pages.set_cursor(PAGE, sub, input.word());
                pages.set_watch((command & 0x20 != 0).then_some((PAGE, sub)));
                let _ = pages.take_backdrop_painted(PAGE, sub);
                let _ = pages.take_whole(PAGE, sub, tick);
            }
            _ => match (command >> 4) & 3 {
                0 => pages.forget(PAGE, sub),
                1 => pages.show_again(PAGE),
                2 => pages.set_gradual(command & 0x40 != 0),
                _ => pages.set_reduced(command & 0x40 != 0),
            },
        }
    }
    let _ = now_us;
    let _ = pages.take(PAGE, None);
});
