//! The engine: public API, per-sample loop, active set and mechanical noise.

use crate::action::{Action, Pedal};
use crate::along::AlongState;
use crate::board::Board;
use crate::geometry::N_KEYS;
use crate::hammer::{Felt, Hammer};
use crate::instrument::Instrument;
use crate::kernels::{Kernels, PlaneStep, StrCoef, DOFS, FORCES, NODES};
use crate::rng::Rng;
use crate::soundboard_data::SoundboardData;
use crate::tables::{TableParams, Tables, NO_PLANE, NO_STRING};
use crate::vis::VisSnapshot;

/// Samples between control-rate updates (dampers, pedals, wake and sleep).
pub const CONTROL_PERIOD: usize = 32;
/// Pascals at the microphones to digital full scale: full scale is 10.5 Pa, about 114 dB SPL.
pub const PA_TO_FS: f32 = 0.095;
/// Angle by which the strings bend down over the bridge, rad (1.1 degrees; makers set 1 to 1.5):
/// the share of a string's pull that presses the bridge down.
pub const DOWNBEARING: f32 = 0.02;
/// Hammer velocity at MIDI velocity 1.0, m/s.
pub const MAX_HAMMER_VELOCITY: f32 = 6.0;

/// Speed at which a key struck at `velocity` (0..1) throws its hammer, m/s.
pub fn hammer_speed(velocity: f32, curve: f32) -> f64 {
    (MAX_HAMMER_VELOCITY * velocity.clamp(0.0, 1.0).powf(curve)) as f64
}

/// A string may sleep once its modal velocity falls below this, m/s.
const SLEEP_VELOCITY: f32 = 5.0e-6;
/// Below this modal velocity, m/s, strings under their damper are left to the note's resting
/// string: about 60 dB under a string struck mezzo-forte.
const SETTLED_VELOCITY: f32 = 1.0e-3;
/// A damper engaged at least this far lies on its strings.
const RESTS: f32 = 0.999;
/// Bridge acceleration that wakes a string that can follow it, m/s².
const WAKE_ACCEL: f32 = 2.0e-3;
/// The soundboard is cleared below this raw energy once nothing drives it.
const BOARD_SLEEP: f64 = 1.0e-26;
/// Tension modulation switches off below this relative tension change.
const TM_OFF: f32 = 1.0e-8;
/// Per-mode velocity of the noise a lifting damper leaves on its string, m/s.
const PEDAL_KICK_VELOCITY: f32 = 2.0e-4;
/// Largest mode count of one plane (the Ultra cap); sizes the state buffers.
const MAX_PLANE_MODES: usize = 200;
const PULSES: usize = 16;
const SEED: u32 = 0x5EED;

/// Parameters that take effect immediately or at the next strike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveParams {
    /// Linear output gain.
    pub volume: f32,
    /// Exponent mapping MIDI velocity to hammer velocity.
    pub velocity_curve: f32,
    /// Scales felt stiffness.
    pub hardness: f32,
    /// Scales how strongly strings drive the soundboard (0.25–4).
    pub bridge_coupling: f32,
    /// Levels of the Player, Close and Room microphone sets.
    pub mic_levels: [f32; 3],
    /// 1 = full stereo, 0 = mono.
    pub stereo_width: f32,
    pub action_noise: f32,
    pub pedal_noise: f32,
}

impl Default for LiveParams {
    fn default() -> Self {
        LiveParams {
            volume: 1.0,
            velocity_curve: 2.1,
            hardness: 1.0,
            bridge_coupling: 1.0,
            mic_levels: [1.0, 1.0, 0.0],
            stereo_width: 1.0,
            action_noise: 1.0,
            pedal_noise: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct EngineConfig {
    pub tables: TableParams,
    pub live: LiveParams,
}

/// A sin² force pulse on the keybed.
#[derive(Clone, Copy)]
struct Pulse {
    left: u32,
    total: u32,
    amp: f32,
}

const NO_PULSE: Pulse = Pulse { left: 0, total: 1, amp: 0.0 };

/// Flushes denormals to zero for the lifetime of the guard.
pub(crate) struct DenormalGuard {
    #[cfg(target_arch = "x86_64")]
    saved: u32,
}

impl DenormalGuard {
    #[allow(deprecated)]
    pub(crate) fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
            // Safety: SSE is part of the x86_64 baseline. Bits 15 and 6 are FTZ and DAZ.
            let saved = unsafe { _mm_getcsr() };
            unsafe { _mm_setcsr(saved | 0x8040) };
            DenormalGuard { saved }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            DenormalGuard {}
        }
    }
}

impl Drop for DenormalGuard {
    #[allow(deprecated)]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        // Safety: restores the value read in `new`.
        unsafe {
            std::arch::x86_64::_mm_setcsr(self.saved)
        };
    }
}

/// What one awake string needs every sample, gathered when the awake set changes.
#[derive(Clone, Copy, Default)]
struct StringStep {
    string: usize,
    /// Its planes in `Engine::steps`: `first_step..first_step + planes`.
    first_step: usize,
    planes: usize,
    /// The two bridge nodes and weights its planes share: the first plane drives them up and
    /// down, the second across the strings, `NODES` degrees of freedom further on.
    node_a: usize,
    node_b: usize,
    wa: f32,
    wb: f32,
    /// Tension, N.
    t0: f32,
    /// First mode of its first plane and how many set its lengthwise modes going; none if it has
    /// no such mode within hearing.
    off: usize,
    parents: usize,
}

fn key_of(midi_note: u8) -> Option<usize> {
    (21..=108).contains(&midi_note).then(|| midi_note as usize - 21)
}

fn clamp_live(p: &LiveParams) -> LiveParams {
    LiveParams { bridge_coupling: p.bridge_coupling.clamp(0.25, 4.0), ..*p }
}

pub struct Engine {
    sample_rate: f32,
    dt: f64,
    inst: Instrument,
    board_data: SoundboardData,
    tables: Box<Tables>,
    k: Kernels,
    live: LiveParams,
    /// Mode displacements and per-sample increments of every string plane.
    x: Vec<f32>,
    w: Vec<f32>,
    /// ρ with the current damper engagement folded in.
    rho: Vec<f32>,
    board: Board,
    /// Forces on the bridge gathered for the next soundboard step.
    node_f: [f32; FORCES],
    /// Largest acceleration of each degree of freedom since the last maintenance pass.
    node_peak: [f32; DOFS],
    hammers: Vec<Hammer>,
    /// Relative tension change of each string, from the previous sample.
    tau: Vec<f32>,
    tm_on: Vec<bool>,
    /// Each string's lengthwise motion, worked out while `tm_on`.
    along: Vec<AlongState>,
    /// Scratch for `Kernels::neighbours`.
    scratch: Vec<f32>,
    active: Vec<bool>,
    active_list: Vec<u16>,
    /// The planes of the awake strings in memory order, handed to `Kernels::steps` each sample.
    steps: Vec<PlaneStep>,
    /// The awake strings in `active_list` order, the order their forces are summed in.
    string_steps: Vec<StringStep>,
    /// Index in `steps` of each awake string's first plane.
    first_step: Vec<usize>,
    /// The active set changed since `steps` and `string_steps` were last built.
    steps_stale: bool,
    action: Action,
    pulses: [Pulse; PULSES],
    /// Keybed impulse of each key's last strike, N·s, before the noise level.
    strike_impulse: [f32; N_KEYS],
    pedal_kick: f32,
    rng: Rng,
    ctl: usize,
    ctl_count: u32,
    silent: bool,
}

impl Engine {
    /// Build an engine with the built-in concert grand and its soundboard.
    pub fn new(sample_rate: f32, config: &EngineConfig) -> Self {
        // Generated by `cargo run --release -p piano-soundboard`.
        static SOUNDBOARD: &[u8] = include_bytes!("../../../assets/soundboard.bin");
        let board = SoundboardData::from_bytes(SOUNDBOARD).expect("embedded soundboard is corrupt; regenerate it");
        Self::with_parts(sample_rate, Instrument::concert_grand(), board, config)
    }

    /// Build an engine from explicit parts. Allocates everything it will ever need.
    pub fn with_parts(sample_rate: f32, inst: Instrument, board_data: SoundboardData, cfg: &EngineConfig) -> Self {
        let tables = Box::new(Tables::build(&inst, &board_data, sample_rate, &cfg.tables));
        let n_strings = tables.strings.len();
        let cap = n_strings * 2 * MAX_PLANE_MODES;
        let n = tables.n_modes();
        assert!(n <= cap);
        let buffer = || {
            let mut v = Vec::with_capacity(cap);
            v.resize(n, 0.0f32);
            v
        };
        let mut has_damper = [false; N_KEYS];
        for (key, note) in tables.notes.iter().enumerate() {
            has_damper[key] = note.has_damper;
        }
        let mut e = Engine {
            sample_rate,
            dt: 1.0 / sample_rate as f64,
            k: Kernels::detect(),
            live: clamp_live(&cfg.live),
            x: buffer(),
            w: buffer(),
            rho: buffer(),
            board: Board::new(tables.b_rho.len()),
            node_f: [0.0; FORCES],
            node_peak: [0.0; DOFS],
            hammers: vec![Hammer::idle(); n_strings],
            tau: vec![0.0; n_strings],
            tm_on: vec![false; n_strings],
            along: vec![AlongState::default(); n_strings],
            scratch: vec![0.0; MAX_PLANE_MODES + 16],
            active: vec![false; n_strings],
            active_list: Vec::with_capacity(n_strings),
            steps: Vec::with_capacity(2 * n_strings),
            string_steps: Vec::with_capacity(n_strings),
            first_step: vec![0; n_strings],
            steps_stale: true,
            action: Action::new(has_damper),
            pulses: [NO_PULSE; PULSES],
            strike_impulse: [0.0; N_KEYS],
            pedal_kick: 0.0,
            rng: Rng::new(SEED),
            ctl: 0,
            ctl_count: 0,
            silent: true,
            inst,
            board_data,
            tables,
        };
        e.refresh_all_rho();
        e.board.set_mix(&e.tables, e.live.mic_levels, e.live.stereo_width);
        e
    }

    pub fn tables(&self) -> &Tables {
        &self.tables
    }

    pub fn instrument(&self) -> &Instrument {
        &self.inst
    }

    pub fn board_data(&self) -> &SoundboardData {
        &self.board_data
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn active_strings(&self) -> usize {
        self.active_list.len()
    }

    /// Modes in all planes of the awake strings, padding included: the work of one sample.
    /// A diagnostic; not used by `process`.
    pub fn active_modes(&self) -> usize {
        let t = &*self.tables;
        let plane_len = |pi: usize| if pi == NO_PLANE { 0 } else { t.planes[pi].len };
        self.active_list.iter().map(|&si| t.strings[si as usize].planes.iter().map(|&pi| plane_len(pi)).sum::<usize>()).sum()
    }

    pub fn hammers_active(&self) -> usize {
        self.hammers.iter().filter(|h| h.active).count()
    }

    /// Strike a key. `midi_note` 21..=108, `velocity` 0..1.
    pub fn note_on(&mut self, midi_note: u8, velocity: f32) {
        let Some(key) = key_of(midi_note) else { return };
        if velocity <= 0.0 {
            return self.note_off(midi_note, 0.5);
        }
        self.action.key_on(key);
        self.refresh_rho(key);
        self.lift_off(key);
        let v_h = hammer_speed(velocity, self.live.velocity_curve);
        let note = self.tables.notes[key];
        // Una corda: softer felt, and three-string notes are struck on two strings only.
        let shifted = self.action.una_corda >= 0.5 && note.n_strings == 3;
        let felt_scale = (self.live.hardness * (1.0 - 0.4 * self.action.una_corda)) as f64;
        let mut momentum = 0.0f64;
        for j in 0..note.n_strings {
            let si = note.first_string + j;
            self.activate(si);
            if shifted && j == 0 {
                continue;
            }
            let s = self.tables.strings[si];
            // Strike-point displacement now, and how much it moved in the last sample.
            let (mut ys, mut dys) = (0.0f64, 0.0f64);
            for pi in s.planes {
                if pi == NO_PLANE {
                    continue;
                }
                let pl = self.tables.planes[pi];
                let r = pl.off..pl.off + pl.len;
                ys += (self.k.dot)(&self.tables.phi[r.clone()], &self.x[r.clone()]) as f64;
                dys += (self.k.dot)(&self.tables.phi[r.clone()], &self.w[r]) as f64;
            }
            let felt = Felt::for_blow(s.felt_k * felt_scale, s.felt_p, s.felt_loss, v_h);
            self.hammers[si].strike(ys, ys - dys, v_h, self.dt, s.hammer_mass, felt);
            self.tm_on[si] = self.tables.params.tension_scale > 0.0;
            momentum += s.hammer_mass * v_h;
        }
        self.strike_impulse[key] = 0.25 * momentum as f32;
        self.push_pulse(self.strike_impulse[key] * self.live.action_noise, 0.002);
    }

    pub fn note_off(&mut self, midi_note: u8, velocity: f32) {
        let Some(key) = key_of(midi_note) else { return };
        if !self.action.key_down[key] {
            return;
        }
        self.action.key_off(key, velocity);
        // Key-up and damper landing: a smaller impulse than the key's strike.
        // The fixed-size knock alone was larger than the strike of a soft treble note,
        // whose light hammer carries little momentum.
        let up = 2.0e-3 * (0.3 + velocity.clamp(0.0, 1.0));
        self.push_pulse(up.min(self.strike_impulse[key]) * self.live.action_noise, 0.003);
    }

    /// Set a pedal position, 0 (up) to 1 (down).
    pub fn set_pedal(&mut self, pedal: Pedal, value: f32) {
        let v = value.clamp(0.0, 1.0);
        if pedal == Pedal::Sustain {
            // Dampers leaving the strings make a faint rustle; see `apply_pedal_kick`.
            let old = self.action.sustain;
            if v > old && old < 0.65 && v > 0.35 {
                self.pedal_kick += (v.min(0.65) - old.max(0.35)) / 0.30;
            }
        }
        self.action.set_pedal(pedal, v);
    }

    pub fn set_live_params(&mut self, p: &LiveParams) {
        let remix = p.mic_levels != self.live.mic_levels || p.stereo_width != self.live.stereo_width;
        self.live = clamp_live(p);
        if remix {
            self.board.set_mix(&self.tables, self.live.mic_levels, self.live.stereo_width);
        }
    }

    /// Install tables built off the audio thread and return the old ones, to be
    /// dropped off the audio thread. Tables for another sample rate or soundboard
    /// are refused and handed straight back. A retune keeps all vibration; a
    /// change of quality clears it. Never allocates.
    pub fn swap_tables(&mut self, mut t: Box<Tables>) -> Box<Tables> {
        let fits = t.sample_rate == self.sample_rate
            && t.b_rho.len() == self.tables.b_rho.len()
            && t.strings.len() == self.tables.strings.len()
            && t.n_modes() <= self.x.capacity();
        if !fits {
            return t;
        }
        let keep = self.tables.same_layout(&t);
        std::mem::swap(&mut self.tables, &mut t);
        self.steps_stale = true;
        if !keep {
            let n = self.tables.n_modes();
            self.x.resize(n, 0.0);
            self.w.resize(n, 0.0);
            self.rho.resize(n, 0.0);
            self.clear_vibration();
        }
        self.refresh_all_rho();
        self.board.set_mix(&self.tables, self.live.mic_levels, self.live.stereo_width);
        t
    }

    /// Render one block. Overwrites both buffers, which must have equal length.
    /// Never allocates, locks or does I/O.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let _guard = DenormalGuard::new();
        let n = left.len().min(right.len());
        let gain = PA_TO_FS * self.live.volume;
        let mut i = 0;
        while i < n {
            if self.ctl == 0 {
                self.control();
            }
            let seg = (CONTROL_PERIOD - self.ctl).min(n - i);
            if self.silent {
                left[i..i + seg].fill(0.0);
                right[i..i + seg].fill(0.0);
            } else {
                for j in i..i + seg {
                    let out = self.tick();
                    left[j] = out[0] * gain;
                    right[j] = out[1] * gain;
                }
            }
            self.ctl = (self.ctl + seg) % CONTROL_PERIOD;
            i += seg;
        }
        debug_assert!(left[..n].iter().chain(right[..n].iter()).all(|v| v.is_finite()));
    }

    /// Fill a snapshot of the moving parts for the 3D view.
    pub fn write_vis(&self, out: &mut VisSnapshot) {
        out.key_pos = self.action.key_pos;
        out.hammer_pos = self.action.hammer_pos;
        out.pedals = [self.action.sustain, self.action.sostenuto, self.action.una_corda];
        for key in 0..N_KEYS {
            out.damper_lift[key] = 1.0 - self.action.g[key];
            let s = self.tables.strings[self.tables.notes[key].first_string];
            let pl = self.tables.planes[s.planes[0]];
            for m in 0..4 {
                let i = pl.off + m;
                let kappa = self.tables.kappa[i];
                // Amplitude of a mode from its displacement and increment: x² + (w/θ)², θ² ≈ κ.
                out.string_modes[key][m] =
                    if kappa > 0.0 { (self.x[i] * self.x[i] + self.w[i] * self.w[i] / kappa).sqrt() } else { 0.0 };
            }
        }
    }

    /// Silence everything and return keys and pedals to rest.
    pub fn reset(&mut self) {
        self.clear_vibration();
        self.action.reset();
        self.rng = Rng::new(SEED);
        self.ctl = 0;
        self.ctl_count = 0;
        self.refresh_all_rho();
    }

    /// Total energy of strings, soundboard and hammers in joules.
    /// A diagnostic for tests; not for the audio thread.
    pub fn energy(&self) -> f64 {
        let t = &*self.tables;
        let inc = self.board.node_increment(t);
        let mut e = 0.0f64;
        for pl in &t.planes {
            if !self.active[pl.string] {
                continue;
            }
            // Increment of the bridge under this string over the last step.
            let ws = pl.wa as f64 * inc[pl.node_a] + pl.wb as f64 * inc[pl.node_b];
            let mut s = 0.0f64;
            for i in pl.off..pl.off + pl.len {
                let (x, w) = (self.x[i] as f64, self.w[i] as f64);
                let v = w + t.d[i] as f64 * ws;
                s += v * v + t.kappa[i] as f64 * x * (x - w);
            }
            e += pl.mass as f64 * s;
        }
        e += self.board.raw_energy(t) / self.live.bridge_coupling as f64;
        e /= 2.0 * self.dt * self.dt;
        for h in &self.hammers {
            e += h.energy(self.dt);
        }
        e
    }

    /// Vertical force the strings of one note put on the bridge right now, newtons: that of
    /// their first planes. A probe for tests.
    pub fn bridge_force(&self, midi_note: u8) -> f32 {
        let Some(key) = key_of(midi_note) else { return 0.0 };
        let note = self.tables.notes[key];
        let mut f = 0.0f32;
        for si in note.first_string..note.first_string + note.n_strings {
            let pl = self.tables.planes[self.tables.strings[si].planes[0]];
            let r = pl.off..pl.off + pl.len;
            f += (self.k.dot)(&self.tables.c[r.clone()], &self.x[r]);
        }
        f
    }

    fn clear_vibration(&mut self) {
        self.x.fill(0.0);
        self.w.fill(0.0);
        self.board.reset();
        self.node_f = [0.0; FORCES];
        self.node_peak = [0.0; DOFS];
        for h in self.hammers.iter_mut() {
            *h = Hammer::idle();
        }
        self.tau.fill(0.0);
        self.tm_on.fill(false);
        self.along.fill(AlongState::default());
        self.active.fill(false);
        self.active_list.clear();
        self.steps_stale = true;
        self.pulses = [NO_PULSE; PULSES];
        self.strike_impulse = [0.0; N_KEYS];
        self.pedal_kick = 0.0;
        self.silent = true;
    }

    fn activate(&mut self, si: usize) {
        if !self.active[si] {
            self.active[si] = true;
            self.active_list.push(si as u16);
            self.steps_stale = true;
        }
        self.silent = false;
    }

    /// The damper of `key` leaves its strings: whatever motion the resting string that stood for
    /// them has goes on in each of them.
    fn lift_off(&mut self, key: usize) {
        let note = self.tables.notes[key];
        if note.resting == NO_STRING || !self.active[note.resting] {
            return;
        }
        let from = self.tables.planes[self.tables.strings[note.resting].planes[0]];
        for si in note.first_string..note.first_string + note.n_strings {
            let to = self.tables.planes[self.tables.strings[si].planes[0]];
            let n = from.len.min(to.len);
            self.x.copy_within(from.off..from.off + n, to.off);
            self.w.copy_within(from.off..from.off + n, to.off);
            self.activate(si);
        }
        self.x[from.off..from.off + from.len].fill(0.0);
        self.w[from.off..from.off + from.len].fill(0.0);
        self.active[note.resting] = false;
        self.active_list.retain(|si| *si as usize != note.resting);
        self.steps_stale = true;
    }

    /// The strings of `key` lie under their damper and are nearly still: their common motion goes
    /// on in the note's resting string, and they fall asleep.
    fn settle(&mut self, key: usize) {
        let note = self.tables.notes[key];
        let to = self.tables.planes[self.tables.strings[note.resting].planes[0]];
        self.x[to.off..to.off + to.len].fill(0.0);
        self.w[to.off..to.off + to.len].fill(0.0);
        let share = 1.0 / note.n_strings as f32;
        for si in note.first_string..note.first_string + note.n_strings {
            let planes = self.tables.strings[si].planes;
            let from = self.tables.planes[planes[0]];
            for i in 0..to.len.min(from.len) {
                self.x[to.off + i] += share * self.x[from.off + i];
                self.w[to.off + i] += share * self.w[from.off + i];
            }
            for pi in planes.into_iter().filter(|pi| *pi != NO_PLANE) {
                let pl = self.tables.planes[pi];
                self.x[pl.off..pl.off + pl.len].fill(0.0);
                self.w[pl.off..pl.off + pl.len].fill(0.0);
            }
            self.active[si] = false;
            self.tm_on[si] = false;
            self.along[si] = AlongState::default();
            self.tau[si] = 0.0;
        }
        let active = &self.active;
        self.active_list.retain(|si| active[*si as usize]);
        self.steps_stale = true;
        self.activate(note.resting);
    }

    /// Settle every note whose strings have almost died away under their damper.
    fn settle_damped(&mut self) {
        let limit = (SETTLED_VELOCITY * self.dt as f32).powi(2);
        for key in 0..N_KEYS {
            let note = self.tables.notes[key];
            let strings = note.first_string..note.first_string + note.n_strings;
            if note.resting == NO_STRING || self.action.g[key] < RESTS || !self.active[strings.clone()].contains(&true) {
                continue;
            }
            let mut energy = 0.0f32;
            for si in strings.clone() {
                for pi in self.tables.strings[si].planes.into_iter().filter(|pi| *pi != NO_PLANE) {
                    let pl = self.tables.planes[pi];
                    let r = pl.off..pl.off + pl.len;
                    energy = energy.max((self.k.energy)(&self.x[r.clone()], &self.w[r.clone()], &self.tables.kappa[r]));
                }
            }
            if energy < limit && !strings.clone().any(|si| self.hammers[si].active) {
                self.settle(key);
            }
        }
    }

    /// Whether a moving bridge sets string `si` going: a note's own strings while their damper is
    /// off them, their resting string while it is on and all of them are asleep.
    fn follows_bridge(&self, si: usize) -> bool {
        let key = self.tables.strings[si].note;
        let note = self.tables.notes[key];
        let damped = self.action.g[key] >= RESTS;
        if si == note.resting {
            damped && !self.active[note.first_string..note.first_string + note.n_strings].contains(&true)
        } else {
            !damped
        }
    }

    /// Recompute ρ of one note's strings for its current damper engagement.
    fn refresh_rho(&mut self, key: usize) {
        let g = self.action.g[key];
        let note = self.tables.notes[key];
        for si in note.first_string..note.first_string + note.n_strings {
            for pi in self.tables.strings[si].planes {
                if pi == NO_PLANE {
                    continue;
                }
                let pl = self.tables.planes[pi];
                for i in pl.off..pl.off + pl.len {
                    self.rho[i] = self.tables.rho0[i] * (1.0 - g * self.tables.dmp[i]);
                }
            }
        }
    }

    fn refresh_all_rho(&mut self) {
        // The resting strings' ρ has their damper in it and never changes.
        self.rho.copy_from_slice(&self.tables.rho0);
        for key in 0..N_KEYS {
            self.refresh_rho(key);
        }
    }

    /// Queue a sin² force pulse on the keybed carrying `impulse` newton-seconds.
    fn push_pulse(&mut self, impulse: f32, seconds: f32) {
        if impulse <= 0.0 {
            return;
        }
        let total = ((seconds * self.sample_rate) as u32).max(2);
        // Reuse the slot that is free or closest to finishing.
        let slot = (0..PULSES).min_by_key(|i| self.pulses[*i].left).unwrap();
        self.pulses[slot] = Pulse { left: total, total, amp: 2.0 * impulse / seconds };
        self.silent = false;
    }

    /// Dampers leaving the strings: a small random velocity on the low modes of
    /// every damped string, plus a thump from the pedal mechanism.
    fn apply_pedal_kick(&mut self) {
        let amount = self.pedal_kick.min(1.0) * self.live.pedal_noise;
        self.pedal_kick = 0.0;
        if amount <= 0.0 {
            return;
        }
        let amp = amount * PEDAL_KICK_VELOCITY * self.dt as f32;
        for key in 0..N_KEYS {
            let note = self.tables.notes[key];
            if !note.has_damper {
                continue;
            }
            for si in note.first_string..note.first_string + note.n_strings {
                let pl = self.tables.planes[self.tables.strings[si].planes[0]];
                for i in pl.off..pl.off + pl.len.min(8) {
                    self.w[i] += amp * self.rng.gauss();
                }
                self.activate(si);
            }
        }
        self.push_pulse(4.0e-3 * amount, 0.004);
    }

    /// Control-rate work: dampers, pedal noise, and every second pass wake and sleep.
    fn control(&mut self) {
        let mut changed = self.action.tick(CONTROL_PERIOD as f32 / self.sample_rate);
        while changed != 0 {
            let key = changed.trailing_zeros() as usize;
            changed &= changed - 1;
            self.refresh_rho(key);
            if self.action.g[key] < RESTS {
                self.lift_off(key);
            }
        }
        if self.pedal_kick > 0.0 {
            self.apply_pedal_kick();
        }
        self.ctl_count = self.ctl_count.wrapping_add(1);
        if self.ctl_count % 2 == 0 {
            self.maintain();
        }
    }

    /// Put quiet strings to sleep, wake undamped and resting strings whose bridge is moving,
    /// and switch the whole engine off when nothing is left.
    fn maintain(&mut self) {
        self.settle_damped();
        let t = &*self.tables;
        let dt = self.dt as f32;
        let sleep_energy = (SLEEP_VELOCITY * dt) * (SLEEP_VELOCITY * dt);
        let wake = WAKE_ACCEL * dt * dt;
        let mut i = 0;
        while i < self.active_list.len() {
            let si = self.active_list[i] as usize;
            let s = t.strings[si];
            let mut energy = 0.0f32;
            for pi in s.planes {
                if pi == NO_PLANE {
                    continue;
                }
                let pl = t.planes[pi];
                let r = pl.off..pl.off + pl.len;
                energy += (self.k.energy)(&self.x[r.clone()], &self.w[r.clone()], &t.kappa[r]);
            }
            let pl0 = t.planes[s.planes[0]];
            let bridge = self.node_peak[pl0.node_a].max(self.node_peak[pl0.node_b]);
            let driven = bridge > wake && self.follows_bridge(si);
            let struck = self.hammers[si].active;
            if self.tm_on[si] && !struck && self.tau[si] < TM_OFF {
                self.tm_on[si] = false;
                self.along[si] = AlongState::default();
                self.tau[si] = 0.0;
            }
            if energy < sleep_energy && !struck && !driven {
                for pi in s.planes {
                    if pi == NO_PLANE {
                        continue;
                    }
                    let pl = t.planes[pi];
                    self.x[pl.off..pl.off + pl.len].fill(0.0);
                    self.w[pl.off..pl.off + pl.len].fill(0.0);
                }
                self.active[si] = false;
                self.tm_on[si] = false;
                self.along[si] = AlongState::default();
                self.tau[si] = 0.0;
                self.active_list.swap_remove(i);
                self.steps_stale = true;
            } else {
                i += 1;
            }
        }
        for si in 0..t.strings.len() {
            if self.active[si] || !self.follows_bridge(si) {
                continue;
            }
            let pl0 = t.planes[t.strings[si].planes[0]];
            if self.node_peak[pl0.node_a].max(self.node_peak[pl0.node_b]) > wake {
                self.active[si] = true;
                self.active_list.push(si as u16);
                self.steps_stale = true;
            }
        }
        self.node_peak = [0.0; DOFS];
        let idle = self.active_list.is_empty() && self.pulses.iter().all(|p| p.left == 0);
        if idle && self.board.raw_energy(t) < BOARD_SLEEP {
            self.board.reset();
            self.node_f = [0.0; FORCES];
            self.silent = true;
        }
    }

    /// List the planes of the awake strings in memory order, and the strings
    /// themselves in `active_list` order. Allocation-free: both lists have room
    /// for every string and plane.
    fn build_steps(&mut self) {
        let t = &*self.tables;
        self.steps.clear();
        // Strings and their planes are laid out in string order.
        for si in 0..t.strings.len() {
            if !self.active[si] {
                continue;
            }
            self.first_step[si] = self.steps.len();
            for pi in t.strings[si].planes {
                if pi != NO_PLANE {
                    let pl = t.planes[pi];
                    self.steps.push(PlaneStep { off: pl.off, len: pl.len, ..PlaneStep::default() });
                }
            }
        }
        self.string_steps.clear();
        for &si in &self.active_list {
            let si = si as usize;
            let s = t.strings[si];
            let pl0 = t.planes[s.planes[0]];
            let planes = if s.planes[1] == NO_PLANE { 1 } else { 2 };
            // Both planes of a string share its two bridge nodes and weights, in their own directions.
            debug_assert!(planes == 1 || {
                let pl1 = t.planes[s.planes[1]];
                (pl1.node_a, pl1.node_b, pl1.wa, pl1.wb) == (pl0.node_a + NODES, pl0.node_b + NODES, pl0.wa, pl0.wb)
            });
            self.string_steps.push(StringStep {
                string: si,
                first_step: self.first_step[si],
                planes,
                node_a: pl0.node_a,
                node_b: pl0.node_b,
                wa: pl0.wa,
                wb: pl0.wb,
                t0: s.t0,
                off: pl0.off,
                parents: if t.along[si].any() { pl0.parents } else { 0 },
            });
        }
        self.steps_stale = false;
    }

    /// Advance the whole instrument by one sample. Returns the stereo pressure in pascals.
    fn tick(&mut self) -> [f32; 2] {
        let mut f_kb = 0.0f32;
        for p in self.pulses.iter_mut() {
            if p.left > 0 {
                let phase = std::f32::consts::PI * (p.total - p.left) as f32 / p.total as f32;
                f_kb += p.amp * phase.sin() * phase.sin();
                p.left -= 1;
            }
        }

        let mut f = self.node_f;
        for v in f.iter_mut() {
            *v *= self.live.bridge_coupling;
        }
        let out = self.board.step(&self.tables, &self.k, &f, f_kb);
        let node_a = self.board.node_a;
        for j in 0..DOFS {
            self.node_peak[j] = self.node_peak[j].max(node_a[j].abs());
        }
        self.node_f = [0.0; FORCES];

        if self.steps_stale {
            self.build_steps();
        }
        // Inputs of every awake plane: bridge motion and tension.
        for ss in &self.string_steps {
            let (tm, tau) = (self.tm_on[ss.string], self.tau[ss.string]);
            for (pl, step) in self.steps[ss.first_step..ss.first_step + ss.planes].iter_mut().enumerate() {
                let (a, b) = (ss.node_a + pl * NODES, ss.node_b + pl * NODES);
                (step.a, step.tm, step.tau) = (ss.wa * node_a[a] + ss.wb * node_a[b], tm, tau);
            }
        }
        let t = &*self.tables;
        let coef = StrCoef { rho: &self.rho, kappa: &t.kappa, kg: &t.kg, d: &t.d, c: &t.c, nn: &t.nn };
        (self.k.steps)(&mut self.x, &mut self.w, coef, &mut self.steps);

        // Hammers and bridge forces, string by string in `active_list` order.
        for ss in &self.string_steps {
            let si = ss.string;
            let tm = self.tm_on[si];
            // Bridge force of each plane, in its own direction.
            let mut bridge = [0.0f32; 2];
            let mut tau_new = 0.0f32;
            for (pl, step) in self.steps[ss.first_step..ss.first_step + ss.planes].iter().enumerate() {
                bridge[pl] += step.force;
                if tm {
                    tau_new += step.tension;
                }
            }

            // What the string pulls at the bridge along its length beyond its tension at rest, N.
            let mut pull = 0.0f32;
            if tm {
                pull = tau_new;
                if ss.parents > 0 {
                    // The first plane alone: the second takes a tenth of the hammer's push, and
                    // these sums go with the square.
                    let r = ss.off..ss.off + ss.parents;
                    let [odd, even] = (self.k.neighbours)(&self.x[r.clone()], &t.nl[r], &mut self.scratch);
                    pull += self.along[si].step(&t.along[si], odd, even);
                }
                pull *= ss.t0;
            }

            if self.hammers[si].active {
                let s = t.strings[si];
                let mut ys = 0.0f64;
                for pi in s.planes {
                    if pi == NO_PLANE {
                        continue;
                    }
                    let pl = t.planes[pi];
                    let r = pl.off..pl.off + pl.len;
                    ys += (self.k.dot)(&t.phi[r.clone()], &self.x[r]) as f64;
                }
                let force = self.hammers[si].step(ys, s.gs, self.dt) as f32;
                if force > 0.0 {
                    for (j, pi) in s.planes.into_iter().enumerate() {
                        if pi == NO_PLANE {
                            continue;
                        }
                        let pl = t.planes[pi];
                        let r = pl.off..pl.off + pl.len;
                        (self.k.add_scaled2)(&mut self.x[r.clone()], &mut self.w[r.clone()], &t.h[r], force);
                        bridge[j] += pl.ch * force;
                    }
                }
            }

            // The string's extra pull draws the bridge's top towards the agraffe, and presses it
            // down where the string bends over it.
            let vertical = bridge[0] - DOWNBEARING * pull;
            self.node_f[ss.node_a] += ss.wa * vertical;
            self.node_f[ss.node_b] += ss.wb * vertical;
            self.node_f[ss.node_a + DOFS] -= ss.wa * pull;
            self.node_f[ss.node_b + DOFS] -= ss.wb * pull;
            if ss.planes == 2 {
                self.node_f[ss.node_a + NODES] += ss.wa * bridge[1];
                self.node_f[ss.node_b + NODES] += ss.wb * bridge[1];
            }
            self.tau[si] = tau_new;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::Quality;

    fn engine() -> Engine {
        Engine::with_parts(48_000.0, Instrument::concert_grand(), SoundboardData::synthetic(64, 5), &EngineConfig::default())
    }

    fn run(e: &mut Engine, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let n = (seconds * 48_000.0) as usize;
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            e.process(a, b);
        }
        (l, r)
    }

    #[test]
    fn the_default_microphones_are_the_player_and_the_close_pair_at_equal_shares() {
        // The Player pair alone hears nearly the same in both ears (the left/right correlation
        // of a piece is 0.86); the Close pair over the strings, with its microphones' bass
        // cut, brings the width back (0.64 at equal shares, 0.76 at half a share). The
        // plugin's parameter defaults must mirror these values.
        assert_eq!(LiveParams::default().mic_levels, [1.0, 1.0, 0.0]);
    }

    #[test]
    fn silence_in_gives_silence_out() {
        let mut e = engine();
        let (l, r) = run(&mut e, 0.1);
        assert!(l.iter().chain(r.iter()).all(|v| *v == 0.0));
        assert_eq!(e.active_strings(), 0);
        assert_eq!(e.energy(), 0.0);
    }

    #[test]
    fn built_in_soundboard_plays_in_stereo() {
        let mut e = Engine::new(48_000.0, &EngineConfig::default());
        assert!(e.board_data().n_modes() > 150);
        e.note_on(60, 0.8);
        let (l, r) = run(&mut e, 0.5);
        let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.0 && peak.is_finite(), "peak {peak}");
        assert!(l != r, "left and right must differ");
        println!("C4 at velocity 0.8 peaks at {peak}");
    }

    #[test]
    fn a_note_strikes_its_hammers_and_makes_sound() {
        let mut e = engine();
        e.note_on(69, 0.8);
        assert_eq!(e.hammers_active(), 3);
        assert!(e.active_strings() >= 3);
        let (l, r) = run(&mut e, 0.2);
        assert_eq!(e.hammers_active(), 0);
        let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.0 && peak.is_finite(), "peak {peak}");
        assert!(e.energy() > 0.0);
        assert!(e.bridge_force(69) != 0.0);
    }

    #[test]
    fn louder_notes_carry_more_energy() {
        let energy_at = |velocity: f32| {
            let mut e = engine();
            e.note_on(60, velocity);
            run(&mut e, 0.1);
            e.energy()
        };
        let (soft, loud) = (energy_at(0.3), energy_at(0.9));
        assert!(loud > 4.0 * soft, "{soft} {loud}");
    }

    #[test]
    fn notes_outside_the_keyboard_are_ignored() {
        let mut e = engine();
        e.note_on(20, 0.8);
        e.note_on(109, 0.8);
        e.note_off(109, 0.5);
        assert_eq!(e.hammers_active(), 0);
        assert_eq!(e.active_strings(), 0);
    }

    #[test]
    fn una_corda_strikes_two_of_three_strings() {
        let mut e = engine();
        e.set_pedal(Pedal::UnaCorda, 1.0);
        e.note_on(69, 0.8);
        assert_eq!(e.hammers_active(), 2);
        e.note_on(30, 0.8); // two wound strings: both are struck
        assert_eq!(e.hammers_active(), 4);
    }

    #[test]
    fn vis_snapshot_follows_the_action() {
        let mut e = engine();
        let mut vis = VisSnapshot::default();
        e.set_pedal(Pedal::Sustain, 1.0);
        e.note_on(57, 0.9);
        run(&mut e, 0.05);
        e.write_vis(&mut vis);
        assert!(vis.key_pos[36] > 0.5);
        assert_eq!(vis.damper_lift[36], 1.0);
        assert_eq!(vis.damper_lift[0], 1.0);
        assert_eq!(vis.pedals, [1.0, 0.0, 0.0]);
        assert!(vis.string_modes[36][0] > 1.0e-6, "{}", vis.string_modes[36][0]);
        // An unstruck string still follows the moving bridge off-resonance: about 1 % in this energy amplitude, peaking near 1.6 %.
        assert!(vis.string_modes[10][0] < 0.05 * vis.string_modes[36][0]);
    }

    #[test]
    fn a_resting_strings_motion_goes_on_in_its_notes_strings_when_the_damper_lifts() {
        let mut e = engine();
        e.live.action_noise = 0.0;
        e.note_on(72, 0.9);
        run(&mut e, 0.05);
        let note = e.tables.notes[48 - 21];
        assert!(e.active[note.resting] && !e.active[note.first_string], "C3 lies under its damper and moves with the bridge");
        let before = e.energy();
        // Far too soft a blow to matter: the key only takes the damper off.
        e.note_on(48, 1.0e-4);
        assert!(!e.active[note.resting] && (0..note.n_strings).all(|j| e.active[note.first_string + j]));
        assert!((e.energy() / before - 1.0).abs() < 1.0e-3, "energy {} J before, {} J after", before, e.energy());
    }

    #[test]
    fn strings_that_have_died_away_under_their_damper_are_left_to_the_resting_string() {
        let mut e = engine();
        e.note_on(48, 0.6);
        run(&mut e, 0.3);
        let note = e.tables.notes[48 - 21];
        let own = |e: &Engine| (0..note.n_strings).filter(|j| e.active[note.first_string + j]).count();
        e.note_off(48, 0.5);
        run(&mut e, 0.1);
        assert_eq!((own(&e), e.active[note.resting]), (note.n_strings, false), "still loud: the strings themselves");
        let mut before = e.energy();
        while own(&e) > 0 {
            before = e.energy();
            run(&mut e, 0.001);
        }
        assert!(e.active[note.resting]);
        // Of the little that was left, what the three did alike goes on.
        let after = e.energy();
        assert!(after < before && after > 0.3 * before, "{before:e} J before, {after:e} J after");
    }

    #[test]
    fn swap_tables_keeps_state_on_a_retune_and_clears_it_on_a_layout_change() {
        let mut e = engine();
        e.note_on(60, 0.8);
        run(&mut e, 0.1);
        let before = e.energy();
        let build = |e: &Engine, rate: f32, p: TableParams| Box::new(Tables::build(e.instrument(), e.board_data(), rate, &p));
        let retuned = build(&e, 48_000.0, TableParams { a4: 442.0, ..TableParams::default() });
        let old = e.swap_tables(retuned);
        assert_eq!(old.params.a4, 440.0);
        assert_eq!(e.tables().params.a4, 442.0);
        assert!((e.energy() / before - 1.0).abs() < 0.05, "state is kept across a retune");
        let eco = build(&e, 48_000.0, TableParams { quality: Quality::Eco, ..TableParams::default() });
        e.swap_tables(eco);
        assert_eq!(e.active_strings(), 0, "a layout change clears the vibration state");
        e.note_on(60, 0.8);
        let (l, _) = run(&mut e, 0.1);
        assert!(l.iter().any(|v| *v != 0.0));
        let wrong_rate = build(&e, 44_100.0, TableParams::default());
        let back = e.swap_tables(wrong_rate);
        assert_eq!(back.sample_rate, 44_100.0, "tables for another sample rate are refused");
        assert_eq!(e.tables().sample_rate, 48_000.0);
    }

    #[test]
    fn a_release_knocks_no_harder_than_the_strike() {
        // Impulse of the pulses queued by `f`, N·s.
        let knock = |e: &mut Engine, f: &dyn Fn(&mut Engine)| {
            let before: f32 = e.pulses.iter().map(|p| p.amp * p.total as f32).sum();
            f(e);
            (e.pulses.iter().map(|p| p.amp * p.total as f32).sum::<f32>() - before) / (2.0 * 48_000.0)
        };
        for (note, velocity) in [(105u8, 0.2f32), (105, 0.8), (45, 0.2)] {
            let mut e = engine();
            let strike = knock(&mut e, &|e| e.note_on(note, velocity));
            let release = knock(&mut e, &|e| e.note_off(note, 1.0));
            assert!(strike > 0.0 && release > 0.0 && release <= strike, "note {note} at {velocity}: strike {strike:e}, release {release:e}");
        }
    }

    #[test]
    fn reset_returns_to_silence() {
        let mut e = engine();
        e.set_pedal(Pedal::Sustain, 1.0);
        e.note_on(40, 1.0);
        run(&mut e, 0.1);
        e.reset();
        assert_eq!(e.active_strings(), 0);
        assert_eq!(e.energy(), 0.0);
        let (l, _) = run(&mut e, 0.05);
        assert!(l.iter().all(|v| *v == 0.0));
    }
}
