//! A receiver for the sprite tests: the engine itself, given what a
//! script's batches describe as a decoder would give it (script-api.md
//! sections 5.7 and 11.2): the page's packets, whose packets X/26 hold
//! the Local Objects the sprites' frames are, the sprites as a `SPRITES`
//! record's, and each animation operation applied to the engine's own
//! animation state. What a test keeps is then what a viewer would be
//! shown at Level 2.5, sprites drawn by the engine.

use neoteletext_core::acq::{Decoder, EnhancementPacket, EnhancementStore, EnhancementSubPage, StoredPage};
use neoteletext_core::compose::compose_sprites;
use neoteletext_core::config::{Config, PresentationLevel};
use neoteletext_core::enhance;
use neoteletext_core::level1::{DisplayOptions, Grid, build_grid};
use neoteletext_core::packet::PacketMeta;
use neoteletext_core::sprites::{Animation, Applied, ForcedLook, FrameRef, FrameSpan, Operation, Placements, Sprite, Sprites, Target};
use neoteletext_core::types::{Instant, Magazine, PageAddress, SubCode};
use neoteletext_rules::animate::OperationKind;
use neoteletext_rules::table::TargetKind;
use neoteletext_script::teletext::limits::MAX_CONTROLS;
use protocol::script::Batch;

use super::receiver::Receiver;

/// The page the tests show: the one [`Receiver`] writes.
const PAGE: u16 = 0x100;
/// The time between two packets fed, and the time the pages are closed at.
const PACKET_INTERVAL: u64 = 64;
const CLOSING_TIME: u64 = 1_000_000_000;
/// Room for the page, as the page's own receiver keeps it.
const STORED_PAGES: usize = 16;
const STORED_SUBPAGES: usize = 16;
const STORED_PACKETS: usize = 64;

/// The page, its sprites and their animation state as a script's batches
/// have left them.
pub struct SpriteReceiver {
    /// The page's own rows, enhancement data and settings.
    pub page: Receiver,
    sprites: Sprites,
    animation: Animation,
    /// What the receiver could not apply: none, if the host counts as the
    /// engine does.
    pub refused: Vec<String>,
}

impl SpriteReceiver {
    /// A blank page in `language` with no sprite.
    pub fn new(language: &'static str) -> Self {
        Self { page: Receiver::new(language), sprites: Sprites::NONE, animation: Animation::NONE, refused: Vec::new() }
    }

    /// Takes a step's batch at the tick `tick` as the decoder does: the
    /// page's sections, then the sprites, which replace
    /// the page's and forget every sprite's animation state (ANIM-6),
    /// then the animation operations in order.
    pub fn take(&mut self, batch: &Batch, tick: u32) {
        self.page.take(batch);
        if let Some(declared) = &batch.sprites {
            // Each sprite's frames in turn in one pool, its span naming
            // them there, as a SPRITES record gives them (DEC-8017).
            let mut frames: Vec<FrameRef> = Vec::new();
            let sprites: Vec<Sprite> = declared
                .iter()
                .map(|one| {
                    let span = FrameSpan::new(u16::try_from(frames.len()).unwrap(), u16::try_from(one.frames.len()).unwrap());
                    frames.extend_from_slice(&one.frames);
                    Sprite {
                        shown: one.shown,
                        detectable: one.detectable,
                        layer: one.layer,
                        order: one.order,
                        ..Sprite::new(one.number, (one.row, one.column), (one.height, one.width), span)
                    }
                })
                .collect();
            self.sprites = Sprites::new(&sprites, &frames).expect("the engine takes the sprites declared");
            self.animation.clear_objects();
        }
        for operation in batch.animate.iter().flatten() {
            let target = match operation.target.kind {
                TargetKind::Control => Target::Control(operation.target.number),
                _ => Target::Object(operation.target.number),
            };
            let kind = match operation.kind {
                OperationKind::Show => Operation::Show,
                OperationKind::Hide => Operation::Hide,
                OperationKind::Look(look) => Operation::Look(ForcedLook::from_code(look).unwrap()),
                OperationKind::Move { relative, x, y } => Operation::Move { relative, x, y },
                OperationKind::Order { layer, order } => Operation::order(layer, order).unwrap(),
                OperationKind::Frame(frame) => Operation::Frame(frame),
                OperationKind::Cycle { first, last, period, once } => Operation::Cycle { first, last, period, once },
                OperationKind::StopCycle => Operation::StopCycle,
                OperationKind::Reset => Operation::Reset,
            };
            let applied = self.animation.apply(target, kind, tick, &self.sprites, MAX_CONTROLS);
            if applied != Applied::Done {
                self.refused.push(format!("tick {tick}: {operation:?} was {applied:?}"));
            }
        }
    }

    /// The animation states the receiver holds, and how many cycle.
    pub fn states(&self) -> (usize, usize) {
        (self.animation.states().len(), self.animation.cycling())
    }

    /// The sprite numbered `number`'s frame in force at `tick`.
    pub fn frame(&mut self, number: u16, tick: u32) -> u16 {
        let _ = self.animation.advance(tick);
        self.animation.state(Target::Object(number)).map_or(0, |state| state.frame)
    }

    /// The page with its sprites as a Level 2.5 receiver draws it at the
    /// tick `tick`.
    pub fn grid(&mut self, tick: u32) -> Box<Grid> {
        let _ = self.animation.advance(tick);
        let address = PageAddress::from_mpp(PAGE).unwrap();
        let packets = self.page.packets();

        let config = Config { level: PresentationLevel::Level25, ..Config::default() };
        let mut pages = vec![StoredPage::EMPTY; STORED_PAGES];
        let mut sub_pages = vec![EnhancementSubPage::EMPTY; STORED_SUBPAGES];
        let mut held = vec![EnhancementPacket::EMPTY; STORED_PACKETS];
        let mut decoder = Decoder::with_enhancement_store(&mut pages, EnhancementStore::new(&mut sub_pages, &mut held), config);
        for (at, packet) in (0_u64..).zip(&packets) {
            decoder.push(packet, &PacketMeta::default(), Instant(at * PACKET_INTERVAL), &mut |_| {});
        }
        decoder.tick(Instant(CLOSING_TIME), &mut |_| {});
        let page = decoder.store().get(address, SubCode::ANY).expect("the page is stored");
        let magazine = decoder.magazine_data(Magazine::new(1).unwrap());
        let lookup = decoder.enhancement_lookup();
        let options = DisplayOptions::default();
        let mut own_grid = Box::new(Grid::EMPTY);
        build_grid(&mut own_grid, Some(page), &magazine, &config, &options);
        let _ = enhance::apply(&mut own_grid, page, &magazine, &lookup, &config, &options);
        let mut grid = Box::new(Grid::EMPTY);
        let placements = Placements::of(&self.sprites, &self.animation);
        let drawn = compose_sprites(&mut grid, &own_grid, page, &magazine, &lookup, &config, &options, &placements);
        if let Some(absent) = drawn.report.map(|report| report.faults.absent_objects).filter(|absent| *absent > 0) {
            self.refused.push(format!("tick {tick}: {absent} sprites' objects were not found"));
        }
        grid
    }

    /// The page with its sprites as text a test keeps.
    pub fn picture(&mut self, tick: u32) -> String {
        Receiver::picture_of(&self.grid(tick))
    }
}
