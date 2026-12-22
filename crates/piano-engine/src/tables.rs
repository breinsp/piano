//! Every coefficient that depends on the sample rate or on tuning parameters.
//! Built off the audio thread and swapped into the engine.

use crate::along::{own_loss, AlongCoef};
use crate::geometry::{key_nodes, N_KEYS};
use crate::instrument::{partial_ratio, Instrument, NoteDesign, STEEL_E};
use crate::kernels::{DOFS, FORCES, NODES};
use crate::rng::Rng;
use crate::soundboard_data::SoundboardData;
use std::f64::consts::PI;

/// String modes are kept below this fraction of the sample rate (and below 20 kHz).
pub const F_LIMIT_FACTOR: f64 = 0.40;
/// Decay rate a damper resting on its strings adds to a partial, 1/s: `DAMPER_EVEN` of it to every
/// partial alike and the rest by how much the partial moves under the felt, 9 to 21 1/s in all.
///
/// A choice of sound, not a measurement of a real damper: a released note dies away at 125 to
/// 195 dB/s in every register, hardly depending on the partial. A much firmer damper (100, all of
/// it by the felt's place) stops notes dead, except for the few partials with a node under the
/// felt, which then ring on alone.
pub const DAMPER_SIGMA: f64 = 15.0;
pub const DAMPER_EVEN: f64 = 0.6;
/// Highest partial kept of the strings that ring under their dampers, Hz (see `NoteInfo::resting`).
pub const RESTING_TOP: f64 = 3000.0;
/// Marks a note without a resting string.
pub const NO_STRING: usize = usize::MAX;
/// Marks the missing second polarization plane in Eco quality.
pub const NO_PLANE: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    Eco,
    Standard,
    Ultra,
}

impl Quality {
    pub fn mode_cap(self) -> usize {
        match self {
            Quality::Eco => 60,
            Quality::Standard => 120,
            Quality::Ultra => 200,
        }
    }

    pub fn planes(self) -> usize {
        match self {
            Quality::Eco => 1,
            _ => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TableParams {
    /// Frequency of A4, Hz.
    pub a4: f32,
    /// 0 = equal temperament, 1 = full stretch from the model's inharmonicity.
    pub stretch: f32,
    /// Total spread of unison detuning, cents.
    pub unison_cents: f32,
    /// Scales the strike point's distance from the agraffe.
    pub strike_scale: f32,
    /// Scales sustain: string decay rates are divided by this. Infinity = no damping.
    pub string_decay: f32,
    /// Scales soundboard decay rates. 0 = no damping.
    pub board_damping: f32,
    /// Scales the tension-modulation nonlinearity. 0 = linear strings.
    pub tension_scale: f32,
    pub quality: Quality,
}

impl Default for TableParams {
    fn default() -> Self {
        TableParams {
            a4: 440.0,
            stretch: 1.0,
            unison_cents: 2.0,
            strike_scale: 1.0,
            string_decay: 1.0,
            board_damping: 1.0,
            tension_scale: 1.0,
            quality: Quality::Standard,
        }
    }
}

/// One polarization plane of one string: a contiguous range of modes.
#[derive(Clone, Copy, Debug)]
pub struct PlaneInfo {
    pub off: usize,
    pub len: usize,
    pub note: usize,
    pub string: usize,
    /// The two bridge degrees of freedom the plane drives (see `kernels::DOFS`): the first
    /// plane's nodes up and down, the second plane's the same nodes across the strings.
    pub node_a: usize,
    pub node_b: usize,
    pub wa: f32,
    pub wb: f32,
    /// Modal mass μ·L/2, kg.
    pub mass: f32,
    /// Σ c·h: bridge force added per newton of hammer force.
    pub ch: f32,
    /// Modes, a multiple of 8, that hold every partial below `PARENTS_TOP`.
    pub parents: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct StringInfo {
    pub note: usize,
    pub planes: [usize; 2],
    /// One-step compliance of the strike point, m/N.
    pub gs: f64,
    /// This string's share of the hammer.
    pub hammer_mass: f64,
    pub felt_k: f64,
    pub felt_p: f64,
    pub felt_loss: f64,
    /// Tension, N.
    pub t0: f32,
    /// Frequency of the first partial, Hz.
    pub f1: f32,
    /// Inharmonicity coefficient at this tension.
    pub b: f32,
    /// First lengthwise mode, Hz.
    pub f_along: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct NoteInfo {
    pub first_string: usize,
    pub n_strings: usize,
    pub has_damper: bool,
    /// The string that stands for all of the note's while they lie under their damper and none of
    /// them is awake: their mass together, up and down only, partials up to `RESTING_TOP`, the
    /// damper on. `NO_STRING` for a note without a damper.
    pub resting: usize,
}

/// The soundboard coefficients in the layout of the node-major board kernel:
/// every mode array padded with silent modes to a multiple of 8, and the node
/// shapes transposed within each block of 8 modes.
pub struct BoardBank {
    /// Number of modes including the padding.
    pub len: usize,
    pub rho: Vec<f32>,
    pub kappa: Vec<f32>,
    pub gain: Vec<f32>,
    pub psi_kb: Vec<f32>,
    /// One entry per block of 8 modes: ψ of force `j` at mode `8·b + l` is `psi_t[b][j][l]`.
    pub psi_t: Vec<[[f32; 8]; FORCES]>,
}

impl BoardBank {
    /// Padded length for `n` soundboard modes.
    pub fn padded(n: usize) -> usize {
        n.div_ceil(8) * 8
    }

    fn build(t: &Tables) -> BoardBank {
        let n = t.b_rho.len();
        let len = Self::padded(n);
        let pad = |v: &[f32]| {
            let mut p = v.to_vec();
            p.resize(len, 0.0);
            p
        };
        let mut psi_t = vec![[[0.0f32; 8]; FORCES]; len / 8];
        for (m, row) in t.b_psi.iter().enumerate() {
            for j in 0..FORCES {
                psi_t[m / 8][j][m % 8] = row[j];
            }
        }
        BoardBank { len, rho: pad(&t.b_rho), kappa: pad(&t.b_kappa), gain: pad(&t.b_gain), psi_kb: pad(&t.b_psi_kb), psi_t }
    }
}

pub struct Tables {
    pub sample_rate: f32,
    pub params: TableParams,
    pub rho0: Vec<f32>,
    pub kappa: Vec<f32>,
    pub kg: Vec<f32>,
    pub d: Vec<f32>,
    pub c: Vec<f32>,
    pub phi: Vec<f32>,
    pub h: Vec<f32>,
    pub dmp: Vec<f32>,
    pub nn: Vec<f32>,
    /// √nn for the partials that set the lengthwise modes going, 0 for those above `PARENTS_TOP`.
    pub nl: Vec<f32>,
    pub planes: Vec<PlaneInfo>,
    pub strings: Vec<StringInfo>,
    /// Each string's lengthwise modes.
    pub along: Vec<AlongCoef>,
    pub notes: Vec<NoteInfo>,
    pub b_rho: Vec<f32>,
    pub b_kappa: Vec<f32>,
    pub b_gain: Vec<f32>,
    /// Each mode's shape on the bridge as the forces meet it: the nodes up and down, across the
    /// strings, then along them.
    pub b_psi: Vec<[f32; FORCES]>,
    pub b_psi_kb: Vec<f32>,
    pub b_mic_p: Vec<[[f32; 2]; 3]>,
    pub b_mic_w: Vec<[[f32; 2]; 3]>,
    /// The soundboard coefficients above, laid out for the per-sample kernel.
    pub b_bank: BoardBank,
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1.0e-9 {
        1.0
    } else {
        x.sin() / x
    }
}

/// Partials whose sums set a string's lengthwise modes going, Hz. The sums reach twice as far:
/// none folds back at 44.1 kHz, and above it they lie 60 dB and more under the note.
const PARENTS_TOP: f64 = 6000.0;
/// Lengthwise modes are followed up to here, Hz.
const ALONG_TOP: f64 = 10_000.0;

/// The board's conductance along the strings at key `key`'s place on the bridge at `f` Hz, s/kg: the
/// real part of its velocity there per newton of pull.
fn rolling_conductance(board: &SoundboardData, key: usize, f: f64) -> f64 {
    let (a, b, wa, wb) = key_nodes(key);
    let w = 2.0 * PI * f;
    (0..board.n_modes())
        .map(|m| {
            let psi = (wa * board.psi_l[m][a] + wb * board.psi_l[m][b]) as f64;
            let (wm, loss) = (2.0 * PI * board.freq[m] as f64, 2.0 * board.sigma[m] as f64 * w);
            psi * psi * w * loss / ((wm * wm - w * w).powi(2) + loss * loss)
        })
        .sum()
}

/// What the modes of one string plane are computed from.
struct PlaneSpec {
    /// Fundamental without stiffness, Hz; inharmonicity; tension, N; modal mass, kg.
    f0: f64,
    b: f64,
    tension: f64,
    mass: f64,
    /// Factor on every partial's frequency.
    detune: f64,
    /// Share of the hammer's push the plane takes.
    share: f64,
    /// Strike point as a fraction of the length.
    strike: f64,
    /// Partials kept, and the frequency above which they stay silent.
    n_slots: usize,
    f_limit: f64,
    /// The damper lies on the string for good: its loss goes into `rho0`, not `dmp`.
    resting: bool,
}

impl Tables {
    /// Append the modes of one plane. Returns their number, padded to a multiple of 8, the bridge
    /// force Σ c·h per newton at the hammer and the strike point's compliance Σ φ·h.
    fn push_modes(&mut self, nd: &NoteDesign, s: &PlaneSpec, dt: f64) -> (usize, f64, f64) {
        let (p, l, t) = (self.params, nd.length, self);
        let core_area = PI * nd.core_diameter * nd.core_diameter / 4.0;
        let len = s.n_slots.div_ceil(8) * 8;
        let (mut ch, mut gs) = (0.0f64, 0.0f64);
        for i in 0..len {
            let n = (i + 1) as f64;
            let freq = n * s.f0 * (1.0 + s.b * n * n).sqrt() * s.detune;
            // Padding slots, and modes that tuning pushed past the limit, stay silent.
            if i >= s.n_slots || freq >= s.f_limit {
                for v in [&mut t.rho0, &mut t.kappa, &mut t.kg, &mut t.d, &mut t.c, &mut t.phi, &mut t.h, &mut t.dmp, &mut t.nn, &mut t.nl] {
                    v.push(0.0);
                }
                continue;
            }
            let omega = 2.0 * PI * freq;
            let footprint = 1.0 - (2.0 * n * PI * nd.damper_ratio).cos() * sinc(n * PI * nd.damper_len / l);
            let damper = DAMPER_SIGMA * (DAMPER_EVEN + (1.0 - DAMPER_EVEN) * footprint);
            let own = if p.string_decay.is_finite() { nd.string_sigma(freq, s.tension) / p.string_decay as f64 } else { 0.0 };
            let sigma = if s.resting { own + damper } else { own };
            let r = (-sigma * dt).exp();
            let kappa = 1.0 + r * r - 2.0 * r * (omega * dt).cos();
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            let d = 2.0 * sign / (n * PI);
            let c = s.mass * d * kappa / (dt * dt);
            let phi = (n * PI * s.strike).sin() * sinc(n * PI * nd.hammer_width / (2.0 * l)) * s.share;
            let h = dt * dt * phi / s.mass;
            let dmp = if nd.has_damper && !s.resting { 1.0 - (-2.0 * damper * dt).exp() } else { 0.0 };
            let nn = n * n * PI * PI * STEEL_E * core_area / (4.0 * l * l * s.tension) * p.tension_scale as f64;
            t.rho0.push((r * r) as f32);
            t.kappa.push(kappa as f32);
            t.kg.push((kappa / (1.0 + s.b * n * n)) as f32);
            t.d.push(d as f32);
            t.c.push(c as f32);
            t.phi.push(phi as f32);
            t.h.push(h as f32);
            t.dmp.push(dmp as f32);
            t.nn.push(nn as f32);
            t.nl.push(if freq < PARENTS_TOP { nn.sqrt() as f32 } else { 0.0 });
            ch += c * h;
            gs += phi * h;
        }
        (len, ch, gs)
    }

    /// Of the `len` modes at `off`, how many (a multiple of 8) reach the last one that counts in `nl`.
    fn parents(&self, off: usize, len: usize) -> usize {
        self.nl[off..off + len].iter().rposition(|v| *v > 0.0).map_or(0, |i| (i / 8 + 1) * 8)
    }

    pub fn n_modes(&self) -> usize {
        self.rho0.len()
    }

    /// True when mode state from `self` can be kept after swapping to `other`.
    pub fn same_layout(&self, other: &Tables) -> bool {
        self.sample_rate == other.sample_rate
            && self.params.quality == other.params.quality
            && self.b_rho.len() == other.b_rho.len()
            && self.planes.len() == other.planes.len()
            && self.planes.iter().zip(&other.planes).all(|(a, b)| a.off == b.off && a.len == b.len)
    }

    pub fn build(inst: &Instrument, board: &SoundboardData, sample_rate: f32, p: &TableParams) -> Tables {
        let sr = sample_rate as f64;
        let dt = 1.0 / sr;
        let f_limit = (F_LIMIT_FACTOR * sr).min(20_000.0);
        let stretch = inst.stretch_cents();
        let n_planes = p.quality.planes();
        let cap = p.quality.mode_cap();
        let mut t = Tables {
            sample_rate,
            params: *p,
            rho0: vec![],
            kappa: vec![],
            kg: vec![],
            d: vec![],
            c: vec![],
            phi: vec![],
            h: vec![],
            dmp: vec![],
            nn: vec![],
            nl: vec![],
            planes: vec![],
            strings: vec![],
            along: vec![],
            notes: vec![],
            b_rho: vec![],
            b_kappa: vec![],
            b_gain: vec![],
            b_psi: vec![],
            b_psi_kb: vec![],
            b_mic_p: vec![],
            b_mic_w: vec![],
            b_bank: BoardBank { len: 0, rho: vec![], kappa: vec![], gain: vec![], psi_kb: vec![], psi_t: vec![] },
        };

        let tuned = |k: usize| inst.notes[k].et_freq * (p.a4 as f64 / 440.0) * 2f64.powf(stretch[k] * p.stretch as f64 / 1200.0);
        for k in 0..N_KEYS {
            let nd = &inst.notes[k];
            let f_note = tuned(k);
            let (node_a, node_b, wa, wb) = key_nodes(k);
            t.notes.push(NoteInfo { first_string: t.strings.len(), n_strings: nd.n_strings, has_damper: nd.has_damper, resting: NO_STRING });
            let mut rng = Rng::new(1000 + k as u32);
            let l = nd.length;
            let mass = nd.mu * l / 2.0;
            // Stretching meets the steel core alone; the winding only adds to the mass.
            let ea = STEEL_E * PI * nd.core_diameter * nd.core_diameter / 4.0;
            let f_along = (ea / nd.mu).sqrt() / (2.0 * l);
            // What such a mode loses to the bridge rolling under it, the note's strings together.
            let to_bridge = nd.n_strings as f64 * 2.0 * f_along * (ea * nd.mu).sqrt();
            let along = AlongCoef::new(f_along, |f| own_loss(f) + to_bridge * rolling_conductance(board, k, f), dt, f_limit.min(ALONG_TOP));
            let strike = (nd.strike_ratio * p.strike_scale as f64).clamp(0.02, 0.5);
            // B·T depends only on the wire: π³·E·d⁴/(64·L²).
            let bt = nd.inharmonicity * nd.tension;
            // Mode slots are counted on the nominal scale (equal temperament, A4 = 440 Hz),
            // so retuning never changes the layout and mode state survives a table swap.
            let mut n_slots = 0usize;
            while n_slots < cap && nd.et_freq * partial_ratio((n_slots + 1) as f64, nd.inharmonicity) < f_limit {
                n_slots += 1;
            }
            let n_slots = n_slots.max(1);

            for s in 0..nd.n_strings {
                let pattern = match nd.n_strings {
                    1 => 0.0,
                    2 => [-0.5, 0.5][s],
                    _ => [-0.5, 0.1, 0.5][s],
                };
                let cents = pattern * p.unison_cents as f64 * (0.6 + 0.8 * rng.uniform() as f64);
                let f1 = f_note * 2f64.powf(cents / 1200.0);
                // f1 = f0·sqrt(1 + B) with f0² = T/(4·L²·μ) and B = bt/T.
                let tension = 4.0 * l * l * f1 * f1 * nd.mu - bt;
                let b = bt / tension;
                let f0 = f1 / (1.0 + b).sqrt();
                let tilt_deg = 4.0 + 6.0 * rng.uniform() as f64;
                let tilt = if n_planes == 2 { tilt_deg.to_radians() } else { 0.0 };
                let si = t.strings.len();
                let mut planes = [NO_PLANE; 2];
                let mut gs = 0.0f64;

                // The first plane moves its string's end up and down, the second across the
                // strings (Weinreich's two polarisations, each on its own bridge direction). The
                // hammer's push splits between them by the string's tilt.
                for pl in 0..n_planes {
                    let spec = PlaneSpec {
                        f0,
                        b,
                        tension,
                        mass,
                        detune: if pl == 0 { 1.0 } else { 1.0003 },
                        share: if pl == 0 { tilt.cos() } else { tilt.sin() },
                        strike,
                        n_slots,
                        f_limit,
                        resting: false,
                    };
                    let off = t.rho0.len();
                    let (len, ch, g) = t.push_modes(nd, &spec, dt);
                    gs += g;
                    planes[pl] = t.planes.len();
                    let dof = pl * NODES;
                    let parents = t.parents(off, len);
                    t.planes.push(PlaneInfo { off, len, note: k, string: si, node_a: dof + node_a, node_b: dof + node_b, wa, wb, mass: mass as f32, ch: ch as f32, parents });
                }

                t.strings.push(StringInfo {
                    note: k,
                    planes,
                    gs,
                    hammer_mass: nd.hammer_mass / nd.n_strings as f64,
                    felt_k: nd.felt_k / nd.n_strings as f64,
                    felt_p: nd.felt_p,
                    felt_loss: nd.felt_loss,
                    t0: tension as f32,
                    f1: f1 as f32,
                    b: b as f32,
                    f_along: f_along as f32,
                });
                t.along.push(along);
            }
        }

        // The strings under their dampers, after all others: one for each note that has a damper.
        for k in 0..N_KEYS {
            let nd = &inst.notes[k];
            if !nd.has_damper {
                continue;
            }
            let (f1, l) = (tuned(k), nd.length);
            let bt = nd.inharmonicity * nd.tension;
            let tension = 4.0 * l * l * f1 * f1 * nd.mu - bt;
            let b = bt / tension;
            let mut n_slots = 1usize;
            while n_slots < cap && nd.et_freq * partial_ratio((n_slots + 1) as f64, nd.inharmonicity) < RESTING_TOP.min(f_limit) {
                n_slots += 1;
            }
            let mass = nd.n_strings as f64 * nd.mu * l / 2.0;
            let spec = PlaneSpec { f0: f1 / (1.0 + b).sqrt(), b, tension, mass, detune: 1.0, share: 1.0, strike: nd.strike_ratio, n_slots, f_limit, resting: true };
            let off = t.rho0.len();
            let (len, ch, gs) = t.push_modes(nd, &spec, dt);
            let (node_a, node_b, wa, wb) = key_nodes(k);
            let si = t.strings.len();
            let parents = t.parents(off, len);
            t.notes[k].resting = si;
            t.planes.push(PlaneInfo { off, len, note: k, string: si, node_a, node_b, wa, wb, mass: mass as f32, ch: ch as f32, parents });
            t.strings.push(StringInfo {
                note: k,
                planes: [t.planes.len() - 1, NO_PLANE],
                gs,
                hammer_mass: nd.hammer_mass,
                felt_k: nd.felt_k,
                felt_p: nd.felt_p,
                felt_loss: nd.felt_loss,
                t0: tension as f32,
                f1: f1 as f32,
                b: b as f32,
                f_along: t.strings[t.notes[k].first_string].f_along,
            });
            // Never struck, so its pull is never worked out.
            t.along.push(AlongCoef::default());
        }

        for m in 0..board.n_modes() {
            let f = board.freq[m] as f64;
            if f >= 0.45 * sr {
                continue;
            }
            let sigma = board.sigma[m] as f64 * p.board_damping as f64;
            let r = (-sigma * dt).exp();
            t.b_rho.push((r * r) as f32);
            t.b_kappa.push((1.0 + r * r - 2.0 * r * (2.0 * PI * f * dt).cos()) as f32);
            t.b_gain.push((dt * dt) as f32);
            t.b_psi.push(std::array::from_fn(|j| match j / NODES {
                0 => board.psi[m][j],
                1 => board.psi_h[m][j - NODES],
                _ => board.psi_l[m][j - DOFS],
            }));
            t.b_psi_kb.push(board.psi_kb[m]);
            t.b_mic_p.push(board.mic_p[m]);
            let mut w = board.mic_v[m];
            for set in w.iter_mut() {
                for ch in set.iter_mut() {
                    *ch *= sample_rate;
                }
            }
            t.b_mic_w.push(w);
        }
        t.b_bank = BoardBank::build(&t);
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(p: TableParams) -> Tables {
        Tables::build(&Instrument::concert_grand(), &SoundboardData::synthetic(12, 1), 48_000.0, &p)
    }

    #[test]
    fn layout_and_counts() {
        let t = build(TableParams::default());
        assert_eq!(t.notes.len(), 88);
        assert_eq!(t.strings.len(), 236 + 71, "the strings, and one at rest for each note with a damper");
        assert_eq!(t.planes.len(), 472 + 71);
        assert!(t.planes.iter().all(|p| p.len > 0 && p.len % 8 == 0));
        let n = t.n_modes();
        assert!(n > 15_000 && n < 35_000, "{n} modes");
        for v in [&t.rho0, &t.kappa, &t.kg, &t.d, &t.c, &t.phi, &t.h, &t.dmp, &t.nn, &t.nl] {
            assert_eq!(v.len(), n);
        }
        assert_eq!(t.b_rho.len(), 12);
        let eco = build(TableParams { quality: Quality::Eco, ..TableParams::default() });
        assert_eq!(eco.planes.len(), 236 + 71);
        assert!(eco.strings.iter().all(|s| s.planes[1] == NO_PLANE));
        assert!(!t.same_layout(&eco));
        // Retuning must not change the layout, or held notes would be cut on every tuning change.
        assert!(t.same_layout(&build(TableParams { a4: 452.0, stretch: 0.0, unison_cents: 3.0, ..TableParams::default() })));
    }

    #[test]
    fn first_mode_is_the_tuned_pitch() {
        let t = build(TableParams { unison_cents: 0.0, string_decay: f32::INFINITY, ..TableParams::default() });
        let ni = t.notes[48];
        assert_eq!(ni.n_strings, 3);
        for si in ni.first_string..ni.first_string + ni.n_strings {
            let pl = t.planes[t.strings[si].planes[0]];
            let theta = (1.0 - t.kappa[pl.off] as f64 / 2.0).acos();
            let f = theta * 48_000.0 / (2.0 * std::f64::consts::PI);
            assert!((f / 440.0 - 1.0).abs() < 1.0e-4, "{f}");
            assert!((t.strings[si].f1 - 440.0).abs() < 1.0e-3);
            assert_eq!(t.rho0[pl.off], 1.0);
        }
    }

    #[test]
    fn the_second_plane_moves_the_bridge_across_the_strings_and_takes_the_tilts_share_of_the_hammer() {
        // Weinreich (Sci. Am. 1979) measured a string's two polarisations separately: the
        // vertical one drives the board up and down, the horizontal one through another path
        // (its sound comes from another "antenna"). So each plane has its own bridge direction:
        // the first on the nodes' up-and-down weights, the second on their rocking across the
        // strings (`psi_h`), each with the full drive of a string end that moves along it. The
        // hammer's push splits by the string's tilt: cos into the first plane, sin into the second.
        let t = build(TableParams::default());
        for s in t.strings.iter().filter(|s| s.planes[1] != NO_PLANE) {
            let (p0, p1) = (t.planes[s.planes[0]], t.planes[s.planes[1]]);
            assert!(p0.node_a < NODES && p0.node_b < NODES);
            assert_eq!((p1.node_a, p1.node_b, p1.wa, p1.wb), (p0.node_a + NODES, p0.node_b + NODES, p0.wa, p0.wb));
            // Every sounding mode (the top strings' silent padding carries nothing).
            for i in (0..8).filter(|i| t.kappa[p0.off + i] > 0.0) {
                let n = (i + 1) as f64;
                let full = 2.0 / (n * PI) * if i % 2 == 0 { 1.0 } else { -1.0 };
                assert!((t.d[p0.off + i] as f64 / full - 1.0).abs() < 1.0e-6 && (t.d[p1.off + i] as f64 / full - 1.0).abs() < 1.0e-6);
            }
            let tilt = (t.phi[p1.off] / t.phi[p0.off]).atan().to_degrees();
            assert!((4.0..=10.0).contains(&tilt), "tilt {tilt} degrees");
        }
        // Eco keeps the first plane only, up and down.
        let eco = build(TableParams { quality: Quality::Eco, ..TableParams::default() });
        assert!(eco.planes.iter().all(|p| p.node_a < NODES && p.node_b < NODES));
        // The board's rows: up and down at the nodes, then across the strings.
        let board = SoundboardData::synthetic(12, 1);
        for m in 0..12 {
            assert_eq!(t.b_psi[m][..NODES], board.psi[m]);
            assert_eq!(t.b_psi[m][NODES..DOFS], board.psi_h[m]);
            assert_eq!(t.b_psi[m][DOFS..], board.psi_l[m]);
        }
    }

    #[test]
    fn a_note_with_a_damper_has_one_resting_string_for_all_its_strings() {
        let t = build(TableParams::default());
        for (k, ni) in t.notes.iter().enumerate() {
            assert_eq!(ni.resting != NO_STRING, ni.has_damper, "key {k}");
            if ni.resting == NO_STRING {
                continue;
            }
            let (one, rest) = (t.strings[ni.first_string], t.strings[ni.resting]);
            let (p, r) = (t.planes[one.planes[0]], t.planes[rest.planes[0]]);
            assert_eq!((rest.note, rest.planes[1]), (k, NO_PLANE));
            assert_eq!((r.node_a, r.node_b, r.wa, r.wb), (p.node_a, p.node_b, p.wa, p.wb), "on its note's place of the bridge");
            assert!((r.mass / (ni.n_strings as f32 * p.mass) - 1.0).abs() < 1.0e-6, "key {k}: all the strings' mass");
            // The damper is part of its loss for good, less at a partial that hardly moves under
            // the felt, more at one that moves most.
            for i in (0..r.len).filter(|i| t.kappa[r.off + i] > 0.0) {
                assert_eq!(t.dmp[r.off + i], 0.0);
                let extra = (t.rho0[p.off + i] / t.rho0[r.off + i]).ln() * 0.5 * 48_000.0;
                assert!((8.9..21.6).contains(&extra), "key {k}, partial {}: the damper takes {extra:.1} 1/s", i + 1);
            }
            assert!(rest.f1 * r.len as f32 >= 0.75 * RESTING_TOP as f32 || r.len >= 120, "key {k}: partials up to {} Hz", rest.f1 * r.len as f32);
        }
    }

    #[test]
    fn lengthwise_modes_lie_far_above_the_note_and_only_partials_up_to_6_khz_feed_them() {
        let t = build(TableParams::default());
        assert_eq!(t.along.len(), t.strings.len());
        let at = |midi: usize| t.strings[t.notes[midi - 21].first_string];
        // Bank and Sujbert found the second lengthwise mode of an F1 string at 1380 Hz, so the
        // first at 16 times the note; Conklin gives 10 to 20 times over the wound strings.
        for midi in [29, 36, 41] {
            let ratio = at(midi).f_along / at(midi).f1;
            assert!((12.0..22.0).contains(&ratio), "note {midi}: {ratio:.1} times the first partial");
        }
        for (i, s) in t.strings.iter().enumerate() {
            let sounds = (s.f_along as f64) < ALONG_TOP && i != t.notes[s.note].resting;
            assert_eq!(t.along[i].any(), sounds, "string {i}");
        }
        let (s, pl) = (at(36), t.planes[at(36).planes[0]]);
        for i in 0..pl.len {
            let f = s.f1 as f64 * partial_ratio((i + 1) as f64, s.b as f64);
            let (nn, nl) = (t.nn[pl.off + i], t.nl[pl.off + i]);
            let expected = if f < PARENTS_TOP { nn.sqrt() } else { 0.0 };
            assert!(nl == 0.0 || i < pl.parents);
            assert!((nl - expected).abs() <= 1.0e-6 * nn.sqrt(), "partial {} at {f:.0} Hz", i + 1);
        }
        assert!(pl.parents < pl.len && pl.parents % 8 == 0);
    }

    #[test]
    fn the_rolling_bridge_takes_the_lengthwise_modes_energy() {
        // A string's wave along its length meets the bridge with the impedance Z = √(E·A·μ) and
        // loses energy to what the bridge gives way there: 2·f₁·Z·G(f) per second, G being the
        // board's conductance along the strings, for each of the note's strings, as they pull
        // together. On a board of one mode that rings at the first lengthwise mode of C2,
        // G = ψ²/(2σ).
        let inst = Instrument::concert_grand();
        let nd = &inst.notes[36 - 21];
        let ea = STEEL_E * PI * nd.core_diameter * nd.core_diameter / 4.0;
        let f = (ea / nd.mu).sqrt() / (2.0 * nd.length);
        let mut board = SoundboardData::synthetic(1, 1);
        (board.freq[0], board.sigma[0], board.psi_l[0]) = (f as f32, 60.0, [0.15; NODES]);
        let t = Tables::build(&inst, &board, 48_000.0, &TableParams::default());
        let still = Tables::build(&inst, &SoundboardData::rigid(), 48_000.0, &TableParams::default());
        let si = t.notes[36 - 21].first_string;
        let extra = t.along[si].decay(0, 1.0 / 48_000.0) - still.along[si].decay(0, 1.0 / 48_000.0);
        let expected = nd.n_strings as f64 * 2.0 * f * (ea * nd.mu).sqrt() * 0.15 * 0.15 / (2.0 * 60.0);
        assert!((extra / expected - 1.0).abs() < 0.01, "{extra:.2} 1/s against {expected:.2}");
    }

    #[test]
    fn a_unison_spans_about_two_cents() {
        // Kirk (JASA 31, 1959) found 1 to 2 cents preferred for piano unisons. In the University of
        // Iowa's recordings of a Steinway B the fundamentals from C4 to B4 hold their slow parts 0.3
        // to 0.6 Hz either side of the fast one, about 2 cents across; so does the slow part's level.
        // The outer strings lie at ±0.5 of the width, each spread by 0.6 to 1.4.
        assert_eq!(TableParams::default().unison_cents, 2.0);
        let t = build(TableParams { stretch: 0.0, ..TableParams::default() });
        let mut across = vec![];
        for ni in t.notes.iter().filter(|n| n.n_strings == 3) {
            let f: Vec<f64> = (0..3).map(|j| t.strings[ni.first_string + j].f1 as f64).collect();
            across.push(1200.0 * (f[2] / f[0]).log2());
        }
        let mean = across.iter().sum::<f64>() / across.len() as f64;
        assert!((mean - 2.0).abs() < 0.3, "outer strings {mean:.2} cents apart on average");
    }

    #[test]
    fn coefficients_are_finite_and_stable() {
        let t = build(TableParams::default());
        assert!(t.kappa.iter().all(|k| k.is_finite() && *k >= 0.0 && *k < 3.7));
        assert!(t.rho0.iter().all(|r| *r >= 0.0 && *r <= 1.0));
        assert!(t.dmp.iter().all(|a| *a >= 0.0 && *a < 0.05));
        for v in [&t.kg, &t.d, &t.c, &t.phi, &t.h, &t.nn, &t.nl] {
            assert!(v.iter().all(|x| x.is_finite()));
        }
        // Undamped top notes carry no damper coefficient.
        let pl = t.planes[t.strings[t.notes[87].first_string].planes[0]];
        assert!(t.dmp[pl.off..pl.off + pl.len].iter().all(|a| *a == 0.0));
        // Strike compliance and string data are positive.
        assert!(t.strings.iter().all(|s| s.gs > 0.0 && s.t0 > 0.0 && s.b > 0.0));
    }
}
