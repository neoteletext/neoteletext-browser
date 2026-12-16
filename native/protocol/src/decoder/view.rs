//! How the open page is drawn (`page-controls.md`, decision 67) on the
//! wire: its page, its reveal, hold and mix, the sub-page chosen and its
//! place in the channel's list.

use crate::{Fields, ProtocolError};

/// A view's flags: reveal, hold, mix, a sub-page chosen, and its place.
const VIEW_REVEAL: u8 = 1;
const VIEW_HOLD: u8 = 2;
const VIEW_MIX: u8 = 4;
const VIEW_SUBPAGE: u8 = 8;
const VIEW_PLACE: u8 = 16;
const VIEW_FLAGS: u8 = VIEW_REVEAL | VIEW_HOLD | VIEW_MIX | VIEW_SUBPAGE | VIEW_PLACE;

/// How the open page is to be drawn (`page-controls.md`, decision 67):
/// concealed text shown, held, mixed, and which sub-page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The page.
    pub page: u16,
    /// Concealed text shown (the engine's REQ-L1-010).
    pub reveal: bool,
    /// Not changed by what arrives (REQ-NAV-006).
    pub hold: bool,
    /// Cell backgrounds transparent (REQ-L1-020).
    pub mix: bool,
    /// This sub-page, or none for the latest as it arrives (REQ-NAV-005).
    pub subpage: Option<u16>,
    /// The chosen sub-page's place in the channel's list of the page's
    /// sub-pages, from 1, when the trusted core holds that part of the
    /// list (TODO-8317): the decoder holds only the sub-pages fetched, so
    /// its own count of them is not the place. Only with `subpage`, and
    /// at most the engine's `MAX_SUBPAGES`.
    pub place: Option<u16>,
}

pub(super) fn push_view(payload: &mut Vec<u8>, view: &View) -> Result<(), ProtocolError> {
    crate::fields::check_page(view.page)?;
    let flags = if view.reveal { VIEW_REVEAL } else { 0 }
        | if view.hold { VIEW_HOLD } else { 0 }
        | if view.mix { VIEW_MIX } else { 0 }
        | if view.subpage.is_some() { VIEW_SUBPAGE } else { 0 }
        | if view.place.is_some() { VIEW_PLACE } else { 0 };
    payload.extend_from_slice(&view.page.to_be_bytes());
    payload.push(flags);
    if let Some(subpage) = view.subpage {
        if !names_one_subpage(subpage) {
            return Err(ProtocolError::BadValue("sub-code"));
        }
        payload.extend_from_slice(&subpage.to_be_bytes());
    }
    if let Some(place) = view.place {
        if view.subpage.is_none() || !is_place(place) {
            return Err(ProtocolError::BadValue("sub-page place"));
        }
        payload.extend_from_slice(&place.to_be_bytes());
    }
    Ok(())
}

pub(super) fn read_view(fields: &mut Fields<'_>) -> Result<View, ProtocolError> {
    let page = fields.channel_page()?;
    let flags = fields.u8()?;
    if flags & !VIEW_FLAGS != 0 {
        return Err(ProtocolError::BadValue("view flags"));
    }
    let subpage = if flags & VIEW_SUBPAGE == 0 {
        None
    } else {
        let subpage = fields.u16()?;
        if !names_one_subpage(subpage) {
            return Err(ProtocolError::BadValue("sub-code"));
        }
        Some(subpage)
    };
    let place = if flags & VIEW_PLACE == 0 {
        None
    } else {
        let place = fields.u16()?;
        if subpage.is_none() || !is_place(place) {
            return Err(ProtocolError::BadValue("sub-page place"));
        }
        Some(place)
    };
    Ok(View { page, reveal: flags & VIEW_REVEAL != 0, hold: flags & VIEW_HOLD != 0, mix: flags & VIEW_MIX != 0, subpage, place })
}

/// True for a place in a page's list of sub-pages: from 1 to the most
/// sub-pages a page may have (EN 300 706 clause 11.3.3, Table 24; the
/// engine's REQ-NUM-020).
fn is_place(place: u16) -> bool {
    place >= 1 && usize::from(place) <= neoteletext_core::limits::MAX_SUBPAGES
}

/// True for a sub-code that names one sub-page: any of the thirteen bits'
/// values but 3F7F, which means any sub-page and so names none (EN 300
/// 706 clause 9.6.1; the engine's REQ-NUM-002 and REQ-NUM-009).
pub(crate) fn names_one_subpage(subcode: u16) -> bool {
    neoteletext_core::limits::is_sub_code(subcode) && subcode != neoteletext_core::limits::SUBCODE_ANY
}
