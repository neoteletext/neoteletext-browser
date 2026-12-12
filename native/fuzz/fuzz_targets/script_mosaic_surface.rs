//! Mosaic surfaces against a reference (script-api.md section 5.10;
//! operations 140 to 143; DEC-7699 item 10's G2; TODO-7705): arbitrary
//! surfaces made, drawn on, presented and removed, with `page.put`,
//! `page.codes`, `page.clear` and the bitmap's rows tried over them.
//!
//! Each surface's pixels are kept here too, drawn by a line, rectangle
//! and bit-image reference written apart from the host's, and presented
//! by a reference of clause 15.6.1 and Table 47. Nothing panics, and:
//! - a drawing program is accepted exactly when every coordinate of it is
//!   inside the surface, and a refused one changes no pixel;
//! - after `present`, each cell of the surface is the reference's code
//!   and each attribute cell its attribute;
//! - no call on a surface changes a cell outside its rectangle and its
//!   attribute cells, and no write the page refuses over a surface
//!   changes a cell at all;
//! - a removed or forged handle is refused.
#![no_main]

use libfuzzer_sys::fuzz_target;
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::ops::Op;
use neoteletext_script::teletext::surface::{BITS, CLEAR, LINE, RECT, SET};
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};

/// The most calls one input gives.
const MAX_CALLS: usize = 128;
/// Whole numbers at the edges.
const EDGES: [i32; 10] = [0, 1, -1, 23, 24, 39, 40, 79, i32::MAX, i32::MIN];
/// Table 26's Mosaics Black, to which a Mosaic colour is added, and
/// Separated Mosaics.
const MOSAIC_BLACK: u8 = 0x10;
const SEPARATED_MOSAICS: u8 = 0x1A;
/// Alpha Black, New Background and Black Background (Table 26).
const ALPHA_BLACK: u8 = 0x00;
const NEW_BACKGROUND: u8 = 0x1D;
const BLACK_BACKGROUND: u8 = 0x1C;

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    /// A whole number: mostly small, now and then an edge or any.
    fn int(&mut self) -> i32 {
        let choice = self.byte();
        match choice {
            0..=191 => i32::from(choice % 48) - 4,
            192..=247 => EDGES[usize::from(choice) % EDGES.len()],
            _ => i32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()]),
        }
    }
}

/// A page context's opening, teletext at Level 2.5 in `language`.
fn opening(context: ContextId, language: &str) -> ContextOpen {
    ContextOpen {
        context,
        api: 3,
        renderer: Renderer::Teletext,
        level: Level::TwoFive,
        page: 0x100,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: language.into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/100.tti".into(),
        script_url: "https://example.test/chan/page.js".into(),
        channel_title: "Example".into(),
        seed: [0; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 10,
    }
}

/// A host with a page context open in `language`, in a callback.
fn page_host(language: &str) -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel, language), 10);
    host.open(opening(ContextId::Page, language), 10);
    host.begin_step(0);
    host.begin_callback(ContextId::Page, None, 0);
    host
}

/// The page context's number in a host call.
const PAGE: i32 = 2;

/// The host's plane, rows 1 to 23, by `page.at`.
fn plane(host: &mut Host) -> Vec<[u8; 40]> {
    (1..=23)
        .map(|row| {
            let mut codes = [0; 40];
            for (column, code) in (0..).zip(codes.iter_mut()) {
                if let Reply::Int(value) = host.call(PAGE, Op::TT_AT.number(), &[row, column], Payload::None) {
                    *code = u8::try_from(value).unwrap_or(u8::MAX);
                }
            }
            codes
        })
        .collect()
}

/// Words as the `Int32Array` payload carries them.
fn int32_bytes(words: &[i32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A surface as the reference keeps it.
struct Model {
    handle: i32,
    /// Row, column, rows, columns.
    rect: [i32; 4],
    attributes: Vec<u8>,
    width: i32,
    height: i32,
    pixels: Vec<bool>,
}

impl Model {
    fn set(&mut self, x: i32, y: i32, on: bool) {
        if let Some(pixel) = usize::try_from(y * self.width + x).ok().and_then(|at| self.pixels.get_mut(at)) {
            *pixel = on;
        }
    }

    fn get(&self, x: i32, y: i32) -> bool {
        usize::try_from(y * self.width + x).ok().and_then(|at| self.pixels.get(at)).copied().unwrap_or(false)
    }

    /// The first column it owns, its attribute cells included.
    fn first(&self) -> i32 {
        self.rect[1] - i32::try_from(self.attributes.len()).unwrap_or(0)
    }

    fn owns(&self, row: i32, column: i32) -> bool {
        (self.rect[0]..self.rect[0] + self.rect[2]).contains(&row) && (self.first()..self.rect[1] + self.rect[3]).contains(&column)
    }
}

/// A line by Bresenham's algorithm in its two-axis error-term form, with
/// signs and steps taken apart from the host's: both ends included.
fn reference_line(x0: i32, y0: i32, x1: i32, y1: i32, mut plot: impl FnMut(i32, i32)) {
    let (dx, dy) = ((x1 - x0).abs(), (y1 - y0).abs());
    let (sx, sy) = ((x1 - x0).signum(), (y1 - y0).signum());
    let (mut x, mut y) = (x0, y0);
    let mut error = dx - dy;
    loop {
        plot(x, y);
        if x == x1 && y == y1 {
            break;
        }
        let twice = 2 * error;
        if twice > -dy {
            error -= dy;
            x += sx;
        }
        if twice < dx {
            error += dx;
            y += sy;
        }
    }
}

/// Clause 15.6.1 and Table 47.
fn reference_mosaic(pattern: u8) -> u8 {
    0x20 | (pattern & 0x1F) | if pattern & 0x20 != 0 { 0x40 } else { 0 }
}

/// What one drawing sub-operation does to the reference.
type Effect = Box<dyn Fn(&mut Model)>;

/// A drawing sub-operation's words and, when every coordinate is inside
/// `model`, what it does to the reference.
fn drawing(input: &mut Bytes<'_>, model: &Model, words: &mut Vec<i32>) -> Option<Effect> {
    let (width, height) = (model.width, model.height);
    let coordinate = |input: &mut Bytes<'_>, extent: i32| if input.byte().is_multiple_of(16) { input.int() } else { i32::from(input.byte()) % (extent + 1) };
    let inside = |value: i32, extent: i32| (0..extent).contains(&value);
    match input.byte() % 5 {
        0 => {
            words.push(CLEAR);
            Some(Box::new(|model: &mut Model| model.pixels.fill(false)))
        }
        1 => {
            let (x, y, on) = (coordinate(input, width), coordinate(input, height), input.byte() & 1 == 1);
            words.extend([SET, x, y, i32::from(on)]);
            (inside(x, width) && inside(y, height)).then(|| Box::new(move |model: &mut Model| model.set(x, y, on)) as Effect)
        }
        2 => {
            let (x0, y0, x1, y1) = (coordinate(input, width), coordinate(input, height), coordinate(input, width), coordinate(input, height));
            words.extend([LINE, x0, y0, x1, y1]);
            (inside(x0, width) && inside(y0, height) && inside(x1, width) && inside(y1, height))
                .then(|| Box::new(move |model: &mut Model| reference_line(x0, y0, x1, y1, |x, y| model.set(x, y, true))) as Effect)
        }
        3 => {
            let (x, y, w, h, fill) = (coordinate(input, width), coordinate(input, height), coordinate(input, width), coordinate(input, height), input.byte() & 1 == 1);
            words.extend([RECT, x, y, w, h, i32::from(fill)]);
            let fits = inside(x, width) && inside(y, height) && w >= 1 && h >= 1 && x.checked_add(w).is_some_and(|end| end <= width) && y.checked_add(h).is_some_and(|end| end <= height);
            fits.then(|| {
                Box::new(move |model: &mut Model| {
                    for down in y..y + h {
                        for across in x..x + w {
                            if fill || down == y || down == y + h - 1 || across == x || across == x + w - 1 {
                                model.set(across, down, true);
                            }
                        }
                    }
                }) as Effect
            })
        }
        _ => {
            let (x, y) = (coordinate(input, width), coordinate(input, height));
            let (w, h) = (i32::from(input.byte() % 9) + 1, i32::from(input.byte() % 4) + 1);
            let fits = inside(x, width) && inside(y, height) && x + w <= width && y + h <= height;
            let stride = (w + 7) / 8;
            let data: Vec<u8> = (0..stride * h).map(|_| input.byte()).collect();
            words.extend([BITS, x, y, w, h, i32::try_from(data.len()).unwrap_or(0)]);
            words.extend(data.chunks(4).map(|chunk| {
                let mut word = [0; 4];
                word.iter_mut().zip(chunk).for_each(|(slot, byte)| *slot = *byte);
                i32::from_le_bytes(word)
            }));
            fits.then(|| {
                Box::new(move |model: &mut Model| {
                    for down in 0..h {
                        for across in 0..w {
                            let byte = data[usize::try_from(down * stride + across / 8).unwrap_or(0)];
                            model.set(x + across, y + down, byte & (0x80 >> (across % 8)) != 0);
                        }
                    }
                }) as Effect
            })
        }
    }
}

/// Every cell outside `surfaces`' regions is as it was.
fn untouched(before: &[[u8; 40]], after: &[[u8; 40]], surfaces: &[Model]) {
    for (row, (was, now)) in (1..).zip(before.iter().zip(after)) {
        for (column, (was, now)) in (0..).zip(was.iter().zip(now)) {
            if !surfaces.iter().any(|surface| surface.owns(row, column)) {
                assert_eq!(was, now, "row {row}, column {column} is no surface's and changed");
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let mut host = page_host("en");
    let mut surfaces: Vec<Model> = Vec::new();
    let mut removed: Vec<i32> = Vec::new();
    for _ in 0..MAX_CALLS {
        if input.0.is_empty() {
            break;
        }
        let before = plane(&mut host);
        match input.byte() % 8 {
            0 => {
                let (row, column, rows, columns) = (i32::from(input.byte() % 24), i32::from(input.byte() % 41), i32::from(input.byte() % 5), i32::from(input.byte() % 12));
                let (foreground, background, separated) = (i32::from(input.byte() % 9), i32::from(input.byte() % 10) - 1, i32::from(input.byte() % 3));
                let reply = host.call(PAGE, Op::TT_SURFACE.number(), &[row, column, rows, columns, foreground, background, separated], Payload::None);
                if let Reply::Int(handle) = reply {
                    let mut attributes = match background {
                        -1 => Vec::new(),
                        0 => vec![BLACK_BACKGROUND],
                        colour => vec![ALPHA_BLACK | u8::try_from(colour).unwrap_or(0), NEW_BACKGROUND],
                    };
                    if separated == 1 {
                        attributes.push(SEPARATED_MOSAICS);
                    }
                    attributes.push(MOSAIC_BLACK | u8::try_from(foreground).unwrap_or(0));
                    let model = Model { handle, rect: [row, column, rows, columns], attributes, width: columns * 2, height: rows * 3, pixels: vec![false; usize::try_from(columns * rows * 6).unwrap_or(0)] };
                    assert!(surfaces.iter().all(|other| !(0..rows).any(|down| (model.first()..column + columns).any(|across| other.owns(row + down, across)))), "two surfaces meet");
                    surfaces.push(model);
                    let after = plane(&mut host);
                    untouched(&before, &after, &surfaces);
                } else {
                    assert_eq!(before, plane(&mut host), "a refused surface changed the page: {reply:?}");
                }
            }
            1..=3 if !surfaces.is_empty() => {
                let at = usize::from(input.byte()) % surfaces.len();
                let mut words = Vec::new();
                let mut effects = Vec::new();
                let mut valid = true;
                for _ in 0..=input.byte() % 6 {
                    match drawing(&mut input, &surfaces[at], &mut words) {
                        Some(effect) => effects.push(effect),
                        None => valid = false,
                    }
                }
                let reply = host.call(PAGE, Op::TT_SURFACE_DRAW.number(), &[surfaces[at].handle], Payload::Ints(&int32_bytes(&words)));
                assert_eq!(matches!(reply, Reply::Undefined), valid, "{reply:?}");
                if valid {
                    for effect in &effects {
                        effect(&mut surfaces[at]);
                    }
                }
                assert_eq!(before, plane(&mut host), "drawing changed the page before present");
            }
            4 if !surfaces.is_empty() => {
                let surface = &surfaces[usize::from(input.byte()) % surfaces.len()];
                assert!(matches!(host.call(PAGE, Op::TT_SURFACE_PRESENT.number(), &[surface.handle], Payload::None), Reply::Int(_)));
                let after = plane(&mut host);
                let [row, column, rows, columns] = surface.rect;
                for down in 0..rows {
                    let line = &after[usize::try_from(row + down - 1).unwrap_or(0)];
                    for (place, attribute) in (surface.first()..).zip(&surface.attributes) {
                        assert_eq!(line[usize::try_from(place).unwrap_or(0)], *attribute);
                    }
                    for across in 0..columns {
                        let mut pattern = 0_u8;
                        for bit in 0..6 {
                            if surface.get(across * 2 + bit % 2, down * 3 + bit / 2) {
                                pattern |= 1 << bit;
                            }
                        }
                        assert_eq!(line[usize::try_from(column + across).unwrap_or(0)], reference_mosaic(pattern), "row {}, column {}", row + down, column + across);
                    }
                }
                untouched(&before, &after, std::slice::from_ref(surface));
            }
            5 if !surfaces.is_empty() => {
                let surface = surfaces.remove(usize::from(input.byte()) % surfaces.len());
                assert_eq!(host.call(PAGE, Op::TT_SURFACE_REMOVE.number(), &[surface.handle], Payload::None), Reply::Undefined);
                removed.push(surface.handle);
                assert_eq!(before, plane(&mut host), "removing a surface changed the page");
            }
            6 => {
                // A stale or forged handle names nothing.
                let handle = if input.byte() & 1 == 0 { removed.last().copied().unwrap_or(0) } else { input.int() };
                if !surfaces.iter().any(|surface| surface.handle == handle) {
                    let reply = host.call(PAGE, Op::TT_SURFACE_PRESENT.number(), &[handle], Payload::None);
                    assert!(matches!(reply, Reply::Type(_)), "{reply:?}");
                }
            }
            _ => {
                // A write the page may refuse over a surface.
                let (row, column) = (i32::from(input.byte() % 23) + 1, i32::from(input.byte() % 40));
                let reply = match input.byte() % 4 {
                    0 => host.call(PAGE, Op::TT_PUT.number(), &[row, column, -1, -1, i32::from(input.byte() % 5), 0, -1], Payload::Text(b"XY")),
                    1 => host.call(PAGE, Op::TT_CODES.number(), &[row, column], Payload::Bytes(b"QR")),
                    2 => host.call(PAGE, Op::TT_CLEAR.number(), &[row, row], Payload::None),
                    _ => host.call(PAGE, Op::BM_ROWS.number(), &[row, row], Payload::None),
                };
                let after = plane(&mut host);
                match reply {
                    Reply::Range(_) | Reply::Type(_) => assert_eq!(before, after, "a refused write changed the page"),
                    _ => {
                        // Accepted: no surface's cell changed.
                        for surface in &surfaces {
                            for (row, (was, now)) in (1..).zip(before.iter().zip(&after)) {
                                for (column, (was, now)) in (0..).zip(was.iter().zip(now)) {
                                    if surface.owns(row, column) {
                                        assert_eq!(was, now, "row {row}, column {column} is a surface's and was written");
                                    }
                                }
                            }
                        }
                    }
                }
                // `bitmap.release()`: the rows "none" (section 5.7).
                let _ = host.call(PAGE, Op::BM_ROWS.number(), &[0, 0], Payload::None);
            }
        }
    }
});
