//! MIDI files: read into events, write events, and the test performances.

use crate::render::{Event, EventKind};
use crate::{make_parent, Res};
use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};
use piano_engine::Pedal;
use std::path::Path;

pub const TEST_SETS: [&str; 4] = ["notes", "repeat", "sympathetic", "pedal"];

/// The `notes` set: every A, at three MIDI velocities.
pub const NOTE_SET: [u8; 8] = [21, 33, 45, 57, 69, 81, 93, 105];
pub const VELOCITY_SET: [u8; 3] = [40, 80, 120];

/// The short C4 strikes of the `sympathetic` set: what is free to ring, and when the strike happens (seconds).
pub const SYMPATHETIC_STRIKES: [(&str, f64); 3] = [("C3 held silently", 1.0), ("sustain pedal down", 7.0), ("nothing held", 12.0)];

/// Written files use 480 ticks per quarter note at 120 bpm: 960 ticks per second.
const PPQ: u16 = 480;
const TEMPO: u32 = 500_000;
const TICKS_PER_SECOND: f64 = 960.0;

fn pedal_of(controller: u8) -> Option<Pedal> {
    match controller {
        64 => Some(Pedal::Sustain),
        66 => Some(Pedal::Sostenuto),
        67 => Some(Pedal::UnaCorda),
        _ => None,
    }
}

fn controller_of(pedal: Pedal) -> u8 {
    match pedal {
        Pedal::Sustain => 64,
        Pedal::Sostenuto => 66,
        Pedal::UnaCorda => 67,
    }
}

/// Notes and pedals of a MIDI file, all tracks and channels merged, in seconds.
pub fn read(path: &Path) -> Res<Vec<Event>> {
    enum Item {
        Tempo(u32),
        Play(EventKind),
    }
    let bytes = std::fs::read(path)?;
    let smf = Smf::parse(&bytes)?;
    // Every event with its absolute tick. The sort is stable, so a file's order within a tick is kept.
    let mut items: Vec<(u64, Item)> = Vec::new();
    for track in &smf.tracks {
        let mut tick = 0u64;
        for ev in track {
            tick += ev.delta.as_int() as u64;
            match ev.kind {
                TrackEventKind::Meta(MetaMessage::Tempo(t)) => items.push((tick, Item::Tempo(t.as_int()))),
                TrackEventKind::Midi { message, .. } => {
                    let kind = match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => Some(EventKind::NoteOn { note: key.as_int(), velocity: vel.as_int() as f32 / 127.0 }),
                        MidiMessage::NoteOn { key, .. } => Some(EventKind::NoteOff { note: key.as_int(), velocity: 0.5 }),
                        MidiMessage::NoteOff { key, vel } => Some(EventKind::NoteOff { note: key.as_int(), velocity: vel.as_int() as f32 / 127.0 }),
                        MidiMessage::Controller { controller, value } => pedal_of(controller.as_int()).map(|pedal| EventKind::Pedal { pedal, value: value.as_int() as f32 / 127.0 }),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        items.push((tick, Item::Play(kind)));
                    }
                }
                _ => {}
            }
        }
    }
    items.sort_by_key(|(tick, _)| *tick);

    let mut seconds_per_tick = match smf.header.timing {
        Timing::Metrical(ppq) => TEMPO as f64 * 1.0e-6 / ppq.as_int() as f64,
        Timing::Timecode(fps, subframe) => 1.0 / (fps.as_f32() as f64 * subframe as f64),
    };
    let mut events = Vec::new();
    let (mut seconds, mut last_tick) = (0.0f64, 0u64);
    for (tick, item) in items {
        seconds += (tick - last_tick) as f64 * seconds_per_tick;
        last_tick = tick;
        match item {
            Item::Tempo(microseconds) => {
                if let Timing::Metrical(ppq) = smf.header.timing {
                    seconds_per_tick = microseconds as f64 * 1.0e-6 / ppq.as_int() as f64;
                }
            }
            Item::Play(kind) => events.push(Event { time: seconds, kind }),
        }
    }
    Ok(events)
}

/// Write the events as a single-track MIDI file.
pub fn write(path: &Path, events: &[Event]) -> Res<()> {
    make_parent(path)?;
    let mut order: Vec<&Event> = events.iter().collect();
    order.sort_by(|a, b| a.time.total_cmp(&b.time));
    let data = |v: f32| (v.clamp(0.0, 1.0) * 127.0).round() as u8;
    let mut track = vec![TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(TEMPO))) }];
    let mut last = 0u32;
    for ev in order {
        let tick = (ev.time.max(0.0) * TICKS_PER_SECOND).round() as u32;
        let message = match ev.kind {
            // Velocity 0 would read back as a note-off.
            EventKind::NoteOn { note, velocity } => MidiMessage::NoteOn { key: u7::new(note.min(127)), vel: u7::new(data(velocity).max(1)) },
            EventKind::NoteOff { note, velocity } => MidiMessage::NoteOff { key: u7::new(note.min(127)), vel: u7::new(data(velocity)) },
            EventKind::Pedal { pedal, value } => MidiMessage::Controller { controller: u7::new(controller_of(pedal)), value: u7::new(data(value)) },
        };
        track.push(TrackEvent { delta: u28::new(tick - last), kind: TrackEventKind::Midi { channel: u4::new(0), message } });
        last = tick;
    }
    track.push(TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });
    let mut smf = Smf::new(Header::new(Format::SingleTrack, Timing::Metrical(u15::new(PPQ))));
    smf.tracks.push(track);
    smf.save(path)?;
    Ok(())
}

/// One of the test performances. Every set ends with a pedal event that marks its length.
pub fn test_set(name: &str) -> Option<Vec<Event>> {
    let vel = |v: u8| v as f32 / 127.0;
    let mut ev = Vec::new();
    let end = match name {
        "notes" => {
            // Each note is held six seconds and followed by two seconds of rest.
            let mut t = 0.5;
            for note in NOTE_SET {
                for v in VELOCITY_SET {
                    ev.push(Event::on(t, note, vel(v)));
                    ev.push(Event::off(t + 6.0, note));
                    t += 8.0;
                }
            }
            t
        }
        "repeat" => {
            // C4 eight times, four to the second: first with the dampers working, then with the pedal down.
            for (start, pedal) in [(0.5, false), (4.0, true)] {
                if pedal {
                    ev.push(Event::pedal(start - 0.5, Pedal::Sustain, 1.0));
                }
                for i in 0..8 {
                    let t = start + 0.25 * i as f64;
                    ev.push(Event::on(t, 60, vel(90)));
                    ev.push(Event::off(t + 0.15, 60));
                }
            }
            ev.push(Event::pedal(8.0, Pedal::Sustain, 0.0));
            10.0
        }
        "sympathetic" => {
            // A short C4 three times: under a silently held C3, with the pedal down, and with nothing free to ring.
            let [held, pedal, dry] = SYMPATHETIC_STRIKES.map(|(_, t)| t);
            ev.push(Event::on(held - 0.8, 48, vel(1)));
            ev.push(Event::off(held + 4.0, 48));
            ev.push(Event::pedal(pedal - 1.0, Pedal::Sustain, 1.0));
            ev.push(Event::pedal(pedal + 4.0, Pedal::Sustain, 0.0));
            for t in [held, pedal, dry] {
                ev.push(Event::on(t, 60, vel(100)));
                ev.push(Event::off(t + 0.2, 60));
            }
            dry + 4.0
        }
        "pedal" => {
            let chord = [48u8, 60, 64, 67];
            let strike = |ev: &mut Vec<Event>, on: f64, off: f64| {
                for note in chord {
                    ev.push(Event::on(on, note, vel(80)));
                    ev.push(Event::off(off, note));
                }
            };
            // Dampers only.
            strike(&mut ev, 0.5, 1.5);
            // Held by the sustain pedal after the keys are released.
            ev.push(Event::pedal(3.0, Pedal::Sustain, 1.0));
            strike(&mut ev, 3.5, 4.0);
            ev.push(Event::pedal(7.0, Pedal::Sustain, 0.0));
            // Half pedal.
            strike(&mut ev, 8.5, 9.0);
            ev.push(Event::pedal(8.6, Pedal::Sustain, 0.6));
            ev.push(Event::pedal(11.0, Pedal::Sustain, 0.0));
            // Sostenuto catches C4 but not the E4 played after it.
            ev.push(Event::on(12.5, 60, vel(80)));
            ev.push(Event::pedal(12.7, Pedal::Sostenuto, 1.0));
            ev.push(Event::off(12.9, 60));
            ev.push(Event::on(13.0, 64, vel(80)));
            ev.push(Event::off(13.3, 64));
            ev.push(Event::pedal(15.5, Pedal::Sostenuto, 0.0));
            // Una corda.
            ev.push(Event::pedal(16.0, Pedal::UnaCorda, 1.0));
            strike(&mut ev, 16.5, 18.5);
            ev.push(Event::pedal(19.0, Pedal::UnaCorda, 0.0));
            20.0
        }
        _ => return None,
    };
    ev.push(Event::pedal(end, Pedal::Sustain, 0.0));
    ev.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(ev)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("piano-cli-{}-{name}", std::process::id()))
    }

    #[test]
    fn events_survive_a_round_trip_through_a_file() {
        let events = vec![
            Event::pedal(0.0, Pedal::Sustain, 1.0),
            Event::on(0.5, 60, 100.0 / 127.0),
            Event::pedal(0.75, Pedal::UnaCorda, 64.0 / 127.0),
            Event::off(1.25, 60),
            Event::pedal(2.0, Pedal::Sostenuto, 0.0),
        ];
        let path = temp("round-trip.mid");
        write(&path, &events).unwrap();
        let back = read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(back.len(), events.len());
        for (a, b) in events.iter().zip(&back) {
            assert!((a.time - b.time).abs() < 0.001, "{a:?} {b:?}");
            match (a.kind, b.kind) {
                (EventKind::NoteOn { note: n1, velocity: v1 }, EventKind::NoteOn { note: n2, velocity: v2 }) => assert!(n1 == n2 && (v1 - v2).abs() < 0.005),
                (EventKind::NoteOff { note: n1, .. }, EventKind::NoteOff { note: n2, .. }) => assert_eq!(n1, n2),
                (EventKind::Pedal { pedal: p1, value: v1 }, EventKind::Pedal { pedal: p2, value: v2 }) => assert!(p1 == p2 && (v1 - v2).abs() < 0.005),
                _ => panic!("{a:?} came back as {b:?}"),
            }
        }
    }

    #[test]
    fn tempo_changes_and_silent_note_ons_are_understood() {
        // 480 ticks per quarter note: one quarter at 120 bpm (0.5 s), then one at 60 bpm (1 s).
        let ev = |delta: u32, kind| TrackEvent { delta: u28::new(delta), kind };
        let play = |message| TrackEventKind::Midi { channel: u4::new(0), message };
        let track = vec![
            ev(480, play(MidiMessage::NoteOn { key: u7::new(60), vel: u7::new(100) })),
            ev(0, TrackEventKind::Meta(MetaMessage::Tempo(u24::new(1_000_000)))),
            ev(480, play(MidiMessage::NoteOn { key: u7::new(60), vel: u7::new(0) })),
            ev(0, TrackEventKind::Meta(MetaMessage::EndOfTrack)),
        ];
        let mut smf = Smf::new(Header::new(Format::SingleTrack, Timing::Metrical(u15::new(480))));
        smf.tracks.push(track);
        let path = temp("tempo.mid");
        smf.save(&path).unwrap();
        let events = read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(events.len(), 2);
        assert!((events[0].time - 0.5).abs() < 1.0e-9);
        assert!((events[1].time - 1.5).abs() < 1.0e-9);
        assert!(matches!(events[1].kind, EventKind::NoteOff { note: 60, .. }), "a note-on with velocity 0 is a note-off");
    }

    #[test]
    fn test_sets_are_playable() {
        for name in TEST_SETS {
            let events = test_set(name).unwrap();
            assert!(events.windows(2).all(|w| w[0].time <= w[1].time), "{name} is not in time order");
            let mut down = [false; 128];
            for e in &events {
                match e.kind {
                    EventKind::NoteOn { note, velocity } => {
                        assert!((21..=108).contains(&note), "{name} uses key {note}");
                        assert!(velocity > 0.0 && velocity <= 1.0);
                        assert!(!down[note as usize], "{name} strikes key {note} while it is down");
                        down[note as usize] = true;
                    }
                    EventKind::NoteOff { note, .. } => {
                        assert!(down[note as usize], "{name} releases key {note}, which is not down");
                        down[note as usize] = false;
                    }
                    EventKind::Pedal { value, .. } => assert!((0.0..=1.0).contains(&value)),
                }
            }
            assert!(down.iter().all(|d| !*d), "{name} leaves a key down");
        }
        assert!(test_set("nonsense").is_none());
    }

    #[test]
    fn notes_set_holds_each_note_six_seconds_eight_seconds_apart() {
        let events = test_set("notes").unwrap();
        let ons: Vec<&Event> = events.iter().filter(|e| matches!(e.kind, EventKind::NoteOn { .. })).collect();
        assert_eq!(ons.len(), NOTE_SET.len() * VELOCITY_SET.len());
        assert!((ons[1].time - ons[0].time - 8.0).abs() < 1.0e-9);
        let off = events.iter().find(|e| matches!(e.kind, EventKind::NoteOff { .. })).unwrap();
        assert!((off.time - ons[0].time - 6.0).abs() < 1.0e-9);
        assert!(events.last().unwrap().time < 195.0);
    }
}
