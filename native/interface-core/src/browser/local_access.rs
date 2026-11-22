//! The trusted strip's indication that the browser was started with
//! `--allow-local-ips` (the browser's DEC-7466 item 3, REQ-7476): for every
//! tab, beside the address, in the words the trusted core wrote from the
//! list alone. A page can neither draw it nor cover it (DEC-7399's rules
//! for the trusted indications): it is drawn in the strip, which no page
//! reaches. And the settings panel's line on the local network.

use alloc::string::String;

use crate::browser::Browser;
use crate::canvas::Canvas;
use crate::geometry::Rect;
use crate::text::left_centred;
use crate::theme::{FIELD_INK, INSECURE, ROW_STATUS};

/// The settings panel's line on the local network, which no setting
/// reaches (DEC-7466 item 2).
pub(in crate::browser) const LOCAL_NETWORK_SETTING: &str = "Reached only when the browser is started with --allow-local-ips";

/// The indication's padding, corner and inset in the address field, as
/// the strip's other badges have them.
const BADGE_PADDING: f64 = 10.0;
const BADGE_RADIUS: f64 = 4.0;
const BADGE_INSET: f64 = 6.0;

impl Browser {
    /// The browser was started with `--allow-local-ips`: the indication,
    /// as the trusted core said it once at the start.
    pub fn set_local_access(&mut self, said: String) {
        self.local_access = Some(said);
    }

    /// Draws the indication at the right of `area`, the address field's
    /// text, while local access is on; returns the area left.
    pub(in crate::browser) fn draw_local_access<C: Canvas + ?Sized>(&self, canvas: &mut C, area: Rect) -> Rect {
        let Some(said) = &self.local_access else { return area };
        let width = canvas.text_width(said, ROW_STATUS) + 2.0 * BADGE_PADDING;
        let badge = Rect::new((area.x1 - width).max(area.x0), area.y0 + BADGE_INSET, area.x1, area.y1 - BADGE_INSET);
        canvas.fill(badge, BADGE_RADIUS, INSECURE);
        canvas.push_clip(badge);
        left_centred(canvas, badge, BADGE_PADDING, said, ROW_STATUS, FIELD_INK);
        canvas.pop_clip();
        Rect::new(area.x0, area.y0, (badge.x0 - BADGE_PADDING).max(area.x0), area.y1)
    }
}

#[cfg(test)]
mod tests;
