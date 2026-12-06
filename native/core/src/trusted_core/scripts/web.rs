//! The relay between a script host and its partition's web client
//! (`script-api.md` sections 2 and 11.3; DEC-7268, DEC-7317 items 4 and
//! 5, DEC-7333 item 1): a script's requests leave its script host in the
//! host form, and the trusted core passes each on to the one web-client
//! process of the channel's partition in the client form, after the
//! tab's number and, for a `Start`, with the partition's token, reading
//! no payload (`protocol::web::relay_to_client`). Answers come back the
//! same way (`protocol::web::relay_from_client`); the web client's own
//! `Confined` and `Jar` are the trusted core's and never reach a script
//! host.
//!
//! **What is here, and what is the web client's trusted side still to
//! build (TODO-7325).** Here: one process for each partition, started
//! when a script host of it first asks, told its channel and its token
//! by its arguments; at most [`MAX_WEB_CLIENTS`]; each script host a tab
//! of its own in it; the tab's closing; the relay both ways; and the end
//! of every script host of a web client that ends or breaks its
//! protocol. Not here, each listed in TODO-7325: the jar kept, sealed
//! and given back (`Jar` pieces are taken and dropped, so cookies last
//! as long as their process); ending the least recently used process to
//! make room, in place of refusing; a private window's own partition (a
//! partition is a channel's address and whether its tab is private, as a
//! fetcher process's is); the address space a page was loaded from
//! (every web client is started as for a public page, the strictest);
//! the permission prompt and the viewer's controls.

use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use confine::broker::{Broker, Helper};
use neoteletext::outbox::Outbox;
use neoteletext::script_network::{Tabs, request_for_client};
use protocol::console::Level;
use protocol::decoder::ToDecoder;
use protocol::decoder::script::ScriptOrder;
use protocol::script::FailReason;
use protocol::script::relay::Relayed;
use protocol::web::{
    AddressSpace, FILE_PAGE_IDENTITY, FILE_PAGE_SPACE, FromClientFrame, FromWebClient, MAX_WEB_CLIENTS, PARTITION_TOKEN_BYTES, PartitionToken, ToWebClient,
    relay_from_client, write_to_client,
};
use ring::rand::SecureRandom as _;

use super::super::processes::{end, relay};
use super::super::{Core, Event};

/// How long a web client whose last tab closed has to send what the tab
/// last asked before it is killed: a fetcher's own wait.
const END_WAIT: std::time::Duration = protocol::fetcher::FETCHER_END_WAIT;

/// What decides which web client serves a channel's scripts: everything
/// the process is started with but its token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Partition {
    /// The channel's address, which is its identity.
    channel: String,
    /// The tab is private: the private jar's.
    private: bool,
    /// Where it may connect: the local addresses allowed and the proxy.
    reach: Vec<String>,
    /// For a page opened from disk, the channel it is: no two such pages
    /// share a web client, as no two are of one origin (DEC-7315 version
    /// 2; TODO-7395 step 1).
    pub(super) file: Option<u32>,
}

/// One partition's web client.
struct WebClient {
    partition: Partition,
    child: Helper,
    input: Outbox,
    token: PartitionToken,
    /// Which web client this is: its events carry it.
    generation: u64,
    /// The script hosts it serves, each a tab of its own.
    tabs: Tabs,
    /// The channels whose scripts' streams it fetches, each by a tab of
    /// its own that no script host writes to: the trusted core's own
    /// requests (DEC-7649 item 2), numbered from the same count as the
    /// script hosts' tabs so that no two tabs share a number.
    sound_tabs: std::collections::BTreeMap<u32, u32>,
    /// It has said it is confined.
    heard: bool,
}

/// Every partition's web client.
#[derive(Default)]
pub(super) struct WebClients {
    clients: Vec<WebClient>,
}

impl WebClients {
    /// The web client that serves `channel` and the channel's tab in it.
    /// Whether a web client serves `channel`'s scripts in a tab of its own.
    #[cfg(all(test, unix))]
    pub(super) fn serves(&mut self, channel: u32) -> bool {
        self.place(channel).is_some()
    }

    fn place(&mut self, channel: u32) -> Option<(&mut WebClient, u32)> {
        self.clients.iter_mut().find_map(|client| {
            let tab = client.tabs.of(channel)?;
            Some((client, tab))
        })
    }

    /// Ends every web client at once.
    pub(super) fn end_all(&mut self) {
        for mut client in std::mem::take(&mut self.clients) {
            drop(client.input);
            drop(client.child.stdin.take());
            super::end_aside(client.child);
        }
    }
}

/// The token as the web client's argument writes it: its bytes in
/// hexadecimal (DEC-7333 item 1).
fn token_argument(token: &PartitionToken) -> String {
    use std::fmt::Write as _;
    token.bytes().iter().fold(String::with_capacity(2 * PARTITION_TOKEN_BYTES), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Starts the web client of `partition`, whose messages arrive as events.
fn start_client(broker: &Arc<Broker>, partition: Partition, generation: u64, events: Sender<Event>) -> Result<WebClient, String> {
    let mut bytes = [0_u8; PARTITION_TOKEN_BYTES];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| String::from("the system gave no random bytes for a partition's token"))?;
    let token = PartitionToken::new(bytes);
    let mut arguments = vec![partition.channel.clone(), String::from("--web-client"), token_argument(&token)];
    arguments.extend(partition.reach.iter().cloned());
    // Nothing on this computer or the local network is reached without
    // `--allow-local-ips` (DEC-7466), so without it no web client's sandbox
    // reaches them, a page opened from disk's no more than any other's.
    let local_network = arguments.iter().any(|argument| argument.starts_with(protocol::local_access::FLAG));
    // No UDP: a web client shares no HTTP/3 connection (REQ-6981 is a
    // channel fetcher's).
    let mut child = broker.spawn_fetcher(&arguments, local_network, None).map_err(|error| format!("cannot start the web client: {error}"))?;
    eprintln!("neoteletext: the web client started confined: {}", child.report);
    let output = child.stdout.take().ok_or("the web client has no output")?;
    let input = Outbox::new(child.stdin.take().ok_or("the web client has no input")?);
    relay(output, relay_from_client, events, move |frame| Event::WebClientSaid(generation, frame), move |end| Event::WebClientEnded(generation, end));
    Ok(WebClient { partition, child, input, token, generation, tabs: Tabs::default(), sound_tabs: std::collections::BTreeMap::new(), heard: false })
}

/// The address space a web channel at `address` was loaded from, as far
/// as its address says it (TODO-7316 item 6, built the cheap way by
/// DEC-7466 version 4, point 2): a host written as an IP address is that
/// address's space by DEC-7315 item 5's list, `localhost` and a name under
/// it are this computer's, and any other name is public, which is
/// stricter for a channel at a local name, whose scripts' requests to
/// this computer or the local network then need the viewer's permission
/// even with the flag. The trusted core's word, never a page's.
pub(super) fn channel_space(address: &str) -> AddressSpace {
    /// The name of this computer (RFC 6761 section 6.3).
    const LOCALHOST: &str = "localhost";
    let Ok(url) = neoteletext_web::url::Url::parse(address) else { return AddressSpace::Public };
    if let Some(ip) = url.ip() {
        let ip = match ip {
            neoteletext_web::url::IpAddress::V4(octets) => std::net::IpAddr::from(octets),
            neoteletext_web::url::IpAddress::V6(segments) => std::net::IpAddr::from(segments),
        };
        return protocol::local_access::space_of(ip);
    }
    let host = url.host_text().trim_end_matches('.');
    if host.eq_ignore_ascii_case(LOCALHOST) || host.rsplit('.').next().is_some_and(|last| last.eq_ignore_ascii_case(LOCALHOST)) {
        AddressSpace::Loopback
    } else {
        AddressSpace::Public
    }
}

impl Core {
    /// The partition of `channel`: its web address, its tab's jar and the
    /// address space it was loaded from ([`channel_space`]). A page opened
    /// from disk has a partition of its own, with no address but the
    /// origin `null` (DEC-7315 item 3), and the public address space
    /// (DEC-7315 version 3 item 4, [`FILE_PAGE_SPACE`]).
    pub(super) fn partition_of(&self, channel: u32) -> Option<Partition> {
        let tab = self.session.all_tabs().find(|tab| tab.channel.id == channel)?;
        let mut reach = self.reach().web_client_arguments();
        let Some(address) = tab.channel.web.clone() else {
            reach.extend([String::from("--page-space"), String::from(FILE_PAGE_SPACE.name())]);
            return Some(Partition { channel: String::from(FILE_PAGE_IDENTITY), private: tab.private, reach, file: Some(channel) });
        };
        reach.extend([String::from("--page-space"), String::from(channel_space(&address).name())]);
        Some(Partition { channel: address, private: tab.private, reach, file: None })
    }

    /// Passes a script host's request to its partition's web client,
    /// which is started when there is none.
    ///
    /// # Errors
    /// When the channel has no partition, no web client can be started
    /// for it, or the request is one a script host may not write: the
    /// caller ends the script host.
    pub(super) fn relay_request(&mut self, channel: u32, request: Relayed) -> Result<(), String> {
        if self.scripts.web.place(channel).is_none() {
            let serving = self.web_client_for(channel)?;
            let client = self.scripts.web.clients.get_mut(serving).ok_or("no web client")?;
            client.tabs.open(channel);
        }
        let (client, tab) = self.scripts.web.place(channel).ok_or("no web client")?;
        let out = request_for_client(tab, &client.token, request)?;
        // A web client that has stopped reading ends as its reader finds.
        let _ = client.input.write_all(&out).and_then(|()| client.input.flush());
        Ok(())
    }

    /// The web client of `channel`'s partition, started when there is none.
    fn web_client_for(&mut self, channel: u32) -> Result<usize, String> {
        {
            let partition = self.partition_of(channel).ok_or("the channel has no network for its scripts")?;
            let serving = self.scripts.web.clients.iter().position(|client| client.partition == partition);
            let serving = if let Some(serving) = serving {
                serving
            } else {
                if self.scripts.web.clients.len() >= MAX_WEB_CLIENTS {
                    return Err(String::from("MAX_WEB_CLIENTS: as many web clients run as the browser allows, so this channel's scripts have no network"));
                }
                self.generation = self.generation.wrapping_add(1);
                let client = start_client(self.broker()?, partition, self.generation, self.events.clone())?;
                self.note(Level::Info, Some(channel), &format!("web client: confined: {}", client.child.report));
                self.scripts.web.clients.push(client);
                self.scripts.web.clients.len().saturating_sub(1)
            };
            Ok(serving)
        }
    }

    /// Writes the trusted core's own request `message` for `channel`'s
    /// scripts' stream to the partition's web client, in the channel's
    /// sound tab, which is opened when there is none.
    ///
    /// # Errors
    /// When no web client can serve the channel.
    pub(super) fn sound_request(&mut self, channel: u32, message: &ToWebClient) -> Result<(), String> {
        let found = self.scripts.web.clients.iter().position(|client| client.sound_tabs.values().any(|served| *served == channel));
        let serving = if let Some(serving) = found {
            serving
        } else {
            let serving = self.web_client_for(channel)?;
            let client = self.scripts.web.clients.get_mut(serving).ok_or("no web client")?;
            let tab = client.tabs.open(channel);
            client.tabs.close(tab);
            client.sound_tabs.insert(tab, channel);
            serving
        };
        let client = self.scripts.web.clients.get_mut(serving).ok_or("no web client")?;
        let tab = client.sound_tabs.iter().find(|(_, served)| **served == channel).map(|(tab, _)| *tab).ok_or("no sound tab")?;
        write_to_client(&mut client.input, tab, &client.token, message).map_err(|error| format!("the stream's request was refused: {error}"))?;
        let _ = client.input.flush();
        Ok(())
    }

    /// `channel`'s script host has gone: its tab in its web client
    /// closes, and a web client with no tab left is ended.
    pub(super) fn web_tab_closes(&mut self, channel: u32) {
        self.sound_tab_closes(channel);
        let Some((client, tab)) = self.scripts.web.place(channel) else { return };
        let _ =
            write_to_client(&mut client.input, tab, &client.token, &ToWebClient::TabCloses).map_err(std::io::Error::other).and_then(|()| client.input.flush());
        client.tabs.close(tab);
        self.web_client_idle();
    }

    /// `channel`'s scripts' stream tab closes, with its requests.
    fn sound_tab_closes(&mut self, channel: u32) {
        for client in &mut self.scripts.web.clients {
            let tabs: Vec<u32> = client.sound_tabs.iter().filter(|(_, served)| **served == channel).map(|(tab, _)| *tab).collect();
            for tab in tabs {
                let _ = write_to_client(&mut client.input, tab, &client.token, &ToWebClient::TabCloses)
                    .map_err(std::io::Error::other)
                    .and_then(|()| client.input.flush());
                client.sound_tabs.remove(&tab);
            }
        }
        self.web_client_idle();
    }

    /// Ends a web client that serves no tab any more.
    fn web_client_idle(&mut self) {
        let Some(at) = self.scripts.web.clients.iter().position(|client| client.tabs.is_empty() && client.sound_tabs.is_empty()) else { return };
        let mut client = self.scripts.web.clients.swap_remove(at);
        drop(client.input);
        drop(client.child.stdin.take());
        std::thread::spawn(move || {
            std::thread::sleep(END_WAIT);
            end(&mut client.child);
        });
    }

    /// A web client wrote a message: an answer for one of its script
    /// hosts, passed on unread, or its own word to the trusted core.
    pub(in super::super) fn web_client_said(&mut self, generation: u64, said: FromClientFrame) {
        let Some(client) = self.scripts.web.clients.iter_mut().find(|client| client.generation == generation) else { return };
        match said {
            FromClientFrame::Core(FromWebClient::Confined) => client.heard = true,
            // The partition's jar as it changed: kept, sealed and given
            // back by the web client's trusted side (TODO-7325 item 3).
            // Until that is built it is taken and dropped, and never
            // relayed.
            FromClientFrame::Core(_) => {}
            FromClientFrame::LocalAccess { tab, record } => {
                // A record of a tab the client was never given is dropped.
                let Some(channel) = client.tabs.channel(tab) else { return };
                self.local_access_told(channel, &record);
            }
            FromClientFrame::Answer { tab, frame } if client.sound_tabs.contains_key(&tab) => {
                let channel = client.sound_tabs.get(&tab).copied().unwrap_or_default();
                // An answer the reader refuses is dropped: the request
                // then never ends, and the decoder's stream waits.
                if let Ok(Some(answer)) = protocol::web::read_answer(&mut frame.as_slice()) {
                    self.stream_answered(channel, answer);
                }
            }
            FromClientFrame::Answer { tab, frame } => {
                // An answer for a tab that has closed has no one to hear it.
                let Some(channel) = client.tabs.channel(tab) else { return };
                let Some(host) = self.scripts.hosts.get_mut(&channel) else { return };
                if host.input.write_all(&frame).and_then(|()| host.input.flush()).is_err() {
                    self.stop_scripts(channel, FailReason::Link, "the script host stopped reading and was ended");
                    return;
                }
                // The script host keeps the answer for its next step, which
                // only the decoder asks: it is told one is owed (DEC-7939).
                self.tell(channel, ToDecoder::Script(ScriptOrder::NetworkAnswered));
            }
        }
    }

    /// A web client ended or broke its protocol. It may be compromised,
    /// and its script hosts wait on answers that will not come: each is
    /// ended and its scripts stopped until its channel is reloaded.
    pub(in super::super) fn web_client_ended(&mut self, generation: u64, reason: Option<String>) {
        let Some(at) = self.scripts.web.clients.iter().position(|client| client.generation == generation) else { return };
        let mut client = self.scripts.web.clients.swap_remove(at);
        let heard = client.heard;
        drop(client.input);
        drop(client.child.stdin.take());
        super::end_aside(client.child);
        let why = reason.map_or_else(
            || String::from("the channel's web client ended"),
            |reason| format!("the channel's web client wrote what it may not and was ended: {reason}"),
        );
        if !heard {
            self.updates.helper_failed("the web client stopped before it said it was confined");
        }
        for channel in client.tabs.channels().collect::<Vec<_>>() {
            self.stop_scripts(channel, FailReason::Link, &why);
        }
        for channel in client.sound_tabs.values().copied().collect::<Vec<_>>() {
            self.streams_failed(channel);
        }
    }
}
