//! Signal helpers shared by the integration tests.
#![allow(dead_code)]

use piano_engine::{Engine, EngineConfig, Instrument, SoundboardData};
use std::f64::consts::PI;

pub const SR: f32 = 48_000.0;

pub fn engine_with(board: SoundboardData, cfg: &EngineConfig) -> Engine {
    Engine::with_parts(SR, Instrument::concert_grand(), board, cfg)
}

pub fn run_stereo(e: &mut Engine, seconds: f32) -> (Vec<f32>, Vec<f32>) {
    let n = (seconds * SR) as usize;
    let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
    for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
        e.process(a, b);
    }
    (l, r)
}

/// Render `seconds` of audio and return the left channel.
pub fn run(e: &mut Engine, seconds: f32) -> Vec<f32> {
    run_stereo(e, seconds).0
}

/// Render `seconds` and record the bridge force of one note after every sample.
pub fn run_probe(e: &mut Engine, midi: u8, seconds: f32) -> Vec<f32> {
    let n = (seconds * SR) as usize;
    let (mut l, mut r) = ([0.0f32; 1], [0.0f32; 1]);
    (0..n)
        .map(|_| {
            e.process(&mut l, &mut r);
            e.bridge_force(midi)
        })
        .collect()
}

/// Amplitude of the component of `sig` at `freq` (one bin of a Hann-windowed DFT).
pub fn tone_level(sig: &[f32], freq: f64) -> f64 {
    let n = sig.len() as f64;
    let rot = |angle: f64| (angle.cos(), angle.sin());
    // Two rotating phasors: one for the tone, one for the window.
    let (tc, ts) = rot(2.0 * PI * freq / SR as f64);
    let (wc, ws) = rot(2.0 * PI / n);
    let (mut pr, mut pi) = (1.0f64, 0.0f64);
    let (mut qr, mut qi) = rot(PI / n);
    let (mut re, mut im, mut wsum) = (0.0f64, 0.0f64, 0.0f64);
    for v in sig {
        let win = 0.5 - 0.5 * qr;
        re += win * *v as f64 * pr;
        im += win * *v as f64 * pi;
        wsum += win;
        (pr, pi) = (pr * tc - pi * ts, pr * ts + pi * tc);
        (qr, qi) = (qr * wc - qi * ws, qr * ws + qi * wc);
    }
    2.0 * (re * re + im * im).sqrt() / wsum
}

/// Frequency of the spectral peak within ±40 cents of `guess`.
pub fn peak_freq(sig: &[f32], guess: f64) -> f64 {
    // Long enough to resolve the peak, short enough that a 1-cent grid cannot step over it.
    let n = sig.len().min((1500.0 / guess * SR as f64) as usize);
    let sig = &sig[..n];
    let level = |c: f64| tone_level(sig, guess * 2f64.powf(c / 1200.0));
    let mut best = (-40.0f64, level(-40.0));
    for step in -39..=40 {
        let l = level(step as f64);
        if l > best.1 {
            best = (step as f64, l);
        }
    }
    // Golden-section search around the best grid point.
    let g = 0.618_033_988_75f64;
    let (mut a, mut b) = (best.0 - 1.0, best.0 + 1.0);
    let (mut x1, mut x2) = (b - g * (b - a), a + g * (b - a));
    let (mut f1, mut f2) = (level(x1), level(x2));
    for _ in 0..40 {
        if f1 > f2 {
            b = x2;
            x2 = x1;
            f2 = f1;
            x1 = b - g * (b - a);
            f1 = level(x1);
        } else {
            a = x1;
            x1 = x2;
            f1 = f2;
            x2 = a + g * (b - a);
            f2 = level(x2);
        }
    }
    guess * 2f64.powf(0.5 * (a + b) / 1200.0)
}

pub fn db(x: f64) -> f64 {
    20.0 * x.max(1.0e-30).log10()
}

pub fn rms_db(sig: &[f32]) -> f64 {
    let ms = sig.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / sig.len().max(1) as f64;
    10.0 * ms.max(1.0e-60).log10()
}

pub fn cents(f: f64, reference: f64) -> f64 {
    1200.0 * (f / reference).log2()
}
