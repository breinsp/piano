//! Soundboard runtime: modal state, microphone mix, one step per sample.

use crate::kernels::{BoardBankCoef, BoardState, Kernels, DOFS, FORCES};
use crate::tables::{BoardBank, Tables};

/// Corner of the low-pass on the direct term, Hz.
///
/// The microphone weights of each mode are the Rayleigh integral at the mode's own
/// frequency, applied to its displacement. Sound pressure follows acceleration, and the
/// difference between the two laws is a memoryless feed-through of the forces on the
/// board: `Σ_n d_n·F_n` plus a term in `dF/dt` for the travel-time part. It cancels
/// the static pressure a steady force would otherwise give, and below a mode's resonance
/// it supplies the missing `(ω/ω_m)²`. At high frequencies a low mode no longer radiates
/// as one compact source (its lobes are larger than the wavelength and cancel), so the
/// term must fade out. `piano-soundboard --radiation-study` compares, against the
/// Rayleigh sum at the driving frequency (three bridge nodes and the keybed, Close left,
/// plate modes, 20 Hz–2.5 kHz), the RMS level error of each law:
///
/// | law | 20 Hz–2.5 kHz | 20–200 Hz | 200 Hz–2.5 kHz |
/// |---|---|---|---|
/// | displacement weights only (before) | 7.3 dB | 9.9 dB | 3.4 dB |
/// | acceleration weights (H1) | 3.9 dB | 2.3 dB | 4.9 dB |
/// | direct term, 2 stages, corner 150 / 300 / 600 / 1200 Hz | 3.3 / 2.7 / 2.5 / 2.9 dB | | |
/// | direct term, 3 stages, corner 150 / 300 / 600 / 1200 Hz | 4.4 / 3.3 / **2.6** / 2.6 dB | 2.3 dB | 2.9 dB |
/// | three groups of modes, 2 stages, best | 2.7 dB | 2.6 dB | 2.7 dB |
///
/// The two-stage filter `(1 + 2s/ωx)/(1 + s/ωx)²` at 600 Hz is 0.1 dB better in that band
/// but falls only as `2ωx/ω`: at 4 kHz the direct term still moved the board's output by
/// 1.4 dB, which fails the "within 1 dB at 4 and 8 kHz" test and is the bright attack
/// again. The three-stage form `(1 + 3s/ωx)/(1 + s/ωx)³` falls as `3(ωx/ω)²`. At 600 Hz
/// and at 1200 Hz it ties within 0.1 dB in every band of the study; 600 Hz is chosen
/// because it leaves a quarter as much of the term far above both corners, above the
/// study's 2.86 kHz trust limit, where the attack's brightness is at stake. The grouped
/// variant was evaluated with two stages only (best 2.7 dB). Hence three stages at 600 Hz.
pub const DIRECT_CORNER_HZ: f64 = 600.0;

/// Gain on the microphone mix, −2.4 dB, applied to every set's level in `set_mix`.
///
/// It sets how loud the default mix (Player 1, Close 1, Room 0) is, and moves every other mix by
/// the same.
pub const MIX_GAIN: f32 = 0.7612;

/// Three one-pole low-passes in cascade on one signal.
#[derive(Clone, Copy, Default)]
struct LowPass3 {
    y1: f64,
    y2: f64,
    y3: f64,
}

impl LowPass3 {
    fn step(&mut self, u: f64, a: f64) {
        self.y1 += a * (u - self.y1);
        self.y2 += a * (self.y1 - self.y2);
        self.y3 += a * (self.y2 - self.y3);
    }
}

pub struct Board {
    /// Modal displacements and increments, padded with silent modes like `Tables::b_bank`.
    pub p: Vec<f32>,
    pub w: Vec<f32>,
    /// Effective stereo weights on `w` and `p` after mixing the microphone sets.
    pub mic_w: Vec<[f32; 2]>,
    pub mic_p: Vec<[f32; 2]>,
    /// The same weights channel by channel and padded, for the kernel:
    /// on w left, w right, p left, p right.
    mic: [Vec<f32>; 4],
    /// Scratch for the kernel: change of each mode's increment in the last step.
    dw: Vec<f32>,
    /// Direct-term gains per channel on the forces on the bridge and the keybed
    /// (`d`), and on their change per sample (`e`); see `DIRECT_CORNER_HZ`.
    direct_d: [[f64; 2]; FORCES + 1],
    direct_e: [[f64; 2]; FORCES + 1],
    /// Low-pass coefficient at `DIRECT_CORNER_HZ`, and the gain that turns the
    /// difference of the two stages into the change per sample.
    lp_a: f64,
    lp_slope: f64,
    /// Filter state per channel, on Σ d·F and on Σ e·F.
    lp_d: [LowPass3; 2],
    lp_e: [LowPass3; 2],
    /// Δt² × acceleration of each bridge degree of freedom, from the last step.
    pub node_a: [f32; DOFS],
}

impl Board {
    pub fn new(n_modes: usize) -> Self {
        let len = BoardBank::padded(n_modes);
        Board {
            p: vec![0.0; len],
            w: vec![0.0; len],
            mic_w: vec![[0.0; 2]; n_modes],
            mic_p: vec![[0.0; 2]; n_modes],
            mic: std::array::from_fn(|_| vec![0.0; len]),
            dw: vec![0.0; len],
            direct_d: [[0.0; 2]; FORCES + 1],
            direct_e: [[0.0; 2]; FORCES + 1],
            lp_a: 0.0,
            lp_slope: 0.0,
            lp_d: [LowPass3::default(); 2],
            lp_e: [LowPass3::default(); 2],
            node_a: [0.0; DOFS],
        }
    }

    pub fn reset(&mut self) {
        self.p.fill(0.0);
        self.w.fill(0.0);
        self.lp_d = [LowPass3::default(); 2];
        self.lp_e = [LowPass3::default(); 2];
        self.node_a = [0.0; DOFS];
    }

    /// Mix the three microphone sets. `width` 1 keeps the stereo image, 0 is mono.
    pub fn set_mix(&mut self, t: &Tables, levels: [f32; 3], width: f32) {
        let (same, cross) = (0.5 * (1.0 + width), 0.5 * (1.0 - width));
        let levels = levels.map(|l| l * MIX_GAIN);
        for m in 0..self.mic_w.len() {
            let (mut w, mut p) = ([0.0f32; 2], [0.0f32; 2]);
            for set in 0..3 {
                for ch in 0..2 {
                    w[ch] += levels[set] * t.b_mic_w[m][set][ch];
                    p[ch] += levels[set] * t.b_mic_p[m][set][ch];
                }
            }
            self.mic_w[m] = [same * w[0] + cross * w[1], same * w[1] + cross * w[0]];
            self.mic_p[m] = [same * p[0] + cross * p[1], same * p[1] + cross * p[0]];
            for ch in 0..2 {
                self.mic[ch][m] = self.mic_w[m][ch];
                self.mic[2 + ch][m] = self.mic_p[m][ch];
            }
        }
        // Under a steady force a mode rests at p = g·F/κ, and under a force rising by ΔF
        // per sample its increment is w = g·ΔF/κ. The direct term cancels the first exactly.
        // For a ramp, w is exact but p keeps a residual of w·(1 − (1 − ρ)/κ): a one-sample
        // offset plus the damping lag, which the direct term does not cancel.
        self.direct_d = [[0.0; 2]; FORCES + 1];
        self.direct_e = [[0.0; 2]; FORCES + 1];
        for m in 0..self.mic_w.len() {
            let k = t.b_gain[m] as f64 / t.b_kappa[m] as f64;
            for n in 0..=FORCES {
                let psi = if n < FORCES { t.b_psi[m][n] } else { t.b_psi_kb[m] } as f64;
                for ch in 0..2 {
                    self.direct_d[n][ch] -= self.mic_p[m][ch] as f64 * k * psi;
                    self.direct_e[n][ch] -= self.mic_w[m][ch] as f64 * k * psi;
                }
            }
        }
        let a = 1.0 - (-2.0 * std::f64::consts::PI * DIRECT_CORNER_HZ / t.sample_rate as f64).exp();
        // For a ramp each stage lags its input by (1 − a)/a samples, so y2 − y3 is that
        // many samples of the ramp's slope.
        (self.lp_a, self.lp_slope) = (a, a / (1.0 - a));
    }

    /// Advance one sample. `f` are the forces on the bridge (at the nodes up and down, across the
    /// strings, then along them), `f_kb` the keybed force.
    pub fn step(&mut self, t: &Tables, k: &Kernels, f: &[f32; FORCES], f_kb: f32) -> [f32; 2] {
        let b = &t.b_bank;
        let [mwl, mwr, mpl, mpr] = &self.mic;
        let coef = BoardBankCoef {
            rho: &b.rho,
            kappa: &b.kappa,
            gain: &b.gain,
            psi_kb: &b.psi_kb,
            psi_t: &b.psi_t,
            mic: [mwl, mwr, mpl, mpr],
        };
        let out = (k.board_node_major)(BoardState { p: &mut self.p, w: &mut self.w }, &mut self.dw, coef, f, f_kb);
        self.node_a = out.node_a;
        let mut res = out.out;
        for ch in 0..2 {
            let (mut ud, mut ue) = (self.direct_d[FORCES][ch] * f_kb as f64, self.direct_e[FORCES][ch] * f_kb as f64);
            for n in 0..FORCES {
                ud += self.direct_d[n][ch] * f[n] as f64;
                ue += self.direct_e[n][ch] * f[n] as f64;
            }
            self.lp_d[ch].step(ud, self.lp_a);
            self.lp_e[ch].step(ue, self.lp_a);
            // L = (1 + 3s/ωx)/(1 + s/ωx)³: unity at DC with no first-order error (a ramp
            // passes exactly); and the matching band-limited change per sample of Σ e·F.
            // After `set_mix` changes the gains, this part follows through the filter
            // (about 1 ms) while the modal part switches at once.
            let (d, e) = (&self.lp_d[ch], &self.lp_e[ch]);
            res[ch] += (3.0 * d.y2 - 2.0 * d.y3 + self.lp_slope * (e.y2 - e.y3)) as f32;
        }
        res
    }

    /// Σ w² + κ·p·(p − w): the discrete energy up to the factor M/(2·Δt²).
    pub fn raw_energy(&self, t: &Tables) -> f64 {
        let mut e = 0.0f64;
        for m in 0..t.b_kappa.len() {
            let (p, w) = (self.p[m] as f64, self.w[m] as f64);
            e += w * w + t.b_kappa[m] as f64 * p * (p - w);
        }
        e
    }

    /// Displacement increment of each bridge degree of freedom over the last step.
    pub fn node_increment(&self, t: &Tables) -> [f64; DOFS] {
        let mut inc = [0.0f64; DOFS];
        for m in 0..t.b_psi.len() {
            for j in 0..DOFS {
                inc[j] += t.b_psi[m][j] as f64 * self.w[m] as f64;
            }
        }
        inc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernels::NODES;
    use crate::{Instrument, Quality, SoundboardData, TableParams};

    fn tables(damping: f32) -> Tables {
        let p = TableParams { quality: Quality::Eco, board_damping: damping, ..TableParams::default() };
        Tables::build(&Instrument::concert_grand(), &SoundboardData::synthetic(24, 3), 48_000.0, &p)
    }

    fn impulse_response(t: &Tables, src: usize, dst: usize) -> Vec<f32> {
        let k = Kernels::scalar();
        let mut b = Board::new(t.b_rho.len());
        b.set_mix(t, [0.0, 1.0, 0.0], 1.0);
        (0..2000)
            .map(|i| {
                let mut f = [0.0f32; FORCES];
                if i == 0 {
                    f[src] = 1.0;
                }
                b.step(t, &k, &f, 0.0);
                b.node_a[dst]
            })
            .collect()
    }

    #[test]
    fn impulse_response_is_reciprocal() {
        let t = tables(1.0);
        let (ab, ba) = (impulse_response(&t, 2, 9), impulse_response(&t, 9, 2));
        let scale = ab.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(scale > 0.0);
        for i in 0..ab.len() {
            assert!((ab[i] - ba[i]).abs() <= 1.0e-4 * scale, "sample {i}: {} vs {}", ab[i], ba[i]);
        }
    }

    #[test]
    fn a_push_across_the_strings_and_one_up_and_down_answer_each_other() {
        // Reciprocity between the bridge's two directions: both act on the same modes, through
        // the up-and-down shape at one node and the rocking at the other.
        let t = tables(1.0);
        let (ab, ba) = (impulse_response(&t, 2, NODES + 9), impulse_response(&t, NODES + 9, 2));
        let scale = ab.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(scale > 0.0);
        for i in 0..ab.len() {
            assert!((ab[i] - ba[i]).abs() <= 1.0e-4 * scale, "sample {i}: {} vs {}", ab[i], ba[i]);
        }
    }

    #[test]
    fn stays_silent_without_input_and_rings_after_an_impulse() {
        let t = tables(1.0);
        let k = Kernels::scalar();
        let mut b = Board::new(t.b_rho.len());
        b.set_mix(&t, [0.0, 1.0, 0.0], 1.0);
        let zero = [0.0f32; FORCES];
        assert_eq!(b.step(&t, &k, &zero, 0.0), [0.0, 0.0]);
        assert_eq!(b.raw_energy(&t), 0.0);
        b.step(&t, &k, &zero, 1000.0);
        let e0 = b.raw_energy(&t);
        assert!(e0 > 0.0);
        let mut heard = 0.0f32;
        for _ in 0..4800 {
            let o = b.step(&t, &k, &zero, 0.0);
            heard = heard.max(o[0].abs());
        }
        assert!(heard > 0.0);
        assert!(b.raw_energy(&t) < e0);
    }

    #[test]
    fn undamped_board_keeps_its_energy() {
        let t = tables(0.0);
        let k = Kernels::scalar();
        let mut b = Board::new(t.b_rho.len());
        let mut f = [0.0f32; FORCES];
        f[5] = 1.0;
        b.step(&t, &k, &f, 0.0);
        let zero = [0.0f32; FORCES];
        b.step(&t, &k, &zero, 0.0);
        let e0 = b.raw_energy(&t);
        for _ in 0..48_000 {
            b.step(&t, &k, &zero, 0.0);
        }
        assert!((b.raw_energy(&t) / e0 - 1.0).abs() < 1.0e-3);
    }

    /// Left output of the board (Close microphones) for a force `f(t)` at node 5, newtons.
    fn drive(t: &Tables, seconds: f64, f: impl Fn(f64) -> f32) -> Vec<f32> {
        let k = Kernels::detect();
        let mut b = Board::new(t.b_rho.len());
        b.set_mix(t, [0.0, 1.0, 0.0], 1.0);
        let n = (seconds * 48_000.0) as usize;
        (0..n)
            .map(|i| {
                let mut force = [0.0f32; FORCES];
                force[5] = f(i as f64 / 48_000.0);
                b.step(t, &k, &force, 0.0)[0]
            })
            .collect()
    }

    /// Amplitude of the component at `freq` of a signal holding a whole number of its periods.
    fn amplitude(sig: &[f32], freq: f64) -> f64 {
        let (re, im) = phasor(sig, freq);
        (re * re + im * im).sqrt()
    }

    /// Complex amplitude (re, im) of the component at `freq` of a signal holding a whole number of its periods.
    fn phasor(sig: &[f32], freq: f64) -> (f64, f64) {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, v) in sig.iter().enumerate() {
            let ph = 2.0 * std::f64::consts::PI * freq * i as f64 / 48_000.0;
            re += *v as f64 * ph.cos();
            im -= *v as f64 * ph.sin();
        }
        (2.0 * re / sig.len() as f64, 2.0 * im / sig.len() as f64)
    }

    /// Raised-cosine ramp from 0 to 1 over `rise` seconds.
    fn ramp(s: f64, rise: f64) -> f64 {
        0.5 - 0.5 * (std::f64::consts::PI * (s / rise).min(1.0)).cos()
    }

    #[test]
    fn a_constant_force_gives_no_steady_pressure() {
        let t = tables(1.0);
        // 1 N, switched on over 10 ms.
        let out = drive(&t, 6.0, |s| ramp(s, 0.01) as f32);
        let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let tail = out[out.len() - 48_000..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.0);
        assert!(tail < 1.0e-4 * peak, "steady output {tail:e} against a peak of {peak:e} while the force rose");
    }

    #[test]
    fn a_constant_force_gives_no_steady_pressure_on_the_real_board() {
        // All 539 modes of the shipped asset, summed in f32 by the kernel.
        let data = SoundboardData::from_bytes(include_bytes!("../../../assets/soundboard.bin")).unwrap();
        let p = TableParams { quality: Quality::Standard, ..TableParams::default() };
        let t = Tables::build(&Instrument::concert_grand(), &data, 48_000.0, &p);
        assert_eq!(t.b_rho.len(), 539);
        let k = Kernels::detect();
        let mut b = Board::new(t.b_rho.len());
        b.set_mix(&t, [0.0, 1.0, 0.0], 1.0);
        let (mut peak, mut tail) = (0.0f32, 0.0f32);
        // 4 s: the slowest modes' ring has fallen below the rounding floor by the last quarter
        // second (at 3–4 s it is still 1.7e-5, at 3.75–4 s 2.5e-6 against a bound of 1.0e-5).
        let n = 4 * 48_000;
        for i in 0..n {
            let mut f = [0.0f32; FORCES];
            f[8] = ramp(i as f64 / 48_000.0, 0.01) as f32;
            let o = b.step(&t, &k, &f, 0.0)[0].abs();
            peak = peak.max(o);
            if i >= n - 12_000 {
                tail = tail.max(o);
            }
        }
        // At rest every mode holds p = g·F/κ, and the direct term subtracts Σ mic_p·g·F/κ.
        // What is left is rounding: each f32 term mic_p·p carries a relative error of a few
        // ε = 2⁻²⁴ (from g, κ, the rest position and the product), and the f32 sum of 539
        // terms adds at most 539·ε of the running magnitude. So bound by (8 + 539)·ε·Σ|mic_p·p|.
        let magnitude: f64 = (0..t.b_rho.len()).map(|m| (b.mic_p[m][0] as f64 * b.p[m] as f64).abs()).sum();
        let bound = (8.0 + t.b_rho.len() as f64) * f32::EPSILON as f64 / 2.0 * magnitude;
        assert!(peak > 0.0);
        assert!((tail as f64) <= bound, "steady output {tail:e} above the f32 rounding bound {bound:e} (peak {peak:e})");
    }

    #[test]
    fn below_the_lowest_mode_pressure_rises_12_db_per_octave() {
        let t = tables(1.0);
        assert!(t.b_rho.len() == 24 && SoundboardData::synthetic(24, 3).freq[0] > 60.0);
        let level = |freq: f64| {
            let out = drive(&t, 6.0, |s| (ramp(s, 1.0) * (2.0 * std::f64::consts::PI * freq * s).sin()) as f32);
            // The last two seconds: a whole number of periods at 5 and 10 Hz.
            20.0 * amplitude(&out[out.len() - 96_000..], freq).log10()
        };
        let rise = level(10.0) - level(5.0);
        assert!((rise - 12.0).abs() < 1.5, "5 Hz to 10 Hz: {rise:.2} dB");
    }

    #[test]
    fn a_mode_driven_at_its_own_frequency_radiates_as_before() {
        // One mode with a large travel-time term, so both weights matter.
        let (freq, sr) = (200.0f32, 48_000.0f32);
        let omega = 2.0 * std::f32::consts::PI * freq;
        let mut data = SoundboardData::rigid();
        data.freq.push(freq);
        data.sigma.push(std::f32::consts::PI * freq * 0.02);
        data.psi.push(std::array::from_fn(|j| if j == 5 { 0.5 } else { 0.0 }));
        data.psi_h.push([0.0; NODES]);
        data.psi_l.push([0.0; NODES]);
        data.psi_kb.push(0.0);
        data.mic_p.push([[0.0; 2], [-2.0e3, 1.0e3], [0.0; 2]]);
        data.mic_v.push([[0.0; 2], [1.5e3 / omega, -0.5e3 / omega], [0.0; 2]]);
        let p = TableParams { quality: Quality::Eco, ..TableParams::default() };
        let t = Tables::build(&Instrument::concert_grand(), &data, sr, &p);
        let k = Kernels::detect();
        let mut b = Board::new(1);
        b.set_mix(&t, [0.0, 1.0, 0.0], 1.0);
        let (mut new, mut old) = (vec![], vec![]);
        for i in 0..96_000 {
            let mut f = [0.0f32; FORCES];
            f[5] = (omega as f64 * i as f64 / sr as f64).sin() as f32;
            new.push(b.step(&t, &k, &f, 0.0)[0]);
            // The superseded formula: displacement and velocity weighted at the mode's own frequency.
            old.push(MIX_GAIN * (data.mic_p[0][1][0] * b.p[0] + data.mic_v[0][1][0] * sr * b.w[0]));
        }
        // The last second, after the start has died away (σ = 12.6/s): 200 whole periods.
        let tail = |v: &[f32]| amplitude(&v[48_000..], freq as f64);
        let diff = 20.0 * (tail(&new) / tail(&old)).log10();
        assert!(tail(&old) > 0.0 && diff.abs() < 0.5, "new against old: {diff:.3} dB");
    }

    #[test]
    fn far_above_the_corner_the_output_is_unchanged() {
        // The real board: a force at a bridge node at 4 and 8 kHz radiates as through the
        // modal weights alone, so the direct term cannot brighten an attack.
        let data = SoundboardData::from_bytes(include_bytes!("../../../assets/soundboard.bin")).unwrap();
        let p = TableParams { quality: Quality::Eco, ..TableParams::default() };
        let t = Tables::build(&Instrument::concert_grand(), &data, 48_000.0, &p);
        let k = Kernels::detect();
        for freq in [4000.0f64, 8000.0] {
            let mut b = Board::new(t.b_rho.len());
            b.set_mix(&t, [0.0, 1.0, 0.0], 1.0);
            let (mut with, mut modal) = (vec![], vec![]);
            for i in 0..24_000 {
                let s = i as f64 / 48_000.0;
                let mut f = [0.0f32; FORCES];
                f[8] = (ramp(s, 0.1) * (2.0 * std::f64::consts::PI * freq * s).sin()) as f32;
                with.push(b.step(&t, &k, &f, 0.0)[0]);
                modal.push((0..t.b_rho.len()).map(|m| b.mic_p[m][0] * b.p[m] + b.mic_w[m][0] * b.w[m]).sum::<f32>());
            }
            // The last quarter second: a whole number of periods.
            let level = |v: &[f32]| 20.0 * amplitude(&v[12_000..], freq).log10();
            let diff = level(&with) - level(&modal);
            assert!(diff.abs() < 1.0, "{freq} Hz: {diff:.2} dB from the modal weights alone");
        }
    }

    #[test]
    fn the_default_mix_keeps_the_bass_in_phase() {
        // The shipped board and the default microphone mix: forces at bass-bridge keys, nine
        // tones from 45 to 90 Hz at once. Summed over keys and tones, the zero-lag correlation of
        // the two channels must be clearly positive, as a listener's 63 Hz octave needs.
        let data = SoundboardData::from_bytes(include_bytes!("../../../assets/soundboard.bin")).unwrap();
        let p = TableParams { quality: Quality::Standard, ..TableParams::default() };
        let t = Tables::build(&Instrument::concert_grand(), &data, 48_000.0, &p);
        let k = Kernels::detect();
        let tones: Vec<f64> = (0..9).map(|i| 45.0 + 5.5 * i as f64).map(|f| (f * 2.0).round() / 2.0).collect();
        let (mut cross, mut pl, mut pr) = (0.0f64, 0.0f64, 0.0f64);
        for key in [3usize, 8, 12, 16, 19] {
            let (a, b, wa, wb) = crate::geometry::key_nodes(key);
            let mut bd = Board::new(t.b_rho.len());
            bd.set_mix(&t, crate::LiveParams::default().mic_levels, 1.0);
            let (settle, n) = (96_000usize, 96_000usize);
            let (mut l, mut r) = (vec![], vec![]);
            for i in 0..settle + n {
                let s = i as f64 / 48_000.0;
                let v = ramp(s, 0.5) * tones.iter().map(|f| (2.0 * std::f64::consts::PI * f * s).sin()).sum::<f64>();
                let mut f = [0.0f32; FORCES];
                f[a] += wa * v as f32;
                f[b] += wb * v as f32;
                let o = bd.step(&t, &k, &f, 0.0);
                if i >= settle {
                    l.push(o[0]);
                    r.push(o[1]);
                }
            }
            for &freq in &tones {
                let (zl, zr) = (phasor(&l, freq), phasor(&r, freq));
                cross += zl.0 * zr.0 + zl.1 * zr.1;
                pl += zl.0 * zl.0 + zl.1 * zl.1;
                pr += zr.0 * zr.0 + zr.1 * zr.1;
            }
        }
        let corr = cross / (pl * pr).sqrt();
        assert!(corr > 0.5, "45-90 Hz, bass bridge: left/right correlation {corr:.2}");
    }

    #[test]
    fn width_zero_is_mono() {
        let t = tables(1.0);
        let mut b = Board::new(t.b_rho.len());
        b.set_mix(&t, [0.3, 0.5, 0.2], 0.0);
        assert!(b.mic_w.iter().all(|m| (m[0] - m[1]).abs() < 1.0e-6));
        assert!(b.mic_p.iter().all(|m| (m[0] - m[1]).abs() < 1.0e-6));
    }
}
