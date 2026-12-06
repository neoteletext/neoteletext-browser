//! A script's ReGIS contents document as the script host encodes it into
//! a drawing's contents or the base's (script-api.md sections 6.5 to
//! 6.12 and section 11.4, target 22, its ReGIS half; operations 202
//! `RG_DRAWING`, 207 `RG_DEFINE`, 211 `RG_MACROGRAPH` and 214
//! `RG_SCREEN`; `neoteletext_script::host::regis_contents_text`). The
//! input is any bytes as the JSON document a script sends. Whatever they
//! are, the encoder does not panic, takes or refuses the document whole
//! (the same document gives the same answer), writes no more than a
//! drawing's contents may hold, and what it writes the renderer's own
//! reader reads to its end at rest.
#![no_main]

use libfuzzer_sys::fuzz_target;
use neoteletext_script::host::regis_contents_text;
use neoteletext_script::limits::regis::MAX_DRAWING_CONTENT_BYTES;
use regis::Reader;

fuzz_target!(|data: &[u8]| {
    let Some((&flags, document)) = data.split_first() else { return };
    let base = flags & 1 != 0;
    let written = regis_contents_text(document, base);
    assert_eq!(regis_contents_text(document, base), written, "the same document encoded differently");
    if let Ok(bytes) = &written {
        assert!(bytes.len() <= MAX_DRAWING_CONTENT_BYTES, "{} bytes of contents", bytes.len());
        let mut reader = Reader::new();
        let mut ignore = |_| {};
        reader.read(bytes, &mut ignore);
        reader.finish(&mut ignore);
        assert!(reader.at_rest(), "the contents end open: {}", String::from_utf8_lossy(bytes));
    }
});
