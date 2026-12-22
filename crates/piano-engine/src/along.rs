//! The lengthwise motion of a string and the pull it gives the bridge.
//!
//! A string that moves sideways is longer than one at rest. Were its pull the same all along the
//! string, it would follow the square of the slope's mean. The string's own mass lets it do so only
//! well below its first lengthwise mode, 16 to 20 times the note's own pitch. Around those modes the
//! pull at the bridge is up to Q times larger, at the sums of the partials' frequencies: the
//! "phantom partials" between the string's own ones, loudest in the bass between 0.7 and 3 kHz.
//!
//! The model is that of Bank, Zambon and Fontana (IEEE Trans. Audio Speech Lang. Process. 18,
//! 2010): the uniform pull Σ uₙ², uₙ being partial n's amplitude scaled so that this sum is the
//! relative change of the tension, plus for each lengthwise mode k what its inertia changes,
//! −2·(−1)ᵏ·(H_k − 1)·Σ uₙ·uₙ₊ₖ, with H_k the response of the mode, 1 for a slow push. As there, all
//! odd modes share the sum for k = 3 and all even ones that for k = 4.

/// Lengthwise modes of one string, modes 1 to `MODES`.
pub const MODES: usize = 8;
/// Quality factor of the lengthwise modes on a bridge that does not give way. Bank and Sujbert
/// (J. Acoust. Soc. Am. 117, 2005) found the second mode of an F1 string at 1380 Hz and its decay
/// time 0.15 s, π·1380·0.15: the string itself loses no more than that. The bridge takes more
/// from most modes (`Tables::build`).
pub const LENGTHWISE_Q: f64 = 650.0;

/// Decay rate of a lengthwise mode at `f` Hz by the string's own loss, 1/s.
pub fn own_loss(f: f64) -> f64 {
    std::f64::consts::PI * f / LENGTHWISE_Q
}

/// The lengthwise modes of one string, for `AlongState::step`. A mode out of hearing is all zeros.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AlongCoef {
    rho: [f32; MODES],
    kappa: [f32; MODES],
    /// −2·(−1)ᵏ: how the mode's part of the pull adds up at the bridge.
    gain: [f32; MODES],
}

impl AlongCoef {
    /// Modes at `f1`, 2·`f1`, … Hz below `f_limit`, each dying at the rate `loss` gives for its
    /// frequency, 1/s, one sample being `dt` seconds.
    pub fn new(f1: f64, loss: impl Fn(f64) -> f64, dt: f64, f_limit: f64) -> Self {
        let mut c = Self::default();
        for i in 0..MODES {
            let f = f1 * (i + 1) as f64;
            if f >= f_limit {
                break;
            }
            let r = (-loss(f) * dt).exp();
            c.rho[i] = (r * r) as f32;
            c.kappa[i] = (1.0 + r * r - 2.0 * r * (2.0 * std::f64::consts::PI * f * dt).cos()) as f32;
            c.gain[i] = if i % 2 == 0 { 2.0 } else { -2.0 };
        }
        c
    }

    /// Decay rate of mode `i + 1`, 1/s.
    pub fn decay(&self, i: usize, dt: f64) -> f64 {
        -0.5 * (self.rho[i] as f64).ln() / dt
    }

    /// Whether any mode is within hearing.
    pub fn any(&self) -> bool {
        self.gain[0] != 0.0
    }
}

/// How far each lengthwise mode has followed its sum, and its change in the last sample.
#[derive(Clone, Copy, Debug, Default)]
pub struct AlongState {
    q: [f32; MODES],
    w: [f32; MODES],
}

impl AlongState {
    /// Advance one sample. `odd` and `even` are Σ uₙ·uₙ₊₃ and Σ uₙ·uₙ₊₄. Returns what the modes'
    /// inertia adds to the uniform pull at the bridge, as a share of the string's tension.
    #[inline(always)]
    pub fn step(&mut self, k: &AlongCoef, odd: f32, even: f32) -> f32 {
        let mut add = [0.0f32; MODES];
        for i in 0..MODES {
            let sum = if i % 2 == 0 { odd } else { even };
            // The state from the last step answers the sum of this one: `q` after the update
            // belongs to the next sample, and set against this sum it would add its slope.
            let behind = sum - self.q[i];
            add[i] = -k.gain[i] * behind;
            self.w[i] = k.rho[i] * self.w[i] + k.kappa[i] * behind;
            self.q[i] += self.w[i];
        }
        ((add[0] + add[4]) + (add[1] + add[5])) + ((add[2] + add[6]) + (add[3] + add[7]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 48_000.0;

    /// The dynamic pull after `seconds` of a sum for the odd modes that swings at `freq`: its peak
    /// over the last 20 ms.
    fn driven(freq: f64, seconds: f64) -> f64 {
        let k = AlongCoef::new(700.0, own_loss, DT, 20_000.0);
        let mut s = AlongState::default();
        let n = (seconds / DT) as usize;
        let mut peak = 0.0f64;
        for i in 0..n {
            let out = s.step(&k, (2.0 * std::f64::consts::PI * freq * i as f64 * DT).sin() as f32, 0.0);
            if i + 960 >= n {
                peak = peak.max(out.abs() as f64);
            }
        }
        peak
    }

    #[test]
    fn a_steady_or_slow_swing_leaves_the_uniform_pull_alone() {
        let k = AlongCoef::new(700.0, own_loss, DT, 20_000.0);
        let mut s = AlongState::default();
        let mut last = f32::MAX;
        for _ in 0..192_000 {
            last = s.step(&k, 1.0, 1.0);
        }
        assert!(last.abs() < 1.0e-3, "{last}");
        // 2·Σ(f/k·f1)² over the odd modes 1 to 7 at a tenth of the first mode: 0.0235.
        let slow = driven(70.0, 3.0);
        assert!((0.022..0.026).contains(&slow), "{slow}");
    }

    #[test]
    fn a_swing_at_a_lengthwise_mode_rings_up() {
        // Twice the mode's quality factor: +2·Q against a sum of 1.
        let peak = driven(700.0, 3.0);
        assert!((peak / (2.0 * LENGTHWISE_Q) - 1.0).abs() < 0.02, "{peak}");
        // The third mode too, and the second not: that one belongs to the even sum.
        assert!(driven(2100.0, 3.0) > LENGTHWISE_Q);
        assert!(driven(1400.0, 3.0) < 5.0);
    }

    #[test]
    fn the_second_mode_of_f1_dies_as_fast_as_measured() {
        // Bank and Sujbert (J. Acoust. Soc. Am. 117, 2005) measured 1380 Hz and 0.15 s.
        let k = AlongCoef::new(690.0, own_loss, DT, 20_000.0);
        let mut s = AlongState::default();
        s.step(&k, 0.0, 1.0);
        let mut peak = [0.0f32; 2];
        for i in 0..14_400 {
            let out = s.step(&k, 0.0, 0.0).abs();
            // The higher modes die sooner; what is left after 150 ms is the second.
            if (7200..7680).contains(&i) {
                peak[0] = peak[0].max(s.q[1].abs());
            } else if i >= 13_920 {
                peak[1] = peak[1].max(s.q[1].abs());
            }
            assert!(out.is_finite());
        }
        let decay = (6720.0 * DT) / (peak[0] as f64 / peak[1] as f64).ln();
        assert!((decay - 0.15).abs() < 0.01, "{decay} s");
    }

    #[test]
    fn modes_out_of_hearing_stay_silent() {
        let k = AlongCoef::new(9000.0, own_loss, DT, 20_000.0);
        let mut s = AlongState::default();
        for i in 0..1000 {
            s.step(&k, (i % 7) as f32, (i % 5) as f32);
        }
        assert!(s.q[..2].iter().all(|v| *v != 0.0) && s.q[2..].iter().all(|v| *v == 0.0));
        assert!(!AlongCoef::new(21_000.0, own_loss, DT, 20_000.0).any());
    }
}
