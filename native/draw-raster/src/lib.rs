//! The interface core's drawing interface on the processor (design section
//! 4.1): its own rasteriser draws every pixel with no graphics processor,
//! anti-aliased by the exact area each pixel's inside covers, and Parley
//! lays out and shapes text, whose glyphs' outlines skrifa reads. The interface's own text is in a font
//! shipped inside the program, Roboto or Open Sans (both from Google Fonts,
//! under the SIL Open Font License 1.1, `fonts/`); system fonts fill in
//! scripts those fonts lack.
//!
//! A frame's drawing calls are kept and compared with the last frame's;
//! only the box of device pixels that holds every call that changed is
//! drawn again (`damage`). It is drawn straight into the presenter's
//! buffer when that holds the last frame, with no copy; otherwise into the
//! painter's own copy of the window, from which only what the buffer lacks
//! is copied (TODO-6563 idea 18).

// No panicking constructs: it draws the pages and the text the trusted
// core sends, in the interface's process (finding F-105). The same list is
// in each crate that reads input from outside its process; scripts/check.sh
// checks that they agree.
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

mod damage;
mod glyphs;
mod pages;
mod raster;
mod record;
#[cfg(test)]
mod tests;
mod text;

pub use damage::{Damage, DeviceBox, MAX_BOXES};
pub use pages::RegisPart;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use interface_core::canvas::{PAGE_HEIGHT, PAGE_WIDTH, PageKey};
use parley::fontique::Blob;
use parley::{FontContext, Layout, LayoutContext};

use crate::glyphs::Glyphs;
use crate::pages::{PageImage, RegisImage, Still};
use crate::raster::Scratch;
use crate::raster::surface::Surface;
use crate::record::Frame;
use crate::text::StyleKey;

const OPAQUE: u8 = u8::MAX;
const PAGE_DOTS: usize = PAGE_WIDTH as usize * PAGE_HEIGHT as usize;
/// How many frames presented back the damage of each is kept: a buffer
/// that holds a frame up to one more than this old is given only what
/// changed since, and an older one is written whole. A presenter's buffer
/// holds the last frame (macOS's layer, Windows' window: an age of one)
/// or, with Wayland's two shared memory buffers, the one before (two);
/// three is room for a compositor that keeps a buffer a frame longer.
const KEPT_DAMAGES: usize = 3;
const ROBOTO: &[u8] = include_bytes!("../fonts/Roboto.ttf");
const OPEN_SANS: &[u8] = include_bytes!("../fonts/OpenSans.ttf");

/// The shipped font the interface's text is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Roboto.
    Roboto,
    /// Open Sans.
    OpenSans,
}

impl Family {
    fn name(self) -> &'static str {
        match self {
            Self::Roboto => "Roboto",
            Self::OpenSans => "Open Sans",
        }
    }
}

/// The drawing back end on the processor: draws into the window's pixels
/// with its own rasteriser and lays text out with `parley`.
pub struct Painter {
    /// The window's size and the clips open while a box is drawn.
    surface: Surface,
    /// The painter's own copy of the window, one 0RGB word a pixel, as the
    /// last frame drawn into it left it.
    words: Vec<u32>,
    /// Where the painter's own copy is behind the window: the boxes drawn
    /// straight into a presenter's buffer since it was last drawn into.
    behind: Damage,
    /// The damage of each of the last frames presented, oldest first, at
    /// most [`KEPT_DAMAGES`]: what a buffer that holds an older frame
    /// lacks.
    history: VecDeque<Damage>,
    /// The rasteriser's working store.
    scratch: Scratch,
    /// Glyph outlines, hinted at the sizes drawn.
    glyphs: Glyphs,
    fonts: FontContext,
    layouts: LayoutContext<()>,
    pages: HashMap<PageKey, PageImage>,
    /// The pictures of the pages drawn in ReGIS, each shown in its page's
    /// place (DEC-6335).
    regis: HashMap<PageKey, RegisImage>,
    /// The whole pictures still arriving in bands, by their pages: shown
    /// once their last band is laid (DEC-7716 item 12).
    regis_arriving: HashMap<PageKey, pages::Arriving>,
    /// A ReGIS picture is contained in the rectangle its page is drawn
    /// in; else in the teletext page's band of it (REQ-6363).
    regis_contain: bool,
    /// The pages drawn in ReGIS that show their row of coloured-key
    /// prompts beneath the picture (REQ-6379).
    regis_keyed: Vec<PageKey>,
    /// The stills of the tab filmstrip, by their numbers (REQ-6640 item
    /// 3), at most [`interface_core::canvas::MAX_STILLS`].
    stills: HashMap<u32, Still>,
    /// The number the next new page image takes.
    next_image: u64,
    /// The dots of each page that changed since the last frame was drawn,
    /// in the page's own dots: a box for each rectangle laid (DEC-8358), so
    /// changes far apart are drawn again apart.
    changed: HashMap<PageKey, Damage>,
    /// The pixels of each ReGIS picture that changed since the last frame
    /// was drawn, in the picture's own pixels (REQ-6399): a box for each
    /// part apart from the others, so that two changes far apart (a key
    /// pressed and a meter lit) draw two small boxes, not the one that
    /// holds both (RULE-65).
    regis_changed: HashMap<PageKey, Damage>,
    /// The frame being drawn, and the last one drawn.
    frame: Frame,
    last: Frame,
    /// The surface's size in device pixels.
    width: u16,
    height: u16,
    /// The next frame is drawn whole: the first, or after a resize.
    whole: bool,
    /// Text laid out once and reused: the interface draws the same
    /// strings every frame, and measures each before drawing it. By style,
    /// then by text, so a lookup borrows the text rather than copying it.
    layouts_made: HashMap<StyleKey, HashMap<String, Layout<()>>>,
    /// How many layouts are kept, against [`LAYOUT_CACHE_LIMIT`](crate::text::LAYOUT_CACHE_LIMIT).
    layouts_kept: usize,
    family: Family,
    /// Logical pixels to device pixels.
    pub scale: f64,
}

/// Why a page image was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum PageError {
    /// Not 480 by 500 indices.
    Size,
    /// An index past the end of the palette.
    Index,
    /// Not a picture's pixels, or a part's, two to a byte, within a
    /// picture's 960 by 540 (DEC-7715, DEC-7789).
    RegisSize,
}

impl Painter {
    /// A painter drawing text in `family`, at a scale of one.
    #[must_use]
    pub fn new(family: Family) -> Self {
        let mut fonts = FontContext::new();
        for data in [ROBOTO, OPEN_SANS] {
            fonts.collection.register_fonts(Blob::new(Arc::new(data)), None);
        }
        Self {
            surface: Surface::new(0, 0),
            words: Vec::new(),
            behind: Damage::default(),
            history: VecDeque::new(),
            scratch: Scratch::default(),
            glyphs: Glyphs::default(),
            fonts,
            layouts: LayoutContext::new(),
            pages: HashMap::new(),
            regis: HashMap::new(),
            regis_arriving: HashMap::new(),
            regis_contain: true,
            regis_keyed: Vec::new(),
            stills: HashMap::new(),
            next_image: 0,
            changed: HashMap::new(),
            regis_changed: HashMap::new(),
            frame: Frame::new(DeviceBox::default()),
            last: Frame::default(),
            width: 0,
            height: 0,
            whole: true,
            layouts_made: HashMap::new(),
            layouts_kept: 0,
            family,
            scale: 1.0,
        }
    }

    /// Starts a frame of `width` by `height` device pixels, at `scale`
    /// device pixels to each logical pixel.
    pub fn begin(&mut self, width: u16, height: u16, scale: f64) {
        #[expect(clippy::float_cmp, reason = "any change of scale at all redraws the whole window")]
        let same = self.width == width && self.height == height && self.scale == scale;
        if !same {
            self.width = width;
            self.height = height;
            self.surface = Surface::new(width, height);
            self.words = vec![0; self.surface.words()];
            // The whole window is drawn next, wherever it goes.
            self.behind = Damage::default();
            self.history.clear();
            self.whole = true;
        }
        self.scale = scale;
        self.frame = Frame::new(self.surface());
    }

    /// The next frame is drawn whole, as when the window was uncovered and
    /// the system asks for every pixel again.
    pub fn redraw_whole(&mut self) {
        self.whole = true;
    }

    fn surface(&self) -> DeviceBox {
        DeviceBox::whole(self.width, self.height)
    }

    /// Works out what changed since the last frame, without drawing it:
    /// empty when nothing did, and nothing need be drawn or presented.
    /// [`Painter::draw_into`] draws it.
    pub fn prepare(&mut self) -> Damage {
        let frame = std::mem::take(&mut self.frame);
        self.glyphs.next_frame();
        let damage = if self.whole {
            let mut whole = Damage::default();
            whole.add(self.surface());
            whole
        } else {
            self.damage(&frame)
        };
        self.whole = false;
        self.changed.clear();
        self.regis_changed.clear();
        self.last = frame;
        damage
    }

    /// Draws `damage`, as [`Painter::prepare`] gave it, into `target`, a
    /// presenter's buffer of the window's size that holds the frame
    /// presented `age` frames ago (0: not known). When it holds the last
    /// (an age of one) the damage is drawn straight into it, with no copy.
    /// Otherwise it is drawn into the painter's own copy, with what that
    /// copy is behind, and copied out: only the boxes changed since the
    /// buffer's frame when the painter kept them, else the whole window.
    /// Called once for each frame presented, which its damage is kept as.
    pub fn draw_into(&mut self, target: &mut [u32], damage: &Damage, age: u8) {
        if damage.is_empty() {
            return;
        }
        let frame = std::mem::take(&mut self.last);
        let fits = target.len() == self.words.len();
        if age == 1 && fits {
            for &area in damage.boxes() {
                self.draw_box(target, &frame, area);
                self.behind.add(area);
            }
        } else {
            self.draw_own(&frame, damage);
            // The frames presented since the buffer's: the last `age - 1`.
            let back = usize::from(age).checked_sub(1).filter(|&back| age != 0 && fits && back <= self.history.len());
            match back {
                Some(back) => {
                    let mut lacking = damage.clone();
                    for kept in self.history.iter().rev().take(back) {
                        for &area in kept.boxes() {
                            lacking.add(area);
                        }
                    }
                    copy_boxes(&self.words, target, self.width, &lacking);
                }
                None => target.iter_mut().zip(&self.words).for_each(|(word, &drawn)| *word = drawn),
            }
        }
        self.last = frame;
        if self.history.len() >= KEPT_DAMAGES {
            self.history.pop_front();
        }
        self.history.push_back(damage.clone());
    }

    /// Draws `damage`, and every box the painter's own copy is behind, of
    /// `frame` into the painter's own copy.
    fn draw_own(&mut self, frame: &Frame, damage: &Damage) {
        let mut owed = std::mem::take(&mut self.behind);
        for &area in damage.boxes() {
            owed.add(area);
        }
        let mut words = std::mem::take(&mut self.words);
        for &area in owed.boxes() {
            self.draw_box(&mut words, frame, area);
        }
        self.words = words;
    }

    /// Draws what changed since the last frame into the painter's own copy
    /// of the window, and says where: empty when nothing did.
    pub fn render(&mut self) -> Damage {
        let damage = self.prepare();
        let frame = std::mem::take(&mut self.last);
        self.draw_own(&frame, &damage);
        self.last = frame;
        damage
    }

    /// Writes the painter's own copy of the window into a surface's
    /// `words`, as one 0RGB word a pixel: only `damage` when the surface
    /// holds the last frame (an `age` of one), or all of it.
    pub fn copy_to(&self, words: &mut [u32], damage: &Damage, age: u8) {
        if age != 1 || words.len() != self.words.len() {
            words.iter_mut().zip(&self.words).for_each(|(word, &drawn)| *word = drawn);
            return;
        }
        copy_boxes(&self.words, words, self.width, damage);
    }

    /// Renders the frame and writes the whole window into `words`.
    pub fn finish(&mut self, words: &mut [u32]) {
        let damage = self.render();
        self.copy_to(words, &damage, 0);
    }
}

/// Copies the boxes of `damage` from `from` to `to`, two windows `width`
/// pixels across of the same size.
fn copy_boxes(from: &[u32], to: &mut [u32], width: u16, damage: &Damage) {
    let width = usize::from(width);
    for area in damage.boxes() {
        for row in area.y0..area.y1 {
            let Some(start) = usize::from(row).checked_mul(width).and_then(|start| start.checked_add(usize::from(area.x0))) else { continue };
            let range = start..start.saturating_add(usize::from(area.width()));
            if let (Some(to), Some(from)) = (to.get_mut(range.clone()), from.get(range)) {
                to.copy_from_slice(from);
            }
        }
    }
}
