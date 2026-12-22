//! The audio core at high host rates: the engine runs at a base rate and is interpolated.

use piano_engine::{Engine, EngineConfig, Limiter, LiveParams, Pedal, TableParams};
use piano_plugin::core::{rate_factor, AudioCore, CoreEvent, FREE_RETRY_SECONDS, REQUEST_DEADLINE_SECONDS};
use piano_plugin::links::links;
use piano_plugin::upsample::Upsampler;

fn core_at(rate: f32) -> AudioCore {
    AudioCore::new(rate, &EngineConfig::default(), links().audio)
}

/// Render `total` samples in blocks whose lengths cycle through `blocks`, with `events` given in
/// absolute sample positions and handed to the block they fall in.
fn render(c: &mut AudioCore, events: &[(u32, CoreEvent)], total: usize, blocks: &[usize]) -> (Vec<f32>, Vec<f32>) {
    render_with(c, &LiveParams::default(), events, total, blocks)
}

fn render_with(c: &mut AudioCore, live: &LiveParams, events: &[(u32, CoreEvent)], total: usize, blocks: &[usize]) -> (Vec<f32>, Vec<f32>) {
    let (mut left, mut right) = (vec![0.0f32; total], vec![0.0f32; total]);
    let (mut pos, mut b) = (0usize, 0usize);
    while pos < total {
        let n = blocks[b % blocks.len()].min(total - pos);
        b += 1;
        let local: Vec<(u32, CoreEvent)> = events.iter().filter(|(t, _)| (*t as usize) >= pos && (*t as usize) < pos + n).map(|(t, e)| (*t - pos as u32, *e)).collect();
        c.begin_block(live);
        c.render(&local, &mut left[pos..pos + n], &mut right[pos..pos + n]);
        c.end_block(n, std::time::Duration::from_micros(100));
        pos += n;
    }
    (left, right)
}

/// A chord with the pedal, struck and partly released, at host rate `rate`; positions scale
/// with the rate so that they mean the same time.
fn chord(rate: f32) -> Vec<(u32, CoreEvent)> {
    let at = |seconds: f32| (seconds * rate) as u32;
    vec![
        (at(0.001), CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 }),
        (at(0.002), CoreEvent::NoteOn { note: 48, velocity: 0.7 }),
        (at(0.002), CoreEvent::NoteOn { note: 60, velocity: 0.9 }),
        (at(0.0101), CoreEvent::NoteOn { note: 67, velocity: 0.8 }),
        (at(0.0303), CoreEvent::NoteOn { note: 96, velocity: 1.0 }),
        (at(0.05), CoreEvent::NoteOff { note: 60, velocity: 0.5 }),
        (at(0.08), CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.0 }),
    ]
}

#[test]
fn the_factor_follows_the_host_rate() {
    for (rate, factor) in [(44_100.0, 1), (48_000.0, 1), (88_200.0, 2), (96_000.0, 2), (176_400.0, 4), (192_000.0, 4)] {
        assert_eq!(rate_factor(rate), factor, "{rate}");
        let c = core_at(rate);
        assert_eq!(c.rate_factor(), factor);
        assert_eq!(c.sample_rate(), rate, "the core keeps the host rate");
        assert_eq!(c.parts().sample_rate, rate / factor as f32, "the engine runs at the base rate");
    }
    assert_eq!(rate_factor(79_999.0), 1);
    assert_eq!(rate_factor(80_000.0), 2);
    assert_eq!(rate_factor(159_999.0), 2);
    assert_eq!(rate_factor(160_000.0), 4);
}

#[test]
fn at_factor_1_the_output_is_the_engine_s_own() {
    let rate = 48_000.0;
    let events = chord(rate);
    let total = 9000;
    let mut c = core_at(rate);
    // Quiet enough for the limiter to let it through untouched, only later.
    let quiet = LiveParams { volume: 0.25, ..LiveParams::default() };
    let late = c.latency_samples() as usize;
    let (l, r) = render_with(&mut c, &quiet, &events, total, &[512, 100, 1, 2047]);
    // Split at every event and call the engine.
    let mut e = Engine::new(rate, &EngineConfig { live: quiet, ..EngineConfig::default() });
    let (mut el, mut er) = (vec![0.0f32; total], vec![0.0f32; total]);
    let mut pos = 0;
    for (t, ev) in events.iter().chain(std::iter::once(&(total as u32, CoreEvent::NoteOn { note: 0, velocity: 0.0 }))) {
        let t = *t as usize;
        e.process(&mut el[pos..t], &mut er[pos..t]);
        pos = t;
        match *ev {
            CoreEvent::NoteOn { note, velocity } if note > 0 => e.note_on(note, velocity),
            CoreEvent::NoteOff { note, velocity } => e.note_off(note, velocity),
            CoreEvent::Pedal { pedal, value } => e.set_pedal(pedal, value),
            _ => {}
        }
    }
    assert!(l.iter().any(|v| *v != 0.0));
    assert_eq!(late, 72, "1.5 ms, what the limiter looks ahead");
    assert!(l[..late].iter().chain(&r[..late]).all(|v| *v == 0.0));
    assert!(l[late..].iter().zip(&el).all(|(a, b)| a.to_bits() == b.to_bits()), "left differs");
    assert!(r[late..].iter().zip(&er).all(|(a, b)| a.to_bits() == b.to_bits()), "right differs");
}

#[test]
fn at_factor_4_any_block_lengths_give_the_same_output() {
    let rate = 192_000.0;
    let events = chord(rate);
    let total = 25_000;
    let (one, one_r) = render(&mut core_at(rate), &events, total, &[total]);
    for blocks in [&[1usize][..], &[3], &[127], &[4224], &[1, 3, 127, 4224, 2, 5]] {
        let (l, r) = render(&mut core_at(rate), &events, total, blocks);
        let worst = l.iter().zip(&one).chain(r.iter().zip(&one_r)).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst <= 1.0e-6, "blocks {blocks:?}: differs by {worst}");
    }
    assert!(one.iter().any(|v| v.abs() > 1.0e-4), "the chord sounds");
}

#[test]
fn events_land_on_the_next_engine_sample_and_keep_their_order() {
    for rate in [96_000.0f32, 192_000.0] {
        let f = rate_factor(rate) as u32;
        let at = 701u32;
        // Rounded up to the engine sample at or after it: less than `f` host samples later.
        let boundary = at.div_ceil(f) * f;
        assert!(boundary - at < f);
        let note = |t: u32| vec![(t, CoreEvent::NoteOn { note: 60, velocity: 0.8 })];
        let (rounded, _) = render(&mut core_at(rate), &note(at), 4096, &[333]);
        let (exact, _) = render(&mut core_at(rate), &note(boundary), 4096, &[333]);
        assert_eq!(rounded, exact, "{rate}: the event at {at} takes effect at {boundary}");
        let (later, _) = render(&mut core_at(rate), &note(boundary + 1), 4096, &[333]);
        assert_ne!(rounded, later, "{rate}: and not on the engine sample after");

        // Pedal down, key down and key up within one engine sample: applied in that order, so
        // the key is up and its damper stays off the string.
        let events = [
            (at, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 }),
            (at + 1, CoreEvent::NoteOn { note: 60, velocity: 0.8 }),
            (at + 1, CoreEvent::NoteOff { note: 60, velocity: 0.5 }),
        ];
        let l = links();
        let mut gui = l.gui;
        let mut c = AudioCore::new(rate, &EngineConfig::default(), l.audio);
        render(&mut c, &events, (0.2 * rate) as usize, &[1000]);
        let mut snap = piano_engine::VisSnapshot::default();
        gui.read_vis(&mut snap);
        assert!(snap.key_pos[60 - 21] < 0.5, "{rate}: the key is up");
        assert!(snap.damper_lift[60 - 21] > 0.5, "{rate}: the pedal went down first");
    }
}

/// Root mean square of `x`.
fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

/// Power spectrum of `x` (length a power of two) with a Blackman-Harris window.
fn power_spectrum(x: &[f32]) -> Vec<f64> {
    let n = x.len();
    assert!(n.is_power_of_two());
    let w = |i: usize| {
        let t = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
        0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
    };
    let mut re: Vec<f64> = x.iter().enumerate().map(|(i, v)| *v as f64 * w(i)).collect();
    let mut im = vec![0.0f64; n];
    // Iterative radix-2 FFT.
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
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
    (0..=n / 2).map(|k| re[k] * re[k] + im[k] * im[k]).collect()
}

#[test]
fn at_96_and_192_khz_the_sound_matches_48_khz_and_nothing_lies_above_24_khz() {
    let seconds = 0.3;
    let base = {
        let rate = 48_000.0;
        let (l, _) = render(&mut core_at(rate), &chord(rate), (seconds * rate) as usize, &[480]);
        l
    };
    for rate in [96_000.0f32, 192_000.0] {
        let mut c = core_at(rate);
        let f = c.rate_factor();
        // The limiter looks equally far ahead at every rate: only the filters' delay is left.
        let delay = c.latency_samples() as usize - f * core_at(48_000.0).latency_samples() as usize;
        let (l, _) = render(&mut c, &chord(rate), (seconds * rate) as usize, &[1024]);
        // 0.1 s to 0.25 s, moved by the filters' delay.
        let (a, b) = (4800, 12_000);
        let level = 20.0 * (rms(&l[a * f + delay..b * f + delay]) / rms(&base[a..b])).log10();
        println!("{rate} Hz: level {level:+.4} dB against 48 kHz");
        assert!(level.abs() <= 0.5, "{rate}: level differs by {level} dB");

        let n = if f == 2 { 16_384 } else { 32_768 };
        let p = power_spectrum(&l[a * f..a * f + n]);
        let bin = |hz: f64| (hz * n as f64 / rate as f64) as usize;
        let total: f64 = p.iter().sum();
        let above: f64 = p[bin(24_000.0)..].iter().sum();
        let ratio = 10.0 * (above / total).log10();
        println!("{rate} Hz: power above 24 kHz {ratio:.1} dB under the total");
        assert!(ratio <= -70.0, "{rate}: power above 24 kHz at {ratio} dB");
    }
}

#[test]
fn the_reported_latency_is_the_measured_delay() {
    for (rate, engine, factor) in [(88_200.0f32, 44_100.0f32, 2), (96_000.0, 48_000.0, 2), (176_400.0, 44_100.0, 4), (192_000.0, 48_000.0, 4)] {
        let c = core_at(rate);
        // Measured: where an impulse through the same cascade peaks.
        let mut up = Upsampler::new(engine, factor, 1024);
        let mut x = vec![0.0f32; 300];
        x[0] = 1.0;
        let (mut l, mut r) = (vec![0.0f32; 300 * factor], vec![0.0f32; 300 * factor]);
        up.process(&x, &x, &mut l, &mut r);
        let peak = l.iter().enumerate().fold((0, 0.0f32), |best, (i, v)| if v.abs() > best.1 { (i, v.abs()) } else { best }).0;
        println!("{rate} Hz: latency {} samples, {:.3} ms", c.latency_samples(), 1000.0 * c.latency_samples() as f32 / rate);
        // The limiter comes after it, at the host's rate.
        let ahead = Limiter::new(rate).latency();
        assert_eq!(c.latency_samples() as usize, peak + ahead, "{rate}");
        assert!((c.latency_samples() as f32 / rate) < 0.0025, "under two and a half milliseconds");
    }
    assert_eq!(core_at(44_100.0).latency_samples(), 66);
    assert_eq!(core_at(48_000.0).latency_samples(), 72);
}

#[test]
fn the_deadline_and_the_free_retry_are_real_time_at_every_factor() {
    for rate in [48_000.0f32, 96_000.0, 192_000.0] {
        let l = links();
        let mut rb = l.rebuild;
        let mut c = AudioCore::new(rate, &EngineConfig::default(), l.audio);
        rb.set_parts(c.parts());
        // 4 ms host blocks.
        let block = (0.004 * rate) as usize;
        let idle = |c: &mut AudioCore| {
            let (mut a, mut b) = (vec![0.0f32; block], vec![0.0f32; block]);
            c.begin_block(&LiveParams::default());
            c.render(&[], &mut a, &mut b);
        };
        // Deadline: a lost request is asked again after 2 s, not before.
        let wanted = TableParams { a4: 442.0, ..TableParams::default() };
        c.tables_to_request(&wanted).expect("a request");
        let blocks_to_deadline = (REQUEST_DEADLINE_SECONDS / 0.004).round() as usize;
        for i in 0..blocks_to_deadline - 1 {
            idle(&mut c);
            assert_eq!(c.tables_to_request(&wanted), None, "{rate}: asked again after {} ms", 4 * (i + 1));
        }
        idle(&mut c);
        let req = c.tables_to_request(&wanted).expect("asked again at 2 s");
        // Free retry: once more within 100 ms of 4 ms blocks, not twice.
        rb.rebuild(req);
        idle(&mut c);
        assert!(c.free_task_due());
        let per_retry = (FREE_RETRY_SECONDS / 0.004).round() as usize;
        let asks = (0..per_retry).filter(|_| {
            idle(&mut c);
            c.free_task_due()
        });
        assert_eq!(asks.count(), 1, "{rate}: one more ask in 100 ms");
    }
}

#[test]
fn the_load_is_a_share_of_real_time_at_every_factor() {
    for rate in [48_000.0f32, 192_000.0] {
        let l = links();
        let gui = l.gui;
        let mut c = AudioCore::new(rate, &EngineConfig::default(), l.audio);
        let n = (0.1 * rate) as usize;
        let (mut a, mut b) = (vec![0.0f32; n], vec![0.0f32; n]);
        c.begin_block(&LiveParams::default());
        c.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut a, &mut b);
        c.end_block(n, std::time::Duration::from_millis(10));
        assert!((gui.meters().load() - 0.1).abs() < 0.01, "{rate}: 10 ms for 100 ms is 0.1, got {}", gui.meters().load());
        assert!(gui.meters().peak() > 0.0);
        let mut snap = piano_engine::VisSnapshot::default();
        let mut gui = gui;
        gui.read_vis(&mut snap);
        assert!(snap.key_pos[60 - 21] > 0.5, "{rate}: the snapshot shows the key");
    }
}
