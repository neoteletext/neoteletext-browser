//! The picture of a run: the decoder's own engine (`decoder::Engine`)
//! holds the page, a step's batch is applied to it by the decoder's own
//! code, and a snapshot is the decoder's own snapshot of it (script-api.md
//! section 16), so that a PNG is what the browser would show.
//!
//! Nothing of a batch is turned into packets or records here. The
//! decoder's side of a step (work package F4) is called as the decoder's
//! own loop calls it (`decoder::scripts`): the rates of section 10.5 are
//! counted (`decoder::scripts::rates`), the batch is applied to the open
//! page as one atomic frame (`Engine::apply_script`), the paintings it
//! asks to watch are watched (`Engine::script_watch`), and its sound
//! operations are carried out (`Engine::script_sound`). What is under
//! the pointer is the decoder's picking (`Engine::script_pick`), and the
//! watched drawings that became whole are the decoder's report
//! (`Engine::script_painted`). A batch the decoder refuses stops the
//! run, as it fails the script host in the browser.
//!
//! A picture is what the decoder paints, tick by tick, as its own loop
//! paints it: after a tick's batch the animation is brought to the tick
//! (`Engine::animation_step`: cycles, paint rates, WAIT and BLINK), and
//! the page's ReGIS or NAPLPS picture is taken as the decoder sends it
//! to the interface (`Engine::take_pictures`), whole at first and then
//! the areas that changed, each laid over the picture kept here as the
//! interface lays it. A teletext page is rendered at the tick
//! (`Engine::render_at`), with its sprites and at its flash phase. The
//! engine's settings are left as a browser's are at first: drawings
//! paint gradually and nothing is reduced, so a snapshot is the page at
//! that tick, part painted where the browser's would be.
//!
//! What the decoder would write to the trusted core, and what the trusted
//! core and the sound helper would write to it, crosses the [`Wire`] as
//! it would cross the browser's pipes (REQ-8058 part 1): the sound
//! keeper's asks and their answers, the scripts' watch list, the pictures
//! and a teletext page's frame at each snapshot. A refusal is a [`Halt::Broken`].

use decoder::scripts::rates::{Rates, output_bytes};
use decoder::scripts::sound::Keeper;
use decoder::{Engine, ScriptHit, ScriptPage};
use neoteletext_core::config::PresentationLevel;
use neoteletext_core::consts::{CELL_HEIGHT, CELL_WIDTH, PAGE_WIDTH};
use neoteletext_core::limits::SUBCODE_ANY;
use neoteletext_core::types::SoundName;
use neoteletext_image::palette::Rgba;
use neoteletext_image::raster::{Raster, png};
use protocol::decoder::script::{ScriptOrder, ScriptReport};
use protocol::decoder::{FromDecoder, MAX_WHOLE, ToDecoder, View};
use protocol::regis::RegisPicture;
use protocol::rules::PageSub;
use protocol::script::batch::Batch;
use protocol::script::{ContextId, Level, Renderer};

use crate::channel_files::ChannelFiles;
use crate::limits::{MAX_SOUND_ROUNDS, tick_due_us};
use crate::sound_service::{Served, SoundService};
use crate::wire::{Broken, Wire};

/// Microseconds in a millisecond, for the engine's audio clock.
const MICROSECONDS_PER_MILLISECOND: u64 = 1_000;

/// What a context's manifest declared of sound: the files it may load
/// and whether it may stream (section 3.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    /// The sound files it may load.
    pub sounds: Vec<SoundName>,
    /// Whether it may play a stream.
    pub stream: bool,
}

/// Why a step's work on the page ended the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// What the decoder fails a script host for: the scripts stop, and the
    /// browser goes on.
    Stopped(String),
    /// What in the browser ends a helper (REQ-8058 part 1).
    Broken(Broken),
}

impl From<Broken> for Halt {
    fn from(broken: Broken) -> Self {
        Self::Broken(broken)
    }
}

/// The sound keeper's failure to write what it asks of the trusted core:
/// in the browser the decoder's loop returns the error, and the decoder
/// ends and is started again.
fn keeper_broke(error: &protocol::ProtocolError) -> Broken {
    Broken(format!("the decoder to the trusted core: the decoder's sound keeper refuses its own message: {error}"))
}

/// The page and sub-page a run has open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The page, as three hexadecimal digits.
    pub page: u16,
    /// The sub-code.
    pub subcode: u16,
}

/// The language text is encoded for when a manifest names none the
/// engine has a set for: the decoder's own choice (`decoder::scripts`).
pub const DEFAULT_LANGUAGE: &str = "en";

/// The picture as last drawn whole: its width, a colour-map index for
/// each dot and the colours.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Shown {
    width: usize,
    indices: Vec<u8>,
    palette: Vec<[u8; 3]>,
}

/// The page of a run, in the decoder's engine, with the decoder's keeper
/// of the scripts' sound files and stream (`decoder::scripts::sound`),
/// answered by [`SoundService`] as the trusted core and the fetcher would.
pub struct Screen {
    engine: Engine,
    place: Place,
    /// What the page context draws in, and the designation of its
    /// language: set when the contexts are opened.
    renderer: Renderer,
    designation: Option<u8>,
    /// Whether the page's packet X/28/0 has been written with the page
    /// context's language, as the decoder writes it with the first batch
    /// that writes the page.
    designated: bool,
    rates: Rates,
    /// The page's ReGIS or NAPLPS picture as painted so far; none while
    /// the decoder has painted none, and for a teletext page.
    picture: Option<Shown>,
    /// The bytes of output every batch carried, as the decoder counts
    /// them against its rate.
    pub output_bytes: u64,
    /// The decoder's own keeper of the scripts' sound files and stream.
    keeper: Keeper,
    /// What answers the keeper, as the trusted core and the fetcher do.
    service: SoundService,
    /// What each context's manifest declared of sound: the channel's,
    /// then the page's.
    declared: [Declared; 2],
    /// The things the scripts made to take the wheel, by handle, as the
    /// last batch's watch list that named them said (section 4.2).
    wheel: Vec<i32>,
}

impl Screen {
    /// A screen showing `place`, with nothing fed.
    #[must_use]
    pub fn new(place: Place, channel_url: &str) -> Self {
        let mut engine = Engine::new();
        engine.open_page(Some(place.page));
        engine.set_sound_heard(true);
        Self {
            engine,
            place,
            renderer: Renderer::Teletext,
            designation: None,
            designated: false,
            rates: Rates::default(),
            picture: None,
            output_bytes: 0,
            keeper: Keeper::default(),
            service: SoundService::new(channel_url),
            declared: [Declared::default(), Declared::default()],
            wheel: Vec::new(),
        }
    }

    /// What `context`'s manifest declared of sound.
    pub fn declare(&mut self, context: ContextId, declared: Declared) {
        if let Some(slot) = self.declared.get_mut(Self::slot(context)) {
            *slot = declared;
        }
    }

    const fn slot(context: ContextId) -> usize {
        match context {
            ContextId::Channel => 0,
            ContextId::Page => 1,
        }
    }

    /// Answers what the keeper asked, and what that leads it to ask, until
    /// it asks nothing more and no stream has room for more: everything
    /// within the step, so that a run is the same every time.
    ///
    /// Each ask, as the trusted core reads it from the decoder, and each
    /// answer, as the decoder reads it from the trusted core, crosses
    /// `wire`.
    ///
    /// # Errors
    /// Broken when the keeper cannot write an ask, or a reader refuses an
    /// ask or an answer; stopped when it keeps asking past
    /// [`MAX_SOUND_ROUNDS`], the runner's own bound.
    fn serve(&mut self, mut written: Vec<u8>, files: &mut dyn ChannelFiles, wire: &mut Wire) -> Result<(), Halt> {
        for _ in 0..MAX_SOUND_ROUNDS {
            let mut answers = Vec::new();
            for message in wire.written_to_core(&written)? {
                // The keeper writes only its asks; anything else is the
                // trusted core's to drop, as it drops a report it does not
                // take from this page.
                if let FromDecoder::Script(ScriptReport::Sound(ask)) = message {
                    answers.extend(self.service.answer(ask, files));
                }
            }
            answers.extend(self.service.pump(files));
            if answers.is_empty() {
                return Ok(());
            }
            written.clear();
            for answer in answers {
                let order = ToDecoder::Script(ScriptOrder::Sound(answer));
                wire.to_decoder(&order)?;
                let ToDecoder::Script(ScriptOrder::Sound(answer)) = order else { continue };
                self.keeper.answered(answer, &mut self.engine, &mut written).map_err(|error| keeper_broke(&error))?;
            }
        }
        Err(Halt::Stopped(format!("MAX_SOUND_ROUNDS: the sound keeper asked more than {MAX_SOUND_ROUNDS} times in one step")))
    }

    /// The scripts' sound at the tick, as the decoder's loop brings it:
    /// the receiver's live sounds are brought to the time, and the stream
    /// is fed and answered.
    ///
    /// # Errors
    /// As [`Self::serve`].
    pub fn sound_tick(&mut self, files: &mut dyn ChannelFiles, wire: &mut Wire) -> Result<(), Halt> {
        let now_ms = self.engine.now_us().checked_div(MICROSECONDS_PER_MILLISECOND).unwrap_or(0);
        self.engine.tick_audio(now_ms);
        let mut written = Vec::new();
        self.keeper.feed(&mut self.engine, &mut written).map_err(|error| keeper_broke(&error))?;
        self.serve(written, files, wire)
    }

    /// What was served of the scripts' sound files since the last call.
    pub fn take_served(&mut self) -> Served {
        self.service.take_served()
    }

    /// Whether the scripts' stream is playing, waiting for more of its
    /// file or ending: what `--until-silent` waits for besides the
    /// mixer's silence.
    #[must_use]
    pub fn stream_busy(&self) -> bool {
        self.keeper.due_us(self.engine.now_us()).is_some()
    }

    /// The scripts have stopped: the keeper lets their sound go.
    pub fn scripts_stopped(&mut self) {
        self.keeper.scripts_stopped();
    }

    /// The page and sub-page shown.
    #[must_use]
    pub const fn place(&self) -> Place {
        self.place
    }

    /// The page as the decoder's script code names it.
    const fn at(&self) -> ScriptPage {
        ScriptPage { page: self.place.page, sub: self.place.subcode, renderer: self.renderer, designation: self.designation }
    }

    /// Feeds a page file whole: a file of packets (`packets`, a `.t42`
    /// file) as the browser feeds a fetched one of the media type
    /// `application/x-teletext-t42`, so that the picture records beside
    /// its rows are read and drawn, its ReGIS or NAPLPS picture included;
    /// a TTI file as pages. It reaches the decoder as the trusted core
    /// gives it a fetched file: whole, or in pieces of at most
    /// [`MAX_WHOLE`] that more follow.
    ///
    /// # Errors
    /// When the trusted core's writer or the decoder's reader refuses a
    /// piece.
    pub fn page_file(&mut self, bytes: &[u8], packets: bool, wire: &mut Wire) -> Result<(), Broken> {
        let pieces = bytes.len().div_ceil(MAX_WHOLE).max(1);
        for (index, piece) in bytes.chunks(MAX_WHOLE).enumerate() {
            let more = index.saturating_add(1) < pieces;
            wire.to_decoder(&ToDecoder::Whole { packets, pushed: false, more, bytes: piece.to_vec() })?;
        }
        self.engine.feed_whole(packets, false, bytes);
        self.engine.finish();
        Ok(())
    }

    /// What the page files fed say of their scripts: each sub-page's page
    /// and sub-code, and the name its `JS` line or `SCRIPT_REF` record
    /// gives (section 12.4), as the decoder's readers found them.
    pub fn script_names(&mut self) -> Vec<(u16, u16, Option<String>)> {
        self.engine.take_script_names()
    }

    /// The sub-page the engine shows of the page, when the run did not
    /// name one: the sub-code is then set to it, and to 0, no sub-pages,
    /// for a page the engine holds nothing of (a JavaScript page).
    pub fn settle_subpage(&mut self) {
        if self.place.subcode == SUBCODE_ANY {
            self.place.subcode = self.engine.shown_subcode(self.place.page).unwrap_or(0);
        }
        self.engine.set_view(View { page: self.place.page, subpage: Some(self.place.subcode), ..View::default() });
        self.engine.animation_showing(&[self.place.page]);
    }

    /// The renderer the page as fed is drawn with, as the decoder says
    /// it: none when the decoder holds nothing of the page.
    #[must_use]
    pub fn held_renderer(&self) -> Option<Renderer> {
        self.engine.script_renderer(self.place.page, self.place.subcode)
    }

    /// The presentation level the decoder's engine draws at, as a
    /// context's opening says it.
    #[must_use]
    pub fn level(&self) -> Level {
        match self.engine.config().level {
            PresentationLevel::Level1 => Level::One,
            PresentationLevel::Level15 => Level::OneFive,
            PresentationLevel::Level25 => Level::TwoFive,
            PresentationLevel::Level35 => Level::ThreeFive,
        }
    }

    /// The page context opens: what it draws in and the language its
    /// text is encoded for. A JavaScript page opens blank (section 12.3).
    pub fn open(&mut self, renderer: Renderer, language: &str) {
        use neoteletext_core::charset::language::language_value;
        self.renderer = renderer;
        self.designation =
            (renderer == Renderer::Teletext).then(|| language_value(language, true).or_else(|| language_value(DEFAULT_LANGUAGE, true))).flatten();
        // A JavaScript page opens blank (section 12.3). The decoder holds
        // nothing of it, and makes the page when its script arrives: a
        // page of any renderer is carried by a teletext page of its
        // number, as a channel's is (`decoder::scripts`, TODO-7406).
        if self.held_renderer().is_none() {
            let carrier = ScriptPage { page: self.place.page, sub: self.place.subcode, renderer: Renderer::Teletext, designation: None };
            self.engine.script_blank_page(carrier);
        }
    }

    /// Moves the engine's clock to `tick`.
    pub fn set_tick(&mut self, tick: u64) {
        self.engine.set_now_us(tick_due_us(tick));
    }

    /// Applies the batch of `tick`'s step to the page, as the decoder
    /// does. `draws` is false for a batch that draws nothing: a close's.
    ///
    /// # Errors
    /// Stopped for what the decoder fails a script host for: a rate
    /// passed, or a batch it refuses whole. Broken for what ends the
    /// decoder: a report or a sound keeper's ask its writer or the trusted
    /// core's reader refuses.
    pub fn apply(&mut self, tick: u64, batch: &Batch, draws: bool, files: &mut dyn ChannelFiles, wire: &mut Wire) -> Result<(), Halt> {
        self.rates.count(tick, batch).map_err(|passed| Halt::Stopped(format!("{}: the scripts passed a rate the decoder holds", passed.0)))?;
        self.output_bytes = self.output_bytes.saturating_add(u64::try_from(output_bytes(batch)).unwrap_or(u64::MAX));
        if draws {
            let at = self.at();
            let designate = !self.designated && at.designation.is_some();
            self.engine.apply_script(at, batch, designate).map_err(|refused| Halt::Stopped(format!("the decoder refused the batch: {}", refused.0)))?;
            if batch.teletext_rows.is_some() || batch.teletext_enhancement.is_some() || batch.teletext_settings.is_some() {
                self.designated = true;
            }
            if let Some(painted) = batch.watch.as_ref().and_then(|watch| watch.painted.as_ref()) {
                self.engine.script_watch(at, painted);
            }
            // As the decoder keeps it (`decoder::scripts::reports`), at
            // most the bound a batch's watch section carries.
            if let Some(wheel) = batch.watch.as_ref().and_then(|watch| watch.wheel.as_ref()) {
                self.wheel = wheel.iter().copied().take(protocol::script::batch::MAX_WHEEL_THINGS).collect();
            }
            // What the decoder then tells the trusted core of the batch
            // (`decoder::scripts`), for the open page.
            let page = PageSub::new(at.page, at.sub);
            for label in batch.labels.iter().flatten() {
                wire.to_core(&FromDecoder::Script(ScriptReport::Label { page, handle: label.handle, label: label.label.clone() }))?;
            }
            if let Some(title) = &batch.title {
                wire.to_core(&FromDecoder::Script(ScriptReport::Title { page, title: title.clone() }))?;
            }
            if let Some(target) = &batch.navigate {
                wire.to_core(&FromDecoder::Script(ScriptReport::Navigate { page, target: target.clone() }))?;
            }
        }
        // The decoder's own order (`decoder::scripts`): the keeper takes
        // the loads, releases and stream operations first, then the engine
        // the rest, each loaded sound at the generation the keeper gave it.
        if let Some(operations) = &batch.sound {
            let manifests = &self.declared;
            let is_declared = |context: ContextId, name: &SoundName| manifests.get(Self::slot(context)).is_some_and(|manifest| manifest.sounds.contains(name));
            let may_stream = |context: ContextId| manifests.get(Self::slot(context)).is_some_and(|manifest| manifest.stream);
            let mut written = Vec::new();
            self.keeper
                .operations(operations, &is_declared, &may_stream, self.place.page, &mut self.engine, &mut written)
                .map_err(|error| keeper_broke(&error))?;
            let keeper = &self.keeper;
            self.engine.script_sound(self.place.page, operations, &|handle| keeper.generation_of(handle));
            self.serve(written, files, wire)?;
        }
        for line in batch.log.iter().flatten() {
            wire.to_core(&FromDecoder::Script(ScriptReport::Log { level: line.level, context: line.context, text: line.text.clone() }))?;
        }
        Ok(())
    }

    /// The watched drawings that became whole since the last call, by
    /// their handles: the decoder's report for the next step.
    pub fn painted(&mut self) -> Vec<i32> {
        let at = self.at();
        self.engine.script_painted(at)
    }

    /// What is under the pointer at `x`, `y` in the renderer's own units
    /// (section 4.4: a teletext page's cell, else the picture's pixel or
    /// dot): the things by the script host's handles, topmost first, and
    /// the place within the thing hit (`localX`, `localY`), as the
    /// decoder gives them for the browser's pointer (`Engine::script_hit`).
    /// None off the picture.
    #[must_use]
    pub fn hit(&self, x: i32, y: i32) -> Option<ScriptHit> {
        let (x, y) = self.pixel(x, y)?;
        Some(self.engine.script_hit(self.at(), x, y))
    }

    /// The thing at `x`, `y` in the renderer's own units that the
    /// scripts made to take the wheel, with the place within it, as the
    /// decoder finds it for the browser's wheel
    /// (`Engine::script_wheel_hit`). None off the picture and where no
    /// such thing is.
    #[must_use]
    pub fn wheel_hit(&self, x: i32, y: i32) -> Option<ScriptHit> {
        let (x, y) = self.pixel(x, y)?;
        self.engine.script_wheel_hit(self.at(), x, y, &self.wheel)
    }

    /// The picture's pixel the decoder picks at for `x`, `y` in the
    /// renderer's own units: a teletext cell's top left, else the pixel
    /// or dot itself. None off the picture.
    fn pixel(&self, x: i32, y: i32) -> Option<(u16, u16)> {
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else { return None };
        let pixel = |cell: u16, size: usize| u16::try_from(usize::from(cell).saturating_mul(size)).unwrap_or(u16::MAX);
        Some(if self.renderer == Renderer::Teletext { (pixel(x, CELL_WIDTH), pixel(y, CELL_HEIGHT)) } else { (x, y) })
    }

    /// The voice operations the page's own records and the scripts'
    /// sound operations caused since the last call.
    pub fn take_sounds(&mut self) -> Vec<protocol::audio::Audio> {
        self.engine.take_sounds()
    }

    /// The page as the rule step names it.
    const fn page_sub(&self) -> PageSub {
        PageSub::new(self.place.page, self.place.subcode)
    }

    /// When the scripts' lists changed (section 3.5.7), the request the
    /// decoder's rule step tells the trusted core with their watch list:
    /// the page's, of generation 0, since the runner evaluates no rule
    /// table (DEC-8053). Gives it as the trusted core read it.
    ///
    /// # Errors
    /// When the decoder's writer or the trusted core's reader refuses it.
    pub fn watch_changed(&mut self, wire: &mut Wire) -> Result<Option<protocol::rules::RulesOpen>, Broken> {
        let Some(told) = self.engine.script_watch_told(self.page_sub()) else { return Ok(None) };
        wire.to_core(&told)?;
        Ok(match told {
            FromDecoder::RulesOpen(open) => Some(open),
            _ => None,
        })
    }

    /// The sound helper's metered report of that list, as the trusted
    /// core gives it to the decoder (RULE-33 item 4) and the decoder's
    /// rule step takes it: the values the scripts' next step reads.
    ///
    /// # Errors
    /// When the trusted core's writer or the decoder's reader refuses it.
    pub fn metered(&mut self, values: Vec<u8>, wire: &mut Wire) -> Result<(), Broken> {
        let told = ToDecoder::Metered { page: self.page_sub(), values };
        wire.to_decoder(&told)?;
        // A message of the rule step's is never given back.
        let _ = self.engine.rule_message(told);
        Ok(())
    }

    /// What the sound helper refused of a script's device, or what the
    /// render budget's ladder did to it, for the scripts' next step
    /// (section 3.5.10, event 25), as the trusted core gives it to the
    /// decoder.
    ///
    /// # Errors
    /// When the trusted core's writer or the decoder's reader refuses it.
    pub fn refused(&mut self, audio_channel: u8, device: u16, what: protocol::script::Refusal, wire: &mut Wire) -> Result<(), Broken> {
        wire.to_decoder(&ToDecoder::SoundRefused { audio_channel, device, what })?;
        self.engine.script_device_refused(audio_channel, device, what);
        Ok(())
    }

    /// What a step tells the scripts of their sound: each context's
    /// watched values (section 3.5.7) and the refusals since the last
    /// step, at most `room` of them. A metered value (a level, an
    /// envelope's stage or level, the voices sounding) is the mixer's
    /// report after the last tick rendered ([`Self::metered`]).
    pub fn step_sound(&mut self, room: usize) -> (Vec<protocol::script::AudioValues>, Vec<protocol::script::SoundReport>) {
        let values = [ContextId::Page, ContextId::Channel].into_iter().filter_map(|context| self.engine.script_audio_values(context)).collect();
        let mut reports = self.engine.script_sound_state().take_refusals(room);
        // The keeper's reports: loads ended and the stream's state.
        reports.extend(self.keeper.take_reports(room.saturating_sub(reports.len())));
        (values, reports)
    }

    /// Lays a picture the decoder sends, whole or a part, over the one
    /// kept, as the interface does.
    fn lay(&mut self, picture: &RegisPicture) {
        let (wide, high) = (usize::from(picture.language.width()), usize::from(picture.language.height()));
        let shown = self.picture.get_or_insert_with(Shown::default);
        if picture.whole() || shown.width != wide {
            shown.width = wide;
            shown.indices = vec![0; wide.saturating_mul(high)];
        }
        shown.palette = picture.palette.to_vec();
        let area = picture.area;
        let across = usize::from(area.width);
        let mut dots = Vec::with_capacity(picture.packed.len().saturating_mul(2));
        for byte in &picture.packed {
            dots.push(byte >> 4);
            dots.push(byte & 0x0F);
        }
        for (line, dots) in dots.chunks(across.max(1)).enumerate().take(usize::from(area.height)) {
            let start = usize::from(area.y).saturating_add(line).saturating_mul(shown.width).saturating_add(usize::from(area.x));
            if let Some(target) = shown.indices.get_mut(start..start.saturating_add(dots.len())) {
                target.copy_from_slice(dots);
            }
        }
    }

    /// Paints the tick, as the decoder's loop does after the scripts'
    /// batch: the animation is brought to the tick, and the picture the
    /// decoder would send, if it changed, is sent to the trusted core as
    /// the decoder sends it and laid over the one kept as read there.
    ///
    /// # Errors
    /// When the decoder's writer or the trusted core's reader refuses a
    /// picture.
    pub fn paint(&mut self, wire: &mut Wire) -> Result<(), Broken> {
        let now = self.engine.now_us();
        let showing = [self.place.page];
        self.engine.animation_step(&showing, now);
        let _ = self.engine.take_animated(&showing);
        let (regis, naplps) = self.engine.take_pictures(self.place.page, Some(self.place.subcode), now);
        for drawn in [regis, naplps].into_iter().flatten() {
            let (page, sub) = (drawn.page, drawn.sub);
            let first = FromDecoder::Regis { page, sub, picture: drawn.picture, pick: drawn.pick };
            let parts = drawn.more.into_iter().map(|picture| FromDecoder::Regis { page, sub, picture, pick: None });
            for message in core::iter::once(first).chain(parts) {
                wire.to_core(&message)?;
                if let FromDecoder::Regis { picture, .. } = &message {
                    self.lay(picture);
                }
            }
        }
        Ok(())
    }

    /// The page as a PNG, as painted at the tick: the ReGIS or NAPLPS
    /// picture the decoder has sent, or the teletext page rendered.
    ///
    /// A teletext page's frame is sent to the trusted core as the decoder
    /// sends a whole one.
    ///
    /// # Errors
    /// Broken when the decoder's writer or the trusted core's reader
    /// refuses the frame; otherwise why there is no picture: the decoder
    /// has nothing of the page to draw, or the PNG writer refuses it.
    pub fn snapshot(&mut self, wire: &mut Wire) -> Result<Result<Vec<u8>, String>, Broken> {
        let shown = if let Some(picture) = &self.picture {
            picture.clone()
        } else {
            let Some(rendered) = self.engine.render_at(self.place.page, self.engine.now_us()) else {
                return Ok(Err("the decoder holds nothing of the page to draw".to_owned()));
            };
            wire.frame(self.place.page, &rendered.palette, rendered.screen, &rendered.indices)?;
            Shown { width: PAGE_WIDTH, indices: rendered.indices, palette: rendered.palette }
        };
        let raster = Raster {
            width: shown.width,
            height: shown.indices.len().checked_div(shown.width).unwrap_or(0),
            indices: shown.indices,
            palette: shown.palette.iter().map(|[r, g, b]| Rgba { r: *r, g: *g, b: *b, a: u8::MAX }).collect(),
        };
        Ok(png(&raster).map_err(|error| format!("the PNG writer refused the picture: {error:?}")))
    }
}
