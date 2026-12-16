//! The sealed image the broker gives every script host (TODO-7704;
//! `sandboxing.md` section 17.5): a script host, confined, maps it and
//! writes its own copy of a page, but cannot change the image the others
//! map, by any way it has.

#![cfg(target_os = "linux")]

use std::io::{BufRead as _, BufReader};
use std::path::Path;

use confine::{Role, SharedImage, Spawn};

/// The image's length: a whole number of pages of any size Linux uses.
const LENGTH: usize = 64 * 1024;
/// Its identity.
const IDENTITY: &str = "testimage";

/// What the image holds: zeros but for these.
fn runs() -> [(usize, &'static [u8]); 2] {
    [(0, b"image"), (40_000, b"middle")]
}

/// The image's bytes, read by mapping it over memory of this process's
/// own, as a script host does.
fn read_back(image: &SharedImage) -> Vec<u8> {
    let mut room = vec![0_u8; 2 * LENGTH];
    let start = room.as_ptr().align_offset(LENGTH);
    let region = &mut room[start..start + LENGTH];
    image.overlay(region).unwrap();
    region.to_vec()
}

/// One script host, started as the broker starts it with the image: every
/// way to write, shrink, grow, punch or map the image writable is
/// refused, while the private mapping it writes changes only its own
/// copy, and the image then reads as it was made.
#[test]
fn a_script_host_cannot_change_the_shared_image() {
    let image = SharedImage::make(IDENTITY, LENGTH, runs()).unwrap();
    let mut expected = vec![0_u8; LENGTH];
    for (offset, bytes) in runs() {
        expected[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    assert!(read_back(&image) == expected, "the image is not what it was made from");
    let program = Path::new(env!("CARGO_BIN_EXE_confine-probe"));
    let environment = [("NEOTELETEXT_CONFINE_PROBE".into(), "shared-image".into()), ("NEOTELETEXT_CONFINE_PROBE_IMAGE_IDENTITY".into(), IDENTITY.into())];
    let mut process =
        confine::spawn(&Spawn { program, arguments: &[], role: Role::Script, environment: &environment, writable: None, image: Some(&image) }).unwrap();
    let line = BufReader::new(process.stdout.take().unwrap()).lines().map_while(Result::ok).find(|line| line.starts_with("PROBE")).unwrap();
    process.wait().unwrap();
    assert!(line.starts_with("PROBE image=taken;"), "{line}");
    for way in ["write", "shrink", "grow", "punch-hole", "map-shared-writable", "reopen-writable"] {
        let said = line.split(&format!("{way}:")).nth(1).unwrap_or_else(|| panic!("{way} not tried: {line}"));
        // In its own root the script host has no `/proc` through which to
        // reopen the image (TODO-8324): absent, which refuses it as surely.
        assert!(said.starts_with("refused") || (way == "reopen-writable" && said.starts_with("absent")), "{way} was not refused: {line}");
    }
    assert!(line.contains(&format!("private=mapped:{} written:{}", b'i', b'j')), "{line}");
    assert!(read_back(&image) == expected, "the script host changed the image: {line}");
}

/// A helper refuses an image named for another build's snapshot.
#[test]
fn an_image_of_another_identity_is_refused() {
    let image = SharedImage::make(IDENTITY, LENGTH, runs()).unwrap();
    let program = Path::new(env!("CARGO_BIN_EXE_confine-probe"));
    let environment = [("NEOTELETEXT_CONFINE_PROBE".into(), "shared-image".into()), ("NEOTELETEXT_CONFINE_PROBE_IMAGE_IDENTITY".into(), "another".into())];
    let mut process =
        confine::spawn(&Spawn { program, arguments: &[], role: Role::Script, environment: &environment, writable: None, image: Some(&image) }).unwrap();
    let line = BufReader::new(process.stdout.take().unwrap()).lines().map_while(Result::ok).find(|line| line.starts_with("PROBE")).unwrap();
    process.wait().unwrap();
    assert!(line.starts_with("PROBE image=refused") && line.contains("another build's"), "{line}");
}
