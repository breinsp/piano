//! The audio-thread side of the plugin must not allocate. Own test binary: it replaces the allocator.

use assert_no_alloc::assert_no_alloc;
#[cfg(debug_assertions)]
use assert_no_alloc::AllocDisabler;
use piano_engine::{EngineConfig, LiveParams, Pedal, TableParams};
use piano_plugin::core::{AudioCore, CoreEvent, Overflow};
use piano_plugin::links::links;

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

#[test]
#[cfg_attr(not(debug_assertions), ignore = "the allocation guard is only installed with debug assertions on")]
fn the_audio_core_does_not_allocate() {
    let l = links();
    let (mut gui, mut rb) = (l.gui, l.rebuild);
    let mut c = AudioCore::new(48_000.0, &EngineConfig::default(), l.audio);
    rb.set_parts(c.parts());
    let retuned = TableParams { a4: 443.0, ..TableParams::default() };
    let req = c.tables_to_request(&retuned).expect("a request");
    assert_eq!(req.params, retuned);
    rb.rebuild(req);
    gui.send(CoreEvent::NoteOn { note: 72, velocity: 0.6 });
    let (mut left, mut right) = (vec![0.0f32; 512], vec![0.0f32; 512]);
    let events = [
        (0u32, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 }),
        (10, CoreEvent::NoteOn { note: 36, velocity: 0.8 }),
        (200, CoreEvent::NoteOn { note: 60, velocity: 0.8 }),
        (400, CoreEvent::NoteOff { note: 36, velocity: 0.5 }),
    ];
    let mut overflow = Overflow::default();
    let live = LiveParams { mic_levels: [0.3, 1.0, 0.2], ..LiveParams::default() };
    let mut frees = 0;
    c.set_room(1.0);
    assert_no_alloc(|| {
        for block in 0..40 {
            c.begin_block(&live);
            let _ = c.tables_to_request(&retuned);
            if block == 1 {
                overflow.push(CoreEvent::NoteOff { note: 60, velocity: 0.4 });
                overflow.push(CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.0 });
            }
            c.render(if block == 0 { &events } else { &[] }, &mut left, &mut right);
            c.apply_overflow(&mut overflow);
            if c.free_task_due() {
                frees += 1;
            }
            c.end_block(512, std::time::Duration::from_micros(500));
        }
        // A zero-sample block, as hosts send to flush parameters.
        c.begin_block(&live);
        c.render(&[], &mut [], &mut []);
        c.end_block(0, std::time::Duration::from_micros(10));
    });
    assert_eq!(c.table_params(), retuned);
    assert!(frees > 0, "the swapped-out tables were offered for freeing");
    // The blocks went into the editor's tap inside the guarded section.
    assert_eq!(gui.drain_tap(|_| {}), 40 * 512);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "the allocation guard is only installed with debug assertions on")]
fn the_audio_core_does_not_allocate_at_192_khz() {
    let l = links();
    let mut gui = l.gui;
    let mut c = AudioCore::new(192_000.0, &EngineConfig::default(), l.audio);
    assert_eq!(c.rate_factor(), 4);
    gui.send(CoreEvent::NoteOn { note: 72, velocity: 0.6 });
    let mut left = vec![0.0f32; 8192];
    let mut right = vec![0.0f32; 8192];
    let events = [
        (0u32, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 }),
        (10, CoreEvent::NoteOn { note: 36, velocity: 0.8 }),
        (201, CoreEvent::NoteOn { note: 60, velocity: 0.8 }),
        (403, CoreEvent::NoteOff { note: 36, velocity: 0.5 }),
        (405, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.4 }),
    ];
    // Loud enough for the limiter to work.
    let live = LiveParams { volume: 8.0, ..LiveParams::default() };
    c.set_room(1.5);
    // Block lengths that are not multiples of the factor, and one longer than the engine chunk.
    let blocks = [512usize, 1, 3, 127, 4224, 8192, 7];
    assert_no_alloc(|| {
        for (b, n) in blocks.iter().cycle().take(60).enumerate() {
            c.begin_block(&live);
            let ev: &[(u32, CoreEvent)] = if b == 0 { &events } else { &[] };
            c.render(ev, &mut left[..*n], &mut right[..*n]);
            let _ = c.free_task_due();
            c.end_block(*n, std::time::Duration::from_micros(500));
        }
        c.reset();
    });
    assert!(left.iter().any(|v| *v != 0.0) || right.iter().any(|v| *v != 0.0));
    // Nobody read the tap: it filled up and the rest was dropped without allocating.
    assert_eq!(gui.drain_tap(|_| {}), piano_plugin::links::TAP_SAMPLES);
}
