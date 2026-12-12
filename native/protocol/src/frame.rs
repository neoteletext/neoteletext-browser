//! A page image as the trusted core sends it to the interface (requirement
//! 9.3, decision 61): its palette of at most 40 colours, the colour of the
//! screen around it, and its dots in the smallest of three forms. Every
//! dot is an index into the palette, so colours stay exact.
//!
//! - **Raw:** one byte a dot.
//! - **Runs:** a dot value and how many dots in a row have it, 1 to 255.
//! - **Changes:** against the frame of the same page the interface holds,
//!   named by its version: dots unchanged, then dots changed and their
//!   values, in turn, to the end of the page.
//! - **Area:** against the frame held, as changes are, but only a
//!   rectangle of the page, its dots in runs: what a decoder said changed
//!   since the frame held (animation.md ANIM-5, rdm TODO-6563 item 3).
//!   The reader lays it over the frame held and draws only it again; the
//!   rest of the page is the frame held, untouched and unread.
//!
//! Measured on 800 real pages (22 October 2026): runs encode in a tenth of
//! the time of the earlier PNG images, and the changes that flashing makes
//! are a seventh of a PNG image's bytes. Raw bounds the worst case, so a
//! frame always fits one message.
//!
//! The reader faces a process that may have been compromised only in the
//! other direction, but reads as strictly as every reader here: each count
//! is bounded before use, the dots must fill the page exactly, and every
//! index must lie within the palette.

use interface_core::canvas::{PAGE_HEIGHT, PAGE_WIDTH};

#[cfg(test)]
mod tests;

/// The palette of the engine's resolved colour mode: the Colour Map of
/// Presentation Levels 2.5 and 3.5, 32 entries (EN 300 706 clause 12.4),
/// then the receiver's own eight colours, in which the engine draws the
/// status area and a receiver-drawn row 24 whatever the page's Colour Map
/// holds (the engine's DEC-2464).
pub const MAX_COLOURS: usize = neoteletext_core::consts::RESOLVED_COLOURS;
/// The dots of a page, 480 by 500.
pub const PAGE_DOTS: usize = PAGE_WIDTH as usize * PAGE_HEIGHT as usize;
/// The most times a page may flash in any one second, whatever draws it:
/// WCAG 2.2 success criterion 2.3.1, "Web pages do not contain anything
/// that flashes more than three times in any one second period" (W3C,
/// <https://www.w3.org/TR/WCAG22/>). The one definition: the trusted core
/// holds every page's frames to it over a large area (its `flash_meter`),
/// and the script library a colour entry's changes and a NAPLPS blink's
/// cycle (rdm TODO-7276; the security review of 3 December 2026, finding
/// P02-1).
pub const MAX_FLASHES_PER_SECOND: u32 = 3;
/// Red, green and blue: the bytes of one palette entry.
pub(crate) const RGB_BYTES: usize = 3;
const FORM_RAW: u8 = 0;
const FORM_RUNS: u8 = 1;
const FORM_CHANGES: u8 = 2;
const FORM_AREA: u8 = 3;
/// The longest run a pair can say.
const MAX_RUN: usize = u8::MAX as usize;
/// The most dots one group of a changes form can skip or change.
const MAX_GROUP: usize = u16::MAX as usize;
const VERSION_BYTES: usize = 4;
const GROUP_BYTES: usize = 4;
/// An area's left column, top row, width and height, two bytes each.
const AREA_BYTES: usize = 8;
/// The longest image: a full palette, the screen colour, the form, and a
/// raw page, which is never larger than the form chosen.
pub const MAX_IMAGE: usize = 1 + MAX_COLOURS * RGB_BYTES + 1 + 1 + PAGE_DOTS;
const _: () = assert!(MAX_IMAGE + 6 <= crate::MAX_PAYLOAD, "an image and its key and version fit one message");
/// The fewest bytes a page in runs can take: every run its longest. Changes
/// no longer than this are never beaten by runs, which are then not tried.
const LEAST_RUNS: usize = 2 * PAGE_DOTS.div_ceil(MAX_RUN);
/// Room reserved for an image: the 95th percentile of 800 real pages in
/// runs, 28,939 bytes (measured 22 October 2026), rounded up; a longer one
/// grows.
const EXPECTED_IMAGE: usize = 32 * 1024;

/// A rectangle of a teletext page, in its dots (animation.md ANIM-5): what
/// a decoder says changed of a page, and what the trusted core sends the
/// interface of a frame when only that changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageArea {
    /// The left column.
    pub x: u16,
    /// The top row.
    pub y: u16,
    /// Columns.
    pub width: u16,
    /// Rows.
    pub height: u16,
}

impl PageArea {
    /// The whole page.
    pub const WHOLE: Self = Self { x: 0, y: 0, width: PAGE_WIDTH, height: PAGE_HEIGHT };

    /// Its dots.
    #[must_use]
    pub fn dots(self) -> usize {
        usize::from(self.width).saturating_mul(usize::from(self.height))
    }

    /// Whether it lies in the page and holds a dot.
    #[must_use]
    pub fn fits(self) -> bool {
        self.dots() != 0
            && u32::from(self.x).saturating_add(u32::from(self.width)) <= u32::from(PAGE_WIDTH)
            && u32::from(self.y).saturating_add(u32::from(self.height)) <= u32::from(PAGE_HEIGHT)
    }

    /// Whether it is the whole page.
    #[must_use]
    pub fn whole(self) -> bool {
        self == Self::WHOLE
    }

    /// The smallest area holding this one and `other`, both in the page.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = self.x.saturating_add(self.width).max(other.x.saturating_add(other.width));
        let bottom = self.y.saturating_add(self.height).max(other.y.saturating_add(other.height));
        Self { x, y, width: right.saturating_sub(x), height: bottom.saturating_sub(y) }
    }

    /// The range of a whole page's dots, row by row, that row `row` of the
    /// area covers; none past its foot or off the page.
    #[must_use]
    pub fn row(self, row: usize) -> Option<core::ops::Range<usize>> {
        if row >= usize::from(self.height) {
            return None;
        }
        let start = usize::from(self.y).checked_add(row)?.checked_mul(usize::from(PAGE_WIDTH))?.checked_add(usize::from(self.x))?;
        let end = start.checked_add(usize::from(self.width))?;
        (end <= PAGE_DOTS).then_some(start..end)
    }
}

/// A page image as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Red, green and blue of each colour.
    pub palette: Vec<[u8; 3]>,
    /// The palette index of the screen around the page: the page's Default
    /// Screen Colour or Full Screen Colour (EN 300 706 Table 4, clause 12.3).
    pub screen: u8,
    /// One palette index per dot, row by row.
    pub indices: Vec<u8>,
}

/// What reading a page image into the frame held found besides its dots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// Red, green and blue of each colour.
    pub palette: Vec<[u8; 3]>,
    /// The palette index of the screen around the page.
    pub screen: u8,
    /// The only dots that may differ from the frame held, for an image in
    /// the area form; none when any dot may.
    pub area: Option<PageArea>,
}

/// What a reader holds of a page, to read an image against: the version
/// of its frame, and how many colours that frame's dots were checked
/// against (none when unknown), so that an image in as many colours or
/// more need not check the dots it leaves as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    /// The version of the frame held.
    pub version: u32,
    /// Every dot of the frame held is below this, when known.
    pub colours: Option<usize>,
}

/// The body of a changes or area form after its version, when that
/// version is the frame held's and a whole frame (`held_dots`) is held.
fn against(body: &[u8], held: Option<Held>, held_dots: usize) -> Result<&[u8], FrameError> {
    let (version, rest) = body.split_at_checked(VERSION_BYTES).ok_or(FrameError::Shape)?;
    let version = u32::from_be_bytes(version.try_into().map_err(|_| FrameError::Shape)?);
    held.filter(|held| held.version == version && held_dots == PAGE_DOTS).ok_or(FrameError::Base)?;
    Ok(rest)
}

/// What is wrong with an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The palette is empty or larger than [`MAX_COLOURS`].
    Palette,
    /// The screen colour or a dot lies outside the palette.
    Index,
    /// The form byte names no form.
    Form,
    /// The dots do not fill the page exactly, or the bytes end early or
    /// run on.
    Shape,
    /// A run or a group of length 0 where one is not allowed.
    Empty,
    /// A changes form against a frame that is not the one held.
    Base,
}

impl core::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::Palette => "palette of no colours or more than the resolved mode's",
            Self::Index => "an index outside the palette",
            Self::Form => "an unknown form",
            Self::Shape => "dots that do not fill the page",
            Self::Empty => "an empty run or group",
            Self::Base => "changes against a frame not held",
        })
    }
}

fn header(palette: &[[u8; 3]], screen: u8, form: u8, capacity: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(capacity);
    out.push(u8::try_from(palette.len()).unwrap_or(0));
    for colour in palette {
        out.extend_from_slice(colour);
    }
    out.push(screen);
    out.push(form);
    out
}

fn runs(palette: &[[u8; 3]], screen: u8, indices: &[u8]) -> Vec<u8> {
    let mut out = header(palette, screen, FORM_RUNS, EXPECTED_IMAGE);
    let mut rest = indices;
    while let Some(&value) = rest.first() {
        let run = rest.iter().take(MAX_RUN).take_while(|&&dot| dot == value).count();
        out.push(value);
        out.push(u8::try_from(run).unwrap_or(u8::MAX));
        rest = rest.get(run..).unwrap_or_default();
    }
    out
}

fn changes(palette: &[[u8; 3]], screen: u8, indices: &[u8], base: u32, previous: &[u8]) -> Vec<u8> {
    let mut out = header(palette, screen, FORM_CHANGES, EXPECTED_IMAGE);
    out.extend_from_slice(&base.to_be_bytes());
    let mut at = 0;
    let from = |at: usize| indices.get(at..).unwrap_or_default().iter().zip(previous.get(at..).unwrap_or_default()).take(MAX_GROUP);
    while at < indices.len() {
        let same = from(at).take_while(|(now, before)| now == before).count();
        at = at.saturating_add(same);
        let changed = from(at).take_while(|(now, before)| now != before).count();
        out.extend_from_slice(&u16::try_from(same).unwrap_or(u16::MAX).to_be_bytes());
        out.extend_from_slice(&u16::try_from(changed).unwrap_or(u16::MAX).to_be_bytes());
        out.extend_from_slice(indices.get(at..at.saturating_add(changed)).unwrap_or_default());
        at = at.saturating_add(changed);
    }
    out
}

/// Encodes a page image in its smallest form: changes against `previous`
/// (the version and indices the interface holds) when given, runs, or raw.
/// `None` when the image is not a page's shape.
#[must_use]
pub fn encode(palette: &[[u8; 3]], screen: u8, indices: &[u8], previous: Option<(u32, &[u8])>) -> Option<Vec<u8>> {
    if palette.is_empty() || palette.len() > MAX_COLOURS || indices.len() != PAGE_DOTS || usize::from(screen) >= palette.len() {
        return None;
    }
    let against = previous.filter(|(_, previous)| previous.len() == PAGE_DOTS).map(|(base, previous)| changes(palette, screen, indices, base, previous));
    let mut best = match against {
        Some(against) if against.len() <= LEAST_RUNS => against,
        Some(against) => {
            let whole = runs(palette, screen, indices);
            if against.len() < whole.len() { against } else { whole }
        }
        None => runs(palette, screen, indices),
    };
    if best.len() > MAX_IMAGE {
        best = header(palette, screen, FORM_RAW, MAX_IMAGE);
        best.extend_from_slice(indices);
    }
    Some(best)
}

/// Encodes the rectangle `area` of a page image, `indices` being the whole
/// page, as an area form against version `base`, which the interface holds
/// and which differs from `indices` only inside `area`. `None` when the
/// image is not a page's shape, the area does not lie in the page, or the
/// area's runs would be longer than the longest image: the caller then
/// encodes the page with [`encode`].
#[must_use]
pub fn encode_area(palette: &[[u8; 3]], screen: u8, indices: &[u8], area: PageArea, base: u32) -> Option<Vec<u8>> {
    if palette.is_empty() || palette.len() > MAX_COLOURS || indices.len() != PAGE_DOTS || usize::from(screen) >= palette.len() || !area.fits() {
        return None;
    }
    let mut out = header(palette, screen, FORM_AREA, EXPECTED_IMAGE.min(area.dots().saturating_mul(2)));
    out.extend_from_slice(&base.to_be_bytes());
    for field in [area.x, area.y, area.width, area.height] {
        out.extend_from_slice(&field.to_be_bytes());
    }
    // The area's dots row by row, in runs that may cross from one of its
    // rows to the next.
    let mut run: Option<(u8, usize)> = None;
    for row in 0..usize::from(area.height) {
        for &dot in indices.get(area.row(row)?)? {
            run = match run {
                Some((value, length)) if value == dot && length < MAX_RUN => Some((value, length.saturating_add(1))),
                Some((value, length)) => {
                    out.push(value);
                    out.push(u8::try_from(length).unwrap_or(u8::MAX));
                    Some((dot, 1))
                }
                None => Some((dot, 1)),
            };
        }
        if out.len() > MAX_IMAGE {
            return None;
        }
    }
    if let Some((value, length)) = run {
        out.push(value);
        out.push(u8::try_from(length).unwrap_or(u8::MAX));
    }
    (out.len() <= MAX_IMAGE).then_some(out)
}

/// The version a changes or area form is against, so the reader can find
/// the frame it needs; none for the other forms.
#[must_use]
pub fn base(bytes: &[u8]) -> Option<u32> {
    let colours = usize::from(*bytes.first()?);
    let form_at = 1_usize.saturating_add(colours.saturating_mul(RGB_BYTES)).saturating_add(1);
    if !matches!(*bytes.get(form_at)?, FORM_CHANGES | FORM_AREA) {
        return None;
    }
    let version = bytes.get(form_at.saturating_add(1)..form_at.saturating_add(1).saturating_add(VERSION_BYTES))?;
    Some(u32::from_be_bytes(version.try_into().ok()?))
}

/// Reads a page image; `held` is the version and indices of the frame of
/// the same page the reader holds, which a changes or area form is applied
/// to. It copies the frame held: [`decode_into`] reads in place.
///
/// # Errors
/// The first rule the bytes break.
pub fn decode(bytes: &[u8], held: Option<(u32, &[u8])>) -> Result<Image, FrameError> {
    let mut indices = held.map(|(_, indices)| indices.to_vec()).unwrap_or_default();
    let read = decode_into(bytes, held.map(|(version, _)| Held { version, colours: None }), &mut indices)?;
    Ok(Image { palette: read.palette, screen: read.screen, indices })
}

/// Reads a page image into `indices`, which hold the frame `held`
/// describes when there is one: a changes or area form changes them in
/// place, with no copy of the page, and a whole form replaces them. Every
/// bound is checked as strictly as a whole image's: the dots must fill the
/// page, an area must lie in it, and every dot of the frame that results
/// must lie within the palette.
///
/// On [`FrameError::Base`], and on any error of a whole form, `indices`
/// are as they were. On another error of a changes or area form they may
/// hold part of the change: the frame is broken, and the reader drops it.
///
/// # Errors
/// The first rule the bytes break.
pub fn decode_into(bytes: &[u8], held: Option<Held>, indices: &mut Vec<u8>) -> Result<Read, FrameError> {
    let (&colours, rest) = bytes.split_first().ok_or(FrameError::Shape)?;
    let colours = usize::from(colours);
    if colours == 0 || colours > MAX_COLOURS {
        return Err(FrameError::Palette);
    }
    let (palette, rest) = rest.split_at_checked(colours.saturating_mul(RGB_BYTES)).ok_or(FrameError::Shape)?;
    let palette = palette.as_chunks::<RGB_BYTES>().0.to_vec();
    let [screen, form, body @ ..] = rest else { return Err(FrameError::Shape) };
    if usize::from(*screen) >= colours {
        return Err(FrameError::Index);
    }
    // The largest index of `dots`, in one pass the compiler can vectorise.
    let within = |dots: &[u8]| dots.iter().copied().max().is_none_or(|largest| usize::from(largest) < colours);
    // Whether the dots the form leaves as they were must be checked too:
    // those of the frame held lie within its own colours, which may be
    // more than this image's.
    let check_held = held.and_then(|held| held.colours).is_none_or(|held| held > colours);
    let area = match *form {
        FORM_RAW if body.len() == PAGE_DOTS => {
            if !within(body) {
                return Err(FrameError::Index);
            }
            indices.clear();
            indices.extend_from_slice(body);
            None
        }
        FORM_RAW => return Err(FrameError::Shape),
        FORM_RUNS => {
            let mut dots = Vec::with_capacity(PAGE_DOTS);
            read_runs(body, &mut dots, PAGE_DOTS)?;
            if dots.len() != PAGE_DOTS {
                return Err(FrameError::Shape);
            }
            if !within(&dots) {
                return Err(FrameError::Index);
            }
            *indices = dots;
            None
        }
        FORM_CHANGES => {
            let rest = against(body, held, indices.len())?;
            // Read once to check every group before a dot is changed.
            apply_changes(rest, None, &within)?;
            apply_changes(rest, Some(&mut *indices), &within)?;
            if check_held && !within(indices.as_slice()) {
                return Err(FrameError::Index);
            }
            None
        }
        FORM_AREA => {
            let rest = against(body, held, indices.len())?;
            let (fields, runs) = rest.split_at_checked(AREA_BYTES).ok_or(FrameError::Shape)?;
            let field = |at: usize| fields.get(at..at.saturating_add(2)).and_then(|pair| pair.try_into().ok()).map(u16::from_be_bytes).ok_or(FrameError::Shape);
            let area = PageArea { x: field(0)?, y: field(2)?, width: field(4)?, height: field(6)? };
            if !area.fits() {
                return Err(FrameError::Shape);
            }
            let mut dots = Vec::with_capacity(area.dots());
            read_runs(runs, &mut dots, area.dots())?;
            if dots.len() != area.dots() {
                return Err(FrameError::Shape);
            }
            if !within(&dots) {
                return Err(FrameError::Index);
            }
            for (row, line) in dots.chunks_exact(usize::from(area.width)).enumerate() {
                let place = area.row(row).and_then(|range| indices.get_mut(range)).ok_or(FrameError::Shape)?;
                place.copy_from_slice(line);
            }
            if check_held && !within(indices.as_slice()) {
                return Err(FrameError::Index);
            }
            Some(area)
        }
        _ => return Err(FrameError::Form),
    };
    if indices.len() != PAGE_DOTS {
        return Err(FrameError::Shape);
    }
    Ok(Read { palette, screen: *screen, area })
}

/// Reads pairs of a dot value and a run of 1 to 255 into `dots`, which
/// may hold no more than `most`.
fn read_runs(body: &[u8], dots: &mut Vec<u8>, most: usize) -> Result<(), FrameError> {
    let (pairs, odd) = body.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(FrameError::Shape);
    }
    for &[value, run] in pairs {
        if run == 0 {
            return Err(FrameError::Empty);
        }
        if dots.len().saturating_add(usize::from(run)) > most {
            return Err(FrameError::Shape);
        }
        dots.extend(core::iter::repeat_n(value, usize::from(run)));
    }
    Ok(())
}

/// Reads a changes form's groups, `rest`, to the end of the page: into
/// `indices` when given, else only checking each group's bounds and that
/// its values lie within the palette (`within`).
fn apply_changes(mut rest: &[u8], mut indices: Option<&mut Vec<u8>>, within: &dyn Fn(&[u8]) -> bool) -> Result<(), FrameError> {
    let mut at = 0_usize;
    while at < PAGE_DOTS {
        let (group, after) = rest.split_at_checked(GROUP_BYTES).ok_or(FrameError::Shape)?;
        let [same_high, same_low, changed_high, changed_low] = group else { return Err(FrameError::Shape) };
        let same = usize::from(u16::from_be_bytes([*same_high, *same_low]));
        let changed = usize::from(u16::from_be_bytes([*changed_high, *changed_low]));
        if same == 0 && changed == 0 {
            return Err(FrameError::Empty);
        }
        at = at.saturating_add(same);
        let end = at.saturating_add(changed);
        let (values, after) = after.split_at_checked(changed).ok_or(FrameError::Shape)?;
        if end > PAGE_DOTS {
            return Err(FrameError::Shape);
        }
        match indices.as_deref_mut() {
            Some(indices) => indices.get_mut(at..end).ok_or(FrameError::Shape)?.copy_from_slice(values),
            None if !within(values) => return Err(FrameError::Index),
            None => {}
        }
        at = end;
        rest = after;
    }
    if at != PAGE_DOTS || !rest.is_empty() {
        return Err(FrameError::Shape);
    }
    Ok(())
}
