<div align="center">

# Modal Grand

**A concert grand piano that is computed, not recorded.**

[Listen](https://breinsp.github.io/piano/) · [Quick start](#quick-start) · [How it works](docs/how-it-works.md) · [User guide](docs/user-guide.md)

<img src="docs/images/modal-grand.png" alt="The Modal Grand window: sliders for sound, tuning, resonance and microphones on the left, a live spectrum and spectrogram on the right, and a keyboard with seven keys held along the bottom" width="900">

</div>

Modal Grand has no samples. Press a key and it works out, 48,000 times a second, how a felt hammer
hits three steel strings, how they swing, and how a spruce soundboard answers and moves the air.
All 236 strings hang on the same board, so they hear each other: hold a chord silently, strike
another note, and the held strings sing along.

It is written in Rust, runs in real time on one processor core, and is free to use for anything.

> [!NOTE]
> **This repository was built by Claude**, Anthropic's AI model, under the direction of
> [breinsp](https://github.com/breinsp). That covers the code, the tests, the documentation and the
> piece "Slow Orbit". Expect mistakes, and check anything you want to rely on.

## Listen

**[▶ Play the examples in your browser](https://breinsp.github.io/piano/)**, or download them:

| | |
|---|---|
| [Prelude in C major](docs/audio/bach-prelude.mp3) | J. S. Bach, BWV 846 · 2:18 |
| [Slow Orbit](docs/audio/slow-orbit.mp3) | A quiet piece written for this piano. It uses the lowest octave, the highest, and long pedals · 2:59 |
| [Gymnopédie No. 1](docs/audio/gymnopedie-1.mp3) | Erik Satie · 3:32 |
| [Träumerei](docs/audio/traeumerei.mp3) | Robert Schumann, from *Kinderszenen*, Op. 15 No. 7 · 2:30 |
| [Raindrop Prelude](docs/audio/raindrop-prelude.mp3) | Frédéric Chopin, Prelude in D-flat major, Op. 28 No. 15 · 5:24 |
| [The Entertainer](docs/audio/entertainer.mp3) | Scott Joplin · 4:20 |
| [Gondellied](docs/audio/gondellied.mp3) | Dora Pejačević, Op. 4 · 2:35 |
| [Touch](docs/audio/touch.mp3) | One chord, six times, from soft to very loud. The tone gets brighter, not just louder · 0:21 |
| [Range](docs/audio/range.mp3) | Every A from the lowest key up, the top C, then a run over the keyboard · 0:26 |
| [Resonance](docs/audio/resonance.mp3) | A short chord over silently held bass keys, over nothing, and with the pedal down. What rings on are strings nobody struck · 0:21 |

Everything is straight from the engine at its default settings, only scaled in level.

## What it does

- **Strings** with stiffness, two directions of swing, one to three per key, slightly out of tune
  with each other. Notes that first fall fast and then linger come out of that by themselves.
- **Hammers** with real felt behaviour: harder blows are brighter, repeated notes differ.
- **A soundboard** with 539 vibrations, computed from the shape and the wood of a concert grand.
- **Three pedals**, with half-pedalling.
- **Three pairs of microphones** to mix, and a small hall around the piano.
- **Settings a real piano does not have:** hammer hardness, strike point, unison width, stretch
  tuning, how long the strings ring.
- **A live spectrum** that shows where the partials of the keys you hold should be.
- **An app and a CLAP plugin.** VST3 is available as [a build option](docs/user-guide.md#use-it-in-a-daw).

## Quick start

You need [Rust](https://rustup.rs) 1.84 or newer.

```
git clone https://github.com/breinsp/piano
cd piano
cargo run --release -p piano-plugin
```

The first build takes a few minutes. Then a window opens. Play with the mouse, with the computer
keyboard (Z to M and Q to P, Space for the pedal), or with a MIDI keyboard:

```
cargo run --release -p piano-plugin -- --midi-input ""        # lists your keyboards
cargo run --release -p piano-plugin -- --midi-input "Name"    # plays from one
```

Render a MIDI file to a WAV file:

```
cargo run --release -p piano-cli -- render --midi demos/slow-orbit.mid --out slow-orbit.wav
```

Everything else is in the [user guide](docs/user-guide.md).

## How real is it?

It is measured note by note against recordings of a Steinway grand. Octaves balance to within about
2 dB, lower notes last as long as they should, and hammers stay on the strings for as long as
measured.

It is not finished, and you can hear that:

- High notes fade too soon, and are too quiet when played softly.
- The bass has too much fundamental and too little above it.
- The heaviest case, the pedal held through 30 notes, runs only about 1.3 times faster than real
  time. Slow computers will need the "Eco" setting.
- It is developed on Windows. Linux and macOS should work but are untested, and so is the plugin
  inside a DAW.

[The full list, with numbers](docs/measurements.md)

## Documentation

- [How it works](docs/how-it-works.md): the model, part by part, and its sources
- [Measurements](docs/measurements.md): how close it is to a real piano
- [User guide](docs/user-guide.md): playing, settings, the spectrum, DAWs, troubleshooting
- [Development](docs/development.md): layout, tests, tools, recomputing the soundboard

## License

[BSD Zero Clause](LICENSE): do whatever you want with it. Use it, change it, sell it, make music
with it. You do not have to ask or to mention anyone.

Libraries it is built with keep their own licenses, and VST3 builds fall under the GPLv3:
[THIRD-PARTY.md](THIRD-PARTY.md).

Steinway & Sons, Yamaha and Bösendorfer are trademarks of their owners. They are named only as the
sources of published recordings and measurements; this project has no connection to them.
