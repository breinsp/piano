//! `piano-soundboard --law-study`: the engine's radiation law against what the forced board
//! radiates at the driving frequency.
//!
//! The engine gives every mode two weights taken at the mode's own frequency, one on its
//! displacement and one on its velocity, and adds a direct term (`board.rs`). Between a mode's
//! frequency and the direct term's corner that makes the mode radiate as `Re G + j(ω/ω_m)·Im G`
//! per unit acceleration: the imaginary part of its weight grows with the driving frequency, as
//! the phase of one short travel time would. The boundary elements give the low modes phases
//! that are no short travel time (the wave round the rim, the floor's and the lid's images), so
//! this study solves the boundary elements once more for the board's forced shape at the driving
//! frequency and prints how far the law is from it, with the weights as they ship and under
//! two other rules for the modes the boundary elements radiate.

use crate::radiation::{unbaffled_sums, Radiator, RHO_AIR, UNBAFFLED_BELOW};
use crate::unbaffled::Unbaffled;
use faer::c64;
use piano_engine::board::DIRECT_CORNER_HZ;
use std::f64::consts::PI;

/// One mode as the engine has it at one microphone: frequency, Hz; decay rate, 1/s; shape at
/// the point the force acts on; weights on its displacement and on its velocity.
#[derive(Clone, Copy, Debug)]
pub struct LawMode {
    pub freq: f64,
    pub sigma: f64,
    pub psi: f64,
    pub p: f64,
    pub v: f64,
}

/// What to make of a weight `p + jω_m·v` taken at the mode's own frequency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    /// Real part on the displacement, imaginary part on the velocity: exact at the mode's own
    /// frequency in size and phase.
    Split,
    /// The weight's size on the displacement with the sign of its real part, nothing on the
    /// velocity: the size is right at the mode's own frequency and stays as it is away from it.
    Size,
    /// The real part alone.
    Real,
}

/// The two weights of a mode at `freq` under `rule`.
pub fn reweigh(p: f64, v: f64, freq: f64, rule: Rule) -> (f64, f64) {
    match rule {
        Rule::Split => (p, v),
        Rule::Size => (p.hypot(2.0 * PI * freq * v).copysign(p), 0.0),
        Rule::Real => (p, 0.0),
    }
}

/// Pressure per newton at `freq` under the engine's law, in continuous time: each mode's
/// displacement and velocity with its two weights, and the direct term through its low-pass
/// `(1 + 3s/ωx)/(1 + s/ωx)³` (on the velocity weights `1/(1 + s/ωx)³`).
pub fn engine_law(modes: &[LawMode], freq: f64) -> c64 {
    let w = 2.0 * PI * freq;
    let s = c64::new(1.0, freq / DIRECT_CORNER_HZ);
    let den = s * s * s;
    let (l, e) = (c64::new(1.0, 3.0 * freq / DIRECT_CORNER_HZ) / den, c64::new(1.0, 0.0) / den);
    let mut out = c64::new(0.0, 0.0);
    for m in modes {
        let wm = 2.0 * PI * m.freq;
        let q = c64::new(m.psi, 0.0) / c64::new(wm * wm - w * w, 2.0 * m.sigma * w);
        out += c64::new(m.p, w * m.v) * q - (l * m.p + e * c64::new(0.0, w * m.v)) * (m.psi / (wm * wm));
    }
    out
}

/// Pressure per newton at the three pairs when the board is driven at `freq`, below the
/// change-over: the boundary elements' radiation of the forced shape itself. `shapes` holds
/// each mode's pistons, `modes` its frequency, decay rate and shape at the force (the weights
/// are not used).
pub fn forced(rad: &Radiator, screen: &Unbaffled, shapes: &[Vec<f64>], modes: &[LawMode], freq: f64) -> [[c64; 2]; 3] {
    assert!(freq < UNBAFFLED_BELOW, "the forced board is solved by boundary elements, below {UNBAFFLED_BELOW} Hz");
    let w = 2.0 * PI * freq;
    // Velocity of every piston per newton, jω·Σ q_m·φ_m: a complex shape, radiated as its real
    // and its imaginary part.
    let pistons = shapes.first().map_or(0, |s| s.len());
    let (mut re, mut im) = (vec![0.0; pistons], vec![0.0; pistons]);
    for (m, shape) in modes.iter().zip(shapes) {
        let wm = 2.0 * PI * m.freq;
        let vel = c64::new(0.0, w) * c64::new(m.psi, 0.0) / c64::new(wm * wm - w * w, 2.0 * m.sigma * w);
        for (n, s) in shape.iter().enumerate() {
            re[n] += vel.re * s;
            im[n] += vel.im * s;
        }
    }
    let (a, b) = (unbaffled_sums(rad, screen, &re, freq).0, unbaffled_sums(rad, screen, &im, freq).0);
    // The sums are in the Rayleigh sum's units: pressure over jωρ·area/(2π).
    let factor = c64::new(0.0, w * RHO_AIR * rad.area / (2.0 * PI));
    std::array::from_fn(|set| std::array::from_fn(|ch| factor * c64::new(a[set][ch].0 - b[set][ch].1, a[set][ch].1 + b[set][ch].0)))
}

/// The board as the solver builds it, kept for the study: the radiator, the screen, each plate
/// mode's pistons in the asset's order, and the asset.
pub struct Parts {
    pub rad: Radiator,
    pub screen: Unbaffled,
    pub shapes: Vec<Vec<f64>>,
    pub data: piano_engine::SoundboardData,
}

/// The Close pair's microphones are taken without their bass cut: the study is about the board.
pub fn parts(spacing: f64, setup: &crate::Setup) -> Parts {
    let setup = &crate::Setup { close_cut: None, ..*setup };
    use crate::radiation::{BLOCK, FLOOR, RIM};
    let board = crate::model::BoardModel::new(spacing);
    let modes = crate::plate::solve(&board.grid, &board.props, crate::plate::Edge::Clamped, crate::F_KEEP);
    let moving = board.moving_nodes();
    let rad = Radiator { xy: moving.iter().map(|&n| board.node_board_xy(n)).collect(), area: spacing * spacing, mics: setup.mics };
    let screen = Unbaffled::new(&board, BLOCK, setup.rim.then_some(RIM), setup.floor.then_some(FLOOR));
    let shapes = modes.shapes.iter().map(|shape| moving.iter().map(|&n| shape[n]).collect()).collect();
    Parts { rad, screen, shapes, data: crate::build_with(spacing, setup).0 }
}

/// Print the study (`--law-study`).
pub fn study(spacing: f64, setup: &crate::Setup) {
    use piano_engine::geometry::key_nodes;
    let Parts { rad, screen, shapes, data } = parts(spacing, setup);
    let grand = piano_engine::Instrument::concert_grand();
    let rules = [("as split", Rule::Split), ("size", Rule::Size), ("real part", Rule::Real)];
    let names = ["Player", "Close", "Room"];
    println!("The engine's law against the forced board's radiation at the driving frequency, {} plate modes, grid {spacing} m.", shapes.len());
    println!("Per pair: the forced board, dB re 1 Pa/N (mean power of the two channels), then the law minus it, dB, with the weights");
    println!("of the modes below {UNBAFFLED_BELOW:.0} Hz {}; last the phase between the pair's channels, forced board and law as split, degrees.", rules.map(|r| r.0).join(" / "));
    println!("key   Hz     | {}", names.map(|n| format!("{n:^44}")).join(" | "));
    // (frequency, set, error per rule)
    let mut errors: Vec<(f64, usize, [f64; 3])> = Vec::new();
    for key in [3usize, 8, 12, 15, 20, 24, 27, 31, 36, 41, 46, 51] {
        let note = &grand.notes[key];
        let f1 = (note.tension / note.mu).sqrt() / (2.0 * note.length);
        let (a, b, wa, wb) = key_nodes(key);
        let at = |set: usize, ch: usize, rule: Rule| -> Vec<LawMode> {
            (0..shapes.len()).map(|m| {
                let freq = data.freq[m] as f64;
                let (p, v) = (data.mic_p[m][set][ch] as f64, data.mic_v[m][set][ch] as f64);
                let (p, v) = if freq < UNBAFFLED_BELOW { reweigh(p, v, freq, rule) } else { (p, v) };
                LawMode { freq, sigma: data.sigma[m] as f64, psi: (wa * data.psi[m][a] + wb * data.psi[m][b]) as f64, p, v }
            }).collect()
        };
        for n in 1..=4 {
            let f = n as f64 * f1;
            if f >= UNBAFFLED_BELOW {
                break;
            }
            let truth = forced(&rad, &screen, &shapes, &at(0, 0, Rule::Split), f);
            let power = |z: [c64; 2]| 0.5 * (z[0].norm_sqr() + z[1].norm_sqr());
            let mut cells = Vec::new();
            for set in 0..3 {
                let law = rules.map(|(_, rule)| [engine_law(&at(set, 0, rule), f), engine_law(&at(set, 1, rule), f)]);
                let err = law.map(|z| 10.0 * (power(z) / power(truth[set])).log10());
                errors.push((f, set, err));
                let between = |z: [c64; 2]| (z[0] * z[1].conj()).arg().to_degrees();
                cells.push(format!("{:6.1}  {:+5.1} {:+5.1} {:+5.1}  {:+5.0} {:+5.0}", 10.0 * power(truth[set]).log10(), err[0], err[1], err[2], between(truth[set]), between(law[0])));
            }
            println!("{:3}  {f:6.1} | {}", key, cells.join(" | "));
        }
    }
    println!("\nRMS of the law minus the forced board, dB ({}), and its mean:", rules.map(|r| r.0).join(" / "));
    for (lo, hi) in [(0.0, 600.0), (0.0, 100.0), (100.0, 250.0), (250.0, 600.0)] {
        let cells: Vec<String> = (0..3).map(|set| {
            let sel: Vec<&[f64; 3]> = errors.iter().filter(|e| e.1 == set && e.0 >= lo && e.0 < hi).map(|e| &e.2).collect();
            let rms: Vec<String> = (0..3).map(|r| format!("{:4.1}", (sel.iter().map(|e| e[r] * e[r]).sum::<f64>() / sel.len().max(1) as f64).sqrt())).collect();
            let mean: Vec<String> = (0..3).map(|r| format!("{:+5.1}", sel.iter().map(|e| e[r]).sum::<f64>() / sel.len().max(1) as f64)).collect();
            format!("{} {} ({}; {} points)", names[set], rms.join(" / "), mean.join(" / "), sel.len())
        }).collect();
        println!("  {lo:3.0}-{hi:3.0} Hz: {}", cells.join(" | "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_the_corner_the_law_weighs_a_modes_acceleration() {
        // One mode at 10 Hz with a weight on its displacement only, driven far below the direct
        // term's corner: the modal part and the direct term together are the weight per unit
        // acceleration, W/(−ω_m²), times the acceleration −ω²·q. (Up to the mode's damping lag,
        // 2jσω over ω_m² − ω² + 2jσω, which the direct term does not cancel: a light mode.)
        let mode = LawMode { freq: 10.0, sigma: 0.01, psi: 0.3, p: -7.0, v: 0.0 };
        for f in [4.0, 25.0] {
            let (w, wm) = (2.0 * PI * f, 2.0 * PI * 10.0);
            let q = c64::new(mode.psi, 0.0) / c64::new(wm * wm - w * w, 2.0 * mode.sigma * w);
            let want = q * (-w * w) * (mode.p / (-wm * wm));
            let got = engine_law(&[mode], f);
            assert!((got - want).norm() < 0.01 * want.norm(), "{f} Hz: {got:?} against {want:?}");
        }
        // A weight on the velocity counts as an imaginary part that grows with the frequency:
        // at 2.5 times the mode's frequency it stands for 2.5 times as much, a quarter turn on
        // (less the few degrees its part of the direct term lags through the low-pass).
        let turned = LawMode { p: 0.0, v: -7.0 / (2.0 * PI * 10.0), ..mode };
        let ratio = engine_law(&[turned], 25.0) / engine_law(&[mode], 25.0);
        assert!((ratio.norm() / 2.5 - 1.0).abs() < 0.02 && (ratio.arg().to_degrees() - 90.0).abs() < 10.0, "{ratio:?}");
        // A mode far above the corner, driven above it, is left with its displacement weight:
        // the direct term has fallen to 3·(600 Hz)²·(1/f_m² − 1/f²) of it, under one per cent.
        let high = LawMode { freq: 10_000.0, ..mode };
        let (w, wm) = (2.0 * PI * 20_000.0, 2.0 * PI * 10_000.0);
        let plain = c64::new(high.psi * high.p, 0.0) / c64::new(wm * wm - w * w, 2.0 * high.sigma * w);
        let got = engine_law(&[high], 20_000.0);
        assert!((got - plain).norm() < 0.01 * plain.norm(), "{got:?} against {plain:?}");
    }

    #[test]
    fn a_weight_keeps_its_size_or_its_real_part_under_the_other_rules() {
        let (f, omega) = (50.0, 2.0 * PI * 50.0);
        // 3 − 4j: size 5, real part 3.
        assert_eq!(reweigh(3.0, -4.0 / omega, f, Rule::Split), (3.0, -4.0 / omega));
        let (p, v) = reweigh(3.0, -4.0 / omega, f, Rule::Size);
        assert!((p - 5.0).abs() < 1.0e-12 && v == 0.0, "{p} {v}");
        let (p, v) = reweigh(-3.0, 4.0 / omega, f, Rule::Size);
        assert!((p + 5.0).abs() < 1.0e-12 && v == 0.0, "{p} {v}");
        assert_eq!(reweigh(3.0, -4.0 / omega, f, Rule::Real), (3.0, 0.0));
    }

    #[test]
    fn at_a_modes_own_frequency_the_law_gives_what_the_forced_board_radiates() {
        // A coarse board driven at key C2's bridge point at its first mode's frequency: that
        // mode carries nearly all of the motion, and there the law is exact by construction.
        // The boundary elements, solved for the forced shape, must give the same pressure at
        // every pair, in size (within 1 dB) and in phase (within 20 degrees).
        let setup = crate::Setup::default();
        let (rad, screen, shapes, data) = crate::law::tests::coarse(&setup);
        let (a, b, wa, wb) = piano_engine::geometry::key_nodes(15);
        let freq = data.freq[0] as f64;
        let truth = forced(&rad, &screen, &shapes, &at_key(&data, shapes.len(), a, b, wa, wb, 0, 0), freq);
        for set in 0..3 {
            for ch in 0..2 {
                let law = engine_law(&at_key(&data, shapes.len(), a, b, wa, wb, set, ch), freq);
                let (db, turn) = (20.0 * (law.norm() / truth[set][ch].norm()).log10(), (law / truth[set][ch]).arg().to_degrees());
                assert!(db.abs() < 1.0 && turn.abs() < 20.0, "set {set} channel {ch}: {db:+.2} dB, {turn:+.1} degrees");
            }
        }
    }

    /// A coarse board as the solver builds it: radiator, screen, each plate mode's pistons in the
    /// asset's order, and the asset.
    pub fn coarse(setup: &crate::Setup) -> (Radiator, Unbaffled, Vec<Vec<f64>>, piano_engine::SoundboardData) {
        let parts = crate::law::parts(0.05, setup);
        (parts.rad, parts.screen, parts.shapes, parts.data)
    }

    fn at_key(data: &piano_engine::SoundboardData, plate: usize, a: usize, b: usize, wa: f32, wb: f32, set: usize, ch: usize) -> Vec<LawMode> {
        (0..plate).map(|m| LawMode {
            freq: data.freq[m] as f64,
            sigma: data.sigma[m] as f64,
            psi: (wa * data.psi[m][a] + wb * data.psi[m][b]) as f64,
            p: data.mic_p[m][set][ch] as f64,
            v: data.mic_v[m][set][ch] as f64,
        }).collect()
    }
}
