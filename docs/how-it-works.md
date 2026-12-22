# How it works

Modal Grand contains no recordings. When you press a key, the program computes a hammer flying at
three steel strings, the strings swinging, and a wooden board that swings with them and pushes the
air. This page explains the parts, the ideas behind them, and what is left out.

```
 key ──> hammer ──> strings ──> bridge ──> soundboard ──> microphones ──> room ──> limiter
                       ^           │           │
                       └───────────┴───────────┘
                        the board shakes every string
```

The arrows back are the important part. All 236 strings hang on the same board, so every note makes
all the others tremble. Notes that ring longer with the pedal down, the shimmer between the three
strings of one key, and a note that first falls fast and then lingers all come out of that. None of
it is added as an effect.

- [The idea: modes](#the-idea-modes)
- [Strings](#strings)
- [Hammers](#hammers)
- [The bridge](#the-bridge)
- [The soundboard](#the-soundboard)
- [Dampers and pedals](#dampers-and-pedals)
- [Microphones, room, limiter](#microphones-room-limiter)
- [Running in real time](#running-in-real-time)
- [What is left out](#what-is-left-out)
- [Sources](#sources)

## The idea: modes

Anything that rings, a string or a board, can be described as a sum of simple vibrations. Each has
one shape, one frequency and one rate at which it dies away. These are its *modes*. A string's modes
are its partials. One mode needs two numbers of memory and a handful of multiplications per sample:

```
w ← ρ·w − κ·x + force
x ← x + w
```

`x` is how far the mode is deflected, `w` how much it moved in the last step. `ρ` and `κ` are chosen
so that frequency and decay are exact at any sample rate. A piano has some 25,000 string modes when
everything rings, and 539 for the board.

Frequencies, decay rates and the strength of every coupling are computed from physical quantities:
lengths, thicknesses, tensions, masses, stiffnesses. They live in
[`instrument.rs`](../crates/piano-engine/src/instrument.rs) and
[`geometry.rs`](../crates/piano-engine/src/geometry.rs), with a source or a reason next to each.

## Strings

[`instrument.rs`](../crates/piano-engine/src/instrument.rs),
[`tables.rs`](../crates/piano-engine/src/tables.rs),
[`along.rs`](../crates/piano-engine/src/along.rs)

- **Stiffness.** Steel wire resists bending, so its partials are a little sharper than exact
  multiples, more with each partial. That is part of what makes a piano sound like a piano.
- **Two directions.** Each string swings up and down and from side to side. The two are slightly out
  of tune with each other and reach the board in different ways: up and down pushes it, sideways
  rocks the bridge.
- **Three strings per key**, tuned about two cents apart. They start together, push the board hard
  and lose energy fast. Then they drift apart, work against each other, and what is left dies slowly.
- **Loss.** Air drag, the wire's own friction, and a floor whose size was fitted to recordings of a
  real grand.
- **Tension.** A string that swings widely is stretched twice per swing. Loud notes start a trace
  sharp, and the string pulls the bridge along its own length. That gives the bass its growl
  *between* the partials.

## Hammers

[`hammer.rs`](../crates/piano-engine/src/hammer.rs)

A hammer is a mass with a felt spring that gets stiffer the more it is pressed:

```
force = K · (compression)^p · (1 + loss · speed)
```

Hammer and strings are solved together in every sample while they touch. How long they touch, whether
the hammer bounces, and how much brighter a loud note gets are results, not settings. A hammer that
meets a string already moving behaves differently from one that meets a still one, so fast repeats
are never identical.

Key velocity 72 (a medium touch) throws the hammer at 1.8 m/s, 127 at 6 m/s.

## The bridge

[`kernels.rs`](../crates/piano-engine/src/kernels.rs)

Two bridges carry the strings. They are represented by 16 points, and each key sits between two of
them. In every sample the strings' pull goes to the points, from there into the board's modes, and
the board's movement comes back to every string. The same weights are used both ways, so energy is
neither made nor lost there. Tests check that.

## The soundboard

[`crates/piano-soundboard`](../crates/piano-soundboard)

The board is computed once, ahead of time, by a separate program that takes a few minutes. It writes
[`assets/soundboard.bin`](../assets/soundboard.bin), 136 KB, which the engine carries with it.

1. The board is a plate of spruce in the outline of a concert grand, 6 mm thick at the rim and 9 mm
   in the middle, with ribs glued across the grain and two maple bridges.
2. It is cut into a grid of 2 cm squares, about 5,600 moving points. An eigenvalue solver finds its
   398 modes up to 3 kHz.
3. From 3 to 12 kHz modes lie so close together that single ones no longer matter. 141 are drawn at
   random with the right density and strength.
4. For every mode the solver computes the sound at each microphone. Below 600 Hz it uses boundary
   elements: the board in its open case over the floor, where front and back partly cancel. Above
   800 Hz it treats the board as if it sat in a wall. In between it blends. The open lid reflects.

## Dampers and pedals

[`action.rs`](../crates/piano-engine/src/action.rs)

A damper adds loss to its strings, more or less depending on how far it has come down, so half
pedalling works. Damped strings are not switched off: they still tremble under the felt when the
board shakes them. That is audible as the wooden body under high notes. The top 17 keys have no
dampers, as on a real piano.

Knocks of the keys and the thump of the pedal are short pushes on the board, not samples.

## Microphones, room, limiter

Three pairs of microphones are built into the board's data: **Player** at the pianist's ears,
**Close** inside the case over the strings, **Room** out in front of the open side. By default
you hear Player and Close.

- [`room.rs`](../crates/piano-engine/src/room.rs) puts a small hall around it: sixteen echo lines
  feeding each other, 10 dB under the direct sound, 0.9 s long.
- [`limiter.rs`](../crates/piano-engine/src/limiter.rs) keeps the loudest chords from clipping (in
  the app and the plugin only).

## Running in real time

- String and board loops are written for AVX2, with a plain version for other processors. Both give
  exactly the same output, bit for bit.
- Strings that have come to rest are left out until something moves them again.
- The audio thread never allocates memory, waits or reads files. Tests enforce this.
- Changing the tuning or quality builds new tables in the background and swaps them in.

## What is left out

Known gaps, roughly by how much they matter:

- **Soft high notes are too quiet**, and high notes in general fade too fast.
- **From C5 up the hammers are softer than measured ones.** With the measured stiffness the notes
  come out too bright. Something else in a real piano must keep them down; the soft felt stands in
  for it.
- **The bass is thin between 700 and 1400 Hz**, and strong in the fundamental.
- The bridge has 16 points. Above about 1 kHz a real board differs from key to key in ways these
  points cannot follow.
- Duplex scale (the short string ends that ring along), the iron plate, and the case's own
  vibration are missing.
- The air's back-pressure on the board is left out.

[measurements.md](measurements.md) puts numbers on this.

## Sources

The model stands on published work. The main ones:

- A. Chaigne and A. Askenfelt, "Numerical simulations of piano strings", *J. Acoust. Soc. Am.* 95 (1994)
- A. Askenfelt and E. Jansson, "From touch to string vibrations. II", *J. Acoust. Soc. Am.* 88 (1990)
- C. Issanchou, S. Bilbao, J.-L. Le Carrou, C. Touzé and O. Doaré, *J. Sound Vib.* 393 (2017), with
  the string losses of C. Valette and C. Cuesta, *Mécanique de la corde vibrante* (1993)
- J. Bensa, S. Bilbao, R. Kronland-Martinet and J. O. Smith, "The simulation of piano string
  vibration", *J. Acoust. Soc. Am.* 114 (2003)
- B. Bank and L. Sujbert, on the generation of longitudinal vibrations in piano strings,
  *J. Acoust. Soc. Am.* 117 (2005)
- D. Russell and T. Rossing, "Testing the nonlinearity of piano hammers using residual shock
  spectra", *Acustica* 84 (1998)
- W. Goebl and R. Bresin, "Measurement and reproduction accuracy of computer-controlled grand
  pianos", *J. Acoust. Soc. Am.* 114 (2003)
- K. Ege, X. Boutillon and M. Rébillat, "Vibroacoustics of the piano soundboard", *J. Sound Vib.* 332
  (2013)
- *Five lectures on the acoustics of the piano*, KTH, Stockholm (1990)

More are cited in the code, next to the number they support.
