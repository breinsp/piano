# Development

- [Layout](#layout)
- [Build and test](#build-and-test)
- [Tools](#tools)
- [Changing the soundboard](#changing-the-soundboard)
- [Pictures of the app without touching it](#pictures-of-the-app-without-touching-it)
- [Pinned dependencies](#pinned-dependencies)
- [Demos and sound examples](#demos-and-sound-examples)

## Layout

| Path | What it is |
|---|---|
| `crates/piano-engine` | The instrument: strings, hammers, bridge, board, microphones, room, limiter. No dependencies. |
| `crates/piano-soundboard` | The offline solver that writes `assets/soundboard.bin`. |
| `crates/piano-cli` | `piano`, the command-line tool: render, analyse, compare, benchmark. |
| `crates/piano-plugin` | Modal Grand: the app and the plugin, with the window. |
| `xtask` | Bundles the plugin (`cargo xtask bundle`). |
| `assets/soundboard.bin` | The computed soundboard. The engine carries it inside. |
| `demos` | MIDI files, and the scripts that write them. |
| `tools` | Measuring the engine against recordings of a real piano. |

The engine's interface is small:

```rust
use piano_engine::{Engine, EngineConfig, Pedal};

let mut piano = Engine::new(48_000.0, &EngineConfig::default());
piano.set_pedal(Pedal::Sustain, 1.0);
piano.note_on(60, 0.6); // middle C, velocity 0 to 1

let (mut left, mut right) = (vec![0.0f32; 512], vec![0.0f32; 512]);
piano.process(&mut left, &mut right);
```

`process` never allocates, locks or reads files. Room and limiter are separate stages (`Room`,
`Limiter`).

## Build and test

You need Rust 1.84 or newer. It is developed on Windows with the MSVC toolchain. Linux and macOS
should work, but nobody has tried; on Linux the app needs the usual ALSA, JACK, X11 and OpenGL
development packages.

```
cargo build --release
cargo test --release
cargo test -p piano-engine --test no_alloc
cargo test -p piano-plugin --test no_alloc
```

The last two check that the audio thread never allocates. They only do so in a debug build.

Tests hold the physics as well as the code: partials within a cent of the formula, energy that
never grows, hammer contact times and forces against published measurements, overtones and loudness
of the high notes against a real grand. If a change breaks one of those, the comment above the test
says where its number comes from.

Measured numbers belong in the comment next to the constant they set, with their source. If a value
was chosen and not measured, say so there.

## Tools

`target/release/piano`:

| Command | What it does |
|---|---|
| `render` | MIDI file or a few notes to a WAV file. |
| `bench` | How much faster than real time it runs. |
| `gen-midi` | Writes test MIDI files: single notes, repeats, pedals, resonance. |
| `analyze` | Measures every note of a render: partials, stretch, decay, brightness, level. Writes JSON. |
| `compare` | Puts two analyses side by side, for example before and after a change. |
| `spectrogram` | Draws a WAV file as a PNG. |

To see what a change does to the sound:

```
piano gen-midi --set notes --out out/notes.mid
piano render --midi out/notes.mid --out out/after.wav
piano analyze --wav out/after.wav --midi out/notes.mid --out out/after.json
piano compare --ours out/after.json --reference out/before.json
```

`tools/compare_with_piano.py` measures single notes against recordings of a real Steinway. See
[measurements.md](measurements.md#single-notes).

`out/` is ignored by git.

## Changing the soundboard

After a change to the board's geometry, its materials or the microphones' places:

```
cargo run --release -p piano-soundboard
cargo test --release
```

The solver takes about three minutes, writes `assets/soundboard.bin` and prints modes, losses and
the bridge's stiffness. Its options, all for studies, are described at the top of
[`main.rs`](../crates/piano-soundboard/src/main.rs). `--out` writes the board somewhere else, so the
shipped one stays as it is.

## Pictures of the app without touching it

Environment variables, read when the window opens:

| Variable | What it does |
|---|---|
| `MODAL_GRAND_AUTOPLAY=48,60,64,67` | Strikes these MIDI notes half a second after opening and holds them. |
| `MODAL_GRAND_UI_DUMP=window.png` | Writes a picture of the window, 2.5 s after opening. |
| `MODAL_GRAND_UI_DUMP_AFTER=9` | Waits this many seconds instead. |
| `MODAL_GRAND_SPECTRUM_RANGE=low` | Starts the spectrum at `full`, `low` or `mid`. |

With `--backend dummy` all of it runs without a sound device. The picture in the README was made
with:

```
MODAL_GRAND_AUTOPLAY=36,48,55,60,64,67,76 MODAL_GRAND_UI_DUMP_AFTER=9 MODAL_GRAND_UI_DUMP=docs/images/modal-grand.png target/release/modal-grand --backend dummy
```

## Pinned dependencies

`Cargo.lock` holds some crates at older versions on purpose, because newer ones need a newer Cargo
than 1.84. Do not run a plain `cargo update`. If they were raised, this restores them:

```
cargo update -p coreaudio-sys --precise 0.2.16
cargo update -p ahash --precise 0.8.12
cargo update -p ab_glyph --precise 0.2.32
cargo update -p owned_ttf_parser --precise 0.25.1
```

`nih_plug` is used without its default features, because the default would bring in the GPL-licensed
VST3 bindings. See [THIRD-PARTY.md](../THIRD-PARTY.md).

## Demos and sound examples

`python demos/bach_prelude_c_major.py`, `slow_orbit.py` and `features.py` write the MIDI files next
to them. The sound examples in `docs/audio` are rendered with the default settings, scaled so that
the loudest peak sits 1 dB under full scale, and encoded as MP3:

```
piano render --midi demos/touch.mid --out out/touch.wav --tail 5
ffmpeg -i out/touch.wav -af volume=-6.9dB -codec:a libmp3lame -q:a 2 docs/audio/touch.mp3
```

Bach, *Slow Orbit* and the short demonstrations are the files in `demos`. The pieces by Satie,
Schumann, Chopin, Joplin and Pejačević are not: their MIDI files are not part of this repository.
[THIRD-PARTY.md](../THIRD-PARTY.md) says where the notes come from.

`docs/index.html` is the page that plays them. It is made for GitHub Pages, served from the `docs`
folder.
