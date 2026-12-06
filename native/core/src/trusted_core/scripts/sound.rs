//! The sound files and stream files a channel's decoder asks for its
//! scripts, and the fetcher's answers (the script API's specification
//! version 2, section 12.5 items 4 and 5; DEC-7649, TODO-7650).
//!
//! The trusted core relays by kind and never reads a file's bytes. It
//! holds three things itself:
//! - a sound file's or a stream file's name reaches the fetcher only when
//!   the engine's one rule says the file of that name in the channel's own
//!   folder may be loaded (`sounds::may_load`, P9), as a script's does;
//! - it counts each channel's loads and stream opens a second (section
//!   10.5), a second line behind the decoder, which is the authority: a
//!   request past the rate is answered as failed and never sent;
//! - a file opened from disk has no sound files yet: its requests are
//!   answered as failed.

use std::time::{Duration, Instant};

use protocol::console::Level;
use protocol::decoder::ToDecoder;
use protocol::decoder::script::ScriptOrder;
use protocol::fetcher::ToFetcher;
use protocol::script::sound::{FetchFailure, MAX_SOUND_LOADS_PER_SECOND, MAX_STREAM_REQUESTS_PER_SECOND, SoundAnswer, SoundAsk};

use super::super::Core;

/// The window the rates are counted over.
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// One channel's sound requests in the current second.
#[derive(Clone, Copy, Debug)]
pub(super) struct Counted {
    since: Instant,
    loads: u32,
    opens: u32,
}

impl Core {
    /// `channel`'s decoder asks for a sound file or a stream file of its
    /// scripts, or feeds or closes a stream's request.
    pub(super) fn script_sound(&mut self, channel: u32, ask: SoundAsk) {
        let name = match ask {
            SoundAsk::Wanted { name, .. } | SoundAsk::StreamOpen { name, .. } => Some(name),
            SoundAsk::StreamMore { .. } | SoundAsk::StreamClose { .. } => None,
        };
        if let Some(name) = name {
            let refusal = if !self.sound_in_rate(channel, &ask) {
                Some("the channel asked for sound files or streams faster than its rate")
            } else if !self.sound_in_folder(channel, name) {
                Some("a script named a sound file that is not in its channel's own folder, or its channel is a file opened from disk")
            } else {
                None
            };
            if let Some(why) = refusal {
                self.log(Level::Warning, Some(channel), &format!("the sound file {} was not fetched: {why}", name.as_str()));
                let answer = match ask {
                    SoundAsk::Wanted { load, .. } => SoundAnswer::Failed { load, reason: FetchFailure::Refused },
                    SoundAsk::StreamOpen { stream, request, .. } | SoundAsk::StreamMore { stream, request, .. } | SoundAsk::StreamClose { stream, request } => {
                        SoundAnswer::StreamFailed { stream, request, reason: FetchFailure::Refused }
                    }
                };
                return self.tell(channel, ToDecoder::Script(ScriptOrder::Sound(answer)));
            }
        }
        self.tell_fetcher(channel, &ToFetcher::Sound(ask));
    }

    /// What `channel`'s fetcher answered: passed to its decoder unread.
    pub(super) fn script_sound_answered(&mut self, channel: u32, answer: SoundAnswer) {
        self.tell(channel, ToDecoder::Script(ScriptOrder::Sound(answer)));
    }

    /// Counts a load or a stream open of `channel` against its second's
    /// rate; feeding and closing are not counted.
    fn sound_in_rate(&mut self, channel: u32, ask: &SoundAsk) -> bool {
        let now = Instant::now();
        let counted = self.scripts.sound_rates.entry(channel).or_insert(Counted { since: now, loads: 0, opens: 0 });
        if now.saturating_duration_since(counted.since) >= RATE_WINDOW {
            *counted = Counted { since: now, loads: 0, opens: 0 };
        }
        let (count, most) = match ask {
            SoundAsk::Wanted { .. } => (&mut counted.loads, MAX_SOUND_LOADS_PER_SECOND),
            // A stream's first request may be followed at once by a ranged
            // one at the place asked for: the two are the one open
            // (section 12.8), so each open may take two requests.
            SoundAsk::StreamOpen { .. } => (&mut counted.opens, MAX_STREAM_REQUESTS_PER_SECOND.saturating_mul(2)),
            SoundAsk::StreamMore { .. } | SoundAsk::StreamClose { .. } => return true,
        };
        *count = count.saturating_add(1);
        *count <= most
    }

    /// Whether `name` is a file the channel's own folder may give
    /// (`sounds::may_load`, P9): never for a channel with no folder on the
    /// web.
    fn sound_in_folder(&self, channel: u32, name: neoteletext_core::types::SoundName) -> bool {
        let Some(web) = self.session.all_tabs().find(|tab| tab.channel.id == channel).and_then(|tab| tab.channel.web.clone()) else { return false };
        neoteletext_web::url::Url::parse(&web).is_ok_and(|folder| {
            neoteletext_web::sounds::sound_url(&folder, name).is_ok_and(|address| neoteletext_web::sounds::may_load(&folder, name, &address))
        })
    }
}
