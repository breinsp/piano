//! The lock-free links between the audio thread, the GUI and the background task.
//! Each end is owned by exactly one thread.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use piano_engine::{Instrument, Pedal, SoundboardData, TableParams, Tables, VisSnapshot};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::core::CoreEvent;

/// Figures the audio thread publishes for the GUI. Plain atomics, no lock.
#[derive(Default)]
pub struct Meters {
    peak: AtomicU32,
    load: AtomicU32,
    strings: AtomicU32,
    modes: AtomicU32,
}

impl Meters {
    /// Largest absolute sample of the last block, both channels.
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }
    /// Share of real time the last block took to compute, smoothed. 1 = no headroom left.
    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Ordering::Relaxed))
    }
    pub fn strings_awake(&self) -> u32 {
        self.strings.load(Ordering::Relaxed)
    }
    pub fn modes_awake(&self) -> u32 {
        self.modes.load(Ordering::Relaxed)
    }
    pub(crate) fn publish(&self, peak: f32, load: f32, strings: u32, modes: u32) {
        self.peak.store(peak.to_bits(), Ordering::Relaxed);
        self.load.store(load.to_bits(), Ordering::Relaxed);
        self.strings.store(strings, Ordering::Relaxed);
        self.modes.store(modes, Ordering::Relaxed);
    }
}

/// What the background task needs to build tables for one engine.
#[derive(Clone)]
pub struct EngineParts {
    pub instrument: Instrument,
    pub board: SoundboardData,
    pub sample_rate: f32,
    /// Which engine these parts belong to; see [`TableRequest::engine`].
    pub engine: u32,
}

/// A request for tables. `engine` names the engine that asked (a new one is made at every change
/// of sample rate), `serial` the request among that engine's requests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TableRequest {
    pub engine: u32,
    pub serial: u32,
    pub params: TableParams,
}

/// The background task's answer to one request: the tables, or `None` when it did not build them.
pub struct TableAnswer {
    pub(crate) request: TableRequest,
    pub(crate) tables: Option<Box<Tables>>,
}

/// Work for the background executor. `Copy`, so that scheduling it does not allocate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Task {
    /// Build tables for a request and answer it.
    Build(TableRequest),
    /// Free the tables the engine handed back.
    FreeOld,
}

/// The audio thread's ends.
pub struct AudioLinks {
    pub(crate) gui_events: Consumer<CoreEvent>,
    pub(crate) answers: Consumer<TableAnswer>,
    pub(crate) old_tables: Producer<Box<Tables>>,
    pub(crate) vis: triple_buffer::Input<VisSnapshot>,
    pub(crate) meters: Arc<Meters>,
    /// Engines made with these links so far; names the next one.
    pub(crate) engines: u32,
    /// The plugin's final output, mono, for the editor's spectrum.
    tap: Producer<f32>,
    tap_rate: Arc<AtomicU32>,
}

impl AudioLinks {
    /// Write the mono mix `0.5 * (left + right)` of a finished block into the tap, as much as
    /// fits; the rest is dropped. Never waits, never allocates. With no editor reading, the ring
    /// stays full and this returns at once.
    pub fn tap_block(&mut self, left: &[f32], right: &[f32]) {
        let n = left.len().min(right.len()).min(self.tap.slots());
        if n == 0 {
            return;
        }
        if let Ok(chunk) = self.tap.write_chunk_uninit(n) {
            chunk.fill_from_iter(left[..n].iter().zip(&right[..n]).map(|(l, r)| 0.5 * (l + r)));
        }
    }

    /// The host's sample rate of what the tap carries.
    pub fn set_tap_rate(&mut self, rate: f32) {
        self.tap_rate.store(rate.to_bits(), Ordering::Relaxed);
    }

    /// Drop every answer that is waiting. Not for the audio thread: it frees tables.
    pub fn discard_answers(&mut self) {
        while self.answers.pop().is_ok() {}
    }
}

/// Samples the tap holds: over a second at 48 kHz.
pub const TAP_SAMPLES: usize = 65_536;

/// Size of the queue of GUI events.
pub const EVENT_QUEUE: usize = 512;
/// The lowest and highest key the GUI plays.
const KEYS: std::ops::RangeInclusive<u8> = 21..=108;
/// What the GUI can hold at once, and what "All notes off" sends: 88 keys and 3 pedals.
const HOLDABLE: usize = 88 + 3;
/// Free slots kept for releases: no note-on or pedal-down is queued while this few or fewer are
/// free. Room for releasing everything that can be held, plus one "All notes off".
pub const RELEASE_RESERVE: usize = 2 * HOLDABLE;
const PEDALS: [Pedal; 3] = [Pedal::Sustain, Pedal::Sostenuto, Pedal::UnaCorda];

/// The GUI's ends. Also keeps count of what the GUI holds down, so that a note held twice (by the
/// mouse and a key) sounds until both let go, and so that everything held can be released at
/// once.
///
/// Releases always fit into the queue. Presses (note-ons, pedal-downs) are queued only while
/// more than [`RELEASE_RESERVE`] slots are free, and "All notes off" is sent only when no earlier
/// one is still in the queue. So the free slots minus what is held never drop below
/// [`HOLDABLE`] while no "All notes off" is queued, nor below zero while one is: every release
/// finds a slot, also with the audio side stalled. The list of waiting releases is a safety net
/// for events pushed raw with [`GuiLinks::send`], which bypasses the reserve.
pub struct GuiLinks {
    events: Producer<CoreEvent>,
    vis: triple_buffer::Output<VisSnapshot>,
    meters: Arc<Meters>,
    /// How many hands (mouse, computer keys) hold each MIDI note.
    notes: [u32; 128],
    /// How many sources (Space, the latch buttons) hold each pedal down.
    pedals: [u32; 3],
    /// Releases that did not fit into the queue yet, oldest first.
    pending: Vec<CoreEvent>,
    /// Events pushed into the queue so far.
    pushed: u64,
    /// Where the last "All notes off" ends, counted in events pushed (or to be pushed).
    all_off_end: u64,
    tap: Consumer<f32>,
    tap_rate: Arc<AtomicU32>,
}

impl GuiLinks {
    /// Queue an event for the audio thread, raw: no counting, no reserve, nothing kept for later.
    /// False when the queue is full. For tests and the host side; the editor uses the methods
    /// below.
    pub fn send(&mut self, e: CoreEvent) -> bool {
        self.push(e)
    }

    fn push(&mut self, e: CoreEvent) -> bool {
        let ok = self.events.push(e).is_ok();
        if ok {
            self.pushed += 1;
        }
        ok
    }

    /// Events the audio thread has taken out of the queue so far.
    fn consumed(&self) -> u64 {
        self.pushed - (self.events.buffer().capacity() - self.events.slots()) as u64
    }

    /// Send what waits, as far as it fits.
    pub fn flush(&mut self) {
        let mut sent = 0;
        while sent < self.pending.len() && self.push(self.pending[sent]) {
            sent += 1;
        }
        self.pending.drain(..sent);
    }

    /// Releases waiting outside the queue. Zero unless raw sends filled the queue.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// How many hands hold `note`.
    pub fn held(&self, note: u8) -> u32 {
        self.notes.get(note as usize).copied().unwrap_or(0)
    }

    /// Queue a release; if it does not fit, keep it for `flush`.
    fn release(&mut self, e: CoreEvent) {
        self.flush();
        if !self.pending.is_empty() || !self.push(e) {
            self.pending.push(e);
        }
    }

    /// Whether a press may be queued: nothing waits and more than the reserve is free.
    fn room_for_press(&mut self) -> bool {
        self.flush();
        // After `flush` nothing waits while there are free slots, so the first check is
        // belt-and-braces: it keeps presses from overtaking releases should that ever change.
        self.pending.is_empty() && self.events.slots() > RELEASE_RESERVE
    }

    /// Strike a note of the piano and count it as held. False, and nothing sent, while releases
    /// wait or the queue is down to its reserve for releases.
    pub fn note_on(&mut self, note: u8, velocity: f32) -> bool {
        if !KEYS.contains(&note) || !self.room_for_press() {
            return false;
        }
        let sent = self.push(CoreEvent::NoteOn { note, velocity });
        if sent {
            self.notes[note as usize] += 1;
        }
        sent
    }

    /// One hand lets go of `note`; the note-off goes out when no hand holds it any more.
    pub fn note_off(&mut self, note: u8, velocity: f32) {
        let Some(held) = self.notes.get_mut(note as usize) else { return };
        if *held == 0 {
            return;
        }
        *held -= 1;
        if *held == 0 {
            self.release(CoreEvent::NoteOff { note, velocity });
        }
    }

    /// A source presses (`down`) or lets go of pedal `i` (0 sustain, 1 sostenuto, 2 una corda).
    /// The pedal goes down with the first source and up with the last. A press that would put
    /// the pedal down is refused, returning false, when the queue is down to its reserve.
    pub fn pedal(&mut self, i: usize, down: bool) -> bool {
        let Some(&count) = self.pedals.get(i) else { return false };
        let pedal = PEDALS[i];
        if down {
            if count == 0 {
                if !self.room_for_press() || !self.push(CoreEvent::Pedal { pedal, value: 1.0 }) {
                    return false;
                }
            }
            self.pedals[i] += 1;
        } else if count > 0 {
            self.pedals[i] -= 1;
            if count == 1 {
                self.release(CoreEvent::Pedal { pedal, value: 0.0 });
            }
        }
        true
    }

    /// Release every note and pedal the GUI holds.
    pub fn release_all(&mut self) {
        for note in 0..self.notes.len() {
            if self.notes[note] > 0 {
                self.notes[note] = 0;
                self.release(CoreEvent::NoteOff { note: note as u8, velocity: 0.5 });
            }
        }
        for (i, pedal) in PEDALS.iter().enumerate() {
            if self.pedals[i] > 0 {
                self.pedals[i] = 0;
                self.release(CoreEvent::Pedal { pedal: *pedal, value: 0.0 });
            }
        }
    }

    /// Every key of the piano up and every pedal up, whoever holds them. While an earlier one is
    /// still in the queue, only what the GUI has held since is released: the queued one already
    /// lets go of everything before it.
    pub fn all_notes_off(&mut self) {
        if self.all_off_end > self.consumed() {
            self.release_all();
            return;
        }
        self.notes = [0; 128];
        self.pedals = [0; 3];
        for note in KEYS {
            self.release(CoreEvent::NoteOff { note, velocity: 0.5 });
        }
        for pedal in PEDALS {
            self.release(CoreEvent::Pedal { pedal, value: 0.0 });
        }
        self.all_off_end = self.pushed + self.pending.len() as u64;
    }
    /// Hand everything the tap holds to `take`, oldest first, in one or two slices. Returns how
    /// many samples there were.
    pub fn drain_tap(&mut self, mut take: impl FnMut(&[f32])) -> usize {
        let n = self.tap.slots();
        let Ok(chunk) = self.tap.read_chunk(n) else { return 0 };
        let (a, b) = chunk.as_slices();
        take(a);
        if !b.is_empty() {
            take(b);
        }
        chunk.commit_all();
        n
    }

    /// The host's sample rate of the tapped samples; 0 before the first core was made.
    pub fn tap_rate(&self) -> f32 {
        f32::from_bits(self.tap_rate.load(Ordering::Relaxed))
    }

    /// Copy the newest snapshot into `out`.
    pub fn read_vis(&mut self, out: &mut VisSnapshot) {
        out.clone_from(self.vis.read());
    }
    pub fn meters(&self) -> &Meters {
        &self.meters
    }
}

/// Where the main thread leaves the parts of a new engine for the background task. Its lock is
/// held only to move the parts in or out, never during a build.
#[derive(Clone, Default)]
pub struct PartsSlot(Arc<Mutex<Option<EngineParts>>>);

impl PartsSlot {
    pub fn set(&self, parts: EngineParts) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(parts);
    }
    fn take(&self) -> Option<EngineParts> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The background task's ends: it builds tables and frees the ones the engine gave back.
pub struct RebuildLinks {
    answers: Producer<TableAnswer>,
    old_tables: Consumer<Box<Tables>>,
    slot: PartsSlot,
    /// The parts of the newest engine the task has heard of.
    parts: Option<EngineParts>,
}

impl RebuildLinks {
    /// Tell the task what the running engine is made of. Takes effect with the next task.
    pub fn set_parts(&mut self, parts: EngineParts) {
        self.slot.set(parts);
    }

    /// A handle to hand parts over without waiting for a build under way.
    pub fn parts_slot(&self) -> PartsSlot {
        self.slot.clone()
    }

    /// Run one task. Off the audio thread.
    pub fn run(&mut self, task: Task) {
        match task {
            Task::Build(request) => self.rebuild(request),
            Task::FreeOld => {
                self.drop_old_tables();
            }
        }
    }

    /// Build tables for `request` and answer it. Every request is answered, with `None` when
    /// the tables cannot be built for the engine that asked (no parts yet, or the engine has
    /// been replaced). Also frees returned tables. Off the audio thread.
    pub fn rebuild(&mut self, request: TableRequest) {
        self.drop_old_tables();
        if let Some(parts) = self.slot.take() {
            self.parts = Some(parts);
        }
        let tables = match self.parts.as_ref() {
            Some(p) if p.engine == request.engine => Some(Box::new(Tables::build(&p.instrument, &p.board, p.sample_rate, &request.params))),
            _ => None,
        };
        // The queue holds more answers than the audio thread can have requests open, unless the
        // audio thread has stopped taking them. Then the answer is dropped here, and the core's
        // deadline lets it ask again once it runs.
        let _ = self.answers.push(TableAnswer { request, tables });
    }

    /// Free the tables the engine handed back. Returns how many there were.
    pub fn drop_old_tables(&mut self) -> usize {
        let mut n = 0;
        while self.old_tables.pop().is_ok() {
            n += 1;
        }
        n
    }
}

pub struct Links {
    pub audio: AudioLinks,
    pub gui: GuiLinks,
    pub rebuild: RebuildLinks,
}

/// Create all links. Allocates; call once, off the audio thread.
pub fn links() -> Links {
    let (ev_tx, ev_rx) = RingBuffer::new(EVENT_QUEUE);
    let (ans_tx, ans_rx) = RingBuffer::new(4);
    let (old_tx, old_rx) = RingBuffer::new(4);
    let (vis_in, vis_out) = triple_buffer::TripleBuffer::new(&VisSnapshot::default()).split();
    let meters = Arc::new(Meters::default());
    let (tap_tx, tap_rx) = RingBuffer::new(TAP_SAMPLES);
    let tap_rate = Arc::new(AtomicU32::new(0));
    Links {
        audio: AudioLinks { gui_events: ev_rx, answers: ans_rx, old_tables: old_tx, vis: vis_in, meters: meters.clone(), engines: 0, tap: tap_tx, tap_rate: tap_rate.clone() },
        gui: GuiLinks {
            events: ev_tx,
            vis: vis_out,
            meters,
            notes: [0; 128],
            pedals: [0; 3],
            pending: Vec::with_capacity(256),
            pushed: 0,
            all_off_end: 0,
            tap: tap_rx,
            tap_rate,
        },
        rebuild: RebuildLinks { answers: ans_tx, old_tables: old_rx, slot: PartsSlot::default(), parts: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piano_engine::Pedal;

    fn drain(audio: &mut AudioLinks, n: usize) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        while out.len() < n {
            match audio.gui_events.pop() {
                Ok(e) => out.push(e),
                Err(_) => break,
            }
        }
        out
    }

    fn drain_tap(gui: &mut GuiLinks) -> Vec<f32> {
        let mut got = Vec::new();
        gui.drain_tap(|s| got.extend_from_slice(s));
        got
    }

    #[test]
    fn the_tap_carries_the_mono_mix_in_order_with_its_rate() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        audio.set_tap_rate(96_000.0);
        assert_eq!(gui.tap_rate(), 96_000.0);
        let left: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let right: Vec<f32> = (0..1000).map(|i| -0.5 * i as f32).collect();
        audio.tap_block(&left[..600], &right[..600]);
        audio.tap_block(&left[600..], &right[600..]);
        let got = drain_tap(&mut gui);
        assert_eq!(got.len(), 1000);
        for (i, v) in got.iter().enumerate() {
            assert_eq!(*v, 0.5 * (i as f32 - 0.5 * i as f32), "sample {i}");
        }
        assert!(drain_tap(&mut gui).is_empty(), "nothing twice");
    }

    #[test]
    fn a_full_tap_drops_what_does_not_fit_without_waiting() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        let block = vec![1.0f32; 5000];
        // Nobody reads: 14 blocks are more than the ring holds.
        for _ in 0..14 {
            audio.tap_block(&block, &block);
        }
        audio.tap_block(&[2.0; 10], &[2.0; 10]);
        let got = drain_tap(&mut gui);
        assert_eq!(got.len(), TAP_SAMPLES, "the ring is full, the rest was dropped");
        assert!(got.iter().all(|v| *v == 1.0), "the newest block did not fit and was dropped");
        audio.tap_block(&[3.0; 10], &[3.0; 10]);
        assert_eq!(drain_tap(&mut gui), vec![3.0; 10], "once read, it takes samples again");
    }

    #[test]
    fn note_ons_leave_room_for_releases() {
        let l = links();
        let mut gui = l.gui;
        let mut played = 0;
        while gui.note_on(60, 0.5) {
            played += 1;
        }
        assert_eq!(played, EVENT_QUEUE - RELEASE_RESERVE, "note-ons stop while the reserve is all that is left");
        gui.all_notes_off();
        assert!(!gui.note_on(61, 0.5), "no new note while releases are queued");
    }

    #[test]
    fn releases_that_do_not_fit_are_sent_later() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        // Something else filled the queue to the brim.
        while gui.send(CoreEvent::NoteOn { note: 60, velocity: 0.5 }) {}
        gui.all_notes_off();
        let mut releases = Vec::new();
        for _ in 0..10 {
            drain(&mut audio, 40);
            gui.flush();
            releases.extend(drain(&mut audio, usize::MAX).into_iter().filter(|e| !matches!(e, CoreEvent::NoteOn { .. })));
        }
        assert_eq!(releases.len(), 88 + 3, "every note-off and pedal-up of All notes off arrives");
        assert_eq!(releases.last(), Some(&CoreEvent::Pedal { pedal: Pedal::UnaCorda, value: 0.0 }), "in order");
    }

    #[test]
    fn no_note_on_while_releases_wait() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        // Raw sends bypass the reserve and fill the queue to the brim.
        while gui.send(CoreEvent::NoteOn { note: 60, velocity: 0.5 }) {}
        gui.all_notes_off();
        assert!(gui.pending() > 0);
        // The audio side takes some, though not enough for every waiting release.
        drain(&mut audio, 50);
        assert!(!gui.note_on(61, 0.5), "refused while releases wait");
        assert!(gui.pending() > 0, "the refused note-on flushed some, not all");
        drain(&mut audio, usize::MAX);
        gui.flush();
        drain(&mut audio, usize::MAX);
        assert!(gui.note_on(61, 0.5), "accepted once nothing waits");
    }

    /// Hold every key and pedal the GUI can hold, then fill the queue with note-ons as far as
    /// the GUI lets it, with the audio side stalled.
    fn hold_everything(gui: &mut GuiLinks) {
        for note in 21..=108u8 {
            assert!(gui.note_on(note, 0.5));
        }
        for i in 0..3 {
            assert!(gui.pedal(i, true));
        }
        while gui.note_on(60, 0.5) {}
    }

    #[test]
    fn everything_held_fits_into_the_queue_however_often_all_notes_off_is_clicked() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        hold_everything(&mut gui);
        for _ in 0..10 {
            gui.all_notes_off();
            assert_eq!(gui.pending(), 0, "nothing waits outside the queue");
        }
        let got = drain(&mut audio, usize::MAX);
        let offs = got.iter().filter(|e| matches!(e, CoreEvent::NoteOff { .. })).count();
        assert_eq!(offs, 88, "one All notes off went out, the repeats while it was queued added nothing");
        gui.flush();
        assert_eq!(gui.pending(), 0);
        assert!(drain(&mut audio, usize::MAX).is_empty(), "nothing was left unsent after one drain");

        // With the first one consumed, a click goes out again; with keys held behind a queued
        // one, a repeat releases those keys.
        gui.all_notes_off();
        assert!(gui.note_on(60, 0.5));
        gui.all_notes_off();
        let got = drain(&mut audio, usize::MAX);
        assert_eq!(got.len(), 91 + 1 + 1, "{got:?}");
        assert_eq!(got.last(), Some(&CoreEvent::NoteOff { note: 60, velocity: 0.5 }));
    }

    #[test]
    fn releases_after_all_notes_off_still_fit() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        hold_everything(&mut gui);
        // Let go of everything one by one, then All notes off, audio still stalled.
        for note in 21..=108u8 {
            while gui.held(note) > 0 {
                gui.note_off(note, 0.5);
            }
        }
        for i in 0..3 {
            gui.pedal(i, false);
        }
        gui.all_notes_off();
        assert_eq!(gui.pending(), 0);
        // Hold everything again behind it, as far as the reserve lets presses in, then close.
        drain(&mut audio, 200);
        while gui.note_on(60, 0.5) {}
        gui.release_all();
        assert_eq!(gui.pending(), 0);
    }

    /// With the audio side stalled: hold everything, let go of it one by one, click All notes off.
    /// The sequence that needs the full reserve. Leaves the queue full.
    fn hold_release_all_off(gui: &mut GuiLinks) {
        hold_everything(gui);
        for note in 21..=108u8 {
            while gui.held(note) > 0 {
                gui.note_off(note, 0.5);
            }
        }
        for i in 0..3 {
            gui.pedal(i, false);
        }
        gui.all_notes_off();
    }

    #[test]
    fn closing_with_a_full_queue_leaves_nothing_waiting() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        hold_release_all_off(&mut gui);
        assert_eq!(gui.pending(), 0);
        // The audio side takes a little; the GUI holds again as far as it may, then closes.
        drain(&mut audio, 200);
        while gui.note_on(60, 0.5) {}
        gui.release_all();
        assert_eq!(gui.pending(), 0);
    }

    #[test]
    fn pedal_downs_count_against_the_reserve() {
        let l = links();
        let mut gui = l.gui;
        while gui.note_on(60, 0.5) {}
        assert!(!gui.pedal(0, true), "no room left outside the reserve");
        gui.pedal(0, false);
        assert_eq!(gui.pending(), 0);
    }

    #[test]
    fn a_note_held_twice_is_released_by_the_last_hand() {
        let l = links();
        let (mut gui, mut audio) = (l.gui, l.audio);
        assert!(gui.note_on(60, 0.5));
        assert!(gui.note_on(60, 0.5));
        gui.note_off(60, 0.5);
        assert_eq!(drain(&mut audio, 10).len(), 2, "no note-off yet");
        gui.note_off(60, 0.5);
        gui.note_off(60, 0.5);
        assert_eq!(drain(&mut audio, 10), vec![CoreEvent::NoteOff { note: 60, velocity: 0.5 }], "one note-off, none for a note not held");
        gui.pedal(0, true);
        gui.pedal(0, true);
        gui.pedal(0, false);
        gui.release_all();
        assert_eq!(
            drain(&mut audio, 10),
            vec![CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 }, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.0 }]
        );
    }
}
