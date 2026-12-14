//! The developer console's Source tab (`settings-home-console-proxy.md`
//! section 3.3, DEC-8160, REQ-8161 to REQ-8167; its security analysis is
//! `view-source-security.md`): the lines of the open page's source, which
//! the active channel's decoder makes and the trusted core cleans and
//! relays without keeping them, and the channel file's lines, which the
//! fetcher reads. Every line from a helper is untrusted: each is bounded
//! here and cleaned by the trusted core.

use std::fmt::Write as _;

use neoteletext_core::consts::{CODE_MASK_7BIT, DATA_BYTES, PACKET_BYTES};
use neoteletext_core::packet::{Decoded, Packet, decode, decode_address};

use crate::text::{push_raw_text, raw_text};
use crate::{Fields, MAX_PAYLOAD, ProtocolError, push_count, push_text};

pub use interface_core::console::{MAX_SOURCE_BYTES, MAX_SOURCE_LINE, MAX_SOURCE_LINES, MAX_SOURCE_LINES_PER_MESSAGE, SourceKind, SourceLine, SourceUpdate};

/// The most lines of a channel file (REQ-8166): its address, name, initial
/// page, region, refresh interval, push address, channel script and count
/// of page scripts, then each alias and each linked service, of which the
/// engine's descriptor reader keeps at most 16 each (`MAX_ALIASES`,
/// `MAX_LINKED_SERVICES`; the fetcher asserts the sum fits), with room for
/// members the reader may add.
pub const MAX_CHANNEL_FILE_LINES: usize = 64;

/// Part of a page's source, as a decoder sends it (REQ-8167 item 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourcePart {
    /// The request it answers.
    pub generation: u32,
    /// The source's last part.
    pub last: bool,
    /// Its lines, untrusted, at most [`MAX_SOURCE_LINES_PER_MESSAGE`].
    pub lines: Vec<SourceLine>,
}

/// The bytes of a message's lines outside their text: the generation or
/// the channel and page, the flag and the count.
const PART_FIXED: usize = 4 + 2 + 1 + 2;
/// The bytes of a line outside its text: its kind and its length.
const LINE_FIXED: usize = 1 + 2;
const _: () = assert!(PART_FIXED + MAX_SOURCE_LINES_PER_MESSAGE * (LINE_FIXED + MAX_SOURCE_LINE) <= MAX_PAYLOAD);
const _: () = assert!(MAX_SOURCE_LINE <= u16::MAX as usize);
// Two scripts of the most a script may be fit in a source (the bound's
// reason, in `interface_core::console`).
const _: () = assert!(MAX_SOURCE_BYTES >= 2 * crate::script::MAX_SCRIPT_BYTES);

fn kind_byte(kind: SourceKind) -> u8 {
    SourceKind::ALL.iter().position(|&each| each == kind).and_then(|index| u8::try_from(index).ok()).unwrap_or(u8::MAX)
}

fn read_kind(fields: &mut Fields<'_>) -> Result<SourceKind, ProtocolError> {
    SourceKind::ALL.get(usize::from(fields.u8()?)).copied().ok_or(ProtocolError::BadValue("source line kind"))
}

/// Writes a decoder's part: its lines cut to length, for the trusted core
/// to clean.
pub(crate) fn push_part(payload: &mut Vec<u8>, part: &SourcePart) -> Result<(), ProtocolError> {
    payload.extend_from_slice(&part.generation.to_be_bytes());
    payload.push(u8::from(part.last));
    push_count(payload, part.lines.len(), MAX_SOURCE_LINES_PER_MESSAGE, "too many source lines")?;
    for line in &part.lines {
        payload.push(kind_byte(line.kind));
        push_raw_text(payload, &line.text, MAX_SOURCE_LINE);
    }
    Ok(())
}

/// Reads a decoder's part.
pub(crate) fn read_part(fields: &mut Fields<'_>) -> Result<SourcePart, ProtocolError> {
    let generation = fields.u32()?;
    let last = fields.flag("last")?;
    let count = fields.count_u16(MAX_SOURCE_LINES_PER_MESSAGE, "too many source lines")?;
    let lines = (0..count)
        .map(|_| Ok(SourceLine { kind: read_kind(fields)?, text: raw_text(fields, MAX_SOURCE_LINE, "source line too long")? }))
        .collect::<Result<Vec<_>, ProtocolError>>()?;
    Ok(SourcePart { generation, last, lines })
}

/// Writes the trusted core's update for the interface: only cleaned text.
pub(crate) fn push_update(payload: &mut Vec<u8>, update: &SourceUpdate) -> Result<(), ProtocolError> {
    crate::fields::check_page(update.page)?;
    payload.extend_from_slice(&update.channel.to_be_bytes());
    payload.extend_from_slice(&update.page.to_be_bytes());
    payload.push(u8::from(update.replace));
    push_count(payload, update.lines.len(), MAX_SOURCE_LINES_PER_MESSAGE, "too many source lines")?;
    for line in &update.lines {
        payload.push(kind_byte(line.kind));
        push_text(payload, &line.text, MAX_SOURCE_LINE)?;
    }
    Ok(())
}

/// Reads the trusted core's update.
pub(crate) fn read_update(fields: &mut Fields<'_>) -> Result<SourceUpdate, ProtocolError> {
    let channel = fields.u32()?;
    let page = fields.channel_page()?;
    let replace = fields.flag("replace")?;
    let count = fields.count_u16(MAX_SOURCE_LINES_PER_MESSAGE, "too many source lines")?;
    let lines =
        (0..count).map(|_| Ok(SourceLine { kind: read_kind(fields)?, text: fields.text(MAX_SOURCE_LINE)? })).collect::<Result<Vec<_>, ProtocolError>>()?;
    Ok(SourceUpdate { channel, page, replace, lines })
}

/// Writes the trusted core's request for a page's source.
pub(crate) fn push_request(payload: &mut Vec<u8>, generation: u32, page: u16) -> Result<(), ProtocolError> {
    crate::fields::check_page(page)?;
    payload.extend_from_slice(&generation.to_be_bytes());
    payload.extend_from_slice(&page.to_be_bytes());
    Ok(())
}

/// Writes a fetcher's channel file lines, cut to length, for the trusted
/// core to clean.
pub(crate) fn push_channel_file(payload: &mut Vec<u8>, lines: &[String]) -> Result<(), ProtocolError> {
    push_count(payload, lines.len(), MAX_CHANNEL_FILE_LINES, "too many channel file lines")?;
    for line in lines {
        push_raw_text(payload, line, MAX_SOURCE_LINE);
    }
    Ok(())
}

/// Reads a fetcher's channel file lines.
pub(crate) fn read_channel_file(fields: &mut Fields<'_>) -> Result<Vec<String>, ProtocolError> {
    let count = fields.count_u16(MAX_CHANNEL_FILE_LINES, "too many channel file lines")?;
    (0..count).map(|_| raw_text(fields, MAX_SOURCE_LINE, "channel file line too long")).collect()
}

/// Where a packet's data bytes start: after its two address bytes.
const DATA_START: usize = PACKET_BYTES - DATA_BYTES;
/// What stands for a byte the text cannot show.
const UNPRINTABLE: char = '.';

/// A packet as the console says it, in its Packets tab and in the Source
/// tab's packets (REQ-8161 item 4): its magazine and row, a header's page,
/// its data bytes as text with every byte the text cannot show as a full
/// stop, then its data bytes in hexadecimal. The address is read with the
/// engine's decoder; nothing else of the packet is.
#[must_use]
pub fn packet_text(bytes: [u8; PACKET_BYTES]) -> String {
    let mut text = String::new();
    let packet = Packet { bytes };
    match decode_address(&packet) {
        Ok(address) => {
            let _ = write!(text, "M{} R{:02}", address.magazine.number(), address.number);
            if let Ok(Decoded::Header(header)) = decode(&packet) {
                match header.page {
                    Some(page) => {
                        let _ = write!(text, " page {}{:X}{:X}", header.magazine.number(), page.tens(), page.units());
                    }
                    None => text.push_str(" page ?"),
                }
            }
        }
        Err(_) => text.push_str("bad address"),
    }
    let data = bytes.get(DATA_START..).unwrap_or_default();
    text.push_str("  ");
    text.extend(data.iter().map(|&byte| {
        let character = char::from(byte & CODE_MASK_7BIT);
        if character.is_ascii_graphic() || character == ' ' { character } else { UNPRINTABLE }
    }));
    text.push(' ');
    for byte in data {
        let _ = write!(text, " {byte:02X}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(count: usize) -> Vec<SourceLine> {
        SourceKind::ALL.iter().cycle().take(count).map(|&kind| SourceLine { kind, text: format!("{kind:?}") }).collect()
    }

    /// REQ-8167 item 3: each message round-trips within its bounds, and a
    /// line or a part too many is refused on both sides.
    #[test]
    fn a_part_and_an_update_round_trip_within_their_bounds() {
        let part = SourcePart { generation: 7, last: true, lines: lines(MAX_SOURCE_LINES_PER_MESSAGE) };
        let mut payload = Vec::new();
        push_part(&mut payload, &part).unwrap();
        assert!(payload.len() <= MAX_PAYLOAD);
        assert_eq!(read_part(&mut Fields::new(&payload)).unwrap(), part);
        let many = SourcePart { lines: lines(MAX_SOURCE_LINES_PER_MESSAGE + 1), ..part.clone() };
        assert!(push_part(&mut Vec::new(), &many).is_err());

        let update = SourceUpdate { channel: 3, page: 0x100, replace: true, lines: lines(3) };
        let mut payload = Vec::new();
        push_update(&mut payload, &update).unwrap();
        assert_eq!(read_update(&mut Fields::new(&payload)).unwrap(), update);
        let hidden = SourceUpdate { lines: vec![SourceLine { kind: SourceKind::Text, text: "a\u{202e}b".into() }], ..update };
        assert!(push_update(&mut Vec::new(), &hidden).is_err(), "only cleaned text reaches the interface");
    }

    /// A decoder's line is untrusted: a kind no line has is refused, and a
    /// line longer than the bound is refused on reading.
    #[test]
    fn a_part_with_an_unknown_kind_or_a_long_line_is_refused() {
        let mut payload = Vec::new();
        push_part(&mut payload, &SourcePart { generation: 1, last: false, lines: lines(1) }).unwrap();
        // After the generation, the flag and the count.
        let kind_at = 4 + 1 + 2;
        payload[kind_at] = u8::try_from(SourceKind::ALL.len()).unwrap();
        assert!(read_part(&mut Fields::new(&payload)).is_err());

        let mut long = Vec::new();
        long.extend_from_slice(&1_u32.to_be_bytes());
        long.push(0);
        long.extend_from_slice(&1_u16.to_be_bytes());
        long.push(0);
        long.extend_from_slice(&u16::try_from(MAX_SOURCE_LINE + 1).unwrap().to_be_bytes());
        long.extend(std::iter::repeat_n(b'a', MAX_SOURCE_LINE + 1));
        assert!(read_part(&mut Fields::new(&long)).is_err());
    }

    /// REQ-8166: a channel file of the most lines round-trips; one more is
    /// refused.
    #[test]
    fn channel_file_lines_are_bounded() {
        let lines: Vec<String> = (0..MAX_CHANNEL_FILE_LINES).map(|line| format!("alias {line}")).collect();
        let mut payload = Vec::new();
        push_channel_file(&mut payload, &lines).unwrap();
        assert_eq!(read_channel_file(&mut Fields::new(&payload)).unwrap(), lines);
        let more: Vec<String> = (0..=MAX_CHANNEL_FILE_LINES).map(|line| line.to_string()).collect();
        assert!(push_channel_file(&mut Vec::new(), &more).is_err());
    }
}
