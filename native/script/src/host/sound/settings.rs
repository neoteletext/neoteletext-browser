//! Settings by name (script-api.md section 3.5.4; DEC-7904 item 1): the
//! one message a family's document names for each of its readable fields
//! (`page-rules.md` appendix A, RULE-29), so that `set` and `watch` agree
//! by construction.
//!
//! This is the engine's tested `set_field` (its
//! `neoteletext-audio-instruments/tests/rules_support.rs` at the pinned
//! commit), built here from the same public pieces each family publishes,
//! without a panic: every value is checked against the field's own range
//! first. It is to come from ttxaudio's core and its generated tables
//! instead (gap M3 of section 3.5.13, TODO-7908), and this module is then
//! deleted.

use neoteletext_audio_instruments::midi::{ChannelMessage, controller, family, status};
use neoteletext_audio_instruments::{synth7, synth8, synth53, synth80, synth106, synth303, synth808, synth6581, synthd, watch};

use super::{Owned, is_effect, setting_of};
use crate::host::{Reply, range, type_error};

/// The synth106 family's switches, in the order of their fields after the
/// sliders (appendix A.3, A.4): the engine's own order in `rules_support`.
const SYNTH106_SWITCHES: [synth106::interface::Switch; 9] = {
    use synth106::interface::Switch;
    [Switch::Range, Switch::Pulse, Switch::Sawtooth, Switch::Chorus, Switch::PwmSource, Switch::Polarity, Switch::Vca, Switch::Hpf, Switch::Sub]
};

/// The seven bits of a MIDI data byte.
const DATA_BITS: u32 = 7;
/// The mask of a MIDI data byte.
const DATA_MASK: u8 = 0x7F;
/// The controller numbers a control change may name (MIDI 1.0 Table 3).
const CONTROLLER_NUMBERS: core::ops::RangeInclusive<u8> = 0..=DATA_MASK;

/// Field `number` of the kind `code` and `variant`, and `value` checked
/// against its range: a `TypeError` for no such field, a `RangeError`
/// naming `FIELD_RANGE` for a value outside it.
fn checked(code: u8, variant: u8, number: u16, value: i32) -> Result<(), Reply> {
    let fields = watch::fields(code, variant).ok_or_else(|| type_error("this kind has no settings"))?;
    let field = fields.get(usize::from(number)).ok_or_else(|| type_error("this kind has no setting of that number"))?;
    if !(field.least..=field.greatest).contains(&value) {
        return Err(range("FIELD_RANGE", &format!("{} is {} to {}, not {value}", field.name, field.least, field.greatest)));
    }
    Ok(())
}

/// A control change on the part's MIDI channel.
fn control(part: u8, number: u8, value: u8) -> Owned {
    Owned::Channel(ChannelMessage::new(status::CONTROL_CHANGE, part, number, value))
}

/// The messages that set field `number` of the kind to `value` on `part`
/// (the MIDI channel, 0 to 15), as its family's document gives its control:
/// the family's own control message, never a patch. `starting` is for a
/// start's setup, which alone sets an effect's start-only settings (TE-3).
pub(super) fn set_field(code: u8, variant: u8, part: u8, number: u16, value: i32, starting: bool) -> Result<Vec<Owned>, Reply> {
    if is_effect(code) {
        return setting_of(code, number, value, starting);
    }
    checked(code, variant, number, value)?;
    // Every instrument field's value fits a data byte but synthd's pairs,
    // which are split below; `checked` has held it to the field's range.
    let byte = u8::try_from(value).unwrap_or(u8::MAX);
    let unknown = || type_error("this kind has no setting of that number");
    Ok(match code {
        // S6581-10: a register data message carrying the one identifier.
        family::SYNTH6581 => {
            let id = u8::try_from(number).map_err(|_| unknown())?;
            let mut data = synth6581::interface::RegisterData::empty();
            data.set(id, byte);
            let mut bytes = [0; synth6581::interface::MOST_MESSAGE_BYTES];
            let length = data.write_midi(&mut bytes);
            vec![Owned::SystemExclusive(bytes.get(1..length).map(<[u8]>::to_vec).ok_or_else(unknown)?)]
        }
        // S7-43: a parameter change on the part.
        family::SYNTH7 => {
            let parameter = synth7::interface::parameter_of(number).ok_or_else(unknown)?;
            let change = synth7::sysex::ParameterChange { channel: part, parameter, value: byte };
            let bytes = synth7::sysex::parameter_change(change).ok_or_else(|| range("FIELD_RANGE", "a value within the parameter's range (S7-43)"))?;
            vec![Owned::SystemExclusive(bytes.get(1..).map(<[u8]>::to_vec).unwrap_or_default())]
        }
        // S106-23 to S106-25: a JU-06A controller, a slider's value
        // unchanged and a switch's the lowest of its position's band.
        family::SYNTH106 => {
            use synth106::interface::{Control, canonical, panel_control};
            let switch = match usize::from(number).checked_sub(synth106::patch::SLIDERS) {
                Some(at) => Some(*SYNTH106_SWITCHES.get(at).ok_or_else(unknown)?),
                None => None,
            };
            let moves = |control: Control| match (control, switch) {
                (Control::Slider(slider), None) => u16::from(slider as u8) == number,
                (Control::Switch(moved), Some(switch)) => moved == switch,
                _ => false,
            };
            let controller = CONTROLLER_NUMBERS.clone().find(|&candidate| panel_control(candidate).is_some_and(moves)).ok_or_else(unknown)?;
            let value = switch.map_or(byte, |switch| canonical(byte, switch.positions()));
            vec![control(part, controller, value)]
        }
        // SD-18: a single controller, or a pair, coarse then fine.
        family::SYNTHD => {
            use synthd::interface::{LAYOUT, PLACES, Role, pair_bytes};
            let place = *PLACES.get(usize::from(number)).ok_or_else(unknown)?;
            match *LAYOUT.get(place).ok_or_else(unknown)? {
                (coarse, Role::Coarse) => {
                    let fine = LAYOUT.get(place.saturating_add(1)).ok_or_else(unknown)?.0;
                    let [high, low] = pair_bytes(u16::try_from(value).map_err(|_| unknown())?);
                    vec![control(part, coarse, high), control(part, fine, low)]
                }
                (single, _) => vec![control(part, single, byte)],
            }
        }
        // S53-23: the program parameter's non-registered parameter number,
        // then its value by data entry, coarse and fine.
        family::SYNTH53 => {
            let parameter = synth53::interface::program_parameter(number).ok_or_else(unknown)?;
            vec![
                control(part, controller::NRPN_COARSE, parameter >> DATA_BITS),
                control(part, controller::NRPN_FINE, parameter & DATA_MASK),
                control(part, controller::DATA_ENTRY, byte >> DATA_BITS),
                control(part, controller::DATA_ENTRY_FINE, byte & DATA_MASK),
            ]
        }
        // S8-16: the control's controller, on the half's channel.
        family::SYNTH8 => {
            let param = synth8::interface::param_of(number).ok_or_else(unknown)?;
            vec![control(part, param.controller(), byte)]
        }
        // S80-33: the control's controller.
        family::SYNTH80 => {
            let place = synth80::interface::place_of_parameter(number).ok_or_else(unknown)?;
            vec![control(part, synth80::patch::controller_of(place).ok_or_else(unknown)?, byte)]
        }
        // S303-15 and S303-17: the control's controller; the WAVEFORM
        // switch at the lowest value of its position's band, 0 or 64.
        family::SYNTH303 => {
            let place = usize::from(number);
            let value = if place == synth303::patch::byte::WAVEFORM { byte.saturating_mul(synth303::patch::SWITCH_ON) } else { byte };
            vec![control(part, *synth303::patch::CONTROLLERS.get(place).ok_or_else(unknown)?, value)]
        }
        // synth808's 22 knobs, each its controller and its byte (DEC-7774
        // item 6).
        family::SYNTH808 => vec![control(part, *synth808::patch::CONTROLLERS.get(usize::from(number)).ok_or_else(unknown)?, byte)],
        _ => return Err(type_error("this kind has no settings")),
    })
}
