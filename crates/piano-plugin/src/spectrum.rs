//! The maths of the editor's spectrum: a radix-2 FFT, a windowed analyser, a logarithmic
//! frequency axis, falling traces, peak finding and note names. No GUI, all on the GUI thread.

/// The sizes the analyser offers.
pub const SIZES: [usize; 3] = [4096, 16_384, 65_536];
/// The analyser's size at start.
pub const DEFAULT_SIZE: usize = 16_384;
/// Lowest level the analyser reports, dB.
pub const FLOOR_DB: f32 = -200.0;
/// How fast the trace falls, dB per second.
pub const TRACE_FALL_DB: f32 = 30.0;
/// How fast the peak-hold trace falls, dB per second.
pub const HOLD_FALL_DB: f32 = 6.0;

/// In-place complex FFT of one power-of-two size. Tables are built once; a transform does not
/// allocate.
pub struct Fft {
    n: usize,
    /// `cos` and `-sin` of 2πk/n for k < n/2.
    cos: Vec<f32>,
    sin: Vec<f32>,
    /// Bit-reversed index of each index.
    rev: Vec<u32>,
}

impl Fft {
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 2, "FFT size {n}");
        let bits = n.trailing_zeros();
        let (cos, sin) = (0..n / 2)
            .map(|k| {
                let a = 2.0 * std::f64::consts::PI * k as f64 / n as f64;
                (a.cos() as f32, -(a.sin() as f32))
            })
            .unzip();
        let rev = (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        Fft { n, cos, sin, rev }
    }

    pub fn size(&self) -> usize {
        self.n
    }

    /// Transform `re` + i `im` in place (forward, no scaling).
    pub fn transform(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        assert!(re.len() == n && im.len() == n);
        for i in 0..n {
            let j = self.rev[i] as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut half = 1;
        while half < n {
            let step = n / (2 * half);
            for start in (0..n).step_by(2 * half) {
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * c - im[b] * s;
                    let ti = re[b] * s + im[b] * c;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            half *= 2;
        }
    }
}

/// Keeps the newest samples (as many as the largest size) and gives the spectrum of the newest
/// `size()` of them: Hann window, magnitude in dB, a full-scale sine reads 0 dB.
pub struct Analyser {
    ffts: Vec<Fft>,
    /// Index into `ffts` of the size in use.
    which: usize,
    /// The newest samples, a ring of the largest size.
    history: Vec<f32>,
    write: usize,
    windows: Vec<Vec<f32>>,
    re: Vec<f32>,
    im: Vec<f32>,
    db: Vec<f32>,
}

impl Analyser {
    pub fn new() -> Self {
        let largest = SIZES[SIZES.len() - 1];
        let windows = SIZES
            .iter()
            .map(|&n| (0..n).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32).collect())
            .collect();
        Analyser {
            ffts: SIZES.iter().map(|&n| Fft::new(n)).collect(),
            which: SIZES.iter().position(|&n| n == DEFAULT_SIZE).unwrap_or(0),
            history: vec![0.0; largest],
            write: 0,
            windows,
            re: vec![0.0; largest],
            im: vec![0.0; largest],
            db: Vec::with_capacity(largest / 2 + 1),
        }
    }

    pub fn size(&self) -> usize {
        SIZES[self.which]
    }

    /// Use `n` samples, one of `SIZES`; other values are ignored. The history is kept.
    pub fn set_size(&mut self, n: usize) {
        if let Some(i) = SIZES.iter().position(|&s| s == n) {
            self.which = i;
        }
    }

    /// Append samples, oldest first.
    pub fn push(&mut self, samples: &[f32]) {
        let len = self.history.len();
        for &x in samples.iter().skip(samples.len().saturating_sub(len)) {
            self.history[self.write] = x;
            self.write = (self.write + 1) % len;
        }
    }

    /// The spectrum of the newest `size()` samples: `size() / 2 + 1` levels in dB, from 0 Hz to
    /// half the sample rate.
    pub fn spectrum(&mut self) -> &[f32] {
        let n = self.size();
        let len = self.history.len();
        let window = &self.windows[self.which];
        let start = (self.write + len - n) % len;
        for i in 0..n {
            self.re[i] = self.history[(start + i) % len] * window[i];
            self.im[i] = 0.0;
        }
        self.ffts[self.which].transform(&mut self.re[..n], &mut self.im[..n]);
        // A sine of amplitude A on a bin gives A·n/4 there (the window's mean is one half).
        let scale = 4.0 / n as f32;
        self.db.clear();
        for k in 0..=n / 2 {
            let mag = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() * scale;
            self.db.push((20.0 * mag.max(1.0e-12).log10()).max(FLOOR_DB));
        }
        &self.db
    }
}

impl Default for Analyser {
    fn default() -> Self {
        Self::new()
    }
}

/// Bin of `spectrum` (as from [`Analyser::spectrum`]) at frequency `hz`, fractional.
fn bin_of(hz: f32, spectrum_len: usize, sample_rate: f32) -> f32 {
    hz * (2 * (spectrum_len - 1)) as f32 / sample_rate
}

/// The level at fractional bin `x`: the parabola through the nearest bin and its neighbours.
fn level_at(spectrum: &[f32], x: f32) -> f32 {
    let last = spectrum.len() - 1;
    let k = (x.round() as usize).clamp(1, last.saturating_sub(1).max(1));
    if last < 2 {
        return spectrum[k.min(last)];
    }
    let (a, b, c) = (spectrum[k - 1], spectrum[k], spectrum[k + 1]);
    let d = x - k as f32;
    let v = b + 0.5 * d * (c - a) + 0.5 * d * d * (a - 2.0 * b + c);
    // Never above the larger neighbour: no overshoot between bins.
    v.min(a.max(b).max(c))
}

/// Levels for `n_columns` columns of a logarithmic frequency axis from `f_low` to `f_high`:
/// per column the largest bin whose centre lies inside the column's span; where a column holds
/// no bin centre (it is narrower than a bin), the spectrum interpolated at the column's centre.
pub fn columns(spectrum: &[f32], sample_rate: f32, n_columns: usize, f_low: f32, f_high: f32) -> Vec<f32> {
    let mut out = vec![FLOOR_DB; n_columns];
    columns_into(spectrum, sample_rate, f_low, f_high, &mut out);
    out
}

/// As [`columns`], into `out`, one value per column.
pub fn columns_into(spectrum: &[f32], sample_rate: f32, f_low: f32, f_high: f32, out: &mut [f32]) {
    let n_columns = out.len();
    let len = spectrum.len();
    let ratio = (f_high / f_low).ln();
    let edge = |i: usize| bin_of(f_low * (ratio * i as f32 / n_columns as f32).exp(), len, sample_rate);
    for (i, o) in out.iter_mut().enumerate() {
        let (a, b) = (edge(i), edge(i + 1));
        let first = a.ceil().max(0.0) as usize;
        let last = (b.ceil() as usize).min(len);
        *o = if first < last {
            spectrum[first..last].iter().copied().fold(FLOOR_DB, f32::max)
        } else {
            let centre = (a * b).max(0.0).sqrt();
            if centre <= len as f32 - 1.0 {
                level_at(spectrum, centre)
            } else {
                FLOOR_DB
            }
        };
    }
}

/// A level per column that rises at once and falls by [`TRACE_FALL_DB`] per second, so that a
/// short event stays visible, and a peak-hold level that falls by [`HOLD_FALL_DB`] per second.
pub struct Trace {
    pub level: Vec<f32>,
    pub hold: Vec<f32>,
}

impl Trace {
    pub fn new(n: usize) -> Self {
        Trace { level: vec![FLOOR_DB; n], hold: vec![FLOOR_DB; n] }
    }

    /// Take a new set of levels, `dt` seconds after the last.
    pub fn update(&mut self, input: &[f32], dt: f32) {
        for ((l, h), x) in self.level.iter_mut().zip(self.hold.iter_mut()).zip(input) {
            *l = x.max(*l - TRACE_FALL_DB * dt).max(FLOOR_DB);
            *h = x.max(*h - HOLD_FALL_DB * dt).max(FLOOR_DB);
        }
    }

    pub fn clear_hold(&mut self) {
        self.hold.fill(FLOOR_DB);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub hz: f32,
    pub db: f32,
}

/// The strongest peaks of `spectrum`, at most `max_count`, strongest first: local maxima above
/// `floor_db` that are the largest within 3 % of their frequency, each refined by a parabola
/// through the three bins around it.
pub fn peaks(spectrum: &[f32], sample_rate: f32, floor_db: f32, max_count: usize) -> Vec<Peak> {
    peaks_between(spectrum, sample_rate, floor_db, max_count, 0.0, f32::INFINITY)
}

/// As `peaks`, but searching only the bins from `f_low` to `f_high`, so that strong peaks outside
/// cannot crowd out the ones inside.
pub fn peaks_between(spectrum: &[f32], sample_rate: f32, floor_db: f32, max_count: usize, f_low: f32, f_high: f32) -> Vec<Peak> {
    let len = spectrum.len();
    if len < 3 {
        return Vec::new();
    }
    let hz_per_bin = sample_rate / (2 * (len - 1)) as f32;
    let first = ((f_low / hz_per_bin).ceil() as usize).max(1);
    let last = if f_high.is_finite() { ((f_high / hz_per_bin).floor() as usize).min(len - 2) } else { len - 2 };
    let mut candidates: Vec<usize> = (first..=last).filter(|&k| spectrum[k] > floor_db && spectrum[k] > spectrum[k - 1] && spectrum[k] >= spectrum[k + 1]).collect();
    candidates.sort_by(|a, b| spectrum[*b].total_cmp(&spectrum[*a]));
    let mut found: Vec<(usize, Peak)> = Vec::new();
    for k in candidates {
        if found.len() == max_count {
            break;
        }
        // Largest within 3 %: no stronger peak already taken that close, and no bin within
        // 3 % (at least the next bin) is higher.
        let reach = ((0.03 * k as f32).round() as usize).max(1);
        let near = |j: usize| (j as f32 - k as f32).abs() <= (0.03 * k as f32).max(1.0);
        if found.iter().any(|(j, _)| near(*j)) {
            continue;
        }
        let (lo, hi) = (k.saturating_sub(reach), (k + reach).min(len - 1));
        if spectrum[lo..=hi].iter().any(|v| *v > spectrum[k]) {
            continue;
        }
        let (a, b, c) = (spectrum[k - 1], spectrum[k], spectrum[k + 1]);
        let denom = a - 2.0 * b + c;
        let d = if denom.abs() > 1.0e-12 { (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { 0.0 };
        found.push((k, Peak { hz: (k as f32 + d) * hz_per_bin, db: b - 0.25 * (a - c) * d }));
    }
    found.into_iter().map(|(_, p)| p).collect()
}

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// The nearest equal-tempered note at A4 = 440 Hz, as "A4", and the deviation in cents.
pub fn note_name(hz: f32) -> (String, i32) {
    let midi = 69.0 + 12.0 * (hz as f64 / 440.0).log2();
    let n = midi.round();
    let cents = ((midi - n) * 100.0).round() as i32;
    let n = n as i64;
    (format!("{}{}", NAMES[n.rem_euclid(12) as usize], n.div_euclid(12) - 1), cents)
}

/// Frequencies of partials 1 to `count` of a stiff string: `n * f0 * sqrt(1 + b * n * n)`.
pub fn partials(f0: f32, b: f32, count: usize) -> Vec<f32> {
    (1..=count).map(|n| {
        let n = n as f32;
        n * f0 * (1.0 + b * n * n).sqrt()
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn sine(freq: f64, rate: f64, n: usize, amp: f64) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * PI * freq * i as f64 / rate).sin()) as f32).collect()
    }

    #[test]
    fn the_fft_matches_a_direct_dft() {
        let n = 64;
        let x: Vec<(f64, f64)> = (0..n).map(|i| (((i * 7 + 3) % 11) as f64 - 5.0, ((i * 5) % 13) as f64 * 0.1)).collect();
        let (mut re, mut im): (Vec<f32>, Vec<f32>) = x.iter().map(|(a, b)| (*a as f32, *b as f32)).unzip();
        Fft::new(n).transform(&mut re, &mut im);
        for k in 0..n {
            let (mut sr, mut si) = (0.0, 0.0);
            for (t, (a, b)) in x.iter().enumerate() {
                let ph = -2.0 * PI * (k * t) as f64 / n as f64;
                sr += a * ph.cos() - b * ph.sin();
                si += a * ph.sin() + b * ph.cos();
            }
            assert!((re[k] as f64 - sr).abs() < 1.0e-3 && (im[k] as f64 - si).abs() < 1.0e-3, "bin {k}: {} {} against {sr} {si}", re[k], im[k]);
        }
    }

    #[test]
    fn a_full_scale_sine_on_a_bin_reads_0_db_and_nothing_far_from_it() {
        let rate = 48_000.0;
        let n = DEFAULT_SIZE;
        let bin = 300;
        let freq = bin as f64 * rate / n as f64;
        let mut a = Analyser::new();
        a.push(&sine(freq, rate, n, 1.0));
        let s = a.spectrum();
        assert_eq!(s.len(), n / 2 + 1);
        assert!(s[bin].abs() < 0.1, "{} dB at the bin", s[bin]);
        for (k, v) in s.iter().enumerate() {
            if (k as i64 - bin as i64).abs() > 3 {
                assert!(*v < -90.0, "bin {k} at {v} dB");
            }
        }
    }

    #[test]
    fn a_sine_between_two_bins_is_found_by_the_peak_finder() {
        let rate = 48_000.0f32;
        let n = DEFAULT_SIZE;
        let bin = 1234.37f64;
        let freq = bin * rate as f64 / n as f64;
        let mut a = Analyser::new();
        a.push(&sine(freq, rate as f64, n, 0.25));
        let p = peaks(a.spectrum(), rate, -100.0, 4);
        assert_eq!(p.len(), 1, "{p:?}");
        let found_bin = p[0].hz as f64 * n as f64 / rate as f64;
        assert!((found_bin - bin).abs() < 0.2, "bin {found_bin} for {bin}");
        let want = 20.0 * 0.25f32.log10();
        assert!((p[0].db - want).abs() < 1.5, "{} dB for {want}", p[0].db);
    }

    #[test]
    fn columns_put_1_khz_in_the_column_that_holds_it() {
        let rate = 48_000.0f32;
        let mut a = Analyser::new();
        a.push(&sine(1000.0, rate as f64, DEFAULT_SIZE, 0.5));
        let s = a.spectrum().to_vec();
        for (lo, hi) in [(20.0f32, 20_000.0f32), (200.0, 5000.0), (900.0, 1100.0)] {
            for n_columns in [300usize, 600, 1200] {
                let c = columns(&s, rate, n_columns, lo, hi);
                assert_eq!(c.len(), n_columns);
                let best = c.iter().enumerate().fold((0, f32::MIN), |b, (i, v)| if *v > b.1 { (i, *v) } else { b }).0;
                // The column's span, widened by half a bin: 1 kHz can fall on an edge between two
                // columns (it does for 200 Hz to 5 kHz in 300), and the analyser cannot place a
                // tone more finely than the bin it lands in.
                let edge = |i: usize| lo * ((hi / lo).ln() * i as f32 / n_columns as f32).exp();
                let half_bin = 0.5 * rate / DEFAULT_SIZE as f32;
                assert!(edge(best) - half_bin <= 1000.0 && 1000.0 < edge(best + 1) + half_bin, "{lo}..{hi} Hz in {n_columns} columns: column {best} spans {} to {} Hz", edge(best), edge(best + 1));
                assert!(c[best] > -7.0 && c[best] < -5.0, "level {} for a sine at -6 dB", c[best]);
            }
        }
    }

    #[test]
    fn the_trace_falls_30_db_a_second_and_holds_6() {
        let mut t = Trace::new(3);
        t.update(&[-10.0, -20.0, -200.0], 0.01);
        assert_eq!(t.level, vec![-10.0, -20.0, -200.0], "rises at once");
        for _ in 0..100 {
            t.update(&[-200.0, -35.0, -200.0], 0.01);
            assert!(t.level[1] >= -35.0, "never under the input");
            assert!(t.level[0] <= -10.0 && t.level[1] <= -20.0, "never above what came in");
        }
        assert!((t.level[0] - -40.0).abs() < 0.01, "30 dB down after a second: {}", t.level[0]);
        assert_eq!(t.level[1], -35.0, "stops at the input");
        assert!((t.hold[0] - -16.0).abs() < 0.01, "the hold falls 6 dB a second: {}", t.hold[0]);
        t.clear_hold();
        assert!(t.hold.iter().all(|v| *v == FLOOR_DB));
    }

    #[test]
    fn notes_are_named_with_their_cents() {
        assert_eq!(note_name(27.5), ("A0".to_string(), 0));
        assert_eq!(note_name(261.63), ("C4".to_string(), 0));
        assert_eq!(note_name(440.0), ("A4".to_string(), 0));
        let (name, cents) = note_name(446.0);
        assert_eq!(name, "A4");
        assert!(cents > 20 && cents < 26, "{cents}");
        let (name, cents) = note_name(434.0);
        assert_eq!(name, "A4");
        assert!(cents < -20 && cents > -26, "{cents}");
        assert_eq!(note_name(4186.0).0, "C8");
    }

    #[test]
    fn three_tones_are_found_in_order_of_level_and_silence_gives_none() {
        let rate = 48_000.0f32;
        let n = DEFAULT_SIZE;
        let mut x = sine(220.0, rate as f64, n, 0.1);
        for (f, a) in [(440.0, 0.4), (1320.0, 0.02)] {
            for (v, s) in x.iter_mut().zip(sine(f, rate as f64, n, a)) {
                *v += s;
            }
        }
        let mut a = Analyser::new();
        a.push(&x);
        let p = peaks(a.spectrum(), rate, -80.0, 8);
        let hz: Vec<f32> = p.iter().map(|p| p.hz).collect();
        assert_eq!(p.len(), 3, "{p:?}");
        for (got, want) in hz.iter().zip([440.0, 220.0, 1320.0]) {
            assert!((got - want).abs() < 1.0, "{hz:?}");
        }
        let mut quiet = Analyser::new();
        quiet.push(&vec![0.0; n]);
        assert!(peaks(quiet.spectrum(), rate, -80.0, 8).is_empty());
    }

    #[test]
    fn partials_stretch_with_inharmonicity() {
        let p = partials(100.0, 0.0, 4);
        assert_eq!(p, vec![100.0, 200.0, 300.0, 400.0]);
        let q = partials(100.0, 1.0e-3, 16);
        assert_eq!(q.len(), 16);
        assert!((q[0] - 100.0 * (1.001f32).sqrt()).abs() < 1.0e-3);
        assert!((q[15] - 1600.0 * (1.0 + 1.0e-3 * 256.0f32).sqrt()).abs() < 1.0e-2);
    }

    #[test]
    fn changing_the_size_keeps_the_analyser_consistent() {
        let rate = 48_000.0;
        let mut a = Analyser::new();
        // A sine on a bin of every size: 375 Hz is bin 32, 128 and 512 at 48 kHz.
        a.push(&sine(375.0, rate, 65_536, 1.0));
        for n in [4096, 65_536, 16_384, 4096] {
            a.set_size(n);
            assert_eq!(a.size(), n);
            let s = a.spectrum();
            assert_eq!(s.len(), n / 2 + 1);
            let bin = 375 * n / 48_000;
            assert!(s[bin].abs() < 0.1, "size {n}: {} dB", s[bin]);
        }
    }
}
