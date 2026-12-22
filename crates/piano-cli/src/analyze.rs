//! Measure a rendered performance note by note: partial frequencies,
//! inharmonicity, decay times, brightness and level.

use crate::render::{Event, EventKind};
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Partials looked for in each note.
const MAX_PARTIALS: usize = 20;
/// Partials this far below the strongest are ignored, dB.
const PARTIAL_FLOOR_DB: f64 = -70.0;
/// A note whose peak stays below this fraction of the file's loudest sample did not sound.
const SILENCE: f32 = 1.0e-3;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Partial {
    pub n: usize,
    pub freq: f64,
    /// Level over the first second, dB re full scale.
    pub level_db: f64,
    /// Seconds to fall 60 dB.
    pub t60: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct NoteAnalysis {
    pub midi: u8,
    /// MIDI velocity, 1–127.
    pub velocity: u8,
    /// Where the sound starts, seconds.
    pub onset: f64,
    /// Frequency of the first partial, Hz.
    pub f1: Option<f64>,
    /// Inharmonicity coefficient B fitted to the partials.
    pub inharmonicity: Option<f64>,
    pub partials: Vec<Partial>,
    /// Spectral centroid of successive half seconds, Hz.
    pub centroid: Vec<f64>,
    pub peak_db: f64,
    /// Level of the first second, dB re full scale.
    pub rms_db: f64,
    /// Decay of the overall level between 1 and 15 dB below its maximum, dB/s.
    pub early_slope: Option<f64>,
    /// The same between 25 and 45 dB below its maximum.
    pub late_slope: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Analysis {
    pub sample_rate: u32,
    pub notes: Vec<NoteAnalysis>,
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1.0e-12).log10()
}

fn rms_db(sig: &[f32]) -> f64 {
    let mean_square = sig.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / sig.len().max(1) as f64;
    db(mean_square.sqrt())
}

/// Amplitude of the component of `sig` at `freq` (one bin of a Hann-windowed DFT).
fn tone_level(sig: &[f32], freq: f64, sr: f64) -> f64 {
    let n = sig.len() as f64;
    let (mut re, mut im, mut wsum) = (0.0f64, 0.0f64, 0.0f64);
    for (i, v) in sig.iter().enumerate() {
        let win = 0.5 - 0.5 * (2.0 * PI * (i as f64 + 0.5) / n).cos();
        let phase = 2.0 * PI * freq * i as f64 / sr;
        re += win * *v as f64 * phase.cos();
        im += win * *v as f64 * phase.sin();
        wsum += win;
    }
    2.0 * (re * re + im * im).sqrt() / wsum.max(1.0e-12)
}

/// Hann-windowed spectrum, zero-padded to at least `min_size` points. Returns the
/// magnitude of bins `0..=size/2`, scaled so a sine reads its amplitude, and the bin width in Hz.
fn spectrum(sig: &[f32], sr: f64, min_size: usize) -> (Vec<f64>, f64) {
    let size = sig.len().max(min_size).max(2).next_power_of_two();
    let mut buf = vec![Complex::new(0.0f64, 0.0); size];
    let n = sig.len() as f64;
    let mut wsum = 0.0;
    for (i, v) in sig.iter().enumerate() {
        let win = 0.5 - 0.5 * (2.0 * PI * (i as f64 + 0.5) / n).cos();
        buf[i].re = win * *v as f64;
        wsum += win;
    }
    FftPlanner::<f64>::new().plan_fft_forward(size).process(&mut buf);
    let scale = 2.0 / wsum.max(1.0e-12);
    (buf[..=size / 2].iter().map(|c| scale * c.norm()).collect(), sr / size as f64)
}

/// Least-squares line through the points: (intercept, slope).
fn line(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    if points.len() < 2 {
        return None;
    }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    if sxx <= 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    Some((my - slope * mx, slope))
}

/// The highest true peak between `lo` and `hi` Hz: (frequency, magnitude).
fn peak(mag: &[f64], bin_hz: f64, lo: f64, hi: f64) -> Option<(f64, f64)> {
    let a = ((lo / bin_hz).ceil().max(1.0)) as usize;
    let b = ((hi / bin_hz).floor() as usize).min(mag.len().saturating_sub(2));
    if a > b {
        return None;
    }
    let k = (a..=b).max_by(|x, y| mag[*x].total_cmp(&mag[*y]))?;
    // The maximum of the range may be the skirt of a peak outside it.
    if mag[k] < mag[k - 1] || mag[k] < mag[k + 1] {
        return None;
    }
    // Parabola through the logarithm of the three highest bins.
    let (l, c, r) = (mag[k - 1].max(1.0e-300).ln(), mag[k].max(1.0e-300).ln(), mag[k + 1].max(1.0e-300).ln());
    let curvature = l - 2.0 * c + r;
    let shift = if curvature < 0.0 { 0.5 * (l - r) / curvature } else { 0.0 };
    Some(((k as f64 + shift) * bin_hz, mag[k]))
}

struct Segment {
    midi: u8,
    velocity: u8,
    on: f64,
    off: f64,
}

/// A later strike ends the sounding of a note only if it comes at least this long after it
/// (a note shorter than this is not analysed anyway, and chords struck almost together should stay whole).
const MIN_NOTE: f64 = 0.25;

/// Every note-on with the time at which it stops being measured: the next note-off of the
/// same key, or the next strike of any key at least `MIN_NOTE` later, whichever comes first.
/// Strikes less than `MIN_NOTE` after the note-on are ignored: such a note would not be analysed
/// at all otherwise (a deliberate departure from ending every note at the next strike).
fn segments(events: &[Event]) -> Vec<Segment> {
    let mut order: Vec<&Event> = events.iter().collect();
    order.sort_by(|a, b| a.time.total_cmp(&b.time));
    let mut out = Vec::new();
    for (i, ev) in order.iter().enumerate() {
        if let EventKind::NoteOn { note, velocity } = ev.kind {
            let release = order[i + 1..].iter().find(|e| matches!(e.kind, EventKind::NoteOff { note: n, .. } if n == note)).map_or(f64::MAX, |e| e.time);
            let restrike = order[i + 1..].iter().find(|e| matches!(e.kind, EventKind::NoteOn { .. }) && e.time >= ev.time + MIN_NOTE).map_or(f64::MAX, |e| e.time);
            let off = release.min(restrike);
            out.push(Segment { midi: note, velocity: (velocity * 127.0).round() as u8, on: ev.time, off });
        }
    }
    out
}

/// The first moment near `expected` at which the signal reaches a tenth of the note's peak.
fn find_onset(sig: &[f32], sr: f64, expected: f64, off: f64) -> f64 {
    let a = (((expected - 0.02).max(0.0) * sr) as usize).min(sig.len());
    let b = ((off * sr) as usize).min(sig.len());
    if a >= b {
        return expected;
    }
    let peak = sig[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let limit = (((expected + 0.3) * sr) as usize).min(b);
    match sig[a..limit].iter().position(|v| v.abs() >= 0.1 * peak) {
        Some(i) if peak > 0.0 => (a + i) as f64 / sr,
        _ => expected,
    }
}

/// Partial numbers and frequencies found in `window`, for a note near `guess` Hz.
fn find_partials(window: &[f32], sr: f64, guess: f64) -> Vec<(usize, f64)> {
    let (mag, bin_hz) = spectrum(window, sr, 4 * window.len());
    let top = mag.iter().cloned().fold(0.0, f64::max);
    let floor = top * 10f64.powf(PARTIAL_FLOOR_DB / 20.0);
    let mut found = Vec::new();
    let (mut last, mut spacing) = (0.0, guess);
    for n in 1..=MAX_PARTIALS {
        let predicted = last + spacing;
        if predicted > 0.45 * sr || predicted > 12_000.0 {
            break;
        }
        // The first partial is within a semitone of equal temperament; later ones are within a third of a spacing of the prediction.
        let reach = if n == 1 { 0.06 * guess } else { 0.3 * guess };
        match peak(&mag, bin_hz, predicted - reach, predicted + reach) {
            Some((freq, level)) if level > floor => {
                spacing = (freq - last).clamp(0.9 * guess, 1.4 * guess);
                found.push((n, freq));
                last = freq;
            }
            _ => last = predicted,
        }
    }
    found
}

/// Fit `f_n = n·f0·sqrt(1 + B·n²)`: a straight line through `(n², (f_n/n)²)`.
fn fit_inharmonicity(partials: &[(usize, f64)]) -> Option<f64> {
    if partials.len() < 3 {
        return None;
    }
    let points: Vec<(f64, f64)> = partials.iter().map(|(n, f)| ((n * n) as f64, (f / *n as f64).powi(2))).collect();
    let (intercept, slope) = line(&points)?;
    (intercept > 0.0).then(|| slope / intercept)
}

/// Decay time of the component at `freq`, measured from the start of `held`: the time its
/// first 25 dB of fall takes, extrapolated to 60 dB. For a slowly decaying note this is an
/// extrapolation from as little as 6 dB of fall, and `None` is returned below that. When a
/// partial's slower second stage begins less than 25 dB below its start, the figure lies
/// between the decay times of the two stages.
fn decay_time(held: &[f32], sr: f64, freq: f64) -> Option<f64> {
    const WINDOW: usize = 8192;
    const HOP: usize = 2048;
    const MIN_FRAMES: usize = 6;
    const SPAN_DB: f64 = 25.0;
    const MIN_FALL_DB: f64 = 6.0;
    let mut frames: Vec<(f64, f64)> = Vec::new();
    let mut top = f64::MIN;
    let mut pos = (0.1 * sr) as usize;
    while pos + WINDOW <= held.len() {
        let level = db(tone_level(&held[pos..pos + WINDOW], freq, sr));
        top = top.max(level);
        if level < top - 50.0 {
            break; // into the noise
        }
        frames.push(((pos + WINDOW / 2) as f64 / sr, level));
        pos += HOP;
    }
    // Start at the loudest frame, so that a partial that is still rising does not flatten the line.
    let loudest = (0..frames.len()).fold(0, |best, i| if frames[i].1 > frames[best].1 { i } else { best });
    let frames = frames.get(loudest..)?;
    let peak = frames.first()?.1;
    let within = frames.iter().take_while(|f| f.1 > peak - SPAN_DB).count();
    let points = &frames[..within.max(MIN_FRAMES).min(frames.len())];
    if points.len() < MIN_FRAMES {
        return None;
    }
    let (_, slope) = line(points)?;
    let span = points[points.len() - 1].0 - points[0].0;
    (slope < -0.5 && -slope * span >= MIN_FALL_DB).then(|| -60.0 / slope)
}

/// Power-weighted mean frequency at and above `lowest_hz`, with the power in that band.
fn centroid(sig: &[f32], sr: f64, lowest_hz: f64) -> (f64, f64) {
    let (mag, bin_hz) = spectrum(sig, sr, sig.len());
    let lowest = (lowest_hz / bin_hz).ceil() as usize;
    let (mut weighted, mut total) = (0.0, 0.0);
    for (k, m) in mag.iter().enumerate().skip(lowest) {
        weighted += k as f64 * bin_hz * m * m;
        total += m * m;
    }
    (if total > 0.0 { weighted / total } else { 0.0 }, total)
}

/// Centroids of successive half seconds, up to six, for as long as the note is still there:
/// it stops at the first half second whose power above the lower bound is more than 40 dB
/// under that of the loudest. Bins far below the note (thump, rumble) are not counted.
fn centroids(held: &[f32], sr: f64, nominal: f64) -> Vec<f64> {
    let lowest_hz = (0.5 * nominal).max(20.0);
    let half = (0.5 * sr) as usize;
    // A note held for less than half a second is one short frame.
    let pieces: Vec<&[f32]> = if held.len() < half { vec![held] } else { held.chunks_exact(half).take(6).collect() };
    let frames: Vec<(f64, f64)> = pieces.into_iter().map(|f| centroid(f, sr, lowest_hz)).collect();
    let loudest = frames.iter().fold(0.0f64, |m, f| m.max(f.1));
    let mut out = Vec::new();
    for (i, (value, power)) in frames.iter().enumerate() {
        if i > 0 && *power < loudest * 1.0e-4 {
            break;
        }
        out.push(*value);
    }
    out
}

/// Slopes of the overall level, dB/s: from 1 to 15 dB below its maximum, and from 25 to 45 dB below.
fn slopes(held: &[f32], sr: f64) -> (Option<f64>, Option<f64>) {
    let frame = (0.05 * sr) as usize;
    let env: Vec<f64> = held.chunks_exact(frame).map(rms_db).collect();
    let Some((top_i, top)) = env.iter().cloned().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)) else {
        return (None, None);
    };
    let between = |upper: f64, lower: f64| {
        let points: Vec<(f64, f64)> = env
            .iter()
            .enumerate()
            .skip(top_i)
            .skip_while(|(_, level)| **level > top - upper)
            .take_while(|(_, level)| **level > top - lower)
            .map(|(i, level)| (0.05 * i as f64, *level))
            .collect();
        if points.len() < 4 {
            return None;
        }
        line(&points).map(|(_, slope)| slope)
    };
    (between(1.0, 15.0), between(25.0, 45.0))
}

/// Measure every note of `events` in `signal`. Notes that did not sound, or that are held for less than a quarter of a second, are left out.
/// The figures are meant for notes played one at a time: with chords or the pedal down, the partials, decay times and centroid also see the other notes.
pub fn analyze(signal: &[f32], sample_rate: u32, events: &[Event]) -> Analysis {
    let sr = sample_rate as f64;
    let loudest = signal.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let mut notes = Vec::new();
    for seg in segments(events) {
        let onset = find_onset(signal, sr, seg.on, seg.off);
        let (start, end) = ((onset * sr) as usize, ((seg.off * sr) as usize).min(signal.len()));
        if start + (0.25 * sr) as usize > end {
            continue;
        }
        let held = &signal[start..end];
        let peak_level = held.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if peak_level <= SILENCE * loudest {
            continue; // the instrument did not play this key
        }
        // Up to two seconds, starting once the hammer has left the string.
        let skip = (0.05 * sr) as usize;
        let window = &held[skip..held.len().min(skip + (2.0 * sr) as usize)];
        let equal_tempered = 440.0 * 2f64.powf((seg.midi as f64 - 69.0) / 12.0);
        let found = find_partials(window, sr, equal_tempered);
        let first_second = &held[..held.len().min(sr as usize)];
        let (early_slope, late_slope) = slopes(held, sr);
        notes.push(NoteAnalysis {
            midi: seg.midi,
            velocity: seg.velocity,
            onset,
            f1: found.first().filter(|p| p.0 == 1).map(|p| p.1),
            inharmonicity: fit_inharmonicity(&found),
            partials: found.iter().map(|&(n, freq)| Partial { n, freq, level_db: db(tone_level(first_second, freq, sr)), t60: decay_time(held, sr, freq) }).collect(),
            centroid: centroids(held, sr, equal_tempered),
            peak_db: db(peak_level as f64),
            rms_db: rms_db(first_second),
            early_slope,
            late_slope,
        });
    }
    Analysis { sample_rate, notes }
}

/// How many note-ons `events` holds, and which of them `analysis` has no note for, as
/// (midi, velocity) in order. Note-ons are matched with analysed notes by (midi, velocity) occurrence.
pub fn skipped(events: &[Event], analysis: &Analysis) -> (usize, Vec<(u8, u8)>) {
    let mut analysed: std::collections::HashMap<(u8, u8), usize> = std::collections::HashMap::new();
    for n in &analysis.notes {
        *analysed.entry((n.midi, n.velocity)).or_default() += 1;
    }
    let struck = segments(events);
    let mut missing = Vec::new();
    for seg in &struck {
        match analysed.get_mut(&(seg.midi, seg.velocity)) {
            Some(left) if *left > 0 => *left -= 1,
            _ => missing.push((seg.midi, seg.velocity)),
        }
    }
    (struck.len(), missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A piano-like test tone: partials `p·f0·sqrt(1 + b·p²)` with amplitude `0.2/p`;
    /// partial `p` takes `t60_first/p` seconds to fall 60 dB.
    fn tone(sr: f64, start: f64, seconds: f64, f0: f64, b: f64, t60_first: f64) -> Vec<f32> {
        let n = (seconds * sr) as usize;
        let s0 = (start * sr) as usize;
        let mut out = vec![0.0f32; n];
        for p in 1..=8 {
            let f = p as f64 * f0 * (1.0 + b * (p * p) as f64).sqrt();
            let sigma = 1000f64.ln() * p as f64 / t60_first;
            for i in s0..n {
                let t = (i - s0) as f64 / sr;
                out[i] += (0.2 / p as f64 * (-sigma * t).exp() * (2.0 * PI * f * t).sin()) as f32;
            }
        }
        out
    }

    #[test]
    fn recovers_pitch_inharmonicity_decay_and_onset() {
        let b = 4.0e-4;
        let f0 = 220.0 / (1.0f64 + b).sqrt(); // so that the first partial is at 220 Hz
        let signal = tone(48_000.0, 0.512, 5.0, f0, b, 8.0);
        // The MIDI file says 0.5 s; the sound starts 12 ms later.
        let events = [Event::on(0.5, 57, 80.0 / 127.0), Event::off(4.5, 57)];
        let analysis = analyze(&signal, 48_000, &events);
        assert_eq!(analysis.notes.len(), 1);
        let note = &analysis.notes[0];
        assert_eq!((note.midi, note.velocity), (57, 80));
        assert!((note.onset - 0.512).abs() < 0.003, "onset {}", note.onset);
        let cents = 1200.0 * (note.f1.unwrap() / 220.0).log2();
        assert!(cents.abs() < 0.5, "{cents} cents");
        let fitted = note.inharmonicity.unwrap();
        assert!((fitted / b - 1.0).abs() < 0.05, "B {fitted}");
        assert!(note.partials.len() >= 8);
        assert!(note.partials.iter().take(8).enumerate().all(|(i, p)| p.n == i + 1));
        assert!((note.partials[0].t60.unwrap() / 8.0 - 1.0).abs() < 0.05, "{:?}", note.partials[0]);
        assert!((note.partials[3].t60.unwrap() / 2.0 - 1.0).abs() < 0.05, "{:?}", note.partials[3]);
        assert!(note.partials[0].level_db > note.partials[3].level_db);
        // Six half seconds; the tone darkens as the upper partials die.
        assert_eq!(note.centroid.len(), 6);
        assert!(note.centroid[0] > 220.0 && note.centroid[0] < 1760.0, "{:?}", note.centroid);
        assert!(note.centroid[5] < note.centroid[0]);
        assert!(note.peak_db < 0.0 && note.peak_db > -20.0 && note.rms_db < note.peak_db);
        assert!(note.early_slope.unwrap() < 0.0);
    }

    #[test]
    fn silent_and_very_short_notes_are_left_out() {
        let mut signal = tone(48_000.0, 0.5, 5.0, 220.0, 0.0, 8.0);
        signal[120_000..].fill(0.0); // silence from 2.5 s
        let events = [
            Event::on(0.5, 57, 0.5),
            Event::off(2.5, 57),
            Event::on(3.0, 30, 0.5), // nothing sounds
            Event::off(4.0, 30),
            Event::on(0.6, 60, 0.5), // a tenth of a second
            Event::off(0.7, 60),
        ];
        let analysis = analyze(&signal, 48_000, &events);
        assert_eq!(analysis.notes.len(), 1);
        assert_eq!(analysis.notes[0].midi, 57);
    }

    #[test]
    fn analyses_survive_json() {
        let signal = tone(48_000.0, 0.1, 2.0, 220.0, 1.0e-4, 4.0);
        let analysis = analyze(&signal, 48_000, &[Event::on(0.1, 57, 0.5), Event::off(1.9, 57)]);
        let text = serde_json::to_string_pretty(&analysis).unwrap();
        let back: Analysis = serde_json::from_str(&text).unwrap();
        assert_eq!(back, analysis);
        assert!(text.contains("\"inharmonicity\""));
    }

    #[test]
    fn a_rendered_note_measures_as_the_instrument_was_designed() {
        use crate::render::render;
        use piano_engine::{Engine, EngineConfig};
        let mut cfg = EngineConfig::default();
        cfg.tables.unison_cents = 0.0;
        cfg.tables.tension_scale = 0.0;
        let mut engine = Engine::new(48_000.0, &cfg);
        let design = engine.tables().strings[engine.tables().notes[57 - 21].first_string];
        let events = [Event::on(0.1, 57, 0.6), Event::off(3.1, 57)];
        let (left, _) = render(&mut engine, &events, 0.5);
        let analysis = analyze(&left, 48_000, &events);
        let note = &analysis.notes[0];
        // The bridge gives a little, so partials sit a few cents off those of the ideal string.
        let cents = 1200.0 * (note.f1.unwrap() / design.f1 as f64).log2();
        assert!(cents.abs() < 6.0, "f1 is {cents:.1} cents off");
        let ratio = note.inharmonicity.unwrap() / design.b as f64;
        assert!(ratio > 0.7 && ratio < 1.4, "B is {ratio:.2} times the design value");
        assert!(note.partials.len() >= 8);
        assert!(note.partials[0].t60.unwrap() > 1.0);
    }
}

#[cfg(test)]
mod fix_tests {
    use super::*;

    fn partial(sr: f64, seconds: f64, freq: f64, amp: impl Fn(f64) -> f64) -> Vec<f32> {
        (0..(seconds * sr) as usize)
            .map(|i| {
                let t = i as f64 / sr;
                (amp(t) * (2.0 * PI * freq * t).sin()) as f32
            })
            .collect()
    }

    fn tau(t60: f64) -> f64 {
        t60 / 1000f64.ln()
    }

    #[test]
    fn centroid_ignores_rumble_below_the_note_and_stops_when_the_note_has_died() {
        let sr = 48_000.0;
        let n = (3.5 * sr) as usize;
        let rumble = 0.5 * 10f64.powf(-30.0 / 20.0);
        let signal: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr;
                let tone = if t >= 0.1 { 0.5 * (-(t - 0.1) / tau(1.0)).exp() * (2.0 * PI * 3520.0 * t).sin() } else { 0.0 };
                (tone + rumble * (2.0 * PI * 40.0 * t).sin()) as f32
            })
            .collect();
        let analysis = analyze(&signal, 48_000, &[Event::on(0.1, 105, 0.6), Event::off(3.1, 105)]);
        let c = &analysis.notes[0].centroid;
        assert!(!c.is_empty() && c.len() < 6, "{c:?}");
        assert!(c.iter().all(|v| *v > 3000.0), "{c:?}");
    }

    #[test]
    fn a_two_stage_partial_gets_the_decay_of_its_first_25_db() {
        let sr = 48_000.0;
        let held = partial(sr, 8.0, 440.0, |t| 0.995 * (-t / tau(2.0)).exp() + 0.005 * (-t / tau(20.0)).exp());
        let t60 = decay_time(&held, sr, 440.0).unwrap();
        assert!(t60 > 1.8 && t60 < 2.6, "{t60}");
    }

    #[test]
    fn too_little_fall_gives_no_decay_time() {
        let sr = 48_000.0;
        let held = partial(sr, 4.0, 440.0, |t| 0.5 * (-t / tau(100.0)).exp());
        assert_eq!(decay_time(&held, sr, 440.0), None);
    }

    #[test]
    fn a_rising_partial_is_fitted_from_its_peak() {
        let sr = 48_000.0;
        let held = partial(sr, 9.0, 440.0, |t| if t < 1.5 { 0.5 * t / 1.5 } else { 0.5 * (-(t - 1.5) / tau(4.0)).exp() });
        let t60 = decay_time(&held, sr, 440.0).unwrap();
        assert!((t60 / 4.0 - 1.0).abs() < 0.1, "{t60}");
    }

    #[test]
    fn a_key_struck_again_ends_the_first_note() {
        // A soft strike, then a loud one a second later with no release in between. Each sound starts 10 ms after its event.
        let sr = 48_000.0;
        let mut signal = vec![0.0f32; (4.0 * sr) as usize];
        for (start, amp) in [(0.01, 0.02), (1.01, 0.4)] {
            for i in (start * sr) as usize..signal.len() {
                let t = i as f64 / sr - start;
                signal[i] += (amp * (-t / tau(0.5)).exp() * (2.0 * PI * 440.0 * t).sin()) as f32;
            }
        }
        let events = [Event::on(0.0, 69, 0.5), Event::on(1.0, 69, 0.5), Event::off(3.5, 69)];
        let analysis = analyze(&signal, 48_000, &events);
        assert_eq!(analysis.notes.len(), 2);
        let (first, second) = (analysis.notes[0].onset, analysis.notes[1].onset);
        assert!((first - 0.01).abs() < 0.005, "{first}");
        assert!((second - first - 1.0).abs() < 0.005, "{first} {second}");
    }

    fn analysed(midi: u8, velocity: u8) -> NoteAnalysis {
        NoteAnalysis { midi, velocity, onset: 0.0, f1: None, inharmonicity: None, partials: vec![], centroid: vec![], peak_db: 0.0, rms_db: 0.0, early_slope: None, late_slope: None }
    }

    #[test]
    fn notes_without_an_analysis_are_listed_in_order() {
        let events = [Event::on(0.0, 69, 0.315), Event::on(8.0, 105, 0.315), Event::on(16.0, 105, 0.63), Event::on(24.0, 69, 0.315), Event::off(30.0, 69)];
        let analysis = Analysis { sample_rate: 48_000, notes: vec![analysed(69, 40), analysed(105, 80), analysed(69, 40)] };
        assert_eq!(skipped(&events, &analysis), (4, vec![(105, 40)]));
        let all = Analysis { sample_rate: 48_000, notes: vec![analysed(69, 40), analysed(105, 40), analysed(105, 80), analysed(69, 40)] };
        assert_eq!(skipped(&events, &all), (4, vec![]));
    }

    #[test]
    fn a_note_held_less_than_half_a_second_still_has_a_centroid() {
        let sr = 48_000.0;
        let signal = partial(sr, 1.0, 880.0, |t| 0.4 * (-t / tau(3.0)).exp());
        let analysis = analyze(&signal, 48_000, &[Event::on(0.0, 81, 0.5), Event::off(0.3, 81)]);
        assert_eq!(analysis.notes.len(), 1);
        let c = &analysis.notes[0].centroid;
        assert_eq!(c.len(), 1, "{c:?}");
        assert!((c[0] / 880.0 - 1.0).abs() < 0.1, "{c:?}");
    }
}
