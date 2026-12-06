//! The pointer on a page drawn in ReGIS (REQ-6377): which pixel of the
//! picture it is over, found from the rectangle the picture is drawn in.
//!
//! A picture is 960 by 540 pixels (DEC-7715, DEC-7789) and a teletext
//! page's image 480 dots across, so a place found through the image's dots
//! could name only every other column. Every lookup in the picture's pick record (what a click
//! lands on, what the pointer is over) uses the pixel found here.

use crate::canvas::{PageKey, PictureLanguage};
use crate::geometry::{Point, Rect};

/// Half of a cursor's blink, in ticks of the presentation clock, of which
/// there are sixty a second (neoteletext-common's `docs/animation.md`
/// ANIM-1): 32 ticks, 533 milliseconds, about the half period common
/// terminals blink at. It is here, outside the typing code, because the
/// decoder blinks the cursor drawing of a ReGIS page at the same period
/// (REQ-6378), with or without typing compiled in.
pub const BLINK_HALF_TICKS: u32 = 32;
/// [`BLINK_HALF_TICKS`] on the interface's clock of milliseconds.
pub const BLINK_MILLISECONDS: u64 = neoteletext_core::consts::presentation_tick_due_us(BLINK_HALF_TICKS) / MICROSECONDS_PER_MILLISECOND;
const MICROSECONDS_PER_MILLISECOND: u64 = 1_000;
const _: () = assert!(BLINK_MILLISECONDS == 533);

/// Where the pointer is on a page drawn in ReGIS, as the interface tells
/// the trusted core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegisPointer {
    /// The open page.
    pub key: PageKey,
    /// The pixel of the picture under the pointer, in the picture's own
    /// pixels ([`PictureLanguage::width`] by [`PictureLanguage::height`]);
    /// `None` when the pointer is off the picture.
    pub at: Option<(u16, u16)>,
    /// The main button, or the finger, is down.
    pub pressed: bool,
    /// It is a finger, which presses and does not hover.
    pub finger: bool,
    /// How many of the picture's pixels, across and down, one screen pixel
    /// covers where the picture is drawn ([`span_of`]): 1 when it is shown
    /// at its own size or larger. The trusted core looks at that many
    /// under the pointer, up to its bound, so that a target a pixel wide
    /// can be pointed at in a picture shown smaller (renderer parity
    /// PAR-29). Meaningless while `at` is `None`.
    pub span: u8,
}

/// A drawing of a ReGIS picture, or an object of a NAPLPS one, that the
/// keyboard can reach (renderer parity PAR-30): one the pick record names,
/// by its number, with its bounding rectangle in the picture's own pixels
/// and whether it is a link, as the trusted core works it out from the pick
/// record it alone holds. The interface is sent a page's targets in reading
/// order: top edge, then left edge, then number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureTarget {
    /// The drawing's or object's number, 1 to 65,535.
    pub number: u16,
    /// The left edge of its bounding rectangle.
    pub x: u16,
    /// Its top edge.
    pub y: u16,
    /// Its width, at least 1.
    pub width: u16,
    /// Its height, at least 1.
    pub height: u16,
    /// It is a link (REQ-6376, PAR-28): Enter follows it, and a line is
    /// drawn beneath it.
    pub link: bool,
}

impl PictureTarget {
    /// The pixel at the middle of its rectangle, where Enter or Space
    /// presses and releases a target that is not a link (PAR-30).
    #[must_use]
    pub const fn centre(self) -> (u16, u16) {
        (self.x.saturating_add(self.width / 2), self.y.saturating_add(self.height / 2))
    }
}

/// How many of the pixels of a picture drawn in `language` in `rect` one
/// screen pixel covers, across or down, whichever is more, rounded up:
/// 1 when it is shown at its own size or larger, and at most `u8::MAX`.
#[must_use]
pub fn span_of(language: PictureLanguage, rect: Rect) -> u8 {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return 1;
    }
    let across = f64::from(language.width()) / rect.width();
    let down = f64::from(language.height()) / rect.height();
    let covered = libm::ceil(across.max(down)).clamp(1.0, f64::from(u8::MAX));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 1 to 255 just above")]
    let span = covered as u8;
    span
}

/// The pixel of a picture drawn in `language` in `rect` that lies under
/// `point`, or `None` when the point is outside the rectangle. Shown at its own size
/// or larger, every pixel of the picture can be pointed at; shown smaller,
/// the pixels that share a screen pixel are named by the first of them.
#[must_use]
pub fn pixel_under(language: PictureLanguage, rect: Rect, point: Point) -> Option<(u16, u16)> {
    let (width, height) = (language.width(), language.height());
    if !rect.contains(point) || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    // Multiplied before dividing, so that a whole number of pixels comes
    // out whole.
    let across = (point.x - rect.x0) * f64::from(width) / rect.width();
    let down = (point.y - rect.y0) * f64::from(height) / rect.height();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "within the rectangle, as checked, so from 0 to the picture's size")]
    let (across, down) = (libm::floor(across) as u16, libm::floor(down) as u16);
    // The far edges belong to the last pixel.
    Some((across.min(width.saturating_sub(1)), down.min(height.saturating_sub(1))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REQ-6377: the span is how many picture pixels one screen pixel
    /// covers (PAR-29): at its own size or larger, one; at a third of its
    /// size, three.
    #[test]
    fn a_span_is_the_picture_pixels_one_screen_pixel_covers() {
        assert_eq!(span_of(PictureLanguage::Regis, Rect::new(0.0, 0.0, 960.0, 540.0)), 1);
        assert_eq!(span_of(PictureLanguage::Regis, Rect::new(0.0, 0.0, 1920.0, 1080.0)), 1);
        assert_eq!(span_of(PictureLanguage::Regis, Rect::new(10.0, 10.0, 10.0 + 960.0 / 3.0, 190.0)), 3);
        assert_eq!(span_of(PictureLanguage::Naplps, Rect::new(0.0, 0.0, 96.0, 54.0)), 10);
        assert_eq!(span_of(PictureLanguage::Regis, Rect::new(0.0, 0.0, 0.0, 0.0)), 1, "no rectangle: one");
    }

    /// REQ-6377: in a picture shown at twice its size every pixel pair of
    /// the screen maps to its picture pixel, and every one of the 960
    /// columns and 540 rows is reached, in either language.
    #[test]
    fn every_pixel_of_a_picture_shown_larger_can_be_pointed_at() {
        let rect = Rect::new(100.0, 50.0, 2020.0, 1130.0);
        for language in [PictureLanguage::Regis, PictureLanguage::Naplps] {
            let mut columns = alloc::collections::BTreeSet::new();
            let mut rows = alloc::collections::BTreeSet::new();
            for step in 0..1920_u32 {
                let (x, _) = pixel_under(language, rect, Point::new(100.0 + f64::from(step) + 0.5, 60.0)).unwrap();
                assert_eq!(u32::from(x), step / 2);
                columns.insert(x);
            }
            for step in 0..1080_u32 {
                let (_, y) = pixel_under(language, rect, Point::new(110.0, 50.0 + f64::from(step) + 0.5)).unwrap();
                assert_eq!(u32::from(y), step / 2);
                rows.insert(y);
            }
            assert_eq!((columns.len(), rows.len()), (960, 540));
        }
    }

    /// The corners are the picture's corners, and a point outside the
    /// rectangle is on no pixel.
    #[test]
    fn the_corners_are_the_pictures_and_outside_is_nothing() {
        let rect = Rect::new(10.0, 20.0, 490.0, 290.0);
        for language in [PictureLanguage::Regis, PictureLanguage::Naplps] {
            assert_eq!(pixel_under(language, rect, Point::new(10.0, 20.0)), Some((0, 0)));
            assert_eq!(pixel_under(language, rect, Point::new(489.9, 289.9)), Some((959, 539)));
            assert_eq!(pixel_under(language, rect, Point::new(9.9, 100.0)), None);
            assert_eq!(pixel_under(language, rect, Point::new(100.0, 290.5)), None);
        }
    }

    /// Shown at half its size, a screen pixel names the first of the
    /// picture pixels that share it.
    #[test]
    fn a_picture_shown_smaller_names_the_first_pixel_under_each_screen_pixel() {
        let rect = Rect::new(0.0, 0.0, 480.0, 270.0);
        assert_eq!(pixel_under(PictureLanguage::Regis, rect, Point::new(200.0, 120.0)), Some((400, 240)));
        assert_eq!(pixel_under(PictureLanguage::Regis, rect, Point::new(201.0, 121.0)), Some((402, 242)));
    }
}
