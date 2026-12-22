//! Play timed events through the engine; read and write WAV files.

use crate::{make_parent, Res};
use piano_engine::{Engine, Pedal};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventKind {
    NoteOn { note: u8, velocity: f32 },
    NoteOff { note: u8, velocity: f32 },
    Pedal { pedal: Pedal, value: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    /// Seconds from the start.
    pub time: f64,
    pub kind: EventKind,
}

impl Event {
    pub fn on(time: f64, note: u8, velocity: f32) -> Self {
        Event { time, kind: EventKind::NoteOn { note, velocity } }
    }

    pub fn off(time: f64, note: u8) -> Self {
        Event { time, kind: EventKind::NoteOff { note, velocity: 0.5 } }
    }

    pub fn pedal(time: f64, pedal: Pedal, value: f32) -> Self {
        Event { time, kind: EventKind::Pedal { pedal, value } }
    }
}

/// Notes struck together and held for `hold` seconds, optionally with the sustain pedal down throughout.
pub fn chord(notes: &[u8], velocity: f32, hold: f64, pedal: bool) -> Vec<Event> {
    let mut events = Vec::new();
    if pedal {
        events.push(Event::pedal(0.0, Pedal::Sustain, 1.0));
    }
    events.extend(notes.iter().map(|n| Event::on(0.0, *n, velocity)));
    events.extend(notes.iter().map(|n| Event::off(hold, *n)));
    events
}

/// Render the events and `tail` more seconds. Events at the same time are applied in the order given.
pub fn render(engine: &mut Engine, events: &[Event], tail: f64) -> (Vec<f32>, Vec<f32>) {
    let sr = engine.sample_rate() as f64;
    let mut order: Vec<&Event> = events.iter().collect();
    order.sort_by(|a, b| a.time.total_cmp(&b.time)); // stable: keeps the given order within an instant
    let sample_of = |e: &Event| (e.time.max(0.0) * sr).round() as usize;
    let n = ((order.last().map_or(0.0, |e| e.time.max(0.0)) + tail) * sr).round() as usize;
    let (mut left, mut right) = (vec![0.0f32; n], vec![0.0f32; n]);
    let (mut pos, mut next) = (0, 0);
    loop {
        while next < order.len() && sample_of(order[next]) <= pos {
            match order[next].kind {
                EventKind::NoteOn { note, velocity } => engine.note_on(note, velocity),
                EventKind::NoteOff { note, velocity } => engine.note_off(note, velocity),
                EventKind::Pedal { pedal, value } => engine.set_pedal(pedal, value),
            }
            next += 1;
        }
        if pos >= n {
            break;
        }
        let until = if next < order.len() { sample_of(order[next]).min(n) } else { n };
        let end = (pos + 512).min(until);
        engine.process(&mut left[pos..end], &mut right[pos..end]);
        pos = end;
    }
    (left, right)
}

/// Write a stereo 32-bit float WAV file.
pub fn write_wav(path: &Path, sample_rate: u32, left: &[f32], right: &[f32]) -> Res<()> {
    make_parent(path)?;
    let spec = hound::WavSpec { channels: 2, sample_rate, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for (l, r) in left.iter().zip(right) {
        writer.write_sample(*l)?;
        writer.write_sample(*r)?;
    }
    writer.finalize()?;
    Ok(())
}

/// Read a WAV file of any common format, mixed down to mono, with its sample rate.
pub fn read_wav_mono(path: &Path) -> Res<(Vec<f32>, u32)> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels.max(1) as usize;
    let mono = samples.chunks_exact(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32).collect();
    Ok((mono, spec.sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use piano_engine::EngineConfig;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("piano-cli-{}-{name}", std::process::id()))
    }

    fn engine() -> Engine {
        Engine::new(48_000.0, &EngineConfig::default())
    }

    #[test]
    fn events_take_effect_on_their_sample() {
        let events = [Event::on(0.25, 60, 0.8), Event::off(0.75, 60)];
        let (l, r) = render(&mut engine(), &events, 0.5);
        assert_eq!((l.len(), r.len()), (60_000, 60_000));
        assert!(l[..12_000].iter().all(|v| *v == 0.0), "sound before the note");
        assert!(l[12_000..12_480].iter().any(|v| *v != 0.0), "no sound within 10 ms of the note");
    }

    #[test]
    fn events_at_the_same_instant_keep_the_order_given() {
        // Released and struck again at 0.5 s, the key ends up down; struck and released, it ends up released.
        let ring = |second: [Event; 2]| {
            let events = [Event::on(0.0, 60, 0.8), second[0], second[1]];
            let (l, _) = render(&mut engine(), &events, 1.5);
            l[l.len() - 4800..].iter().map(|v| v * v).sum::<f32>()
        };
        let held = ring([Event::off(0.5, 60), Event::on(0.5, 60, 0.8)]);
        let released = ring([Event::on(0.5, 60, 0.8), Event::off(0.5, 60)]);
        assert!(held > 0.0 && held > 100.0 * released, "held {held}, released {released}");
    }

    #[test]
    fn chord_strikes_and_releases_every_note() {
        let events = chord(&[60, 64], 0.5, 2.0, true);
        assert_eq!(events[0], Event::pedal(0.0, Pedal::Sustain, 1.0));
        assert_eq!(events.len(), 5);
        assert!(events.contains(&Event::on(0.0, 64, 0.5)) && events.contains(&Event::off(2.0, 64)));
        assert_eq!(chord(&[60], 0.5, 2.0, false).len(), 2);
    }

    #[test]
    fn wav_files_round_trip_and_mix_down() {
        let path = temp("float.wav");
        write_wav(&path, 44_100, &[0.5, -0.25, 0.0], &[0.25, -0.75, 1.0]).unwrap();
        let (mono, rate) = read_wav_mono(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(rate, 44_100);
        assert_eq!(mono, vec![0.375, -0.5, 0.5]);
    }

    #[test]
    fn integer_wav_files_are_scaled_to_full_scale_one() {
        let path = temp("int16.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for v in [16_384i16, -32_768, 0] {
            writer.write_sample(v).unwrap();
        }
        writer.finalize().unwrap();
        let (mono, rate) = read_wav_mono(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(rate, 48_000);
        assert_eq!(mono, vec![0.5, -1.0, 0.0]);
    }
}
