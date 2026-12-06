//! A picture drawn by the ReGIS renderer (DEC-6335) or the NAPLPS renderer
//! (DEC-6407), as the decoder sends it to the trusted core and the trusted
//! core to the interface: sixteen colours, packed two pixels to a byte, and
//! with it for the trusted core alone the pick record, which says which
//! numbered drawing lies under each pixel. A picture of either language is
//! 960 by 540 pixels (DEC-7789, DEC-7715); its language says which renderer
//! drew it.
//!
//! A whole picture packed is 259,200 bytes, which with the largest pick
//! record does not fit one message, so a picture travels in parts of at
//! most [`MAX_PART_PACKED`] bytes: a whole picture as two bands, lines 0
//! to 399 and 400 to 539, the first carrying no base and the second laid
//! over it, and any changed rectangle taller than a band as bands of it
//! (DEC-7716 item 12, DEC-7792 item 12). A snapshot's picture, which has no
//! pick record, travels whole.
//!
//! Everything here comes from a decoder, so every count and every index is
//! checked on reading.

use crate::{Fields, MAX_PAYLOAD, ProtocolError, push_flag, push_key};

/// A picture's width in pixels, in either language.
pub const PICTURE_WIDTH: usize = interface_core::canvas::PICTURE_WIDTH as usize;
/// A picture's height in pixels, in either language.
pub const PICTURE_HEIGHT: usize = interface_core::canvas::PICTURE_HEIGHT as usize;
/// The pixels of a picture.
pub const PICTURE_PIXELS: usize = PICTURE_WIDTH * PICTURE_HEIGHT;
const _: () = assert!(PictureLanguage::Regis.pixels() == PICTURE_PIXELS && PictureLanguage::Naplps.pixels() == PICTURE_PIXELS);
/// The colours of a picture: each pixel is one of sixteen.
pub const REGIS_COLOURS: usize = interface_core::canvas::REGIS_COLOURS;
/// A whole picture's pixels packed two to a byte, the left one in the high
/// half: what a snapshot's picture carries.
pub const PICTURE_PACKED: usize = PICTURE_PIXELS / 2;
/// The lines of a band: the most rows a part of a picture sent as it is
/// drawn has, 400 (DEC-7716 item 12, DEC-7792 item 12). 424 would be the
/// most that fits one message with the largest pick record; a round 400
/// leaves room.
pub const BAND_LINES: usize = 400;
/// The most pixel bytes a part of a picture sent as it is drawn carries:
/// a band of the widest picture, packed (192,000 bytes).
pub const MAX_PART_PACKED: usize = BAND_LINES * PICTURE_WIDTH / 2;
const _: () = assert!(BAND_LINES < PICTURE_HEIGHT, "a whole picture is more than one band, so the band path is always used");
/// The most detectable drawings whose origins go with a pick record. A
/// picture with more has no pick record sent.
pub const MAX_PICK_ORIGINS: usize = 1024;
/// The most runs a pick record is sent in. A picture whose record needs
/// more has none sent.
pub const MAX_PICK_RUNS: usize = 12_000;
/// The longest run of a pick record.
const MAX_RUN: usize = u16::MAX as usize;
/// A picture's fields before its pixels: the commit count, the work units,
/// its language, the sixteen colours, its number and its base's, and its
/// area.
const PICTURE_FIXED: usize = 4 + 8 + 1 + REGIS_COLOURS * 3 + 4 + 4 + AREA_BYTES;
/// An area's bytes: its corner and its size.
const AREA_BYTES: usize = 2 + 2 + 2 + 2;
/// An origin's bytes: the drawing and its two coordinates.
const ORIGIN_BYTES: usize = 2 + 4 + 4;
/// A run's bytes: the drawing and its length.
const RUN_BYTES: usize = 2 + 2;
/// The bytes of the largest pick record.
const MAX_PICK_BYTES: usize = 2 + MAX_PICK_ORIGINS * ORIGIN_BYTES + 2 + MAX_PICK_RUNS * RUN_BYTES;
// The largest part, the largest pick record and the page it is of fit one
// message; a whole picture with the largest pick record does not, which is
// why a picture is sent in bands.
const _: () = assert!(16 + PICTURE_FIXED + MAX_PART_PACKED + MAX_PICK_BYTES <= MAX_PAYLOAD);
const _: () = assert!(16 + PICTURE_FIXED + PICTURE_PACKED + MAX_PICK_BYTES > MAX_PAYLOAD);
// A snapshot's whole picture, with no pick record, fits one message.
const _: () = assert!(16 + PICTURE_FIXED + PICTURE_PACKED <= MAX_PAYLOAD);

/// A rectangle of a picture, in the picture's own pixels. Pixels travel
/// two to a byte, so its left edge and its width are even.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegisArea {
    /// The left column.
    pub x: u16,
    /// The top row.
    pub y: u16,
    /// Columns.
    pub width: u16,
    /// Rows.
    pub height: u16,
}

impl RegisArea {
    /// The whole of a picture drawn in `language`.
    #[must_use]
    pub const fn whole(language: PictureLanguage) -> Self {
        Self { x: 0, y: 0, width: language.width(), height: language.height() }
    }

    /// The first band of a whole picture drawn in `language`: its first
    /// [`BAND_LINES`] lines, which a whole picture sent as it is drawn
    /// begins with.
    #[must_use]
    pub const fn first_band(language: PictureLanguage) -> Self {
        #[allow(clippy::cast_possible_truncation, reason = "BAND_LINES is less than a picture's height, a u16")]
        Self { x: 0, y: 0, width: language.width(), height: BAND_LINES as u16 }
    }

    /// Its rows split into bands of at most [`BAND_LINES`], top first:
    /// itself when it is no taller.
    #[must_use]
    pub fn bands(self) -> Vec<Self> {
        #[allow(clippy::cast_possible_truncation, reason = "BAND_LINES is less than a picture's height, a u16")]
        let band = BAND_LINES as u16;
        let mut bands = Vec::with_capacity(usize::from(self.height).div_ceil(BAND_LINES).max(1));
        let mut top = 0_u16;
        loop {
            let height = self.height.saturating_sub(top).min(band);
            bands.push(Self { y: self.y.saturating_add(top), height, ..self });
            top = top.saturating_add(height);
            if top >= self.height {
                return bands;
            }
        }
    }

    /// Its pixels.
    #[must_use]
    pub fn pixels(self) -> usize {
        usize::from(self.width).saturating_mul(usize::from(self.height))
    }

    /// Whether it lies in a picture drawn in `language` with an even left
    /// edge and width.
    #[must_use]
    pub fn fits(self, language: PictureLanguage) -> bool {
        self.x.is_multiple_of(2)
            && self.width.is_multiple_of(2)
            && u32::from(self.x).saturating_add(u32::from(self.width)) <= u32::from(language.width())
            && u32::from(self.y).saturating_add(u32::from(self.height)) <= u32::from(language.height())
    }
}

// A row of a picture is whole bytes.
const _: () = assert!(PICTURE_WIDTH.is_multiple_of(2));

pub use interface_core::canvas::PictureLanguage;

/// A picture, or the part of one that changed (REQ-6399).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisPicture {
    /// The count of ReGIS v2 commits applied when it was painted.
    pub commits: u32,
    /// The work units its drawing cost: on the base since its stream
    /// began, and to paint its numbered drawings this time.
    pub work: u64,
    /// The language it is drawn in.
    pub language: PictureLanguage,
    /// Red, green and blue of each of the sixteen colours.
    pub palette: [[u8; 3]; REGIS_COLOURS],
    /// Which picture of its page this is: each one sent takes the next
    /// number, never 0.
    pub number: u32,
    /// The number of the picture this is a part of, to be laid over it;
    /// 0 for a whole picture, which needs none before it.
    pub base: u32,
    /// The rectangle of the picture the pixels are of: for a whole
    /// picture sent as it is drawn its first band
    /// ([`RegisArea::first_band`]), the rest following as parts; for a
    /// snapshot's picture [`RegisArea::whole`]; for a part, where it
    /// changed, which may be nowhere.
    pub area: RegisArea,
    /// The area's pixels: row by row from its top left, two to a byte, the
    /// left one in the high half.
    pub packed: Vec<u8>,
}

impl RegisPicture {
    /// Whether it begins a whole picture, not a part of one: it has no
    /// base. Sent as a picture is drawn, it is the whole picture's first
    /// band; a snapshot's is the whole picture.
    #[must_use]
    pub const fn whole(&self) -> bool {
        self.base == 0
    }

    /// Whether it is a whole picture in one, as a snapshot's is.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.whole() && self.area == RegisArea::whole(self.language)
    }

    /// What both ends hold a picture to: a part, or the first band of a
    /// whole picture, within [`MAX_PART_PACKED`] (`whole_allowed` false),
    /// or a snapshot's whole picture (`whole_allowed` true).
    fn check(&self, whole_allowed: bool) -> Result<(), ProtocolError> {
        if !self.area.fits(self.language) || self.packed.len() != self.area.pixels() / 2 {
            return Err(ProtocolError::BadValue("regis picture size"));
        }
        let begins = if whole_allowed { RegisArea::whole(self.language) } else { RegisArea::first_band(self.language) };
        if self.number == 0 || (self.whole() && self.area != begins) {
            return Err(ProtocolError::BadValue("regis picture number"));
        }
        if !whole_allowed && self.packed.len() > MAX_PART_PACKED {
            return Err(ProtocolError::BadValue("regis picture part over a band"));
        }
        Ok(())
    }
}

/// Where a detectable drawing's origin lies in the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickOrigin {
    /// The drawing, 1 to 65,535.
    pub drawing: u16,
    /// Its origin's position in the picture, which may lie outside it.
    pub x: i32,
    /// See `x`.
    pub y: i32,
}

/// A picture's pick record, in runs: row by row from the top left, each
/// run a drawing (0 for none) and how many pixels in a row it is under.
/// With no runs, no pixel has a drawing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegisPick {
    /// The origin of each drawing the runs name.
    pub origins: Vec<PickOrigin>,
    /// The runs, which cover the picture exactly, or none.
    pub runs: Vec<(u16, u16)>,
}

/// What lies under one pixel of a picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// The drawing, or 0 for none.
    pub drawing: u16,
    /// The place within the drawing; (0, 0) for none.
    pub x: i32,
    /// See `x`.
    pub y: i32,
}

/// Packs one byte a pixel into two pixels a byte. `None` unless `pixels`
/// is a whole picture drawn in `language`, of colours below sixteen.
#[must_use]
pub fn pack(pixels: &[u8], language: PictureLanguage) -> Option<Vec<u8>> {
    pack_area(pixels, RegisArea::whole(language), language)
}

/// Packs the pixels of `area` of a whole picture drawn in `language`, one
/// byte a pixel, into two pixels a byte. `None` unless `pixels` is a whole
/// picture, the area fits, and its colours are below sixteen.
#[must_use]
pub fn pack_area(pixels: &[u8], area: RegisArea, language: PictureLanguage) -> Option<Vec<u8>> {
    if pixels.len() != language.pixels() || !area.fits(language) {
        return None;
    }
    let mut packed = Vec::with_capacity(area.pixels() / 2);
    for row in usize::from(area.y)..usize::from(area.y).saturating_add(usize::from(area.height)) {
        let start = row.checked_mul(usize::from(language.width()))?.checked_add(usize::from(area.x))?;
        let line = pixels.get(start..start.checked_add(usize::from(area.width))?)?;
        if line.iter().any(|pixel| usize::from(*pixel) >= REGIS_COLOURS) {
            return None;
        }
        packed.extend(line.as_chunks::<2>().0.iter().map(|[left, right]| (left << 4) | right));
    }
    Some(packed)
}

/// Unpacks two pixels a byte into one byte a pixel, each below sixteen.
#[must_use]
pub fn unpack(packed: &[u8]) -> Vec<u8> {
    packed.iter().flat_map(|byte| [byte >> 4, byte & 0x0F]).collect()
}

impl RegisPick {
    /// A pick record in runs, from one drawing a pixel of a picture drawn
    /// in `language` and the origins of its drawings. Nothing is picked
    /// anywhere if `record` is empty (no detectable drawing wrote a pixel),
    /// is not a whole picture, or needs more runs or origins than are sent.
    ///
    /// A pixel whose drawing has no origin picks nothing, as the ReGIS
    /// renderer's own `Picture::pick` reports nothing there: the reader
    /// refuses a run that names such a drawing (finding P13-1 of the
    /// review of 3 December 2026, TODO-7603), so an honest decoder never
    /// sends one, whatever a repaint left in the renderer's record.
    #[must_use]
    pub fn of(record: &[u16], origins: impl Iterator<Item = (u16, i32, i32)>, language: PictureLanguage) -> Self {
        let origins: Vec<PickOrigin> = origins.take(MAX_PICK_ORIGINS.saturating_add(1)).map(|(drawing, x, y)| PickOrigin { drawing, x, y }).collect();
        if record.len() != language.pixels() || origins.len() > MAX_PICK_ORIGINS {
            return Self::default();
        }
        let named = named_drawings(&origins);
        let mut runs: Vec<(u16, u16)> = Vec::new();
        // The last drawing read from the record and what it is sent as, so
        // that the origins are searched once a change, not once a pixel.
        let mut before = (0_u16, 0_u16);
        for &read in record {
            if read != before.0 {
                before = (read, if named.contains(&read) { read } else { 0 });
            }
            let drawing = before.1;
            if let Some((last, length)) = runs.last_mut()
                && *last == drawing
                && usize::from(*length) < MAX_RUN
            {
                *length = length.saturating_add(1);
            } else if runs.len() == MAX_PICK_RUNS {
                return Self::default();
            } else {
                runs.push((drawing, 1));
            }
        }
        Self { origins, runs }
    }

    /// The drawings under every pixel of the rectangle `width` by `height`
    /// at (`x`, `y`) of the picture drawn in `language` the record is of,
    /// row by row, 0 for none and for a pixel past the picture: read in one
    /// pass over the runs, however large the rectangle (renderer parity
    /// PAR-29 looks at up to 8 by 8 pixels under the pointer). Empty when
    /// the rectangle is.
    #[must_use]
    pub fn block(&self, language: PictureLanguage, x: usize, y: usize, width: usize, height: usize) -> Vec<u16> {
        let picture_width = usize::from(language.width());
        let mut block = vec![0_u16; width.saturating_mul(height)];
        let (Some(right), Some(bottom)) = (x.checked_add(width), y.checked_add(height)) else { return block };
        let first = y.saturating_mul(picture_width);
        let end = bottom.min(usize::from(language.height())).saturating_mul(picture_width);
        let mut start = 0_usize;
        for &(drawing, length) in &self.runs {
            let stop = start.saturating_add(usize::from(length));
            if stop > first && drawing != 0 {
                for pixel in start.max(first)..stop.min(end) {
                    let (row, column) = (pixel.checked_div(picture_width).unwrap_or(0), pixel.checked_rem(picture_width).unwrap_or(0));
                    if (x..right).contains(&column)
                        && let Some(slot) = block.get_mut(row.saturating_sub(y).saturating_mul(width).saturating_add(column.saturating_sub(x)))
                    {
                        *slot = drawing;
                    }
                }
            }
            if stop >= end {
                break;
            }
            start = stop;
        }
        block
    }

    /// Where `drawing` comes in the record's drawing order: its place among
    /// the origins, which are given in the order drawings are drawn, the
    /// later over the earlier (renderer parity PAR-29 breaks ties by it).
    #[must_use]
    pub fn order(&self, drawing: u16) -> Option<usize> {
        self.origins.iter().position(|origin| origin.drawing == drawing)
    }

    /// What lies under the pixel at (`x`, `y`) of the picture drawn in
    /// `language` the record is of.
    #[must_use]
    pub fn at(&self, language: PictureLanguage, x: usize, y: usize) -> Picked {
        let width = usize::from(language.width());
        if x >= width || y >= usize::from(language.height()) {
            return Picked::default();
        }
        let mut before = y.saturating_mul(width).saturating_add(x);
        for &(drawing, length) in &self.runs {
            if before < usize::from(length) {
                let origin = self.origins.iter().find(|origin| origin.drawing == drawing);
                return match origin {
                    Some(origin) if drawing != 0 => {
                        let place = |at: usize, origin: i32| i32::try_from(at).unwrap_or(0).saturating_sub(origin);
                        Picked { drawing, x: place(x, origin.x), y: place(y, origin.y) }
                    }
                    _ => Picked::default(),
                };
            }
            before = before.saturating_sub(usize::from(length));
        }
        Picked::default()
    }
}

/// Writes a part of a picture, or the first band of a whole one, as it is
/// sent when drawn.
///
/// # Errors
/// When its area does not fit the picture, its pixels are not its area's
/// or more than a band's, or its numbers are not a whole picture's first
/// band's or a part's.
pub(crate) fn push_picture(payload: &mut Vec<u8>, picture: &RegisPicture) -> Result<(), ProtocolError> {
    push_checked(payload, picture, false)
}

/// Writes a snapshot's whole picture.
///
/// # Errors
/// When it is not a whole picture of its language.
pub(crate) fn push_whole_picture(payload: &mut Vec<u8>, picture: &RegisPicture) -> Result<(), ProtocolError> {
    push_checked(payload, picture, true)
}

fn push_checked(payload: &mut Vec<u8>, picture: &RegisPicture, whole_allowed: bool) -> Result<(), ProtocolError> {
    picture.check(whole_allowed)?;
    payload.reserve_exact(PICTURE_FIXED.saturating_add(picture.packed.len()));
    payload.extend_from_slice(&picture.commits.to_be_bytes());
    payload.extend_from_slice(&picture.work.to_be_bytes());
    payload.push(u8::from(picture.language == PictureLanguage::Naplps));
    for colour in &picture.palette {
        payload.extend_from_slice(colour);
    }
    payload.extend_from_slice(&picture.number.to_be_bytes());
    payload.extend_from_slice(&picture.base.to_be_bytes());
    for field in [picture.area.x, picture.area.y, picture.area.width, picture.area.height] {
        payload.extend_from_slice(&field.to_be_bytes());
    }
    payload.extend_from_slice(&picture.packed);
    Ok(())
}

/// Reads a part of a picture, or the first band of a whole one, as it is
/// sent when drawn: a larger part is refused. Any byte is two pixels below
/// sixteen, so the pixels need no check beyond their count.
pub(crate) fn read_picture(fields: &mut Fields<'_>) -> Result<RegisPicture, ProtocolError> {
    read_checked(fields, false)
}

/// Reads a snapshot's whole picture.
pub(crate) fn read_whole_picture(fields: &mut Fields<'_>) -> Result<RegisPicture, ProtocolError> {
    read_checked(fields, true)
}

fn read_checked(fields: &mut Fields<'_>, whole_allowed: bool) -> Result<RegisPicture, ProtocolError> {
    let commits = fields.u32()?;
    let work = u64::from_be_bytes(fields.array()?);
    let language = if fields.flag("a picture's language")? { PictureLanguage::Naplps } else { PictureLanguage::Regis };
    let mut palette = [[0_u8; 3]; REGIS_COLOURS];
    for colour in &mut palette {
        *colour = fields.array()?;
    }
    let (number, base) = (fields.u32()?, fields.u32()?);
    let area = RegisArea { x: fields.u16()?, y: fields.u16()?, width: fields.u16()?, height: fields.u16()? };
    if !area.fits(language) {
        return Err(ProtocolError::BadValue("regis picture size"));
    }
    let packed = fields.take(area.pixels() / 2)?.to_vec();
    let picture = RegisPicture { commits, work, language, palette, number, base, area, packed };
    picture.check(whole_allowed)?;
    Ok(picture)
}

/// Writes a pick record of a picture drawn in `language`.
///
/// # Errors
/// When it has more origins or runs than are sent, or its runs do not
/// cover the picture exactly.
pub(crate) fn push_pick(payload: &mut Vec<u8>, pick: &RegisPick, language: PictureLanguage) -> Result<(), ProtocolError> {
    check_pick(pick, language)?;
    payload.extend_from_slice(&u16::try_from(pick.origins.len()).unwrap_or(0).to_be_bytes());
    for origin in &pick.origins {
        payload.extend_from_slice(&origin.drawing.to_be_bytes());
        payload.extend_from_slice(&origin.x.to_be_bytes());
        payload.extend_from_slice(&origin.y.to_be_bytes());
    }
    payload.extend_from_slice(&u16::try_from(pick.runs.len()).unwrap_or(0).to_be_bytes());
    for (drawing, length) in &pick.runs {
        payload.extend_from_slice(&drawing.to_be_bytes());
        payload.extend_from_slice(&length.to_be_bytes());
    }
    Ok(())
}

/// Reads a pick record of a picture drawn in `language`.
pub(crate) fn read_pick(fields: &mut Fields<'_>, language: PictureLanguage) -> Result<RegisPick, ProtocolError> {
    let count = fields.count_u16(MAX_PICK_ORIGINS, "too many pick origins")?;
    let mut origins = Vec::with_capacity(count);
    for _ in 0..count {
        let drawing = fields.u16()?;
        let (x, y) = (i32::from_be_bytes(fields.array()?), i32::from_be_bytes(fields.array()?));
        origins.push(PickOrigin { drawing, x, y });
    }
    let count = fields.count_u16(MAX_PICK_RUNS, "too many pick runs")?;
    let mut runs = Vec::with_capacity(count);
    for _ in 0..count {
        runs.push((fields.u16()?, fields.u16()?));
    }
    let pick = RegisPick { origins, runs };
    check_pick(&pick, language)?;
    Ok(pick)
}

/// The drawings a pick record's origins name.
fn named_drawings(origins: &[PickOrigin]) -> std::collections::BTreeSet<u16> {
    origins.iter().map(|origin| origin.drawing).collect()
}

/// What both ends hold a pick record of a picture drawn in `language` to.
///
/// Every run names no drawing or one of the origins, so the drawings a
/// record names are at most [`MAX_PICK_ORIGINS`], the bound
/// [`push_targets`] holds the targets made from them to. Without it a
/// decoder's record of 12,000 runs could name 12,000 drawings, which the
/// trusted core could not tell the interface of (finding P13-1 of the
/// review of 3 December 2026, TODO-7603; DEC-6344 item 9).
fn check_pick(pick: &RegisPick, language: PictureLanguage) -> Result<(), ProtocolError> {
    if pick.origins.len() > MAX_PICK_ORIGINS || pick.runs.len() > MAX_PICK_RUNS {
        return Err(ProtocolError::BadValue("regis pick record size"));
    }
    if pick.origins.iter().any(|origin| origin.drawing == 0) {
        return Err(ProtocolError::BadValue("regis pick origin of no drawing"));
    }
    let named = named_drawings(&pick.origins);
    if pick.runs.iter().any(|(drawing, _)| *drawing != 0 && !named.contains(drawing)) {
        return Err(ProtocolError::BadValue("regis pick run of a drawing with no origin"));
    }
    let covered = pick.runs.iter().fold(0_usize, |sum, (_, length)| sum.saturating_add(usize::from(*length)));
    let whole = covered == language.pixels() && pick.runs.iter().all(|(_, length)| *length != 0);
    if !pick.runs.is_empty() && !whole {
        return Err(ProtocolError::BadValue("regis pick runs do not cover the picture"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "a test reports a failure by panicking, and indexes data it built to a known size")]

    use super::*;

    #[test]
    fn pixels_pack_two_to_a_byte_and_unpack_as_they_were() {
        let mut pixels = vec![0_u8; PICTURE_PIXELS];
        pixels[0] = 15;
        pixels[1] = 3;
        pixels[PICTURE_PIXELS - 1] = 9;
        let packed = pack(&pixels, PictureLanguage::Regis).unwrap();
        assert_eq!((packed.len(), packed[0], packed[PICTURE_PACKED - 1]), (PICTURE_PACKED, 0xF3, 0x09));
        assert_eq!(unpack(&packed), pixels);
        pixels[5] = 16;
        assert_eq!(pack(&pixels, PictureLanguage::Regis), None, "a colour above fifteen");
        assert_eq!(pack(&pixels[1..], PictureLanguage::Regis), None, "not a whole picture");
        assert_eq!(pack(&pixels, PictureLanguage::Naplps), None, "not a NAPLPS picture's size");
    }

    #[test]
    fn a_pick_record_in_runs_finds_the_drawing_and_the_place_in_it() {
        let mut record = vec![0_u16; PICTURE_PIXELS];
        for x in 100..120 {
            record[50 * PICTURE_WIDTH + x] = 7;
        }
        let pick = RegisPick::of(&record, [(7, 100, 40)].into_iter(), PictureLanguage::Regis);
        // Nothing before the drawing, the drawing, and nothing after it,
        // each run of nothing cut at MAX_RUN pixels.
        let (before, drawn) = (50 * PICTURE_WIDTH + 100, 20);
        let runs = before.div_ceil(MAX_RUN) + 1 + (PICTURE_PIXELS - before - drawn).div_ceil(MAX_RUN);
        assert_eq!(pick.runs.len(), runs, "runs of nothing are cut at 65,535 pixels");
        assert_eq!(pick.at(PictureLanguage::Regis, 105, 50), Picked { drawing: 7, x: 5, y: 10 });
        assert_eq!(pick.at(PictureLanguage::Regis, 99, 50), Picked::default());
        assert_eq!(pick.at(PictureLanguage::Regis, 120, 50), Picked::default());
        assert_eq!(pick.at(PictureLanguage::Regis, PICTURE_WIDTH, 50), Picked::default());
        let mut bytes = Vec::new();
        push_pick(&mut bytes, &pick, PictureLanguage::Regis).unwrap();
        let mut fields = Fields::new(&bytes);
        assert_eq!(read_pick(&mut fields, PictureLanguage::Regis).unwrap(), pick);
        fields.end().unwrap();
    }

    #[test]
    fn a_pick_record_too_long_to_send_picks_nothing() {
        // Every other pixel a drawing: far more runs than are sent.
        let record: Vec<u16> = (0..PICTURE_PIXELS).map(|pixel| u16::from(pixel % 2 == 0)).collect();
        assert_eq!(RegisPick::of(&record, [(1, 0, 0)].into_iter(), PictureLanguage::Regis), RegisPick::default());
        assert_eq!(RegisPick::of(&[], core::iter::empty(), PictureLanguage::Regis), RegisPick::default());
    }

    #[test]
    fn a_pick_record_that_does_not_cover_the_picture_is_refused() {
        for runs in [vec![(1_u16, 10_u16)], vec![(0, 0)]] {
            let pick = RegisPick { origins: vec![PickOrigin { drawing: 1, x: 0, y: 0 }], runs };
            assert!(push_pick(&mut Vec::new(), &pick, PictureLanguage::Regis).is_err());
        }
        let nobody = RegisPick { origins: vec![PickOrigin { drawing: 0, x: 0, y: 0 }], runs: Vec::new() };
        assert!(push_pick(&mut Vec::new(), &nobody, PictureLanguage::Regis).is_err());
        // Read from bytes: one origin of drawing 0.
        let bytes = [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(read_pick(&mut Fields::new(&bytes), PictureLanguage::Regis).is_err());
    }

    /// DEC-7716 item 7, DEC-7789: the pointer may be on any pixel of a
    /// picture, 960 by 540 in either language, down to its last line and
    /// across to its last column; a pixel beyond it is refused.
    #[test]
    fn a_pointer_may_be_on_the_pictures_last_line_and_column() {
        let key = interface_core::canvas::PageKey { channel: 1, page: 0x100 };
        for (at, accepted) in [((959, 539), true), ((0, 539), true), ((960, 0), false), ((0, 540), false)] {
            let mut bytes = Vec::new();
            push_pointer(&mut bytes, &RegisPointer { key, at: Some(at), pressed: false, finger: false, span: 1 });
            assert_eq!(read_pointer(&mut Fields::new(&bytes)).is_ok(), accepted, "{at:?}");
        }
    }

    /// A picture of either language with its fields, numbered 1 with no
    /// base: `area` of it, `packed` its pixels.
    fn picture(language: PictureLanguage, area: RegisArea, packed: Vec<u8>) -> RegisPicture {
        RegisPicture { commits: 1, work: 2, language, palette: [[0; 3]; REGIS_COLOURS], number: 1, base: 0, area, packed }
    }

    /// DEC-7715, DEC-7789: a NAPLPS picture is the 960 by 540 raster, the
    /// ReGIS screen's size: it packs at that size, and its pick record
    /// covers the raster's pixels down to line 539.
    #[test]
    fn a_naplps_picture_is_the_960_by_540_raster() {
        for language in [PictureLanguage::Naplps, PictureLanguage::Regis] {
            assert_eq!((usize::from(language.width()), usize::from(language.height())), (960, 540));
        }
        let mut pixels = vec![2_u8; PictureLanguage::Naplps.pixels()];
        pixels[PICTURE_PIXELS - 1] = 5;
        let packed = pack(&pixels, PictureLanguage::Naplps).unwrap();
        assert_eq!((packed.len(), packed[PICTURE_PACKED - 1]), (259_200, 0x25));
        let foot = RegisArea { x: 958, y: 539, width: 2, height: 1 };
        assert!(foot.fits(PictureLanguage::Naplps) && !RegisArea { y: 540, ..foot }.fits(PictureLanguage::Naplps), "line 539 is the raster's last");
        let mut record = vec![0_u16; PictureLanguage::Naplps.pixels()];
        record[539 * PICTURE_WIDTH + 10] = 3;
        let pick = RegisPick::of(&record, [(3, 10, 539)].into_iter(), PictureLanguage::Naplps);
        assert_eq!(pick.at(PictureLanguage::Naplps, 10, 539), Picked { drawing: 3, x: 0, y: 0 });
        let mut bytes = Vec::new();
        push_pick(&mut bytes, &pick, PictureLanguage::Naplps).unwrap();
        assert_eq!(read_pick(&mut Fields::new(&bytes), PictureLanguage::Naplps).unwrap(), pick);
    }

    /// DEC-7716 item 12, DEC-7792 item 12: a whole picture sent as it is
    /// drawn begins with its first band, lines 0 to 399 across its width,
    /// which is written and read; a whole picture in one, or any other
    /// rectangle with no base, is refused on that path, and a part over a
    /// band's bytes is refused. A snapshot's picture is whole in one, and
    /// a first band is refused on its path.
    #[test]
    fn a_picture_sent_as_it_is_drawn_is_held_to_a_band() {
        for language in [PictureLanguage::Regis, PictureLanguage::Naplps] {
            let band = RegisArea::first_band(language);
            assert_eq!(band, RegisArea { x: 0, y: 0, width: 960, height: 400 });
            let first = picture(language, band, vec![0x12; MAX_PART_PACKED]);
            let mut bytes = Vec::new();
            push_picture(&mut bytes, &first).unwrap();
            let mut fields = Fields::new(&bytes);
            assert_eq!(read_picture(&mut fields).unwrap(), first);
            fields.end().unwrap();
            assert!(!first.complete(), "a first band is not the whole picture");
            let whole = picture(language, RegisArea::whole(language), vec![0x12; PICTURE_PACKED]);
            assert!(whole.complete());
            assert!(push_picture(&mut Vec::new(), &whole).is_err(), "a whole picture in one, as it is drawn");
            let lower = RegisArea { y: 1, ..band };
            assert!(push_picture(&mut Vec::new(), &picture(language, lower, vec![0; MAX_PART_PACKED])).is_err(), "no base, not the first band");
            let tall = RegisArea { x: 0, y: 0, width: 960, height: 402 };
            let over = RegisPicture { number: 2, base: 1, ..picture(language, tall, vec![0; tall.pixels() / 2]) };
            assert!(push_picture(&mut Vec::new(), &over).is_err(), "a part over a band");
            let mut bytes = Vec::new();
            push_whole_picture(&mut bytes, &whole).unwrap();
            assert_eq!(read_whole_picture(&mut Fields::new(&bytes)).unwrap(), whole);
            assert!(push_whole_picture(&mut Vec::new(), &first).is_err(), "a snapshot's picture is whole");
        }
    }

    /// DEC-7716 item 12: a rectangle splits into bands of at most 400
    /// lines, top first, which together are it; the whole picture is its
    /// first band and lines 400 to 539.
    #[test]
    fn an_area_splits_into_bands_of_400_lines() {
        let whole = RegisArea::whole(PictureLanguage::Regis);
        assert_eq!(whole.bands(), [RegisArea::first_band(PictureLanguage::Regis), RegisArea { x: 0, y: 400, width: 960, height: 140 }]);
        let short = RegisArea { x: 10, y: 20, width: 30, height: 40 };
        assert_eq!(short.bands(), [short]);
        let exactly = RegisArea { x: 2, y: 100, width: 4, height: 400 };
        assert_eq!(exactly.bands(), [exactly]);
        let tall = RegisArea { x: 2, y: 100, width: 4, height: 401 };
        assert_eq!(tall.bands(), [RegisArea { height: 400, ..tall }, RegisArea { y: 500, height: 1, ..tall }]);
        let empty = RegisArea::default();
        assert_eq!(empty.bands(), [empty], "nowhere changed is one empty part");
    }
}

pub use interface_core::regis::RegisPointer;

/// The pointer's flag bits on the wire.
const POINTER_ON_PICTURE: u8 = 1;
const POINTER_PRESSED: u8 = 2;
const POINTER_FINGER: u8 = 4;

pub(crate) fn push_pointer(payload: &mut Vec<u8>, pointer: &RegisPointer) {
    push_key(payload, pointer.key);
    let flags = [(pointer.at.is_some(), POINTER_ON_PICTURE), (pointer.pressed, POINTER_PRESSED), (pointer.finger, POINTER_FINGER)];
    payload.push(flags.into_iter().filter(|(set, _)| *set).fold(0, |all, (_, bit)| all | bit));
    if let Some((x, y)) = pointer.at {
        payload.extend_from_slice(&x.to_be_bytes());
        payload.extend_from_slice(&y.to_be_bytes());
        // Renderer parity PAR-29: the picture pixels one screen pixel covers.
        payload.push(pointer.span);
    }
}

pub(crate) fn read_pointer(fields: &mut Fields<'_>) -> Result<RegisPointer, ProtocolError> {
    let key = fields.key()?;
    let flags = fields.u8()?;
    if flags & !(POINTER_ON_PICTURE | POINTER_PRESSED | POINTER_FINGER) != 0 {
        return Err(ProtocolError::BadValue("a ReGIS pointer's flags"));
    }
    let at = if flags & POINTER_ON_PICTURE == 0 {
        None
    } else {
        let (x, y) = (fields.u16()?, fields.u16()?);
        // The interface is not trusted to say a pixel no picture has
        // (both languages' pictures are 960 by 540, DEC-7716 item 11).
        if usize::from(x) >= PICTURE_WIDTH || usize::from(y) >= PICTURE_HEIGHT {
            return Err(ProtocolError::BadValue("a ReGIS pointer outside the picture"));
        }
        Some((x, y))
    };
    // A screen pixel covers at least one picture pixel; the trusted core
    // bounds how many it looks at (PAR-29's MAX_PICK_SPAN).
    let span = if at.is_some() { fields.u8()? } else { 1 };
    if span == 0 {
        return Err(ProtocolError::BadValue("a ReGIS pointer's span"));
    }
    Ok(RegisPointer { key, at, pressed: flags & POINTER_PRESSED != 0, finger: flags & POINTER_FINGER != 0, span })
}

/// What the viewer's pointer is doing to a sub-page's picture, as the
/// trusted core tells the decoder (REQ-6374, REQ-6378): the renderer
/// paints the hovered drawing with its hover look and the pressed one with
/// its pressed look, and the decoder blinks the sub-page's cursor drawing
/// while keys go to the channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegisViewer {
    /// The numbered drawing the pointer is over, 0 for none.
    pub hovered: u16,
    /// The numbered drawing pressed, 0 for none.
    pub pressed: u16,
    /// Keys go to the channel: the cursor drawing blinks.
    pub typing: bool,
}

pub(crate) fn push_viewer(payload: &mut Vec<u8>, viewer: RegisViewer) {
    payload.extend_from_slice(&viewer.hovered.to_be_bytes());
    payload.extend_from_slice(&viewer.pressed.to_be_bytes());
    push_flag(payload, viewer.typing);
}

pub(crate) fn read_viewer(fields: &mut Fields<'_>) -> Result<RegisViewer, ProtocolError> {
    Ok(RegisViewer { hovered: fields.u16()?, pressed: fields.u16()?, typing: fields.flag("a ReGIS viewer's typing flag")? })
}

/// The most drawing links a sub-page's picture has (the engine's REQ-6370,
/// `MAX_DRAWING_LINKS`, which the decoder asserts this equals).
pub const MAX_REGIS_LINKS: usize = 64;

/// A sub-page's drawing links as the decoder read them: each a numbered
/// drawing and the target it leads to, untrusted text the trusted core
/// parses as it parses every link's target.
#[cfg(feature = "links")]
pub(crate) fn push_links(payload: &mut Vec<u8>, links: &[(u16, String)]) -> Result<(), ProtocolError> {
    crate::push_count_u8(payload, links.len(), MAX_REGIS_LINKS, "too many drawing links")?;
    for (drawing, target) in links {
        if target.len() > crate::links::MAX_TARGET {
            return Err(ProtocolError::BadValue("a drawing link's target too long"));
        }
        payload.extend_from_slice(&drawing.to_be_bytes());
        crate::push_raw_text(payload, target, crate::links::MAX_TARGET);
    }
    Ok(())
}

#[cfg(feature = "links")]
pub(crate) fn read_links(fields: &mut Fields<'_>) -> Result<Vec<(u16, String)>, ProtocolError> {
    let count = fields.count_u8(MAX_REGIS_LINKS, "too many drawing links")?;
    (0..count).map(|_| Ok((fields.u16()?, crate::raw_text(fields, crate::links::MAX_TARGET, "a drawing link's target too long")?))).collect()
}

/// The most bytes of a ReGIS font file a viewer may choose (renderer parity
/// PAR-35): the ReGIS renderer's `regis::limits::MAX_FONT_BYTES`, which the
/// decoder, linking both, asserts this equals.
pub const MAX_REGIS_FONT_BYTES: usize = 1_048_576;
/// The most bytes of a NAPLPS stroke font file a viewer may choose: the
/// NAPLPS renderer's `naplps::limits::MAX_STROKE_FONT_BYTES`, 256 KiB (its
/// DEC-6787 item 6), which the decoder asserts this equals.
pub const MAX_NAPLPS_FONT_BYTES: usize = 262_144;

/// The most bytes of a font file for pictures drawn in `language`.
#[must_use]
pub const fn max_font_bytes(language: PictureLanguage) -> usize {
    match language {
        PictureLanguage::Regis => MAX_REGIS_FONT_BYTES,
        PictureLanguage::Naplps => MAX_NAPLPS_FONT_BYTES,
    }
}

/// One part of a font for pictures, as the trusted core gives it to a
/// decoder (renderer parity PAR-35): a font is larger than one message may
/// be, so it goes in parts of at most [`crate::decoder::MAX_CHUNK`] bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontPart {
    /// The language whose pictures it is for.
    pub language: PictureLanguage,
    /// The whole font's bytes, at most [`max_font_bytes`]; 0 for the font
    /// compiled in.
    pub total: u32,
    /// Where this part's bytes start in the font.
    pub offset: u32,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// The parts that carry `font`, a font for `language`, or the one part
/// that goes back to the font compiled in when `font` is empty.
#[must_use]
pub fn font_parts(language: PictureLanguage, font: &[u8]) -> Vec<FontPart> {
    let total = u32::try_from(font.len()).unwrap_or(u32::MAX);
    if font.is_empty() {
        return vec![FontPart { language, total: 0, offset: 0, bytes: Vec::new() }];
    }
    let mut offset = 0_u32;
    font.chunks(crate::decoder::MAX_CHUNK)
        .map(|chunk| {
            let part = FontPart { language, total, offset, bytes: chunk.to_vec() };
            offset = offset.saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
            part
        })
        .collect()
}

/// Writes a font part.
///
/// # Errors
/// When the font is larger than its language's bound, or the part longer
/// than a chunk or past the font's end.
pub(crate) fn push_font_part(payload: &mut Vec<u8>, part: &FontPart) -> Result<(), ProtocolError> {
    check_font_part(part)?;
    payload.push(u8::from(part.language == PictureLanguage::Naplps));
    payload.extend_from_slice(&part.total.to_be_bytes());
    payload.extend_from_slice(&part.offset.to_be_bytes());
    payload.extend_from_slice(&part.bytes);
    Ok(())
}

/// Reads what [`push_font_part`] wrote, to the payload's end.
///
/// # Errors
/// When it is malformed or breaks a bound.
pub(crate) fn read_font_part(fields: &mut Fields<'_>) -> Result<FontPart, ProtocolError> {
    let language = if fields.flag("a font's language")? { PictureLanguage::Naplps } else { PictureLanguage::Regis };
    let (total, offset) = (fields.u32()?, fields.u32()?);
    let length = fields.remaining();
    if length > crate::decoder::MAX_CHUNK {
        return Err(ProtocolError::TooLong(length));
    }
    let part = FontPart { language, total, offset, bytes: fields.take(length)?.to_vec() };
    check_font_part(&part)?;
    Ok(part)
}

fn check_font_part(part: &FontPart) -> Result<(), ProtocolError> {
    let total = usize::try_from(part.total).map_err(|_| ProtocolError::BadValue("a font's length"))?;
    let end = usize::try_from(part.offset).ok().and_then(|offset| offset.checked_add(part.bytes.len()));
    if total > max_font_bytes(part.language) {
        return Err(ProtocolError::TooLong(total));
    }
    if part.bytes.len() > crate::decoder::MAX_CHUNK || end.is_none_or(|end| end > total) {
        return Err(ProtocolError::BadValue("a font's part"));
    }
    Ok(())
}

/// Writes whether a decoder took a font: its language, and the parser's
/// refusal, untrusted, if it was refused.
pub(crate) fn push_font_checked(payload: &mut Vec<u8>, language: PictureLanguage, refusal: Option<&str>) {
    payload.push(u8::from(language == PictureLanguage::Naplps));
    payload.push(u8::from(refusal.is_some()));
    crate::push_raw_text(payload, refusal.unwrap_or_default(), interface_core::picture::MAX_STATUS);
}

/// Reads what [`push_font_checked`] wrote.
///
/// # Errors
/// When it is malformed or the refusal too long.
pub(crate) fn read_font_checked(fields: &mut Fields<'_>) -> Result<(PictureLanguage, Option<String>), ProtocolError> {
    let language = if fields.flag("a font's language")? { PictureLanguage::Naplps } else { PictureLanguage::Regis };
    let refused = fields.flag("a font refused")?;
    let reason = crate::raw_text(fields, interface_core::picture::MAX_STATUS, "reason too long")?;
    Ok((language, refused.then_some(reason)))
}

pub use interface_core::regis::PictureTarget;

/// Writes a page's picture targets (renderer parity PAR-30), at most
/// [`MAX_PICK_ORIGINS`], as many as its pick record names.
///
/// # Errors
/// More targets than that, or a rectangle no picture has.
pub(crate) fn push_targets(payload: &mut Vec<u8>, targets: &[PictureTarget]) -> Result<(), ProtocolError> {
    crate::push_count(payload, targets.len(), MAX_PICK_ORIGINS, "too many picture targets")?;
    for target in targets {
        check_target(*target)?;
        for field in [target.number, target.x, target.y, target.width, target.height] {
            payload.extend_from_slice(&field.to_be_bytes());
        }
        push_flag(payload, target.link);
    }
    Ok(())
}

/// Reads what [`push_targets`] wrote.
///
/// # Errors
/// When it is malformed or breaks a bound.
pub(crate) fn read_targets(fields: &mut Fields<'_>) -> Result<Vec<PictureTarget>, ProtocolError> {
    let count = fields.count_u16(MAX_PICK_ORIGINS, "too many picture targets")?;
    (0..count)
        .map(|_| {
            let target = PictureTarget {
                number: fields.u16()?,
                x: fields.u16()?,
                y: fields.u16()?,
                width: fields.u16()?,
                height: fields.u16()?,
                link: fields.flag("a picture target's link")?,
            };
            check_target(target).map(|()| target)
        })
        .collect()
}

/// A target names a drawing and a rectangle of at least one pixel inside
/// the picture.
fn check_target(target: PictureTarget) -> Result<(), ProtocolError> {
    let right = u32::from(target.x).saturating_add(u32::from(target.width));
    let bottom = u32::from(target.y).saturating_add(u32::from(target.height));
    let inside = right <= u32::from(interface_core::canvas::PICTURE_WIDTH) && bottom <= u32::from(interface_core::canvas::PICTURE_HEIGHT);
    if target.number == 0 || target.width == 0 || target.height == 0 || !inside {
        return Err(ProtocolError::BadValue("a picture target"));
    }
    Ok(())
}
