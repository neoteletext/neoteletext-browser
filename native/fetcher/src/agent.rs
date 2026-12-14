//! What the fetcher gives the engine's agent of its own: randomness, the
//! product it names itself as, and the links of the channel's descriptor
//! passed on.

#[cfg(feature = "links")]
use neoteletext_web::agent::UserAgent;
use protocol::fetcher::FromFetcher;

/// Randomness for the agent: each WebSocket frame's masking key, drawn
/// afresh from the operating system's cryptographic random source, as
/// RFC 6455 section 5.3 requires ("derived from a strong source of
/// entropy"), so that no page or program can predict the masked bytes
/// (TODO-6472). It holds no state of its own: nothing in the process
/// predicts the next mask.
pub(crate) struct Random(ring::rand::SystemRandom);

impl Random {
    /// The system's random source.
    pub(crate) fn new() -> Self {
        Self(ring::rand::SystemRandom::new())
    }
}

impl neoteletext_web::port::RandomSource for Random {
    fn fill(&mut self, bytes: &mut [u8]) {
        use ring::rand::SecureRandom as _;
        // A fetcher that cannot draw random bytes cannot mask safely: it
        // ends, which the trusted core reports, rather than send a frame
        // with a mask anyone could predict.
        if self.0.fill(bytes).is_err() {
            eprintln!("neoteletext-fetcher: the system's random source failed; no frame is sent with a predictable mask");
            std::process::abort();
        }
    }
}

/// The browser as it names itself to channels, as browsers should have
/// (requirement 5.14, the engine's REQ-WEB-031): `NeoTeletext/0.1
/// (macOS)`, its own product, so the engine is not named again.
pub(crate) fn product() -> Option<neoteletext_web::user_agent::Product> {
    neoteletext_web::user_agent::os_family().map(|family| neoteletext_web::user_agent::Product {
        name: "NeoTeletext",
        version: env!("CARGO_PKG_VERSION"),
        family,
        engine_own: true,
    })
}

/// The aliases and named services of the open channel's descriptor, as
/// written: untrusted, for the trusted core to parse. Aliases of numbers
/// that are not display pages are left out.
#[cfg(feature = "links")]
pub(crate) fn descriptor_links(agent: &UserAgent<'_, Random>) -> Option<FromFetcher> {
    use protocol::links::{Alias, MAX_ALIASES, MAX_SERVICES, Service};
    let descriptor = agent.descriptor()?;
    let aliases: Vec<Alias> = descriptor
        .aliases()
        .filter(|alias| interface_core::channel::page_index(alias.page.mpp()).is_some())
        .map(|alias| Alias { page: alias.page.mpp(), target: descriptor.alias_target(alias).to_owned() })
        .take(MAX_ALIASES)
        .collect();
    let services: Vec<Service> = descriptor
        .services()
        .map(|service| Service { name: service.short_name.as_str().to_owned(), address: descriptor.service_address(service).to_owned() })
        .take(MAX_SERVICES)
        .collect();
    (!aliases.is_empty() || !services.is_empty()).then_some(FromFetcher::Links { aliases, services })
}

/// The lines a channel file has besides its aliases and linked services:
/// its address, name, initial page, region, refresh interval, push
/// address, channel script and page scripts.
const CHANNEL_FILE_FIXED_LINES: usize = 8;
// Every line of the most a channel file can say fits the message's bound.
const _: () = assert!(
    CHANNEL_FILE_FIXED_LINES + neoteletext_web::descriptor::MAX_ALIASES + neoteletext_web::consts::MAX_LINKED_SERVICES
        <= protocol::source::MAX_CHANNEL_FILE_LINES
);

/// The open channel's `channel.ttx` as the engine's descriptor reader read
/// it, one member a line, for the developer console's Source tab
/// (REQ-8166): untrusted, for the trusted core to clean. None when the
/// descriptor is not a channel's.
pub(crate) fn channel_file_lines(descriptor: &neoteletext_web::descriptor::Descriptor) -> Option<FromFetcher> {
    if !descriptor.is_channel() {
        return None;
    }
    let or_none = |value: Option<String>| value.unwrap_or_else(|| "none".to_owned());
    let scripts = descriptor.scripts();
    let mut lines = vec![
        format!("address {}", descriptor.address().as_str()),
        format!("name {}", descriptor.name.as_str()),
        format!("initial_page {:03X}", descriptor.initial_page.mpp()),
        format!("region {}", or_none(descriptor.region.map(|region| region.to_string()))),
        format!("refresh {}", or_none(descriptor.refresh_seconds.map(|seconds| format!("{seconds} seconds")))),
        format!("push {}", or_none(descriptor.push().map(|push| push.as_str().to_owned()))),
        format!("scripts.channel {}", or_none(scripts.channel.map(|name| name.as_str().to_owned()))),
        format!("scripts.pages {} entries", scripts.pages),
    ];
    debug_assert_eq!(lines.len(), CHANNEL_FILE_FIXED_LINES);
    lines.extend(descriptor.aliases().map(|alias| format!("alias {:03X} {}", alias.page.mpp(), descriptor.alias_target(alias))));
    lines.extend(descriptor.services().map(|service| {
        format!("linked_service {} \"{}\" {}", service.short_name.as_str(), service.display_name.as_str(), descriptor.service_address(service))
    }));
    lines.truncate(protocol::source::MAX_CHANNEL_FILE_LINES);
    Some(FromFetcher::ChannelFile(lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TODO-6472, RFC 6455 section 5.3: the masks come from the system's
    /// cryptographic source and from nothing the process keeps. Before,
    /// they were a hash of a counter under the process's `RandomState`
    /// keys, so the source held a key and a counter (24 bytes) from which
    /// every later mask followed; it fails here, both by its type and by
    /// its size.
    #[test]
    fn masks_come_from_the_systems_random_source_alone() {
        use neoteletext_web::port::RandomSource as _;
        let Random(system) = Random::new();
        let _: ring::rand::SystemRandom = system;
        assert_eq!(size_of::<Random>(), 0, "no key or counter kept in the process");
        let mut random = Random::new();
        let masks: std::collections::BTreeSet<[u8; 4]> = (0..64)
            .map(|_| {
                let mut mask = [0_u8; 4];
                random.fill(&mut mask);
                mask
            })
            .collect();
        // 64 draws of 32 bits collide with a chance below one in a million.
        assert_eq!(masks.len(), 64, "fresh masks");
    }

    /// Requirement 5.14, the engine's REQ-WEB-031: the browser names itself
    /// `NeoTeletext/0.1 (<family>)`.
    #[test]
    fn the_user_agent_names_the_browser() {
        let product = product().expect("a desktop names its family");
        let named = neoteletext_web::user_agent::UserAgentString::new(&product).expect("a valid user agent");
        let family = neoteletext_web::user_agent::os_family().expect("a desktop names its family");
        assert_eq!(named.as_str(), format!("NeoTeletext/0.1 ({family})"));
    }

    /// REQ-8166: a channel file's lines hold each member the engine read,
    /// one a line; a service's descriptor gives none.
    #[test]
    #[allow(clippy::unwrap_used, clippy::panic, reason = "a test")]
    fn a_channel_file_is_given_as_its_members() {
        use neoteletext_web::descriptor::Descriptor;
        use neoteletext_web::url::Url;
        let base = Url::parse("https://example.org/news/channel.ttx").unwrap();
        let json = br#"{"name":"Harbour","initial_page":"101","region":2,"aliases":{"300":"https://weather.example/"},"scripts":{"channel":"channel.js","pages":{"101":"quiz.js"}}}"#;
        let descriptor = Descriptor::parse_channel(json, &base).unwrap();
        let Some(FromFetcher::ChannelFile(lines)) = channel_file_lines(&descriptor) else { panic!("no channel file lines") };
        let expected = [
            "address https://example.org/news/channel.ttx",
            "name Harbour",
            "initial_page 101",
            "region 2",
            "refresh none",
            "push none",
            "scripts.channel channel.js",
            "scripts.pages 1 entries",
            "alias 300 https://weather.example/",
        ];
        assert_eq!(lines, expected);
        let service = Descriptor::parse(br#"{"name":"A","initial_page":"100","page_template":"/{mpp}.t42"}"#, &base).unwrap();
        assert!(channel_file_lines(&service).is_none());
    }
}
