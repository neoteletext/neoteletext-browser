//! The arguments the trusted core starts the fetcher with: the channel,
//! the local access allowed, and the proxy.
//!
//! The reader is here, not in the fetcher's own crate, because the broker
//! reads a fetcher's grant from the same arguments with the same reader
//! (DEC-7502 item 3, [`crate::broker_rules`]), and the broker's program
//! links none of the fetcher's network stack (DEC-2355; finding P01-1 of
//! the review of 3 December 2026, TODO-7598). Nothing here opens a
//! connection or depends on a crate that does.

use neoteletext_web::proxy::Proxy;

use crate::local_access::{FLAG as LOCAL_FLAG, LocalAccess};
use crate::web::{AddressSpace, PARTITION_TOKEN_BYTES};

/// What the trusted core started the fetcher with.
pub struct Arguments {
    /// The channel's address.
    pub channel: String,
    /// The local access the browser was started with (the browser's
    /// DEC-7466): `--allow-local-ips=LIST`, as the trusted core wrote it,
    /// once; none when the browser was started without it, and then
    /// nothing on this computer or the local network is reached.
    pub local: Option<LocalAccess>,
    /// The proxy every connection goes through, if one.
    pub proxy: Option<Proxy>,
    /// In snapshot mode, the page and the sub-code to fetch as a stranger
    /// would (REQ-6884): `--snapshot <PPP> <SSSS>`.
    pub snapshot: Option<(u16, u16)>,
    /// Whether the channel's tabs may share one HTTP/3 connection
    /// (neoteletext-common's DEC-6979): false with `--no-http3`, the
    /// setting that turns sharing off (REQ-6982), and whenever a proxy is
    /// given, since QUIC would go direct (requirement 19.10).
    pub http3: bool,
    /// In web client mode, the token of the partition to serve (the
    /// browser's DEC-7268, DEC-7317 item 4): `--web-client <token>`, its
    /// sixteen bytes as 32 hexadecimal digits. The channel's address is
    /// then the partition's channel identity, and the process speaks only
    /// `protocol::web`. The token is no secret: it is how a start relayed
    /// to the wrong process is known, so it may be seen among a process's
    /// arguments.
    pub web_client: Option<[u8; PARTITION_TOKEN_BYTES]>,
    /// In web client mode, the address space the channel was loaded from
    /// (neoteletext-common's DEC-7315): `--page-space public`, `local` or
    /// `loopback`. Not given, it is public, the space that is asked
    /// about before it reaches this computer or the local network.
    pub page_space: AddressSpace,
}

/// A partition's token as its argument writes it: each byte as two
/// hexadecimal digits, capitals or not.
fn token(text: &str) -> Option<[u8; PARTITION_TOKEN_BYTES]> {
    let digits = text.as_bytes();
    if digits.len() != 2 * PARTITION_TOKEN_BYTES || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut token = [0_u8; PARTITION_TOKEN_BYTES];
    for (byte, pair) in token.iter_mut().zip(digits.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(token)
}

/// The digits of a page number and of a sub-code on the command line.
const PAGE_DIGITS: usize = 3;
/// See [`PAGE_DIGITS`].
const SUB_DIGITS: usize = 4;
/// The highest sub-code: 3F7F, the page as a whole (EN 300 706 clause
/// 9.3.1.3 gives S1 4 bits, S2 3, S3 4 and S4 2).
const SUB_ANY: u16 = 0x3F7F;

/// A number of exactly `digits` hexadecimal capitals or digits.
fn hexadecimal(text: &str, digits: usize) -> Option<u16> {
    let well_formed = text.len() == digits && text.bytes().all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte));
    if well_formed { u16::from_str_radix(text, 16).ok() } else { None }
}

/// The place a snapshot is asked for: a display page (both digits of its
/// number decimal) and a sub-code
/// within the page's range, 3F7F for the page as a whole.
fn snapshot_place(page: &str, sub: &str) -> Result<(u16, u16), String> {
    let page = hexadecimal(page, PAGE_DIGITS)
        .filter(|&page| neoteletext_core::types::PageAddress::from_mpp(page).is_some_and(|address| address.page.is_decimal()))
        .ok_or_else(|| format!("{page}: not a display page"))?;
    let sub = hexadecimal(sub, SUB_DIGITS)
        .filter(|&sub| sub <= SUB_ANY && neoteletext_core::types::SubCode::new(sub).value() == sub)
        .ok_or_else(|| format!("{sub}: not a sub-code"))?;
    Ok((page, sub))
}

/// Reads the fetcher's arguments, `<channel address> [--snapshot <PPP>
/// <SSSS>] [--web-client <token> [--page-space <space>]]
/// [--allow-local-ips=LIST] [--proxy <url>] [--no-http3]`.
///
/// # Errors
/// The usage or what is wrong, when the arguments are not these.
pub fn arguments(given: impl IntoIterator<Item = String>) -> Result<Arguments, String> {
    let mut given = given.into_iter();
    let channel =
        given.next().ok_or("usage: neoteletext-fetcher <channel address> [--snapshot <PPP> <SSSS>] [--allow-local-ips=LIST] [--proxy <url>] [--no-http3]")?;
    let mut read = Arguments { channel, local: None, proxy: None, snapshot: None, http3: true, web_client: None, page_space: AddressSpace::Public };
    let mut spaced = false;
    while let Some(argument) = given.next() {
        // The one argument without a value, once.
        if argument == "--no-http3" && read.http3 {
            read.http3 = false;
            continue;
        }
        // The one argument with its value after `=`, once: the trusted
        // core writes the list it read as one argument.
        if let Some(list) = argument.strip_prefix(LOCAL_FLAG).and_then(|rest| rest.strip_prefix('=')) {
            if read.local.is_some() {
                return Err(format!("{LOCAL_FLAG} is given once"));
            }
            read.local = Some(LocalAccess::parse([list])?);
            continue;
        }
        let value = given.next().ok_or_else(|| format!("{argument} needs a value"))?;
        match argument.as_str() {
            "--snapshot" if read.snapshot.is_none() && read.web_client.is_none() => {
                let sub = given.next().ok_or("--snapshot needs a page and a sub-code")?;
                read.snapshot = Some(snapshot_place(&value, &sub)?);
            }
            // The one name the confinement reads the mode by (TODO-7601).
            confine::WEB_CLIENT_ARGUMENT if read.web_client.is_none() && read.snapshot.is_none() => {
                read.web_client = Some(token(&value).ok_or_else(|| format!("{value}: not a partition's token"))?);
            }
            "--page-space" if !spaced => {
                read.page_space = AddressSpace::named(&value).ok_or_else(|| format!("{value}: not an address space"))?;
                spaced = true;
            }
            "--proxy" if read.proxy.is_none() => read.proxy = Some(Proxy::parse(&value).map_err(|error| error.to_string())?),
            _ => return Err(format!("{argument}: not understood")),
        }
    }
    read.http3 &= read.proxy.is_none();
    if spaced && read.web_client.is_none() {
        return Err("--page-space is a web client's".to_owned());
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(given: &[&str]) -> Result<Arguments, String> {
        arguments(given.iter().map(|&argument| argument.to_owned()))
    }

    /// Requirement 19.12: the fetcher takes its proxy as an argument when
    /// it starts, once.
    #[test]
    fn the_fetcher_reads_its_proxy_argument() {
        let plain = read(&["https://a.example/"]).unwrap();
        assert!(plain.proxy.is_none() && plain.local.is_none());
        let given = read(&["https://a.example/", "--allow-local-ips=10.0.0.2", "--proxy", "http://p.example:3128"]).unwrap();
        let proxy = given.proxy.unwrap();
        assert_eq!((proxy.kind, proxy.host.as_str(), proxy.port), (neoteletext_web::proxy::ProxyKind::Http, "p.example", 3128));
        assert_eq!(given.local, Some(LocalAccess::parse(["10.0.0.2"]).unwrap()));
        assert!(read(&["https://a.example/", "--proxy", "ftp://p.example:21"]).is_err());
        assert!(read(&["https://a.example/", "--proxy"]).is_err());
        assert!(read(&["https://a.example/", "--proxy", "http://p:1", "--proxy", "http://q:1"]).is_err(), "one proxy");
        assert!(read(&[]).is_err());
    }

    /// REQ-6982, DEC-6979 items 3 and 8: `--no-http3` turns the shared
    /// HTTP/3 connection off, once, and so does a proxy, through which
    /// QUIC cannot go (requirement 19.10).
    #[test]
    fn http3_is_off_with_its_argument_or_a_proxy() {
        assert!(read(&["https://a.example/"]).unwrap().http3);
        assert!(read(&["https://a.example/", "--allow-local-ips=10.0.0.2"]).unwrap().http3);
        assert!(!read(&["https://a.example/", "--no-http3"]).unwrap().http3);
        assert!(!read(&["https://a.example/", "--allow-local-ips=10.0.0.2", "--no-http3"]).unwrap().http3);
        assert!(!read(&["https://a.example/", "--proxy", "http://p.example:3128"]).unwrap().http3, "nothing goes direct");
        assert!(read(&["https://a.example/", "--no-http3", "--no-http3"]).is_err(), "once");
        assert!(read(&["https://a.example/", "--no-http3=1"]).is_err());
    }

    /// The browser's DEC-7268 and DEC-7317 item 4: `--web-client <token>`
    /// starts the general web client for one partition, once, never with a
    /// snapshot, and `--page-space` tells it where its channel was loaded
    /// from, public when it is not told.
    #[test]
    fn the_web_client_arguments_name_its_token_and_its_space() {
        const TOKEN: &str = "000102030405060708090a0B0c0D0e0F";
        assert!(read(&["https://a.example/home/"]).unwrap().web_client.is_none());
        let plain = read(&["https://a.example/home/", "--web-client", TOKEN]).unwrap();
        assert_eq!(plain.web_client, Some([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]));
        assert_eq!(plain.page_space, AddressSpace::Public, "a channel is from the internet unless the trusted core says otherwise");
        let given = read(&[
            "https://a.example/home/",
            "--allow-local-ips=10.0.0.2",
            "--web-client",
            TOKEN,
            "--page-space",
            "loopback",
            "--proxy",
            "http://p.example:3128",
        ])
        .unwrap();
        assert_eq!((given.web_client.is_some(), given.page_space, given.local.is_some(), given.proxy.is_some()), (true, AddressSpace::Loopback, true, true));
        assert_eq!(read(&["https://a.example/home/", "--web-client", TOKEN, "--page-space", "local"]).unwrap().page_space, AddressSpace::Local);
        for wrong in [
            &["--web-client"][..],
            &["--web-client", "0"],
            &["--web-client", "000102030405060708090a0b0c0d0e"],
            &["--web-client", "000102030405060708090a0b0c0d0e0f00"],
            &["--web-client", "000102030405060708090a0b0c0d0e0g"],
            &["--web-client", "+00102030405060708090a0b0c0d0e0f"],
            &["--web-client", TOKEN, "--web-client", TOKEN],
            &["--web-client", TOKEN, "--page-space", "Loopback"],
            &["--web-client", TOKEN, "--page-space", "file"],
            &["--web-client", TOKEN, "--page-space", "local", "--page-space", "local"],
            &["--page-space", "local"],
        ] {
            let mut arguments = vec!["https://a.example/home/"];
            arguments.extend_from_slice(wrong);
            assert!(read(&arguments).is_err(), "{wrong:?}");
        }
        assert!(read(&["https://a.example/", "--web-client", TOKEN, "--snapshot", "100", "3F7F"]).is_err());
        assert!(read(&["https://a.example/", "--snapshot", "100", "3F7F", "--web-client", TOKEN]).is_err());
    }

    /// REQ-6884: `--snapshot <PPP> <SSSS>` is read strictly: three
    /// hexadecimal capitals of a display page and four of a sub-code, 3F7F
    /// the page as a whole, once.
    #[test]
    fn the_snapshot_arguments_are_read_strictly() {
        assert!(read(&["https://a.example/"]).unwrap().snapshot.is_none());
        let given = read(&["https://a.example/", "--snapshot", "100", "3F7F", "--allow-local-ips=10.0.0.2"]).unwrap();
        assert_eq!(given.snapshot, Some((0x100, 0x3F7F)));
        assert_eq!(read(&["https://a.example/", "--snapshot", "899", "0001"]).unwrap().snapshot, Some((0x899, 1)));
        for wrong in [
            ["100", "3f7f"],
            ["10", "0000"],
            ["1000", "0000"],
            ["0FF", "0000"],
            ["9AA", "0000"],
            ["1FF", "0000"],
            ["100", "000"],
            ["100", "4000"],
            ["100", "3F80"],
            ["100", "+001"],
            ["100", "00 1"],
        ] {
            assert!(read(&["https://a.example/", "--snapshot", wrong[0], wrong[1]]).is_err(), "{wrong:?}");
        }
        assert!(read(&["https://a.example/", "--snapshot", "100"]).is_err(), "a page needs its sub-code");
        assert!(read(&["https://a.example/", "--snapshot", "100", "0000", "--snapshot", "101", "0000"]).is_err(), "once");
    }

    /// DEC-7466 item 2: the local access list comes as one argument, once,
    /// read as the trusted core wrote it; the old switch is no argument,
    /// and a list that is wrong stops the fetcher.
    #[test]
    fn the_local_access_list_is_one_argument_given_once() {
        let given = read(&["https://a.example/", "--allow-local-ips=localhost,192.168.1.0/24"]).unwrap();
        assert_eq!(given.local, Some(LocalAccess::parse(["localhost,192.168.1.0/24"]).unwrap()));
        assert_eq!(read(&["https://a.example/", "--allow-local-ips=all"]).unwrap().local, Some(LocalAccess::parse(["all"]).unwrap()));
        for wrong in [
            &["--allow-local", "10.0.0.2"][..],
            &["--allow-local-ips", "10.0.0.2"],
            &["--allow-local-ips="],
            &["--allow-local-ips=nas.lan"],
            &["--allow-local-ips=8.8.8.8"],
            &["--allow-local-ips=all", "--allow-local-ips=all"],
        ] {
            let mut arguments = vec!["https://a.example/"];
            arguments.extend_from_slice(wrong);
            assert!(read(&arguments).is_err(), "{wrong:?}");
        }
    }
}
