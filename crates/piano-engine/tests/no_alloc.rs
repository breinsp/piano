//! `process` and the event calls must not allocate. This file is its own test
//! binary because it replaces the global allocator.

use assert_no_alloc::assert_no_alloc;
// The crate's default `disable_release` feature removes `AllocDisabler` without debug assertions.
#[cfg(debug_assertions)]
use assert_no_alloc::AllocDisabler;
use piano_engine::{Engine, EngineConfig, LiveParams, Pedal, TableParams, Tables, VisSnapshot};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

#[test]
// Without debug assertions the guard is not installed, so a release run must not report a pass.
#[cfg_attr(not(debug_assertions), ignore = "the allocation guard is only installed with debug assertions on")]
fn audio_thread_calls_do_not_allocate() {
    let mut e = Engine::new(48_000.0, &EngineConfig::default());
    let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
    let mut vis = VisSnapshot::default();
    let live = LiveParams { mic_levels: [0.3, 1.0, 0.2], stereo_width: 0.8, ..LiveParams::default() };
    // Tables are built off the audio thread and swapped in on it. The old ones
    // come back out so that they are freed off the audio thread as well.
    let retuned = Box::new(Tables::build(e.instrument(), e.board_data(), 48_000.0, &TableParams { a4: 443.0, ..TableParams::default() }));
    let mut old = None;
    assert_no_alloc(|| {
        e.set_pedal(Pedal::Sustain, 1.0);
        for midi in [36u8, 60, 64, 67, 96] {
            e.note_on(midi, 0.8);
        }
        for _ in 0..40 {
            e.process(&mut l, &mut r);
        }
        old = Some(e.swap_tables(retuned));
        e.set_live_params(&live);
        e.set_pedal(Pedal::UnaCorda, 1.0);
        e.set_pedal(Pedal::Sostenuto, 1.0);
        e.note_on(48, 0.5);
        for midi in [36u8, 60, 64, 67, 96, 48] {
            e.note_off(midi, 0.5);
        }
        e.set_pedal(Pedal::Sustain, 0.0);
        for _ in 0..40 {
            e.process(&mut l, &mut r);
        }
        e.write_vis(&mut vis);
        e.reset();
    });
    assert_eq!(old.unwrap().params.a4, 440.0);
    assert_eq!(e.tables().params.a4, 443.0);
    assert!(vis.pedals[1] == 1.0);
}
