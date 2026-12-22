//! Raising the engine's output to the host rate: one or two times-two interpolators, each a
//! linear-phase half-band FIR filter designed here (windowed sinc, Kaiser window).
//!
//! A half-band filter has every second tap zero apart from the centre, which is one half. As an
//! interpolator by two that splits into two phases: every second output sample is an input
//! sample, delayed, and the others come from the non-zero side taps. So a filter of `4P - 1`
//! taps costs `P` multiply-adds per output pair, and its delay is `2P - 1` output samples.

use std::f64::consts::PI;

/// Highest frequency the interpolators pass flat.
pub const PASS_HZ: f64 = 20_000.0;
/// Images are designed to lie this far down; the tests ask for 80 dB and measure about 89 dB at
/// the 20 kHz band edge.
const ATTENUATION_DB: f64 = 90.0;
/// The pass edge never comes closer to the input's Nyquist frequency than this share of it, so
/// that a filter exists for any input rate. At 44.1 kHz this still leaves the edge at 20 kHz.
const MAX_PASS_SHARE: f64 = 0.95;

/// Modified Bessel function of the first kind, order zero (for the Kaiser window).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    loop {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        if term < sum * 1.0e-17 {
            return sum;
        }
        k += 1.0;
    }
}

/// One times-two interpolator for one channel.
pub struct HalfBand {
    /// Side taps, doubled for the gain of two that interpolation needs: `g[j - 1]` weighs the
    /// two input samples `2j - 1` output samples either side of the centre.
    g: Vec<f32>,
    /// The last `2P` input samples, stored twice so that they always lie in one slice.
    hist: Vec<f32>,
    pos: usize,
}

impl HalfBand {
    /// A filter for input at `in_rate`: flat to 20 kHz (or 90 % of the input's Nyquist frequency
    /// if that is lower), images of that band at least `ATTENUATION_DB` down. Allocates.
    pub fn new(in_rate: f32) -> Self {
        let in_rate = in_rate as f64;
        let pass = PASS_HZ.min(MAX_PASS_SHARE * in_rate / 2.0);
        // Normalised to the output rate: pass edge, and the width of the transition band
        // between it and its mirror image about a quarter of the output rate.
        let fp = pass / (2.0 * in_rate);
        let width = 0.5 - 2.0 * fp;
        let beta = 0.1102 * (ATTENUATION_DB - 8.7);
        let taps_needed = (ATTENUATION_DB - 7.95) / (2.285 * 2.0 * PI * width) + 1.0;
        let p = ((taps_needed + 1.0) / 4.0).ceil().max(1.0) as usize;
        let centre = (2 * p - 1) as f64;
        let mut g: Vec<f64> = (1..=p)
            .map(|j| {
                let n = (2 * j - 1) as f64;
                let sinc = (PI * n / 2.0).sin() / (PI * n / 2.0);
                let r = n / (centre + 1.0);
                let window = bessel_i0(beta * (1.0 - r * r).sqrt()) / bessel_i0(beta);
                // 0.5 sinc(n/2) is the half-band tap; times two for interpolation.
                sinc * window
            })
            .collect();
        // Exactly unit gain at DC: the side taps of one phase sum to one.
        let sum: f64 = 2.0 * g.iter().sum::<f64>();
        for v in g.iter_mut() {
            *v /= sum;
        }
        HalfBand { g: g.into_iter().map(|v| v as f32).collect(), hist: vec![0.0; 4 * p], pos: 0 }
    }

    /// Number of taps of the full filter, zeros included.
    pub fn taps(&self) -> usize {
        4 * self.g.len() - 1
    }

    /// Delay in output samples.
    pub fn delay(&self) -> usize {
        2 * self.g.len() - 1
    }

    /// Interpolate `input` into `out`, which takes two samples per input sample.
    pub fn process(&mut self, input: &[f32], out: &mut [f32]) {
        let p = self.g.len();
        for (x, pair) in input.iter().zip(out.chunks_exact_mut(2)) {
            self.hist[self.pos] = *x;
            self.hist[self.pos + 2 * p] = *x;
            self.pos = if self.pos + 1 == 2 * p { 0 } else { self.pos + 1 };
            // Oldest first; the newest input sample is `h[2p - 1]`.
            let h = &self.hist[self.pos..self.pos + 2 * p];
            let mut acc = 0.0f32;
            for (j, g) in self.g.iter().enumerate() {
                acc += g * (h[p + j] + h[p - 1 - j]);
            }
            pair[0] = acc;
            pair[1] = h[p];
        }
    }

    /// Forget the past input.
    pub fn reset(&mut self) {
        self.hist.fill(0.0);
        self.pos = 0;
    }
}

/// The interpolators for both channels, from the engine rate up by `factor` (1, 2 or 4).
pub struct Upsampler {
    factor: usize,
    /// Per channel: the stage next to the engine, then the second stage (factor 4 only).
    stages: Vec<[HalfBand; 2]>,
    /// The first stage's output when there is a second stage.
    mid: [Vec<f32>; 2],
}

impl Upsampler {
    /// Interpolators from `engine_rate` up by `factor`, for inputs of up to `max_block` samples.
    /// Allocates everything.
    pub fn new(engine_rate: f32, factor: usize, max_block: usize) -> Self {
        assert!(matches!(factor, 1 | 2 | 4), "factor {factor}");
        let mut stages = Vec::new();
        let mut rate = engine_rate;
        let mut f = factor;
        while f > 1 {
            stages.push([HalfBand::new(rate), HalfBand::new(rate)]);
            rate *= 2.0;
            f /= 2;
        }
        let mid_len = if factor == 4 { 2 * max_block } else { 0 };
        Upsampler { factor, stages, mid: [vec![0.0; mid_len], vec![0.0; mid_len]] }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Total delay in output (host) samples: a delay at the first stage's output rate counts
    /// twice at the host rate when a second stage follows.
    pub fn delay(&self) -> usize {
        match self.stages.as_slice() {
            [] => 0,
            [a] => a[0].delay(),
            [a, b] => 2 * a[0].delay() + b[0].delay(),
            _ => unreachable!(),
        }
    }

    /// Full lengths of the filters, the stage next to the engine first.
    pub fn stage_lengths(&self) -> Vec<usize> {
        self.stages.iter().map(|s| s[0].taps()).collect()
    }

    /// Interpolate one block. The outputs take `factor` samples per input sample; the inputs
    /// hold at most `max_block` samples. Does not allocate.
    pub fn process(&mut self, left: &[f32], right: &[f32], out_left: &mut [f32], out_right: &mut [f32]) {
        let n = left.len();
        let f = self.factor;
        let (outs, ins) = ([out_left, out_right], [left, right]);
        for (ch, (input, out)) in ins.into_iter().zip(outs).enumerate() {
            match self.stages.as_mut_slice() {
                [] => out[..n].copy_from_slice(input),
                [a] => a[ch].process(input, &mut out[..2 * n]),
                [a, b] => {
                    let mid = &mut self.mid[ch][..2 * n];
                    a[ch].process(input, mid);
                    b[ch].process(mid, &mut out[..f * n]);
                }
                _ => unreachable!(),
            }
        }
    }

    /// Forget the past input.
    pub fn reset(&mut self) {
        for s in self.stages.iter_mut().flatten() {
            s.reset();
        }
    }
}
