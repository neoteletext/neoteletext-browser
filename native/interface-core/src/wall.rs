//! The zoomable page area: the page size control along its top, and below
//! it the wall of the selected bank's pages, in a grid that grows and
//! shrinks with the page size or, below a size, a list. Because this code
//! lays out every page itself, it hit-tests the pointer against the same
//! rectangles it draws (requirement 12.3).

use alloc::vec::Vec;

use crate::canvas::{CELL_HEIGHT, CELL_WIDTH, COLUMNS, PAGE_HEIGHT, PAGE_WIDTH, PageKey, PageShape, ROWS};
use crate::geometry::{Point, Rect};
use crate::size::{DEFAULT_WIDTH, Layout, MAX_WIDTH, layout_for_width};
use crate::tween::{EASE_OUT, STANDARD, Tween};
use crate::wall::hover::HOVER_MILLISECONDS;
pub(crate) use crate::wall::zoom::{SLIDE_MILLISECONDS, WHEEL_PER_PAGE, ZOOM_MILLISECONDS};

mod draw;
mod grid;
mod hover;
mod size_control;
mod updates;
mod zoom;

pub use updates::{UPDATE_GLOW_MILLISECONDS, UPDATE_MARK_MILLISECONDS, glow, since};

/// The prototype's CSS transition for the page size: 160 ms ease-out.
const WIDTH_TRANSITION_MILLISECONDS: u64 = 160;

/// One page the wall shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WallPage<'a> {
    /// Which page.
    pub key: PageKey,
    /// Its title, shown in its caption.
    pub title: &'a str,
    /// When the page last had a new version, in milliseconds, if it has.
    pub updated: Option<u64>,
}

/// A click on one character cell of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellClick {
    /// The page clicked.
    pub key: PageKey,
    /// The version of the page's image on screen. The wall knows no
    /// versions; the browser fills it in.
    pub version: u32,
    /// The cell's column, 0 to 39.
    pub column: u8,
    /// The cell's row, 0 to 24.
    pub row: u8,
}

/// The cell of a page drawn in `rect` under `point`, as column and row.
#[must_use]
pub fn cell_in(rect: Rect, point: Point) -> Option<(u8, u8)> {
    if !rect.contains(point) {
        return None;
    }
    let x = (point.x - rect.x0) / rect.width() * f64::from(PAGE_WIDTH);
    let y = (point.y - rect.y0) / rect.height() * f64::from(PAGE_HEIGHT);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "both are within the page raster")]
    let (column, row) = ((x / f64::from(CELL_WIDTH)) as u8, (y / f64::from(CELL_HEIGHT)) as u8);
    (u16::from(column) < COLUMNS && u16::from(row) < ROWS).then_some((column, row))
}

/// Where a page was last drawn: its place with its screen, which the
/// layout and its animations move, and its image within, which cells and
/// links are found in.
struct Drawn {
    key: PageKey,
    rect: Rect,
    image: Rect,
}

/// The most tiles the wall lays out: the owner's "wall limit 128 tiles"
/// (REQ-1559). The tab's cache holds as many (`decoder::MAX_CACHED_PAGES`,
/// which asserts it).
pub const MAX_WALL_TILES: usize = 128;

/// The page area: a bank's pages as a grid or a list, the page size
/// control above them, and a page zoomed to fill the area.
pub struct Wall {
    width: f32,
    max: f32,
    shown_width: Tween,
    scroll: f64,
    /// A page to bring into view at the next draw.
    reveal: Option<PageKey>,
    dragging: bool,
    /// The controls, where they were last drawn.
    bar: Rect,
    minus: Rect,
    plus: Rect,
    /// The bar with the control row's height, where the wheel slides it.
    bar_zone: Rect,
    /// The page under the pointer, popping out, and how far.
    hovered: Option<PageKey>,
    hover: Tween,
    /// The page the pointer left, settling back.
    leaving: Option<PageKey>,
    leave: Tween,
    /// The page a zoom from the slider shows: the one chosen in the list,
    /// or else the first on screen.
    focus: Option<PageKey>,
    /// The pages on the wall, in order, as last drawn.
    page_keys: Vec<PageKey>,
    /// The pages drawn in ReGIS whose pictures are contained in the page
    /// area: open, each is laid out in the picture's shape (REQ-6363).
    pictures: Vec<PageKey>,
    /// Those of them that show the row of coloured-key prompts beneath
    /// their picture (REQ-6379).
    keyed: Vec<PageKey>,
    /// Every page drawn as a picture, whichever way it is fitted: one not
    /// yet drawn stands in black in its picture's place.
    regis_pages: Vec<PageKey>,
    /// Those of them drawn in NAPLPS, whose picture is the teletext raster
    /// (REQ-5819): their actual size is the teletext page's. Every other
    /// picture's actual size is its own (REQ-6387).
    naplps_pages: Vec<PageKey>,
    /// The display's physical pixels for each unit drawn in, as the canvas
    /// last drawn on said.
    device_scale: f64,
    /// The whole multiple of its actual size the open page is held at,
    /// and when it came to be (REQ-6387).
    held: Option<(u32, u64)>,
    /// The page size before a click zoomed a page, restored when it closes.
    width_before_zoom: Option<f32>,
    /// While zoomed, how far the pages are from resting in place, in pages:
    /// positive while the next page slides up into place.
    slide: Tween,
    /// Wheel movement not yet turned into a page step.
    wheel_carry: f64,
    /// When a mouse wheel's notch last moved a page.
    last_notch: Option<u64>,
    /// The page zooming in, shown alone, or zooming back out.
    zoomed: Option<PageKey>,
    /// Whether the zoom is heading in (true) or back to the wall.
    zoom_in: bool,
    /// From 0 on the wall to 1 filling the area.
    zoom: Tween,
    close: Rect,
    area: Rect,
    drawn: Vec<Drawn>,
    /// The page zoomed in full and at rest, and where it was drawn: links
    /// are shown and followed only there (`hyperlinks.md` section 10.1).
    open: Option<(PageKey, Rect)>,
    /// The last frame drew something part of the way through a move, so
    /// the frame that ends it is still owed, however late it is asked for.
    drawn_moving: bool,
    /// What the page area shows (decision 126).
    view: View,
    /// A page the trusted core opened that the channel does not list yet:
    /// the page alone waits for it, and opens no other by itself, so that
    /// what the tab's address names is what opens (requirement 11.6,
    /// REQ-1690).
    awaited: Option<PageKey>,
    /// The shape every page is laid out in (REQ-737).
    shape: PageShape,
    /// Whether the wall moves, as the platform's preference has it (REQ-754).
    motion: Motion,
}

/// Whether moves take their time, or end at once as the platform's
/// preference for reduced motion asks (REQ-754).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Full,
    Reduced,
}

/// What the page area shows (decision 126).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    /// Only the open page, as large as the area fits it, with no wall
    /// behind it and no page size bar.
    Alone,
    /// The wall of pages under its page size bar.
    Wall,
}

impl Default for Wall {
    fn default() -> Self {
        Self::new()
    }
}

impl Wall {
    /// A wall at the default page size, scrolled to the top, nothing
    /// zoomed, showing the open page alone (decision 126).
    #[must_use]
    pub fn new() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            max: MAX_WIDTH,
            shown_width: Tween::new(DEFAULT_WIDTH, WIDTH_TRANSITION_MILLISECONDS, EASE_OUT),
            scroll: 0.0,
            reveal: None,
            dragging: false,
            bar: Rect::ZERO,
            minus: Rect::ZERO,
            plus: Rect::ZERO,
            bar_zone: Rect::ZERO,
            hovered: None,
            hover: Tween::new(0.0, HOVER_MILLISECONDS, EASE_OUT),
            leaving: None,
            leave: Tween::new(0.0, HOVER_MILLISECONDS, EASE_OUT),
            focus: None,
            page_keys: Vec::new(),
            pictures: Vec::new(),
            keyed: Vec::new(),
            regis_pages: Vec::new(),
            naplps_pages: Vec::new(),
            device_scale: 1.0,
            held: None,
            width_before_zoom: None,
            slide: Tween::new(0.0, SLIDE_MILLISECONDS, STANDARD),
            wheel_carry: 0.0,
            last_notch: None,
            zoomed: None,
            zoom_in: false,
            zoom: Tween::new(0.0, ZOOM_MILLISECONDS, STANDARD),
            close: Rect::ZERO,
            area: Rect::ZERO,
            drawn: Vec::new(),
            open: None,
            drawn_moving: false,
            // Every window starts with the page alone; nothing keeps the
            // choice (decision 126).
            view: View::Alone,
            awaited: None,
            shape: PageShape::Raster,
            motion: Motion::Full,
        }
    }

    /// The platform asks for reduced motion (REQ-754): every move of the
    /// wall, its width, hover, zoom and slide, ends at once, and moves
    /// again once it no longer asks.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion = if reduced { Motion::Reduced } else { Motion::Full };
        self.shown_width.set_duration(self.motion(WIDTH_TRANSITION_MILLISECONDS));
        self.hover.set_duration(self.motion(HOVER_MILLISECONDS));
        self.leave.set_duration(self.motion(HOVER_MILLISECONDS));
        self.slide.set_duration(self.motion(SLIDE_MILLISECONDS));
        self.zoom.set_duration(self.motion(ZOOM_MILLISECONDS));
    }

    /// Whether the platform asks for reduced motion.
    #[must_use]
    pub const fn reduced_motion(&self) -> bool {
        matches!(self.motion, Motion::Reduced)
    }

    /// How long a move of `milliseconds` takes: none with reduced motion.
    pub(crate) const fn motion(&self, milliseconds: u64) -> u64 {
        if matches!(self.motion, Motion::Reduced) { 0 } else { milliseconds }
    }

    /// Starts the wall at its top, as for a newly chosen bank, and leaves
    /// any zoomed page at once.
    pub fn to_top(&mut self) {
        self.scroll = 0.0;
        self.zoomed = None;
        self.zoom_in = false;
        self.zoom = Tween::new(0.0, self.motion(ZOOM_MILLISECONDS), STANDARD);
    }

    /// Whether only the open page shows, with no wall and no page size bar
    /// (decision 126).
    #[must_use]
    pub fn single(&self) -> bool {
        self.view == View::Alone
    }

    /// The shape pages are drawn in (REQ-737).
    #[must_use]
    pub const fn shape(&self) -> PageShape {
        self.shape
    }

    /// The pages drawn in ReGIS to lay out, when open, in the picture's
    /// shape: none while pictures are contained to the teletext page.
    pub fn set_pictures(&mut self, pictures: impl Iterator<Item = PageKey>) {
        self.pictures.clear();
        self.pictures.extend(pictures);
    }

    /// The pages drawn in ReGIS that show the row of coloured-key prompts
    /// beneath their picture (REQ-6379).
    pub fn set_keyed(&mut self, keyed: impl Iterator<Item = PageKey>) {
        self.keyed.clear();
        self.keyed.extend(keyed);
    }

    /// Every page drawn as a picture, and those of them drawn in NAPLPS.
    pub fn set_regis_pages(&mut self, pages: impl Iterator<Item = PageKey>, naplps: impl Iterator<Item = PageKey>) {
        self.regis_pages.clear();
        self.regis_pages.extend(pages);
        self.naplps_pages.clear();
        self.naplps_pages.extend(naplps);
    }

    /// The language a page is drawn in as a picture, if it is one.
    pub(crate) fn picture_language(&self, key: PageKey) -> Option<crate::canvas::PictureLanguage> {
        use crate::canvas::PictureLanguage;
        self.regis_pages.contains(&key).then(|| if self.naplps_pages.contains(&key) { PictureLanguage::Naplps } else { PictureLanguage::Regis })
    }

    /// The width a page open alone is drawn at, with its screen, when its
    /// room allows `width`, and the whole multiple of its actual size it is
    /// then held at, if any (REQ-6387): the image inside the screen is what
    /// is measured, the picture's 960 pixels across for a page drawn in
    /// ReGIS or NAPLPS (DEC-7716 item 11) and the teletext page's dots for
    /// any other.
    pub(crate) fn held_width(&self, key: Option<PageKey>, width: f64) -> (f64, Option<u32>) {
        use crate::canvas::{PAGE_WIDTH, PICTURE_WIDTH, SCREEN_SCALE, sticky_width};
        // A teletext page drawn wider by the correction has no whole
        // number of pixels across; held, its height is the whole multiple.
        // A picture's units are square: the correction is not applied.
        let picture = key.and_then(|key| self.picture_language(key)).is_some();
        let actual = if picture { f64::from(PICTURE_WIDTH) } else { f64::from(PAGE_WIDTH) * self.shape.stretch() };
        let (image, held) = sticky_width(width / SCREEN_SCALE, actual, self.device_scale);
        (if held.is_some() { image * SCREEN_SCALE } else { width }, held)
    }

    /// `rect`, a held page's place with its screen, moved by less than a
    /// display pixel so that its image starts on a whole display pixel
    /// both ways: each of the image's pixels is then a whole block of the
    /// display's, none split across two (REQ-6401 item 3).
    pub(crate) fn on_display_pixels(&self, rect: Rect) -> Rect {
        let image = crate::canvas::image_within(rect);
        let scale = self.device_scale;
        let moved = |from: f64| libm::round(from * scale) / scale - from;
        let (across, down) = (moved(image.x0), moved(image.y0));
        Rect::new(rect.x0 + across, rect.y0 + down, rect.x1 + across, rect.y1 + down)
    }

    /// Notes the multiple the open page is drawn held at, or that it is
    /// not held: the label is for the moment it comes to be.
    pub(crate) fn note_held(&mut self, held: Option<u32>, now: u64) {
        if self.held.map(|(multiple, _)| multiple) != held {
            self.held = held.map(|multiple| (multiple, now));
        }
    }

    /// The multiple the open page has lately come to be held at, while its
    /// label shows, and when the label goes.
    #[must_use]
    pub fn held_label(&self, now: u64) -> Option<(u32, u64)> {
        let (multiple, since) = self.held?;
        let until = since.saturating_add(crate::canvas::STICK_LABEL_MILLISECONDS);
        (now < until).then_some((multiple, until))
    }

    /// The point of a page's image at which its teletext page, drawn
    /// across the whole image, has the cell under `point`: the point
    /// itself, but for a picture laid out with its header row above and
    /// its row of prompts beneath it (`RegisLayout::grid_point`).
    #[must_use]
    pub fn grid_point(&self, key: PageKey, image: Rect, point: Point) -> Option<Point> {
        if !self.pictures.contains(&key) {
            return Some(point);
        }
        crate::canvas::picture_layout(image, true, self.keyed.contains(&key)).grid_point(image, point)
    }

    /// The height for each unit of width `key` is laid out at when open:
    /// a contained picture's own with its rows (layout H2), else the shape
    /// every page has.
    pub(crate) fn open_shape(&self, key: Option<PageKey>) -> f64 {
        match key.filter(|key| self.pictures.contains(key)) {
            Some(key) if self.keyed.contains(&key) => crate::canvas::REGIS_KEYED_HEIGHT_PER_WIDTH,
            Some(_) => crate::canvas::REGIS_HEADED_HEIGHT_PER_WIDTH,
            None => self.shape.height_per_width(),
        }
    }

    /// Draws every page in `shape` from the next frame.
    pub const fn set_shape(&mut self, shape: PageShape) {
        self.shape = shape;
    }

    /// The page zoomed in, or zooming in.
    #[must_use]
    pub fn zoomed(&self) -> Option<PageKey> {
        self.zoomed.filter(|_| self.zoom_in)
    }

    /// Brings `key` into view at the next draw.
    pub fn reveal(&mut self, key: PageKey) {
        self.reveal = Some(key);
    }

    /// Whether `point` is in the page area, below the controls.
    #[must_use]
    pub fn contains(&self, point: Point) -> bool {
        self.area.contains(point)
    }

    /// Scrolls the pages by `distance` logical pixels, down when positive, never above the top.
    pub fn scroll_by(&mut self, distance: f64) {
        self.scroll = (self.scroll + distance).max(0.0);
    }

    #[cfg(test)]
    pub(crate) fn bar_zone_for_tests(&self) -> Rect {
        self.bar_zone
    }

    #[cfg(test)]
    pub(crate) fn width_for_tests(&self) -> f32 {
        self.width
    }

    #[cfg(test)]
    pub(crate) fn layout_for_tests(&self) -> Layout {
        self.layout()
    }

    /// Whether `point` is over the page size bar, anywhere in the height
    /// of the control row.
    #[must_use]
    pub fn over_bar(&self, point: Point) -> bool {
        self.bar_zone.contains(point)
    }

    /// The cell under `point`.
    #[must_use]
    pub fn cell_at(&self, point: Point) -> Option<CellClick> {
        if !self.area.contains(point) {
            return None;
        }
        // Topmost first: a zooming page is drawn over the wall.
        let drawn = self.drawn.iter().rev().find(|drawn| drawn.image.contains(point))?;
        let (column, row) = cell_in(drawn.image, self.grid_point(drawn.key, drawn.image, point)?)?;
        Some(CellClick { key: drawn.key, version: 0, column, row })
    }

    /// The page zoomed in full and at rest, and where it was drawn in the
    /// last frame.
    #[must_use]
    pub fn open(&self) -> Option<(PageKey, Rect)> {
        self.open
    }

    /// A zoomed page's close button, as last drawn; nothing while no page
    /// is zoomed.
    #[must_use]
    pub fn close_button(&self) -> Rect {
        if self.zoom_in { self.close } else { Rect::ZERO }
    }

    /// The page size's smaller and larger buttons, as last drawn.
    #[must_use]
    pub const fn size_buttons(&self) -> (Rect, Rect) {
        (self.minus, self.plus)
    }

    /// The page area, below the controls, as last drawn.
    #[must_use]
    pub fn area(&self) -> Rect {
        self.area
    }

    /// Where each page was drawn in the last frame: for screen readers'
    /// bounds and for tests.
    pub fn shown(&self) -> impl Iterator<Item = (PageKey, Rect)> + '_ {
        self.drawn.iter().map(|drawn| (drawn.key, drawn.image))
    }

    /// The pages drawn in the last frame, sorted and without repeats.
    #[must_use]
    pub fn visible(&self) -> Vec<PageKey> {
        let mut visible: Vec<PageKey> = self.drawn.iter().map(|drawn| drawn.key).collect();
        visible.sort_unstable();
        // A page drawn twice, popped out or zooming over its own slot, is
        // still one page.
        visible.dedup();
        visible
    }

    /// Whether the pointer is over a page a click would zoom.
    #[must_use]
    pub fn over_page(&self) -> bool {
        self.hovered.is_some()
    }

    /// The list at the slider's left edge, the grid everywhere else.
    fn layout(&self) -> Layout {
        layout_for_width(self.width)
    }

    /// Whether anything on the wall is moving at `now`, or the last frame
    /// drew it part of the way and the frame that ends the move is owed.
    #[must_use]
    pub fn animating(&self, now: u64) -> bool {
        self.drawn_moving || self.moving(now)
    }

    /// Whether anything on the wall is on its way at `now`.
    fn moving(&self, now: u64) -> bool {
        self.shown_width.moving(now) || self.zoom.moving(now) || self.slide.moving(now) || self.hover.moving(now) || self.leave.moving(now)
    }
}

#[cfg(test)]
mod tests;
