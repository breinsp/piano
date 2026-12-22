//! Command-line tools for the piano engine.

mod analyze;
mod bench;
mod compare;
mod midi;
mod render;
mod spectrogram;

use clap::{Args, Parser, Subcommand, ValueEnum};
use piano_engine::kernels::Kernels;
use piano_engine::{Engine, EngineConfig, Quality, Room};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Create the directory a file is about to be written into.
pub fn make_parent(path: &Path) -> Res<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

#[derive(Parser)]
#[command(name = "piano", about = "Render, measure and benchmark the physically modelled grand piano")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum QualityArg {
    Eco,
    Standard,
    Ultra,
}

#[derive(Args)]
struct EngineArgs {
    /// Sample rate, Hz.
    #[arg(long, default_value_t = 48_000)]
    rate: u32,
    #[arg(long, value_enum, default_value_t = QualityArg::Standard)]
    quality: QualityArg,
    /// Microphone levels: player,close,room [default: the engine's].
    #[arg(long, value_delimiter = ',')]
    mics: Option<Vec<f32>>,
    /// Level of the key-action noise (keybed knocks), 0 to switch it off.
    #[arg(long, default_value_t = 1.0)]
    action_noise: f32,
    /// Level of the pedal noise (dampers leaving the strings, pedal thump), 0 to switch it off.
    #[arg(long, default_value_t = 1.0)]
    pedal_noise: f32,
}

impl EngineArgs {
    fn config(&self) -> Res<EngineConfig> {
        let mut cfg = EngineConfig::default();
        let mics = self.mics.clone().unwrap_or_else(|| cfg.live.mic_levels.to_vec());
        let &[player, close, room] = mics.as_slice() else {
            return Err("--mics takes three levels: player,close,room".into());
        };
        cfg.tables.quality = match self.quality {
            QualityArg::Eco => Quality::Eco,
            QualityArg::Standard => Quality::Standard,
            QualityArg::Ultra => Quality::Ultra,
        };
        cfg.live.mic_levels = [player, close, room];
        cfg.live.action_noise = self.action_noise;
        cfg.live.pedal_noise = self.pedal_noise;
        Ok(cfg)
    }
}

#[derive(Subcommand)]
enum Command {
    /// Render a MIDI file or a few notes to a WAV file.
    Render {
        /// MIDI file to play.
        #[arg(long, conflicts_with = "notes")]
        midi: Option<PathBuf>,
        /// MIDI note numbers to strike together, for example 60,64,67.
        #[arg(long, value_delimiter = ',')]
        notes: Vec<u8>,
        /// Key velocity for --notes, 0 to 1.
        #[arg(long, default_value_t = 0.7)]
        velocity: f32,
        /// Seconds the keys of --notes are held.
        #[arg(long, default_value_t = 3.0)]
        hold: f64,
        /// Keep the sustain pedal down for --notes.
        #[arg(long)]
        pedal: bool,
        /// Seconds rendered after the last event.
        #[arg(long, default_value_t = 3.0)]
        tail: f64,
        /// Loudness of the room around the piano, 0 for none.
        #[arg(long, default_value_t = 1.0)]
        room: f32,
        /// WAV file to write (stereo, 32-bit float).
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        engine: EngineArgs,
    },
    /// Write one of the test MIDI files.
    GenMidi {
        /// notes, repeat, sympathetic or pedal.
        #[arg(long)]
        set: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Measure how much faster than real time the engine runs.
    Bench {
        #[command(flatten)]
        engine: EngineArgs,
    },
    /// Measure every note of a rendered MIDI file: partials, inharmonicity, decay, brightness, level.
    Analyze {
        /// The rendered audio.
        #[arg(long)]
        wav: PathBuf,
        /// The MIDI file it was rendered from.
        #[arg(long)]
        midi: PathBuf,
        /// JSON file to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Draw the spectrogram of a WAV file as a PNG image.
    Spectrogram {
        #[arg(long)]
        wav: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Compare two analyses written by `analyze`.
    Compare {
        /// Analysis of this engine's render.
        #[arg(long)]
        ours: PathBuf,
        /// Analysis of the reference render.
        #[arg(long)]
        reference: PathBuf,
        /// Markdown file to write. Without it the tables are printed.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn main() {
    if let Err(error) = run(Cli::parse()) {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Res<()> {
    match cli.command {
        Command::Render { midi, notes, velocity, hold, pedal, tail, room, out, engine } => {
            let events = match midi {
                Some(path) => midi::read(&path)?,
                None if !notes.is_empty() => render::chord(&notes, velocity, hold, pedal),
                None => return Err("give --midi FILE or --notes N,N,...".into()),
            };
            let mut piano = Engine::new(engine.rate as f32, &engine.config()?);
            let started = Instant::now();
            let (mut left, mut right) = render::render(&mut piano, &events, tail);
            Room::new(engine.rate as f32).process(&mut left, &mut right, room.max(0.0));
            render::write_wav(&out, engine.rate, &left, &right)?;
            println!("{}: {:.1} s rendered in {:.1} s", out.display(), left.len() as f64 / engine.rate as f64, started.elapsed().as_secs_f64());
        }
        Command::GenMidi { set, out } => {
            let events = midi::test_set(&set).ok_or_else(|| format!("unknown set {set}; choose one of {}", midi::TEST_SETS.join(", ")))?;
            midi::write(&out, &events)?;
            println!("{}: {} events", out.display(), events.len());
        }
        Command::Bench { engine } => {
            let cfg = engine.config()?;
            println!(
                "{} Hz, {} kernels, blocks of {} samples, best of {} runs after a warm-up\n",
                engine.rate,
                if Kernels::detect().avx2 { "AVX2" } else { "scalar" },
                bench::BLOCK,
                bench::RUNS
            );
            let rate = engine.rate as f32;
            print!("{}", bench::table(&bench::run(rate, &cfg), rate));
        }
        Command::Analyze { wav, midi, out } => {
            let (signal, rate) = render::read_wav_mono(&wav)?;
            let events = midi::read(&midi)?;
            let analysis = analyze::analyze(&signal, rate, &events);
            make_parent(&out)?;
            std::fs::write(&out, serde_json::to_string_pretty(&analysis)?)?;
            let (struck, missing) = analyze::skipped(&events, &analysis);
            if missing.is_empty() {
                println!("{}: {} notes", out.display(), analysis.notes.len());
            } else {
                let names: Vec<String> = missing.iter().map(|(note, velocity)| format!("{} v{velocity}", compare::note_name(*note))).collect();
                println!("{}: {} notes ({struck} struck, not analysed: {})", out.display(), analysis.notes.len(), names.join(", "));
            }
        }
        Command::Spectrogram { wav, out } => {
            let (signal, rate) = render::read_wav_mono(&wav)?;
            let image = spectrogram::image(&signal, rate);
            spectrogram::save(&out, &image)?;
            println!("{}: {} x {} pixels", out.display(), image.width, image.height);
        }
        Command::Compare { ours, reference, out } => {
            let load = |path: &PathBuf| -> Res<analyze::Analysis> { Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?) };
            let result = compare::compare(&load(&ours)?, &load(&reference)?, "ours", "reference");
            match out {
                Some(path) => {
                    make_parent(&path)?;
                    std::fs::write(&path, &result.markdown)?;
                    println!("{}: {} figures out of range", path.display(), result.flags);
                }
                None => print!("{}", result.markdown),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_levels_reach_the_engine() {
        let cli = Cli::try_parse_from(["piano", "render", "--out", "x.wav", "--notes", "60", "--action-noise", "0.5", "--pedal-noise", "0"]).unwrap();
        let Command::Render { engine, .. } = cli.command else { panic!("not a render") };
        let cfg = engine.config().unwrap();
        assert_eq!((cfg.live.action_noise, cfg.live.pedal_noise), (0.5, 0.0));
    }

    #[test]
    fn a_render_stands_in_the_room_unless_told_otherwise() {
        let level = |more: &[&str]| {
            let args = ["piano", "render", "--out", "x.wav", "--notes", "60"].iter().chain(more);
            let Command::Render { room, .. } = Cli::try_parse_from(args).unwrap().command else { panic!("not a render") };
            room
        };
        assert_eq!(level(&[]), 1.0);
        assert_eq!(level(&["--room", "0"]), 0.0);
        assert_eq!(level(&["--room", "1.5"]), 1.5);
    }
}
