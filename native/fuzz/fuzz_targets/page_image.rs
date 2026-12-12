//! The page images the interface reads (requirement 9.3, decision 61):
//! whatever the bytes, reading keeps every bound, against a held frame or
//! none, and an image read is written and read back the same. Reading in
//! place (`decode_into`, the interface's own reader since TODO-6563 item
//! 3) gives what reading a copy gives.
#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::frame::{Held, PAGE_DOTS, decode, decode_into, encode};

fuzz_target!(|data: &[u8]| {
    // A held frame of stripes, so that changes have something to change.
    let held: Vec<u8> = (0..PAGE_DOTS).map(|dot| u8::from(dot % 7 == 0)).collect();
    for against in [None, Some((0_u32, held.as_slice())), protocol::frame::base(data).map(|version| (version, held.as_slice()))] {
        let copied = decode(data, against);
        let mut in_place = held.clone();
        let read = decode_into(data, against.map(|(version, _)| Held { version, colours: Some(2) }), &mut in_place);
        assert_eq!(copied.is_ok(), read.is_ok(), "both readers agree on what is refused");
        if let (Ok(image), Ok(read)) = (copied, read) {
            assert_eq!(image.indices.len(), PAGE_DOTS);
            assert!(image.palette.len() <= 32 && usize::from(image.screen) < image.palette.len());
            assert_eq!((&read.palette, read.screen, &in_place), (&image.palette, image.screen, &image.indices));
            let again = encode(&image.palette, image.screen, &image.indices, against).expect("an image read is a page");
            assert_eq!(decode(&again, against).unwrap(), image);
        }
    }
});
