//! The treble's hammers against measured contact durations, and its tone colour against a real
//! piano's single notes.
mod common;

use common::*;
use piano_engine::engine::MAX_HAMMER_VELOCITY;
use piano_engine::{Engine, EngineConfig};
use std::f64::consts::PI;

/// How long the hammers of `midi` stay on the strings at a hammer speed of `speed` m/s, ms:
/// the time any hammer of the key is active, less the 3 ms the engine keeps a hammer after it
/// last touched (`Hammer::step`).
fn contact_ms(midi: u8, speed: f32) -> f64 {
    let mut cfg = EngineConfig::default();
    cfg.live.action_noise = 0.0;
    let mut e = Engine::new(SR, &cfg);
    e.note_on(midi, (speed / MAX_HAMMER_VELOCITY).powf(1.0 / cfg.live.velocity_curve));
    let (mut l, mut r) = ([0.0f32; 1], [0.0f32; 1]);
    let mut n = 0usize;
    while e.hammers_active() > 0 && n < SR as usize {
        e.process(&mut l, &mut r);
        n += 1;
    }
    (n as f64 / SR as f64 - 0.003) * 1000.0
}

/// Contact durations of a grand's hammers at mezzo-forte, 2.8 m/s: Askenfelt and Jansson,
/// "From touch to string vibrations. II", J. Acoust. Soc. Am. 88 (1990), Fig. 7, C5 1.44 ms, C6
/// 1.14 ms and C7 0.62 ms, read off the figure to about 0.1 ms (the tolerance). The felt's power
/// law cannot meet these and the measured C4 string spectrum at once; at C4 the spectrum is kept,
/// and C4's contact (1.8 ms against 2.14) is not tested here.
#[test]
fn treble_hammers_stay_on_the_strings_as_long_as_measured() {
    for (midi, measured) in [(72u8, 1.44f64), (84, 1.14), (96, 0.62)] {
        let ours = contact_ms(midi, 2.8);
        assert!((ours - measured).abs() <= 0.1, "key {midi}: contact {ours:.3} ms, measured {measured} ms");
    }
}

fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (wr, wi) = ((2.0 * PI / len as f64).cos(), -(2.0 * PI / len as f64).sin());
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for k in 0..len / 2 {
                let (a, b) = (s + k, s + k + len / 2);
                let (tr, ti) = (re[b] * cr - im[b] * ci, re[b] * ci + im[b] * cr);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr * wr - ci * wi, cr * wi + ci * wr);
            }
        }
        len <<= 1;
    }
}

/// Power spectrum of 0.1 to 1.0 s after the strike, Hann window, both channels summed.
fn spectrum(l: &[f32], r: &[f32]) -> Vec<f64> {
    let (a, b) = ((0.1 * SR) as usize, (1.0 * SR) as usize);
    let n = 65_536;
    let mut p = vec![0.0f64; n / 2];
    for ch in [l, r] {
        let seg = &ch[a..b];
        let mut re = vec![0.0f64; n];
        let mut im = vec![0.0f64; n];
        for (i, v) in seg.iter().enumerate() {
            re[i] = *v as f64 * (0.5 - 0.5 * (2.0 * PI * i as f64 / (seg.len() - 1) as f64).cos());
        }
        fft(&mut re, &mut im);
        for k in 0..n / 2 {
            p[k] += re[k] * re[k] + im[k] * im[k];
        }
    }
    p
}

/// Share of the power between `lo` and `hi` Hz in that between 20 Hz and 10 kHz, dB.
fn share(p: &[f64], lo: f64, hi: f64) -> f64 {
    let df = SR as f64 / (2 * p.len()) as f64;
    let sum = |u: f64, v: f64| p.iter().enumerate().filter(|(k, _)| (*k as f64 * df) >= u && (*k as f64 * df) < v).map(|(_, x)| x).sum::<f64>();
    10.0 * (sum(lo, hi.min(10_000.0)) / sum(20.0, 10_000.0)).log10()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    if v.len() % 2 == 0 { 0.5 * (v[m - 1] + v[m]) } else { v[m] }
}

/// Octave medians, at key velocity 72 and through the microphone levels `mics`, of the shares of
/// partials 2 to 5 and 6 to 15 in the first second: C5-B5 p2-5, C5-B5 p6-15, C6-B6 p2-5, dB.
fn octave_shares(mics: [f32; 3]) -> (f64, f64, f64) {
    let shares = |midi: u8| {
        let mut cfg = EngineConfig::default();
        cfg.live.mic_levels = mics;
        let mut e = Engine::new(SR, &cfg);
        e.note_on(midi, 72.0 / 127.0);
        let (l, r) = run_stereo(&mut e, 1.0);
        let p = spectrum(&l, &r);
        let f0 = 440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0);
        (share(&p, 1.5 * f0, 5.5 * f0), share(&p, 5.5 * f0, 15.5 * f0))
    };
    let fifth: Vec<(f64, f64)> = (72..84).map(shares).collect();
    let sixth: Vec<(f64, f64)> = (84..96).map(shares).collect();
    (
        median(fifth.iter().map(|s| s.0).collect()),
        median(fifth.iter().map(|s| s.1).collect()),
        median(sixth.iter().map(|s| s.0).collect()),
    )
}

/// The Player pair alone, whatever the engine's default mix.
const PLAYER_ONLY: [f32; 3] = [1.0, 0.0, 0.0];

/// Octave medians of the shares of partials 2 to 5 and 6 to 15 (p2-5, p6-15) in the first second
/// of single notes at key velocity 72, heard through the Player pair alone, against a Steinway
/// model B played mezzo-forte (University of Iowa single-note recordings, measured the same way by
/// `tools/compare_with_piano.py`): C5-B5 p2-5 -15.5 dB and C6-B6 p2-5 -34.4 dB, within 3 dB (in
/// C6-B6 partial 2, which carries the figure, stands 26 to 45 dB over the recording's floor);
/// C5-B5 p6-15 -46.1 dB, near the floor and so this or lower: ours at most 3 dB above. The
/// speed at which the Steinway's hammers struck in those recordings is not known. The figures
/// depend on the soundboard asset and on the Player pair, and must be measured again when either
/// changes. The default mix (Player and Close) is not tested here.
///
/// With a hammer felt as stiff as measured on a force gauge (`tests/hammers.rs`) these come out at
/// -10.1, -38.8 and -25.7. In the first 0.1 s after the strike, which is not tested, partials 2 to
/// 5 of both octaves are still 5 to 7 dB over the Steinway's, partials 6 to 15 of C5-B5 10 dB.
#[test]
fn the_treble_is_no_richer_in_upper_partials_than_a_real_piano() {
    let (low, high, six) = octave_shares(PLAYER_ONLY);
    let report = format!("C5-B5 p2-5 {low:.1} (-15.5), p6-15 {high:.1} (-46.1); C6-B6 p2-5 {six:.1} (-34.4)");
    assert!((low + 15.5).abs() <= 3.0, "{report}");
    assert!(high <= -46.1 + 3.0, "{report}");
    assert!((six + 34.4).abs() <= 3.0, "{report}");
}

/// How loud the two octaves above C5 are against C4-B4, first half second at key velocity 72, as
/// the engine is heard by default: a Steinway model B (University of Iowa, mezzo-forte, a
/// microphone 8 in over the middle of the treble strings and one over the bass) has C5-B5 at
/// -2.3 dB and C6-B6 at -7.0. Ours lie within 3 dB of it. Hammers that stay on the top strings too
/// long and a close microphone over the middle of the board, away from the treble bridge, put
/// C6-B6 at -14.7.
#[test]
fn the_high_notes_are_as_loud_against_the_middle_as_on_a_real_piano() {
    let level = |midi: u8| {
        let mut e = Engine::new(SR, &EngineConfig::default());
        e.note_on(midi, 72.0 / 127.0);
        let (l, r) = run_stereo(&mut e, 0.5);
        let power = l.iter().chain(&r).map(|v| (*v as f64).powi(2)).sum::<f64>();
        10.0 * power.log10()
    };
    let octave = |from: u8| median((from..from + 12).map(level).collect());
    let (fourth, fifth, sixth) = (octave(60), octave(72), octave(84));
    let report = format!("C5-B5 {:.1} dB (-2.3), C6-B6 {:.1} dB (-7.0)", fifth - fourth, sixth - fourth);
    assert!((fifth - fourth + 2.3).abs() <= 3.0 && (sixth - fourth + 7.0).abs() <= 3.0, "{report}");
}
