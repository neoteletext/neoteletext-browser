//! A font file the viewer chose for ReGIS alphabet 0 or the NAPLPS stroke
//! font (renderer parity PAR-35), as the decoder parses it, and then used:
//! a font file may come from anywhere the viewer downloads one. A font the
//! parser takes draws text on a page, so the drawing is fuzzed with it.
#![no_main]

use decoder::fonts::{ChosenFont, parse};
use decoder::naplps::NaplpsPages;
use decoder::regis::RegisPages;
use libfuzzer_sys::fuzz_target;
use neoteletext_core::types::{PageAddress, SubCode};
use neoteletext_web::records::regis::RegisRecord;
use protocol::regis::PictureLanguage;

const PAGE: u16 = 0x100;
/// ReGIS text in every size and slant the renderer draws, every
/// printable character of alphabet 0 among it.
const REGIS_TEXT: &[u8] = b"P[100,100]T(S1)'ABCabc0123!~'T(S3,I45)' !\"#$%&()*+,-./:;<=>?@[\\]^_`{|}'T(S16)'Wg'";
/// NAPLPS: SO, a point set and a text size, SI, then text in the stroke font
/// (the decoder's own test stream).
const NAPLPS_TEXT: &[u8] = b"\x0e\x20\x50\x40\x3e\x48\x0fHello ABC abc 0123~";

fuzz_target!(|data: &[u8]| {
    let Some((&which, file)) = data.split_first() else { return };
    let language = if which & 1 == 0 { PictureLanguage::Regis } else { PictureLanguage::Naplps };
    let Ok(font) = parse(language, file) else { return };
    let page = PageAddress::from_mpp(PAGE).expect("page 100");
    match font {
        ChosenFont::Regis(font) => {
            let mut pages = RegisPages::default();
            pages.set_font(Some(*font));
            pages.read(&RegisRecord { page, subcode: SubCode::new(0), generation: 1, offset: 0, data: REGIS_TEXT });
            core::hint::black_box(pages.take(PAGE, Some(0), 1_000_000));
        }
        ChosenFont::Naplps(font) => {
            let mut pages = NaplpsPages::default();
            pages.set_font(Some(font));
            pages.read(&RegisRecord { page, subcode: SubCode::new(0), generation: 1, offset: 0, data: NAPLPS_TEXT });
            core::hint::black_box(pages.take(PAGE, Some(0)));
        }
    }
});
