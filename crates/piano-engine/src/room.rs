//! The room the piano stands in: a stage after the engine, whose own sound stays dry.
//!
//! Sixteen delay lines feed each other through a Hadamard matrix (Jot's feedback delay network),
//! each losing as much per round trip as the decay time asks for, more at high frequencies. What
//! comes in is spread over the lines after 10 to 30 ms, and some of it is heard directly as the
//! first reflections.

use crate::engine::DenormalGuard;

const LINES: usize = 16;
/// Lengths of the delay lines, ms; each is rounded to a prime number of samples, so that no two
/// share an echo.
const LINE_MS: [f64; LINES] = [19.1, 20.9, 22.7, 24.6, 26.9, 29.0, 31.3, 33.8, 36.4, 39.1, 42.0, 45.1, 48.3, 51.9, 55.8, 60.0];
/// When the sound reaches each line, ms: the left channel feeds the even lines, the right the odd.
const FEED_MS: [f64; LINES] = [10.0, 11.3, 12.1, 13.6, 14.2, 15.9, 17.0, 16.6, 19.4, 18.3, 21.5, 22.7, 25.1, 24.2, 28.8, 27.4];
/// First reflections of each ear: ms, strength, and whether it comes from the other channel.
const EARLY: [[(f64, f32, bool); 6]; 2] = [
    [(10.3, 0.60, false), (13.9, -0.48, true), (17.7, 0.40, false), (22.9, 0.33, true), (29.3, -0.28, false), (36.1, 0.22, true)],
    [(11.1, 0.60, false), (12.7, 0.48, true), (19.1, -0.40, false), (24.7, 0.33, true), (27.1, 0.28, false), (38.3, -0.22, true)],
];
/// Decay times for 60 dB at low frequencies and at 8 kHz, s.
const DECAY: f64 = 0.9;
const DECAY_8K: f64 = 0.55;
/// Energy of the room's sound against the direct sound at level 1, dB.
const LEVEL_DB: f64 = -10.0;
/// Time constant of a change of level, s, and the level taken for silence.
const LEVEL_TIME: f64 = 0.01;
const LEVEL_OFF: f32 = 1.0e-4;

fn next_prime(mut n: usize) -> usize {
    while n < 2 || (2..).take_while(|d| d * d <= n).any(|d| n % d == 0) {
        n += 1;
    }
    n
}

/// Every output of an orthogonal 16 × 16 matrix of ±1/4 for `x`.
#[inline(always)]
fn hadamard(x: &mut [f32; LINES]) {
    let mut half = LINES / 2;
    while half > 0 {
        let mut y = [0.0f32; LINES];
        for i in 0..LINES / 2 {
            (y[2 * i], y[2 * i + 1]) = (x[i] + x[i + LINES / 2], x[i] - x[i + LINES / 2]);
        }
        *x = y;
        half /= 2;
    }
    for v in x.iter_mut() {
        *v *= 0.25;
    }
}

pub struct Room {
    /// The last samples of the input, left and right, and where the next one goes.
    past: [Vec<f32>; 2],
    at: usize,
    feed: [usize; LINES],
    early: [[(usize, f32, usize); 6]; 2],
    /// The delay lines, one after the other: where each starts, how long it is, where it stands.
    lines: Vec<f32>,
    start: [usize; LINES],
    len: [usize; LINES],
    pos: [usize; LINES],
    /// Loss per round trip: y = b·x + a·y, and the filters' state.
    a: [f32; LINES],
    b: [f32; LINES],
    y: [f32; LINES],
    scale: f32,
    /// The level now; none before the first block after a reset, which starts at its own.
    level: Option<f32>,
    step: f32,
}

impl Room {
    /// Allocates everything it will ever need.
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate as f64;
        let samples = |ms: f64| (ms * 1.0e-3 * sr).round() as usize;
        let len = LINE_MS.map(|ms| next_prime(samples(ms)));
        let start = std::array::from_fn(|i| len[..i].iter().sum());
        let (mut a, mut b) = ([0.0f32; LINES], [0.0f32; LINES]);
        let cos = (2.0 * std::f64::consts::PI * 8000.0 / sr).cos();
        for i in 0..LINES {
            let gain = |decay: f64| 10f64.powf(-3.0 * len[i] as f64 / (decay * sr));
            // A one-pole low-pass that lets (gain at 8 kHz)/(gain at low frequencies) through there.
            let through = (gain(DECAY_8K) / gain(DECAY)).powi(2);
            let (p, q) = (1.0 - through, 1.0 - through * cos);
            let pole = (q - (q * q - p * p).sqrt()) / p;
            (a[i], b[i]) = (pole as f32, (gain(DECAY) * (1.0 - pole)) as f32);
        }
        let mut room = Room {
            past: std::array::from_fn(|_| vec![0.0; samples(40.0).next_power_of_two()]),
            at: 0,
            feed: FEED_MS.map(samples),
            early: std::array::from_fn(|ear| EARLY[ear].map(|(ms, gain, other)| (samples(ms), gain, if other { 1 - ear } else { ear }))),
            lines: vec![0.0; len.iter().sum()],
            start,
            len,
            pos: [0; LINES],
            a,
            b,
            y: [0.0; LINES],
            scale: 1.0,
            level: None,
            step: (1.0 - (-1.0 / (LEVEL_TIME * sr)).exp()) as f32,
        };
        // Its own response to a click in both channels sets its strength.
        let mut energy = 0.0f64;
        for i in 0..(1.5 * sr) as usize {
            let click = if i == 0 { 1.0 } else { 0.0 };
            energy += room.tick([click; 2]).iter().map(|v| 0.5 * (*v as f64).powi(2)).sum::<f64>();
        }
        room.scale = (10f64.powf(LEVEL_DB / 10.0) / energy).sqrt() as f32;
        room.reset();
        room
    }

    /// Forget all sound.
    pub fn reset(&mut self) {
        self.past.iter_mut().for_each(|p| p.fill(0.0));
        self.lines.fill(0.0);
        self.y = [0.0; LINES];
        self.level = None;
    }

    /// One sample of input, one of the room's sound.
    #[inline(always)]
    fn tick(&mut self, x: [f32; 2]) -> [f32; 2] {
        let mask = self.past[0].len() - 1;
        self.past[0][self.at] = x[0];
        self.past[1][self.at] = x[1];
        let ago = |past: &[Vec<f32>; 2], side: usize, n: usize| past[side][self.at.wrapping_sub(n) & mask];
        // What comes out of each line, with the loss of its round trip.
        let mut out = [0.0f32; LINES];
        for i in 0..LINES {
            self.y[i] = self.b[i] * self.lines[self.start[i] + self.pos[i]] + self.a[i] * self.y[i];
            out[i] = self.y[i];
        }
        let mut ears = [0.0f32; 2];
        for i in 0..LINES {
            // Signs that agree on half of the even lines and half of the odd ones, so the ears hear
            // different echoes of either channel.
            ears[0] += if i & 2 == 0 { out[i] } else { -out[i] };
            ears[1] += if i & 4 == 0 { out[i] } else { -out[i] };
        }
        for (ear, reflections) in ears.iter_mut().zip(&self.early) {
            for (n, gain, side) in reflections {
                *ear += gain * ago(&self.past, *side, *n);
            }
        }
        hadamard(&mut out);
        for i in 0..LINES {
            self.lines[self.start[i] + self.pos[i]] = out[i] + 0.5 * ago(&self.past, i & 1, self.feed[i]);
            self.pos[i] = if self.pos[i] + 1 == self.len[i] { 0 } else { self.pos[i] + 1 };
        }
        self.at = (self.at + 1) & mask;
        ears.map(|v| v * self.scale)
    }

    /// Add the room to a block of sound. `level` 1 is a small hall, 0 leaves the sound as it is.
    /// Never allocates.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], level: f32) {
        let mut now = self.level.unwrap_or(level);
        if now == 0.0 && level == 0.0 {
            return;
        }
        let _guard = DenormalGuard::new();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            now += self.step * (level - now);
            let wet = self.tick([*l, *r]);
            *l += now * wet[0];
            *r += now * wet[1];
        }
        if level == 0.0 && now < LEVEL_OFF {
            self.reset();
            now = 0.0;
        }
        self.level = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the room adds to a click in both channels, or in one.
    fn response(sr: f32, click: [f32; 2], seconds: f32) -> [Vec<f32>; 2] {
        let n = (sr * seconds) as usize;
        let mut room = Room::new(sr);
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        (l[0], r[0]) = (click[0], click[1]);
        for (a, b) in l.chunks_mut(300).zip(r.chunks_mut(300)) {
            room.process(a, b, 1.0);
        }
        l[0] -= click[0];
        r[0] -= click[1];
        [l, r]
    }

    fn energy(x: &[f32]) -> f64 {
        x.iter().map(|v| (*v as f64).powi(2)).sum()
    }

    /// Time for 60 dB in the octave around `f`, s, from the energy still to come between 5 and
    /// 25 dB down.
    fn decay_time(x: &[f32], sr: f32, f: f64) -> f64 {
        // Two band-passes of quality 1.4 in a row.
        let w = 2.0 * std::f64::consts::PI * f / sr as f64;
        let (alpha, cos) = (w.sin() / 2.8, w.cos());
        let mut y: Vec<f64> = x.iter().map(|v| *v as f64).collect();
        for _ in 0..2 {
            let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
            for v in y.iter_mut() {
                let out = (alpha * (*v - x2) + 2.0 * cos * y1 - (1.0 - alpha) * y2) / (1.0 + alpha);
                (x2, x1, y2, y1) = (x1, *v, y1, out);
                *v = out;
            }
        }
        let mut left: Vec<f64> = y.iter().map(|v| v * v).collect();
        for i in (0..left.len() - 1).rev() {
            left[i] += left[i + 1];
        }
        let at = |db: f64| left.iter().position(|e| *e < left[0] * 10f64.powf(-db / 10.0)).unwrap() as f64;
        3.0 * (at(25.0) - at(5.0)) / sr as f64
    }

    #[test]
    fn it_is_as_strong_and_as_long_as_a_small_hall() {
        // The room the piano is heard in by default, a choice of sound and not a measured hall:
        // 10 dB under the direct sound, 0.8 to 0.9 s in every band from 60 Hz to 4 kHz, nothing
        // before 10 ms.
        for sr in [44_100.0f32, 48_000.0] {
            let out = response(sr, [1.0, 1.0], 2.0);
            assert!(out.iter().all(|x| x[..(0.0095 * sr) as usize].iter().all(|v| *v == 0.0)), "sound before 10 ms");
            for x in &out {
                let level = 10.0 * energy(x).log10();
                assert!((level + 10.0).abs() < 1.0, "{sr} Hz: {level:.1} dB");
                for f in [125.0, 500.0, 1000.0, 2000.0] {
                    let t = decay_time(x, sr, f);
                    // Few modes lie in the lowest octave, so one estimate there scatters by a tenth.
                    assert!((0.75..1.1).contains(&t), "{sr} Hz: {t:.2} s at {f} Hz");
                }
                let high = decay_time(x, sr, 8000.0);
                assert!((0.35..0.8).contains(&high), "{sr} Hz: {high:.2} s at 8 kHz");
            }
        }
    }

    #[test]
    fn it_does_not_ring_at_single_pitches() {
        // The response of a room at one frequency scatters like a random sum: over a few thousand
        // frequencies its power peaks 9 to 10 dB over the mean. A tone of the network's own would
        // stand out further.
        let sr = 48_000.0f32;
        let x = &response(sr, [1.0, 1.0], 1.5)[0];
        let power = |f: f64| {
            let w = 2.0 * std::f64::consts::PI * f / sr as f64;
            let (mut s1, mut s2) = (0.0f64, 0.0f64);
            for v in x {
                let s = *v as f64 + 2.0 * w.cos() * s1 - s2;
                (s2, s1) = (s1, s);
            }
            s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2
        };
        let p: Vec<f64> = (0..1500).map(|i| power(200.0 + 1.3 * i as f64)).collect();
        let mean = p.iter().sum::<f64>() / p.len() as f64;
        let peak = 10.0 * (p.iter().fold(0.0f64, |a, b| a.max(*b)) / mean).log10();
        assert!(peak < 11.5, "a peak {peak:.1} dB over the mean");
    }

    #[test]
    fn the_two_ears_hear_different_echoes_of_either_side() {
        for click in [[1.0, 1.0], [1.0, 0.0]] {
            let [l, r] = response(48_000.0, click, 1.5);
            let both: f64 = l.iter().zip(&r).map(|(a, b)| *a as f64 * *b as f64).sum();
            let same = both / (energy(&l) * energy(&r)).sqrt();
            assert!(same.abs() < 0.25, "correlation {same:.2}");
            let lean = 10.0 * (energy(&l) / energy(&r)).log10();
            assert!(lean.abs() < 1.5, "left {lean:.1} dB over right");
        }
    }

    #[test]
    fn at_level_zero_the_sound_passes_untouched_and_the_room_empties() {
        let mut room = Room::new(48_000.0);
        let (mut l, mut r) = (vec![0.5f32; 4800], vec![-0.25f32; 4800]);
        room.process(&mut l, &mut r, 1.0);
        for _ in 0..2 {
            (l, r) = (vec![0.0; 4800], vec![0.0; 4800]);
            room.process(&mut l, &mut r, 0.0);
        }
        assert!(l.iter().chain(&r).all(|v| *v == 0.0));
        // Turned up again it starts from silence.
        room.process(&mut l, &mut r, 1.0);
        assert!(l.iter().chain(&r).all(|v| *v == 0.0));
    }

    #[test]
    fn a_change_of_level_does_not_click() {
        let mut room = Room::new(48_000.0);
        let tone = |from: usize| -> Vec<f32> { (from..from + 480).map(|i| (i as f32 * 0.02).sin()).collect() };
        let mut out = vec![];
        for b in 0..60 {
            let (mut l, mut r) = (tone(480 * b), tone(480 * b));
            room.process(&mut l, &mut r, if b < 40 { 1.0 } else { 0.0 });
            out.extend(l);
        }
        // The steepest step of the tone itself is 0.02; the room adds a third of it at most.
        let step = out[4800..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(step < 0.03, "a step of {step}");
    }
}
