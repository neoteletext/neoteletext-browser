//! The makers of the two pipes between a decoder and the trusted core
//! (`crate::decoder`): [`FromDecoder`], as a channel's decoder (the
//! browser's `native/decoder`) and a picture or snapshot decoder can make
//! it, and [`ToDecoder`], as the trusted core (`native/core`'s
//! `trusted_core`) can make it, with the script messages each carries
//! ([`ScriptReport`] and [`ScriptOrder`]) and the rule messages.
//!
//! A kind is a variant's place in its enum's declaration, counted from 0:
//! an index, not a value with a meaning. Each maker holds every field to
//! the bound its producer holds it to, read from the producer's code; a
//! field the producer takes from outside input unchecked is made over its
//! type's whole range, whatever its reader accepts.

#[cfg(feature = "links")]
use interface_core::canvas::{COLUMNS, ROWS};
use interface_core::channel::{PAGES, is_channel_page};
use interface_core::controls::SUBPAGE_ROWS;
use interface_core::picture::{ALIGNS, BACKGROUNDS, FITS, LEVELS, MAX_STATUS, PictureChoice};
use neoteletext_core::consts::{MAX_SCRIPT_NAME, NIBBLE_MASK};
use neoteletext_core::limits::{FIRST_PAGE_ADDRESS, LAST_PAGE_ADDRESS, MAX_SUBPAGES, SUBCODE_ANY, SUBCODE_MASK};
use neoteletext_rules::limits::{FIRST_GENERATION, LAST_SUBCODE, MAX_CONTROL, MAX_ROWS, MAX_RULES, VARIABLES};

use super::Source;
use crate::audio::{Audio, MAX_WATCH_SLOTS};
use crate::decoder::script::{
    ChannelFacts, MAX_LOG_LEVEL, MAX_POINTERS, NavigationCause, PointerClaim, PointerKind, ScriptClaims, ScriptOrder, ScriptPointer, ScriptReport, SourcePiece,
};
use crate::decoder::{
    AudioReceiver, BookmarkEntry, FromDecoder, MAX_BOOKMARK_NAME, MAX_CHANNEL_LOG, MAX_CHUNK, MAX_COLOURS, MAX_WHOLE, PageArea, SnapshotImage, SnapshotRefusal,
    ToDecoder, View,
};
use crate::frame::{BAND_ROWS, MAX_AREAS, PAGE_DOTS};
use crate::picture::{MAX_PICTURE_OUTPUT, MAX_PICTURE_PAGE};
use crate::regis::{
    BAND_LINES, FontPart, MAX_PICK_ORIGINS, MAX_PICK_RUNS, PickOrigin, PictureLanguage, REGIS_COLOURS, RegisArea, RegisPick, RegisPicture, RegisViewer,
    max_font_bytes,
};
use crate::rules::{
    FramePhase, INTEREST_ALL, INTEREST_KEYS, Key, KeyAction, KeyAsk, KeyKind, LEAST_REFRESH_MICROSECONDS, MAX_CUE, MAX_FAULT, MAX_KEY_ASKS, MAX_PAGE_STATE,
    MAX_WHEEL_RECTS, MOST_REFRESH_MICROSECONDS, NO_RULE, PageSub, PointerAction, REPORT_VALUE_BYTES, Report, Reported, RuleCounters, RuleInput, RulesOpen,
    WheelRect, is_fault,
};
use crate::script::{
    ContextId, FailReason, MAX_EVENT_PAYLOAD_BYTES, MAX_KEY_NAME_BYTES, MAX_LABEL_BYTES, MAX_LOG_BYTES, MAX_LOG_CHARS, MAX_SCRIPT_BYTES,
    MAX_SOURCE_PIECE_BYTES, MAX_TITLE_BYTES, MAX_ZONE_MINUTES, Refusal,
};
use crate::sound::{MOST_PERCENT, RenderShare};
use crate::source::{MAX_SOURCE_LINE, MAX_SOURCE_LINES_PER_MESSAGE, SourceKind, SourceLine, SourcePart};
use crate::web::MAX_URL_BYTES;
use crate::{MAX_ADDRESS, MAX_PAGE_TITLE, MAX_PAYLOAD};

/// The kinds of [`FromDecoder`], compiled in or not.
pub(super) const FROM_DECODER_KINDS: usize = 35;
/// The kinds of [`ToDecoder`], compiled in or not.
pub(super) const TO_DECODER_KINDS: usize = 28;
/// The forms of [`ScriptOrder`].
const SCRIPT_ORDER_FORMS: usize = 11;
/// The forms of [`ScriptReport`].
const SCRIPT_REPORT_FORMS: usize = 10;
/// The forms of [`Reported`]: fired, an input event's, a value's.
const REPORTED_FORMS: usize = 3;
/// The forms of [`RuleInput`].
const RULE_INPUT_FORMS: usize = 7;
/// The forms of [`BookmarkEntry`].
const BOOKMARK_FORMS: usize = 3;
/// A picture's pixels travel two to a byte (`crate::regis::RegisPicture`),
/// so a part's left edge and width are even.
const PIXELS_PER_BYTE: u16 = 2;

/// The longest pattern a large buffer is filled from, cycled: a frame's
/// 240,000 indices or a picture's 259,200 packed bytes need no more
/// variety than this to exercise a reader that checks each byte against a
/// bound, and drawing each from the source would cost the property test
/// seconds for nothing.
const FILL_PATTERN: usize = 64;
/// How many times a voice operation the decoder may not send is drawn
/// again before an anchor is made instead.
const AUDIO_REDRAWS: usize = 4;
/// The highest target kind a report names (page-rules.md RULE-12): 0 the
/// page, 1 a control, 2 an object, 3 a rectangle.
const MOST_TARGET_KIND: u8 = 3;
/// A Fastext key's targets: red, green, yellow, cyan and Index
/// (`crate::links::Fastext::keys`).
#[cfg(feature = "links")]
const FASTEXT_KEYS: usize = 5;
/// A Fastext row's prompts: red, green, yellow and cyan.
#[cfg(feature = "links")]
const FASTEXT_PROMPTS: usize = 4;
/// The first row a control may lie on (`interface_core::links::Area`:
/// "the top row, 1 to 23").
#[cfg(feature = "links")]
const FIRST_CONTROL_ROW: u64 = 1;

// ---------------------------------------------------------------------------
// Numbers, pages and text.

/// A number from `least` to `most`, both included, edge-biased, of the
/// type wanted.
fn number<T: TryFrom<u64> + Default>(source: &mut Source<'_>, least: u64, most: u64) -> T {
    T::try_from(source.within(least, most)).unwrap_or_default()
}

/// A bound of the protocol as a draw's upper end.
fn wide(bound: usize) -> u64 {
    u64::try_from(bound).unwrap_or(u64::MAX)
}

/// A page a channel may have: what every message of a decoder names a
/// page by, a display page (finding F-29).
fn channel_page(source: &mut Source<'_>) -> u16 {
    let page = number(source, u64::from(FIRST_PAGE_ADDRESS), u64::from(LAST_PAGE_ADDRESS));
    if is_channel_page(page) { page } else { FIRST_PAGE_ADDRESS }
}

/// A page whose number can be typed, 100 to 899 in decimal digits.
#[cfg(feature = "links")]
fn typed_page(source: &mut Source<'_>) -> u16 {
    interface_core::channel::page_number(source.below(PAGES)).unwrap_or(FIRST_PAGE_ADDRESS)
}

/// A sub-code of the standard's thirteen bits (EN 300 706 clause
/// 9.3.1.2), 3F7F, which names any sub-page, among them.
fn sub_code(source: &mut Source<'_>) -> u16 {
    number::<u16>(source, 0, u64::from(SUBCODE_MASK)) & SUBCODE_MASK
}

/// A sub-code that names one sub-page: any but 3F7F.
fn one_subpage(source: &mut Source<'_>) -> u16 {
    let sub = sub_code(source);
    if sub == SUBCODE_ANY { LAST_SUBCODE } else { sub }
}

/// A page and one of its sub-pages (RULE-112).
fn page_sub(source: &mut Source<'_>) -> PageSub {
    PageSub::new(channel_page(source), one_subpage(source))
}

/// Text of up to `most` bytes, control characters among it: what a
/// producer passes on from outside input unread.
fn any_text(source: &mut Source<'_>, most: usize) -> String {
    let room = source.count(most);
    let mut text = String::new();
    while !source.is_empty() {
        let drawn = source.u32().checked_rem(u32::from(char::MAX).saturating_add(1)).unwrap_or(0);
        let character = char::from_u32(drawn).unwrap_or(char::REPLACEMENT_CHARACTER);
        if text.len().saturating_add(character.len_utf8()) > room {
            break;
        }
        text.push(character);
    }
    text
}

/// A Unicode scalar value: a character's or a physical key's code.
fn scalar(source: &mut Source<'_>) -> u32 {
    let drawn = source.u32().checked_rem(u32::from(char::MAX).saturating_add(1)).unwrap_or(0);
    char::from_u32(drawn).map_or(u32::from(char::REPLACEMENT_CHARACTER), u32::from)
}

/// A line of the developer log as a decoder writes it (`check_log`):
/// plain, at most [`MAX_LOG_CHARS`] characters and [`MAX_LOG_BYTES`].
fn log_line(source: &mut Source<'_>) -> String {
    source.plain(MAX_LOG_BYTES).chars().take(MAX_LOG_CHARS).collect()
}

/// A script's name as a page file or manifest names it: 1 to
/// [`MAX_SCRIPT_NAME`] bytes of letters, digits, `-`, `_` and `.`
/// (section 12.5).
fn script_name(source: &mut Source<'_>) -> String {
    const NAME_BYTES: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.";
    let length = number::<usize>(source, 1, wide(MAX_SCRIPT_NAME));
    (0..length).map(|_| char::from(source.pick(NAME_BYTES).unwrap_or(b'a'))).collect()
}

/// `length` bytes from a short pattern of the source's, cycled.
fn filled(source: &mut Source<'_>, length: usize) -> Vec<u8> {
    let pattern = source.bytes(FILL_PATTERN);
    if pattern.is_empty() {
        return vec![0; length];
    }
    pattern.iter().copied().cycle().take(length).collect()
}

/// Up to `most` bytes, filled from a pattern.
fn some_bytes(source: &mut Source<'_>, most: usize) -> Vec<u8> {
    let length = source.count(most);
    filled(source, length)
}

/// A colour: red, green and blue.
fn colour(source: &mut Source<'_>) -> [u8; 3] {
    [source.u8(), source.u8(), source.u8()]
}

/// A page's palette, 1 to [`MAX_COLOURS`] colours.
fn palette(source: &mut Source<'_>) -> Vec<[u8; 3]> {
    let colours = number::<usize>(source, 1, wide(MAX_COLOURS));
    (0..colours).map(|_| colour(source)).collect()
}

/// `dots` palette indices below `colours`, from a pattern.
fn indices(source: &mut Source<'_>, colours: usize, dots: usize) -> Vec<u8> {
    let length = number::<usize>(source, 1, wide(FILL_PATTERN));
    let pattern: Vec<u8> = (0..length).map(|_| u8::try_from(source.below(colours)).unwrap_or(0)).collect();
    pattern.iter().copied().cycle().take(dots).collect()
}

/// A palette, its screen colour and a whole page's indices into it.
fn frame_image(source: &mut Source<'_>) -> (Vec<[u8; 3]>, u8, Vec<u8>) {
    let palette = palette(source);
    let screen = u8::try_from(source.below(palette.len())).unwrap_or(0);
    let indices = indices(source, palette.len(), PAGE_DOTS);
    (palette, screen, indices)
}

/// A language a picture is drawn in.
fn language(source: &mut Source<'_>) -> PictureLanguage {
    if source.bool() { PictureLanguage::Naplps } else { PictureLanguage::Regis }
}

// ---------------------------------------------------------------------------
// Pictures.

/// What a picture is, as the decoder sends it.
#[derive(Clone, Copy)]
enum PictureForm {
    /// As it is drawn: a whole picture's first band, or a part.
    Drawn,
    /// A snapshot's whole picture.
    Snapshot,
}

/// A ReGIS or NAPLPS picture as the decoder's renderers make it
/// (REQ-6399): a number never 0; a whole picture's first band or a
/// snapshot's whole picture with no base; or a part, of a band's rows at
/// most (`RegisArea::bands`), its left edge and width even.
fn picture(source: &mut Source<'_>, form: PictureForm) -> RegisPicture {
    let language = language(source);
    let mut palette = [[0_u8; 3]; REGIS_COLOURS];
    for entry in &mut palette {
        *entry = colour(source);
    }
    let (commits, work, number_drawn) = (source.u32(), source.u64(), number(source, 1, u64::from(u32::MAX)));
    let (base, area) = match form {
        PictureForm::Snapshot => (0, RegisArea::whole(language)),
        PictureForm::Drawn if source.bool() => (0, RegisArea::first_band(language)),
        PictureForm::Drawn => {
            let (width, height) = (language.width(), language.height());
            let half_x: u16 = number(source, 0, u64::from(width.div_ceil(PIXELS_PER_BYTE)));
            let x = half_x.saturating_mul(PIXELS_PER_BYTE);
            let half_width: u16 = number(source, 0, u64::from(width.saturating_sub(x).div_ceil(PIXELS_PER_BYTE)));
            let y: u16 = number(source, 0, u64::from(height));
            let rows = u64::from(height.saturating_sub(y)).min(wide(BAND_LINES));
            (number(source, 1, u64::from(u32::MAX)), RegisArea { x, y, width: half_width.saturating_mul(PIXELS_PER_BYTE), height: number(source, 0, rows) })
        }
    };
    let packed = filled(source, area.pixels().div_ceil(usize::from(PIXELS_PER_BYTE)));
    RegisPicture { commits, work, language, palette, number: number_drawn, base, area, packed }
}

/// A picture's pick record as `RegisPick::of` makes it: the origins of
/// its numbered drawings, never drawing 0, and runs that cover the
/// picture exactly, each naming no drawing or one of the origins'; or no
/// runs when there would be more than [`MAX_PICK_RUNS`].
fn pick(source: &mut Source<'_>, language: PictureLanguage) -> RegisPick {
    let origins: Vec<PickOrigin> =
        source.list(MAX_PICK_ORIGINS, |source| PickOrigin { drawing: number(source, 1, u64::from(u16::MAX)), x: source.i32(), y: source.i32() });
    if source.bool() {
        return RegisPick { origins, runs: Vec::new() };
    }
    let mut runs = Vec::new();
    let mut left = language.pixels();
    while left > 0 {
        if runs.len() >= MAX_PICK_RUNS {
            return RegisPick { origins, runs: Vec::new() };
        }
        let length: u16 = number(source, 1, wide(left).min(u64::from(u16::MAX)));
        let drawing = if source.bool() { source.pick(&origins).map_or(0, |origin| origin.drawing) } else { 0 };
        runs.push((drawing, length));
        left = left.saturating_sub(usize::from(length));
    }
    RegisPick { origins, runs }
}

/// A part of a font for pictures, as `crate::regis::font_parts` cuts the
/// font the viewer chose: a total of at most its language's bound, 0 to go
/// back to the font compiled in, and a part of [`MAX_CHUNK`] bytes at most
/// at a multiple of it.
fn font_part(source: &mut Source<'_>) -> FontPart {
    let language = language(source);
    let total: usize = number(source, 0, wide(max_font_bytes(language)));
    let parts = total.div_ceil(MAX_CHUNK);
    let offset = source.below(parts).saturating_mul(MAX_CHUNK);
    let bytes = filled(source, total.saturating_sub(offset).min(MAX_CHUNK));
    FontPart { language, total: u32::try_from(total).unwrap_or(0), offset: u32::try_from(offset).unwrap_or(0), bytes }
}

// ---------------------------------------------------------------------------
// Links.

/// A rectangle of cells inside the page, at least one cell each way.
#[cfg(feature = "links")]
fn cell_area(source: &mut Source<'_>) -> crate::links::Area {
    let row: u8 = number(source, FIRST_CONTROL_ROW, u64::from(ROWS).saturating_sub(1));
    let column: u8 = number(source, 0, u64::from(COLUMNS).saturating_sub(1));
    let width = number(source, 1, u64::from(COLUMNS).saturating_sub(u64::from(column)));
    let height = number(source, 1, u64::from(ROWS).saturating_sub(u64::from(row)));
    crate::links::Area { row, column, width, height }
}

/// A link's target as the decoder's `links::target` writes it: a page,
/// a service's page or an address as the page file wrote it, lossily
/// decoded, at most `crate::links::MAX_TARGET` bytes.
#[cfg(feature = "links")]
fn target(source: &mut Source<'_>) -> String {
    any_text(source, crate::links::MAX_TARGET)
}

/// What a decoder finds in a page (`decoder::links::find`, the engine's
/// Fastext): its `LT` runs trimmed to the cells that draw something, so
/// inside the page; its `LK` lines; its controls; its Fastext keys and
/// prompts.
#[cfg(feature = "links")]
fn links(source: &mut Source<'_>) -> FromDecoder {
    use crate::links::{Candidate, Fastext, FastextTarget, MAX_CONTROLS, MAX_NUMBER_LINKS, MAX_RUNS, NumberLink};
    let page = channel_page(source);
    let with_image = source.bool();
    let candidates = source.list(MAX_RUNS, |source| {
        let row = number(source, 0, u64::from(ROWS).saturating_sub(1));
        let column: u8 = number(source, 0, u64::from(COLUMNS).saturating_sub(1));
        let length = number(source, 1, u64::from(COLUMNS).saturating_sub(u64::from(column)));
        Candidate { row, column, length, double: source.bool(), light: source.bool(), target: target(source) }
    });
    // Only a page that can be typed has a number link (`links.rs`, `read`).
    let numbers = source.list(MAX_NUMBER_LINKS, |source| NumberLink { number: typed_page(source), target: target(source) });
    let controls = source.list(MAX_CONTROLS, cell_area);
    let mut keys = [None; FASTEXT_KEYS];
    for key in &mut keys {
        *key = source.bool().then(|| FastextTarget {
            page: channel_page(source),
            subcode: source.bool().then(|| one_subpage(source)),
            service: source.bool().then(|| source.u8()),
        });
    }
    let mut prompts = [None; FASTEXT_PROMPTS];
    for prompt in &mut prompts {
        *prompt = source.bool().then(|| {
            let column: u8 = number(source, 0, u64::from(COLUMNS).saturating_sub(1));
            (column, number(source, 1, u64::from(COLUMNS).saturating_sub(u64::from(column))))
        });
    }
    let fastext = Fastext { keys, row24: source.bool(), linked: source.bool(), prompts };
    FromDecoder::Links { page, with_image, candidates, numbers, controls, fastext }
}

// ---------------------------------------------------------------------------
// Sub-pages.

/// The step of a page's sub-pages from the one drawn (REQ-NAV-005).
fn subpage_step(source: &mut Source<'_>) -> crate::subpages::SubPageStep {
    let count: u16 = number(source, 0, wide(MAX_SUBPAGES));
    let place = (count > 0 && source.bool()).then(|| number(source, 0, u64::from(count).saturating_sub(1)));
    crate::subpages::SubPageStep {
        count,
        shown: sub_code(source),
        place,
        previous: source.bool().then(|| sub_code(source)),
        next: source.bool().then(|| sub_code(source)),
    }
}

/// The rows of a page's stored sub-pages asked for, within the page's
/// count and [`SUBPAGE_ROWS`], each with a title of at most
/// [`MAX_PAGE_TITLE`] bytes.
fn subpage_rows(source: &mut Source<'_>) -> crate::subpages::SubPageRows {
    let count: u16 = number(source, 0, wide(MAX_SUBPAGES));
    let length = source.count(SUBPAGE_ROWS.min(usize::from(count)));
    let first = number(source, 0, u64::from(count).saturating_sub(wide(length)));
    let rows = (0..length).map(|_| (sub_code(source), any_text(source, MAX_PAGE_TITLE))).collect();
    crate::subpages::SubPageRows { count, first, rows }
}

// ---------------------------------------------------------------------------
// Rules.

/// A key a table names (RULE-10): a character or a physical key by a
/// Unicode scalar value, which the engine's table checks
/// (`table/checks.rs` `is_key_code`); a named key by any functional code.
fn key(source: &mut Source<'_>) -> Key {
    let kind = source.pick(&[KeyKind::Character, KeyKind::Named, KeyKind::Physical]).unwrap_or(KeyKind::Character);
    let code = if kind == KeyKind::Named { source.u32() } else { scalar(source) };
    Key::of(kind, code)
}

/// What the open page's table asks for, as the decoder's rule host tells
/// it (`rules/host.rs` `Held::asks`), with the scripts' watch slots after
/// its own (`script_locals.rs` `extend_watch`). A table's generation is at
/// least [`FIRST_GENERATION`]; a page with no table, or a paused one,
/// tells generation 0, which asks for no input but carries the scripts'
/// slots (RULE-50, DEC-8053).
fn rules_open(source: &mut Source<'_>) -> RulesOpen {
    let page = page_sub(source);
    let watch = source.list(MAX_WATCH_SLOTS, super::sound::watch_slot);
    if source.bool() {
        return RulesOpen { page, generation: 0, interest: 0, watch, wheel: Vec::new(), keys: Vec::new() };
    }
    let generation = number(source, u64::from(FIRST_GENERATION), u64::from(u16::MAX));
    let interest = number::<u8>(source, 0, u64::from(INTEREST_ALL)) & INTEREST_ALL;
    // `Bounds::cut_to` leaves only a rectangle that holds a pixel.
    let wheel = source.list(MAX_WHEEL_RECTS, |source| WheelRect {
        x: source.u16(),
        y: source.u16(),
        width: number(source, 1, u64::from(u16::MAX)),
        height: number(source, 1, u64::from(u16::MAX)),
    });
    // The keys of a table that asks for the keys' class (the engine's
    // `table/index.rs`: a key trigger or a key's value sets it). `key_asks`
    // leaves out a trigger whose value has a bit its mask does not compare.
    let keys = if interest & INTEREST_KEYS == 0 {
        Vec::new()
    } else {
        source.list(MAX_KEY_ASKS, |source| {
            let mods_mask = source.u8();
            KeyAsk { key: source.bool().then(|| key(source)), mods_mask, mods_value: source.u8() & mods_mask }
        })
    };
    RulesOpen { page, generation, interest, watch, wheel, keys }
}

/// A report a rule asks for (RULE-46): of a table, so of a generation of
/// at least 1; a rule or none, a row only of a rule; a target only of an
/// input event.
fn report(source: &mut Source<'_>) -> Report {
    let rule = if source.bool() { NO_RULE } else { number(source, 0, wide(MAX_RULES).saturating_sub(1)) };
    let row = if rule == NO_RULE || source.bool() { NO_RULE } else { number(source, 0, wide(MAX_ROWS).saturating_sub(1)) };
    let what = match source.below(REPORTED_FORMS) {
        0 => Reported::Fired,
        1 => Reported::Input { sequence: source.u32() },
        _ => {
            let mut value = [0_u8; REPORT_VALUE_BYTES];
            for byte in &mut value {
                *byte = source.u8();
            }
            Reported::Value { value, reading: source.i32() }
        }
    };
    let (target_kind, target_number) =
        if matches!(what, Reported::Input { .. }) { (number(source, 0, u64::from(MOST_TARGET_KIND)), source.u16()) } else { (0, 0) };
    Report {
        page: page_sub(source),
        generation: number(source, u64::from(FIRST_GENERATION), u64::from(u16::MAX)),
        rule,
        row,
        tick: source.u32(),
        target_kind,
        target_number,
        what,
    }
}

/// The open page's counts (RULE-72): any figures.
fn rule_counters(source: &mut Source<'_>) -> RuleCounters {
    RuleCounters {
        page: page_sub(source),
        ticks: source.u32(),
        fired: source.u32(),
        groups: source.u32(),
        commands: source.u32(),
        skipped: source.u32(),
        events_dropped: source.u32(),
        events_handled: source.u32(),
        events_waited: source.u32(),
        starts_late: source.u32(),
        starts_skipped: source.u32(),
        cues: source.u32(),
        reports: source.u32(),
        late_ticks: source.u32(),
        longest_tick_us: source.u32(),
        late_frames: source.u32(),
        variables: core::array::from_fn::<i32, VARIABLES, _>(|_| source.i32()),
    }
}

/// A fault's code a decoder counts (RULE-48): 1 to [`MAX_FAULT`], the
/// withdrawn one never.
fn fault(source: &mut Source<'_>) -> u8 {
    let fault = number(source, 1, u64::from(MAX_FAULT));
    if is_fault(fault) { fault } else { 1 }
}

/// A viewer's input event as the trusted core gives it (RULE-52 item 1):
/// a character and a base are Unicode scalar values, a control at most
/// [`MAX_CONTROL`], a drawing never 0.
fn rule_input(source: &mut Source<'_>) -> RuleInput {
    let pointer_action = |source: &mut Source<'_>| {
        source.pick(&[PointerAction::Press, PointerAction::Release, PointerAction::Move, PointerAction::Gone]).unwrap_or(PointerAction::Move)
    };
    match source.below(RULE_INPUT_FORMS) {
        0 => {
            let named = source.bool();
            RuleInput::Key {
                action: source.pick(&[KeyAction::Press, KeyAction::Repeat, KeyAction::Release]).unwrap_or(KeyAction::Press),
                named,
                code: if named { source.u32() } else { scalar(source) },
                base: source.bool().then(|| scalar(source)),
                mods: source.u8(),
            }
        }
        1 => RuleInput::Text,
        2 => RuleInput::Pointer {
            action: pointer_action(source),
            button: source.u8(),
            x: source.u16(),
            y: source.u16(),
            control: number(source, 0, u64::from(MAX_CONTROL)),
        },
        3 => RuleInput::Wheel { x: source.u16(), y: source.u16(), control: number(source, 0, u64::from(MAX_CONTROL)) },
        4 => RuleInput::Focus,
        5 => RuleInput::Blur,
        _ => RuleInput::Drawing { leave: source.bool(), drawing: number(source, 1, u64::from(u16::MAX)) },
    }
}

/// The interface's frames as the trusted core tells them (RULE-98 item
/// 2): a refresh period within the interface's bounds, and the next
/// composition within one period.
fn frame_phase(source: &mut Source<'_>) -> FramePhase {
    let period_us = number(source, u64::from(LEAST_REFRESH_MICROSECONDS), u64::from(MOST_REFRESH_MICROSECONDS));
    FramePhase { period_us, next_in_us: number(source, 0, u64::from(period_us).saturating_sub(1)) }
}

// ---------------------------------------------------------------------------
// Scripts.

/// A context of a container.
fn context(source: &mut Source<'_>) -> ContextId {
    source.pick(ContextId::ALL).unwrap_or(ContextId::Page)
}

/// A piece of a script as the trusted core cuts it (section 12.5): a
/// script of 1 to [`MAX_SCRIPT_BYTES`], in pieces of at most
/// [`MAX_SOURCE_PIECE_BYTES`] at multiples of it.
fn source_piece(source: &mut Source<'_>) -> SourcePiece {
    let level = context(source);
    let page = page_sub(source);
    let name = script_name(source);
    let total: usize = number(source, 1, wide(MAX_SCRIPT_BYTES));
    let offset = source.below(total.div_ceil(MAX_SOURCE_PIECE_BYTES)).saturating_mul(MAX_SOURCE_PIECE_BYTES);
    let bytes = filled(source, total.saturating_sub(offset).min(MAX_SOURCE_PIECE_BYTES));
    SourcePiece { level, page, name, total: u32::try_from(total).unwrap_or(0), offset: u32::try_from(offset).unwrap_or(0), bytes }
}

/// What the trusted core tells a decoder about the channel's scripts.
fn script_order(source: &mut Source<'_>) -> ScriptOrder {
    match source.below(SCRIPT_ORDER_FORMS) {
        0 => ScriptOrder::Channel(ChannelFacts {
            channel_url: source.graphic(MAX_URL_BYTES),
            channel_title: source.plain(MAX_TITLE_BYTES),
            from_disk: source.bool(),
            epoch_seconds: source.u64(),
            zone_minutes: i16::try_from(source.within_signed(i64::from(MAX_ZONE_MINUTES).saturating_neg(), i64::from(MAX_ZONE_MINUTES))).unwrap_or(0),
        }),
        1 => ScriptOrder::Source(source_piece(source)),
        2 => ScriptOrder::NoScript(page_sub(source)),
        // The viewer's text, as it was typed or pasted.
        3 => ScriptOrder::Text { sequence: source.u32(), text: any_text(source, MAX_EVENT_PAYLOAD_BYTES) },
        4 => ScriptOrder::Wheel { sequence: source.u32(), x: source.u16(), y: source.u16(), delta_x: source.i16(), delta_y: source.i16() },
        5 => ScriptOrder::Pointer(ScriptPointer {
            sequence: source.u32(),
            action: source.pick(&[PointerAction::Press, PointerAction::Release, PointerAction::Move, PointerAction::Gone]).unwrap_or(PointerAction::Move),
            button: source.u8(),
            x: source.u16(),
            y: source.u16(),
            pointer: number(source, 1, u64::from(MAX_POINTERS)),
            kind: source.pick(&[PointerKind::Mouse, PointerKind::Touch, PointerKind::Pen]).unwrap_or(PointerKind::Mouse),
            primary: source.bool(),
        }),
        6 => ScriptOrder::TabShown(source.bool()),
        7 => ScriptOrder::Navigating {
            cause: source
                .pick(&[NavigationCause::Script, NavigationCause::Link, NavigationCause::Key, NavigationCause::Browser])
                .unwrap_or(NavigationCause::Browser),
            target: source.plain(MAX_URL_BYTES),
        },
        8 => ScriptOrder::Sound(super::script::sound_answer(source)),
        // Section 3.3: visible ASCII, or none.
        9 => ScriptOrder::PageQuery(source.graphic(MAX_URL_BYTES)),
        _ => ScriptOrder::NetworkAnswered,
    }
}

/// What a decoder reports about the channel's scripts.
fn script_report(source: &mut Source<'_>) -> ScriptReport {
    match source.below(SCRIPT_REPORT_FORMS) {
        0 => ScriptReport::Claims(ScriptClaims {
            page: page_sub(source),
            running: source.bool(),
            network: source.bool(),
            text: source.bool(),
            pointer: source.pick(&[PointerClaim::None, PointerClaim::Press, PointerClaim::Move]).unwrap_or_default(),
            wheel: source.bool(),
            keys: source.list(MAX_KEY_ASKS, |source| {
                let name = source.plain(MAX_KEY_NAME_BYTES);
                if name.is_empty() { "a".to_owned() } else { name }
            }),
        }),
        1 => ScriptReport::Verdict { sequence: source.u32(), cancelled: source.bool(), handled: source.bool() },
        2 => ScriptReport::Navigate { page: page_sub(source), target: source.plain(MAX_URL_BYTES) },
        3 => ScriptReport::Title { page: page_sub(source), title: source.plain(MAX_TITLE_BYTES) },
        4 => ScriptReport::Log { level: number(source, 0, u64::from(MAX_LOG_LEVEL)), context: context(source), text: log_line(source) },
        5 => ScriptReport::Stopped { reason: source.pick(FailReason::ALL).unwrap_or(FailReason::Link), text: log_line(source) },
        6 => ScriptReport::Label { page: page_sub(source), handle: source.i32(), label: source.plain(MAX_LABEL_BYTES) },
        7 => ScriptReport::Wanted { page: page_sub(source), name: script_name(source) },
        8 => ScriptReport::ChannelFileScriptWanted { page: page_sub(source) },
        _ => ScriptReport::Sound(super::script::sound_ask(source)),
    }
}

/// A voice operation of the decoder's audio receiver: any the decoder may
/// send, not the trusted core's own (`crate::audio::Sender::Decoder`).
fn decoder_audio(source: &mut Source<'_>) -> Audio {
    for _ in 0..AUDIO_REDRAWS {
        let audio = super::sound::audio(source);
        if !matches!(audio, Audio::Watch(_) | Audio::Reset | Audio::Mute(_)) {
            return audio;
        }
    }
    Audio::Anchor
}

// ---------------------------------------------------------------------------
// The pipes.

/// What changed of a frame, as the decoder gathers it (`frame::areas_sent`):
/// at least one rectangle, at most one in each band, the bands rising.
fn areas(source: &mut Source<'_>) -> Vec<PageArea> {
    let mut area = |band: usize| {
        let x: u16 = number(source, 0, u64::from(interface_core::canvas::PAGE_WIDTH).saturating_sub(1));
        let within: u16 = number(source, 0, u64::from(BAND_ROWS).saturating_sub(1));
        PageArea {
            x,
            y: u16::try_from(band).unwrap_or(0).saturating_mul(BAND_ROWS).saturating_add(within),
            width: number(source, 1, u64::from(interface_core::canvas::PAGE_WIDTH.saturating_sub(x))),
            height: number(source, 1, u64::from(BAND_ROWS.saturating_sub(within))),
        }
    };
    let first = area(0);
    let mut areas = vec![first];
    areas.extend((1..MAX_AREAS).filter_map(|band| {
        let made = area(band);
        // A band changed or not, by a bit of what was drawn for it.
        (made.x & 1 == 1).then_some(made)
    }));
    areas
}

/// A part of a page's source, its lines as the decoder reads them.
fn source_part(source: &mut Source<'_>) -> SourcePart {
    SourcePart {
        generation: source.u32(),
        last: source.bool(),
        lines: source.list(MAX_SOURCE_LINES_PER_MESSAGE, |source| SourceLine {
            kind: source.pick(&SourceKind::ALL).unwrap_or(SourceKind::ALL[0]),
            text: any_text(source, MAX_SOURCE_LINE),
        }),
    }
}

/// A message of the kind numbered `kind` as a decoder can make it, or none
/// for a kind compiled out or past the last.
#[allow(clippy::too_many_lines, reason = "one arm a kind, each a line or a few, in the enum's order")]
pub(super) fn make_from_decoder(kind: usize, source: &mut Source<'_>) -> Option<FromDecoder> {
    Some(match kind {
        0 => FromDecoder::Confined,
        1 => FromDecoder::AudioReceiver(AudioReceiver { store_bytes: source.u32(), objects: source.u32(), records_in_flight: source.u32() }),
        // A title from the page's text, cut to the bound its writer cuts
        // to, which the reader holds it to.
        2 => FromDecoder::Arrived { page: channel_page(source), title: any_text(source, MAX_PAGE_TITLE) },
        3 => FromDecoder::PictureTitle { page: channel_page(source), title: any_text(source, MAX_PAGE_TITLE) },
        4 => {
            let page = channel_page(source);
            let (palette, screen, indices) = frame_image(source);
            FromDecoder::Frame { page, palette, screen, indices }
        }
        5 => {
            let page = channel_page(source);
            let palette = palette(source);
            let screen = u8::try_from(source.below(palette.len())).unwrap_or(0);
            let areas = areas(source);
            let indices = indices(source, palette.len(), areas.iter().map(|area| area.dots()).sum());
            FromDecoder::FrameAreas { page, palette, screen, areas, indices }
        }
        6 => {
            let page = channel_page(source);
            let sub = one_subpage(source);
            let picture = picture(source, PictureForm::Drawn);
            let pick = source.bool().then(|| pick(source, picture.language));
            FromDecoder::Regis { page, sub, picture, pick }
        }
        #[cfg(feature = "links")]
        7 => FromDecoder::RegisLinks {
            page: channel_page(source),
            sub: one_subpage(source),
            links: source.list(crate::regis::MAX_REGIS_LINKS, |source| (source.u16(), target(source))),
        },
        8 => FromDecoder::Updated { page: channel_page(source) },
        9 => FromDecoder::StoreFull,
        10 => FromDecoder::Missing(source.list(PAGES, channel_page)),
        11 => FromDecoder::Bookmark(match source.below(BOOKMARK_FORMS) {
            0 => BookmarkEntry::Folder(any_text(source, MAX_BOOKMARK_NAME)),
            1 => BookmarkEntry::FolderEnd,
            _ => BookmarkEntry::Link { name: any_text(source, MAX_BOOKMARK_NAME), address: any_text(source, MAX_ADDRESS) },
        }),
        12 => FromDecoder::ChannelLog {
            level: source.pick(&interface_core::console::Level::ALL).unwrap_or_default(),
            // A log line of a page that is no channel page is told with
            // none (`engine/feed.rs`, `keep_log`).
            page: source.bool().then(|| channel_page(source)),
            text: any_text(source, MAX_CHANNEL_LOG),
        },
        13 => FromDecoder::BookmarksRead { skipped: source.u32() },
        14 => FromDecoder::Audio(decoder_audio(source)),
        15 => FromDecoder::PictureConverted {
            tti: some_bytes(source, MAX_PICTURE_PAGE),
            t42: some_bytes(source, MAX_PICTURE_PAGE),
            summary: any_text(source, MAX_STATUS),
        },
        16 => FromDecoder::PictureRefused(any_text(source, MAX_STATUS)),
        17 => FromDecoder::FontChecked { language: language(source), refusal: source.bool().then(|| any_text(source, MAX_STATUS)) },
        18 => FromDecoder::PictureOutput {
            language: language(source),
            output: if source.bool() { Ok(some_bytes(source, MAX_PICTURE_OUTPUT)) } else { Err(any_text(source, MAX_STATUS)) },
        },
        #[cfg(feature = "links")]
        19 => links(source),
        20 => FromDecoder::SubPages { page: channel_page(source), step: subpage_step(source) },
        21 => FromDecoder::SubPageCount { page: channel_page(source), count: number(source, 0, wide(MAX_SUBPAGES)) },
        22 => FromDecoder::SubPageRows { page: channel_page(source), rows: subpage_rows(source) },
        // Records the channel sent, their bodies as sent, untrusted.
        #[cfg(feature = "interaction")]
        23 => FromDecoder::Cursor { body: core::array::from_fn(|_| source.u8()) },
        #[cfg(feature = "interaction")]
        24 => FromDecoder::InputControl { body: some_bytes(source, neoteletext_input::control::MAX_BODY) },
        25 => FromDecoder::RulesOpen(rules_open(source)),
        26 => FromDecoder::Report(report(source)),
        27 => FromDecoder::PageState { page: page_sub(source), identifier: source.u32(), body: some_bytes(source, MAX_PAGE_STATE) },
        28 => FromDecoder::RulesFault {
            page: page_sub(source),
            generation: number(source, u64::from(FIRST_GENERATION), u64::from(u16::MAX)),
            fault: fault(source),
            count: source.u16(),
        },
        29 => FromDecoder::RuleCounters(rule_counters(source)),
        30 => FromDecoder::Script(script_report(source)),
        31 => {
            let length = number(source, 1, wide(MAX_PAYLOAD));
            FromDecoder::SnapshotSource(filled(source, length))
        }
        32 => FromDecoder::Source(source_part(source)),
        33 => {
            let (page, sub) = (channel_page(source), one_subpage(source));
            let image = if source.bool() {
                let (palette, screen, indices) = frame_image(source);
                SnapshotImage::Frame { palette, screen, indices }
            } else {
                SnapshotImage::Regis(picture(source, PictureForm::Snapshot))
            };
            FromDecoder::SnapshotDrawn { page, sub, image }
        }
        34 => FromDecoder::SnapshotRefused {
            page: channel_page(source),
            sub: sub_code(source),
            reason: source
                .pick(&[SnapshotRefusal::NoSuchSubPage, SnapshotRefusal::Rejected, SnapshotRefusal::PictureFailed, SnapshotRefusal::TooLarge])
                .unwrap_or(SnapshotRefusal::Rejected),
        },
        _ => return None,
    })
}

/// A message of the kind numbered `kind` as the trusted core can make it,
/// or none for a kind compiled out or past the last.
pub(super) fn make_to_decoder(kind: usize, source: &mut Source<'_>) -> Option<ToDecoder> {
    Some(match kind {
        0 => ToDecoder::Data(some_bytes(source, MAX_CHUNK)),
        1 => ToDecoder::End,
        2 => ToDecoder::Showing(source.list(PAGES, channel_page)),
        3 => ToDecoder::Close,
        4 => ToDecoder::Opened(source.bool().then(|| channel_page(source))),
        5 => ToDecoder::Whole { packets: source.bool(), pushed: source.bool(), more: source.bool(), bytes: some_bytes(source, MAX_WHOLE) },
        6 => {
            let subpage = source.bool().then(|| one_subpage(source));
            ToDecoder::View(View {
                page: channel_page(source),
                reveal: source.bool(),
                hold: source.bool(),
                mix: source.bool(),
                subpage,
                // The place of a chosen sub-page only (TODO-8317).
                place: (subpage.is_some() && source.bool()).then(|| number(source, 1, wide(MAX_SUBPAGES))),
            })
        }
        7 => ToDecoder::SubPageRows {
            page: channel_page(source),
            range: crate::subpages::SubPageRange {
                first: number(source, 0, wide(MAX_SUBPAGES).saturating_sub(1)),
                count: number(source, 0, wide(SUBPAGE_ROWS)),
            },
        },
        8 => {
            let level: u8 = number(source, 0, wide(LEVELS.len()).saturating_sub(1));
            ToDecoder::Picture(PictureChoice {
                level,
                fit: number(source, 0, wide(FITS.len()).saturating_sub(1)),
                align: number(source, 0, wide(ALIGNS.len()).saturating_sub(1)),
                background: number(source, 0, wide(BACKGROUNDS.len()).saturating_sub(1)),
                // Hold Mosaics at Level 1.5 only, the first level.
                hold_mosaics: level == 0 && source.bool(),
            })
        }
        9 => ToDecoder::Region(source.bool().then(|| number(source, 0, u64::from(NIBBLE_MASK)))),
        #[cfg(feature = "links")]
        10 => ToDecoder::Look { page: channel_page(source), look: source.bool().then(|| (cell_area(source), source.bool())) },
        11 => ToDecoder::RegisViewer {
            page: channel_page(source),
            sub: one_subpage(source),
            viewer: RegisViewer { hovered: source.u16(), pressed: source.u16(), typing: source.bool() },
        },
        12 => ToDecoder::RuleInput { page: page_sub(source), sequence: source.u32(), input: rule_input(source) },
        13 => ToDecoder::Metered { page: page_sub(source), values: source.bytes(MAX_WATCH_SLOTS) },
        14 => ToDecoder::RulesPage(source.bool().then(|| page_sub(source))),
        15 => ToDecoder::ConnectionEnded,
        16 => ToDecoder::CueHeard {
            audio_channel: number(source, 0, u64::from(neoteletext_audio::CHANNELS).saturating_sub(1)),
            number: number(source, 0, u64::from(MAX_CUE)),
        },
        17 => ToDecoder::SoundRefused {
            audio_channel: number(source, 0, u64::from(neoteletext_audio::CHANNELS).saturating_sub(1)),
            device: source.u16(),
            what: source.pick(Refusal::ALL).unwrap_or(Refusal::Start),
        },
        18 => ToDecoder::FramePhase(frame_phase(source)),
        19 => ToDecoder::PaintGradually(source.bool()),
        20 => ToDecoder::ReducedMotion(source.bool()),
        21 => ToDecoder::SoundHeard(source.bool()),
        22 => ToDecoder::RenderShare(RenderShare {
            used_percent: number(source, 0, u64::from(MOST_PERCENT)),
            fair_percent: number(source, 0, u64::from(MOST_PERCENT)),
        }),
        // The page and the sub-code asked, 3F7F for the page as a whole.
        23 => ToDecoder::Snapshot { page: channel_page(source), sub: sub_code(source) },
        24 => ToDecoder::Source { generation: source.u32(), page: channel_page(source) },
        25 => ToDecoder::PictureFont(font_part(source)),
        26 => ToDecoder::RulesQuery { page: page_sub(source), identifier: source.u32() },
        27 => ToDecoder::Script(script_order(source)),
        _ => return None,
    })
}

/// The kind number of a message a decoder sends, as
/// [`make_from_decoder`] numbers it.
#[cfg(test)]
pub(super) const fn from_decoder_kind(message: &FromDecoder) -> usize {
    match message {
        FromDecoder::Confined => 0,
        FromDecoder::AudioReceiver(_) => 1,
        FromDecoder::Arrived { .. } => 2,
        FromDecoder::PictureTitle { .. } => 3,
        FromDecoder::Frame { .. } => 4,
        FromDecoder::FrameAreas { .. } => 5,
        FromDecoder::Regis { .. } => 6,
        #[cfg(feature = "links")]
        FromDecoder::RegisLinks { .. } => 7,
        FromDecoder::Updated { .. } => 8,
        FromDecoder::StoreFull => 9,
        FromDecoder::Missing(_) => 10,
        FromDecoder::Bookmark(_) => 11,
        FromDecoder::ChannelLog { .. } => 12,
        FromDecoder::BookmarksRead { .. } => 13,
        FromDecoder::Audio(_) => 14,
        FromDecoder::PictureConverted { .. } => 15,
        FromDecoder::PictureRefused(_) => 16,
        FromDecoder::FontChecked { .. } => 17,
        FromDecoder::PictureOutput { .. } => 18,
        #[cfg(feature = "links")]
        FromDecoder::Links { .. } => 19,
        FromDecoder::SubPages { .. } => 20,
        FromDecoder::SubPageCount { .. } => 21,
        FromDecoder::SubPageRows { .. } => 22,
        #[cfg(feature = "interaction")]
        FromDecoder::Cursor { .. } => 23,
        #[cfg(feature = "interaction")]
        FromDecoder::InputControl { .. } => 24,
        FromDecoder::RulesOpen(_) => 25,
        FromDecoder::Report(_) => 26,
        FromDecoder::PageState { .. } => 27,
        FromDecoder::RulesFault { .. } => 28,
        FromDecoder::RuleCounters(_) => 29,
        FromDecoder::Script(_) => 30,
        FromDecoder::SnapshotSource(_) => 31,
        FromDecoder::Source(_) => 32,
        FromDecoder::SnapshotDrawn { .. } => 33,
        FromDecoder::SnapshotRefused { .. } => 34,
    }
}

/// The kind number of a message the trusted core sends a decoder, as
/// [`make_to_decoder`] numbers it.
#[cfg(test)]
pub(super) const fn to_decoder_kind(message: &ToDecoder) -> usize {
    match message {
        ToDecoder::Data(_) => 0,
        ToDecoder::End => 1,
        ToDecoder::Showing(_) => 2,
        ToDecoder::Close => 3,
        ToDecoder::Opened(_) => 4,
        ToDecoder::Whole { .. } => 5,
        ToDecoder::View(_) => 6,
        ToDecoder::SubPageRows { .. } => 7,
        ToDecoder::Picture(_) => 8,
        ToDecoder::Region(_) => 9,
        #[cfg(feature = "links")]
        ToDecoder::Look { .. } => 10,
        ToDecoder::RegisViewer { .. } => 11,
        ToDecoder::RuleInput { .. } => 12,
        ToDecoder::Metered { .. } => 13,
        ToDecoder::RulesPage(_) => 14,
        ToDecoder::ConnectionEnded => 15,
        ToDecoder::CueHeard { .. } => 16,
        ToDecoder::SoundRefused { .. } => 17,
        ToDecoder::FramePhase(_) => 18,
        ToDecoder::PaintGradually(_) => 19,
        ToDecoder::ReducedMotion(_) => 20,
        ToDecoder::SoundHeard(_) => 21,
        ToDecoder::RenderShare(_) => 22,
        ToDecoder::Snapshot { .. } => 23,
        ToDecoder::Source { .. } => 24,
        ToDecoder::PictureFont(_) => 25,
        ToDecoder::RulesQuery { .. } => 26,
        ToDecoder::Script(_) => 27,
    }
}
