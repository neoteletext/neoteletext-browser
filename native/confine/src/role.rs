//! What a helper is for, and how it reports what confines it.

use std::ffi::OsStr;
use std::fmt;

/// The most memory the operating system lets a script host's process hold
/// (`script-api.md` section 10.6, `SCRIPT_PROCESS_MEMORY_BYTES`): 256 MiB,
/// the 64 MiB of the WebAssembly memory a container may grow to, the
/// host's state (`MAX_HOST_STATE_BYTES`, 64 MiB), the scripts' stack and
/// the interpreter's compiled module and the process's own room beside
/// (DEC-8338 item 4; it was 128 MiB). The script library names the same
/// figure, and the script-host program asserts that the two agree.
pub const SCRIPT_MEMORY_BYTES: usize = 256 * 1024 * 1024;

/// The most memory the operating system lets a channel's decoder hold
/// (security review of 3 December 2026, P10-2; TODO-7601): 512 MiB. What
/// an honest channel's decoder holds is bounded by its own limits: a page
/// store of at most `MAX_STORE_PAGES` sub-pages, the ReGIS and NAPLPS
/// sub-pages of 960 by 540 kept within 128 MiB and 64 MiB of what they
/// hold (the decoder's `MAX_REGIS_KEPT_BYTES` and `MAX_NAPLPS_KEPT_BYTES`,
/// TODO-7754 step 8, which the decoder asserts within half of this
/// figure with the kept picture source), 32 MiB
/// of kept picture source a tab, sheets of 64 KiB, and the receiver's
/// instruments; the figure leaves room over those. Measured on macOS (6
/// December 2026, `sandboxing.md` section 15): a full page store of 4,096
/// sub-pages peaked at a footprint of 20.2 MiB; not yet measured on
/// Linux (TODO-7601 common step 3).
pub const DECODER_MEMORY_BYTES: usize = 512 * 1024 * 1024;

/// The most memory the operating system lets a decoder started to convert
/// a picture the viewer chose (`--picture`) hold: 1 GiB, the 512 MiB the
/// image library may allocate to decode one picture
/// (`neoteletext-picture`'s `MAX_DECODE_BYTES`) and as much again for the
/// picture converted from it. Measured on macOS (6 December 2026): a
/// 73-megapixel JPEG converted peaked at a footprint of 436.5 MiB.
pub const DECODER_PICTURE_MEMORY_BYTES: usize = 1024 * 1024 * 1024;

/// The most memory the operating system lets a partition's web client
/// hold (security review of 3 December 2026, P08-1; TODO-7601): 512 MiB,
/// twice what the web client holds of request bodies at most
/// (`fetcher`'s `MAX_HELD_BODY_BYTES`, about 256 MiB), which leaves the other
/// half for its connections, its jar and the answers it is passing on.
/// Measured on macOS (6 December 2026): the Hackaday channel's pages
/// fetching through it peaked at a footprint of 5.9 MiB; not yet
/// measured on Linux (TODO-7601 common step 3).
pub const WEB_CLIENT_MEMORY_BYTES: usize = 512 * 1024 * 1024;

/// The most memory the operating system lets a fetcher, the phone
/// keyboard helper or the sound helper hold (TODO-8326, DEC-8322): 4 GiB,
/// the data limit the reference model gives its network and audio
/// services (`sandboxing.md` section 9.14). Neither holds a channel's
/// pages or pictures; the figure bounds what a fault could make them hold,
/// far above what they use.
pub const SERVICE_MEMORY_BYTES: usize = 4 * 1024 * 1024 * 1024;

/// The argument that starts the fetcher program as a partition's web
/// client (the browser's DEC-7268): its memory is limited by its mode,
/// not by a role of its own, which would need the owner's approval
/// (TODO-7601 common step 2, the second form).
pub const WEB_CLIENT_ARGUMENT: &str = "--web-client";

/// The argument that starts a decoder to convert a picture the viewer
/// chose.
pub const PICTURE_ARGUMENT: &str = "--picture";

/// What a helper is for, which is all it may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A decoder: its pipes and nothing else, and the operating system's
    /// limit of [`DECODER_MEMORY_BYTES`] on its memory
    /// ([`DECODER_PICTURE_MEMORY_BYTES`] started with
    /// [`PICTURE_ARGUMENT`]).
    Decoder,
    /// A script host (`script-api.md` section 11.1, DEC-7266): a
    /// decoder's confinement, its pipes and nothing else, and the
    /// operating system's limit of [`SCRIPT_MEMORY_BYTES`] on its memory;
    /// and beyond a decoder's, no memory made executable from its start,
    /// since the script engine's compiled code is in its own program
    /// (DEC-7699 item 1, TODO-7703). A role of its own, so that the two
    /// differ only by a recorded decision.
    Script,
    /// The fetcher program (a channel's fetcher, a partition's web client,
    /// a snapshot fetch) and the phone keyboard: no network of its own on any platform, only the
    /// sockets the broker connects and hands it on its connector channel
    /// (DEC-7469, DEC-7502), and nothing else. Started as a web client
    /// ([`WEB_CLIENT_ARGUMENT`]), the operating system's limit of
    /// [`WEB_CLIENT_MEMORY_BYTES`] on its memory.
    Network,
    /// The interface: the window system, fonts, text input, the
    /// pasteboard and the Dock; no network, no sound (decision 55).
    Interface,
    /// The trusted core: its settings folder and nothing else; no
    /// network, no programs (decision 56).
    Core,
    /// The sound helper: the sound output and nothing else (decision 55).
    Sound,
    /// The sound helper's instrument process (DEC-7605): it parses and
    /// renders a page's local sounds, their bank images, setup blocks and
    /// MIDI messages, and holds no sound socket. Exactly a decoder's
    /// confinement, its pipes and nothing else, in a role of its own as
    /// the script host's is, so that the two differ only by a recorded
    /// decision and nothing a decoder's container is ever granted reaches
    /// it.
    Instruments,
    /// The updater (`installation-and-updates.md` section 8.1): its staging
    /// folder written, and as the fetcher program no network of its own,
    /// only the sockets the broker connects to its pinned host, or the
    /// user's proxy for it, and hands it (DEC-7502).
    Updater,
}

impl Role {
    /// The bound on the memory of a helper of this role started with
    /// `arguments`, in force before it reads anything; `None` for a role
    /// not bounded. A property of the role and its mode (TODO-7601 common
    /// step 1), so that every platform applies the same figure: the
    /// script host's, a decoder's by its mode, and the fetcher program's
    /// only as a web client. Linux holds it as `RLIMIT_DATA`, which the
    /// helper sets on itself; Windows as its job object's limit; macOS,
    /// which refuses such a limit, by the broker reading the helper's
    /// footprint from outside (DEC-7828).
    #[must_use]
    pub fn memory_limit<A: AsRef<OsStr>>(self, arguments: &[A]) -> Option<usize> {
        let given = |flag: &str| arguments.iter().any(|argument| argument.as_ref() == OsStr::new(flag));
        match self {
            Self::Script => Some(SCRIPT_MEMORY_BYTES),
            Self::Decoder if given(PICTURE_ARGUMENT) => Some(DECODER_PICTURE_MEMORY_BYTES),
            // The instrument process has a decoder's confinement exactly
            // (DEC-7605), its limit too: what it holds, at most
            // `instruments::MAX_INSTRUMENTS` bounded starts and its effects, asserted
            // there to fit in half of it, is far below (DEC-7773 item 2).
            Self::Decoder | Self::Instruments => Some(DECODER_MEMORY_BYTES),
            Self::Network if given(WEB_CLIENT_ARGUMENT) => Some(WEB_CLIENT_MEMORY_BYTES),
            Self::Network | Self::Sound => Some(SERVICE_MEMORY_BYTES),
            Self::Interface | Self::Core | Self::Updater => None,
        }
    }

    /// Whether the broker connects for it: it has a connector channel and
    /// no network of its own (DEC-7502 item 1).
    #[must_use]
    pub fn is_connected_by_the_broker(self) -> bool {
        matches!(self, Self::Network | Self::Updater)
    }

    /// Whether it has a channel of its own to the broker: the interface,
    /// which declares on it what the viewer chose (DEC-1551 item 3), and
    /// the sound helper, which is handed its instrument process's pipes on
    /// it (DEC-7605). The trusted core never sees either.
    #[must_use]
    pub fn has_broker_channel(self) -> bool {
        matches!(self, Self::Interface | Self::Sound)
    }

    /// The helper's name in what it reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Decoder => "decoder",
            Self::Script => "script host",
            Self::Network => "fetcher",
            Self::Interface => "interface",
            Self::Core => "trusted core",
            Self::Sound => "sound",
            Self::Instruments => "instruments",
            Self::Updater => "updater",
        }
    }
}

/// What confines a process, as it reports it: every layer its role names,
/// since a process with fewer is not started (decision 58).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The layers in force, in words ("seccomp", "Landlock").
    pub layers: Vec<String>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.layers.join(", "))
    }
}
