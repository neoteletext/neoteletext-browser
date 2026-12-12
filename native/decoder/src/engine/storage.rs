//! The storage an engine lends its decoder and its audio receiver, which
//! take it as `&'static mut` for the life of the engine: made once and
//! never freed, as the engine's sessions do (decision 47), and given back
//! when an engine is dropped, for the next engine made in the same thread
//! (TODO-7448). A process that draws one snapshot makes one set, as
//! before; a thread that makes engine after engine, as a fuzz target or a
//! test drawing snapshots does, makes one set for each engine alive at
//! once instead of one for every engine it ever made.

use std::cell::RefCell;

use neoteletext_audio::receiver::{DeviceSlot, Receiver};
use neoteletext_core::acq::{Decoder, EnhancementPacket, EnhancementStore, EnhancementSubPage, StoredPage};
use neoteletext_core::config::Config;

use super::{AUDIO_ARENA, AUDIO_DEVICES, AUDIO_OBJECTS, AUDIO_RECORDS, ENHANCEMENT_PACKETS, ENHANCEMENT_SUB_PAGES};

/// The audio receiver the engine keeps.
pub(super) type AudioReceiver = Receiver<'static, AUDIO_OBJECTS, AUDIO_RECORDS>;

/// One engine's storage.
pub(super) struct Storage {
    /// The page store's slots, as many as the engine's store holds.
    pub pages: &'static mut [StoredPage],
    /// The enhancement store's directory of sub-pages.
    pub sub_pages: &'static mut [EnhancementSubPage],
    /// The enhancement store's pool of packets.
    pub packets: &'static mut [EnhancementPacket],
    /// The audio receiver's arena.
    pub arena: &'static mut [u8],
    /// The audio receiver's table of further devices (gap M6).
    pub devices: &'static mut [DeviceSlot],
}

/// Storage given back by engines dropped in this thread, for the next.
#[derive(Default)]
struct Spare {
    /// Page stores, of whatever size each engine had.
    pages: Vec<&'static mut [StoredPage]>,
    sub_pages: Vec<&'static mut [EnhancementSubPage]>,
    packets: Vec<&'static mut [EnhancementPacket]>,
    arenas: Vec<&'static mut [u8]>,
    devices: Vec<&'static mut [DeviceSlot]>,
}

thread_local! {
    // Leaked rather than owned by the thread: an owned value would be
    // dropped as the thread ends, the main thread's included, before the
    // leak detector's last look, which would then find the storage it
    // held unreachable. Leaked, the storage stays reachable through the
    // thread's own variable.
    static SPARE: &'static RefCell<Spare> = Box::leak(Box::new(RefCell::new(Spare::default())));
}

impl Storage {
    /// Storage for an engine whose page store holds `store_pages` pages:
    /// what an engine dropped in this thread gave back where there is
    /// any, or else new. Either way it is empty: the decoder's page store
    /// and enhancement store empty what they are lent (REQ-GEN-003), and
    /// the arena is zeroed here, since the audio store keeps no bytes it
    /// has not written but does not clear them.
    pub fn take(store_pages: usize) -> Self {
        let (pages, sub_pages, packets, arena, devices) = SPARE.with(|spare| {
            let mut spare = spare.borrow_mut();
            let pages = spare.pages.iter().position(|pages| pages.len() == store_pages).map(|found| spare.pages.swap_remove(found));
            (pages, spare.sub_pages.pop(), spare.packets.pop(), spare.arenas.pop(), spare.devices.pop())
        });
        let arena = arena.map_or_else(
            || Box::leak(vec![0_u8; AUDIO_ARENA].into_boxed_slice()),
            |arena| {
                arena.fill(0);
                arena
            },
        );
        Self {
            pages: pages.unwrap_or_else(|| Box::leak(vec![StoredPage::EMPTY; store_pages].into_boxed_slice())),
            sub_pages: sub_pages.unwrap_or_else(|| Box::leak(vec![EnhancementSubPage::EMPTY; ENHANCEMENT_SUB_PAGES].into_boxed_slice())),
            packets: packets.unwrap_or_else(|| Box::leak(vec![EnhancementPacket::EMPTY; ENHANCEMENT_PACKETS].into_boxed_slice())),
            arena,
            // Emptied by the receiver as it is lent (`add_device_table`).
            devices: devices.unwrap_or_else(|| Box::leak(vec![DeviceSlot::EMPTY; AUDIO_DEVICES].into_boxed_slice())),
        }
    }

    /// The decoder over this storage's stores, the audio receiver over
    /// its arena, and the table of further devices the engine lends the
    /// receiver once it has a sink to give it (`Receiver::add_device_table`).
    pub fn lend(self) -> (Decoder<'static>, Box<AudioReceiver>, &'static mut [DeviceSlot]) {
        let decoder = Decoder::with_enhancement_store(self.pages, EnhancementStore::new(self.sub_pages, self.packets), Config::default());
        (decoder, Box::new(Receiver::new(self.arena)), self.devices)
    }

    /// The storage a decoder and an audio receiver were lent, taken back
    /// from them. The receiver is kept: it is too big to move off the
    /// heap, and it gives its arena up in place.
    pub fn take_back(decoder: Decoder<'static>, receiver: &mut AudioReceiver) -> Self {
        let (pages, enhancement) = decoder.into_storage();
        let (sub_pages, packets) = enhancement.into_parts();
        // PROPOSED engine name, not yet agreed (gap M6):
        // `Receiver::take_device_table`, which gives back the table lent by
        // `add_device_table` as `take_arena` gives back the arena, leaving
        // an empty one. Without it each engine made would leak its table,
        // which TODO-7448 ended for the other storage.
        Self { pages, sub_pages, packets, arena: receiver.take_arena(), devices: receiver.take_device_table() }
    }

    /// Gives this storage to the next engine made in this thread.
    pub fn give_back(self) {
        SPARE.with(|spare| {
            let mut spare = spare.borrow_mut();
            spare.pages.push(self.pages);
            spare.sub_pages.push(self.sub_pages);
            spare.packets.push(self.packets);
            spare.arenas.push(self.arena);
            spare.devices.push(self.devices);
        });
    }
}
