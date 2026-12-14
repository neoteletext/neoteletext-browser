//! The trusted core's messages to the interface: written by the trusted
//! core, read by the interface, each match one arm for each kind in the
//! order of the kinds.

use std::io::{Read, Write};

use super::kinds::{
    KIND_BAR_VIEW, KIND_BOOKMARKS_VIEW, KIND_CHANNEL, KIND_CLOSE, KIND_CLOSE_WINDOW_VIEW, KIND_CONSOLE_UPDATE, KIND_FRAME, KIND_HISTORY_VIEW, KIND_KNOWN_VIEW,
    KIND_OPEN_WINDOW, KIND_PAGE, KIND_PAGE_CONTROLS, KIND_PICTURE_STATUS, KIND_RAISE, KIND_REGIS_FRAME, KIND_REGIS_OVER, KIND_REMOTE, KIND_SETTINGS, KIND_SHOW,
    KIND_SHOW_CONTENTS, KIND_SHOW_WALL, KIND_STAR_VIEW, KIND_STRIP, KIND_SUBPAGE_ROWS, KIND_SUBPAGES, KIND_SUGGESTIONS, KIND_TAB_LIST_VIEW, KIND_TAB_SOUNDING,
    KIND_TABS, KIND_TARGET, KIND_UPDATE_VIEW, KIND_UPDATED, KIND_WINDOW_VIEW,
};
use super::pages::{
    FRAME_FIXED_BYTES, push_channel, push_frame, push_page, push_subpage_count, push_subpage_rows, push_updated, read_channel, read_frame_head, read_page,
    read_subpage_count, read_subpage_rows, read_updated,
};
use super::strip::{push_strip, read_strip};
use super::tabs::{push_channels, push_tabs, read_channels, read_tabs};
use super::windows::{push_open_window, read_open_window, window_number};
use super::{ThumbnailImage, ToInterface};
#[cfg(feature = "interaction")]
use crate::interaction::script::{KIND_KEY_DEFAULT, KIND_SCRIPT_VIEW};
#[cfg(feature = "interaction")]
use crate::interaction::{KIND_INPUT_TRACE, KIND_TYPING};
#[cfg(feature = "phone-keyboard")]
use crate::keyboard::{KIND_PHONE, KIND_PHONE_KEY};
use crate::{Fields, ProtocolError, console, controls, library, push_key, read_frame, settings, tail, write_frame};

/// Writes a message to the interface.
///
/// # Errors
/// When writing fails, or the message breaks a bound or carries text that
/// was not cleaned.
pub fn write_to_interface(out: &mut dyn Write, message: &ToInterface) -> Result<(), ProtocolError> {
    let mut payload = Vec::new();
    push_fields(&mut payload, message)?;
    write_frame(out, kind_of(message), &payload)
}

/// The kind each message is sent as, in the order of the kinds.
fn kind_of(message: &ToInterface) -> u8 {
    match message {
        ToInterface::Tabs { .. } => KIND_TABS,
        ToInterface::Strip(_) => KIND_STRIP,
        ToInterface::Channel(_) => KIND_CHANNEL,
        ToInterface::Page { .. } => KIND_PAGE,
        ToInterface::SubPageCount { .. } => KIND_SUBPAGES,
        ToInterface::SubPageRows { .. } => KIND_SUBPAGE_ROWS,
        ToInterface::Updated { .. } => KIND_UPDATED,
        ToInterface::Frame { .. } => KIND_FRAME,
        ToInterface::Regis { .. } => KIND_REGIS_FRAME,
        ToInterface::RegisOver { .. } => KIND_REGIS_OVER,
        ToInterface::PictureTargets { .. } => super::kinds::KIND_PICTURE_TARGETS,
        ToInterface::Thumbnail { .. } => super::kinds::KIND_THUMBNAIL,
        ToInterface::Sounding(_) => KIND_TAB_SOUNDING,
        ToInterface::Show(_) => KIND_SHOW,
        ToInterface::ShowWall(_) => KIND_SHOW_WALL,
        ToInterface::ShowContents(_) => KIND_SHOW_CONTENTS,
        ToInterface::Raise => KIND_RAISE,
        #[cfg(feature = "links")]
        ToInterface::Link(message) => crate::links::message_kind(message),
        #[cfg(feature = "interaction")]
        ToInterface::Typing(_) => KIND_TYPING,
        #[cfg(feature = "interaction")]
        ToInterface::Script(_) => KIND_SCRIPT_VIEW,
        #[cfg(feature = "interaction")]
        ToInterface::KeyDefault(_) => KIND_KEY_DEFAULT,
        #[cfg(feature = "interaction")]
        ToInterface::InputTrace(_) => KIND_INPUT_TRACE,
        #[cfg(feature = "phone-keyboard")]
        ToInterface::Phone(_) => KIND_PHONE,
        #[cfg(feature = "phone-keyboard")]
        ToInterface::PhoneKey(_) => KIND_PHONE_KEY,
        ToInterface::Settings(_) => KIND_SETTINGS,
        ToInterface::PictureStatus(_) => KIND_PICTURE_STATUS,
        ToInterface::Update(_) => KIND_UPDATE_VIEW,
        ToInterface::LocalAccess(_) => super::kinds::KIND_LOCAL_ACCESS_VIEW,
        ToInterface::Console(_) => KIND_CONSOLE_UPDATE,
        ToInterface::Source(_) => super::kinds::KIND_SOURCE_UPDATE,
        ToInterface::Recording(_) => super::kinds::KIND_RECORDING_VIEW,
        ToInterface::History(_) => KIND_HISTORY_VIEW,
        ToInterface::Suggestions(_) => KIND_SUGGESTIONS,
        ToInterface::TabList(_) => KIND_TAB_LIST_VIEW,
        ToInterface::Bookmarks(_) => KIND_BOOKMARKS_VIEW,
        ToInterface::Star(_) => KIND_STAR_VIEW,
        ToInterface::Bar(_) => KIND_BAR_VIEW,
        ToInterface::Window(_) => KIND_WINDOW_VIEW,
        ToInterface::Known(_) => KIND_KNOWN_VIEW,
        ToInterface::PageControls(_) => KIND_PAGE_CONTROLS,
        ToInterface::Remote(_) => KIND_REMOTE,
        ToInterface::Target(_) => KIND_TARGET,
        ToInterface::OpenWindow { .. } => KIND_OPEN_WINDOW,
        ToInterface::CloseWindow(_) => KIND_CLOSE_WINDOW_VIEW,
        ToInterface::Close => KIND_CLOSE,
    }
}

/// Writes a message's fields, in the order of the kinds.
fn push_fields(payload: &mut Vec<u8>, message: &ToInterface) -> Result<(), ProtocolError> {
    match message {
        ToInterface::Tabs { tabs, active } => push_tabs(payload, tabs, *active)?,
        ToInterface::Strip(strip) => push_strip(payload, strip)?,
        ToInterface::Channel(channel) => push_channel(payload, channel)?,
        ToInterface::Page { channel, page, title } => push_page(payload, *channel, *page, title)?,
        ToInterface::SubPageCount { channel, page, count } => push_subpage_count(payload, *channel, *page, *count)?,
        ToInterface::SubPageRows { channel, page, request, rows } => push_subpage_rows(payload, *channel, *page, *request, rows)?,
        ToInterface::Updated { channel, page } => push_updated(payload, *channel, *page),
        ToInterface::Frame { key, version, image } => push_frame(payload, *key, *version, image),
        ToInterface::Regis { key, picture } => {
            push_key(payload, *key);
            crate::regis::push_picture(payload, picture)?;
        }
        ToInterface::RegisOver { key, over } => {
            push_key(payload, *key);
            crate::push_flag(payload, *over);
        }
        ToInterface::PictureTargets { key, targets } => {
            push_key(payload, *key);
            crate::regis::push_targets(payload, targets)?;
        }
        ToInterface::Thumbnail { channel, page, sub, image } => push_thumbnail(payload, *channel, *page, *sub, image)?,
        ToInterface::Sounding(channels) => push_channels(payload, channels)?,
        ToInterface::Show(key) => push_key(payload, *key),
        ToInterface::ShowWall(channel) | ToInterface::ShowContents(channel) => payload.extend_from_slice(&channel.to_be_bytes()),
        ToInterface::Raise => {}
        #[cfg(feature = "links")]
        ToInterface::Link(message) => crate::links::push_message(payload, message)?,
        #[cfg(feature = "interaction")]
        ToInterface::Typing(typing) => crate::interaction::push_typing(payload, typing)?,
        #[cfg(feature = "interaction")]
        ToInterface::Script(view) => crate::interaction::script::push_view(payload, view)?,
        #[cfg(feature = "interaction")]
        ToInterface::KeyDefault(default) => crate::interaction::script::push_key_default(payload, default)?,
        #[cfg(feature = "interaction")]
        ToInterface::InputTrace(line) => crate::interaction::push_trace(payload, line)?,
        #[cfg(feature = "phone-keyboard")]
        ToInterface::Phone(view) => crate::keyboard::push_view(payload, view)?,
        #[cfg(feature = "phone-keyboard")]
        ToInterface::PhoneKey(key) => crate::keyboard::push_phone_key(payload, key)?,
        ToInterface::Settings(view) => settings::push_view(payload, view)?,
        ToInterface::PictureStatus(status) => crate::picture::push_status(payload, status)?,
        ToInterface::Update(view) => settings::push_update(payload, view)?,
        ToInterface::LocalAccess(view) => settings::push_local_access(payload, view)?,
        ToInterface::Console(update) => console::push_update(payload, update)?,
        ToInterface::Source(update) => crate::source::push_update(payload, update)?,
        ToInterface::Recording(view) => console::push_recording(payload, view)?,
        ToInterface::History(view) => library::push_history_view(payload, view)?,
        ToInterface::Suggestions(suggestions) => library::push_suggestions(payload, suggestions)?,
        ToInterface::TabList(list) => library::push_tab_list(payload, list)?,
        ToInterface::Bookmarks(view) => library::push_bookmarks_view(payload, view)?,
        ToInterface::Star(view) => library::push_star_view(payload, view)?,
        ToInterface::Bar(view) => library::push_bar_view(payload, view)?,
        ToInterface::Window(window) => library::push_window(payload, window)?,
        ToInterface::Known(view) => crate::viewer_state::push_view(payload, view)?,
        ToInterface::PageControls(view) => controls::push_controls(payload, view)?,
        ToInterface::Remote(place) => settings::push_remote(payload, *place)?,
        ToInterface::Target(window) => payload.extend_from_slice(&window.to_be_bytes()),
        ToInterface::OpenWindow { window, geometry } => push_open_window(payload, *window, geometry.as_ref())?,
        ToInterface::CloseWindow(window) => payload.extend_from_slice(&window.to_be_bytes()),
        ToInterface::Close => {}
    }
    Ok(())
}

/// Reads one message from the trusted core, or `None` at a clean end.
///
/// # Errors
/// On input errors, a kind the trusted core may not send, and any payload
/// that is malformed or out of bounds.
pub fn read_from_core(input: &mut dyn Read) -> Result<Option<ToInterface>, ProtocolError> {
    let Some((kind, payload)) = read_frame(input)? else { return Ok(None) };
    let mut fields = Fields::new(&payload);
    let message = match kind {
        KIND_TABS => {
            let (tabs, active) = read_tabs(&mut fields)?;
            ToInterface::Tabs { tabs, active }
        }
        KIND_STRIP => ToInterface::Strip(read_strip(&mut fields)?),
        KIND_CHANNEL => ToInterface::Channel(read_channel(&mut fields)?),
        KIND_PAGE => {
            let (channel, page, title) = read_page(&mut fields)?;
            ToInterface::Page { channel, page, title }
        }
        KIND_SUBPAGES => {
            let (channel, page, count) = read_subpage_count(&mut fields)?;
            ToInterface::SubPageCount { channel, page, count }
        }
        KIND_SUBPAGE_ROWS => {
            let (channel, page, request, rows) = read_subpage_rows(&mut fields)?;
            ToInterface::SubPageRows { channel, page, request, rows }
        }
        KIND_UPDATED => {
            let (channel, page) = read_updated(&mut fields)?;
            ToInterface::Updated { channel, page }
        }
        KIND_FRAME => {
            if payload.len() < FRAME_FIXED_BYTES {
                return Err(ProtocolError::BadLength { kind, length: payload.len() });
            }
            let (key, version) = read_frame_head(&mut fields)?;
            let image = tail(payload, FRAME_FIXED_BYTES);
            return Ok(Some(ToInterface::Frame { key, version, image }));
        }
        KIND_REGIS_FRAME => {
            let key = fields.key()?;
            ToInterface::Regis { key, picture: crate::regis::read_picture(&mut fields)? }
        }
        KIND_REGIS_OVER => ToInterface::RegisOver { key: fields.key()?, over: fields.flag("a ReGIS pointer over a drawing")? },
        super::kinds::KIND_PICTURE_TARGETS => ToInterface::PictureTargets { key: fields.key()?, targets: crate::regis::read_targets(&mut fields)? },
        super::kinds::KIND_THUMBNAIL => {
            let (channel, page, sub) = (fields.u32()?, fields.channel_page()?, fields.u16()?);
            if !crate::decoder::names_one_subpage(sub) {
                return Err(ProtocolError::BadValue("thumbnail sub-page"));
            }
            let image = match fields.u8()? {
                THUMBNAIL_FRAME => ThumbnailImage::Frame(fields.take(fields.remaining())?.to_vec()),
                THUMBNAIL_REGIS => ThumbnailImage::Regis(crate::regis::read_whole_picture(&mut fields)?),
                _ => return Err(ProtocolError::BadValue("thumbnail image")),
            };
            ToInterface::Thumbnail { channel, page, sub, image }
        }
        KIND_TAB_SOUNDING => ToInterface::Sounding(read_channels(&mut fields)?),
        KIND_SHOW => ToInterface::Show(fields.key()?),
        KIND_SHOW_WALL => ToInterface::ShowWall(fields.u32()?),
        KIND_SHOW_CONTENTS => ToInterface::ShowContents(fields.u32()?),
        KIND_RAISE => ToInterface::Raise,
        #[cfg(feature = "links")]
        kind if crate::links::is_message(kind) => ToInterface::Link(crate::links::read_message(kind, &mut fields)?),
        #[cfg(feature = "interaction")]
        KIND_TYPING => ToInterface::Typing(crate::interaction::read_typing(&mut fields)?),
        #[cfg(feature = "interaction")]
        KIND_SCRIPT_VIEW => ToInterface::Script(crate::interaction::script::read_view(&mut fields)?),
        #[cfg(feature = "interaction")]
        KIND_KEY_DEFAULT => ToInterface::KeyDefault(crate::interaction::script::read_key_default(&mut fields)?),
        #[cfg(feature = "interaction")]
        KIND_INPUT_TRACE => ToInterface::InputTrace(crate::interaction::read_trace(&mut fields)?),
        #[cfg(feature = "phone-keyboard")]
        KIND_PHONE => ToInterface::Phone(crate::keyboard::read_view(&mut fields)?),
        #[cfg(feature = "phone-keyboard")]
        KIND_PHONE_KEY => ToInterface::PhoneKey(crate::keyboard::read_phone_key(&mut fields)?),
        KIND_SETTINGS => ToInterface::Settings(settings::read_view(&mut fields)?),
        KIND_PICTURE_STATUS => ToInterface::PictureStatus(crate::picture::read_status(&mut fields)?),
        KIND_UPDATE_VIEW => ToInterface::Update(settings::read_update(&mut fields)?),
        super::kinds::KIND_LOCAL_ACCESS_VIEW => ToInterface::LocalAccess(settings::read_local_access(&mut fields)?),
        KIND_CONSOLE_UPDATE => ToInterface::Console(console::read_update(&mut fields)?),
        super::kinds::KIND_SOURCE_UPDATE => ToInterface::Source(crate::source::read_update(&mut fields)?),
        super::kinds::KIND_RECORDING_VIEW => ToInterface::Recording(console::read_recording(&mut fields)?),
        KIND_HISTORY_VIEW => ToInterface::History(library::read_history_view(&mut fields)?),
        KIND_SUGGESTIONS => ToInterface::Suggestions(library::read_suggestions(&mut fields)?),
        KIND_TAB_LIST_VIEW => ToInterface::TabList(library::read_tab_list(&mut fields)?),
        KIND_BOOKMARKS_VIEW => ToInterface::Bookmarks(library::read_bookmarks_view(&mut fields)?),
        KIND_STAR_VIEW => ToInterface::Star(library::read_star_view(&mut fields)?),
        KIND_BAR_VIEW => ToInterface::Bar(library::read_bar_view(&mut fields)?),
        KIND_WINDOW_VIEW => ToInterface::Window(library::read_window(&mut fields)?),
        KIND_KNOWN_VIEW => ToInterface::Known(crate::viewer_state::read_view(&mut fields)?),
        KIND_PAGE_CONTROLS => ToInterface::PageControls(controls::read_controls(&mut fields)?),
        KIND_REMOTE => ToInterface::Remote(settings::read_remote(&mut fields)?),
        KIND_TARGET => ToInterface::Target(window_number(&mut fields)?),
        KIND_OPEN_WINDOW => {
            let (window, geometry) = read_open_window(&mut fields)?;
            ToInterface::OpenWindow { window, geometry }
        }
        KIND_CLOSE_WINDOW_VIEW => ToInterface::CloseWindow(window_number(&mut fields)?),
        KIND_CLOSE => ToInterface::Close,
        other => return Err(ProtocolError::UnknownKind(other)),
    };
    fields.end()?;
    Ok(Some(message))
}

const THUMBNAIL_FRAME: u8 = 0;
const THUMBNAIL_REGIS: u8 = 1;

/// A thumbnail: its tab, the sub-page drawn, and its image, a frame's
/// encoded image or a whole ReGIS picture (REQ-6883).
fn push_thumbnail(payload: &mut Vec<u8>, channel: u32, page: u16, sub: u16, image: &ThumbnailImage) -> Result<(), ProtocolError> {
    crate::fields::check_page(page)?;
    if !crate::decoder::names_one_subpage(sub) {
        return Err(ProtocolError::BadValue("thumbnail sub-page"));
    }
    payload.extend_from_slice(&channel.to_be_bytes());
    payload.extend_from_slice(&page.to_be_bytes());
    payload.extend_from_slice(&sub.to_be_bytes());
    match image {
        ThumbnailImage::Frame(bytes) => {
            payload.push(THUMBNAIL_FRAME);
            payload.extend_from_slice(bytes);
        }
        ThumbnailImage::Regis(picture) => {
            if !picture.complete() {
                return Err(ProtocolError::BadValue("a thumbnail's picture is whole"));
            }
            payload.push(THUMBNAIL_REGIS);
            crate::regis::push_whole_picture(payload, picture)?;
        }
    }
    Ok(())
}
