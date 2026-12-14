//! Whose the mouse wheel is where the pointer is, and so whether the
//! pointer shows the wheel indicator: one decision, which the wheel's
//! handling (`Browser::terminal_wheel`, `Browser::wheel_lines`,
//! `Browser::scroll_by`) and the pointer's shape (`Browser::cursor`, by
//! way of `Browser::wheel_cursor`) both read, so that the two cannot
//! disagree (DEC-6633 item 1, kept by DEC-8059).
//!
//! The browser steps pages and sub-pages, and shows the indicator, only
//! outside the open page's picture, never over it, on every page (the
//! owner, 13 December 2026: "the page scroll wheel must only work OUTSIDE
//! a page, not over it. everywhere", DEC-8059). Over the picture the wheel
//! is the page's where the page claims it, and otherwise nothing's. What
//! the page asks for, by its rule table or its scripts, and the browser's
//! own modifier are not inputs: the rule they used to decide recurred as
//! a fault with each new way a page could take input (DEC-8059).
//!
//! It is a pure function of an explicit state, [`WheelState`], rather than
//! a machine with states of its own as the four of DEC-6358 and DEC-6360
//! are: every input is a fact true at the moment it is read (where the
//! pointer is, the trusted core's last word on whether the page claims
//! the wheel there, the ways there are items to step to), and none of
//! them needs a history the interface keeps. The interface reads the
//! decision again whenever the trusted core's word arrives
//! (`App::show_typing`, then `App::act`), and after every frame drawn, so
//! that a new claim, a new page or a new count of sub-pages changes the
//! pointer without the pointer moving.
//!
//! | Place | The page claims the wheel here | Owner |
//! |---|---|---|
//! | `Elsewhere` | no | `Scroll` |
//! | `Elsewhere` | yes | `Scroll` |
//! | `Wall` | no | `Scroll` |
//! | `Wall` | yes | `Scroll` |
//! | `Margin` | no | `Steps` |
//! | `Margin` | yes | `Steps` |
//! | `Picture` | no | `Still` |
//! | `Picture` | yes | `Page` |
//! | `Filmstrip` | no | `Filmstrip` |
//! | `Filmstrip` | yes | `Filmstrip` |
//!
//! `Filmstrip` slides the open tab filmstrip's row of pictures (REQ-6640
//! item 6): over it nothing beneath scrolls or steps, and no claim
//! counts, since the filmstrip covers the page and the strip then has the
//! keys and the mouse.
//!
//! `Steps` steps the open page's sub-pages when it has them and the
//! magazine's pages when it has none (REQ-6349), with the ways there are
//! items to step to; the pointer shows the wheel indicator exactly where
//! the owner is `Steps` and there is at least one way (REQ-6356 item 1),
//! unless a shape of higher precedence is chosen first (`Browser::cursor`).
//! A claim counts only over the picture, since the trusted core hears the
//! pointer only there.

/// Where the pointer is, as the wheel sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::browser) enum WheelPlace {
    /// Over the open tab filmstrip, which lies over everything below the
    /// strip (REQ-6640).
    Filmstrip,
    /// Outside the page area, or on something of the browser's own over
    /// it that takes the wheel or keeps it from the page: a tip that
    /// scrolls, a drop-down, a popover, a panel, the console, the phone
    /// panel, the remote, the page-size bar, and in full screen the strip
    /// and its exit button.
    Elsewhere,
    /// In the page area with no page zoomed: the wall of pages.
    Wall,
    /// In the page area beside the zoomed open page.
    Margin,
    /// Over the open page's picture.
    Picture,
}

/// Every input of the decision, each a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::browser) struct WheelState {
    /// Where the pointer is.
    pub(in crate::browser) place: WheelPlace,
    /// The open page claims the wheel where the pointer is: the page takes
    /// the mouse, the pointer is on its picture, and the trusted core says
    /// a script of the page claims the wheel (script-api.md section 4.3)
    /// or the pointer is inside an enabled `wheel` rule's rectangle
    /// (RULE-51 item 4).
    pub(in crate::browser) claimed: bool,
    /// The ways there are items to step to, before and after the one
    /// shown, in the list the wheel steps (REQ-6356 item 1).
    pub(in crate::browser) ways: Ways,
}

/// The ways there are items to step to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::browser) struct Ways {
    /// There is an item before the one shown.
    pub(in crate::browser) up: bool,
    /// There is an item after the one shown.
    pub(in crate::browser) down: bool,
}

/// Whose the wheel is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::browser) enum WheelOwner {
    /// The browser's, to scroll or slide what is under the pointer, or to
    /// keep it from what lies beneath.
    Scroll,
    /// The open page's, which claims it here: sent to the trusted core
    /// for the page's scripts or its `wheel` rule.
    Page,
    /// Nobody's: over the picture of a page that does not claim the wheel
    /// there, a turn is neither sent nor used (DEC-8059 item 2).
    Still,
    /// The browser's, to step the open page's sub-pages, or the pages when
    /// it has none.
    Steps(Ways),
    /// The browser's, to slide the open filmstrip (REQ-6640 item 6).
    Filmstrip,
}

/// The decision, by the table of this module.
pub(in crate::browser) const fn wheel_owner(state: WheelState) -> WheelOwner {
    match (state.place, state.claimed) {
        (WheelPlace::Elsewhere | WheelPlace::Wall, _) => WheelOwner::Scroll,
        (WheelPlace::Margin, _) => WheelOwner::Steps(state.ways),
        (WheelPlace::Picture, false) => WheelOwner::Still,
        (WheelPlace::Picture, true) => WheelOwner::Page,
        (WheelPlace::Filmstrip, _) => WheelOwner::Filmstrip,
    }
}

impl WheelOwner {
    /// The ways the wheel indicator shows: where the wheel steps and there
    /// is somewhere to step to (REQ-6356 item 1).
    pub(in crate::browser) const fn indicator(self) -> Option<Ways> {
        match self {
            Self::Steps(ways) if ways.up || ways.down => Some(ways),
            Self::Steps(_) | Self::Scroll | Self::Page | Self::Still | Self::Filmstrip => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: Ways = Ways { up: true, down: true };

    /// One test for each row of the module's table, in its order, each
    /// named by its place and whether the page claims the wheel there.
    macro_rules! rows {
        ($($name:ident: $place:ident, $claimed:literal => $owner:expr;)*) => {
            $(
                #[test]
                fn $name() {
                    let state = WheelState { place: WheelPlace::$place, claimed: $claimed, ways: BOTH };
                    assert_eq!(wheel_owner(state), $owner, "{state:?}");
                }
            )*
        };
    }

    rows! {
        row_01_elsewhere_unclaimed: Elsewhere, false => WheelOwner::Scroll;
        row_02_elsewhere_claimed: Elsewhere, true => WheelOwner::Scroll;
        row_03_wall_unclaimed: Wall, false => WheelOwner::Scroll;
        row_04_wall_claimed: Wall, true => WheelOwner::Scroll;
        row_05_margin_unclaimed: Margin, false => WheelOwner::Steps(BOTH);
        row_06_margin_claimed: Margin, true => WheelOwner::Steps(BOTH);
        row_07_picture_unclaimed: Picture, false => WheelOwner::Still;
        row_08_picture_claimed: Picture, true => WheelOwner::Page;
        row_09_filmstrip_unclaimed: Filmstrip, false => WheelOwner::Filmstrip;
        row_10_filmstrip_claimed: Filmstrip, true => WheelOwner::Filmstrip;
    }

    /// The indicator shows exactly where the wheel steps and has a way to
    /// step, with those ways.
    #[test]
    fn the_indicator_shows_only_where_the_wheel_steps_somewhere() {
        let one = Ways { up: false, down: true };
        assert_eq!(WheelOwner::Steps(one).indicator(), Some(one));
        assert_eq!(WheelOwner::Steps(Ways { up: false, down: false }).indicator(), None, "nothing to step to");
        assert_eq!(WheelOwner::Page.indicator(), None);
        assert_eq!(WheelOwner::Still.indicator(), None, "over the picture, never (DEC-8059)");
        assert_eq!(WheelOwner::Scroll.indicator(), None);
    }
}
