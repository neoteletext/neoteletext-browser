//! Tests of the settings file (requirements 19.1 and 19.2).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "a test")]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use super::*;
use crate::dropped::Dropped;
use std::fmt::Write as _;

/// Requirement 19.1: written, read back.
#[test]
fn settings_round_trip_through_their_file() {
    let settings = Settings {
        home: "https://news.example/teletext/".into(),
        sound: false,
        volume: 40,
        proxy: Some(Proxy::Socks5 { host: "127.0.0.1".into(), port: 1080 }),
        bar: true,
        aspect: true,
        wheel_inverted: true,
        regis_contain: false,
        paint_gradually: false,
        share_connections: false,
        restore: false,
        check_updates: false,
        channels_may_know: false,
        state_block: vec!["https://news.example/teletext/".into()],
        remote: RemotePlace { mode: RemoteMode::Floating, x: 900, y: 140 },
        tab_pictures: false,
    };
    let (read, dropped) = Settings::read(&settings.text());
    assert_eq!((read, dropped), (settings, Dropped::default()));
    assert_eq!(Settings::read("").0, Settings::default());
}

/// REQ-6886 item 9: tab pictures are on by default, in a file that has
/// no line for them too; kept as `tab-pictures off` and read strictly.
#[test]
fn the_tab_pictures_line_is_read_and_written() {
    assert!(Settings::default().tab_pictures);
    assert!(Settings::default().text().contains("tab-pictures on\n"));
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nbar on\n"));
    assert_eq!((read.tab_pictures, dropped.len()), (true, 0), "a file written before it");
    assert!(!Settings::read(&format!("{VERSION_LINE}\ntab-pictures off\n")).0.tab_pictures);
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\ntab-pictures maybe\n"));
    assert_eq!((read.tab_pictures, dropped.len()), (true, 1));
}

/// REQ-6351 item 3: normal by default, in a file that has no line for it
/// too; kept as `wheel inverted` and read strictly.
#[test]
fn the_wheel_is_normal_until_inverted_and_read_strictly() {
    assert!(!Settings::default().wheel_inverted);
    assert!(Settings::default().text().contains("wheel normal\n"));
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nbar on\n"));
    assert_eq!((read.wheel_inverted, dropped.len()), (false, 0), "a file written before it");
    assert!(Settings::read(&format!("{VERSION_LINE}\nwheel inverted\n")).0.wheel_inverted);
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nwheel sideways\n"));
    assert_eq!((read.wheel_inverted, dropped.len()), (false, 1));
}

/// REQ-6363 item 5: contained in the page area by default, in a file that
/// has no line for it too; kept as `regis teletext` and read strictly.
#[test]
fn regis_is_contained_until_set_to_the_teletext_page_and_read_strictly() {
    assert!(Settings::default().regis_contain);
    assert!(Settings::default().text().contains("regis contain\n"));
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nbar on\n"));
    assert_eq!((read.regis_contain, dropped.len()), (true, 0), "a file written before it");
    assert!(!Settings::read(&format!("{VERSION_LINE}\nregis teletext\n")).0.regis_contain);
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nregis stretched\n"));
    assert_eq!((read.regis_contain, dropped.len()), (true, 1));
}

/// ANIM-15, DEC-6525 item 27 (REQ-6536): drawings are painted gradually
/// by default, in a file that has no line for it too; kept as `drawings
/// whole` and read strictly.
#[test]
fn drawings_are_painted_gradually_until_set_whole_and_read_strictly() {
    assert!(Settings::default().paint_gradually);
    assert!(Settings::default().text().contains("drawings gradual\n"));
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nbar on\n"));
    assert_eq!((read.paint_gradually, dropped.len()), (true, 0), "a file written before it");
    assert!(!Settings::read(&format!("{VERSION_LINE}\ndrawings whole\n")).0.paint_gradually);
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\ndrawings slowly\n"));
    assert_eq!((read.paint_gradually, dropped.len()), (true, 1));
}

/// REQ-6982, DEC-6979 item 8: a channel's tabs share one connection by
/// default, in a file that has no line for it too; kept as `connections
/// separate` and read strictly.
#[test]
fn connections_are_shared_until_set_separate_and_read_strictly() {
    assert!(Settings::default().share_connections);
    assert!(Settings::default().text().contains("connections shared\n"));
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nbar on\n"));
    assert_eq!((read.share_connections, dropped.len()), (true, 0), "a file written before it");
    let separate = Settings { share_connections: false, ..Settings::default() };
    assert!(separate.text().contains("connections separate\n"));
    assert!(!Settings::read(&separate.text()).0.share_connections, "written and read back");
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nconnections one\n"));
    assert_eq!((read.share_connections, dropped.len()), (true, 1));
}

/// REQ-737 item 2: off by default, in a file that has no line for it too;
/// kept as `aspect on` and read strictly.
#[test]
fn the_aspect_correction_is_off_until_turned_on_and_read_strictly() {
    assert!(!Settings::default().aspect);
    assert!(Settings::default().text().contains("aspect off\n"));
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nbar on\n"));
    assert_eq!((read.aspect, dropped.len()), (false, 0), "a file written before it");
    assert!(Settings::read(&format!("{VERSION_LINE}\naspect on\n")).0.aspect);
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\naspect sideways\n"));
    assert_eq!((read.aspect, dropped.len()), (false, 1));
}

/// Decision 68: the remote's line, read strictly.
#[test]
fn the_remotes_place_is_read_strictly() {
    let place = |line: &str| Settings::read(&format!("{VERSION_LINE}\nremote {line}\n"));
    assert_eq!(place("docked").0.remote, RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    assert_eq!(place("floating 10 20").0.remote, RemotePlace { mode: RemoteMode::Floating, x: 10, y: 20 });
    for wrong in ["floating 10", "floating 10 20 30", "docked 1 2", "floating 99999 1", "sideways", "floating -1 4"] {
        let (read, dropped) = place(wrong);
        assert_eq!((read.remote, dropped.len()), (RemotePlace::default(), 1), "{wrong}");
    }
}

/// Requirement 19.2: each rule; a broken line is dropped and the rest
/// stand.
#[test]
fn the_file_is_read_strictly() {
    let text = "neoteletext-settings 1\nvolume 101\nvolume 30\nsound maybe\nhome javascript:alert(1)\nproxy ftp p.example 21\nproxy http p.example 0\nallow-local 93.184.216.34\nallow-local 10.0.0.1\nhistory maybe\nbar off\nunknown thing\nbookmark https://a.example/\n";
    let (settings, dropped) = Settings::read(text);
    assert_eq!(settings.volume, 30);
    assert!(settings.sound, "the default stands");
    assert_eq!(settings.home, HOME_CHANNEL);
    assert_eq!(settings.proxy, None);
    assert!(!settings.bar);
    // A bookmark line is no longer a setting: bookmarks are in their own
    // file (requirement 19.2, amended by decision 57).
    // The two lines that once allowed a local address are one line of the
    // log: no setting allows one (DEC-7466).
    assert_eq!(dropped.len(), 9, "{dropped:?}");
    assert_eq!(dropped.lines().iter().filter(|line| *line == RETIRED_LOCAL_NOTICE).count(), 1);
    assert_eq!(Settings::read("volume 30\n").0.volume, MAX_VOLUME, "no version line: the defaults");
    // Decision 65: "Remember history" is gone; its line is dropped and said.
    assert_eq!(Settings::read(&format!("{VERSION_LINE}\nhistory off\n")).1.len(), 1);
    let long = format!("{VERSION_LINE}\nhome https://{}.example/\n", "a".repeat(MAX_VALUE));
    assert_eq!(Settings::read(&long).1.len(), 1);
    let huge = "x".repeat(MAX_FILE + 1);
    assert_eq!(Settings::read(&huge).0, Settings::default());
}

/// Requirement 19.1: a home as long as the address field allows is
/// kept between runs; its line is its name and the address.
#[test]
fn the_longest_address_is_kept() {
    let query = "a".repeat(protocol::MAX_ADDRESS - "https://a.example/?q=".len() - "302/0002".len());
    let address = format!("https://a.example/?q={query}");
    assert_eq!(checked_address(&address).as_deref(), Some(address.as_str()), "the address rules take it");
    let settings = Settings { home: address, ..Settings::default() };
    assert_eq!(Settings::read(&settings.text()), (settings, Dropped::default()));
}

/// `installation-and-updates.md` section 3.3: this format's file is
/// the one the profile rule names, and "Check for updates" is kept.
#[test]
fn the_settings_are_this_formats_file_and_keep_the_update_setting() {
    assert_eq!(update::profile::file_name(PROFILE, FORMAT), FILE_NAME);
    assert_eq!(VERSION_LINE, format!("neoteletext-settings {FORMAT}"));
    let off = Settings { check_updates: false, ..Settings::default() };
    assert_eq!(Settings::read(&off.text()), (off, Dropped::default()));
    assert!(Settings::default().check_updates, "on by default");
}

/// DEC-1761: Noto Teletext is the only font, so a settings file written
/// while there was a choice loads whole. Its `font` line names nothing known
/// and is dropped and logged as any such line is; the next save leaves it out.
#[test]
fn a_stored_font_line_is_dropped_and_the_rest_still_loads() {
    let (read, dropped) = Settings::read(&format!("{VERSION_LINE}\nfont bedstead\nvolume 3\nfont noto-teletext\nsound off\n"));
    assert_eq!((read.volume, read.sound, dropped.len()), (3, false, 2));
    assert!(read.text().lines().all(|line| !line.starts_with("font")), "not written back");
}

/// neoteletext-common's DEC-1652: a new browser's home is the home channel,
/// a home the settings file holds stays the user's, and the built-in page
/// can still be chosen.
#[test]
fn the_home_is_the_home_channel_unless_the_user_has_one() {
    assert_eq!(Settings::default().home, HOME_CHANNEL);
    assert_eq!(Settings::read(&format!("{VERSION_LINE}\n")).0.home, HOME_CHANNEL, "no home line");
    let own = "https://news.example/teletext/";
    assert_eq!(Settings::read(&format!("{VERSION_LINE}\nhome {own}\n")).0.home, own);
    assert_eq!(Settings::read(&format!("{VERSION_LINE}\nhome {START_PAGE}\n")).0.home, START_PAGE);
}

/// DEC-7466 item 2: a settings file that holds the lines that once
/// allowed local addresses is read without error, the lines ignored and
/// said once, and they are not written back.
#[test]
fn the_retired_local_address_lines_are_ignored_and_said_once() {
    let mut text = String::from("neoteletext-settings 1\nvolume 40\n");
    for n in 0..20 {
        let _ = writeln!(text, "allow-local 10.0.0.{n}");
    }
    let (settings, dropped) = Settings::read(&text);
    assert_eq!(settings.volume, 40);
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(!settings.text().contains("allow-local"));
}

/// Requirement 19.1: a write that stops before its rename leaves the
/// old file whole.
#[test]
fn the_file_is_written_whole_or_not_at_all() {
    let folder = std::env::temp_dir().join(format!("neoteletext-settings-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let first = Settings { volume: 10, ..Settings::default() };
    first.save(&folder).unwrap();
    assert_eq!(Settings::load(&folder).unwrap().0, first);
    // The user's alone: before this the file took the default mode.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(folder.join(FILE_NAME)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // A temporary file left by a crash before the rename is ignored.
    std::fs::write(folder.join(TEMPORARY_NAME), "neoteletext-settings 1\nvolume 9").unwrap();
    assert_eq!(Settings::load(&folder).unwrap().0, first);
    let second = Settings { volume: 20, ..Settings::default() };
    second.save(&folder).unwrap();
    assert_eq!(Settings::load(&folder).unwrap().0, second);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(Settings::load(&folder).unwrap().0, Settings::default(), "no file: the defaults");
}

#[test]
fn proxies_are_written_as_the_engine_reads_them() {
    assert_eq!(Proxy::Http { host: "p.example".into(), port: 3128 }.url(), "http://p.example:3128");
    assert_eq!(Proxy::Socks5 { host: "::1".into(), port: 1080 }.url(), "socks5://[::1]:1080");
    assert_eq!(Proxy::from_parts("http", "p example", 80), None);
}
