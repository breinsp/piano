mod common;

use common::*;
use piano_engine::instrument::partial_ratio;
use piano_engine::{Engine, EngineConfig, Pedal, Quality, TableParams};

/// Default settings without key and pedal noise.
fn quiet_cfg() -> EngineConfig {
    let mut cfg = EngineConfig::default();
    cfg.live.action_noise = 0.0;
    cfg.live.pedal_noise = 0.0;
    cfg
}

/// Level in dB of the last 50 ms of a render.
fn tail_db(sig: &[f32]) -> f64 {
    rms_db(&sig[sig.len() - (0.05 * SR) as usize..])
}

/// Frequency of partial `n` of the first string of a note.
fn partial(e: &Engine, midi: u8, n: f64) -> f64 {
    let s = e.tables().strings[e.tables().notes[midi as usize - 21].first_string];
    s.f1 as f64 * partial_ratio(n, s.b as f64)
}

#[test]
fn dampers_stop_a_released_note() {
    let level = |release: bool| {
        let mut e = Engine::new(SR, &quiet_cfg());
        e.note_on(60, 0.8);
        run(&mut e, 1.0);
        if release {
            e.note_off(60, 0.5);
        }
        // One second later the soundboard's own ring (about 0.4 s at this pitch) has gone too.
        tail_db(&run(&mut e, 1.0))
    };
    let (held, released) = (level(false), level(true));
    assert!(held - released > 35.0, "held {held:.1} dB, released {released:.1} dB");
}

#[test]
fn a_released_note_dies_away_instead_of_stopping_dead() {
    // Dampers take a string's sound away at about 15 1/s (130 dB/s), in every register and band
    // (`DAMPER_SIGMA`): a few dB in the first 50 ms after the key comes up, 25 to 55 dB in 300 ms.
    for midi in [48u8, 60, 72] {
        let mut e = Engine::new(SR, &quiet_cfg());
        e.note_on(midi, 0.6);
        let before = tail_db(&run(&mut e, 0.8));
        e.note_off(midi, 0.5);
        let early = tail_db(&run(&mut e, 0.075)) - before;
        let late = tail_db(&run(&mut e, 0.250)) - before;
        assert!((-12.0..-2.0).contains(&early), "note {midi}: {early:.1} dB 25-75 ms after the release");
        assert!((-55.0..-25.0).contains(&late), "note {midi}: {late:.1} dB 275-325 ms after the release");
    }
}

/// `sig` below `cut` Hz: six one-pole low-passes in a row.
fn below(sig: &[f32], cut: f32) -> Vec<f32> {
    let a = 1.0 - (-2.0 * std::f32::consts::PI * cut / SR).exp();
    let mut z = [0.0f32; 6];
    sig.iter()
        .map(|v| {
            let mut x = *v;
            for q in z.iter_mut() {
                *q += a * (x - *q);
                x = *q;
            }
            x
        })
        .collect()
}

#[test]
fn the_strings_under_their_dampers_ring_on_with_the_board() {
    // A blow on a high key shakes the bridge, and the 200 damped strings hanging on it answer.
    // Measured this way on C6 to B6 (below 500 Hz, 200-300 ms after the blow against its first
    // 50 ms) a Steinway B stands at -9 to -14 dB, in its room. Our soundboard without those strings
    // stands at -35 to -40, in no room; with them the middle one is -31.
    let ring = |midi: u8| {
        let mut e = Engine::new(SR, &EngineConfig::default());
        e.note_on(midi, 0.6);
        let low = below(&run(&mut e, 0.3), 500.0);
        let at = |a: f32, b: f32| rms_db(&low[(a * SR) as usize..(b * SR) as usize]);
        at(0.2, 0.3) - at(0.0, 0.05)
    };
    let mut rings = [84, 88, 91, 93, 95].map(ring);
    rings.sort_by(f64::total_cmp);
    assert!((-33.0..-9.0).contains(&rings[2]), "{rings:.1?} dB");
}

#[test]
fn bass_strings_sound_between_their_partials_too() {
    // A bass string swinging sideways also pulls the bridge along its length, at the sums of its
    // partials' frequencies, most where it resonates lengthwise: 1 to 2 kHz from C2 to B2. The
    // strongest such tone against the strongest partial there, 350-900 ms after the blow, median
    // over the octave: a Steinway B at -24 dB, ours without that pull at -57, now -17.
    let mut levels: Vec<f64> = (36u8..48)
        .map(|midi| {
            let mut e = Engine::new(SR, &quiet_cfg());
            e.note_on(midi, 0.6);
            let out = run(&mut e, 0.9);
            let late = &out[(0.35 * SR) as usize..];
            let own: Vec<f64> = (1..60).map(|n| partial(&e, midi, n as f64)).collect();
            let (mut on, mut between) = (0.0f64, 0.0f64);
            for i in 0..800 {
                let f = 1000.0 + 1.25 * i as f64;
                let away = own.iter().map(|p| (p - f).abs()).fold(f64::MAX, f64::min);
                if away < 6.0 {
                    on = on.max(tone_level(late, f));
                } else if away > 12.0 {
                    between = between.max(tone_level(late, f));
                }
            }
            db(between) - db(on)
        })
        .collect();
    levels.sort_by(f64::total_cmp);
    let median = 0.5 * (levels[5] + levels[6]);
    assert!((-30.0..-10.0).contains(&median), "{median:.1} dB; all: {levels:.0?}");
}

#[test]
fn top_notes_have_no_dampers() {
    let level = |release: bool| {
        let mut e = Engine::new(SR, &quiet_cfg());
        e.note_on(100, 0.8);
        run(&mut e, 0.2);
        if release {
            e.note_off(100, 0.5);
        }
        tail_db(&run(&mut e, 0.3))
    };
    assert!((level(true) - level(false)).abs() < 0.5);
}

#[test]
fn sustain_pedal_holds_notes_until_it_comes_up() {
    let level = |pedal_up: bool| {
        let mut e = Engine::new(SR, &quiet_cfg());
        e.set_pedal(Pedal::Sustain, 1.0);
        e.note_on(60, 0.8);
        run(&mut e, 0.5);
        e.note_off(60, 0.5);
        run(&mut e, 0.5);
        if pedal_up {
            e.set_pedal(Pedal::Sustain, 0.0);
        }
        tail_db(&run(&mut e, 1.0))
    };
    let (held, damped) = (level(false), level(true));
    assert!(held - damped > 30.0, "pedal down {held:.1} dB, pedal up {damped:.1} dB");
}

#[test]
fn half_pedal_damps_partly() {
    // At 0.5 the felt half touches the strings (engagement 50 %): the note dies away about half
    // as fast as with the damper down.
    let level = |pedal: f32| {
        let mut e = Engine::new(SR, &quiet_cfg());
        e.note_on(72, 0.8);
        run(&mut e, 0.5);
        e.set_pedal(Pedal::Sustain, pedal);
        run(&mut e, 0.05);
        e.note_off(72, 0.5);
        tail_db(&run(&mut e, 0.25))
    };
    let (up, half, down) = (level(0.0), level(0.5), level(1.0));
    assert!(half > up + 6.0, "up {up:.1} dB, half {half:.1} dB");
    assert!(down > half + 6.0, "half {half:.1} dB, down {down:.1} dB");
}

#[test]
fn sostenuto_holds_only_the_latched_note() {
    let mut e = Engine::new(SR, &quiet_cfg());
    e.note_on(60, 0.8);
    run(&mut e, 0.1);
    e.set_pedal(Pedal::Sostenuto, 1.0);
    e.note_off(60, 0.5);
    e.note_on(64, 0.8);
    run(&mut e, 0.3);
    e.note_off(64, 0.5);
    let out = run(&mut e, 0.6);
    let tail = &out[out.len() - (0.3 * SR) as usize..];
    let (held, dropped) = (db(tone_level(tail, partial(&e, 60, 1.0))), db(tone_level(tail, partial(&e, 64, 1.0))));
    assert!(held > dropped + 25.0, "C4 {held:.1} dB, E4 {dropped:.1} dB");
}

#[test]
fn una_corda_is_softer() {
    let level = |una_corda: f32| {
        let mut e = Engine::new(SR, &quiet_cfg());
        e.set_pedal(Pedal::UnaCorda, una_corda);
        e.note_on(60, 0.7);
        rms_db(&run(&mut e, 0.3))
    };
    let (normal, shifted) = (level(0.0), level(1.0));
    // Two hammers instead of three carry two thirds of the energy: −1.8 dB before the softer felt.
    assert!(shifted < normal - 1.0, "normal {normal:.1} dB, una corda {shifted:.1} dB");
}

#[test]
fn a_silently_held_note_rings_in_sympathy() {
    // C3 is held without sounding; C4 is struck and released. C3's partials that
    // coincide with C4's keep ringing because C3's dampers are up.
    let level = |hold: bool| {
        let mut e = Engine::new(SR, &quiet_cfg());
        if hold {
            e.note_on(48, 0.001);
        }
        run(&mut e, 0.1);
        e.note_on(60, 0.8);
        run(&mut e, 0.3);
        e.note_off(60, 0.5);
        let out = run(&mut e, 1.0);
        let tail = &out[out.len() - (0.5 * SR) as usize..];
        db(tone_level(tail, partial(&e, 48, 2.0)).max(tone_level(tail, partial(&e, 48, 4.0))))
    };
    let (with, without) = (level(true), level(false));
    assert!(with > without + 10.0, "held {with:.1} dB, not held {without:.1} dB");
}

/// Slope in dB per second of a least-squares line through frames `a..b` of a 50 ms envelope.
fn slope(env: &[f64], a: usize, b: usize) -> f64 {
    let n = (b - a) as f64;
    let (mut st, mut sy, mut stt, mut sty) = (0.0, 0.0, 0.0, 0.0);
    for i in a..b {
        let t = 0.05 * i as f64;
        st += t;
        sy += env[i];
        stt += t * t;
        sty += t * env[i];
    }
    (n * sty - st * sy) / (n * stt - st * st)
}

#[test]
fn a_three_string_note_decays_in_two_stages() {
    let mut e = Engine::new(SR, &quiet_cfg());
    e.note_on(69, 0.8);
    let out = run(&mut e, 6.0);
    let env: Vec<f64> = out.chunks_exact((0.05 * SR) as usize).map(rms_db).collect();
    // 0.1–1.2 s against 3–6 s; each window is longer than a beat of the default unison detuning.
    let (early, late) = (slope(&env, 2, 24), slope(&env, 60, 120));
    assert!(early < 0.0 && late < 0.0, "early {early:.1} dB/s, late {late:.1} dB/s");
    assert!(early < 1.3 * late, "early {early:.1} dB/s is not steeper than late {late:.1} dB/s");

    // The broadband level bends for other reasons too (upper partials and the attack die
    // first), so the fundamental is followed on its own. Two-stage decay of one partial
    // needs unison strings or polarizations that share the bridge: the in-phase motion
    // drives it hard and dies fast, the rest drives it weakly and lingers. Measured
    // −42 dB/s early against −0.3 dB/s late: the aftersound loses so little that a slow beat
    // of the unisons outweighs its decay in the 3–6 s window. A single-string bass note gives
    // a ratio of 1.0–1.1.
    let frame = (0.05 * SR) as usize;
    let fundamental = |e: &Engine, out: &[f32]| -> Vec<f64> {
        let f1 = partial(e, 69, 1.0);
        out.chunks_exact(frame).map(|c| db(tone_level(c, f1))).collect()
    };
    let fund = fundamental(&e, &out);
    let (f_early, f_late) = (slope(&fund, 2, 24), slope(&fund, 60, 120));
    assert!(
        f_early < 0.0 && f_early < 3.0 * f_late,
        "fundamental: early {f_early:.1} dB/s, late {f_late:.1} dB/s"
    );

    // Control: one polarization (Eco, which at A4 changes nothing else) and identical
    // unison strings. The hammer then moves all three strings in phase, only the fast
    // in-phase motion exists, and the fundamental falls as one exponential. The bend is
    // the early slope over the slope at 2.0–3.0 s, a window after the in-phase stage in
    // which the control (−91 dB at 3 s) still lies far above its numerical floor. With the
    // mechanism the two stages cancel in a dip at 1.4 s (−54 dB against −17 dB at the strike)
    // and the aftersound peaks out of it at 2.6 s, so its late slope is read at 3.0–6.0 s
    // (−5.2 dB/s, a bend of 4.5; the control bends by 1.01).
    let mut cfg = quiet_cfg();
    cfg.tables = TableParams { unison_cents: 0.0, quality: Quality::Eco, ..TableParams::default() };
    let mut plain = Engine::new(SR, &cfg);
    plain.note_on(69, 0.8);
    let plain_out = run(&mut plain, 3.0);
    let plain_fund = fundamental(&plain, &plain_out);
    let bend = |env: &[f64], late: (usize, usize)| slope(env, 2, 24) / slope(env, late.0, late.1);
    let (with, without) = (bend(&fund, (60, 120)), bend(&plain_fund, (40, 60)));
    assert!(without < 1.3, "without coupled unisons the fundamental bends by {without:.2}");
    assert!(with > 2.0, "with coupled unisons the fundamental bends only by {with:.2}");
}

#[test]
fn the_aftersound_decays_at_the_strings_own_rate_plus_what_the_rocking_bridge_takes() {
    // The aftersound is the motion that hardly moves the bridge up and down. With identical
    // unisons (no beats to blur the slope) the hammer moves the three strings' first planes
    // in phase, and that motion dies with the attack. What is left lives in the second planes,
    // which push the bridge across the strings (Weinreich, Sci. Am. 1979: the horizontal
    // polarisation decays much more slowly and is heard as the aftersound). There the bridge
    // gives way only by rocking: one string's loss through it is σh = 2·f1·Z0·Re Yh, with
    // Re Yh the asset's conductance across the strings at A4's bridge point (`psi_h`) and
    // Z0 = 4·m·f1 the string's wave impedance. The strings' tilts differ, so the hammer feeds
    // the three second planes unequally: partly their in-phase motion, which loses 3·σh, and
    // partly combinations that load the bridge not at all. So the aftersound dies at least at
    // the string's own rate and at most 3·σh faster. For A4's fundamental the string's own rate
    // is (see `instrument.rs`): air 0.095 + floor 0.242 + internal friction 0.0002 = 0.34 1/s,
    // 2.9 dB/s; measured 4.45 dB/s with σh 0.094 1/s, whose 3·σh would add at most 2.5 dB/s.
    // That σh is a tenth of one string's loss up and down (0.83 1/s), under the quarter Capleton
    // takes for whole decay rates (JASA 115, 2004), as a share of the bridge's loss alone must be.
    let mut cfg = quiet_cfg();
    cfg.tables.unison_cents = 0.0;
    let mut e = Engine::new(SR, &cfg);
    e.note_on(69, 0.8);
    let out = run(&mut e, 8.0);
    let f1 = partial(&e, 69, 1.0);
    let env: Vec<f64> = out.chunks_exact((0.05 * SR) as usize).map(|c| db(tone_level(c, f1))).collect();
    // 4–8 s: the in-phase motion (about −50 dB/s) is long gone.
    let late = -slope(&env, 80, 160);
    let t = e.tables();
    let plane = t.planes[t.strings[t.notes[48].first_string].planes[0]];
    let table = -(t.rho0[plane.off] as f64).ln() / (2.0 / SR as f64) * 20.0 * std::f64::consts::LOG10_E;
    let to_db = 20.0 * std::f64::consts::LOG10_E;
    let own = 0.337 * to_db;
    // One string's loss through the rocking bridge.
    let (a, b, wa, wb) = piano_engine::geometry::key_nodes(48);
    let board = e.board_data();
    let w = 2.0 * std::f64::consts::PI * f1;
    let re_y: f64 = (0..board.n_modes())
        .map(|m| {
            let psi = (wa * board.psi_h[m][a] + wb * board.psi_h[m][b]) as f64;
            let wm = 2.0 * std::f64::consts::PI * board.freq[m] as f64;
            let (re, im) = (wm * wm - w * w, 2.0 * board.sigma[m] as f64 * w);
            w * im * psi * psi / (re * re + im * im)
        })
        .sum();
    let sigma_h = 2.0 * f1 * 4.0 * plane.mass as f64 * f1 * re_y;
    assert!(sigma_h > 0.0 && sigma_h < 0.25 * 0.83, "σh {sigma_h:.3} 1/s");
    let (lo, hi) = (own.min(table), own.max(table) + 3.0 * sigma_h * to_db);
    assert!(late > 0.97 * lo && late < 1.03 * hi, "late {late:.2} dB/s, bounds {lo:.2} to {hi:.2} dB/s (σh {sigma_h:.3} 1/s)");
}

#[test]
fn detuned_unisons_beat() {
    // Total upward movement of the fundamental's level: zero for a smooth decay.
    let rise = |unison_cents: f32| {
        let mut cfg = quiet_cfg();
        cfg.tables = TableParams { unison_cents, quality: Quality::Eco, ..TableParams::default() };
        let mut e = Engine::new(SR, &cfg);
        e.note_on(69, 0.8);
        let out = run(&mut e, 4.0);
        let f1 = partial(&e, 69, 1.0);
        let env: Vec<f64> = out[SR as usize..].chunks_exact((0.05 * SR) as usize).map(|c| db(tone_level(c, f1))).collect();
        // Tuned alike the strings are gone within two seconds; what the other strings leave at the
        // pitch then, 60 dB down and more, moves up and down too.
        env.windows(2).filter(|p| p[1] > env[0] - 50.0).map(|p| (p[1] - p[0]).max(0.0)).sum::<f64>()
    };
    let (tuned, detuned) = (rise(0.0), rise(8.0));
    assert!(detuned > tuned + 3.0, "tuned rises {tuned:.2} dB, detuned {detuned:.2} dB");
}

#[test]
fn loud_notes_glide_down_in_pitch() {
    let glide = |tension_scale: f32| {
        let mut cfg = quiet_cfg();
        cfg.tables = TableParams { tension_scale, unison_cents: 0.0, quality: Quality::Eco, ..TableParams::default() };
        let mut e = Engine::new(SR, &cfg);
        e.note_on(45, 0.9);
        let out = run(&mut e, 4.5);
        let f1 = partial(&e, 45, 1.0);
        let early = peak_freq(&out[2400..(1.5 * SR) as usize], f1);
        let late = peak_freq(&out[(3.0 * SR) as usize..], f1);
        cents(early, late)
    };
    // Four times the physical tension modulation, so the glide stands clear of the measurement error.
    let (linear, stretched) = (glide(0.0), glide(4.0));
    assert!(linear.abs() < 0.3, "linear strings moved {linear:.2} cents");
    assert!(stretched > 0.5, "pitch fell only {stretched:.2} cents");
}

#[test]
fn ultra_quality_with_everything_ringing_stays_stable() {
    let mut cfg = EngineConfig::default();
    cfg.tables.quality = Quality::Ultra;
    let mut e = Engine::new(SR, &cfg);
    e.set_pedal(Pedal::Sustain, 1.0);
    for midi in [28u8, 36, 43, 52, 60, 64, 67, 76, 88, 100] {
        e.note_on(midi, 1.0);
        run(&mut e, 0.05);
    }
    let out = run(&mut e, 1.0);
    assert!(out.iter().all(|v| v.is_finite()));
    assert!(e.active_strings() > 200);
    let before = e.energy();
    run(&mut e, 0.5);
    assert!(e.energy() < before, "energy must fall while nothing is struck");
}
