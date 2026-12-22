# How close is it to a real piano?

Close in some ways, audibly off in others. This page lists the numbers for both.

Single notes come first. As long as single notes do not fit, whole pieces cannot either.

**The real piano** is a Steinway & Sons model B, recorded note by note at the
[University of Iowa](https://theremin.music.uiowa.edu/mispiano.html): played mezzo-forte, two
microphones 8 inches above the strings, in a normal room. The recordings are not part of this
repository. Three things differ from our side and limit how far the numbers can be pushed: where the
microphones hang, the room, and which key velocity "mezzo-forte" is. We use 72.

It is also only *one* piano. Another Steinway would differ too.

## Single notes

Medians over each octave, in dB. `level` is against the octave C4 to B4. `p1`, `p2-5` and `p6-15`
are the shares of the first second's power in the fundamental, in partials 2 to 5 and in 6 to 15.

| Octave | | level | after 2 s | after 5 s | p1 | p2-5 | p6-15 |
|---|---|---|---|---|---|---|---|
| C2–B2 | real | 0.4 | −16.2 | −24.6 | −12.8 | −2.0 | −5.8 |
| | ours | 0.7 | −16.3 | −24.6 | −4.9 | −2.3 | −13.0 |
| C3–B3 | real | −0.4 | −20.0 | −27.7 | −5.7 | −2.2 | −8.8 |
| | ours | −1.2 | −17.0 | −24.2 | −3.8 | −2.5 | −19.3 |
| C4–B4 | real | 0.0 | −26.8 | −35.6 | −1.1 | −6.4 | −27.1 |
| | ours | 0.0 | −23.7 | −37.8 | −1.2 | −6.3 | −28.4 |
| C5–B5 | real | −2.3 | −24.0 | −40.0 | −0.1 | −15.5 | −46.1 |
| | ours | −4.4 | −26.4 | −50.7 | −0.2 | −12.9 | −41.8 |
| C6–B6 | real | −7.0 | −28.6 | −44.6 | 0.0 | −34.4 | −57.7 |
| | ours | −9.1 | −37.0 | −75.4 | 0.0 | −31.0 | −80.3 |

What fits: how loud the octaves are against each other (within about 2 dB), how long the lower notes
last, the colour of the middle octave.

What does not: the bass has 8 dB too much fundamental, partials 6 to 15 are 7 to 10 dB too weak from
C2 to B3, and high notes die away too soon.

To repeat this, download the mezzo-forte piano notes from the page above and run:

```
cargo build --release -p piano-cli
python tools/compare_with_piano.py target/release/piano PATH/TO/RECORDINGS --takes
```

It takes a minute or two. With `--takes` it also writes one sound file per key that plays the real
note, then ours.

## The blow

**Hammer speed.** Two computer-controlled grands, a Yamaha and a Bösendorfer, throw their hammers at
1.6 and 1.7 m/s at key velocity 72 (Goebl and Bresin 2001, 2003). Ours: 1.8.

**Loud against soft.** How much the peak grows from key velocity 40 to 72 / 100 / 110, dB. The
pianos' figures are read off a plot, to about 1 dB:

| Note | ours | Yamaha | Bösendorfer |
|---|---|---|---|
| G2 | 12.6 / 19.8 / 22.1 | 13 / 23 / 26 | 11.5 / 21 / 24 |
| C4 | 14.3 / 21.3 / 23.2 | 12 / 21.5 / 24 | 12.5 / 20.5 / 23 |
| C5 | 15.3 / 22.7 / 24.8 | 12 / 21 / 23 | 11.5 / 20.5 / 22 |

From C6 up soft notes are too quiet: G6 grows by 20 dB from 40 to 72, the two pianos by 13.

**Contact time.** At 2.8 m/s the hammers stay on the strings of C5, C6 and C7 for as long as
Askenfelt and Jansson (1990) measured, 1.44, 1.14 and 0.62 ms, within 0.1 ms.

**Felt.** From A2 to A4 and from A6 up the felt follows thirteen hammers of a Steinway D struck
against a force gauge (Russell and Rossing 1998). From C5 to F6 it is softer than those, on purpose:
with the measured stiffness the notes come out 5 to 7 dB too rich in overtones. The cause is not
known.

## The strings

The strings' loss is one law for all of them: air drag, the wire's own friction, and a floor
`σ = π·f₁·1.75e-4·(f/f₁)^0.85`. The floor's two numbers are fitted to how the partials of the real
notes die away, over 60 keys and two stretches of time at once. If keys are left out at random, the
exponent stays between 0.77 and 0.93.

The recordings used run from C2 to B6. Below and above, the law is carried on and has not been
checked.

The three strings of a key lie about 2 cents apart. That agrees with the slow beat in the
recordings, and with what listeners preferred in Kirk's experiment (1959).

## The soundboard

| | ours | measured on concert grands |
|---|---|---|
| First modes, Hz | 64.6, 87.3, 114.5, 124.3 | 62, 90, 105, 127 (Wogram); "around 60" (Conklin) |
| Loss up to 1.2 kHz | 2.6 % | 2.3 % (Ege et al. 2013, an upright) |

## Set by choice, not by measurement

- How fast dampers stop a note (125 to 195 dB per second).
- The room: 10 dB under the direct sound, 0.9 s.
- The balance of the microphone pairs.
- How loud the action and pedal noises are.

## Speed

`target/release/piano bench` prints this for your computer. On the machine it was developed on, one
core, 48 kHz, quality Standard:

| Case | Times faster than real time |
|---|---|
| One note | 4.3 |
| Ten-note chord | 2.7 |
| Pedal down, 30 notes ringing | 1.3 |

The last one is tight: a single block can come too late and crackle. A larger buffer or quality
"Eco" helps.
