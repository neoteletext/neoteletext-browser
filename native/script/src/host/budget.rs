//! The budget report, `nt.budget()` (script-api.md section 3.7; DEC-7732
//! version 5 item 2): every entry is `{ used, limit, unit, source }`, the
//! limit `null` where the figure has no bound of its own, and `source`
//! `{ kind, reference }` tells a limit of the standard from one of a
//! NeoTeletext record, of the renderer or of the script host. The core's
//! entries are at the top level; the sound's are under `sound`, the
//! renderer's own under `renderer` and the components' under
//! `components`.
//!
//! Each entry's name, unit, group and source are one constant here, so
//! that a part of the host says only what it counts and the report cannot
//! name an entry two ways.

use core::fmt::Write as _;

/// Where a limit comes from (section 3.7's `source.kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What the format itself can carry.
    Standard,
    /// A field of a NeoTeletext record.
    Record,
    /// A bound of the renderer that reads the output.
    Receiver,
    /// The script host's own memory or rate bound (section 10.6).
    Host,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Record => "record",
            Self::Receiver => "receiver",
            Self::Host => "host",
        }
    }
}

/// Where in the report an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// The top level: the shared core's.
    Top,
    /// `sound`.
    Sound,
    /// `renderer`: the page's renderer's own tables.
    Renderer,
    /// `components`.
    Components,
}

/// The groups' names, in the order of [`Group`]'s places, `Top` having none.
const GROUP_NAMES: [&str; 4] = ["", "sound", "renderer", "components"];

impl Group {
    const fn place(self) -> usize {
        match self {
            Self::Top => 0,
            Self::Sound => 1,
            Self::Renderer => 2,
            Self::Components => 3,
        }
    }
}

/// One entry's description: its name in lower camel case (section 3.7:
/// "the bound's or the standard's name"), its unit, its group, and where
/// its limit comes from. Names, units and references are plain ASCII with
/// no quotation mark or backslash, which the report writes as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The entry's name.
    pub name: &'static str,
    /// What it counts, one of section 3.7's units.
    pub unit: &'static str,
    /// Where it is in the report.
    pub group: Group,
    /// Where its limit comes from.
    pub kind: Kind,
    /// The clause, table, record or constant, by name.
    pub reference: &'static str,
}

const fn entry(name: &'static str, unit: &'static str, group: Group, kind: Kind, reference: &'static str) -> Entry {
    Entry { name, unit, group, kind, reference }
}

// The shared core's (section 3.7's first row).
/// The script's size.
pub const SCRIPT_BYTES: Entry = entry("scriptBytes", "bytes", Group::Top, Kind::Host, "MAX_SCRIPT_BYTES");
/// The container's memory.
pub const HEAP_BYTES: Entry = entry("heapBytes", "bytes", Group::Top, Kind::Host, "QUICKJS_HEAP_BYTES");
/// Timers: charged at their size against `hostBytes` (REQ-7743), no count of their own.
pub const TIMERS: Entry = entry("timers", "timers", Group::Top, Kind::Host, "MAX_HOST_STATE_BYTES");
/// Listeners, as timers.
pub const LISTENERS: Entry = entry("listeners", "listeners", Group::Top, Kind::Host, "MAX_HOST_STATE_BYTES");
/// Fetches under way and waiting.
pub const REQUESTS: Entry = entry("requests", "requests", Group::Top, Kind::Host, "MAX_REQUESTS_IN_FLIGHT and MAX_REQUESTS_QUEUED");
/// Sockets and event streams.
pub const SOCKETS: Entry = entry("sockets", "sockets", Group::Top, Kind::Host, "MAX_SOCKETS and MAX_EVENT_STREAMS");
/// The share of the callback limit the last callback used.
pub const CALLBACK_PERCENT: Entry = entry("callbackPercent", "per cent", Group::Top, Kind::Host, "CALLBACK_TIME_LIMIT");
/// The largest such share so far.
pub const CALLBACK_PERCENT_MAX: Entry = entry("callbackPercentMax", "per cent", Group::Top, Kind::Host, "CALLBACK_TIME_LIMIT");
/// The largest share of the step's budget a step used.
pub const STEP_PERCENT_MAX: Entry = entry("stepPercentMax", "per cent", Group::Top, Kind::Host, "STEP_TIME_BUDGET");
/// The share of the second's budget used over the last second.
pub const SECOND_PERCENT: Entry = entry("secondPercent", "per cent", Group::Top, Kind::Host, "SECOND_TIME_BUDGET");
/// The steps slowed because the scripts were over their share of the
/// window: a count, not a bound, since slowing stops nothing (REQ-7744).
pub const SLOWED_STEPS: Entry = entry("slowedSteps", "steps", Group::Top, Kind::Host, "REQ-7744: SECOND_TIME_BUDGET's window");
/// The last step's output.
pub const BATCH_BYTES: Entry = entry("batchBytes", "bytes", Group::Top, Kind::Host, "MAX_BATCH_BYTES");
/// What the host holds for the container.
pub const HOST_BYTES: Entry = entry("hostBytes", "bytes", Group::Top, Kind::Host, "MAX_HOST_STATE_BYTES");
/// Failures in a row.
pub const FAILURES: Entry = entry("failures", "failures", Group::Top, Kind::Host, "MAX_CONSECUTIVE_FAILURES");

// The sound's (section 3.7's `sound` row).
/// Sound commands in this step.
pub const SOUND_COMMANDS: Entry = entry("soundCommands", "operations", Group::Sound, Kind::Host, "SOUND_COMMAND_BUDGET");
/// The metered values watched.
pub const METERED_VALUES: Entry = entry("meteredValues", "entries", Group::Sound, Kind::Host, "MAX_WATCHED");
/// The bytes of sound scheduled ahead.
pub const SCHEDULED_BYTES: Entry = entry("scheduledBytes", "bytes", Group::Sound, Kind::Host, "MOST_SCHEDULED_BYTES");
/// The view's share of the audio thread's time against its fair share.
pub const RENDER_SHARE: Entry = entry("renderShare", "per cent", Group::Sound, Kind::Host, "the sound helper's fair share, protocol::sound::RenderShare");

// Teletext's (section 3.7's `renderer` row; section 5).
/// The local enhancement data's triplets: 16 packets X/26 of 13.
pub const LOCAL_ENHANCEMENT_TRIPLETS: Entry = entry("localEnhancementTriplets", "triplets", Group::Renderer, Kind::Standard, "EN 300 706 clause 12.3");
/// The Colour Map's entries a script defines.
pub const COLOUR_MAP_ENTRIES: Entry = entry("colourMapEntries", "entries", Group::Renderer, Kind::Standard, "EN 300 706 Table 30");
/// Controls (the engine's decision E.127).
pub const CONTROLS: Entry = entry("controls", "controls", Group::Renderer, Kind::Receiver, "neoteletext_core::controls::MAX_CONTROLS");
/// Sprites: the SPRITES record's places.
pub const SPRITES: Entry = entry("sprites", "sprites", Group::Renderer, Kind::Record, "ANIM-7");
/// The bitmap's cells that could not show exactly what was drawn, of the
/// cells it may own.
pub const BITMAP_CELLS_LOSSY: Entry = entry("bitmapCellsLossy", "cells", Group::Renderer, Kind::Standard, "EN 300 706 clause 12.2");

// ReGIS's (section 6.4).
/// The drawings of this context, of what the other leaves.
pub const DRAWINGS: Entry = entry("drawings", "drawings", Group::Renderer, Kind::Host, "MOST_DRAWINGS");
/// This context's contents' bytes, of what the other leaves.
pub const CONTENTS_BYTES: Entry = entry("contentsBytes", "bytes", Group::Renderer, Kind::Receiver, "regis::limits::MAX_DRAWING_CONTENT_BYTES");
/// The bytes staged for this step.
pub const STAGED_BYTES: Entry = entry("stagedBytes", "bytes", Group::Renderer, Kind::Host, "MAX_BATCH_BYTES");
/// Drawings that hold animation state: the renderer withdrew its bound.
pub const ANIMATED: Entry = entry("animated", "drawings", Group::Renderer, Kind::Receiver, "none: MAX_ANIMATED_DRAWINGS was withdrawn");
/// Drawings that cycle: the renderer withdrew its bound.
pub const CYCLING: Entry = entry("cycling", "drawings", Group::Renderer, Kind::Receiver, "none: MAX_CYCLING_OBJECTS was withdrawn");
/// Drawings whose painting is watched.
pub const WATCHED: Entry = entry("watched", "drawings", Group::Renderer, Kind::Host, "MAX_WATCHED_PAINTINGS");
/// This context's macrographs' bytes, of what the other leaves.
pub const MACROGRAPH_BYTES: Entry = entry("macrographBytes", "bytes", Group::Renderer, Kind::Receiver, "regis::limits::MAX_MACROGRAPH_BYTES");
/// The output map's locations defined (section 6.3).
pub const OUTPUT_MAP_LOCATIONS: Entry = entry("outputMapLocations", "entries", Group::Renderer, Kind::Host, "DEFINABLE_LOCATIONS");
/// A commit's rebuild work: the terminal does not say it yet.
pub const REBUILD_WORK: Entry = entry("rebuildWork", "work units", Group::Renderer, Kind::Receiver, "regis::limits::MAX_REBUILD_WORK");

// NAPLPS's (section 7.10).
/// The definable codes this context's macros hold, of its share of the 96.
pub const DEFINABLE_CODES: Entry = entry("definableCodes", "codes", Group::Renderer, Kind::Standard, "ANSI X3.110 clause 5.5");
/// The definitions' bytes a repaint sends again: the macros' bodies and the
/// DRCS characters' and textures' contents (DEC-8338, the limits audit's
/// N-2 and N-4; the renderer's `MAX_ALL_MACRO_BYTES` before).
pub const MACRO_BYTES: Entry = entry("macroBytes", "bytes", Group::Renderer, Kind::Host, "MAX_REPAINT_DEFINITION_BYTES");
/// The dynamically redefinable characters defined, of the 96 codes.
pub const DRCS_CODES: Entry = entry("drcsCodes", "codes", Group::Renderer, Kind::Standard, "ANSI X3.110 clause 5.5");
/// The texture masks defined.
pub const TEXTURES: Entry = entry("textures", "entries", Group::Renderer, Kind::Receiver, "naplps::limits::TEXTURE_MASKS");
/// The renderer's memory the page's objects and regions hold, with their
/// frames and labels, of what the renderer holds for them.
pub const OBJECT_STATE_BYTES: Entry = entry("objectStateBytes", "bytes", Group::Renderer, Kind::Receiver, "naplps::limits::MAX_OBJECT_STATE_BYTES");
/// The WAITs the picture holds: they play whole, with no budget of their own.
pub const WAIT_TICKS: Entry = entry("waitTicks", "ticks", Group::Renderer, Kind::Receiver, "none: the renderer withdrew its WAIT budget");
/// The colour map's entries named by `colorMap.define`.
pub const COLOR_MAP_NAMES: Entry = entry("colorMapNames", "entries", Group::Renderer, Kind::Receiver, "the colour map's 16 entries");

// The components' (section 8).
/// The components.
pub const COMPONENTS: Entry = entry("components", "entries", Group::Components, Kind::Host, "MAX_COMPONENTS");
/// The components' items together.
pub const UI_NODES: Entry = entry("uiNodes", "entries", Group::Components, Kind::Host, "MAX_UI_NODES");

/// The report as it is built: each group's entries as JSON members.
#[derive(Debug, Default)]
pub struct Report {
    groups: [String; 4],
}

impl Report {
    /// Adds an entry: what is used, and its limit, `None` for a figure with
    /// no bound of its own.
    pub fn add(&mut self, entry: Entry, used: u64, limit: Option<u64>) {
        let Some(out) = self.groups.get_mut(entry.group.place()) else { return };
        if !out.is_empty() {
            out.push(',');
        }
        let _ = write!(out, "\"{}\":{{\"used\":{used},\"limit\":", entry.name);
        let _ = match limit {
            Some(limit) => write!(out, "{limit}"),
            None => write!(out, "null"),
        };
        let _ = write!(out, ",\"unit\":\"{}\",\"source\":{{\"kind\":\"{}\",\"reference\":\"{}\"}}}}", entry.unit, entry.kind.name(), entry.reference);
    }

    /// The report as JSON text: the top level's entries, then each group,
    /// present even when empty.
    #[must_use]
    pub fn json(&self) -> String {
        let mut out = String::from("{");
        let mut first = true;
        for (place, members) in self.groups.iter().enumerate() {
            let name = GROUP_NAMES.get(place).copied().unwrap_or_default();
            if place == Group::Top.place() {
                if !members.is_empty() {
                    out.push_str(members);
                    first = false;
                }
                continue;
            }
            if !first {
                out.push(',');
            }
            first = false;
            let _ = write!(out, "\"{name}\":{{{members}}}");
        }
        out.push('}');
        out
    }
}
