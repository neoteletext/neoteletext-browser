//! The interface's intents to the trusted core: written by the interface,
//! read by the trusted core, each match one arm for each kind in the order
//! of the kinds. Only strip input, a separate set of kinds, can navigate.

use std::io::{Read, Write};

use interface_core::browser::{DropPlace, OpenKind};
use interface_core::canvas::PageKey;

use super::ToCore;
#[cfg(any(feature = "links", feature = "interaction"))]
use super::kinds::KIND_FOCUSED;
use super::kinds::{
    KIND_ASK_SUBPAGE_ROWS, KIND_BACK, KIND_BAR, KIND_BOOKMARK, KIND_BOOKMARKS, KIND_CELL, KIND_CHANGE_SETTING, KIND_CLOSE_TAB, KIND_CLOSE_WINDOW, KIND_CONSOLE,
    KIND_DRAWN, KIND_DROPPED, KIND_FORWARD, KIND_FROM, KIND_FROM_SYSTEM, KIND_GO_TO, KIND_HISTORY, KIND_HOME, KIND_INSTALL_UPDATE, KIND_KNOWN, KIND_MOVE_TAB,
    KIND_MUTE_ALL, KIND_MUTE_TAB, KIND_NAVIGATE, KIND_NEW_PRIVATE_TAB, KIND_NEW_TAB, KIND_NEW_WINDOW, KIND_OPEN_FILE, KIND_OPENED, KIND_PAGE_CONTROL,
    KIND_PICTURE_CHOICE, KIND_RELOAD, KIND_SELECT_TAB, KIND_STAR, KIND_SUGGEST, KIND_SUGGESTION, KIND_TAB_LIST, KIND_TAB_TO_WINDOW, KIND_VISIBLE, KIND_WINDOW,
};
use super::pages::{CELL_BYTES, push_cell, read_cell};
use super::windows::{push_tab_to_window, push_window_number, window_intent};
#[cfg(feature = "interaction")]
use crate::interaction::script::KIND_STOP_SCRIPTS;
#[cfg(feature = "interaction")]
use crate::interaction::{KIND_EDITING, KIND_INPUT, KIND_WALL_WITHOUT_PAGE};
#[cfg(feature = "phone-keyboard")]
use crate::keyboard::{KIND_PHONE_FINISH, KIND_PHONE_PANEL, PHONE_PANEL_WITH_PIN};
#[cfg(feature = "links")]
use crate::links::{KIND_CANCEL, KIND_CONFIRM, KIND_LIT, KIND_POINT, KIND_TYPED};
use crate::{
    Fields, MAX_ADDRESS, MAX_FILES_AT_ONCE, MAX_TABS, ProtocolError, controls, library, push_count_u8, push_key, push_keys, push_text, read_frame, settings,
    write_frame,
};

/// Writes a message to the trusted core.
///
/// # Errors
/// When writing fails or the message breaks a bound.
pub fn write_to_core(out: &mut dyn Write, message: &ToCore) -> Result<(), ProtocolError> {
    let mut payload = Vec::new();
    push_fields(&mut payload, message)?;
    write_frame(out, kind_of(message), &payload)
}

/// The kind each intent is sent as, in the order of the kinds.
fn kind_of(message: &ToCore) -> u8 {
    match message {
        ToCore::Visible(_) => KIND_VISIBLE,
        ToCore::Cell { .. } => KIND_CELL,
        ToCore::SelectTab(_) => KIND_SELECT_TAB,
        ToCore::CloseTab(_) => KIND_CLOSE_TAB,
        ToCore::MoveTab { .. } => KIND_MOVE_TAB,
        ToCore::NewTab => KIND_NEW_TAB,
        ToCore::OpenFile { .. } => KIND_OPEN_FILE,
        ToCore::Picture(_) => KIND_PICTURE_CHOICE,
        ToCore::Dropped { .. } => KIND_DROPPED,
        ToCore::FromSystem(_) => KIND_FROM_SYSTEM,
        ToCore::Opened(_) => KIND_OPENED,
        ToCore::MuteTab(_) => KIND_MUTE_TAB,
        ToCore::MuteAll(_) => KIND_MUTE_ALL,
        ToCore::Navigate(_) => KIND_NAVIGATE,
        ToCore::Back => KIND_BACK,
        ToCore::Forward => KIND_FORWARD,
        ToCore::Bookmark => KIND_BOOKMARK,
        ToCore::Home => KIND_HOME,
        ToCore::Reload => KIND_RELOAD,
        ToCore::PageControl(_) => KIND_PAGE_CONTROL,
        ToCore::SubPageRows { .. } => KIND_ASK_SUBPAGE_ROWS,
        ToCore::From(_) => KIND_FROM,
        ToCore::NewWindow { .. } => KIND_NEW_WINDOW,
        ToCore::TabToWindow { .. } => KIND_TAB_TO_WINDOW,
        ToCore::CloseWindow => KIND_CLOSE_WINDOW,
        ToCore::Drawn => KIND_DRAWN,
        ToCore::FramePhase(_) => super::kinds::KIND_FRAME_PHASE,
        ToCore::ReducedMotion(_) => super::kinds::KIND_REDUCED_MOTION,
        ToCore::InstallUpdate => KIND_INSTALL_UPDATE,
        ToCore::ChangeSetting(_) => KIND_CHANGE_SETTING,
        ToCore::Console(_) => KIND_CONSOLE,
        ToCore::ViewSource(_) => super::kinds::KIND_VIEW_SOURCE,
        ToCore::Recording(_) => super::kinds::KIND_RECORDING,
        #[cfg(feature = "links")]
        ToCore::Point(_) => KIND_POINT,
        #[cfg(feature = "links")]
        ToCore::Lit(_) => KIND_LIT,
        ToCore::RegisPointer(_) => super::kinds::KIND_REGIS_POINTER,
        ToCore::PictureFocus { .. } => super::kinds::KIND_PICTURE_FOCUS,
        ToCore::PictureFollow { .. } => super::kinds::KIND_PICTURE_FOLLOW,
        ToCore::Thumbnails(_) => super::kinds::KIND_THUMBNAILS,
        #[cfg(feature = "links")]
        ToCore::Typed { .. } => KIND_TYPED,
        #[cfg(any(feature = "links", feature = "interaction"))]
        ToCore::Focused(_) => KIND_FOCUSED,
        #[cfg(feature = "interaction")]
        ToCore::Editing(_) => KIND_EDITING,
        #[cfg(feature = "interaction")]
        ToCore::WallWithoutPage => KIND_WALL_WITHOUT_PAGE,
        #[cfg(feature = "interaction")]
        ToCore::StopScripts => KIND_STOP_SCRIPTS,
        #[cfg(feature = "interaction")]
        ToCore::Input(_) => KIND_INPUT,
        #[cfg(feature = "phone-keyboard")]
        ToCore::PhonePanel(_) | ToCore::PhonePin => KIND_PHONE_PANEL,
        #[cfg(feature = "phone-keyboard")]
        ToCore::PhoneFinish => KIND_PHONE_FINISH,
        #[cfg(feature = "links")]
        ToCore::Confirm(_) => KIND_CONFIRM,
        #[cfg(feature = "links")]
        ToCore::Cancel(_) => KIND_CANCEL,
        ToCore::History(_) => KIND_HISTORY,
        ToCore::Bookmarks(_) => KIND_BOOKMARKS,
        ToCore::Star(_) => KIND_STAR,
        ToCore::Bar(_) => KIND_BAR,
        ToCore::Suggest(_) => KIND_SUGGEST,
        ToCore::Suggestion { .. } => KIND_SUGGESTION,
        ToCore::TabList(_) => KIND_TAB_LIST,
        ToCore::GoTo { .. } => KIND_GO_TO,
        ToCore::NewPrivateTab => KIND_NEW_PRIVATE_TAB,
        ToCore::Window(_) => KIND_WINDOW,
        ToCore::Known(_) => KIND_KNOWN,
    }
}

/// Writes an intent's fields, in the order of the kinds; an intent that
/// carries nothing writes nothing.
fn push_fields(payload: &mut Vec<u8>, message: &ToCore) -> Result<(), ProtocolError> {
    match message {
        ToCore::Visible(keys) => push_keys(payload, keys)?,
        ToCore::Cell { key, version, column, row } => push_cell(payload, *key, *version, *column, *row),
        ToCore::SelectTab(index) | ToCore::CloseTab(index) => payload.push(*index),
        ToCore::MoveTab { from, to } => push_move_tab(payload, *from, *to)?,
        ToCore::Opened(key) => push_opened(payload, *key),
        ToCore::MuteTab(index) => payload.push(*index),
        ToCore::MuteAll(muted) => payload.push(u8::from(*muted)),
        ToCore::Navigate(address) => push_text(payload, address, MAX_ADDRESS)?,
        ToCore::OpenFile { kind, parent } => {
            payload.push(open_kind_code(*kind));
            push_text(payload, parent, MAX_PARENT)?;
        }
        ToCore::Picture(choice) => crate::picture::push_choice(payload, *choice)?,
        ToCore::Dropped { files, place, left_out } => {
            payload.extend_from_slice(&drop_place_code(*place));
            payload.extend_from_slice(&left_out.to_be_bytes());
            push_files(payload, files)?;
        }
        ToCore::FromSystem(files) => push_files(payload, files)?,
        ToCore::NewTab | ToCore::Back | ToCore::Forward | ToCore::Bookmark | ToCore::Home | ToCore::Reload => {}
        ToCore::PageControl(control) => controls::push_control(payload, *control),
        ToCore::SubPageRows { channel, page, range, request } => {
            crate::fields::check_page(*page)?;
            payload.extend_from_slice(&channel.to_be_bytes());
            payload.extend_from_slice(&page.to_be_bytes());
            payload.extend_from_slice(&request.to_be_bytes());
            crate::subpages::push_range(payload, *range, interface_core::controls::SUBPAGE_ROWS)?;
        }
        ToCore::From(window) => push_window_number(payload, *window)?,
        ToCore::NewWindow { private } => payload.push(u8::from(*private)),
        ToCore::TabToWindow { tab, window, index } => push_tab_to_window(payload, *tab, *window, *index)?,
        ToCore::CloseWindow | ToCore::Drawn | ToCore::InstallUpdate => {}
        ToCore::FramePhase(phase) => crate::rules::push_frame_phase(payload, *phase)?,
        ToCore::ChangeSetting(change) => settings::push_change(payload, change)?,
        ToCore::Console(open) | ToCore::ReducedMotion(open) | ToCore::ViewSource(open) => payload.push(u8::from(*open)),
        ToCore::Recording(request) => payload.push(crate::console::request_byte(*request)),
        #[cfg(feature = "links")]
        ToCore::Point(spot) => crate::links::push_spot(payload, spot.as_ref()),
        #[cfg(feature = "links")]
        ToCore::Lit(lit) => crate::links::push_lit(payload, lit.as_ref()),
        ToCore::RegisPointer(pointer) => crate::regis::push_pointer(payload, pointer),
        ToCore::PictureFocus { key, target } | ToCore::PictureFollow { key, target } => {
            push_key(payload, *key);
            payload.extend_from_slice(&target.to_be_bytes());
        }
        ToCore::Thumbnails(channels) => super::push_channels(payload, channels)?,
        #[cfg(feature = "links")]
        ToCore::Typed { number, opened } => push_typed(payload, *number, *opened)?,
        #[cfg(any(feature = "links", feature = "interaction"))]
        ToCore::Focused(focused) => payload.push(u8::from(*focused)),
        #[cfg(feature = "interaction")]
        ToCore::Editing(editing) => payload.push(u8::from(*editing)),
        #[cfg(feature = "interaction")]
        ToCore::WallWithoutPage | ToCore::StopScripts => {}
        #[cfg(feature = "interaction")]
        ToCore::Input(intent) => crate::interaction::push_input(payload, intent)?,
        #[cfg(feature = "phone-keyboard")]
        ToCore::PhonePanel(open) => payload.push(u8::from(*open)),
        #[cfg(feature = "phone-keyboard")]
        ToCore::PhonePin => payload.push(PHONE_PANEL_WITH_PIN),
        #[cfg(feature = "phone-keyboard")]
        ToCore::PhoneFinish => {}
        #[cfg(feature = "links")]
        ToCore::Confirm(id) | ToCore::Cancel(id) => payload.extend_from_slice(&id.to_be_bytes()),
        ToCore::History(request) => library::push_history_request(payload, request)?,
        ToCore::Bookmarks(request) => library::push_bookmark_request(payload, request)?,
        ToCore::Star(request) => library::push_star_request(payload, request)?,
        ToCore::Bar(request) => library::push_bar_request(payload, request),
        ToCore::Suggest(text) => push_text(payload, text, MAX_ADDRESS)?,
        ToCore::Suggestion { number, new_tab } => push_suggestion(payload, *number, *new_tab),
        ToCore::TabList(forward) => payload.push(u8::from(*forward)),
        ToCore::GoTo { forward, steps } => push_go_to(payload, *forward, *steps)?,
        ToCore::NewPrivateTab => {}
        ToCore::Window(window) => library::push_window(payload, window)?,
        ToCore::Known(request) => crate::viewer_state::push_request(payload, request)?,
    }
    Ok(())
}

/// A tab's move from one place to another, both inside the strip.
fn push_move_tab(payload: &mut Vec<u8>, from: u8, to: u8) -> Result<(), ProtocolError> {
    if usize::from(from) >= MAX_TABS || usize::from(to) >= MAX_TABS {
        return Err(ProtocolError::BadValue("tab place"));
    }
    payload.extend_from_slice(&[from, to]);
    Ok(())
}

/// The page opened, if one is.
fn push_opened(payload: &mut Vec<u8>, key: Option<PageKey>) {
    if let Some(key) = key {
        push_key(payload, key);
    }
}

/// A page number typed, a display page, with the page it was typed on.
#[cfg(feature = "links")]
fn push_typed(payload: &mut Vec<u8>, number: u16, opened: Option<(PageKey, u32)>) -> Result<(), ProtocolError> {
    interface_core::channel::page_index(number).ok_or(ProtocolError::BadValue("page number"))?;
    payload.extend_from_slice(&number.to_be_bytes());
    if let Some((key, version)) = opened {
        push_key(payload, key);
        payload.extend_from_slice(&version.to_be_bytes());
    }
    Ok(())
}

/// A suggestion chosen, by its number, and whether in a new tab.
fn push_suggestion(payload: &mut Vec<u8>, number: u32, new_tab: bool) {
    payload.extend_from_slice(&number.to_be_bytes());
    payload.push(u8::from(new_tab));
}

/// The longest window identifier the chooser is told: a Windows window's
/// `win32:` and its handle in hexadecimal; empty on Linux and macOS.
const MAX_PARENT: usize = 256;

fn open_kind_code(kind: OpenKind) -> u8 {
    match kind {
        OpenKind::File => 1,
        OpenKind::Folder => 2,
        OpenKind::Bookmarks => 3,
        OpenKind::Picture => 4,
        OpenKind::SavePictureTti => 5,
        OpenKind::SavePictureT42 => 6,
        OpenKind::SavePictureRegis => 7,
        OpenKind::SavePictureNaplps => 8,
        OpenKind::RegisFont => 9,
        OpenKind::NaplpsFont => 10,
    }
}

fn read_open_kind(fields: &mut Fields<'_>) -> Result<OpenKind, ProtocolError> {
    match fields.u8()? {
        1 => Ok(OpenKind::File),
        2 => Ok(OpenKind::Folder),
        3 => Ok(OpenKind::Bookmarks),
        4 => Ok(OpenKind::Picture),
        5 => Ok(OpenKind::SavePictureTti),
        6 => Ok(OpenKind::SavePictureT42),
        7 => Ok(OpenKind::SavePictureRegis),
        8 => Ok(OpenKind::SavePictureNaplps),
        9 => Ok(OpenKind::RegisFont),
        10 => Ok(OpenKind::NaplpsFont),
        _ => Err(ProtocolError::BadValue("kind of file")),
    }
}

fn drop_place_code(place: DropPlace) -> [u8; 2] {
    match place {
        DropPlace::NewTabs => [0, 0],
        DropPlace::Before(tab) => [1, tab],
        DropPlace::Replace(tab) => [2, tab],
        DropPlace::After(tab) => [3, tab],
    }
}

fn read_drop_place(fields: &mut Fields<'_>) -> Result<DropPlace, ProtocolError> {
    let (kind, tab) = (fields.u8()?, fields.u8()?);
    if usize::from(tab) >= MAX_TABS {
        return Err(ProtocolError::BadValue("tab place"));
    }
    match (kind, tab) {
        (0, 0) => Ok(DropPlace::NewTabs),
        (1, tab) => Ok(DropPlace::Before(tab)),
        (2, tab) => Ok(DropPlace::Replace(tab)),
        (3, tab) => Ok(DropPlace::After(tab)),
        _ => Err(ProtocolError::BadValue("where files were dropped")),
    }
}

fn push_files(payload: &mut Vec<u8>, files: &[String]) -> Result<(), ProtocolError> {
    push_count_u8(payload, files.len(), MAX_FILES_AT_ONCE, "too many files")?;
    files.iter().try_for_each(|file| push_text(payload, file, MAX_ADDRESS))
}

fn read_files(fields: &mut Fields<'_>) -> Result<Vec<String>, ProtocolError> {
    let count = fields.count_u8(MAX_FILES_AT_ONCE, "too many files")?;
    (0..count).map(|_| fields.text(MAX_ADDRESS)).collect()
}

/// Steps back or forward through a tab's history, at least one and at
/// most the list's length.
fn push_go_to(payload: &mut Vec<u8>, forward: bool, steps: u8) -> Result<(), ProtocolError> {
    if steps == 0 || usize::from(steps) > library::MAX_STEPS {
        return Err(ProtocolError::BadValue("steps"));
    }
    payload.extend_from_slice(&[u8::from(forward), steps]);
    Ok(())
}

/// Reads a request for rows of a page's sub-pages: its channel, page and
/// number, then the rows asked for.
fn read_ask_subpage_rows(fields: &mut Fields<'_>) -> Result<ToCore, ProtocolError> {
    let channel = fields.u32()?;
    let page = fields.channel_page()?;
    let request = fields.u16()?;
    Ok(ToCore::SubPageRows { channel, page, range: crate::subpages::read_range(fields, interface_core::controls::SUBPAGE_ROWS)?, request })
}

/// Reads one intent from the interface, or `None` at a clean end.
///
/// # Errors
/// On input errors, a kind the interface may not send, and any payload
/// that is malformed or out of bounds.
pub fn read_from_interface(input: &mut dyn Read) -> Result<Option<ToCore>, ProtocolError> {
    let Some((kind, payload)) = read_frame(input)? else { return Ok(None) };
    let mut fields = Fields::new(&payload);
    let message = match kind {
        KIND_VISIBLE => ToCore::Visible(fields.keys()?),
        KIND_CELL => {
            if payload.len() != CELL_BYTES {
                return Err(ProtocolError::BadLength { kind, length: payload.len() });
            }
            let (key, version, column, row) = read_cell(&mut fields)?;
            ToCore::Cell { key, version, column, row }
        }
        KIND_SELECT_TAB => ToCore::SelectTab(fields.u8()?),
        KIND_CLOSE_TAB => ToCore::CloseTab(fields.u8()?),
        KIND_MOVE_TAB => read_move_tab(&mut fields)?,
        KIND_NEW_TAB => ToCore::NewTab,
        KIND_OPEN_FILE => {
            let kind = read_open_kind(&mut fields)?;
            ToCore::OpenFile { kind, parent: fields.text(MAX_PARENT)? }
        }
        KIND_PICTURE_CHOICE => ToCore::Picture(crate::picture::read_choice(&mut fields)?),
        KIND_DROPPED => {
            let place = read_drop_place(&mut fields)?;
            let left_out = fields.u16()?;
            ToCore::Dropped { place, left_out, files: read_files(&mut fields)? }
        }
        KIND_FROM_SYSTEM => ToCore::FromSystem(read_files(&mut fields)?),
        KIND_OPENED => ToCore::Opened(if payload.is_empty() { None } else { Some(fields.key()?) }),
        KIND_MUTE_TAB => ToCore::MuteTab(fields.u8()?),
        KIND_MUTE_ALL => ToCore::MuteAll(fields.flag("mute")?),
        KIND_NAVIGATE => ToCore::Navigate(fields.text(MAX_ADDRESS)?),
        KIND_BACK => ToCore::Back,
        KIND_FORWARD => ToCore::Forward,
        KIND_BOOKMARK => ToCore::Bookmark,
        KIND_HOME => ToCore::Home,
        KIND_RELOAD => ToCore::Reload,
        KIND_PAGE_CONTROL => ToCore::PageControl(controls::read_control(&mut fields)?),
        KIND_ASK_SUBPAGE_ROWS => read_ask_subpage_rows(&mut fields)?,
        KIND_FROM | KIND_NEW_WINDOW | KIND_TAB_TO_WINDOW | KIND_CLOSE_WINDOW => window_intent(kind, &mut fields)?,
        KIND_DRAWN | KIND_INSTALL_UPDATE => update_intent(kind),
        super::kinds::KIND_FRAME_PHASE => ToCore::FramePhase(crate::rules::read_frame_phase(&mut fields)?),
        KIND_CHANGE_SETTING => ToCore::ChangeSetting(settings::read_change(&mut fields)?),
        KIND_CONSOLE => ToCore::Console(fields.flag("flag")?),
        super::kinds::KIND_VIEW_SOURCE => ToCore::ViewSource(fields.flag("view source")?),
        super::kinds::KIND_REDUCED_MOTION => ToCore::ReducedMotion(fields.flag("reduced motion")?),
        super::kinds::KIND_RECORDING => ToCore::Recording(crate::console::read_request(&mut fields)?),
        #[cfg(feature = "links")]
        KIND_POINT => ToCore::Point(if payload.is_empty() { None } else { Some(crate::links::read_spot(&mut fields)?) }),
        super::kinds::KIND_REGIS_POINTER => ToCore::RegisPointer(crate::regis::read_pointer(&mut fields)?),
        super::kinds::KIND_PICTURE_FOCUS | super::kinds::KIND_PICTURE_FOLLOW => read_picture_keyboard(kind, &mut fields)?,
        super::kinds::KIND_THUMBNAILS => ToCore::Thumbnails(super::read_channels(&mut fields)?),
        #[cfg(feature = "links")]
        KIND_LIT => ToCore::Lit(if payload.is_empty() { None } else { Some(crate::links::read_lit(&mut fields)?) }),
        #[cfg(feature = "links")]
        KIND_TYPED => {
            let number = fields.keyable_page()?;
            let opened = if fields.is_empty() { None } else { Some((fields.key()?, fields.u32()?)) };
            ToCore::Typed { number, opened }
        }
        #[cfg(feature = "interaction")]
        KIND_INPUT => ToCore::Input(crate::interaction::read_input(&mut fields)?),
        #[cfg(feature = "phone-keyboard")]
        KIND_PHONE_PANEL => match fields.u8()? {
            PHONE_PANEL_WITH_PIN => ToCore::PhonePin,
            0 => ToCore::PhonePanel(false),
            1 => ToCore::PhonePanel(true),
            _ => return Err(ProtocolError::BadValue("phone panel")),
        },
        #[cfg(feature = "phone-keyboard")]
        KIND_PHONE_FINISH => ToCore::PhoneFinish,
        #[cfg(any(feature = "links", feature = "interaction"))]
        KIND_FOCUSED => ToCore::Focused(fields.flag("focus")?),
        #[cfg(feature = "interaction")]
        KIND_EDITING => ToCore::Editing(fields.flag("editing")?),
        #[cfg(feature = "interaction")]
        KIND_WALL_WITHOUT_PAGE => ToCore::WallWithoutPage,
        #[cfg(feature = "interaction")]
        KIND_STOP_SCRIPTS => ToCore::StopScripts,
        #[cfg(feature = "links")]
        KIND_CONFIRM => ToCore::Confirm(fields.u32()?),
        #[cfg(feature = "links")]
        KIND_CANCEL => ToCore::Cancel(fields.u32()?),
        KIND_HISTORY => ToCore::History(library::read_history_request(&mut fields)?),
        KIND_BOOKMARKS => ToCore::Bookmarks(library::read_bookmark_request(&mut fields)?),
        KIND_STAR => ToCore::Star(library::read_star_request(&mut fields)?),
        KIND_BAR => ToCore::Bar(library::read_bar_request(&mut fields)?),
        KIND_SUGGEST => ToCore::Suggest(fields.text(MAX_ADDRESS)?),
        KIND_SUGGESTION => ToCore::Suggestion { number: fields.u32()?, new_tab: fields.flag("flag")? },
        KIND_TAB_LIST => ToCore::TabList(fields.flag("flag")?),
        KIND_GO_TO => {
            let forward = fields.flag("flag")?;
            ToCore::GoTo { forward, steps: library::read_steps(&mut fields)? }
        }
        KIND_NEW_PRIVATE_TAB => ToCore::NewPrivateTab,
        KIND_WINDOW => ToCore::Window(library::read_window(&mut fields)?),
        KIND_KNOWN => ToCore::Known(crate::viewer_state::read_request(&mut fields)?),
        other => return Err(ProtocolError::UnknownKind(other)),
    };
    fields.end()?;
    Ok(Some(message))
}

/// A tab moved along the strip, both places within the tabs a window
/// holds.
fn read_move_tab(fields: &mut Fields<'_>) -> Result<ToCore, ProtocolError> {
    let (from, to) = (fields.u8()?, fields.u8()?);
    if usize::from(from) >= MAX_TABS || usize::from(to) >= MAX_TABS {
        return Err(ProtocolError::BadValue("tab place"));
    }
    Ok(ToCore::MoveTab { from, to })
}

/// The keyboard on a picture's targets (renderer parity PAR-30): the
/// target the focus is on, or Enter on a focused link.
fn read_picture_keyboard(kind: u8, fields: &mut Fields<'_>) -> Result<ToCore, ProtocolError> {
    let (key, target) = (fields.key()?, fields.u16()?);
    Ok(if kind == super::kinds::KIND_PICTURE_FOLLOW { ToCore::PictureFollow { key, target } } else { ToCore::PictureFocus { key, target } })
}

/// One of the intents of updates (`installation-and-updates.md` section
/// 3.2), which carry nothing.
fn update_intent(kind: u8) -> ToCore {
    if kind == KIND_DRAWN { ToCore::Drawn } else { ToCore::InstallUpdate }
}
