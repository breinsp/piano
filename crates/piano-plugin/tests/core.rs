use piano_engine::{EngineConfig, LiveParams, Pedal, Quality, TableParams, VisSnapshot};
use piano_plugin::core::{cc_event, AudioCore, CoreEvent, Overflow, REQUEST_DEADLINE_SECONDS};
use piano_plugin::links::links;

const RATE: f32 = 48_000.0;

fn core() -> (AudioCore, piano_plugin::links::GuiLinks, piano_plugin::links::RebuildLinks) {
    let l = links();
    let c = AudioCore::new(RATE, &EngineConfig::default(), l.audio);
    let mut rebuild = l.rebuild;
    rebuild.set_parts(c.parts());
    (c, l.gui, rebuild)
}

fn first_sound(x: &[f32]) -> Option<usize> {
    x.iter().position(|v| v.abs() > 1.0e-9)
}

/// One block of `n` samples with no host events.
fn idle_block(c: &mut AudioCore, n: usize) {
    let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
    c.begin_block(&LiveParams::default());
    c.render(&[], &mut l, &mut r);
}

#[test]
fn midi_controllers_map_to_the_three_pedals() {
    assert_eq!(cc_event(64, 0.5), Some(CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.5 }));
    assert_eq!(cc_event(66, 1.0), Some(CoreEvent::Pedal { pedal: Pedal::Sostenuto, value: 1.0 }));
    assert_eq!(cc_event(67, 0.0), Some(CoreEvent::Pedal { pedal: Pedal::UnaCorda, value: 0.0 }));
    assert_eq!(cc_event(1, 0.7), None);
}

#[test]
fn a_note_sounds_from_its_own_sample_and_not_before() {
    let (mut c, _gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 2048], vec![0.0f32; 2048]);
    c.begin_block(&LiveParams::default());
    c.render(&[(700, CoreEvent::NoteOn { note: 60, velocity: 0.8 })], &mut l, &mut r);
    let at = first_sound(&l).expect("the note must sound") - c.latency_samples() as usize;
    assert!(at >= 700, "sound at {at}, before the event at 700");
    assert!(at < 700 + 96, "sound at {at}, more than 2 ms after the event");
}

/// Level of `x`, dB.
fn level_db(x: &[f32]) -> f64 {
    10.0 * (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).log10()
}

/// Two seconds of C4, struck at the start and let go after a tenth of a second, at room level
/// `room`; and the same core for more.
fn short_note(rate: f32, room: f32) -> (AudioCore, Vec<f32>) {
    let mut c = AudioCore::new(rate, &EngineConfig::default(), links().audio);
    let n = (0.1 * rate) as usize;
    let (mut l, mut r) = (vec![0.0f32; 20 * n], vec![0.0f32; 20 * n]);
    c.set_room(room);
    for (b, (l, r)) in l.chunks_mut(n).zip(r.chunks_mut(n)).enumerate() {
        let e = match b {
            0 => &[(0, CoreEvent::NoteOn { note: 72, velocity: 0.5 })][..],
            1 => &[(0, CoreEvent::NoteOff { note: 72, velocity: 0.9 })][..],
            _ => &[][..],
        };
        c.begin_block(&LiveParams::default());
        c.render(e, l, r);
    }
    (c, l)
}

#[test]
fn the_room_rings_on_after_a_short_note_at_every_rate_and_only_when_it_is_on() {
    for rate in [48_000.0f32, 96_000.0] {
        let (dry_core, dry) = short_note(rate, 0.0);
        let (_, never_set) = {
            let mut c = AudioCore::new(rate, &EngineConfig::default(), links().audio);
            let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
            c.begin_block(&LiveParams::default());
            c.render(&[(0, CoreEvent::NoteOn { note: 72, velocity: 0.5 })], &mut l, &mut r);
            (c, l)
        };
        assert_eq!(dry[..4800], never_set[..], "{rate}: a new core has no room of its own");
        let (_, wet) = short_note(rate, 1.0);
        let at = |x: &[f32], s: f32| level_db(&x[(s * rate) as usize..((s + 0.1) * rate) as usize]);
        // While the note sounds the room adds little; half a second after it, it is what is left.
        let (early, late) = (at(&wet, 0.02) - at(&dry, 0.02), at(&wet, 0.5) - at(&dry, 0.5));
        println!("{rate}: the room adds {early:.1} dB while the note sounds, {late:.1} dB half a second later");
        assert!(early.abs() < 2.0, "{rate}: {early} dB");
        assert!(late > 6.0, "{rate}: {late} dB");
        assert_eq!(dry_core.latency_samples(), short_note(rate, 1.0).0.latency_samples(), "the room does not delay the piano");
    }
}

#[test]
fn a_reset_silences_the_room_and_the_limiter_too() {
    for rate in [48_000.0f32, 96_000.0] {
        let (mut c, _) = short_note(rate, 1.0);
        let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
        c.begin_block(&LiveParams::default());
        c.render(&[(4790, CoreEvent::NoteOn { note: 60, velocity: 1.0 })], &mut l, &mut r);
        c.reset();
        c.begin_block(&LiveParams::default());
        c.render(&[], &mut l, &mut r);
        assert!(l.iter().chain(&r).all(|v| *v == 0.0), "{rate}: sound after a reset");
    }
}

#[test]
fn the_loudest_chords_stay_under_full_scale() {
    for rate in [48_000.0f32, 96_000.0] {
        for notes in [&[72u8, 76, 79, 84, 88][..], &[24, 28, 31, 36, 40]] {
            let (mut c, mut dry) = (AudioCore::new(rate, &EngineConfig::default(), links().audio), piano_engine::Engine::new(48_000.0, &EngineConfig::default()));
            c.set_room(1.0);
            let events: Vec<(u32, CoreEvent)> = notes.iter().map(|n| (0, CoreEvent::NoteOn { note: *n, velocity: 1.0 })).collect();
            notes.iter().for_each(|n| dry.note_on(*n, 1.0));
            let n = (0.4 * rate) as usize;
            let peak = |l: &[f32], r: &[f32]| l.iter().chain(r).fold(0.0f32, |m, v| m.max(v.abs()));
            let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
            dry.process(&mut l[..19_200], &mut r[..19_200]);
            let before = peak(&l[..19_200], &r[..19_200]);
            c.begin_block(&LiveParams::default());
            c.render(&events, &mut l, &mut r);
            let after = peak(&l, &r);
            println!("{rate}, {notes:?}: peak {before:.2} at the engine, {after:.3} at the output");
            assert!(before > 1.0, "{rate}, {notes:?}: this chord would not have clipped, peak {before}");
            assert!(after <= piano_engine::limiter::CEILING * 1.0001 && after > 0.7, "{rate}, {notes:?}: peak {after}");
        }
    }
}

#[test]
fn an_event_at_the_end_of_the_block_is_not_lost() {
    let (mut c, _gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    c.begin_block(&LiveParams::default());
    c.render(&[(256, CoreEvent::NoteOn { note: 60, velocity: 0.8 })], &mut l, &mut r);
    assert_eq!(first_sound(&l), None);
    c.begin_block(&LiveParams::default());
    c.render(&[], &mut l, &mut r);
    assert!(first_sound(&l).is_some());
}

/// Pins the combined behaviour of the plugin's range guard and the engine, which ignores
/// notes outside 21..=108 as well; neither on its own is observable from here.
#[test]
fn notes_outside_the_keyboard_are_ignored() {
    let (mut c, gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 1024], vec![0.0f32; 1024]);
    c.begin_block(&LiveParams::default());
    c.render(&[(0, CoreEvent::NoteOn { note: 20, velocity: 0.8 }), (0, CoreEvent::NoteOn { note: 109, velocity: 0.8 })], &mut l, &mut r);
    c.end_block(1024, std::time::Duration::from_micros(100));
    assert_eq!(first_sound(&l), None);
    assert_eq!(gui.meters().strings_awake(), 0, "no string was woken");
}

#[test]
fn gui_events_are_played_at_the_start_of_the_next_block() {
    let (mut c, mut gui, _rb) = core();
    assert!(gui.send(CoreEvent::NoteOn { note: 64, velocity: 0.7 }));
    let (mut l, mut r) = (vec![0.0f32; 1024], vec![0.0f32; 1024]);
    c.begin_block(&LiveParams::default());
    c.render(&[], &mut l, &mut r);
    let at = first_sound(&l).expect("the clicked key must sound") - c.latency_samples() as usize;
    assert!(at < 96);
}

#[test]
fn the_snapshot_and_the_meters_reach_the_gui() {
    let (mut c, mut gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
    c.begin_block(&LiveParams::default());
    c.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut l, &mut r);
    c.end_block(4800, std::time::Duration::from_millis(10));
    let mut snap = VisSnapshot::default();
    gui.read_vis(&mut snap);
    assert!(snap.key_pos[60 - 21] > 0.5, "key 60 is held");
    let m = gui.meters();
    assert!(m.peak() > 0.0);
    assert!(m.strings_awake() >= 3);
    assert!((m.load() - 0.1).abs() < 0.02, "10 ms for 100 ms of audio is a load of 0.1, got {}", m.load());
}

#[test]
fn an_empty_block_does_not_touch_the_meters() {
    let (mut c, gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
    c.begin_block(&LiveParams::default());
    c.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut l, &mut r);
    c.end_block(4800, std::time::Duration::from_millis(10));
    let (peak, load) = (gui.meters().peak(), gui.meters().load());
    // Hosts call process with no samples to flush parameter changes.
    c.begin_block(&LiveParams::default());
    c.render(&[], &mut [], &mut []);
    c.end_block(0, std::time::Duration::from_micros(50));
    assert_eq!(gui.meters().peak(), peak);
    assert_eq!(gui.meters().load(), load);
}

#[test]
fn releases_that_overflow_the_event_buffer_are_kept() {
    let (mut c, mut gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
    c.begin_block(&LiveParams::default());
    c.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut l, &mut r);
    c.end_block(4800, std::time::Duration::from_millis(1));
    let mut overflow = Overflow::default();
    overflow.push(CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.3 });
    overflow.push(CoreEvent::NoteOff { note: 60, velocity: 0.5 });
    overflow.push(CoreEvent::NoteOn { note: 72, velocity: 0.9 });
    overflow.push(CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 });
    assert!(!overflow.is_empty());
    c.begin_block(&LiveParams::default());
    c.render(&[], &mut l, &mut r);
    c.apply_overflow(&mut overflow);
    assert!(overflow.is_empty(), "applying empties it");
    for _ in 0..2 {
        c.begin_block(&LiveParams::default());
        c.render(&[], &mut l, &mut r);
    }
    c.end_block(4800, std::time::Duration::from_millis(1));
    let mut snap = VisSnapshot::default();
    gui.read_vis(&mut snap);
    assert!(snap.key_pos[60 - 21] < 0.5, "the overflowing note-off released key 60");
    assert!(snap.key_pos[72 - 21] < 0.5, "an overflowing note-on is dropped");
    assert!(snap.pedals[0] > 0.9, "the last sustain value counts, got {}", snap.pedals[0]);
}

#[test]
fn changed_table_parameters_are_requested_once_and_swapped_in() {
    let (mut c, _gui, mut rb) = core();
    let wanted = TableParams { a4: 442.0, ..TableParams::default() };
    assert_eq!(c.tables_to_request(&TableParams::default()), None, "nothing to do when they match");
    let req = c.tables_to_request(&wanted).expect("a request");
    assert_eq!(req.params, wanted);
    assert_eq!(c.tables_to_request(&wanted), None, "no second request while one is under way");
    rb.rebuild(req);
    idle_block(&mut c, 64);
    assert_eq!(c.table_params(), wanted);
    assert_eq!(c.tables_to_request(&wanted), None);
    assert!(c.wants_free(), "the old tables wait to be freed");
    assert_eq!(rb.drop_old_tables(), 1, "the old tables come back to be freed off the audio thread");
    assert!(!c.wants_free(), "nothing left to free");
}

#[test]
fn tables_the_engine_refuses_are_not_asked_for_again() {
    let (mut c, _gui, mut rb) = core();
    // The background task still holds the parts of another sample rate.
    let mut parts = c.parts();
    parts.sample_rate = 44_100.0;
    rb.set_parts(parts);
    let wanted = TableParams { a4: 442.0, ..TableParams::default() };
    let req = c.tables_to_request(&wanted).expect("a request");
    assert_eq!(req.params, wanted);
    rb.rebuild(req);
    idle_block(&mut c, 64);
    assert_eq!(c.table_params(), TableParams::default(), "tables for 44.1 kHz do not fit a 48 kHz engine");
    assert_eq!(c.refused(), Some(wanted));
    assert_eq!(c.tables_to_request(&wanted), None, "asking again every block would never end");
    let other = TableParams { a4: 441.0, ..TableParams::default() };
    assert_eq!(c.tables_to_request(&other).map(|r| r.params), Some(other), "other parameters may be tried");
}

#[test]
fn a_change_of_quality_is_swapped_in_too() {
    let (mut c, _gui, mut rb) = core();
    let wanted = TableParams { quality: Quality::Eco, ..TableParams::default() };
    let req = c.tables_to_request(&wanted).expect("a request");
    rb.rebuild(req);
    idle_block(&mut c, 64);
    assert_eq!(c.table_params().quality, Quality::Eco);
}

#[test]
fn a_skipped_build_is_asked_for_again() {
    let l = links();
    let mut c = AudioCore::new(RATE, &EngineConfig::default(), l.audio);
    // No parts were ever given to the background side, so it cannot build.
    let mut rb = l.rebuild;
    let wanted = TableParams { a4: 442.0, ..TableParams::default() };
    let req = c.tables_to_request(&wanted).expect("a request");
    rb.rebuild(req);
    idle_block(&mut c, 64);
    assert_eq!(c.table_params(), TableParams::default());
    assert_eq!(c.refused(), None, "a skipped build is no refusal");
    let again = c.tables_to_request(&wanted).expect("asked again");
    assert_ne!(again, req, "a new request");
    rb.set_parts(c.parts());
    rb.rebuild(again);
    idle_block(&mut c, 64);
    assert_eq!(c.table_params(), wanted);
}

#[test]
fn an_unanswered_request_is_given_up_after_the_deadline() {
    let (mut c, _gui, _rb) = core();
    let wanted = TableParams { a4: 442.0, ..TableParams::default() };
    let first = c.tables_to_request(&wanted).expect("a request");
    // The request is lost: nobody builds it.
    let deadline = (REQUEST_DEADLINE_SECONDS * RATE) as usize;
    let block = 4800;
    let mut waited = 0;
    while waited + block < deadline {
        idle_block(&mut c, block);
        waited += block;
        assert_eq!(c.tables_to_request(&wanted), None, "asked again after {waited} samples, before the deadline");
    }
    idle_block(&mut c, block);
    let second = c.tables_to_request(&wanted).expect("asked again after the deadline");
    assert_eq!(second.params, wanted);
    assert_ne!(second, first);
}

#[test]
fn tables_of_a_previous_engine_are_handed_back_untouched() {
    let l = links();
    let mut rb = l.rebuild;
    let a = AudioCore::new(RATE, &EngineConfig::default(), l.audio);
    let mut a = a;
    rb.set_parts(a.parts());
    let p1 = TableParams { a4: 442.0, ..TableParams::default() };
    let req_a = a.tables_to_request(&p1).expect("a request on A");
    // The host re-initialises at another rate while A's build is queued.
    let mut b = AudioCore::new(44_100.0, &EngineConfig::default(), a.into_links());
    // The build for A runs before the background side learns about B.
    rb.rebuild(req_a);
    rb.set_parts(b.parts());
    let p2 = TableParams { a4: 441.0, ..TableParams::default() };
    let req_b = b.tables_to_request(&p2).expect("a request on B");
    idle_block(&mut b, 64);
    assert_eq!(b.table_params(), TableParams::default(), "A's tables are not swapped into B");
    assert_eq!(b.refused(), None, "nothing is marked refused");
    assert_eq!(b.tables_to_request(&p2), None, "B's own request is still under way");
    assert!(b.wants_free());
    assert_eq!(rb.drop_old_tables(), 1, "A's stale tables come back through the old-tables queue");
    rb.rebuild(req_b);
    idle_block(&mut b, 64);
    assert_eq!(b.table_params(), p2, "B ends on its own parameters");
    assert_eq!(b.refused(), None);
}

#[test]
fn tables_of_a_previous_engine_are_not_swapped_in_even_when_they_fit() {
    let l = links();
    let mut rb = l.rebuild;
    let mut a = AudioCore::new(RATE, &EngineConfig::default(), l.audio);
    rb.set_parts(a.parts());
    let p1 = TableParams { a4: 442.0, ..TableParams::default() };
    let req_a = a.tables_to_request(&p1).expect("a request on A");
    rb.rebuild(req_a);
    // A new engine at the same rate: A's tables would fit, but B never asked for them.
    let mut b = AudioCore::new(RATE, &EngineConfig::default(), a.into_links());
    rb.set_parts(b.parts());
    idle_block(&mut b, 64);
    assert_eq!(b.table_params(), TableParams::default());
    assert_eq!(rb.drop_old_tables(), 1, "A's tables go straight back");
}

#[test]
fn freeing_is_asked_for_until_it_has_happened() {
    let (mut c, _gui, mut rb) = core();
    let wanted = TableParams { a4: 442.0, ..TableParams::default() };
    rb.rebuild(c.tables_to_request(&wanted).expect("a request"));
    idle_block(&mut c, 64);
    // A dropped free task must be retried: the flag holds until the tables are gone.
    for _ in 0..3 {
        assert!(c.wants_free());
        idle_block(&mut c, 64);
    }
    assert_eq!(rb.drop_old_tables(), 1);
    assert!(!c.wants_free());
}

/// Pins the combined behaviour with the engine; the order itself is pinned by the test below.
#[test]
fn a_note_released_in_the_overflow_after_the_pedal_went_down_still_rings() {
    let (mut c, mut gui, _rb) = core();
    let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
    c.begin_block(&LiveParams::default());
    c.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut l, &mut r);
    let mut overflow = Overflow::default();
    overflow.push(CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 });
    overflow.push(CoreEvent::NoteOff { note: 60, velocity: 0.5 });
    c.apply_overflow(&mut overflow);
    for _ in 0..3 {
        c.begin_block(&LiveParams::default());
        c.render(&[], &mut l, &mut r);
    }
    c.end_block(4800, std::time::Duration::from_millis(1));
    let mut snap = VisSnapshot::default();
    gui.read_vis(&mut snap);
    assert!(snap.key_pos[60 - 21] < 0.5, "the key is up");
    assert!(snap.damper_lift[60 - 21] > 0.5, "the pedal went down first, so the damper stays off: {}", snap.damper_lift[60 - 21]);
}

#[test]
fn overflowing_pedals_that_go_down_come_before_the_releases_and_those_that_go_up_after() {
    let mut overflow = Overflow::default();
    overflow.push(CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 });
    overflow.push(CoreEvent::NoteOff { note: 60, velocity: 0.5 });
    overflow.push(CoreEvent::Pedal { pedal: Pedal::UnaCorda, value: 0.0 });
    let mut order = Vec::new();
    // Sustain was up and una corda down before the overflow.
    overflow.drain([0.0, 0.0, 1.0], |e| order.push(e));
    assert_eq!(
        order,
        vec![
            CoreEvent::Pedal { pedal: Pedal::Sustain, value: 1.0 },
            CoreEvent::NoteOff { note: 60, velocity: 0.5 },
            CoreEvent::Pedal { pedal: Pedal::UnaCorda, value: 0.0 },
        ]
    );
    assert!(overflow.is_empty());
}

#[test]
fn a_free_task_is_asked_for_at_most_every_100_ms() {
    let (mut c, _gui, mut rb) = core();
    let wanted = TableParams { a4: 442.0, ..TableParams::default() };
    rb.rebuild(c.tables_to_request(&wanted).expect("a request"));
    idle_block(&mut c, 64);
    assert!(c.free_task_due(), "the first time at once");
    assert!(!c.free_task_due(), "not again in the same block");
    // 4 ms blocks: the next ask comes after 100 ms, not before.
    let mut asks = 0;
    for _ in 0..25 {
        idle_block(&mut c, 192);
        if c.free_task_due() {
            asks += 1;
        }
    }
    assert_eq!(asks, 1, "25 blocks of 4 ms ask once more");
    rb.drop_old_tables();
    for _ in 0..30 {
        idle_block(&mut c, 192);
        assert!(!c.free_task_due(), "nothing left to free");
    }
}

#[test]
fn the_final_output_reaches_the_tap_as_a_mono_mix_at_the_host_rate() {
    for rate in [48_000.0f32, 192_000.0] {
        let l = links();
        let mut gui = l.gui;
        let mut c = AudioCore::new(rate, &EngineConfig::default(), l.audio);
        assert_eq!(gui.tap_rate(), rate);
        let (mut left, mut right) = (vec![0.0f32; 999], vec![0.0f32; 999]);
        c.begin_block(&LiveParams::default());
        c.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut left, &mut right);
        let mut got = Vec::new();
        gui.drain_tap(|s| got.extend_from_slice(s));
        assert_eq!(got.len(), 999, "{rate}");
        for i in 0..999 {
            assert_eq!(got[i], 0.5 * (left[i] + right[i]), "{rate}: sample {i}");
        }
        assert!(got.iter().any(|v| *v != 0.0));
    }
}
