//! What one second at 192 kHz costs against one second at 48 kHz. Run by hand, in release:
//! `cargo test --release -p piano-plugin --test cost -- --ignored --nocapture`

use std::time::{Duration, Instant};

use piano_engine::{EngineConfig, LiveParams, Pedal};
use piano_plugin::core::{AudioCore, CoreEvent};
use piano_plugin::links::links;

/// Time to render one second at `rate` with the sustain pedal down and 30 notes struck at the
/// start, in host blocks of about 10.7 ms. The notes are struck and left to ring for a second
/// beforehand, so that the timed second is the sustained worst case and not the attacks.
fn one_second(rate: f32) -> Duration {
    let mut c = AudioCore::new(rate, &EngineConfig::default(), links().audio);
    let block = (rate / 93.75) as usize;
    let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut events = vec![(0u32, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 })];
    events.extend((0..30).map(|i| (1 + i, CoreEvent::NoteOn { note: 30 + 2 * i as u8, velocity: 0.8 })));
    let blocks = (rate as usize).div_ceil(block);
    let mut run = |c: &mut AudioCore, first: bool| {
        c.begin_block(&LiveParams::default());
        c.render(if first { &events } else { &[] }, &mut l, &mut r);
    };
    for b in 0..blocks {
        run(&mut c, b == 0);
    }
    let started = Instant::now();
    for _ in 0..blocks {
        run(&mut c, false);
    }
    started.elapsed()
}

#[test]
#[ignore = "a timing, for a release build run by hand"]
fn one_second_at_192_khz_costs_at_most_1_3_times_one_at_48_khz() {
    // Interleaved, best of five each, against drift and noise from the rest of the machine.
    let rates = [48_000.0f32, 96_000.0, 192_000.0];
    let mut best = [Duration::MAX; 3];
    for _ in 0..5 {
        for (i, rate) in rates.iter().enumerate() {
            best[i] = best[i].min(one_second(*rate));
        }
    }
    let ms = |d: Duration| 1000.0 * d.as_secs_f64();
    let ratio = best[2].as_secs_f64() / best[0].as_secs_f64();
    println!("one second: 48 kHz {:.1} ms, 96 kHz {:.1} ms, 192 kHz {:.1} ms; 192 against 48: {ratio:.3}", ms(best[0]), ms(best[1]), ms(best[2]));

    // The interpolators alone, for one second of stereo from 48 to 192 kHz.
    let mut up = piano_plugin::upsample::Upsampler::new(48_000.0, 4, 512);
    let x: Vec<f32> = (0..512).map(|i| (i as f32 * 0.01).sin()).collect();
    let (mut l, mut r) = (vec![0.0f32; 2048], vec![0.0f32; 2048]);
    let started = Instant::now();
    for _ in 0..94 {
        up.process(&x, &x, &mut l, &mut r);
    }
    println!("the interpolators alone: {:.2} ms per second of audio", ms(started.elapsed()));
    assert!(ratio <= 1.3, "192 kHz costs {ratio} times 48 kHz");
}
