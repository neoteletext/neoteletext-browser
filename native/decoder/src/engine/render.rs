//! Drawing a page: its view (reveal, hold, mix, the sub-page), its grid
//! composed at the profile's presentation level, and its palette indices
//! rendered by the engine's row renderer; the pages exported; and a page's
//! Fastext.

use super::feed::ReceiverRow;
use super::{ALL_ROWS, Engine, Exported, PAGE_DOTS, PICTURE, Rendered};
#[cfg(feature = "links")]
use super::{FASTEXT_ROW, Found};
use crate::FlashRates;

#[cfg(feature = "links")]
use crate::links;
use crate::title::title;
use interface_core::canvas::PAGE_WIDTH;
use interface_core::channel::{is_channel_page, page_index};
use neoteletext_core::acq::StoredPage;
use neoteletext_core::charset::{CharRef, CharSet, G2Set};
use neoteletext_core::compose::{compose_level, compose_sprites};
use neoteletext_core::config::Config;
#[cfg(feature = "links")]
use neoteletext_core::consts::FASTEXT_COLOURS;
use neoteletext_core::consts::{CLOCK_BYTES, G2_RIGHT_GUILLEMET, ROWS, SPACE, STATUS_COLUMNS};
use neoteletext_core::controls::apply_animation;
#[cfg(feature = "links")]
use neoteletext_core::controls::{Control, Look, apply_look};
use neoteletext_core::fsm::PageState;
use neoteletext_core::glyphs::GlyphSet;
use neoteletext_core::level1::{DisplayOptions, Glyph, Grid, build_grid};
use neoteletext_core::limits::DECIMAL_DIGIT_MAX;
#[cfg(feature = "links")]
use neoteletext_core::nav::PageLinks;
use neoteletext_core::render::{FlashPhase, IndexBuffer, IndexFormat, RenderOptions, render_rect, render_screen};
use neoteletext_core::types::{CellRect, PageAddress, SubCode};
use neoteletext_image::palette::colour_map_palette;
use protocol::decoder::View;
use protocol::frame::{Bands, PageArea};
use protocol::subpages::{SubPageRange, SubPageRows, SubPageStep};

/// The base of a place's digits in row 0.
const DECIMAL_BASE: usize = DECIMAL_DIGIT_MAX as usize + 1;
/// The highest place row 0 shows as "P100/nn".
const TWO_DIGIT_PLACE: usize = DECIMAL_BASE * DECIMAL_BASE - 1;
/// The highest place shown as "100/nnn", the "P" given up for a digit.
const THREE_DIGIT_PLACE: usize = DECIMAL_BASE * DECIMAL_BASE * DECIMAL_BASE - 1;
/// Shown for a place of four digits, which seven columns cannot hold
/// beside the page number, as the engine's viewer shows it
/// (`STANDARD-LIMITS.md` question 2, open): the place is in the browser's
/// own controls.
const PLACE_TOO_WIDE: &str = "+++";
/// Noto Teletext, the engine's one compiled font (its REQ-FNT-001), which
/// also gives a NAPLPS page the teletext sets' glyphs (REQ-6668).
pub(crate) static GLYPHS: GlyphSet<'static> = GlyphSet::noto_teletext();

// The protocol bounds a page's controls by the engine's own bound.
#[cfg(feature = "links")]
const _: () = assert!(protocol::links::MAX_CONTROLS == neoteletext_core::controls::MAX_CONTROLS);

impl Engine {
    /// The look of an area of `page` under the pointer, or none: the page
    /// is drawn with it until it changes (DOC-1947).
    #[cfg(feature = "links")]
    pub fn set_look(&mut self, page: u16, look: Option<(protocol::links::Area, bool)>) {
        match look {
            Some(look) => self.looks.insert(page, look),
            None => self.looks.remove(&page),
        };
    }

    /// The pages of `showing`, in its order, with nothing to draw at
    /// `now_us`: not received, or with no entry that stands (REQ-1559).
    #[must_use]
    pub fn missing(&self, showing: &[u16], now_us: u64) -> Vec<u16> {
        let cache = self.cache.borrow();
        let drawable = |page: u16| {
            let view = self.views.get(&page).copied().unwrap_or_default();
            self.stored(page, view.subpage).is_some_and(|stored| !self.pushed.contains(&page) || cache.fresh(page, stored.key.subcode.value(), now_us))
        };
        showing.iter().copied().filter(|&page| !drawable(page)).collect()
    }

    /// The group of a page that names none: the channel's, or with none
    /// the receiver's own (the engine's decision E.4).
    pub fn set_region(&mut self, region: Option<u8>) {
        let mut config = *self.decoder.config();
        config.default_region = region.unwrap_or(Config::default().default_region);
        self.decoder.set_config(config);
    }

    /// What is on screen changed (REQ-1558 item 7).
    pub fn screen_changed(&mut self) {
        self.cache.get_mut().screen_changed();
    }

    /// Keeps the change trackers of the pages in `showing` alone: each
    /// holds a grid, and a page shown again is drawn whole, over no frame,
    /// whatever its tracker would have said.
    pub fn keep_trackers(&mut self, showing: &[u16]) {
        self.trackers.get_mut().retain(|page, _| showing.contains(page));
    }

    /// Makes the next frame of `page` report the whole page changed.
    fn forget_tracker(&self, page: u16) {
        if let Some(tracker) = self.trackers.borrow_mut().get_mut(&page) {
            tracker.invalidate();
        }
    }

    /// How `page` is drawn from now on: a page held keeps the version it
    /// shows now (`page-controls.md` section 3, decision 67).
    pub fn set_view(&mut self, view: View) {
        let page = view.page;
        if !view.hold {
            self.held.remove(&page);
        } else if !self.held.contains_key(&page) || self.views.get(&page).map(|before| before.subpage) != Some(view.subpage) {
            let showing = self.stored(page, view.subpage).copied();
            if let Some(stored) = showing {
                self.held.insert(page, Box::new(stored));
            }
        }
        if view == (View { page, ..View::default() }) {
            self.views.remove(&page);
        } else {
            self.views.insert(page, view);
        }
    }

    /// Whether `page` is held (decision 67): its picture, ReGIS or NAPLPS,
    /// is then not replaced, and its animation and cursor do not move,
    /// while its records are still read (renderer parity PAR-32).
    #[must_use]
    pub fn held(&self, page: u16) -> bool {
        self.views.get(&page).is_some_and(|view| view.hold)
    }

    /// The pictures of the sub-page `sub` of `page` on screen, ReGIS and
    /// NAPLPS, that changed since they were last taken and may be sent at
    /// `now_us` (see [`crate::regis::RegisPages::take`] and
    /// [`crate::naplps::NaplpsPages::take`]). None while the page is held
    /// (renderer parity PAR-32, decision 67): what its records drew
    /// meanwhile is owed, and taken at the release.
    pub fn take_pictures(&mut self, page: u16, sub: Option<u16>, now_us: u64) -> (Option<crate::regis::Drawn>, Option<crate::regis::Drawn>) {
        if self.held(page) {
            return (None, None);
        }
        self.regis.tell_time(now_us);
        self.naplps.tell_time(now_us);
        // A picture sub-page no live terminal holds is drawn again from its
        // kept source at once (PAR-34), as a teletext page is from the store,
        // when the renderers' rebuild meters allow a terminal begun afresh
        // (security review of 3 December 2026, P11-2): otherwise at a later
        // paint point, and the kept source is not even read meanwhile.
        if !self.regis.holds(page, sub)
            && !self.naplps.holds(page, sub)
            && self.regis.may_rebuild()
            && self.naplps.may_rebuild()
            && let Some((records, links)) = self.pictures.restore(page, sub, now_us)
        {
            self.apply_held_kept(records, false);
            #[cfg(feature = "links")]
            if let Some(links) = links {
                self.regis.give_links(links);
            }
            #[cfg(not(feature = "links"))]
            let _ = links;
            // A picture drawn again at once is painted again (REQ-7026).
            self.raise_painted();
        }
        (self.regis.take(page, sub, now_us), self.naplps.take(page, sub))
    }

    /// The stored sub-page of `page` to draw: the one chosen, while the
    /// store has it, else the latest.
    pub(super) fn stored(&self, page: u16, subpage: Option<u16>) -> Option<&StoredPage> {
        let address = PageAddress::from_mpp(page)?;
        let store = self.decoder.store();
        // With none chosen, a page the channel pushed opens at its first
        // sub-page: it arrives whole, every sub-page at once, so the last
        // to arrive is no newer than the first, unlike a broadcast's
        // carousel, whose latest is shown.
        let subpage = subpage.map(SubCode::new).or_else(|| self.pushed.contains(&page).then(|| store.first_subpage(address)).flatten());
        subpage.and_then(|subpage| store.get(address, subpage)).or_else(|| store.get(address, SubCode::ANY))
    }

    /// The pages of `pages` whose count of stored sub-pages differs from
    /// what was last said of them, each with its count: 0 once it has one
    /// again (decision 111).
    pub(crate) fn subpage_changes(&mut self, pages: &[u16]) -> Vec<(u16, u16)> {
        let mut changes = Vec::new();
        for &page in pages {
            let count = self.subpage_count(page);
            let listed = if count < 2 { 0 } else { count };
            if self.counts_said.get(&page).copied().unwrap_or(0) != listed {
                if listed == 0 {
                    self.counts_said.remove(&page);
                } else {
                    self.counts_said.insert(page, listed);
                }
                changes.push((page, listed));
            }
        }
        changes
    }

    /// How many sub-pages of `page` the store lists (REQ-NAV-005): a page's
    /// display sub-pages, never a data page's sub-codes (the engine's
    /// REQ-NUM-022 and REQ-NUM-024), counted to the standard's 8,190.
    fn subpage_count(&self, page: u16) -> u16 {
        let Some(address) = PageAddress::from_mpp(page) else { return 0 };
        u16::try_from(self.decoder.store().subpage_count(address).min(neoteletext_core::limits::MAX_SUBPAGES)).unwrap_or(0)
    }

    /// The rows `range` asks for of `page`'s stored sub-pages, in ascending
    /// order, each with a title from its text (decision 111): stepped
    /// through the store, so nothing is held but the rows asked for
    /// (decision 112 item 3).
    pub(crate) fn subpage_rows(&self, page: u16, range: SubPageRange) -> SubPageRows {
        let count = self.subpage_count(page);
        let Some(address) = PageAddress::from_mpp(page) else { return SubPageRows::default() };
        let first = range.first.min(count);
        let rows = self
            .decoder
            .store()
            .subcodes(address)
            .skip(usize::from(first))
            .take(usize::from(range.count))
            .map(|subcode| {
                let subcode = subcode.value();
                let title = self
                    .stored(page, Some(subcode))
                    .map(|stored| title(&self.compose(page, stored, View { page, subpage: Some(subcode), ..View::default() })))
                    .unwrap_or_default();
                (subcode, title)
            })
            .collect();
        SubPageRows { count, first, rows }
    }

    /// The sub-pages of `page` from `shown`, the one drawn: how many, its
    /// place and the sub-pages either side of it, round the list as a
    /// set's sub-page keys go (REQ-NAV-005), each found by stepping
    /// through the store (decision 112 item 4).
    fn subpage_step(&self, page: u16, shown: u16) -> SubPageStep {
        let count = self.subpage_count(page);
        let Some(address) = PageAddress::from_mpp(page) else { return SubPageStep { shown, ..SubPageStep::default() } };
        let store = self.decoder.store();
        let at = SubCode::new(shown);
        let place = store.subpage_place(address, at).and_then(|place| u16::try_from(place.saturating_sub(1)).ok()).filter(|&place| place < count);
        let (previous, next) = if count < 2 {
            (None, None)
        } else {
            let previous = store.previous_subpage(address, at).or_else(|| store.last_subpage(address));
            let next = store.next_subpage(address, at).or_else(|| store.first_subpage(address));
            (previous.map(SubCode::value), next.map(SubCode::value))
        };
        SubPageStep { count, shown, place, previous, next }
    }

    /// Every display page received completely, each with its 25 rows of
    /// stored 7-bit codes and its title: for tools that rebuild channels
    /// from recordings. Only decimal pages: a broadcast's pages with a
    /// hexadecimal digit are mostly data pages, such as TOP's tables
    /// (EN 300 706 clause 9.1, Table 1, note), and make no samples.
    #[must_use]
    pub fn export(&self) -> Vec<Exported> {
        let mut pages: Vec<Exported> = self
            .decoder
            .store()
            .pages()
            .iter()
            .filter(|page| page.state == PageState::Complete && page_index(page.key.address.mpp()).is_some())
            .map(|page| {
                let number = page.key.address.mpp();
                let rows = page.cells.iter().take(ROWS).copied().collect();
                Exported { page: number, rows, title: self.grid(number).map(|(grid, _)| title(&grid)).unwrap_or_default() }
            })
            .collect();
        pages.sort_by_key(|page| page.page);
        pages.dedup_by_key(|page| page.page);
        pages
    }

    /// The page's grid, as the engine composes it for display in its view
    /// (`page-controls.md`), and the stored sub-page it shows.
    pub(super) fn grid(&self, page: u16) -> Option<(Grid, &StoredPage)> {
        let view = self.views.get(&page).copied().unwrap_or_default();
        let stored = match self.held.get(&page) {
            Some(held) => held,
            None => self.stored(page, view.subpage)?,
        };
        Some((self.compose(page, stored, view), stored))
    }

    /// The grid of `stored`, a sub-page of `page`, as `view` draws it.
    pub(super) fn compose(&self, page: u16, stored: &StoredPage, view: View) -> Grid {
        self.compose_with_clock(page, stored, view, self.latest_clock())
    }

    /// [`Engine::compose`] with `clock` in row 0's last columns; with none,
    /// the page's own header's there.
    pub(super) fn compose_with_clock(&self, page: u16, stored: &StoredPage, view: View, clock: Option<[u8; CLOCK_BYTES]>) -> Grid {
        let address = stored.key.address;
        let config = self.decoder.config();
        let magazine = self.decoder.magazine_data(address.magazine);
        let receiver = self.receiver_rows.get(&(page, stored.key.subcode.value()));
        // Row 0 as a set shows it: the receiver's status, "P" and the page
        // number, and the latest clock of any header (the engine's
        // decisions E.10, E.11 and E.121).
        let options = DisplayOptions {
            status: self.status_area(
                page,
                view.subpage.map(|_| stored.key.subcode.value()),
                view.place.filter(|_| view.subpage == Some(stored.key.subcode.value())),
            ),
            clock,
            mix: view.mix,
            row24: receiver.map(ReceiverRow::codes),
            ..DisplayOptions::default()
        };
        let mut grid = Grid::EMPTY;
        build_grid(&mut grid, Some(stored), &magazine, config, &options);
        let lookup = self.decoder.enhancement_lookup();
        let _ = compose_level(&mut grid, stored, &magazine, &lookup, config, &options);
        // The "»" marks, as the engine's viewer places them: Latin G2's
        // right guillemet where the codes hold `>`.
        for &column in receiver.map_or(&[][..], ReceiverRow::marks) {
            if let Some(cell) = grid.cell_mut(ROWS.saturating_sub(1), column) {
                cell.glyph = Glyph::Char(CharRef::new(CharSet::G2(G2Set::Latin), G2_RIGHT_GUILLEMET));
            }
        }
        // The sub-page's sprites over the page, each with its animation
        // state in force, and its controls as that state shows them
        // (animation.md ANIM-8, ANIM-6): the engine core's per-tick
        // sequence, from the placements on. The rows that then differ
        // from the last frame are found by the page's change tracker, as
        // for any other change.
        if let Some(animated) = self.animation.teletext.get(page, stored.key.subcode.value()) {
            let page_grid = grid;
            let drawn = compose_sprites(&mut grid, &page_grid, stored, &magazine, &lookup, config, &options, &animated.placements());
            apply_animation(&mut grid, &neoteletext_core::controls::controls(stored), &animated.animation, &drawn.cells);
        }
        grid
    }

    /// Row 0's columns 0 to 6, as the SAA5246A writes them and the engine's
    /// viewer does (decision E.10): "P" and the page's number, and with a
    /// sub-page chosen, "/" and its place: in the channel's list when the
    /// trusted core gave it (`listed`), else among those stored. A channel's
    /// sub-pages are fetched only when shown or beside the one shown
    /// (decision 112 item 3), so the store's count alone named the third of
    /// three "/02" when only the second and third were held (TODO-8317).
    fn status_area(&self, page: u16, chosen: Option<u16>, listed: Option<u16>) -> [u8; STATUS_COLUMNS] {
        let mut status = [SPACE; STATUS_COLUMNS];
        let text = match chosen {
            Some(subcode) => {
                // A place of three digits gives up the "P", one of four does
                // not fit seven columns (decision E.10).
                let stored = || PageAddress::from_mpp(page).and_then(|address| self.decoder.store().subpage_place(address, SubCode::new(subcode)));
                let place = listed.map(usize::from).or_else(stored).unwrap_or(0);
                if place <= TWO_DIGIT_PLACE {
                    format!("P{page:03X}/{place:02}")
                } else if place <= THREE_DIGIT_PLACE {
                    format!("{page:03X}/{place:03}")
                } else {
                    format!("{page:03X}/{PLACE_TOO_WIDE}")
                }
            }
            None => format!("P{page:03X}"),
        };
        for (slot, byte) in status.iter_mut().zip(text.bytes()) {
            *slot = byte;
        }
        status
    }

    /// The clock of the latest header received, once one has come and while
    /// rolling is on (decision E.121); none, and a page keeps its own.
    pub(crate) fn latest_clock(&self) -> Option<[u8; CLOCK_BYTES]> {
        let clock = *self.decoder.clock();
        (self.decoder.config().rolling_header && clock.iter().any(|&byte| byte != SPACE)).then_some(clock)
    }

    /// Renders the latest sub-page of `page` at the engine's flash phase
    /// for now, in the resolved colour mode, whose palette is the page's
    /// Colour Map of at most 32 colours. The page's own underline is not
    /// drawn: in NeoTeletext an underline means a link, and the browser
    /// draws links itself (decision 42, the engine's decision E.88).
    #[must_use]
    pub fn render(&self, page: u16) -> Option<Rendered> {
        self.render_at(page, self.now_us())
    }

    /// The decoder's configuration, which holds the Level 1 flash timing.
    #[must_use]
    pub fn config(&self) -> &Config {
        self.decoder.config()
    }

    /// Renders `page` at the flash phase of `now_us`, on
    /// [`Engine::now_us`]'s clock.
    #[must_use]
    pub fn render_at(&self, page: u16, now_us: u64) -> Option<Rendered> {
        self.render_into(page, now_us, Vec::new())
    }

    /// [`Engine::render_at`] into `indices`, a page's worth of room kept
    /// from an earlier frame: a flashing page is rendered seven times a
    /// second, and need not take 240 KB afresh each time.
    #[must_use]
    pub fn render_into(&self, page: u16, now_us: u64, indices: Vec<u8>) -> Option<Rendered> {
        self.render_over(page, now_us, None, indices)
    }

    /// [`Engine::render_into`], drawn over `last`, the page's last frame,
    /// when there is one: only the span of cells that changed since it in
    /// each row is drawn again (the engine's ANIM-4 damage repaint, row by
    /// row, which draws dot for dot what drawing the whole page draws), and
    /// the frame says which dots those are ([`Rendered::damage`]), so that
    /// the rest of the page is neither drawn, compared nor sent (TODO-6563
    /// item 3, TODO-8375). The page's
    /// change tracker follows every frame drawn, so `last` must be the last
    /// frame drawn of it, or one the same.
    #[must_use]
    pub fn render_over(&self, page: u16, now_us: u64, last: Option<&[u8]>, mut indices: Vec<u8>) -> Option<Rendered> {
        // Any page a channel may have, a hexadecimal one reached by a link
        // too (REQ-300).
        is_channel_page(page).then_some(())?;
        #[cfg_attr(not(feature = "links"), expect(unused_mut, reason = "only the look under the pointer changes the grid, and it comes with links"))]
        let (mut grid, stored) = self.grid(page)?;
        // A pushed page is drawn only from an entry that stands; a held one
        // is the page as it was when held.
        if self.pushed.contains(&page) && !self.held.contains_key(&page) && !self.cache.borrow_mut().draw(page, stored.key.subcode.value(), now_us) {
            return None;
        }
        // The look under the pointer, on the page's own cells, before the
        // rows that changed are found: the engine's decision E.127.
        #[cfg(feature = "links")]
        if let Some(&(area, pressed)) = self.looks.get(&page) {
            let area = Control { row: area.row, column: area.column, width: area.width, height: area.height };
            apply_look(&mut grid, area, if pressed { Look::Pressed } else { Look::Hover });
        }
        let subcode = stored.key.subcode.value();
        let reveal = self.views.get(&page).is_some_and(|view| view.reveal);
        let config = self.decoder.config();
        // Under reduced motion flash shows its characters steadily in the
        // on phase (renderer parity PAR-33, REQ-754).
        let phase =
            if self.reduced_motion { FlashPhase::STEADY } else { FlashPhase::at_tick(neoteletext_core::consts::presentation_tick_at_us(now_us), config) };
        let render = RenderOptions::resolved(config, reveal, phase).with_underline(false);
        // The sprites are composed into the grid's own cells, so the grid
        // compared says where they moved: the tracker is given none apart.
        // Row by row (TODO-8375): sprites far apart cost their own cells,
        // not the rectangle from one to the other.
        let changed = self.trackers.borrow_mut().entry(page).or_default().damage_rows(&grid, render, None);
        indices.clear();
        let damage = if let Some(last) = last.filter(|last| last.len() == PAGE_DOTS) {
            indices.extend_from_slice(last);
            let mut damage = Bands::default();
            for rect in changed.rects() {
                let mut buffer = IndexBuffer { format: IndexFormat::Bits8, data: &mut indices, stride: usize::from(PAGE_WIDTH) };
                if render_rect(&grid, rect, &GLYPHS, render, &mut buffer).is_err() {
                    // The tracker has moved on to a frame not drawn: the
                    // next is drawn whole.
                    self.forget_tracker(page);
                    return None;
                }
                damage.add(dots_of(rect, render.row_height()));
            }
            damage
        } else {
            indices.resize(PAGE_DOTS, 0);
            let mut buffer = IndexBuffer { format: IndexFormat::Bits8, data: &mut indices, stride: usize::from(PAGE_WIDTH) };
            if render_screen(&grid, ALL_ROWS, &GLYPHS, render, &mut buffer).is_err() {
                self.forget_tracker(page);
                return None;
            }
            Bands::whole()
        };
        let palette: Vec<[u8; 3]> =
            colour_map_palette(&grid.colour_map, &grid.receiver_colours, PICTURE).iter().map(|colour| [colour.r, colour.g, colour.b]).collect();
        #[cfg(feature = "links")]
        let links = {
            let (candidates, numbers) = links::find(&grid, &palette, self.lines.get(page, subcode));
            Found {
                candidates,
                numbers,
                controls: controls(stored),
                fastext: fastext(stored, &grid, self.receiver_rows.get(&(page, stored.key.subcode.value()))),
            }
        };
        let rates = FlashRates::of(&grid);
        Some(Rendered {
            palette,
            screen: grid.screen_colour,
            indices,
            damage,
            flash: (!rates.is_empty() && !self.reduced_motion).then_some((phase, rates)),
            #[cfg(feature = "links")]
            links,
            subpages: self.subpage_step(page, subcode),
        })
    }
}

/// The dots of a rectangle of cells `row_height` lines tall, cut to the
/// page: the engine's own measure (`CellRect::dots_of`).
fn dots_of(rect: CellRect, row_height: usize) -> PageArea {
    let dots = rect.dots_of(row_height);
    let area = PageArea { x: dots.x, y: dots.y, width: dots.width, height: dots.height };
    if area.fits() { area } else { PageArea::WHOLE }
}

/// A page's controls, as the engine finds them in its local enhancement
/// data (DOC-1844). The trusted core checks them again.
#[cfg(feature = "links")]
fn controls(stored: &StoredPage) -> Vec<protocol::links::Area> {
    let found = neoteletext_core::controls::controls(stored);
    found
        .list
        .as_slice()
        .iter()
        .map(|control: &Control| protocol::links::Area { row: control.row, column: control.column, width: control.width, height: control.height })
        .collect()
}

/// A page's Fastext from its packet X/27/0, which the engine writes from a
/// TTI page's link lines too (the engine's REQ-NAV-003), and whether its
/// row 24 is shown as the engine's viewer decides it: drawn, and not boxed
/// away (REQ-SEC-024).
#[cfg(feature = "links")]
fn fastext(stored: &StoredPage, grid: &Grid, receiver: Option<&ReceiverRow>) -> protocol::links::Fastext {
    let links = PageLinks::from_page(stored);
    let target = |link: Option<neoteletext_core::nav::LinkTarget>| {
        let link = link?;
        let page = link.address.mpp();
        is_channel_page(page).then_some(())?;
        let subcode = (!link.subcode.is_any()).then(|| link.subcode.value());
        Some(protocol::links::FastextTarget { page, subcode, service: link.service })
    };
    let [red, green, yellow, cyan] = links.keys;
    let row24 = !grid.boxed_mode && grid.cells.get(FASTEXT_ROW).is_some_and(|row| row.iter().any(|cell| !cell.glyph.is_blank()));
    // `LN` lines give the keys whatever the packets say: a LINKS record's
    // never become an X/27/0 (the engine's REQ-NAV-011).
    let keys = match receiver {
        Some(receiver) => receiver.keys().map(|key| {
            let (page, subcode) = key?;
            is_channel_page(page).then_some(())?;
            Some(protocol::links::FastextTarget { page, subcode, service: None })
        }),
        None => [target(red), target(green), target(yellow), target(cyan), target(links.index)],
    };
    // REQ-SEC-024, DEC-2115: a coloured key follows only a link whose
    // prompt row 24 shows whole, as the engine judges it.
    let shown = if row24 { grid.prompts_shown() } else { [false; FASTEXT_COLOURS.len()] };
    let prompts = grid.cells.get(FASTEXT_ROW).map_or([None; FASTEXT_COLOURS.len()], |row| prompts(row, shown));
    // Before any key is set aside for its prompt: a page whose links are
    // hidden still has links, and only a page with none sends Index to the
    // initial page (REQ-286).
    let linked = keys.iter().any(Option::is_some);
    let mut keys = keys;
    for (key, prompt) in keys.iter_mut().zip(prompts) {
        *key = key.filter(|_| prompt.is_some());
    }
    protocol::links::Fastext { keys, row24, linked, prompts }
}

/// Where row 24 shows each coloured key's prompt, of those `shown`: the
/// cells from the first to the last that draw something in its colour (EN
/// 300 706 clause 12.2.2's red, green, yellow and cyan), as a first column
/// and a length.
#[cfg(feature = "links")]
fn prompts(row: &[neoteletext_core::level1::Cell], shown: [bool; FASTEXT_COLOURS.len()]) -> [Option<(u8, u8)>; FASTEXT_COLOURS.len()] {
    let mut prompts = [None; FASTEXT_COLOURS.len()];
    for ((prompt, colour), shown) in prompts.iter_mut().zip(FASTEXT_COLOURS).zip(shown) {
        let in_colour = |cell: &neoteletext_core::level1::Cell| cell.foreground == colour && !cell.glyph.is_blank();
        *prompt = shown
            .then(|| {
                let first = row.iter().position(in_colour)?;
                let last = row.iter().rposition(in_colour)?;
                Some((u8::try_from(first).ok()?, u8::try_from(last.checked_sub(first)?.checked_add(1)?).ok()?))
            })
            .flatten();
    }
    prompts
}
