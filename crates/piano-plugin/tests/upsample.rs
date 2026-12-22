//! The times-two interpolators on their own: pass band, images, delay.

use piano_plugin::upsample::{HalfBand, Upsampler};

/// Amplitude of the component at `freq` in `y`. Exact when `y` holds whole periods of every
/// component, which all measurements below ensure (frequencies are multiples of 100 Hz and
/// lengths multiples of `rate / 100`).
fn amplitude(y: &[f32], freq: f64, rate: f64) -> f64 {
    let (mut c, mut s) = (0.0f64, 0.0f64);
    for (i, v) in y.iter().enumerate() {
        let ph = 2.0 * std::f64::consts::PI * freq * i as f64 / rate;
        c += *v as f64 * ph.cos();
        s += *v as f64 * ph.sin();
    }
    2.0 * (c * c + s * s).sqrt() / y.len() as f64
}

fn db(x: f64) -> f64 {
    20.0 * x.log10()
}

fn sine(freq: f64, rate: f64, n: usize) -> Vec<f32> {
    (0..n).map(|i| (0.5 * (2.0 * std::f64::consts::PI * freq * i as f64 / rate).sin()) as f32).collect()
}

/// Settled output of one stage for a sine at `freq`: what comes out after the filter has filled.
fn through_stage(in_rate: f64, freq: f64) -> Vec<f32> {
    let mut stage = HalfBand::new(in_rate as f32);
    let window = (2.0 * in_rate / 100.0) as usize * 4;
    let skip = 1024;
    let x = sine(freq, in_rate, skip + window / 2);
    let mut y = vec![0.0f32; 2 * x.len()];
    stage.process(&x, &mut y);
    y[2 * skip..2 * skip + window].to_vec()
}

/// Settled output of the cascade for engine rate `engine` and `factor`.
fn through_cascade(engine: f64, factor: usize, freq: f64) -> Vec<f32> {
    let mut up = Upsampler::new(engine as f32, factor, 1024);
    let out_rate = engine * factor as f64;
    let window = (out_rate / 100.0) as usize * 4;
    let skip = 1024;
    let x = sine(freq, engine, skip + window / factor);
    let mut out = vec![0.0f32; factor * x.len()];
    let mut right = vec![0.0f32; factor * x.len()];
    for (i, chunk) in x.chunks(1000).enumerate() {
        let at = i * 1000 * factor;
        let n = chunk.len() * factor;
        up.process(chunk, chunk, &mut out[at..at + n], &mut right[at..at + n]);
    }
    assert_eq!(out, right, "both channels alike");
    out[factor * skip..factor * skip + window].to_vec()
}

/// Gain at 1 and 15 kHz and the strongest image of 15 kHz, in dB, for a stage or cascade whose
/// output `f` gives at `out_rate`, with images where `images` says.
fn check(name: &str, out_rate: f64, f: impl Fn(f64) -> Vec<f32>, images: &[f64]) -> (f64, f64, f64) {
    let g1 = db(amplitude(&f(1000.0), 1000.0, out_rate) / 0.5);
    let y = f(15_000.0);
    let g15 = db(amplitude(&y, 15_000.0, out_rate) / 0.5);
    let image = images.iter().filter(|i| **i < out_rate / 2.0).map(|i| db(amplitude(&y, *i, out_rate) / 0.5)).fold(f64::MIN, f64::max);
    println!("{name}: 1 kHz {g1:+.4} dB, 15 kHz {g15:+.4} dB, strongest image {image:.1} dB");
    assert!(g1.abs() <= 0.1, "{name}: 1 kHz comes out at {g1} dB");
    assert!(g15.abs() <= 0.1, "{name}: 15 kHz comes out at {g15} dB");
    assert!(image <= g15 - 80.0, "{name}: image of 15 kHz at {image} dB");
    (g1, g15, image)
}

#[test]
fn each_stage_passes_the_audio_band_and_removes_the_images() {
    for in_rate in [44_100.0, 48_000.0] {
        // The stage next to the engine, and the second stage, which gets twice that rate.
        check(&format!("first stage from {in_rate}"), 2.0 * in_rate, |f| through_stage(in_rate, f), &[in_rate - 15_000.0]);
        let mid = 2.0 * in_rate;
        check(&format!("second stage from {mid}"), 2.0 * mid, |f| through_stage(mid, f), &[mid - 15_000.0]);
    }
}

#[test]
fn the_cascade_passes_the_audio_band_and_removes_the_images() {
    for engine in [44_100.0, 48_000.0] {
        for factor in [2, 4] {
            let images = [engine - 15_000.0, engine + 15_000.0, 2.0 * engine - 15_000.0];
            check(&format!("cascade x{factor} from {engine}"), engine * factor as f64, |f| through_cascade(engine, factor, f), &images);
        }
    }
}

#[test]
fn the_band_edge_at_20_khz_is_flat_and_its_image_removed() {
    for engine in [44_100.0, 48_000.0] {
        for factor in [2, 4] {
            let out_rate = engine * factor as f64;
            let y = through_cascade(engine, factor, 20_000.0);
            let gain = db(amplitude(&y, 20_000.0, out_rate) / 0.5);
            let image = db(amplitude(&y, engine - 20_000.0, out_rate) / 0.5);
            println!("cascade x{factor} from {engine}: 20 kHz {gain:+.4} dB, its image at {} Hz {image:.1} dB", engine - 20_000.0);
            assert!(gain.abs() <= 0.1, "{engine} x{factor}: 20 kHz at {gain} dB");
            assert!(image <= gain - 80.0, "{engine} x{factor}: image of 20 kHz at {image} dB");
        }
    }
}

fn impulse_peak(engine: f32, factor: usize) -> usize {
    let mut up = Upsampler::new(engine, factor, 1024);
    let mut x = vec![0.0f32; 400];
    x[0] = 1.0;
    let (mut l, mut r) = (vec![0.0f32; 400 * factor], vec![0.0f32; 400 * factor]);
    up.process(&x, &x, &mut l, &mut r);
    let peak = l.iter().enumerate().fold((0, 0.0f32), |best, (i, v)| if v.abs() > best.1 { (i, v.abs()) } else { best }).0;
    assert!((l[peak] - 1.0).abs() < 1.0e-6, "the centre passes the sample unchanged: {}", l[peak]);
    peak
}

#[test]
fn an_impulse_comes_out_after_the_stated_delay() {
    for engine in [44_100.0f32, 48_000.0] {
        for factor in [1, 2, 4] {
            let up = Upsampler::new(engine, factor, 1024);
            let peak = impulse_peak(engine, factor);
            println!("engine {engine} x{factor}: delay {} host samples, taps {:?}", up.delay(), up.stage_lengths());
            assert_eq!(peak, up.delay(), "engine {engine} x{factor}");
        }
        let stage = HalfBand::new(engine);
        let mut x = vec![0.0f32; 200];
        x[0] = 1.0;
        let mut y = vec![0.0f32; 400];
        let mut s = stage;
        s.process(&x, &mut y);
        assert_eq!(y[s.delay()], 1.0, "the centre tap passes the sample unchanged");
    }
    assert_eq!(Upsampler::new(48_000.0, 1, 16).delay(), 0);
}

#[test]
fn a_constant_comes_out_unchanged() {
    let mut up = Upsampler::new(48_000.0, 4, 1024);
    let x = vec![0.25f32; 600];
    let (mut l, mut r) = (vec![0.0f32; 2400], vec![0.0f32; 2400]);
    up.process(&x, &x, &mut l, &mut r);
    for v in &l[600..] {
        assert!((v - 0.25).abs() < 1.0e-5, "{v}");
    }
}
