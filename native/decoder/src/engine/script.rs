//! A script's batch applied to the open page (the script API's
//! specification sections 3.2 and 11.2; DEC-7247 item 5, TODO-7293 step
//! 4; the security review's finding S-08, TODO-7274).
//!
//! **A script's output never takes the channel's stream path.** A batch
//! holds typed drawing commands and nothing that names a page. Here each
//! section becomes the open page's teletext packets, built by this
//! process, or a change of the open sub-page's picture in the typed form
//! the animation applies ([`Held`]): never a record's bytes, so a script
//! process that has been subverted cannot make this process read a
//! `SCRIPT_REF`, a redirect, links, a rule table, an index or any other
//! channel record, cannot write a row 0 or 24, and cannot touch another
//! page of the store. The page and the sub-code are the caller's, the
//! decoder's own knowledge of which page is open.
//!
//! **One atomic frame.** Everything a batch changes is applied inside one
//! call, before anything of the page is drawn again: the teletext packets
//! first, then the picture's changes in the batch's order. That is the
//! FRAME begin and end around a step, without the records.

use neoteletext_core::consts::{
    C4_ERASE, CELL_HEIGHT, CELL_WIDTH, COLOUR_MAP_DEFAULTS, COLOUR_WORDS, COLUMNS, DATA_BYTES, DESIGNATION_CODES, DESIGNATION_LEVEL_35_DATA,
    HEADER_DISPLAY_BYTES, NO_SECOND_G0, PACKET_ENHANCEMENT, ROWS, SPACE, TRIPLETS_PER_PACKET,
};
use neoteletext_core::ecc::with_odd_parity;
use neoteletext_core::packet::{Packet, PacketMeta, PageEnhancement, PageFormat, Triplet, TripletFunction, encode};
use neoteletext_core::sprites::{Animation, Sprites};
use neoteletext_core::types::{ColourWords, ControlBits, DefaultColourFields, Designations, PageAddress, PresentationFields, Rgb12, SidePanelFields, SubCode};
use protocol::script::batch::{FIRST_DEFINABLE_ENTRY, FIRST_SCRIPT_ROW, LAST_SCRIPT_ROW, MAX_SCRIPT_ROWS, NaplpsObject, NaplpsObjectKind, TeletextSettings};
use protocol::script::{Batch, Renderer};

use super::Engine;
use crate::animation::frames::{Held, Language};

/// The generation of the stream a script starts on a sub-page that had
/// none: the first a channel's record may name.
const FIRST_GENERATION: u16 = 1;
/// The kind of the Termination Marker that ends a page's local
/// enhancement data and all of its enhancement (EN 300 706 clause
/// 12.3.1, Table 28, row address 63 mode 11111: no more objects, last
/// X/26).
const TERMINATION_END: u8 = 0b111;
/// Where a stored row 0 keeps the header's 32 display bytes (the engine's
/// `StoredPage::cells`: "row 0 columns 8 to 39 hold header bytes 14 to
/// 45").
const HEADER_DISPLAY_COLUMN: usize = COLUMNS - HEADER_DISPLAY_BYTES;
/// The page function and coding of an ordinary page (EN 300 706 Table 4:
/// a basic Level 1 page, 7 bits with odd parity).
const BASIC_PAGE: PageFormat = PageFormat { function: 0, coding: 0 };

/// The most sub-pages whose page file's look is kept for a new page
/// context to start on: one for each page a channel can name a script for
/// (the engine's `MAX_SCRIPT_PAGES`), the oldest let go of first. Each is
/// about two kilobytes, so the whole is bounded near 1.6 MB, and a sub-page
/// whose file gave it sprites or animation state holds a copy of them too,
/// boxed, the size the animation module gives a sub-page's (about three
/// kilobytes): at most about 4 MB in all.
pub const MAX_PAGE_FILE_LOOKS: usize = neoteletext_web::scripts::MAX_SCRIPT_PAGES;

/// What a teletext sub-page showed as its page file gave it, in the parts
/// a script's frame writes (section 11.2): rows 1 to 23, its packets
/// X/28/0 and X/28/4 and its local enhancement data, X/26, with the
/// sprites and animation state a script's batch replaces (sections 5.7 and
/// 11.2: `SPRITES` and `ANIMATE`). A JavaScript page's is the blank page it
/// opened with (section 12.3).
#[derive(Clone, Debug)]
pub struct PageFileLook {
    /// Rows [`FIRST_SCRIPT_ROW`] to [`LAST_SCRIPT_ROW`], raw with parity,
    /// as the store holds them.
    rows: [[u8; COLUMNS]; MAX_SCRIPT_ROWS],
    /// Its packet X/28/0, when it had one.
    page_data: Option<PageEnhancement>,
    /// Its packet X/28/4, CLUTs 0 and 1, when it had one: a script's
    /// settings write one when they redefine an entry of them
    /// (`Engine::script_level35_data`).
    page_data_level35: Option<PageEnhancement>,
    /// Its packets X/26 in order of designation code, each a whole one.
    enhancement: Vec<Triplet>,
    /// Its sprites and the animation state of its sprites and controls,
    /// as its page file's records left them, when anything was kept of
    /// them: a script's sprites and operations are held beside the stored
    /// page, not in it, so the page file's packets alone would leave them
    /// on screen (DEC-7923's known gap).
    animation: Option<Box<(Sprites, Animation)>>,
}

/// An X/28/0 with no field: what the page's own header bits and the
/// receiver's defaults give, as a page with no packet X/28/0 has.
const NO_FIELDS: PresentationFields = PresentationFields { designations: None, side_panels: None, colour_words: None, colours: None };
/// A sound a script plays is at the fade the audio profile allows at
/// least, in milliseconds (EN 300 708 Table 19 has no shorter).
pub(super) const SCRIPT_FADE_MS: u16 = 5;

/// The page a batch is applied to: the decoder's own knowledge of what
/// is open, never anything a batch says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptPage {
    /// The open page, `0xMPP`.
    pub page: u16,
    /// Its sub-code.
    pub sub: u16,
    /// What the page context draws in.
    pub renderer: Renderer,
    /// The Table 32 value of the language the script host encodes the
    /// page context's text for; none when the page has no page context.
    pub designation: Option<u8>,
}

/// Why a batch was refused whole (section 11.2): its script host has
/// passed a bound, and is treated as stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotApplied(pub &'static str);

/// The sprites of the engine from a batch's (TODO-7382 step 2(d)), with
/// their frames in one pool, as the engine's frame-pool constructor
/// `Sprites::new` takes them (DEC-8017): each frame the object the script
/// host named, with the fields of an Object Invocation triplet (ANIM-7).
/// None when the engine could not hold them: a sprite with no frame or
/// more than a sprite has, more frames than a sub-page pools, or a set
/// `Sprites::new` refuses.
fn sprites_of(declared: &[protocol::script::batch::Sprite]) -> Option<(Vec<neoteletext_core::sprites::Sprite>, Vec<neoteletext_core::sprites::FrameRef>)> {
    use neoteletext_core::sprites::{FrameSpan, Sprite, Sprites};
    let (mut sprites, mut frames) = (Vec::new(), Vec::new());
    for each in declared {
        let sprite = Sprite {
            shown: each.shown,
            detectable: each.detectable,
            layer: each.layer,
            order: each.order,
            ..Sprite::new(each.number, (each.row, each.column), (each.height, each.width), FrameSpan::new(0, 0))
        };
        crate::animation::teletext::pooled(&mut sprites, &mut frames, sprite, each.frames.iter().copied().map(Some))?;
    }
    Sprites::new(&sprites, &frames).ok()?;
    Some((sprites, frames))
}

/// An object of the NAPLPS renderer from a batch's.
fn naplps_object(object: &NaplpsObject) -> naplps::Object {
    let [hover, pressed, alternative] = object.looks;
    naplps::Object {
        number: object.number,
        kind: match object.kind {
            NaplpsObjectKind::Macro => naplps::ObjectKind::Macro,
            NaplpsObjectKind::Region => naplps::ObjectKind::Region,
        },
        shown: object.shown,
        detectable: object.detectable,
        layer: object.layer,
        order: object.order,
        x: object.x,
        y: object.y,
        width: object.width,
        height: object.height,
        origin_x: object.origin.0,
        origin_y: object.origin.1,
        cover: object.cover,
        hover,
        pressed,
        alternative,
        frames: object.frames.clone(),
        label: object.label.clone(),
    }
}

/// The sixteen colour words from `first`, CLUTs 0 and 1 or 2 and 3: each
/// entry the settings redefine, the others at their defaults (EN 300 706
/// Table 30), since a settings section is whole.
fn colour_words(settings: &TeletextSettings, first: u8) -> ColourWords {
    let mut words = [Rgb12(0); COLOUR_WORDS];
    for (word, default) in words.iter_mut().zip(COLOUR_MAP_DEFAULTS.iter().skip(usize::from(first))) {
        *word = Rgb12(*default);
    }
    for (entry, colour) in &settings.colours {
        if let Some(word) = entry.checked_sub(first).and_then(|at| words.get_mut(usize::from(at))) {
            *word = Rgb12(*colour);
        }
    }
    words
}

/// The packets X/26 of a page's whole local enhancement data (TODO-7362
/// item 2(b)): thirteen triplets each from designation code 0, the last
/// filled with the Termination Marker, which also ends the data when the
/// script host's own last triplet is not one. No triplets is one packet
/// of the marker alone, so that the page has no enhancement and whatever
/// its page file gave is no longer read: a receiver stops at the marker
/// (clause 12.3.1).
fn enhancement_packets(magazine: neoteletext_core::types::Magazine, triplets: impl IntoIterator<Item = Triplet>) -> Vec<Packet> {
    let end = TripletFunction::Termination { kind: TERMINATION_END }.to_triplet();
    let mut all: Vec<Triplet> = triplets.into_iter().collect();
    if all.last() != Some(&end) {
        all.push(end);
    }
    (0_u8..)
        .zip(all.chunks(TRIPLETS_PER_PACKET))
        // The batch holds at most the page's local triplets, which fill
        // the sixteen designation codes; the marker added after a full
        // sixteenth packet has no code, and a receiver ends there anyway.
        .take(DESIGNATION_CODES)
        .map(|(designation, chunk)| {
            let mut packet = [end; TRIPLETS_PER_PACKET];
            for (slot, triplet) in packet.iter_mut().zip(chunk) {
                *slot = *triplet;
            }
            encode::triplet_packet(magazine, PACKET_ENHANCEMENT, designation, &packet)
        })
        .collect()
}

/// The cell of a teletext page under the pixel `x`, `y` of its picture
/// (section 4.4: on a teletext page a pointer's place is its cell): its
/// column and its row.
#[must_use]
pub fn cell_at(x: u16, y: u16) -> (u8, u8) {
    let cell = |pixel: u16, size: usize, cells: usize| {
        let at = usize::from(pixel).checked_div(size).unwrap_or(0).min(cells.saturating_sub(1));
        u8::try_from(at).unwrap_or(0)
    };
    (cell(x, CELL_WIDTH, COLUMNS), cell(y, CELL_HEIGHT, ROWS))
}

impl Engine {
    /// What the sub-page `sub` of `page` is drawn in now, or none when
    /// the decoder holds nothing of it: a JavaScript page before its
    /// first batch (section 12.3).
    #[must_use]
    pub fn script_renderer(&self, page: u16, sub: u16) -> Option<Renderer> {
        if self.regis.stream_end(page, sub).is_some() {
            Some(Renderer::Regis)
        } else if self.naplps.stream_end(page, sub).is_some() {
            Some(Renderer::Naplps)
        } else {
            let address = PageAddress::from_mpp(page)?;
            self.decoder.store().get(address, SubCode::new(sub)).map(|_| Renderer::Teletext)
        }
    }

    /// Whether the page `page`, at sub-code `sub`, has something the
    /// decoder holds to show: a page of its own, or, for sub-code 0, a
    /// page file of sub-pages. A page of sub-pages has a page file
    /// (`NNN.t42` holds its first sub-page) and no sub-page 0, so the
    /// channel file's script keyed by the bare number does not make it a
    /// JavaScript page (script-api.md section 12.3: one whose `NNN.tti`
    /// and `NNN.t42` are both absent). Made blank, its sub-page 0 would be
    /// shown in place of the sub-pages its file brought.
    pub fn script_page_held(&self, page: u16, sub: u16) -> bool {
        self.script_renderer(page, sub).is_some()
            || (sub == 0 && PageAddress::from_mpp(page).is_some_and(|address| self.decoder.store().subcodes(address).next().is_some()))
    }

    /// What each fetched page file read since the last call says of its
    /// script (script-api.md section 12.4): its page and sub-code, and
    /// the name its `JS` line or `SCRIPT_REF` record gives, or none for a
    /// TTI page with no such line. Page bytes of a push connection are
    /// never among them (DEC-7282 item 10).
    pub fn take_script_names(&mut self) -> Vec<(u16, u16, Option<String>)> {
        core::mem::take(&mut self.script_names)
    }

    /// The header packet that addresses the sub-page for a script's
    /// packets: the page's own control bits without erasure, and the
    /// display bytes its row 0 holds, so that row 0 is as it was. For a
    /// JavaScript page, which has none, a blank header.
    fn script_header(&self, address: PageAddress, sub: u16) -> Option<Packet> {
        let subcode = SubCode::new(sub);
        let stored = self.decoder.store().get(address, subcode);
        let mut display = [with_odd_parity(SPACE); HEADER_DISPLAY_BYTES];
        if let Some(held) = stored.and_then(|stored| stored.cells.first()).and_then(|row| row.get(HEADER_DISPLAY_COLUMN..)) {
            for (slot, byte) in display.iter_mut().zip(held) {
                *slot = *byte;
            }
        }
        let control = ControlBits(stored.map_or(0, |stored| stored.control.0) & !C4_ERASE);
        encode::header(address.magazine, address.page, subcode, control, &display)
    }

    /// The packet X/28/0 format 1 of the sub-page (TODO-7362 item 2(c)):
    /// the designation of the page context's language, which the script
    /// host encodes text for, and the batch's settings whole (its default
    /// colours, Black Background Colour Substitution, Colour Table
    /// Re-mapping, side panels and CLUTs 2 and 3), or with no settings
    /// the page's own as they stand (EN 300 706 Table 4).
    fn script_page_data(&self, at: ScriptPage, address: PageAddress, settings: Option<&TeletextSettings>) -> Packet {
        let stored = self.decoder.store().get(address, SubCode::new(at.sub)).and_then(|stored| stored.page_data);
        let mut fields = stored.map_or(PresentationFields { designations: None, side_panels: None, colour_words: None, colours: None }, |data| data.fields);
        if let Some(default) = at.designation {
            fields.designations = Some(Designations { default, second: fields.designations.map_or(NO_SECOND_G0, |held| held.second) });
        }
        if let Some(settings) = settings {
            fields.colour_words = Some(colour_words(settings, FIRST_DEFINABLE_ENTRY));
            fields.colours = Some(DefaultColourFields {
                screen: settings.screen_colour,
                row: settings.row_colour,
                black_background_substitution: settings.substitution,
                remapping: settings.remapping,
            });
            fields.side_panels = settings.side_panels.map(|panels| SidePanelFields {
                left: panels.left,
                right: panels.right,
                status_flag: panels.status_flag,
                left_columns: panels.left_columns,
            });
        }
        encode::page_enhancement(address.magazine, 0, BASIC_PAGE, &fields)
    }

    /// The packet X/28/4 of the sub-page, CLUTs 0 and 1 (EN 300 706 Table
    /// 10, clause 12.4), which a Level 3.5 decoder reads: when the
    /// settings redefine an entry of them, or the sub-page holds one
    /// already, which the settings' defaults then replace. Its other
    /// fields are left out: X/28/0 format 1 comes first wherever both
    /// carry one (Annex C.4 rule 1).
    fn script_level35_data(&self, at: ScriptPage, address: PageAddress, settings: &TeletextSettings) -> Option<Packet> {
        let held = self.decoder.store().get(address, SubCode::new(at.sub)).is_some_and(|stored| stored.page_data_level35.is_some());
        let redefines = settings.colours.iter().any(|(entry, _)| *entry < FIRST_DEFINABLE_ENTRY);
        let fields = PresentationFields { designations: None, side_panels: None, colour_words: Some(colour_words(settings, 0)), colours: None };
        (held || redefines).then(|| encode::page_enhancement(address.magazine, DESIGNATION_LEVEL_35_DATA, BASIC_PAGE, &fields))
    }

    /// The teletext packets of a batch for the open sub-page: its header,
    /// its packet X/28/0, its packets X/26 and the rows the batch
    /// carries, rows 1 to 23 only, which the batch's reader holds each
    /// row to.
    fn script_packets(&self, at: ScriptPage, address: PageAddress, batch: &Batch, designate: bool) -> Vec<Packet> {
        let mut packets = Vec::new();
        let Some(header) = self.script_header(address, at.sub) else { return packets };
        packets.push(header);
        if designate || batch.teletext_settings.is_some() {
            packets.push(self.script_page_data(at, address, batch.teletext_settings.as_ref()));
        }
        if let Some(packet) = batch.teletext_settings.as_ref().and_then(|settings| self.script_level35_data(at, address, settings)) {
            packets.push(packet);
        }
        if let Some(triplets) = &batch.teletext_enhancement {
            packets.extend(enhancement_packets(
                address.magazine,
                triplets.iter().map(|triplet| Triplet { address: triplet.address, mode: triplet.mode, data: triplet.data }),
            ));
        }
        for row in batch.teletext_rows.iter().flatten() {
            let mut bytes = [with_odd_parity(SPACE); DATA_BYTES];
            for (slot, code) in bytes.iter_mut().zip(&row.codes) {
                *slot = with_odd_parity(*code);
            }
            packets.push(encode::row(address.magazine, row.row, &bytes));
        }
        packets
    }

    /// Where a script's bytes for `language` go on in the open sub-page's
    /// stream: its generation and the offset of its next byte. With
    /// `fresh`, or when the sub-page holds no stream, a new generation
    /// from its first byte (section 13 items 3 and 4).
    fn script_stream(&self, at: ScriptPage, language: Language, fresh: bool) -> (u16, u32) {
        let end = match language {
            Language::Regis => self.regis.stream_end(at.page, at.sub),
            Language::Naplps => self.naplps.stream_end(at.page, at.sub),
        };
        match end {
            Some((generation, next)) if !fresh => (generation, next),
            // Generation 0 names no stream.
            Some((generation, _)) => (generation.checked_add(1).unwrap_or(FIRST_GENERATION), 0),
            None => (FIRST_GENERATION, 0),
        }
    }

    /// The page context of a JavaScript page opens (section 12.3: the
    /// page opens blank, however it was reached). Its ReGIS stream is its
    /// script's alone, and the script host begins it again from an empty
    /// scene and its first drawing number: what an earlier visit's script
    /// drew ends here, so that the script's first bytes begin a stream of
    /// their own and nothing of the earlier visit shows under them
    /// (TODO-7424). A NAPLPS stream's new generation is the script
    /// host's own to ask for, with its first bytes.
    pub fn script_begins_again(&mut self, at: ScriptPage) {
        if at.renderer == Renderer::Regis {
            self.regis.forget(at.page, at.sub);
        }
    }

    /// A JavaScript page opens blank (section 12.3): a teletext page of
    /// no rows, so that there is a page to show and to draw on. A page
    /// the decoder already holds is left as it is.
    pub fn script_blank_page(&mut self, at: ScriptPage) -> Vec<(u16, String)> {
        if at.renderer != Renderer::Teletext || self.script_renderer(at.page, at.sub).is_some() {
            return Vec::new();
        }
        let Some(header) = PageAddress::from_mpp(at.page).and_then(|address| self.script_header(address, at.sub)) else { return Vec::new() };
        self.push_all(&[(header, PacketMeta::default())]);
        self.complete();
        self.arrivals()
    }

    /// A page context opens on the teletext sub-page `at`: what a script
    /// wrote on it since its page file came is undone, and the sub-page
    /// shows its page file's rows, packet X/28/0 and local enhancement
    /// data again, so that the new context's frames draw over the page
    /// file, as on its first visit, and not over an earlier visit's
    /// picture. The page file is shown first, exactly as with no script
    /// (section 12.3); the script host's copy of the plane starts blank
    /// and sends only the rows that differ from it (section 5.1), so a row
    /// the new script leaves blank would otherwise go on showing what an
    /// earlier context wrote there (TODO-7902: page 126's article lines
    /// twice, two rows apart). A JavaScript page goes back to the blank
    /// page it opened with. Gives the pages that arrived.
    pub fn script_page_file_again(&mut self, at: ScriptPage) -> Vec<(u16, String)> {
        if at.renderer != Renderer::Teletext {
            return Vec::new();
        }
        let Some(look) = self.page_file_looks.remove(&(at.page, at.sub)) else { return Vec::new() };
        let Some(address) = PageAddress::from_mpp(at.page) else { return Vec::new() };
        let Some(header) = self.script_header(address, at.sub) else { return Vec::new() };
        let magazine = address.magazine;
        let mut packets = vec![header];
        let (format, fields) = look.page_data.map_or((BASIC_PAGE, NO_FIELDS), |data| (data.format.unwrap_or(BASIC_PAGE), data.fields));
        packets.push(encode::page_enhancement(magazine, 0, format, &fields));
        // The store keeps an X/28/4 until the page's file comes again, so
        // one a closed context's settings wrote is answered: the page
        // file's own, or, where it had none, CLUTs 0 and 1 at their
        // defaults (EN 300 706 Table 30), what a page with none shows.
        let written_level35 = self.decoder.store().get(address, SubCode::new(at.sub)).is_some_and(|stored| stored.page_data_level35.is_some());
        let level35 = match look.page_data_level35 {
            Some(data) => Some((data.format.unwrap_or(BASIC_PAGE), data.fields)),
            None => {
                written_level35.then(|| (BASIC_PAGE, PresentationFields { colour_words: Some(colour_words(&TeletextSettings::default(), 0)), ..NO_FIELDS }))
            }
        };
        if let Some((format, fields)) = level35 {
            packets.push(encode::page_enhancement(magazine, DESIGNATION_LEVEL_35_DATA, format, &fields));
        }
        packets.extend(enhancement_packets(magazine, look.enhancement.iter().copied()));
        for (row, bytes) in (FIRST_SCRIPT_ROW..=LAST_SCRIPT_ROW).zip(&look.rows) {
            packets.push(encode::row(magazine, row, bytes));
        }
        let packets: Vec<(Packet, PacketMeta)> = packets.into_iter().map(|packet| (packet, PacketMeta::default())).collect();
        self.push_all(&packets);
        self.complete();
        // The sprites and the state of the sprites and controls are held
        // beside the stored page: a closed context's sprites would
        // otherwise go on showing, and its pointer events find them, over
        // the page file (section 12.3).
        self.animation.teletext.put_back(at.page, at.sub, look.animation.map(|kept| *kept));
        self.arrivals()
    }

    /// Keeps what the sub-page `at` shows before a script's frame first
    /// writes on it since its page file came ([`PageFileLook`]).
    fn keep_page_file_look(&mut self, at: ScriptPage, address: PageAddress) {
        let key = (at.page, at.sub);
        if self.page_file_looks.contains_key(&key) {
            return;
        }
        let Some(stored) = self.decoder.store().get(address, SubCode::new(at.sub)) else { return };
        let mut rows = [[with_odd_parity(SPACE); COLUMNS]; MAX_SCRIPT_ROWS];
        for (kept, held) in rows.iter_mut().zip(stored.cells.iter().skip(usize::from(FIRST_SCRIPT_ROW))) {
            *kept = *held;
        }
        // The designation codes received, in order; a triplet that did not
        // decode is left out.
        let present = |code: &u32| 1_u16.checked_shl(*code).is_some_and(|bit| stored.enhancements_present & bit != 0);
        let enhancement = (0_u32..)
            .zip(stored.enhancements.iter().take(DESIGNATION_CODES))
            .filter(|(code, _)| present(code))
            .flat_map(|(_, packet)| packet.iter().flatten().copied())
            .collect();
        let animation = self.animation.teletext.kept(at.page, at.sub).map(Box::new);
        let look = PageFileLook { rows, page_data: stored.page_data, page_data_level35: stored.page_data_level35, enhancement, animation };
        while self.page_file_looks.len() >= MAX_PAGE_FILE_LOOKS {
            self.page_file_looks.pop_first();
        }
        self.page_file_looks.insert(key, Box::new(look));
    }

    /// The page files of these packets came: what their sub-pages showed
    /// is theirs now, and a look kept from before is let go of.
    pub(super) fn page_files_came(&mut self, packets: &[(Packet, PacketMeta)]) {
        if self.page_file_looks.is_empty() {
            return;
        }
        for (packet, _) in packets {
            if let Some(key) = super::feed::header_key(packet) {
                self.page_file_looks.remove(&key);
            }
        }
    }

    /// Applies `batch` to the page `at` as one atomic frame, and gives
    /// the pages that arrived. With `designate`, the page's packet X/28/0
    /// is written with the page context's language even when the batch
    /// carries no settings: the first time the script writes the page.
    ///
    /// # Errors
    /// When the batch carries a section of another renderer than the
    /// page's: nothing of it is applied.
    pub fn apply_script(&mut self, at: ScriptPage, batch: &Batch, designate: bool) -> Result<Vec<(u16, String)>, NotApplied> {
        let teletext = batch.teletext_rows.is_some() || batch.teletext_enhancement.is_some() || batch.teletext_settings.is_some() || batch.sprites.is_some();
        let naplps = batch.naplps.is_some() || batch.naplps_objects.is_some();
        let foreign = match at.renderer {
            Renderer::Teletext => batch.regis.is_some() || naplps,
            Renderer::Regis => teletext || naplps,
            Renderer::Naplps => teletext || batch.regis.is_some(),
        };
        if foreign {
            return Err(NotApplied("a batch carried a section of another renderer than the open page's"));
        }
        let address = PageAddress::from_mpp(at.page).ok_or(NotApplied("the open page has no address"))?;
        // The teletext packets first, whole into the store, so that an
        // ANIMATE operation of the same batch finds the controls the new
        // enhancement data gives (TODO-7362 item 2(d)).
        // A batch whose sprite the engine could not hold is refused whole,
        // before anything of it is applied.
        let sprites = match &batch.sprites {
            Some(declared) => Some(
                sprites_of(declared).ok_or(NotApplied("a batch's sprites are more than a sub-page holds, or one has no frame or more than a sprite has"))?,
            ),
            None => None,
        };
        // A batch of sprites or operations alone changes the page too: its
        // page file's look is kept before it, as before rows.
        if at.renderer == Renderer::Teletext && (batch.sprites.is_some() || batch.animate.is_some()) {
            self.keep_page_file_look(at, address);
        }
        if batch.teletext_rows.is_some() || batch.teletext_enhancement.is_some() || batch.teletext_settings.is_some() {
            let packets: Vec<(Packet, PacketMeta)> =
                self.script_packets(at, address, batch, designate).into_iter().map(|packet| (packet, PacketMeta::default())).collect();
            self.keep_page_file_look(at, address);
            self.push_all(&packets);
            self.complete();
        }
        let (page, sub) = (at.page, at.sub);
        let mut items = Vec::new();
        if let Some(data) = &batch.regis {
            let (generation, offset) = self.script_stream(at, Language::Regis, false);
            items.push(Held::Stream { language: Language::Regis, page, sub, generation, offset, data: data.clone() });
        }
        if let Some(append) = &batch.naplps {
            let (generation, offset) = self.script_stream(at, Language::Naplps, append.new_generation);
            items.push(Held::Stream { language: Language::Naplps, page, sub, generation, offset, data: append.bytes.clone() });
        }
        if let Some(cast) = &batch.naplps_objects {
            // The objects are the generation's the batch's bytes went to.
            let (generation, _) = self.script_stream(at, Language::Naplps, batch.naplps.as_ref().is_some_and(|append| append.new_generation));
            items.push(Held::Objects {
                page,
                sub,
                generation,
                scope: if cast.one { crate::naplps::Scope::Merge } else { crate::naplps::Scope::Whole },
                title: (!cast.one && !cast.title.is_empty()).then(|| cast.title.clone()),
                objects: cast.objects.iter().map(naplps_object).collect(),
            });
        }
        // The sprites after their objects and before the operations on
        // them (TODO-7382 step 2(e)): declaring them forgets every
        // sprite's animation state, as the engine's record does, since
        // the script host says each sprite's state again after it.
        if let Some((sprites, frames)) = sprites {
            items.push(Held::Sprites { page, sub, sprites, frames });
        }
        if let Some(operations) = &batch.animate {
            items.push(Held::Animate { page, sub, operations: operations.clone() });
        }
        // The base of a script's ReGIS page draws by time as well as by its
        // bytes (the limits audit's R-1, DEC-8351), granted before the
        // step's bytes are read.
        if at.renderer == Renderer::Regis {
            let now = self.now_us();
            self.regis.tell_time(now);
            self.regis.grant_script(page, sub);
        }
        // Fed and forgotten (section 13 item 3): a script's bytes are not
        // kept as the sub-page's source, which is its page file's.
        self.apply_held_kept(items, false);
        Ok(self.arrivals())
    }

    /// The NAPLPS stream the open sub-page `at` draws and the renderer's
    /// work on it so far (DEC-8009 item 2), or none for a page not drawn
    /// in NAPLPS.
    #[must_use]
    pub fn script_naplps_drawn(&self, at: ScriptPage) -> Option<((u16, u16, u16), u64)> {
        (at.renderer == Renderer::Naplps).then(|| self.naplps.drawn_work(at.page, at.sub)).flatten()
    }

    /// The numbered drawings of the open ReGIS sub-page whose painting a
    /// script watches (the batch's section WATCH, at most the renderer's
    /// `MAX_WATCHED_PAINTINGS`).
    pub fn script_watch(&mut self, at: ScriptPage, drawings: &[i32]) {
        match at.renderer {
            Renderer::Regis => {
                let drawings: Vec<u16> = drawings.iter().filter_map(|handle| u16::try_from(*handle).ok()).filter(|number| *number != 0).collect();
                self.regis.set_watch((!drawings.is_empty()).then_some(((at.page, at.sub), drawings, false)));
            }
            // A NAPLPS page has one thing that is painted: its backdrop,
            // the whole picture of the stream (section 7.2).
            Renderer::Naplps => self.naplps.set_watch(drawings.contains(&protocol::script::naplps::BACKDROP_HANDLE).then_some((at.page, at.sub))),
            Renderer::Teletext => {}
        }
    }

    /// The watched things of the open sub-page that became whole since
    /// the last call, by their handles (section 11.2): a ReGIS drawing's
    /// is its number; a NAPLPS page's backdrop is painted when
    /// everything appended is drawn and every WAIT has passed.
    pub fn script_painted(&mut self, at: ScriptPage) -> Vec<i32> {
        match at.renderer {
            Renderer::Regis => self.regis.take_painted(at.page, at.sub).into_iter().map(i32::from).collect(),
            Renderer::Naplps if self.naplps.take_backdrop_painted(at.page, at.sub) => vec![protocol::script::naplps::BACKDROP_HANDLE],
            Renderer::Naplps | Renderer::Teletext => Vec::new(),
        }
    }

    /// What is under the pointer at `x`, `y` of the open page's picture,
    /// by the script host's handles, topmost first (section 4.4): a ReGIS
    /// drawing and its ancestors, a NAPLPS picture's objects, or on a
    /// teletext page the control of its page file under the cell.
    #[must_use]
    pub fn script_pick(&self, at: ScriptPage, x: u16, y: u16) -> Vec<i32> {
        match at.renderer {
            Renderer::Regis => {
                let mut things = Vec::new();
                let mut drawing = self.regis.drawing_at(at.page, Some(at.sub), x, y);
                while drawing != 0 && things.len() < regis::limits::MAX_DRAWING_DEPTH {
                    things.push(i32::from(drawing));
                    drawing = self.regis.parent(at.page, Some(at.sub), drawing);
                }
                things
            }
            Renderer::Naplps => {
                // The renderer gives the objects in drawing order, the
                // topmost last; a script is given the topmost first, each
                // by the script host's handle for an object of the cast,
                // which is made from the object's number (TODO-7425: the
                // bare number names nothing to the script host, and a
                // press reached no component).
                let mut objects = [0_u16; neoteletext_rules::limits::MAX_POINTER_OBJECTS];
                let count = self.naplps.objects_at(at.page, Some(at.sub), x, y, &mut objects);
                objects.iter().take(count).rev().map(|object| protocol::script::naplps::object_handle(*object)).collect()
            }
            Renderer::Teletext => {
                let (column, row) = cell_at(x, y);
                // Section 4.3: only a detectable sprite takes part in
                // pointer events.
                let mut things = self.teletext_sprites_at(at, (column, row), true);
                let controls = self.stored(at.page, Some(at.sub)).map_or(neoteletext_core::controls::Controls::NONE, neoteletext_core::controls::controls);
                let hit = controls.list.as_slice().iter().find(|control| control.contains(row, column));
                things.extend(hit.and_then(|control| protocol::script::teletext::control_handle(control.row, control.column)));
                things
            }
        }
    }

    /// The sprites of the open teletext page whose rectangle holds the
    /// cell at `column`, `row`, by their numbers, topmost first: the last
    /// drawn of the placements, which are in drawing order (section 4.4;
    /// ANIM-8, ANIM-13). With `detectable_only`, those that are
    /// detectable alone, as pointer events take; without it every one,
    /// as the wheel takes a sprite by its `wheel` attribute alone
    /// (section 4.3).
    pub(super) fn teletext_sprites_at(&self, at: ScriptPage, (column, row): (u8, u8), detectable_only: bool) -> Vec<i32> {
        let inside = |placement: &&neoteletext_core::sprites::Placement| {
            let (left, top) = (placement.column, placement.row);
            let (across, down) = (i16::from(column).saturating_sub(left), i16::from(row).saturating_sub(top));
            (placement.detectable || !detectable_only) && (0..i16::from(placement.width)).contains(&across) && (0..i16::from(placement.height)).contains(&down)
        };
        let placements = self.animation.teletext.get(at.page, at.sub).map(crate::animation::teletext::SubPage::placements).unwrap_or_default();
        placements.as_slice().iter().rev().filter(inside).map(|placement| i32::from(placement.number)).collect()
    }
}

/// A script's play flags (version 2: `loop` and `after`) as the audio
/// profile's CONTROL flags.
pub(super) const fn play_flags(flags: u8) -> u8 {
    use neoteletext_audio::record::{FLAG_AFTER_CURRENT, FLAG_LOOP};
    use protocol::script::sound::{PLAY_AFTER, PLAY_LOOP};
    (if flags & PLAY_LOOP != 0 { FLAG_LOOP } else { 0 }) | (if flags & PLAY_AFTER != 0 { FLAG_AFTER_CURRENT } else { 0 })
}
