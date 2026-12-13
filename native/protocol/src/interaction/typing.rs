//! The typing state on the wire (REQ-INT-131): whether keys go to the
//! open page's channel, and its cursor, checked by the
//! engine's own rules on each side.

use neoteletext_input::cursor;

use super::{CursorState, Typing};
use crate::rules::{KeyAsks, push_key_asks, read_key_asks};
use crate::{Fields, ProtocolError};

const FLAG_ON: u8 = 1;
const FLAG_SECURE: u8 = 2;
const FLAG_CURSOR: u8 = 4;
const FLAG_ROUND_TRIP: u8 = 8;
const FLAG_REFUSED: u8 = 16;
const FLAG_WHEEL: u8 = 32;
const FLAG_KEYS: u8 = 128;
/// Every bit of the flags byte that has a meaning; a byte with any other
/// is refused. Bit 64 told whether the open page's table asked for input,
/// which decided the wheel over the picture until DEC-8059 took that away.
const FLAGS_KNOWN: u8 = FLAG_ON | FLAG_SECURE | FLAG_CURSOR | FLAG_ROUND_TRIP | FLAG_REFUSED | FLAG_WHEEL | FLAG_KEYS;

pub(crate) fn push_typing(payload: &mut Vec<u8>, typing: &Typing) -> Result<(), ProtocolError> {
    let flag = |set: bool, bit: u8| if set { bit } else { 0 };
    payload.extend_from_slice(&typing.channel.to_be_bytes());
    payload.extend_from_slice(&typing.page.to_be_bytes());
    payload.push(
        flag(typing.on, FLAG_ON)
            | flag(typing.secure, FLAG_SECURE)
            | flag(typing.cursor.is_some(), FLAG_CURSOR)
            | flag(typing.round_trip_us.is_some(), FLAG_ROUND_TRIP)
            | flag(typing.refused, FLAG_REFUSED)
            | flag(typing.wheel, FLAG_WHEEL)
            | flag(typing.keys, FLAG_KEYS),
    );
    let place = typing.cursor.unwrap_or(CursorState { row: cursor::NO_CURSOR, column: 0, flags: 0 });
    check_cursor(typing.page, typing.cursor)?;
    payload.extend_from_slice(&[place.row, place.column, place.flags]);
    payload.extend_from_slice(&typing.round_trip_us.unwrap_or(0).to_be_bytes());
    check_asked(typing.keys, &typing.asked)?;
    crate::push_flag(payload, typing.asked.text);
    push_key_asks(payload, &typing.asked.keys)
}

/// What of the keyboard a table asks for is told only of a table that
/// asks for the keyboard (REQ-7037): without `keys` nothing is asked.
fn check_asked(keys: bool, asked: &KeyAsks) -> Result<(), ProtocolError> {
    if !keys && (asked.text || !asked.keys.is_empty()) {
        return Err(ProtocolError::BadValue("keys asked of no keyboard"));
    }
    Ok(())
}

/// The cursor's fields are checked again on each side, by the engine's
/// own rules (REQ-INT-134); no flag but block is told.
fn check_cursor(page: u16, state: Option<CursorState>) -> Result<(), ProtocolError> {
    let Some(state) = state else { return Ok(()) };
    if state.flags & !cursor::BLOCK != 0 {
        return Err(ProtocolError::BadValue("cursor"));
    }
    let [p0, p1] = page.to_be_bytes();
    cursor::from_body([p0, p1, 0, 0, state.row, state.column, 0, state.flags])
        .ok()
        .filter(|checked| checked.place.is_some())
        .map(|_| ())
        .ok_or(ProtocolError::BadValue("cursor"))
}

pub(crate) fn read_typing(fields: &mut Fields<'_>) -> Result<Typing, ProtocolError> {
    let channel = fields.u32()?;
    let page = fields.channel_page()?;
    let flags = fields.u8()?;
    if flags & !FLAGS_KNOWN != 0 {
        return Err(ProtocolError::BadValue("typing flags"));
    }
    let place = CursorState { row: fields.u8()?, column: fields.u8()?, flags: fields.u8()? };
    let cursor = (flags & FLAG_CURSOR != 0).then_some(place);
    check_cursor(page, cursor)?;
    let round_trip = fields.u32()?;
    let asked = KeyAsks { text: fields.flag("text asked")?, keys: read_key_asks(fields)? };
    check_asked(flags & FLAG_KEYS != 0, &asked)?;
    Ok(Typing {
        channel,
        page,
        on: flags & FLAG_ON != 0,
        secure: flags & FLAG_SECURE != 0,
        refused: flags & FLAG_REFUSED != 0,
        cursor,
        round_trip_us: (flags & FLAG_ROUND_TRIP != 0).then_some(round_trip),
        wheel: flags & FLAG_WHEEL != 0,
        keys: flags & FLAG_KEYS != 0,
        asked,
    })
}
