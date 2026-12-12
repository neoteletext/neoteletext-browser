//! G0 of DEC-7699 item 10 (TODO-7705; script-api.md section 5.3): the
//! page's local triplets counted incrementally. Every teletext edit used to
//! clone the whole page model and lay out its whole enhancement stream,
//! 13 to 69 µs a call measured (`tmp/perf-analysis-2026-12`). The plane's
//! own triplets of one row depend only on that row's cells, overlay,
//! bitmap colours and controls and on the page's settings
//! ([`Model::row_triplets`]), so they are kept here row by row; an edit
//! lays out again only the rows it changed, and the page's total is
//! counted from the kept rows and the script's program by the same walk
//! [`Enhancement::layout`] makes ([`Enhancement::count`]), without writing
//! the stream.
//!
//! `LOCAL_TRIPLETS` (208, EN 300 706 clauses 9.4.1 and 12.3.1) stays
//! exactly enforced: the count equals the full layout's length after any
//! sequence of edits, which the module's tests and the fuzz target
//! `script_triplet_count` assert against [`Model::layout`], the full
//! re-encoding.

use neoteletext_core::consts::{MODE_SET_ACTIVE_POSITION, ROW_ADDRESS_BASE};
use neoteletext_core::packet::Triplet;
use protocol::script::batch::FIRST_SCRIPT_ROW;

use super::enhancement::{Enhancement, Layout, placed_in_row};
use super::limits::PLANE_ROWS;
use super::model::Model;

/// The row of the plane's line `line` (0 for row 1).
fn row_at(line: usize) -> u8 {
    u8::try_from(line).unwrap_or(u8::MAX).saturating_add(FIRST_SCRIPT_ROW)
}

/// Rows laid out again by an edit, not yet kept: each line and its
/// triplets.
pub type Fresh = Vec<(usize, Vec<Triplet>)>;

/// Each plane row's own column triplets, as [`Model::row_triplets`]
/// writes them for the page as it is.
#[derive(Debug, Default)]
pub struct Laid {
    rows: [Vec<Triplet>; PLANE_ROWS],
}

impl Laid {
    /// Every row laid out again from `model`, as when the page's language
    /// changes or a change touched what no comparison of rows sees.
    pub fn rebuild(&mut self, model: &Model, page_value: u8) {
        for (line, triplets) in self.rows.iter_mut().enumerate() {
            model.row_triplets(line, page_value, triplets);
        }
    }

    /// The rows of `after` that may lay out differently from `before`,
    /// laid out: every row when the settings differ (every row reads them),
    /// otherwise the rows [`Model::row_differs`] names. Nothing is kept yet.
    #[must_use]
    pub fn relay(before: &Model, after: &Model, page_value: u8) -> Fresh {
        let all = before.settings != after.settings;
        let mut fresh = Fresh::new();
        for line in 0..PLANE_ROWS {
            if all || before.row_differs(after, line) {
                let mut triplets = Vec::new();
                after.row_triplets(line, page_value, &mut triplets);
                fresh.push((line, triplets));
            }
        }
        fresh
    }

    /// The rows of `model` whose cells differ from `before`'s (a plane-only
    /// edit: nothing else of the page changed), laid out.
    #[must_use]
    pub fn relay_plane(before: &super::model::Plane, model: &Model, page_value: u8) -> Fresh {
        let mut fresh = Fresh::new();
        for (line, (was, now)) in before.iter().zip(&model.plane).enumerate() {
            if was != now {
                let mut triplets = Vec::new();
                model.row_triplets(line, page_value, &mut triplets);
                fresh.push((line, triplets));
            }
        }
        fresh
    }

    /// The triplets of the row at `line`: `fresh`'s where it laid the row
    /// out again, else the kept ones.
    fn row<'a>(&'a self, fresh: &'a Fresh, line: usize) -> &'a [Triplet] {
        fresh.iter().find(|(held, _)| *held == line).map_or_else(|| self.rows.get(line).map_or(&[][..], Vec::as_slice), |(_, triplets)| triplets.as_slice())
    }

    /// The page's local triplets with `fresh`'s rows in place of the kept
    /// ones and `enhancement` as the program and objects: what
    /// [`Enhancement::layout`] of the whole would hold.
    #[must_use]
    pub fn count_with(&self, fresh: &Fresh, enhancement: &Enhancement) -> usize {
        enhancement.count((0..PLANE_ROWS).flat_map(|line| placed_in_row(row_at(line), self.row(fresh, line))))
    }

    /// Keeps `fresh`'s rows.
    pub fn install(&mut self, fresh: Fresh) {
        for (line, triplets) in fresh {
            if let Some(slot) = self.rows.get_mut(line) {
                *slot = triplets;
            }
        }
    }

    /// The plane's triplets as [`Model::plane_stream`] writes them: each row
    /// that has any, after its Set Active Position.
    #[must_use]
    pub fn plane_stream(&self) -> Vec<Triplet> {
        let mut out = Vec::new();
        for (line, triplets) in self.rows.iter().enumerate() {
            if triplets.is_empty() {
                continue;
            }
            out.push(Triplet { address: ROW_ADDRESS_BASE.saturating_add(row_at(line)), mode: MODE_SET_ACTIVE_POSITION, data: 0 });
            out.extend_from_slice(triplets);
        }
        out
    }

    /// The page's packets X/26 laid out from the kept rows: what the step
    /// sends ([`super::Teletext::fill`]).
    #[must_use]
    pub fn layout(&self, enhancement: &Enhancement) -> Layout {
        enhancement.layout(&self.plane_stream())
    }

    /// The bytes held at most: each row's triplets, a row's column
    /// triplets being at most a few for each of its forty cells.
    #[must_use]
    pub fn state_bytes(&self) -> usize {
        self.rows.iter().fold(size_of::<Self>(), |sum, row| sum.saturating_add(row.capacity().saturating_mul(size_of::<Triplet>())))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "tests")]

    use super::*;
    use crate::teletext::limits::LOCAL_TRIPLETS;
    use crate::teletext::model::{OverlayCell, PlaneCell};
    use neoteletext_core::consts::SPACE;

    /// The page value of Latin English, the tests' page.
    const PAGE_VALUE: u8 = 0;

    /// A small deterministic generator, so the test needs no crate.
    struct Steps(u64);

    impl Steps {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, end: u64) -> u64 {
            self.next() % end
        }
    }

    /// After every edit of a long random sequence, the kept rows' count
    /// equals the full layout's length, and the kept rows' stream equals
    /// the model's own (G0's equality, DEC-7699 item 10).
    #[test]
    fn the_running_count_equals_the_full_layout_after_every_edit() {
        let mut model = Model::new();
        let mut laid = Laid::default();
        laid.rebuild(&model, PAGE_VALUE);
        let mut steps = Steps(0x9E37_79B9_7F4A_7C15);
        for _ in 0..4000 {
            let before = model.clone();
            let line = usize::try_from(steps.below(u64::try_from(PLANE_ROWS).unwrap())).unwrap();
            let column = usize::try_from(steps.below(40)).unwrap();
            match steps.below(6) {
                // A code, sometimes with a mark or another set.
                0 | 1 => {
                    let code = u8::try_from(steps.below(0x80)).unwrap();
                    let mark = (steps.below(4) == 0).then(|| (0x10 | u8::try_from(steps.below(16)).unwrap(), u8::try_from(0x41 + steps.below(26)).unwrap()));
                    let set = (steps.below(6) == 0).then(|| u8::try_from(steps.below(0x50)).unwrap());
                    model.plane[line][column] = PlaneCell { code, mark, set };
                }
                // An overlay look.
                2 => {
                    model.overlay[line][column] = OverlayCell {
                        character: None,
                        ink: (steps.below(2) == 0).then(|| u8::try_from(steps.below(32)).unwrap()),
                        paper: (steps.below(2) == 0).then(|| u8::try_from(steps.below(32)).unwrap()),
                        flash: (steps.below(3) == 0).then(|| steps.below(2) == 0),
                    };
                }
                // A row cleared.
                3 => model.plane[line] = [PlaneCell::code(SPACE); 40],
                // The settings.
                4 => model.settings.substitution = !model.settings.substitution,
                // The program: a Full Row Colour, or emptied.
                _ => {
                    if steps.below(3) == 0 {
                        model.enhancement.program.clear();
                    } else {
                        let triplet = neoteletext_core::packet::TripletFunction::FullRowColour {
                            address: ROW_ADDRESS_BASE.saturating_add(row_at(line)),
                            colour: neoteletext_core::packet::ColourData { index: u8::try_from(steps.below(32)).unwrap(), high: 0 },
                        }
                        .to_triplet();
                        model.enhancement.program.push(crate::teletext::enhancement::Element::Fixed(triplet));
                    }
                }
            }
            let fresh = Laid::relay(&before, &model, PAGE_VALUE);
            let counted = laid.count_with(&fresh, &model.enhancement);
            laid.install(fresh);
            let full = model.layout(PAGE_VALUE);
            // The full layout stops writing a row past the bound, which is
            // enough to refuse; below it the two are equal exactly.
            if full.triplets.len() <= LOCAL_TRIPLETS {
                assert_eq!(counted, full.triplets.len());
                assert_eq!(laid.plane_stream(), model.plane_stream(PAGE_VALUE));
                assert_eq!(laid.layout(&model.enhancement), full);
            } else {
                assert!(counted > LOCAL_TRIPLETS, "the full layout passes the bound and the count, {counted}, does not");
            }
        }
    }
}
