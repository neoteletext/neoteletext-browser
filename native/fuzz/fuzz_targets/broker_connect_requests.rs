//! What the broker reads from a network process on its connector channel
//! (DEC-7502 item 2), from a process that reads untrusted network bytes and
//! may be compromised: a kind byte, then the payload. Whatever it is, the
//! reader returns a request within its bounds or refuses it.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some((&kind, payload)) = data.split_first()
        && let Ok(request) = confine::broker::connect::decode_request(kind, payload)
    {
        assert!(confine::broker::connect::is_host(&request.host) && request.port != 0, "a request beyond its bounds was read");
        let bytes = confine::broker::connect::encode_request(&request).expect("a request read is one that can be written");
        assert!(bytes.ends_with(payload) && bytes.first() == Some(&kind), "the request read is the request sent");
    }
});
