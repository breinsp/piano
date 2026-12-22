//! `piano-soundboard --radiation-study`: compares the engine's radiation laws with the
//! Rayleigh sum evaluated at the driving frequency, for the plate modes below `F_KEEP`.
//!
//! The evidence for the corner frequency of the engine's direct term.

use crate::radiation::{accel_weights, default_mics, Radiator, BLOCK, FLOOR, RIM};
use crate::unbaffled::Unbaffled;
use crate::{loss_factor, model, plate, F_KEEP};
use piano_engine::geometry::{node_xy, KEYBED_XY};
use std::f64::consts::PI;

/// Close microphones, left channel: the engine's default output.
const SET: usize = 1;
const CH: usize = 0;
/// Bridge nodes spread along the bridge, then the keybed.
const NODES_STUDIED: [usize; 3] = [1, 8, 14];
const CORNERS: [f64; 4] = [150.0, 300.0, 600.0, 1200.0];

#[derive(Clone, Copy, Debug)]
struct C(f64, f64);

impl C {
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn scale(self, k: f64) -> C {
        C(self.0 * k, self.1 * k)
    }
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        C((self.0 * o.0 + self.1 * o.1) / d, (self.1 * o.0 - self.0 * o.1) / d)
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
}

/// The direct term's filters at `s = jω`: with `stages` 2, `L(s) = (1 + 2s/ωx)/(1 + s/ωx)²`
/// and the band-limited derivative `s/(1 + s/ωx)²`; with `stages` 3, `L(s) = (1 + 3s/ωx)/(1 + s/ωx)³`
/// and `s/(1 + s/ωx)³`, which fall one order faster. Both have unity gain and no first-order error at DC.
fn filters(omega: f64, corner: f64, stages: u32) -> (C, C) {
    let wx = 2.0 * PI * corner;
    let s = C(0.0, omega / wx);
    let one = C(1.0, 0.0);
    let mut den = one;
    for _ in 0..stages {
        den = den.mul(one.add(s));
    }
    (one.add(s.scale(stages as f64)).div(den), C(0.0, omega).div(den))
}

struct Mode {
    f: f64,
    gamma: f64,
    /// Shape at the studied inputs.
    psi: [f64; 4],
    /// Pressure per unit acceleration at the mode's own frequency.
    g_own: C,
}

impl Mode {
    fn q(&self, input: usize, omega: f64) -> C {
        let wm = 2.0 * PI * self.f;
        C(self.psi[input], 0.0).div(C(wm * wm - omega * omega, self.gamma * omega))
    }
    /// Pressure per unit modal displacement as the engine applies today's weights.
    fn today(&self, omega: f64) -> C {
        let wm = 2.0 * PI * self.f;
        C(self.g_own.0, self.g_own.1 * omega / wm).scale(-wm * wm)
    }
    /// The direct-term gains of this mode: on the force, and on its derivative.
    fn direct(&self, input: usize) -> (f64, f64) {
        let wm = 2.0 * PI * self.f;
        (self.psi[input] * self.g_own.0, self.psi[input] * self.g_own.1 / wm)
    }
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1.0e-300).log10()
}

/// RMS of the level differences in dB over the points with `lo <= f < hi`.
fn rms(freqs: &[f64], diff: &[f64], lo: f64, hi: f64) -> f64 {
    let v: Vec<f64> = freqs.iter().zip(diff).filter(|(f, _)| (lo..hi).contains(*f)).map(|(_, d)| *d).collect();
    (v.iter().map(|d| d * d).sum::<f64>() / v.len().max(1) as f64).sqrt()
}

/// Today's law plus direct terms for groups of modes, each low-passed at its own corner.
fn with_direct(modes: &[Mode], input: usize, omega: f64, groups: &[(std::ops::Range<f64>, f64)], stages: u32) -> C {
    let mut p = C(0.0, 0.0);
    for m in modes {
        p = p.add(m.today(omega).mul(m.q(input, omega)));
    }
    for (range, corner) in groups {
        let (mut d, mut e) = (0.0, 0.0);
        for m in modes.iter().filter(|m| range.contains(&m.f)) {
            let (a, b) = m.direct(input);
            d += a;
            e += b;
        }
        let (l, dl) = filters(omega, *corner, stages);
        p = p.add(l.scale(d)).add(dl.scale(e));
    }
    p
}

pub fn run(spacing: f64) {
    let board = model::BoardModel::new(spacing);
    let modes = plate::solve(&board.grid, &board.props, plate::Edge::Clamped, F_KEEP);
    let moving = board.moving_nodes();
    let rad = Radiator { xy: moving.iter().map(|&n| board.node_board_xy(n)).collect(), area: spacing * spacing, mics: default_mics() };
    let screen = Unbaffled::new(&board, BLOCK, Some(RIM), Some(FLOOR));
    let at = |shape: &[f64], p: [f32; 2]| {
        let (gx, gy) = board.to_grid([p[0] as f64, p[1] as f64]);
        plate::sample(&board.grid, shape, gx, gy)
    };
    let weight = |shape: &[f64], f: f64| {
        let pistons: Vec<f64> = moving.iter().map(|&n| shape[n]).collect();
        let (re, im) = accel_weights(&rad, &screen, &pistons, f)[SET][CH];
        C(re, im)
    };
    let study: Vec<Mode> = modes
        .freq
        .iter()
        .zip(&modes.shapes)
        .map(|(&f, shape)| Mode {
            f,
            gamma: 2.0 * PI * f * loss_factor(f),
            psi: [at(shape, node_xy(NODES_STUDIED[0])), at(shape, node_xy(NODES_STUDIED[1])), at(shape, node_xy(NODES_STUDIED[2])), at(shape, KEYBED_XY)],
            g_own: weight(shape, f),
        })
        .collect();
    let n_modes = study.len();
    let freqs: Vec<f64> = (0..30).map(|i| 10.0 * 300f64.powf(i as f64 / 29.0)).collect();
    // Weights of every mode at every driving frequency.
    let g_at: Vec<Vec<C>> = freqs.iter().map(|&f| modes.shapes.iter().map(|s| weight(s, f)).collect()).collect();

    println!("Radiation study: {n_modes} plate modes ({:.1}-{:.0} Hz), grid {spacing} m, Close microphone left.", modes.freq[0], modes.freq[n_modes - 1]);
    let trusted = crate::radiation::C_AIR / (6.0 * spacing);
    println!("The Rayleigh sum is trusted while the grid has 6 points per wavelength: up to {trusted:.0} Hz.");

    // How the weights move with frequency.
    println!("\n|G_m(w)| / |G_m(w_m)| over the modes (quartiles):");
    println!("w/w_m | q1 | median | q3 | modes evaluated above {trusted:.0} Hz");
    for ratio in [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0] {
        let mut r: Vec<f64> = modes.freq.iter().zip(&modes.shapes).zip(&study).map(|((&f, s), m)| weight(s, f * ratio).abs() / m.g_own.abs()).collect();
        r.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |p: f64| r[((r.len() - 1) as f64 * p).round() as usize];
        let untrusted = modes.freq.iter().filter(|&&f| f.max(f * ratio) > trusted).count();
        println!("{ratio} | {:.3} | {:.3} | {:.3} | {untrusted} of {}", q(0.25), q(0.5), q(0.75), r.len());
    }
    println!("Rows with modes evaluated above {trusted:.0} Hz rest partly on a Rayleigh sum the grid does not resolve.");

    let inputs = ["node 1", "node 8", "node 14", "keybed"];
    let (study, freqs, g_at) = (&study, &freqs, &g_at);
    // Laws: name, and pressure per newton at input `i`, frequency index `k`.
    let truth = |i: usize, k: usize| {
        let w = 2.0 * PI * freqs[k];
        let mut p = C(0.0, 0.0);
        for (m, mode) in study.iter().enumerate() {
            p = p.add(g_at[k][m].scale(-w * w).mul(mode.q(i, w)));
        }
        p
    };
    let today = |i: usize, k: usize| with_direct(study, i, 2.0 * PI * freqs[k], &[], 2);
    let h1 = |i: usize, k: usize| {
        let w = 2.0 * PI * freqs[k];
        let mut p = C(0.0, 0.0);
        for mode in study {
            let wm = 2.0 * PI * mode.f;
            p = p.add(mode.today(w).scale(w * w / (wm * wm)).mul(mode.q(i, w)));
        }
        p
    };
    let all = 0.0..f64::INFINITY;
    let mut laws: Vec<(String, Box<dyn Fn(usize, usize) -> C + '_>)> = vec![
        ("truth".into(), Box::new(truth)),
        ("today".into(), Box::new(today)),
        ("H1".into(), Box::new(h1)),
    ];
    for stages in [2, 3] {
        for fc in CORNERS {
            let a = all.clone();
            laws.push((format!("direct {fc:.0} Hz, {stages} stages"), Box::new(move |i, k| with_direct(study, i, 2.0 * PI * freqs[k], &[(a.clone(), fc)], stages))));
        }
    }
    // Three groups of modes by frequency, each with a corner at √(f_group·f_c), f_group the geometric mean of its modes.
    let edges = [0.0, 200.0, 800.0, f64::INFINITY];
    let gmean = |lo: f64, hi: f64| {
        let v: Vec<f64> = modes.freq.iter().copied().filter(|f| (lo..hi).contains(f)).collect();
        (v.iter().map(|f| f.ln()).sum::<f64>() / v.len().max(1) as f64).exp()
    };
    let centres: Vec<f64> = (0..3).map(|g| gmean(edges[g], edges[g + 1])).collect();
    for fc in CORNERS {
        let groups: Vec<(std::ops::Range<f64>, f64)> = (0..3).map(|g| (edges[g]..edges[g + 1], (centres[g] * fc).sqrt())).collect();
        laws.push((
            format!("3 groups, corners {}", groups.iter().map(|g| format!("{:.0}", g.1)).collect::<Vec<_>>().join("/")),
            Box::new(move |i, k| with_direct(study, i, 2.0 * PI * freqs[k], &groups, 2)),
        ));
    }
    println!("\nGroups: modes below 200 Hz, 200-800 Hz and above; geometric centres {:.0} / {:.0} / {:.0} Hz.", centres[0], centres[1], centres[2]);

    // Level tables per input.
    for (i, name) in inputs.iter().enumerate() {
        println!("\nPressure per newton at {name}, dB re 1 Pa/N:");
        println!("Hz | {}", laws.iter().map(|l| l.0.clone()).collect::<Vec<_>>().join(" | "));
        for k in 0..freqs.len() {
            println!("{:.0} | {}", freqs[k], laws.iter().map(|l| format!("{:.1}", db(l.1(i, k).abs()))).collect::<Vec<_>>().join(" | "));
        }
    }

    println!("\nRMS level difference from the truth, dB, all four inputs pooled: 20 Hz-2.5 kHz | 20-200 Hz | 200 Hz-2.5 kHz");
    for (name, law) in laws.iter().skip(1) {
        let (mut f_all, mut d_all) = (vec![], vec![]);
        for i in 0..inputs.len() {
            for k in 0..freqs.len() {
                f_all.push(freqs[k]);
                d_all.push(db(law(i, k).abs()) - db(laws[0].1(i, k).abs()));
            }
        }
        println!("{name} | {:.1} | {:.1} | {:.1}", rms(&f_all, &d_all, 20.0, 2500.0), rms(&f_all, &d_all, 20.0, 200.0), rms(&f_all, &d_all, 200.0, 2500.0));
    }
}
