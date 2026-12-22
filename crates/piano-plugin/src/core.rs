//! Everything the audio thread does, free of nih-plug types so that it can be tested directly.

use std::time::Duration;

use piano_engine::{Engine, EngineConfig, Limiter, LiveParams, Pedal, Room, TableParams, Tables};

use crate::links::{AudioLinks, EngineParts, TableAnswer, TableRequest};
use crate::upsample::Upsampler;

/// Seconds of audio after which an unanswered table request is given up and may be asked again.
/// A build takes milliseconds; the request was lost if no answer came by then. Counted in host
/// samples at the host rate, so it is real time at every rate factor.
pub const REQUEST_DEADLINE_SECONDS: f32 = 2.0;

/// Seconds of audio between two asks for a free task while tables still wait to be freed.
/// Counted like the deadline.
pub const FREE_RETRY_SECONDS: f32 = 0.1;

/// Engine samples rendered at a time before interpolation; sizes the buffers.
const ENGINE_CHUNK: usize = 1024;

/// How many host samples one engine sample becomes at host rate `host_rate`: 1 below 80 kHz,
/// 2 below 160 kHz, 4 from there up. Nothing the piano makes above 20 kHz is worth the work of
/// running the engine at 192 kHz.
pub fn rate_factor(host_rate: f32) -> usize {
    if host_rate < 80_000.0 {
        1
    } else if host_rate < 160_000.0 {
        2
    } else {
        4
    }
}

/// A note or pedal event, from the host or from the GUI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CoreEvent {
    NoteOn { note: u8, velocity: f32 },
    NoteOff { note: u8, velocity: f32 },
    Pedal { pedal: Pedal, value: f32 },
}

/// MIDI controller to pedal: 64 sustain (continuous), 66 sostenuto, 67 una corda.
pub fn cc_event(cc: u8, value: f32) -> Option<CoreEvent> {
    let pedal = match cc {
        64 => Pedal::Sustain,
        66 => Pedal::Sostenuto,
        67 => Pedal::UnaCorda,
        _ => return None,
    };
    Some(CoreEvent::Pedal { pedal, value })
}

/// Events that did not fit into a block's event buffer, kept in fixed space. What must not be
/// lost is kept: every note-off, and the last position of each pedal. Note-ons are dropped.
/// Applied at the end of the block: pedals that go down first, then the note-offs, then pedals
/// that come up, so that a note released after the pedal went down keeps ringing.
pub struct Overflow {
    releases: [Option<f32>; 128],
    pedals: [Option<f32>; 3],
    any: bool,
}

impl Default for Overflow {
    fn default() -> Self {
        Overflow { releases: [None; 128], pedals: [None; 3], any: false }
    }
}

const PEDALS: [Pedal; 3] = [Pedal::Sustain, Pedal::Sostenuto, Pedal::UnaCorda];

impl Overflow {
    pub fn push(&mut self, e: CoreEvent) {
        match e {
            CoreEvent::NoteOn { .. } => return,
            CoreEvent::NoteOff { note, velocity } => {
                if let Some(slot) = self.releases.get_mut(note as usize) {
                    *slot = Some(velocity);
                }
            }
            CoreEvent::Pedal { pedal, value } => {
                let i = PEDALS.iter().position(|p| *p == pedal).unwrap_or(0);
                self.pedals[i] = Some(value);
            }
        }
        self.any = true;
    }

    pub fn is_empty(&self) -> bool {
        !self.any
    }

    /// Hand every kept event to `apply` in the order described above and empty the overflow.
    /// `pedals_now` are the pedal positions before the overflow (sustain, sostenuto, una corda).
    pub fn drain(&mut self, pedals_now: [f32; 3], mut apply: impl FnMut(CoreEvent)) {
        if !self.any {
            return;
        }
        for (i, pedal) in PEDALS.iter().enumerate() {
            if let Some(value) = self.pedals[i] {
                if value > pedals_now[i] {
                    self.pedals[i] = None;
                    apply(CoreEvent::Pedal { pedal: *pedal, value });
                }
            }
        }
        for note in 0..128u8 {
            if let Some(velocity) = self.releases[note as usize].take() {
                apply(CoreEvent::NoteOff { note, velocity });
            }
        }
        for (i, pedal) in PEDALS.iter().enumerate() {
            if let Some(value) = self.pedals[i].take() {
                apply(CoreEvent::Pedal { pedal: *pedal, value });
            }
        }
        self.any = false;
    }
}

pub struct AudioCore {
    engine: Engine,
    /// The room around the piano, at the engine's rate, and how loud it is (0 off).
    room: Room,
    room_level: f32,
    /// Keeps the output below full scale; the last stage, at the host's rate.
    limiter: Limiter,
    links: AudioLinks,
    /// The host's rate. The engine runs at `sample_rate / factor`.
    sample_rate: f32,
    factor: usize,
    /// Raises the engine's output to the host rate when `factor` is above 1.
    up: Upsampler,
    /// The engine's output of one chunk, and the same chunk at the host rate.
    engine_out: [Vec<f32>; 2],
    host_out: [Vec<f32>; 2],
    /// Host samples already interpolated that did not fit into the last block, oldest first.
    carry: [[f32; 4]; 2],
    carry_len: usize,
    /// Names this engine in table requests; tables for any other engine are not swapped in.
    engine_id: u32,
    serial: u32,
    live: LiveParams,
    /// The request under way, if any.
    requested: Option<TableRequest>,
    /// Host samples rendered since `requested` was made.
    waited: usize,
    deadline: usize,
    /// Parameters whose tables the engine refused; not asked for again.
    refused: Option<TableParams>,
    /// Old tables that did not fit into the return queue; tried again next block.
    parked: Option<Box<Tables>>,
    /// Pedal positions last applied: sustain, sostenuto, una corda.
    pedals: [f32; 3],
    /// Host samples rendered since a free task was last asked for.
    since_free_ask: usize,
    free_retry: usize,
    peak: f32,
    load: f32,
}

impl AudioCore {
    /// Allocates everything. Call off the audio thread (nih-plug's `initialize`).
    /// `sample_rate` is the host's; the engine is made at a base rate (see [`rate_factor`]).
    pub fn new(sample_rate: f32, config: &EngineConfig, mut links: AudioLinks) -> Self {
        let factor = rate_factor(sample_rate);
        let engine_rate = sample_rate / factor as f32;
        let engine = Engine::new(engine_rate, config);
        links.engines = links.engines.wrapping_add(1);
        links.set_tap_rate(sample_rate);
        let (chunk, host_chunk) = if factor > 1 { (ENGINE_CHUNK, ENGINE_CHUNK * factor) } else { (0, 0) };
        AudioCore {
            engine,
            room: Room::new(engine_rate),
            room_level: 0.0,
            limiter: Limiter::new(sample_rate),
            engine_id: links.engines,
            links,
            sample_rate,
            factor,
            up: Upsampler::new(engine_rate, factor, chunk.max(1)),
            engine_out: [vec![0.0; chunk], vec![0.0; chunk]],
            host_out: [vec![0.0; host_chunk], vec![0.0; host_chunk]],
            carry: [[0.0; 4]; 2],
            carry_len: 0,
            serial: 0,
            live: config.live,
            requested: None,
            waited: 0,
            deadline: (REQUEST_DEADLINE_SECONDS * sample_rate) as usize,
            refused: None,
            parked: None,
            pedals: [0.0; 3],
            since_free_ask: usize::MAX / 2,
            free_retry: (FREE_RETRY_SECONDS * sample_rate) as usize,
            peak: 0.0,
            load: 0.0,
        }
    }

    /// What the background task needs to build tables for this engine. Clones; not for the
    /// audio thread.
    pub fn parts(&self) -> EngineParts {
        EngineParts { instrument: self.engine.instrument().clone(), board: self.engine.board_data().clone(), sample_rate: self.engine_rate(), engine: self.engine_id }
    }

    /// The host's sample rate.
    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// The rate the engine runs at.
    pub fn engine_rate(&self) -> f32 {
        self.sample_rate / self.factor as f32
    }

    /// Host samples per engine sample: 1, 2 or 4.
    pub fn rate_factor(&self) -> usize {
        self.factor
    }

    /// The delay in host samples, to be reported to the host: what the limiter looks ahead
    /// and, above factor 1, what the interpolators take.
    pub fn latency_samples(&self) -> u32 {
        (self.up.delay() + self.limiter.latency()) as u32
    }

    /// Loudness of the room around the piano: 0 none, 1 a small hall.
    pub fn set_room(&mut self, level: f32) {
        self.room_level = level.max(0.0);
    }

    /// The parameters of the tables the engine is running on.
    pub fn table_params(&self) -> TableParams {
        self.engine.tables().params
    }

    /// Parameters whose tables the engine refused, if any.
    pub fn refused(&self) -> Option<TableParams> {
        self.refused
    }

    /// Give the links back, so that a new core (after a change of sample rate) can reuse them.
    pub fn into_links(self) -> AudioLinks {
        self.links
    }

    /// `Some(request)` when tables for `wanted` must be built and no build is under way.
    /// The caller then schedules the build on the background executor.
    pub fn tables_to_request(&mut self, wanted: &TableParams) -> Option<TableRequest> {
        if self.requested.is_some() || *wanted == self.engine.tables().params || Some(*wanted) == self.refused {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let request = TableRequest { engine: self.engine_id, serial: self.serial, params: *wanted };
        self.requested = Some(request);
        self.waited = 0;
        Some(request)
    }

    /// True while handed-back tables wait to be freed: the caller schedules a free task. Asked
    /// every block until they are gone, so that a free task the executor dropped is retried.
    pub fn wants_free(&self) -> bool {
        let queue = &self.links.old_tables;
        self.parked.is_some() || queue.slots() < queue.buffer().capacity()
    }

    /// True when a free task should be scheduled now: tables wait to be freed and the last ask
    /// is at least `FREE_RETRY_SECONDS` of audio ago, so that a stalled background thread does not
    /// get one task per block piled onto its queue.
    pub fn free_task_due(&mut self) -> bool {
        if !self.wants_free() || self.since_free_ask < self.free_retry {
            return false;
        }
        self.since_free_ask = 0;
        true
    }

    /// Start of a block: live parameters, finished tables, events from the GUI.
    pub fn begin_block(&mut self, live: &LiveParams) {
        if *live != self.live {
            self.live = *live;
            self.engine.set_live_params(live);
        }
        if let Some(t) = self.parked.take() {
            self.retire(t);
        }
        while self.parked.is_none() {
            let Ok(answer) = self.links.answers.pop() else { break };
            self.take_answer(answer);
        }
        while let Ok(e) = self.links.gui_events.pop() {
            self.apply(e);
        }
        self.peak = 0.0;
    }

    fn take_answer(&mut self, answer: TableAnswer) {
        let TableAnswer { request, tables } = answer;
        if request.engine != self.engine_id {
            // Asked for by an engine that has been replaced: not for this one.
            if let Some(t) = tables {
                self.retire(t);
            }
            return;
        }
        let ours = self.requested == Some(request);
        if ours {
            self.requested = None;
        }
        // An answer to a request given up after the deadline is still for this engine: used.
        // `None` means the build was skipped; the next block may ask again.
        if let Some(t) = tables {
            let old = self.engine.swap_tables(t);
            // The engine hands tables that do not fit straight back and keeps its own.
            if ours && self.engine.tables().params != request.params {
                self.refused = Some(request.params);
            }
            self.retire(old);
        }
    }

    /// Hand tables to the background task to be freed; park them if its queue is full.
    fn retire(&mut self, t: Box<Tables>) {
        if let Err(rtrb::PushError::Full(t)) = self.links.old_tables.push(t) {
            self.parked = Some(t);
        }
    }

    fn apply(&mut self, e: CoreEvent) {
        match e {
            CoreEvent::NoteOn { note, velocity } if (21..=108).contains(&note) => self.engine.note_on(note, velocity.clamp(0.0, 1.0)),
            CoreEvent::NoteOff { note, velocity } if (21..=108).contains(&note) => self.engine.note_off(note, velocity.clamp(0.0, 1.0)),
            CoreEvent::Pedal { pedal, value } => {
                let value = value.clamp(0.0, 1.0);
                if let Some(i) = PEDALS.iter().position(|p| *p == pedal) {
                    self.pedals[i] = value;
                }
                self.engine.set_pedal(pedal, value);
            }
            _ => {}
        }
    }

    /// Render one host block. `events` are sorted by their sample offset; the block is split at
    /// every offset so that each event takes effect on its own sample.
    pub fn render(&mut self, events: &[(u32, CoreEvent)], left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        if self.factor == 1 {
            self.render_direct(events, &mut left[..n], &mut right[..n]);
        } else {
            self.render_interpolated(events, &mut left[..n], &mut right[..n]);
        }
        self.limiter.process(&mut left[..n], &mut right[..n]);
        // The final output, at the host rate, for the editor's spectrum.
        self.links.tap_block(&left[..n], &right[..n]);
        for v in left[..n].iter().chain(right[..n].iter()) {
            self.peak = self.peak.max(v.abs());
        }
        self.since_free_ask = self.since_free_ask.saturating_add(n);
        // The deadline counts rendered host samples, so it stands still while the host gives
        // fewer than two channels and nothing is rendered.
        if self.requested.is_some() {
            self.waited += n;
            if self.waited >= self.deadline {
                // The request or its answer was lost; let the next block ask again.
                self.requested = None;
            }
        }
    }

    /// Factor 1: the engine renders straight into the host's buffers.
    fn render_direct(&mut self, events: &[(u32, CoreEvent)], left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        let (mut pos, mut i) = (0usize, 0usize);
        while pos < n {
            while i < events.len() && events[i].0 as usize <= pos {
                self.apply(events[i].1);
                i += 1;
            }
            let end = if i < events.len() { (events[i].0 as usize).min(n) } else { n };
            self.engine.process(&mut left[pos..end], &mut right[pos..end]);
            pos = end;
        }
        self.room.process(left, right, self.room_level);
        // Events at or beyond the end of the block take effect with the next block's first sample.
        while i < events.len() {
            self.apply(events[i].1);
            i += 1;
        }
    }

    /// Factor 2 or 4: the engine renders at its base rate and the interpolators raise that to
    /// the host rate. Host blocks of any length work: interpolated samples that do not fit into
    /// this block are carried into the next.
    ///
    /// An event at host sample `t` takes effect at the first engine sample that starts at or
    /// after `t`: that is the rounding, at most `factor - 1` host samples late. Because engine
    /// samples start at fixed host positions, the rounding does not depend on how the host cuts
    /// its blocks. Events keep their order.
    fn render_interpolated(&mut self, events: &[(u32, CoreEvent)], left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        let f = self.factor;
        // First what the last block left over.
        let mut out = self.carry_len.min(n);
        left[..out].copy_from_slice(&self.carry[0][..out]);
        right[..out].copy_from_slice(&self.carry[1][..out]);
        for c in self.carry.iter_mut() {
            c.copy_within(out..self.carry_len, 0);
        }
        self.carry_len -= out;
        // Engine sample 0 of this block lands at host sample `base`.
        let base = out;
        let engine_index = |t: u32| (t as usize).saturating_sub(base).div_ceil(f);
        let wanted = (n - out).div_ceil(f);
        let (mut k, mut i) = (0usize, 0usize);
        while k < wanted {
            let chunk_end = (k + ENGINE_CHUNK).min(wanted);
            let mut pos = k;
            while pos < chunk_end {
                while i < events.len() && engine_index(events[i].0) <= pos {
                    self.apply(events[i].1);
                    i += 1;
                }
                let end = if i < events.len() { engine_index(events[i].0).min(chunk_end) } else { chunk_end };
                let [el, er] = &mut self.engine_out;
                self.engine.process(&mut el[pos - k..end - k], &mut er[pos - k..end - k]);
                pos = end;
            }
            let len = chunk_end - k;
            let [el, er] = &mut self.engine_out;
            self.room.process(&mut el[..len], &mut er[..len], self.room_level);
            let [hl, hr] = &mut self.host_out;
            self.up.process(&el[..len], &er[..len], &mut hl[..len * f], &mut hr[..len * f]);
            let take = (len * f).min(n - out);
            left[out..out + take].copy_from_slice(&hl[..take]);
            right[out..out + take].copy_from_slice(&hr[..take]);
            out += take;
            // Only the last chunk can overshoot, by less than one engine sample.
            let rest = len * f - take;
            self.carry[0][..rest].copy_from_slice(&hl[take..len * f]);
            self.carry[1][..rest].copy_from_slice(&hr[take..len * f]);
            self.carry_len = rest;
            k = chunk_end;
        }
        // Events past the last engine sample rendered take effect before the next one.
        while i < events.len() {
            self.apply(events[i].1);
            i += 1;
        }
    }

    /// Apply the events that did not fit into the block's event buffer, and empty `overflow`.
    pub fn apply_overflow(&mut self, overflow: &mut Overflow) {
        let pedals_now = self.pedals;
        overflow.drain(pedals_now, |e| self.apply(e));
    }

    /// End of a block: publish the snapshot and the meters. `spent` is the time the block took.
    /// A block of no samples (hosts use them to flush parameters) publishes nothing.
    pub fn end_block(&mut self, samples: usize, spent: Duration) {
        if samples == 0 {
            return;
        }
        self.engine.write_vis(self.links.vis.input_buffer_mut());
        self.links.vis.publish();
        // Host samples at the host rate: the share of real time, whatever the factor.
        let block = samples as f32 / self.sample_rate;
        let now = spent.as_secs_f32() / block;
        // First block: take the figure as it is; afterwards smooth over about ten blocks.
        self.load = if self.load == 0.0 { now } else { self.load + 0.1 * (now - self.load) };
        self.links.meters.publish(self.peak, self.load, self.engine.active_strings() as u32, self.engine.active_modes() as u32);
    }

    /// All notes off, pedals up, no vibration. Does not allocate.
    pub fn reset(&mut self) {
        self.engine.reset();
        self.room.reset();
        self.up.reset();
        self.limiter.reset();
        self.carry_len = 0;
    }
}
