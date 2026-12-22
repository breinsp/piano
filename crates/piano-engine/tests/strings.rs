mod common;

use common::*;
use piano_engine::instrument::partial_ratio;
use piano_engine::{EngineConfig, Pedal, Quality, SoundboardData, TableParams};

/// Linear strings, no unison detuning, no mechanical noise.
fn linear_cfg(quality: Quality) -> EngineConfig {
    let mut cfg = EngineConfig::default();
    cfg.tables = TableParams { quality, unison_cents: 0.0, tension_scale: 0.0, ..TableParams::default() };
    cfg.live.action_noise = 0.0;
    cfg.live.pedal_noise = 0.0;
    cfg
}

fn undamped_cfg() -> EngineConfig {
    let mut cfg = linear_cfg(Quality::Standard);
    cfg.tables.unison_cents = 1.0;
    cfg.tables.string_decay = f32::INFINITY;
    cfg.tables.board_damping = 0.0;
    cfg
}

#[test]
fn isolated_string_partials_are_within_one_cent() {
    for midi in [33u8, 57, 81] {
        let mut e = engine_with(SoundboardData::rigid(), &linear_cfg(Quality::Eco));
        e.note_on(midi, 0.7);
        let sig = run_probe(&mut e, midi, 4.0);
        let sig = &sig[2400..]; // skip the hammer contact
        let s = e.tables().strings[e.tables().notes[midi as usize - 21].first_string];
        for n in [1.0, 2.0, 3.0, 5.0, 8.0] {
            let expected = s.f1 as f64 * partial_ratio(n, s.b as f64);
            let found = peak_freq(sig, expected);
            assert!(cents(found, expected).abs() < 1.0, "midi {midi} partial {n}: {found} vs {expected}");
        }
    }
}

#[test]
fn coupled_system_without_damping_conserves_energy() {
    let mut e = engine_with(SoundboardData::synthetic(96, 9), &undamped_cfg());
    // The dampers off: a string under its damper takes energy from the bridge and loses it.
    e.set_pedal(Pedal::Sustain, 1.0);
    e.note_on(48, 0.8);
    e.note_on(67, 0.6);
    let first = run(&mut e, 0.2);
    // The board only sounds if the strings drive it (measured -115.4 dB; a rigid bridge gives -600 dB).
    let level = rms_db(&first);
    assert!(level > -145.0, "board is silent: {level} dB");
    assert_eq!(e.hammers_active(), 0);
    let e0 = e.energy();
    assert!(e0 > 1.0e-4, "{e0}");
    // Ten seconds, checked every 100 ms.
    let mut last = vec![];
    for i in 0..100 {
        last = run(&mut e, 0.1);
        let e1 = e.energy();
        // Measured maximum drift 1.4e-5.
        assert!((e1 / e0 - 1.0).abs() < 1.0e-3, "after {:.1} s: {e1} vs {e0}", 0.1 * (i + 1) as f32);
    }
    // The board keeps feeding the strings and radiating (measured -115.1 dB).
    let level = rms_db(&last);
    assert!(level > -145.0, "coupled system stopped radiating: {level} dB");
}

#[test]
fn energy_is_conserved_with_every_string_ringing() {
    let mut e = engine_with(SoundboardData::synthetic(96, 9), &undamped_cfg());
    e.set_pedal(Pedal::Sustain, 1.0);
    run(&mut e, 0.05);
    e.note_on(40, 0.9);
    run(&mut e, 0.5);
    assert!(e.active_strings() > 200, "{} strings awake", e.active_strings());
    assert_eq!(e.hammers_active(), 0);
    let e0 = e.energy();
    for _ in 0..5 {
        run(&mut e, 0.1);
        let e1 = e.energy();
        // Measured maximum drift 1.4e-6.
        assert!((e1 / e0 - 1.0).abs() < 1.0e-4, "{e1} vs {e0}");
    }
}

#[test]
fn energy_never_increases_with_damping() {
    let mut cfg = linear_cfg(Quality::Standard);
    cfg.tables.unison_cents = 1.0;
    let mut e = engine_with(SoundboardData::synthetic(96, 9), &cfg);
    e.set_pedal(Pedal::Sustain, 1.0);
    e.note_on(48, 0.8);
    run(&mut e, 0.6);
    let mut last = e.energy();
    let init = last;
    assert!(last > 0.0);
    for _ in 0..40 {
        run(&mut e, 0.05);
        let now = e.energy();
        assert!(now <= last * (1.0 + 1.0e-6), "{now} > {last}");
        last = now;
    }
    // Measured final/initial ratio 0.125 after 2 s of damped decay.
    assert!(last < 0.25 * init, "damping did nothing: {} of the initial energy", last / init);
}
