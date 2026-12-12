//! The developer console (`settings-home-console-proxy.md` section 3,
//! requirements 19.8 and 19.9): entries the trusted core keeps for each
//! tab's channel and sends, as cleaned text, while the console is open. It
//! never carries a viewer key, a form's values, a typed key or a secret.

use super::{Fields, ProtocolError, push_count, push_text};

pub use interface_core::console::{
    ConsoleEntry, ConsoleTab, ConsoleUpdate, KEPT, Level, MAX_ENTRY, MAX_RECORDING_NAME, MAX_STAT_TEXT, MAX_STATS, RecordingRequest, RecordingState,
    RecordingView, Stat,
};
/// The most entries a message carries: as many of the longest as fit in a
/// message with the most figures (asserted below).
pub const MAX_ENTRIES: usize = 128;
/// The bytes of an update outside its entries and figures: the channel,
/// the replace flag, the count of entries, the figures' flag and count.
const UPDATE_FIXED: usize = 4 + 1 + 2 + 1 + 2;
/// The bytes of an entry outside its text: its tab, its level, its time and
/// its text's length.
const ENTRY_FIXED: usize = 1 + 1 + 8 + 2;
/// The bytes of a text's length.
const TEXT_LENGTH: usize = 2;
const _: () = assert!(UPDATE_FIXED + MAX_ENTRIES * (ENTRY_FIXED + MAX_ENTRY) + MAX_STATS * 2 * (TEXT_LENGTH + MAX_STAT_TEXT) <= crate::MAX_PAYLOAD);
const _: () = assert!(MAX_ENTRY <= u16::MAX as usize);

fn tab_byte(tab: ConsoleTab) -> u8 {
    u8::try_from(tab.index()).unwrap_or(u8::MAX)
}

fn tab_from_byte(byte: u8) -> Result<ConsoleTab, ProtocolError> {
    ConsoleTab::ALL.into_iter().find(|&tab| tab_byte(tab) == byte).ok_or(ProtocolError::BadValue("console tab"))
}

pub(crate) fn level_byte(level: Level) -> u8 {
    match level {
        Level::Error => 0,
        Level::Warning => 1,
        Level::Info => 2,
    }
}

pub(crate) fn level_from_byte(byte: u8) -> Result<Level, ProtocolError> {
    Level::ALL.into_iter().find(|&level| level_byte(level) == byte).ok_or(ProtocolError::BadValue("log level"))
}

pub(crate) fn push_update(payload: &mut Vec<u8>, update: &ConsoleUpdate) -> Result<(), ProtocolError> {
    payload.extend_from_slice(&update.channel.to_be_bytes());
    payload.push(u8::from(update.replace));
    push_count(payload, update.entries.len(), MAX_ENTRIES, "too many console entries")?;
    for entry in &update.entries {
        payload.extend_from_slice(&[tab_byte(entry.tab), level_byte(entry.level)]);
        payload.extend_from_slice(&entry.at_ms.to_be_bytes());
        push_text(payload, &entry.text, MAX_ENTRY)?;
    }
    payload.push(u8::from(update.stats.is_some()));
    if let Some(stats) = &update.stats {
        push_count(payload, stats.len(), MAX_STATS, "too many figures")?;
        for stat in stats {
            push_text(payload, &stat.label, MAX_STAT_TEXT)?;
            push_text(payload, &stat.value, MAX_STAT_TEXT)?;
        }
    }
    Ok(())
}

pub(crate) fn read_update(fields: &mut Fields<'_>) -> Result<ConsoleUpdate, ProtocolError> {
    let channel = fields.u32()?;
    let replace = fields.flag("flag")?;
    let count = fields.count_u16(MAX_ENTRIES, "too many console entries")?;
    let entries = (0..count)
        .map(|_| {
            let tab = tab_from_byte(fields.u8()?)?;
            let level = level_from_byte(fields.u8()?)?;
            let at_ms = u64::from_be_bytes(fields.array()?);
            Ok(ConsoleEntry { tab, level, at_ms, text: fields.text(MAX_ENTRY)? })
        })
        .collect::<Result<Vec<_>, ProtocolError>>()?;
    let stats = if fields.flag("flag")? {
        let count = fields.count_u16(MAX_STATS, "too many figures")?;
        Some(
            (0..count)
                .map(|_| Ok(Stat { label: fields.text(MAX_STAT_TEXT)?, value: fields.text(MAX_STAT_TEXT)? }))
                .collect::<Result<Vec<_>, ProtocolError>>()?,
        )
    } else {
        None
    };
    Ok(ConsoleUpdate { channel, replace, entries, stats })
}

/// Writes what a recording is doing (REQ-6406).
pub(crate) fn push_recording(payload: &mut Vec<u8>, view: &RecordingView) -> Result<(), ProtocolError> {
    let state = RecordingState::ALL.iter().position(|&state| state == view.state).and_then(|index| u8::try_from(index).ok()).unwrap_or(0);
    payload.push(state);
    payload.extend_from_slice(&view.bytes.to_be_bytes());
    push_text(payload, &view.name, MAX_RECORDING_NAME)
}

/// Reads what a recording is doing.
pub(crate) fn read_recording(fields: &mut Fields<'_>) -> Result<RecordingView, ProtocolError> {
    let state = RecordingState::ALL.get(usize::from(fields.u8()?)).copied().ok_or(ProtocolError::BadValue("recording state"))?;
    let bytes = u64::from_be_bytes(fields.array()?);
    Ok(RecordingView { state, bytes, name: fields.text(MAX_RECORDING_NAME)? })
}

/// A recording request's byte.
pub(crate) fn request_byte(request: RecordingRequest) -> u8 {
    RecordingRequest::ALL.iter().position(|&each| each == request).and_then(|index| u8::try_from(index).ok()).unwrap_or(0)
}

/// Reads a recording request.
pub(crate) fn read_request(fields: &mut Fields<'_>) -> Result<RecordingRequest, ProtocolError> {
    RecordingRequest::ALL.get(usize::from(fields.u8()?)).copied().ok_or(ProtocolError::BadValue("recording request"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_round_trips_within_its_bounds() {
        let update = ConsoleUpdate {
            channel: 3,
            replace: true,
            stats: Some(vec![Stat { label: "Bytes received".into(), value: "1,024".into() }]),
            entries: ConsoleTab::ALL
                .iter()
                .zip(Level::ALL.iter().cycle())
                .map(|(&tab, &level)| ConsoleEntry { tab, level, at_ms: 1_234, text: tab.label().into() })
                .collect(),
        };
        let mut payload = Vec::new();
        push_update(&mut payload, &update).unwrap();
        assert_eq!(read_update(&mut Fields::new(&payload)).unwrap(), update);
        let many = ConsoleUpdate { entries: vec![update.entries[0].clone(); MAX_ENTRIES + 1], ..update.clone() };
        assert!(push_update(&mut Vec::new(), &many).is_err());
        let hidden = ConsoleUpdate { entries: vec![ConsoleEntry { text: "a\u{200b}b".into(), ..update.entries[0].clone() }], ..update };
        assert!(push_update(&mut Vec::new(), &hidden).is_err(), "only cleaned text");
    }
}
