//! The drawing interface of design section 4.1: everything the interface
//! draws goes through these calls, and each drawing back end implements
//! them. Coordinates are logical pixels; a back end applies the display
//! scale.

use neoteletext_core::consts::{ASPECT_DENOMINATOR, ASPECT_NUMERATOR};

use crate::geometry::{Point, Rect};
use crate::theme::Colour;

/// The least refresh period a display may have, in microseconds
/// (neoteletext-common's `docs/page-rules.md` RULE-98 item 1): a display of
/// 500 hertz. The protocol's `FramePhase` is held to it, and the interface
/// draws at the display's rate from it.
pub const LEAST_REFRESH_MICROSECONDS: u32 = 2_000;
/// The greatest refresh period a display may have, in microseconds
/// (RULE-98 item 1): a display of 10 hertz.
pub const MOST_REFRESH_MICROSECONDS: u32 = 100_000;
/// Microseconds in a millisecond, the unit frames are paced in.
const MICROSECONDS_PER_MILLISECOND: u64 = 1_000;
/// How much sooner than a whole display period the next frame may be drawn
/// after the last: frames are paced in whole milliseconds from when the
/// last was drawn, and one drawn a millisecond late, or a period that is
/// not a whole number of milliseconds (16.7 at 60 hertz), must not push the
/// next past its display frame.
pub const DISPLAY_FRAME_SLACK_MILLISECONDS: u64 = 1;

/// The time between frames drawn at the display's rate (DEC-7696), in
/// whole milliseconds, for a display whose refresh period is `period_us`
/// microseconds: what animates and what the trusted core changes is drawn
/// every display frame, and no more often. With no period known, the
/// shortest RULE-98 admits, so that frames come as fast as the display
/// takes them and its period can be measured from them; never less than a
/// millisecond.
#[must_use]
pub fn display_frame_milliseconds(period_us: Option<u32>) -> u64 {
    let period = period_us.unwrap_or(LEAST_REFRESH_MICROSECONDS).clamp(LEAST_REFRESH_MICROSECONDS, MOST_REFRESH_MICROSECONDS);
    u64::from(period).checked_div(MICROSECONDS_PER_MILLISECOND).unwrap_or(0).saturating_sub(DISPLAY_FRAME_SLACK_MILLISECONDS).max(1)
}

/// A teletext page, as a channel and a page number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageKey {
    /// The channel, as the trusted core numbers it.
    pub channel: u32,
    /// The page number, three hexadecimal digits as teletext writes it (0x100 is page 100).
    pub page: u16,
}

/// The native teletext raster: 40 columns of 12 dots and 25 rows of 20
/// lines (EN 300 706 clause 2; the engine's `CELL_WIDTH` and `CELL_HEIGHT`).
/// Character cells across a page.
pub const COLUMNS: u16 = 40;
/// Character rows down a page.
pub const ROWS: u16 = 25;
/// Dots across one character cell.
pub const CELL_WIDTH: u16 = 12;
/// Lines down one character cell.
pub const CELL_HEIGHT: u16 = 20;
/// A page's width in dots at its native size.
pub const PAGE_WIDTH: u16 = COLUMNS * CELL_WIDTH;
/// A page's height in lines at its native size.
pub const PAGE_HEIGHT: u16 = ROWS * CELL_HEIGHT;
/// The screen around a page, in dots across on each side: one character
/// cell. EN 300 706 colours the screen area outside the page's rows in the
/// page's screen colour (Table 4, Default Screen Colour; clause 12.3, Full
/// Screen Colour) but gives it no size; a television shows it as its
/// border, and the browser draws it one cell wide (decision 60).
pub const SCREEN_BORDER: u16 = CELL_WIDTH;

/// How much larger a page with its screen is than its image, both ways.
pub const SCREEN_SCALE: f64 = (PAGE_WIDTH as f64 + 2.0 * SCREEN_BORDER as f64) / PAGE_WIDTH as f64;

/// A picture's width in pixels, in either language: the owner's DEC-7789
/// (a ReGIS page's screen is always 960 by 540) and DEC-7715 (a NAPLPS
/// page's raster is always 960 by 540), the ReGIS renderer's
/// `SCREEN_WIDTH` and the NAPLPS renderer's `RASTER_WIDTH`, which the
/// decoder asserts equal: this crate does not depend on the renderers.
pub const PICTURE_WIDTH: u16 = 960;
/// A picture's height in pixels, in either language: the ReGIS
/// renderer's `SCREEN_HEIGHT` and the NAPLPS renderer's `RASTER_HEIGHT`.
pub const PICTURE_HEIGHT: u16 = 540;
/// The colours of a picture: each pixel is one of sixteen.
pub const REGIS_COLOURS: usize = 16;
/// A picture contained in the teletext page's image (REQ-6363) is drawn
/// across the image's whole width and this many of its 500 lines, which
/// keeps the picture's own proportions: 480 dots to 270 lines is 960 to
/// 540.
#[allow(clippy::cast_possible_truncation, reason = "270, from the sizes asserted below")]
pub const PICTURE_LINES: u16 = (PAGE_WIDTH as u32 * PICTURE_HEIGHT as u32 / PICTURE_WIDTH as u32) as u16;
const _: () = assert!((PAGE_WIDTH as u32 * PICTURE_HEIGHT as u32).is_multiple_of(PICTURE_WIDTH as u32), "the band keeps the picture's proportions exactly");
const _: () = assert!(PICTURE_LINES == 270 && PICTURE_TOP_LINE == 115, "REQ-6363: 270 lines from line 115");
/// The image's line a contained picture's top row is drawn on: the
/// picture is centred down the image.
pub const PICTURE_TOP_LINE: u16 = (PAGE_HEIGHT - PICTURE_LINES) / 2;

/// The language a page's picture is drawn in: which renderer made it.
/// Both draw on the same 960 by 540 screen (DEC-7789, DEC-7715).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PictureLanguage {
    /// ReGIS (DEC-6335), on the screen of DEC-7789.
    #[default]
    Regis,
    /// NAPLPS, ANSI X3.110-1983 (the NAPLPS renderer's REQ-6408), on the
    /// raster of DEC-7715.
    Naplps,
}

impl PictureLanguage {
    /// The picture's width in pixels.
    #[must_use]
    pub const fn width(self) -> u16 {
        PICTURE_WIDTH
    }

    /// The picture's height in pixels.
    #[must_use]
    pub const fn height(self) -> u16 {
        PICTURE_HEIGHT
    }

    /// The picture's pixels.
    #[must_use]
    pub const fn pixels(self) -> usize {
        (self.width() as usize).saturating_mul(self.height() as usize)
    }
}

/// Where a picture sits in a page's image drawn in `image`, contained to
/// the teletext page (REQ-6363).
#[must_use]
pub fn regis_within(image: Rect) -> Rect {
    let line = image.height() / f64::from(PAGE_HEIGHT);
    let top = image.y0 + line * f64::from(PICTURE_TOP_LINE);
    Rect::new(image.x0, top, image.x1, top + line * f64::from(PICTURE_LINES))
}

/// A picture's height for each unit of its width: 540 rows to 960 pixels.
pub const REGIS_HEIGHT_PER_WIDTH: f64 = PICTURE_HEIGHT as f64 / PICTURE_WIDTH as f64;

/// Where a ReGIS picture sits when it is contained in `area` (REQ-6363):
/// as large as fits at its own shape, limited by whichever of the width
/// and the height runs out first, and centred. In an area of the picture's
/// own shape that is the whole area.
#[must_use]
pub fn regis_contained(area: Rect) -> Rect {
    let width = area.width().min(area.height() / REGIS_HEIGHT_PER_WIDTH).max(0.0);
    let height = width * REGIS_HEIGHT_PER_WIDTH;
    let (left, top) = ((area.x0 + area.x1 - width) / 2.0, (area.y0 + area.y1 - height) / 2.0);
    Rect::new(left, top, left + width, top + height)
}

/// The height of the teletext row drawn above or below a picture for each
/// unit of the picture's width (layout H2, DEC-7716 item 9, DEC-7792 item
/// 10): one text row of the picture, 20 lines, at the picture's 960
/// pixels, the row's 40 cells at double width.
pub const ROW_HEIGHT_PER_WIDTH: f64 = CELL_HEIGHT as f64 / PICTURE_WIDTH as f64;

/// The height for each unit of width of a contained ReGIS picture with its
/// teletext page's row 0 above it (renderer parity PAR-31): the picture's,
/// and a teletext row's at the same width.
pub const REGIS_HEADED_HEIGHT_PER_WIDTH: f64 = REGIS_HEIGHT_PER_WIDTH + ROW_HEIGHT_PER_WIDTH;

/// The same with the row of coloured-key prompts beneath it as well
/// (REQ-6379): two teletext rows' at the picture's width.
pub const REGIS_KEYED_HEIGHT_PER_WIDTH: f64 = REGIS_HEADED_HEIGHT_PER_WIDTH + ROW_HEIGHT_PER_WIDTH;

/// Where the parts of a page drawn in ReGIS sit in its image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegisLayout {
    /// Row 0 of the teletext page beneath: the receiver's status area and
    /// the channel's header and clock, drawn above the picture at the scale
    /// row 24 is drawn at (renderer parity PAR-31).
    pub header: Rect,
    /// The picture.
    pub picture: Rect,
    /// Row 24 of the teletext page beneath, the coloured-key prompts,
    /// when the page shows it (REQ-6379).
    pub keys: Option<Rect>,
    /// The header, the picture and the row together are the page: the
    /// header is row 0 of the teletext page beneath, the picture stands for
    /// its rows 1 to 23, or 1 to 24 with no row of prompts, and the row is
    /// its row 24. False when the picture is drawn in the teletext page's
    /// own shape, where every row is where the teletext page has it.
    pub stacked: bool,
}

/// Where a ReGIS picture, and the row of coloured-key prompts when
/// `keyed`, sit in a page's image drawn in `image` (REQ-6363, REQ-6379).
/// Contained in the page area, the picture is as large as fits with the
/// row directly beneath it, at a teletext row's height for the picture's
/// width; contained to the teletext page, the picture is in its band and
/// the row where the teletext page has it.
#[must_use]
pub fn picture_layout(image: Rect, contain: bool, keyed: bool) -> RegisLayout {
    if !contain {
        let row = image.height() / f64::from(ROWS);
        let keys = keyed.then(|| Rect::new(image.x0, image.y1 - row, image.x1, image.y1));
        let header = Rect::new(image.x0, image.y0, image.x1, image.y0 + row);
        return RegisLayout { header, picture: regis_within(image), keys, stacked: false };
    }
    // Row 0, the picture and, when shown, row 24, stacked at the
    // picture's width: as large as fits, centred (PAR-31, REQ-6379).
    // Scaled from whole picture lines (the stack is 960 across and 560 or
    // 580 down), not from the shape's ratio, which is no exact binary
    // fraction: in a room of the stack's own shape at a whole multiple,
    // every edge then lies exactly on a whole display pixel, as nearest
    // sampling at that multiple needs (REQ-6401 item 1).
    let rows = if keyed { 2.0 } else { 1.0 };
    let (across, down) = (f64::from(PICTURE_WIDTH), f64::from(PICTURE_HEIGHT) + rows * f64::from(CELL_HEIGHT));
    let scale = (image.width() / across).min(image.height() / down).max(0.0);
    let (width, height) = (scale * across, scale * down);
    let (left, top) = ((image.x0 + image.x1 - width) / 2.0, (image.y0 + image.y1 - height) / 2.0);
    let row = scale * f64::from(CELL_HEIGHT);
    let header = Rect::new(left, top, left + width, top + row);
    let middle = top + row + scale * f64::from(PICTURE_HEIGHT);
    let picture = Rect::new(left, top + row, left + width, middle);
    let keys = keyed.then(|| Rect::new(left, middle, left + width, middle + row));
    RegisLayout { header, picture, keys, stacked: true }
}

impl RegisLayout {
    /// The point of `image` at which the teletext page beneath, drawn
    /// across the whole of `image`, would have the cell that is under
    /// `point` here: what finds a link or a prompt under the pointer. Where
    /// the picture and the row are stacked, the picture's height stands
    /// for rows 0 to 23 and the row is row 24; a point on neither is on no
    /// cell. Otherwise the page's rows are where the teletext page has them.
    #[must_use]
    pub fn grid_point(&self, image: Rect, point: Point) -> Option<Point> {
        if !self.stacked {
            return Some(point);
        }
        let rows = f64::from(ROWS);
        // The picture stands for the rows between the header's and the
        // prompts', or to the last row with no prompts.
        let below = if self.keys.is_some() { 1.0 } else { 0.0 };
        let down = if let Some(keys) = self.keys.filter(|keys| keys.contains(point)) {
            (rows - 1.0 + (point.y - keys.y0) / keys.height()) / rows
        } else if self.header.contains(point) {
            (point.y - self.header.y0) / self.header.height() / rows
        } else if self.picture.contains(point) {
            (1.0 + (point.y - self.picture.y0) / self.picture.height() * (rows - 1.0 - below)) / rows
        } else {
            return None;
        };
        let across = (point.x - self.picture.x0) / self.picture.width();
        Some(Point::new(image.x0 + across * image.width(), image.y0 + down * image.height()))
    }
}

/// The shape a page is drawn in, which only the drawing transform changes:
/// the page's raster and every coordinate sent to its channel stay the same
/// (REQ-737).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageShape {
    /// The raster's own proportions, every dot as wide as a line is high.
    #[default]
    Raster,
    /// As a 4:3 television shows the raster: wider by the engine's aspect
    /// factor, its height unchanged (DEC-2049).
    Corrected,
}

impl PageShape {
    /// The shape for the viewer's View menu setting (REQ-737 item 2).
    #[must_use]
    pub const fn of_setting(corrected: bool) -> Self {
        if corrected { Self::Corrected } else { Self::Raster }
    }

    /// How many times wider a page is drawn than the raster's proportions.
    #[must_use]
    pub const fn stretch(self) -> f64 {
        #[allow(clippy::cast_precision_loss, reason = "the engine's 16 and 13, exact in any float")]
        match self {
            Self::Raster => 1.0,
            Self::Corrected => ASPECT_NUMERATOR as f64 / ASPECT_DENOMINATOR as f64,
        }
    }

    /// A page's height for each unit of its width.
    #[must_use]
    pub const fn height_per_width(self) -> f64 {
        PAGE_HEIGHT as f64 / PAGE_WIDTH as f64 / self.stretch()
    }
}

/// How far past a whole multiple of its actual size the room for an open
/// page may grow while the page is still held at that multiple, as a share
/// of the multiple (REQ-6387): enough to feel as the window is dragged,
/// and never more than a twentieth of the page left as margin.
pub const STICK_SHARE: f64 = 0.05;

/// How long the label that names the size a page has come to be held at
/// stays, in milliseconds (REQ-6387).
pub const STICK_LABEL_MILLISECONDS: u64 = 1_500;

/// The width an open page's image is drawn at when its room allows
/// `width`, and the whole multiple of its actual size it is held at, if it
/// is (REQ-6387). `actual` is the page's own width in its own pixels and
/// `device_scale` the display's physical pixels for each unit of `width`.
/// While the room is a whole multiple of the actual size or up to
/// [`STICK_SHARE`] more, the page is exactly that multiple, each of its
/// pixels a whole number of the display's; otherwise it fills its room.
/// The band lies only above the multiple: a page cannot be larger than
/// its room.
#[must_use]
pub fn sticky_width(width: f64, actual: f64, device_scale: f64) -> (f64, Option<u32>) {
    if width <= 0.0 || actual <= 0.0 || device_scale <= 0.0 {
        return (width, None);
    }
    let multiples = width * device_scale / actual;
    let whole = libm::floor(multiples);
    if whole < 1.0 || multiples > whole * (1.0 + STICK_SHARE) {
        return (width, None);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "at least 1, and a display is not billions of pixels wide")]
    let held = whole.min(f64::from(u32::MAX)) as u32;
    (whole * actual / device_scale, Some(held))
}

/// Where a page's image sits when the page, with its screen, is drawn in
/// `rect`: smaller by [`SCREEN_SCALE`] both ways and centred, so the screen
/// is [`SCREEN_BORDER`] dots of the drawn page at the sides, and as wide in
/// proportion above and below. The shape is `rect`'s own: whoever lays a
/// page out gives it the page's proportions (REQ-740, DEC-953).
#[must_use]
pub fn image_within(rect: Rect) -> Rect {
    let (width, height) = (rect.width() / SCREEN_SCALE, rect.height() / SCREEN_SCALE);
    let (left, top) = (f64::midpoint(rect.x0, rect.x1) - width / 2.0, f64::midpoint(rect.y0, rect.y1) - height / 2.0);
    Rect::new(left, top, left + width, top + height)
}

/// Draws a page with its screen in `rect`, or `stand_in` there when the
/// back end holds no image of it yet; returns where the image is, for
/// hit-testing and links.
pub fn draw_page_on_screen<C: Canvas + ?Sized>(canvas: &mut C, key: PageKey, rect: Rect, stand_in: Colour) -> Rect {
    let image = image_within(rect);
    match canvas.screen(key) {
        Some(screen) => {
            canvas.fill(rect, 0.0, screen);
            canvas.page(key, image);
        }
        None => canvas.fill(rect, 0.0, stand_in),
    }
    image
}

/// Text styles: a size in logical pixels, whether monospaced or bold, and
/// whether drawn in small capitals: every letter a capital, with letters
/// written in lower case drawn as smaller capitals. A back end with bitmap
/// fonts picks the nearest font it has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// The size in logical pixels.
    pub size: f32,
    /// Every character the same width.
    pub monospace: bool,
    /// Bold.
    pub bold: bool,
    /// Small capitals.
    pub caps: bool,
}

/// Everything the interface draws with; each drawing back end implements it.
pub trait Canvas {
    /// A rectangle, rounded when `radius` is above zero.
    fn fill(&mut self, rect: Rect, radius: f64, colour: Colour);
    /// Darkens `rect` towards black by `amount`, from 0 (no change) to 1
    /// (black). A back end without transparency (a microcontroller's) may
    /// leave it undarkened.
    fn dim(&mut self, rect: Rect, amount: f32);
    /// A filled polygon, closed from its last point to its first.
    fn polygon(&mut self, points: &[Point], colour: Colour);
    /// Clips everything drawn until the matching [`Canvas::pop_clip`] to
    /// `rect`, within any clip already in force.
    fn push_clip(&mut self, rect: Rect);
    /// Ends the clip of the matching [`Canvas::push_clip`].
    fn pop_clip(&mut self);
    /// A rounded rectangle filled with a linear gradient from its top-left
    /// to its bottom-right corner, through `stops` (offset, colour).
    fn gradient(&mut self, rect: Rect, radius: f64, stops: &[(f32, Colour)]);
    /// A page's latest image, scaled to fill `rect`. Returns false when
    /// the back end holds no image of that page yet.
    fn page(&mut self, key: PageKey, rect: Rect) -> bool;
    /// The colour of the screen around a page's latest image, as its frame
    /// said; none when the back end holds no image of that page yet.
    fn screen(&mut self, key: PageKey) -> Option<Colour>;
    /// Text with its top-left corner at `rect`'s top-left, clipped to `rect`.
    fn text(&mut self, rect: Rect, text: &str, style: Style, colour: Colour);
    /// The width of `text` in logical pixels.
    fn text_width(&mut self, text: &str, style: Style) -> f64;
    /// The height of one line of text in `style`, in logical pixels.
    fn line_height(&mut self, style: Style) -> f64;
    /// Device pixels per logical pixel: what the browser draws finer than a
    /// page's own dots is measured in device pixels (`hyperlinks.md`
    /// section 9.2).
    fn device_scale(&self) -> f64 {
        1.0
    }
    /// Keeps a still of a page under the number `still` (the tab
    /// filmstrip's, REQ-6640 item 3): the page with its screen as
    /// [`draw_page_on_screen`] draws it, or its ReGIS or NAPLPS picture as
    /// the page area lays it, made now from the page's latest image at
    /// [`STILL_WIDTH`] by [`STILL_HEIGHT`] pixels and never changed by a
    /// later image. A still kept before under the number is replaced.
    /// Returns false, keeping nothing, when the back end holds no image
    /// of the page. A back end without the memory for stills (a
    /// microcontroller's) keeps none, and the filmstrip shows stand-ins.
    fn keep_still(&mut self, still: u32, key: PageKey) -> bool {
        let _ = (still, key);
        false
    }
    /// Draws the still kept under `still`, scaled to fill `rect`; false
    /// when none is kept.
    fn still(&mut self, still: u32, rect: Rect) -> bool {
        let _ = (still, rect);
        false
    }
    /// Forgets the still kept under `still`, if one is.
    fn forget_still(&mut self, still: u32) {
        let _ = still;
    }
}

/// A canvas that measures as the one under it does and paints nothing: what
/// is drawn on it is laid out, and none of it reaches the screen.
pub struct Unpainted<'canvas, C: Canvas + ?Sized>(&'canvas mut C);

impl<'canvas, C: Canvas + ?Sized> Unpainted<'canvas, C> {
    /// A canvas over `canvas` that paints nothing on it.
    pub const fn over(canvas: &'canvas mut C) -> Self {
        Self(canvas)
    }
}

impl<C: Canvas + ?Sized> Canvas for Unpainted<'_, C> {
    fn fill(&mut self, _: Rect, _: f64, _: Colour) {}
    fn dim(&mut self, _: Rect, _: f32) {}
    fn polygon(&mut self, _: &[Point], _: Colour) {}
    fn push_clip(&mut self, _: Rect) {}
    fn pop_clip(&mut self) {}
    fn gradient(&mut self, _: Rect, _: f64, _: &[(f32, Colour)]) {}
    fn page(&mut self, key: PageKey, _: Rect) -> bool {
        // A back end that holds an image of a page knows its screen.
        self.0.screen(key).is_some()
    }
    fn screen(&mut self, key: PageKey) -> Option<Colour> {
        self.0.screen(key)
    }
    fn text(&mut self, _: Rect, _: &str, _: Style, _: Colour) {}
    fn text_width(&mut self, text: &str, style: Style) -> f64 {
        self.0.text_width(text, style)
    }
    fn line_height(&mut self, style: Style) -> f64 {
        self.0.line_height(style)
    }
    fn device_scale(&self) -> f64 {
        self.0.device_scale()
    }
}

/// A still's width in pixels (REQ-6640 item 3): a page with its screen
/// shown about a fifth of a large window wide, 256 points on a window of
/// 1,280, is drawn from it at about one and a half of a display's pixels
/// for each of the still's on a display of two for each point.
pub const STILL_WIDTH: u16 = 384;
/// A still's height in pixels: the page-with-screen's own shape, 480 dots
/// to 500 lines (its screen is as wide in proportion both ways).
pub const STILL_HEIGHT: u16 = 400;
const _: () = assert!(STILL_WIDTH as u32 * PAGE_HEIGHT as u32 == STILL_HEIGHT as u32 * PAGE_WIDTH as u32, "a still is the page's shape");
/// The most stills held, one for each of as many tabs (REQ-6640 item 3):
/// 24 of 384 by 400 pixels of four bytes is about 15 megabytes, against a
/// window's 64 tabs at most (the protocol's `MAX_TABS`). The tabs left
/// longest ago lose theirs first and show a stand-in.
pub const MAX_STILLS: usize = 24;
