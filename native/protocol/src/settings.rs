//! Settings (`settings-home-console-proxy.md` section 1, requirements 19.1
//! to 19.4): the trusted core's settings as the panel of the trusted strip
//! shows them, and the changes the panel asks for, which are strip input
//! the trusted core checks. The interface receives a security setting only
//! as this text, and acts on none (requirement 3.6).

use super::{Fields, MAX_ADDRESS, ProtocolError, push_flag, push_text};

#[cfg(test)]
mod tests;

/// The longest proxy host: SOCKS5 carries a name of at most 255 bytes.
pub const MAX_PROXY_HOST: usize = 255;
/// The loudest volume.
pub const MAX_VOLUME: u8 = 100;
/// The longest refusal the panel says.
pub const MAX_REFUSAL: usize = 160;
/// The longest loopback exemption command the panel gives (TODO-1251):
/// room for `CheckNetIsolation.exe LoopbackExempt -a -p=`, 43 bytes, and
/// the longest SID as text, 186 (`SECURITY_MAX_SID_STRING_CHARACTERS` of
/// `winnt.h` less its NUL).
pub const MAX_LOOPBACK_EXEMPTION: usize = 256;
/// The longest word on the proxy's resolved address the panel is given:
/// an IPv6 address in brackets with its port is at most 47 bytes
/// (`[` + 39 + `]:` + 5), and a failure's words, the resolver's reason
/// among them, are cut to the rest.
pub const MAX_PROXY_ADDRESS: usize = 128;
/// The longest status line of updates the panel says.
pub const MAX_UPDATE_STATUS: usize = 200;
/// The longest file name of a chosen font the panel shows (renderer parity
/// PAR-35): a file name's 255 bytes on every platform the browser runs on.
pub const MAX_FONT_NAME: usize = 255;
/// The longest version as text.
pub const MAX_VERSION: usize = 17;

pub use interface_core::settings::{MAX_REMOTE_PLACE, ProxyView, RemoteMode, RemotePlace, SettingChange, SettingsView, UpdateView};

const PROXY_NONE: u8 = 0;
const PROXY_HTTP: u8 = 1;
const PROXY_SOCKS5: u8 = 2;
const CHANGE_HOME: u8 = 1;
const CHANGE_HOME_IS_THIS_PAGE: u8 = 2;
const CHANGE_SOUND: u8 = 3;
const CHANGE_VOLUME: u8 = 4;
const CHANGE_PROXY: u8 = 5;
// 6 and 7 added and removed a local address, which no setting holds since
// DEC-7466; never reused.
// 8 was "Remember history", removed by decision 65; never reused.
const CHANGE_RESTORE_SESSION: u8 = 9;
// 10 was cookies' Keep, Close and Block, removed with cookies (DEC-6471);
// never reused.
const CHANGE_CHANNELS_MAY_KNOW: u8 = 15;
const CHANGE_REMOTE: u8 = 11;
const CHANGE_ASPECT: u8 = 12;
const CHANGE_WHEEL_INVERTED: u8 = 13;
const CHANGE_REGIS_CONTAIN: u8 = 14;
/// "Paint drawings gradually" (animation.md ANIM-15); 15 is taken.
const CHANGE_PAINT_GRADUALLY: u8 = 16;
/// "A channel's tabs share a connection" (REQ-6982), the next number
/// free among the changes.
const CHANGE_SHARE_CONNECTIONS: u8 = 19;
// The font compiled in again for a picture language (renderer parity
// PAR-35), the next number free among the changes.
const CHANGE_BUILT_IN_FONT: u8 = 17;
/// "Tab pictures" (REQ-6886 item 9), the next number free.
const CHANGE_TAB_PICTURES: u8 = 18;
// Far from the others, so changes added beside this one elsewhere do not
// meet it (installation-and-updates.md section 3.4).
const CHANGE_CHECK_UPDATES: u8 = 40;
const REMOTE_HIDDEN: u8 = 0;
const REMOTE_DOCKED: u8 = 1;
const REMOTE_FLOATING: u8 = 2;
fn push_proxy(payload: &mut Vec<u8>, proxy: &ProxyView) -> Result<(), ProtocolError> {
    match proxy {
        ProxyView::None => payload.push(PROXY_NONE),
        ProxyView::Http { host, port } | ProxyView::Socks5 { host, port } => {
            payload.push(if matches!(proxy, ProxyView::Http { .. }) { PROXY_HTTP } else { PROXY_SOCKS5 });
            push_text(payload, host, MAX_PROXY_HOST)?;
            payload.extend_from_slice(&port.to_be_bytes());
        }
    }
    Ok(())
}

fn read_proxy(fields: &mut Fields<'_>) -> Result<ProxyView, ProtocolError> {
    Ok(match fields.u8()? {
        PROXY_NONE => ProxyView::None,
        PROXY_HTTP => ProxyView::Http { host: fields.text(MAX_PROXY_HOST)?, port: fields.u16()? },
        PROXY_SOCKS5 => ProxyView::Socks5 { host: fields.text(MAX_PROXY_HOST)?, port: fields.u16()? },
        _ => return Err(ProtocolError::BadValue("proxy kind")),
    })
}

fn read_volume(fields: &mut Fields<'_>) -> Result<u8, ProtocolError> {
    let volume = fields.u8()?;
    if volume > MAX_VOLUME { Err(ProtocolError::BadValue("volume")) } else { Ok(volume) }
}

pub(crate) fn push_view(payload: &mut Vec<u8>, view: &SettingsView) -> Result<(), ProtocolError> {
    if view.volume > MAX_VOLUME {
        return Err(ProtocolError::BadValue("settings"));
    }
    push_text(payload, &view.home, MAX_ADDRESS)?;
    push_flag(payload, view.sound);
    payload.push(view.volume);
    push_proxy(payload, &view.proxy)?;
    push_flag(payload, view.restore_session);
    push_flag(payload, view.channels_may_know);
    push_flag(payload, view.aspect);
    push_flag(payload, view.wheel_inverted);
    push_flag(payload, view.regis_contain);
    push_flag(payload, view.paint_gradually);
    push_flag(payload, view.share_connections);
    push_flag(payload, view.tab_pictures);
    push_text(payload, &view.regis_font, MAX_FONT_NAME)?;
    push_text(payload, &view.naplps_font, MAX_FONT_NAME)?;
    match &view.refusal {
        Some(refusal) => {
            push_flag(payload, true);
            push_text(payload, refusal, MAX_REFUSAL)?;
        }
        None => push_flag(payload, false),
    }
    match &view.loopback_exemption {
        Some(command) => {
            push_flag(payload, true);
            push_text(payload, command, MAX_LOOPBACK_EXEMPTION)?;
        }
        None => push_flag(payload, false),
    }
    match &view.proxy_address {
        Some(address) => {
            push_flag(payload, true);
            push_text(payload, address, MAX_PROXY_ADDRESS)?;
        }
        None => push_flag(payload, false),
    }
    Ok(())
}

pub(crate) fn read_view(fields: &mut Fields<'_>) -> Result<SettingsView, ProtocolError> {
    let home = fields.text(MAX_ADDRESS)?;
    let sound = fields.flag("flag")?;
    let volume = read_volume(fields)?;
    let proxy = read_proxy(fields)?;
    let restore_session = fields.flag("flag")?;
    let channels_may_know = fields.flag("flag")?;
    let aspect = fields.flag("flag")?;
    let wheel_inverted = fields.flag("flag")?;
    let regis_contain = fields.flag("flag")?;
    let paint_gradually = fields.flag("flag")?;
    let share_connections = fields.flag("flag")?;
    let tab_pictures = fields.flag("flag")?;
    let regis_font = fields.text(MAX_FONT_NAME)?;
    let naplps_font = fields.text(MAX_FONT_NAME)?;
    let refusal = if fields.flag("flag")? { Some(fields.text(MAX_REFUSAL)?) } else { None };
    let loopback_exemption = if fields.flag("flag")? { Some(fields.text(MAX_LOOPBACK_EXEMPTION)?) } else { None };
    let proxy_address = if fields.flag("flag")? { Some(fields.text(MAX_PROXY_ADDRESS)?) } else { None };
    Ok(SettingsView {
        home,
        sound,
        volume,
        proxy,
        restore_session,
        channels_may_know,
        aspect,
        wheel_inverted,
        regis_contain,
        paint_gradually,
        share_connections,
        tab_pictures,
        regis_font,
        naplps_font,
        refusal,
        loopback_exemption,
        proxy_address,
    })
}

pub(crate) fn push_change(payload: &mut Vec<u8>, change: &SettingChange) -> Result<(), ProtocolError> {
    match change {
        SettingChange::Home(home) => {
            payload.push(CHANGE_HOME);
            push_text(payload, home, MAX_ADDRESS)?;
        }
        SettingChange::HomeIsThisPage => payload.push(CHANGE_HOME_IS_THIS_PAGE),
        SettingChange::Sound(sound) => {
            payload.push(CHANGE_SOUND);
            push_flag(payload, *sound);
        }
        SettingChange::Volume(volume) => {
            if *volume > MAX_VOLUME {
                return Err(ProtocolError::BadValue("volume"));
            }
            payload.extend_from_slice(&[CHANGE_VOLUME, *volume]);
        }
        SettingChange::Proxy(proxy) => {
            payload.push(CHANGE_PROXY);
            push_proxy(payload, proxy)?;
        }
        SettingChange::RestoreSession(on) => {
            payload.push(CHANGE_RESTORE_SESSION);
            push_flag(payload, *on);
        }
        SettingChange::ChannelsMayKnow(allowed) => {
            payload.push(CHANGE_CHANNELS_MAY_KNOW);
            push_flag(payload, *allowed);
        }
        SettingChange::Remote(place) => {
            payload.push(CHANGE_REMOTE);
            push_remote(payload, *place)?;
        }
        SettingChange::CheckUpdates(on) => {
            payload.push(CHANGE_CHECK_UPDATES);
            push_flag(payload, *on);
        }
        SettingChange::Aspect(on) => {
            payload.push(CHANGE_ASPECT);
            push_flag(payload, *on);
        }
        SettingChange::WheelInverted(on) => {
            payload.push(CHANGE_WHEEL_INVERTED);
            push_flag(payload, *on);
        }
        SettingChange::RegisContain(on) => {
            payload.push(CHANGE_REGIS_CONTAIN);
            push_flag(payload, *on);
        }
        SettingChange::PaintGradually(on) => {
            payload.push(CHANGE_PAINT_GRADUALLY);
            push_flag(payload, *on);
        }
        SettingChange::ShareConnections(on) => {
            payload.push(CHANGE_SHARE_CONNECTIONS);
            push_flag(payload, *on);
        }
        SettingChange::TabPictures(on) => {
            payload.push(CHANGE_TAB_PICTURES);
            push_flag(payload, *on);
        }
        SettingChange::BuiltInFont(language) => {
            payload.push(CHANGE_BUILT_IN_FONT);
            push_flag(payload, *language == crate::regis::PictureLanguage::Naplps);
        }
    }
    Ok(())
}

/// The longest indication of local access the strip shows (REQ-7476):
/// its words, the counts and the page loads' addition, with room.
pub const MAX_LOCAL_ACCESS_TEXT: usize = 160;

pub(crate) fn push_local_access(payload: &mut Vec<u8>, said: &str) -> Result<(), ProtocolError> {
    push_text(payload, said, MAX_LOCAL_ACCESS_TEXT)
}

pub(crate) fn read_local_access(fields: &mut Fields<'_>) -> Result<String, ProtocolError> {
    fields.text(MAX_LOCAL_ACCESS_TEXT)
}

pub(crate) fn push_update(payload: &mut Vec<u8>, view: &UpdateView) -> Result<(), ProtocolError> {
    push_text(payload, &view.version, MAX_VERSION)?;
    push_text(payload, &view.status, MAX_UPDATE_STATUS)?;
    match &view.offer {
        Some(offer) => {
            push_flag(payload, true);
            push_text(payload, offer, MAX_VERSION)?;
        }
        None => push_flag(payload, false),
    }
    push_flag(payload, view.checking);
    Ok(())
}

pub(crate) fn read_update(fields: &mut Fields<'_>) -> Result<UpdateView, ProtocolError> {
    let version = fields.text(MAX_VERSION)?;
    let status = fields.text(MAX_UPDATE_STATUS)?;
    let offer = if fields.flag("flag")? { Some(fields.text(MAX_VERSION)?) } else { None };
    let checking = fields.flag("flag")?;
    Ok(UpdateView { version, status, offer, checking })
}

pub(crate) fn read_change(fields: &mut Fields<'_>) -> Result<SettingChange, ProtocolError> {
    Ok(match fields.u8()? {
        CHANGE_HOME => SettingChange::Home(fields.text(MAX_ADDRESS)?),
        CHANGE_HOME_IS_THIS_PAGE => SettingChange::HomeIsThisPage,
        CHANGE_SOUND => SettingChange::Sound(fields.flag("flag")?),
        CHANGE_VOLUME => SettingChange::Volume(read_volume(fields)?),
        CHANGE_PROXY => SettingChange::Proxy(read_proxy(fields)?),
        CHANGE_RESTORE_SESSION => SettingChange::RestoreSession(fields.flag("flag")?),
        CHANGE_CHANNELS_MAY_KNOW => SettingChange::ChannelsMayKnow(fields.flag("flag")?),
        CHANGE_REMOTE => SettingChange::Remote(read_remote(fields)?),
        CHANGE_CHECK_UPDATES => SettingChange::CheckUpdates(fields.flag("flag")?),
        CHANGE_ASPECT => SettingChange::Aspect(fields.flag("flag")?),
        CHANGE_WHEEL_INVERTED => SettingChange::WheelInverted(fields.flag("flag")?),
        CHANGE_REGIS_CONTAIN => SettingChange::RegisContain(fields.flag("flag")?),
        CHANGE_PAINT_GRADUALLY => SettingChange::PaintGradually(fields.flag("flag")?),
        CHANGE_SHARE_CONNECTIONS => SettingChange::ShareConnections(fields.flag("flag")?),
        CHANGE_TAB_PICTURES => SettingChange::TabPictures(fields.flag("flag")?),
        CHANGE_BUILT_IN_FONT => {
            SettingChange::BuiltInFont(if fields.flag("flag")? { crate::regis::PictureLanguage::Naplps } else { crate::regis::PictureLanguage::Regis })
        }
        _ => return Err(ProtocolError::BadValue("setting change")),
    })
}

/// The remote control's place (decision 68).
pub(crate) fn push_remote(payload: &mut Vec<u8>, place: RemotePlace) -> Result<(), ProtocolError> {
    if place.x > MAX_REMOTE_PLACE || place.y > MAX_REMOTE_PLACE {
        return Err(ProtocolError::BadValue("remote place"));
    }
    payload.push(match place.mode {
        RemoteMode::Hidden => REMOTE_HIDDEN,
        RemoteMode::Docked => REMOTE_DOCKED,
        RemoteMode::Floating => REMOTE_FLOATING,
    });
    payload.extend_from_slice(&place.x.to_be_bytes());
    payload.extend_from_slice(&place.y.to_be_bytes());
    Ok(())
}

pub(crate) fn read_remote(fields: &mut Fields<'_>) -> Result<RemotePlace, ProtocolError> {
    let mode = match fields.u8()? {
        REMOTE_HIDDEN => RemoteMode::Hidden,
        REMOTE_DOCKED => RemoteMode::Docked,
        REMOTE_FLOATING => RemoteMode::Floating,
        _ => return Err(ProtocolError::BadValue("remote mode")),
    };
    let (x, y) = (fields.u16()?, fields.u16()?);
    if x > MAX_REMOTE_PLACE || y > MAX_REMOTE_PLACE {
        return Err(ProtocolError::BadValue("remote place"));
    }
    Ok(RemotePlace { mode, x, y })
}
