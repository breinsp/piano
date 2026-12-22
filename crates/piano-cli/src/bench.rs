//! How much faster than real time the engine runs.

use piano_engine::{Engine, EngineConfig, Pedal};
use std::time::{Duration, Instant};

/// Samples per `process` call; the worst block is reported at this size.
pub const BLOCK: usize = 512;
/// Timed runs per case; the best one is reported.
pub const RUNS: usize = 3;

pub struct Case {
    pub name: &'static str,
    pub audio_seconds: f64,
    /// Wall time of the fastest run.
    pub wall_seconds: f64,
    /// Wall time of the slowest run, to show how much the runs varied.
    pub slowest_wall_seconds: f64,
    /// Longest single block of the fastest run.
    pub worst_block_seconds: f64,
    /// Most strings awake at once.
    pub peak_strings: usize,
    /// Most string modes awake at once (padding included).
    pub peak_modes: usize,
}

impl Case {
    /// Seconds of audio rendered per second of computing, over the fastest run.
    pub fn speed(&self) -> f64 {
        self.audio_seconds / self.wall_seconds
    }

    /// Real-time factor of the slowest block of the fastest run.
    pub fn worst_block_speed(&self, sample_rate: f32) -> f64 {
        BLOCK as f64 / sample_rate as f64 / self.worst_block_seconds
    }

    /// How much slower the slowest run was than the fastest, in percent.
    pub fn spread_percent(&self) -> f64 {
        100.0 * (self.slowest_wall_seconds / self.wall_seconds - 1.0)
    }
}

struct Run {
    wall: Duration,
    worst_block: Duration,
    blocks: usize,
    peak_strings: usize,
    peak_modes: usize,
}

fn run_once(sample_rate: f32, cfg: &EngineConfig, seconds: f64, setup: &impl Fn(&mut Engine)) -> Run {
    let mut engine = Engine::new(sample_rate, cfg);
    setup(&mut engine);
    let (mut left, mut right) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    let blocks = (seconds * sample_rate as f64 / BLOCK as f64).round() as usize;
    let (mut peak_strings, mut peak_modes) = (0, 0);
    let mut worst_block = Duration::ZERO;
    let started = Instant::now();
    for _ in 0..blocks {
        let block_start = Instant::now();
        engine.process(&mut left, &mut right);
        worst_block = worst_block.max(block_start.elapsed());
        peak_strings = peak_strings.max(engine.active_strings());
        peak_modes = peak_modes.max(engine.active_modes());
    }
    Run { wall: started.elapsed(), worst_block, blocks, peak_strings, peak_modes }
}

/// Time `seconds` of audio in blocks of `BLOCK` samples after `setup` has pressed the keys:
/// one untimed warm-up run, then `runs` timed runs of which the fastest is reported.
pub fn measure(name: &'static str, sample_rate: f32, cfg: &EngineConfig, seconds: f64, runs: usize, setup: impl Fn(&mut Engine)) -> Case {
    run_once(sample_rate, cfg, seconds, &setup);
    let timed: Vec<Run> = (0..runs.max(1)).map(|_| run_once(sample_rate, cfg, seconds, &setup)).collect();
    let best = timed.iter().min_by_key(|r| r.wall).unwrap();
    let slowest = timed.iter().map(|r| r.wall).max().unwrap();
    Case {
        name,
        audio_seconds: best.blocks as f64 * BLOCK as f64 / sample_rate as f64,
        wall_seconds: best.wall.as_secs_f64(),
        slowest_wall_seconds: slowest.as_secs_f64(),
        worst_block_seconds: best.worst_block.as_secs_f64(),
        peak_strings: best.peak_strings,
        peak_modes: best.peak_modes,
    }
}

/// One note, a ten-note chord, and the worst case: pedal down with thirty notes struck.
pub fn run(sample_rate: f32, cfg: &EngineConfig) -> Vec<Case> {
    vec![
        measure("one note", sample_rate, cfg, 5.0, RUNS, |e| e.note_on(60, 0.8)),
        measure("ten-note chord", sample_rate, cfg, 5.0, RUNS, |e| {
            for note in [36u8, 43, 48, 52, 55, 60, 64, 67, 72, 76] {
                e.note_on(note, 0.8);
            }
        }),
        measure("pedal down, 30 notes", sample_rate, cfg, 5.0, RUNS, |e| {
            e.set_pedal(Pedal::Sustain, 1.0);
            for i in 0..30u8 {
                e.note_on(24 + 2 * i, 0.9);
            }
        }),
    ]
}

/// The results as a Markdown table.
pub fn table(cases: &[Case], sample_rate: f32) -> String {
    let mut out = String::from(
        "| Case | Strings awake | Modes awake | Speed (× real time) | Worst block (× real time) | Load of one core | Run spread |\n|---|---|---|---|---|---|---|\n",
    );
    for c in cases {
        out += &format!(
            "| {} | {} | {} | {:.2} | {:.2} | {:.0} % | {:.0} % |\n",
            c.name,
            c.peak_strings,
            c.peak_modes,
            c.speed(),
            c.worst_block_speed(sample_rate),
            100.0 / c.speed(),
            c.spread_percent()
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_a_short_run() {
        let case = measure("one note", 48_000.0, &EngineConfig::default(), 0.25, 2, |e| e.note_on(60, 0.8));
        assert!((case.audio_seconds - 0.25).abs() < 0.02);
        assert!(case.wall_seconds > 0.0 && case.speed().is_finite());
        assert!(case.slowest_wall_seconds >= case.wall_seconds);
        assert!(case.worst_block_seconds > 0.0 && case.worst_block_seconds <= case.wall_seconds);
        assert!(case.peak_strings >= 3);
        assert!(case.peak_modes >= 3 * 8);
        let text = table(&[case], 48_000.0);
        assert!(text.contains("| one note |"), "{text}");
        assert_eq!(text.lines().count(), 3);
    }
}
