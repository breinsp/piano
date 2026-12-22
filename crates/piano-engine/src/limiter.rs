//! Keeps the output below full scale: a stage after everything else.
//!
//! A concert grand played with all its strength has peaks far over its everyday level, more than
//! digital full scale leaves room for. The limiter looks 1.5 ms ahead, turns the sound down just
//! before a peak that would clip and lets it come back slowly, so that chords stay clean.

/// The highest level let through: 0.5 dB under full scale.
pub const CEILING: f32 = 0.944;
/// How far it looks ahead, and the time constant of the way back up, s.
const AHEAD: f32 = 0.0015;
const RELEASE: f32 = 0.08;

pub struct Limiter {
    /// The sound on its way through, left and right.
    delay: [Vec<f32>; 2],
    /// The gain each sample still on its way needs, and the gains the mean is taken over.
    needed: Vec<f32>,
    held: Vec<f32>,
    at: usize,
    /// Gain with the way back up in it.
    gain: f32,
    release: f32,
    /// Samples since anything needed or had a gain below 1.
    quiet: usize,
}

impl Limiter {
    /// Allocates everything it will ever need.
    pub fn new(sample_rate: f32) -> Self {
        let n = (AHEAD * sample_rate).round() as usize;
        Limiter {
            delay: std::array::from_fn(|_| vec![0.0; n]),
            needed: vec![1.0; n],
            held: vec![1.0; n],
            at: 0,
            gain: 1.0,
            release: 1.0 - (-1.0 / (RELEASE * sample_rate)).exp(),
            quiet: n,
        }
    }

    /// Samples by which the sound comes out later.
    pub fn latency(&self) -> usize {
        self.needed.len()
    }

    /// Forget all sound.
    pub fn reset(&mut self) {
        self.delay.iter_mut().for_each(|d| d.fill(0.0));
        self.needed.fill(1.0);
        self.held.fill(1.0);
        self.gain = 1.0;
        self.quiet = self.needed.len();
    }

    /// Limit a block of sound, both sides by the same gain. Never allocates.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = self.needed.len();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let peak = l.abs().max(r.abs());
            let need = if peak > CEILING { CEILING / peak } else { 1.0 };
            let (x, y) = (self.delay[0][self.at], self.delay[1][self.at]);
            // The sample that leaves now needed this much; it is in the window like all after it.
            let leaving = self.needed[self.at];
            (self.delay[0][self.at], self.delay[1][self.at], self.needed[self.at]) = (*l, *r, need);
            self.quiet = if need < 1.0 || self.gain < 1.0 { 0 } else { self.quiet + 1 };
            let gain = if self.quiet > n {
                1.0
            } else {
                // Down at once to the lowest gain anything on its way needs, up slowly. The mean
                // over the time ahead makes the way down a ramp that ends when the peak leaves.
                let lowest = self.needed.iter().fold(leaving, |m, v| m.min(*v));
                self.gain = if lowest < self.gain { lowest } else { self.gain + self.release * (lowest - self.gain) };
                if self.gain > 0.9999 {
                    self.gain = 1.0;
                }
                self.held[self.at] = self.gain;
                self.held.iter().sum::<f32>() / n as f32
            };
            (*l, *r) = (x * gain, y * gain);
            self.at = if self.at + 1 == n { 0 } else { self.at + 1 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(l: &mut Limiter, x: &[f32], y: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (mut a, mut b) = (x.to_vec(), y.to_vec());
        for (p, q) in a.chunks_mut(100).zip(b.chunks_mut(100)) {
            l.process(p, q);
        }
        (a, b)
    }

    fn tone(n: usize, amp: f32) -> Vec<f32> {
        (0..n).map(|i| amp * (i as f32 * 0.06).sin()).collect()
    }

    #[test]
    fn what_stays_below_full_scale_passes_unchanged_but_for_the_delay() {
        let mut l = Limiter::new(48_000.0);
        let d = l.latency();
        assert_eq!(d, 72);
        let (x, y) = (tone(5000, 0.9), tone(5000, -0.4));
        let (a, b) = run(&mut l, &x, &y);
        assert_eq!(a[d..], x[..5000 - d]);
        assert_eq!(b[d..], y[..5000 - d]);
        assert!(a[..d].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn nothing_comes_out_above_the_ceiling_and_both_sides_go_down_together() {
        let mut l = Limiter::new(48_000.0);
        let mut x = tone(48_000, 0.3);
        for i in 10_000..12_000 {
            x[i] *= 8.0;
        }
        x[20_000] = -5.0;
        let y: Vec<f32> = x.iter().map(|v| 0.5 * v).collect();
        let (a, b) = run(&mut l, &x, &y);
        let peak = a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak <= CEILING * 1.0001 && peak > 0.9 * CEILING, "{peak}");
        assert!(a.iter().zip(&b).all(|(p, q)| (0.5 * p - q).abs() < 1.0e-6), "the sides keep their balance");
        // Half a second after the last peak the sound is back at its own level.
        let d = l.latency();
        let late = 47_000;
        assert!((a[late + d] - x[late]).abs() < 0.01 * 0.3);
    }

    #[test]
    fn it_turns_down_smoothly() {
        // On a steady signal its gain is what comes out: no step larger than the way down spread
        // over the time it looks ahead.
        let mut l = Limiter::new(48_000.0);
        let mut x = vec![0.5f32; 9600];
        x[4000] = 4.0;
        let (a, _) = run(&mut l, &x, &x);
        let d = l.latency();
        let step = (d + 1..9600).filter(|i| *i != 4000 + d && *i != 4001 + d).map(|i| (a[i] - a[i - 1]).abs()).fold(0.0f32, f32::max);
        assert!(step < 1.5 * 0.5 / d as f32, "a step of {step}");
    }

    #[test]
    fn reset_forgets_everything() {
        let mut l = Limiter::new(48_000.0);
        run(&mut l, &tone(2000, 5.0), &tone(2000, 5.0));
        l.reset();
        let (a, _) = run(&mut l, &vec![0.5; 200], &vec![0.5; 200]);
        assert!(a[..72].iter().all(|v| *v == 0.0) && a[72..].iter().all(|v| *v == 0.5));
    }
}
