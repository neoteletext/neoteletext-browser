//! Settings by name (script-api.md section 3.5.4; DEC-7904 item 1): the
//! one message a family's document names for each of its settings, as the
//! devices' core builds it from the family's generated table (gap M3,
//! TODO-7908), so that `set` and `watch` agree by construction. Nothing
//! of a family's control is built here: this only reaches the family's
//! own `setting_messages` and `default_value` by the kind's code and
//! variant, as `watch::settings` reaches its table.

use neoteletext_audio_instruments::effects::interface as effect;
use neoteletext_audio_instruments::midi::{PatchField, SettingError, SettingMessages, family};
use neoteletext_audio_instruments::{synth7, synth8, synth53, synth80, synth106, synth303, synth808, synth6581, synthd, watch};

use super::{Owned, is_effect};
use crate::host::{Reply, range, type_error};

/// The setting `number` of the kind `code` and `variant`: a `TypeError`
/// for a kind with no settings or no setting of that number.
fn field(code: u8, variant: u8, number: u16) -> Result<&'static PatchField, Reply> {
    let fields = watch::settings(code, variant).ok_or_else(|| type_error("this kind has no settings"))?;
    fields.get(usize::from(number)).ok_or_else(|| type_error("this kind has no setting of that number"))
}

/// synth106's model of `variant` (S106-1): 0 synth106, 1 synth60.
fn synth106_model(variant: u8) -> synth106::interface::Model {
    if variant == 0 { synth106::interface::Model::synth106 } else { synth106::interface::Model::synth60 }
}

/// The messages that set setting `number` of the kind to `value` on `part`
/// (the MIDI channel, 0 to 15), through the family's own
/// `setting_messages`: a `TypeError` for no such setting or part, a
/// `RangeError` naming `FIELD_RANGE` for a value outside its range.
/// `starting` is for a start's setup, which alone sets a setting that is
/// not `settable` after it (TE-3).
pub(super) fn set_field(code: u8, variant: u8, part: u8, number: u16, value: i32, starting: bool) -> Result<Vec<Owned>, Reply> {
    let setting = field(code, variant, number)?;
    if !starting && !setting.settable {
        return Err(type_error("that setting is set only at the start"));
    }
    if !(setting.least..=setting.greatest).contains(&value) {
        return Err(range("FIELD_RANGE", &format!("{} is {} to {}, not {value}", setting.name, setting.least, setting.greatest)));
    }
    if is_effect(code) {
        // EFX-13: one control change, or the tape echo's time pair.
        let (messages, count) =
            effect::set_messages_of_code(code, number, value).ok_or_else(|| range("FIELD_RANGE", "a setting's value is within its field's range"))?;
        return Ok(messages.iter().take(count).map(|message| Owned::Channel(*message)).collect());
    }
    let messages = match code {
        family::synth6581 => synth6581::interface::setting_messages(number, value),
        family::synth7 => synth7::interface::setting_messages(part, number, value),
        family::synth106 => synth106::interface::setting_messages(synth106_model(variant), part, number, value),
        family::synthd => synthd::interface::setting_messages(part, number, value),
        family::synth53 => synth53::interface::setting_messages(part, number, value),
        family::synth8 => synth8::interface::setting_messages(part, number, value),
        family::synth80 => synth80::interface::setting_messages(part, number, value),
        family::synth303 => synth303::interface::setting_messages(part, number, value),
        family::synth808 => synth808::interface::setting_messages(part, number, value),
        _ => return Err(type_error("this kind has no settings")),
    };
    owned(messages)
}

/// Whether setting `number` of the kind is set only at a start (TE-3);
/// a number of no setting is not, and `set_field` refuses it.
pub(super) fn start_only(code: u8, variant: u8, number: u16) -> bool {
    field(code, variant, number).is_ok_and(|setting| !setting.settable)
}

/// The family's answer as the messages held.
fn owned(messages: Result<SettingMessages, SettingError>) -> Result<Vec<Owned>, Reply> {
    match messages {
        Ok(messages) => Ok(messages.iter().map(|message| Owned::of(&message)).collect()),
        Err(SettingError::NoSuchSetting) => Err(type_error("this kind has no setting of that number")),
        Err(SettingError::OutOfRange) => Err(range("FIELD_RANGE", "a setting's value is within its field's range")),
        Err(SettingError::NoSuchPart) => Err(type_error("this kind has no such part")),
    }
}

/// The value setting `number` of the kind takes when nothing sets it: on
/// the family's default patch (MIDI-61), or an effect's at its start, as
/// the family's own `default_value` gives it.
pub(crate) fn default_value(code: u8, variant: u8, number: u16) -> Option<i32> {
    match code {
        family::synth6581 => synth6581::interface::default_value(number),
        family::synth7 => synth7::interface::default_value(number),
        family::synth106 => synth106::interface::default_value(synth106_model(variant), number),
        family::synthd => synthd::interface::default_value(number),
        family::synth53 => synth53::interface::default_value(synth53::interface::Variant::from_tag(variant)?, number),
        family::synth8 => synth8::interface::default_value(number),
        family::synth80 => synth80::interface::default_value(number),
        family::synth303 => synth303::interface::default_value(number),
        family::synth808 => synth808::interface::default_value(number),
        code => effect::default_value(effect::kind_of_code(code)?, number),
    }
}

/// The prefix of channel I's tone settings in synth80's table (S80-10):
/// channel II's is the same with `2`.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
pub(crate) const synth80_TONE_PREFIXES: [&str; 2] = ["channel_1_", "channel_2_"];

/// The settings that fill tone `tone` (0 for channel I, 1 for channel II)
/// with synth80's preset tone `preset`, in S80-42's order (the engine's
/// `PRESETS`): each of the tone's settings by number and value, read
/// through synth80's own table from a patch holding the preset there.
/// `None` for no such tone or preset.
pub(crate) fn preset_settings(tone: usize, preset: usize) -> Option<Vec<(u16, i32)>> {
    let prefix = synth80_TONE_PREFIXES.get(tone)?;
    let &(_, values) = synth80::interface::PRESETS.get(preset)?;
    let mut patch = synth80::interface::Patch::DEFAULT;
    *patch.tones.get_mut(tone)? = values;
    let numbered = (0_u16..).zip(&synth80::interface::PARAMETERS);
    numbered.filter(|(_, field)| field.name.starts_with(prefix)).map(|(number, _)| Some((number, synth80::interface::parameter(&patch, number)?))).collect()
}
