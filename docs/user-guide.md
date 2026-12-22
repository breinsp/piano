# User guide

- [Start the app](#start-the-app)
- [Play](#play)
- [Settings](#settings)
- [The spectrum](#the-spectrum)
- [No sound, crackles, high sample rates](#no-sound-crackles-high-sample-rates)
- [Use it in a DAW](#use-it-in-a-daw)
- [Render files from the command line](#render-files-from-the-command-line)

## Start the app

```
cargo run --release -p piano-plugin
```

The built program is `target/release/modal-grand` (`modal-grand.exe` on Windows). Started without
options it tries the default output device for a moment, then runs at that device's own sample rate
and prints one line naming device, rate and buffer size. If the device is not stereo, it takes the
first stereo device. Choosing a device, rate or buffer size yourself switches this off:

| Option | What it does |
|---|---|
| `--output-device <NAME>` | Which sound device to use. An empty name (`""`) lists them. |
| `--midi-input <NAME>` | Which MIDI keyboard to listen to. An empty name lists them. |
| `--sample-rate <HZ>`, `--period-size <SAMPLES>` | Rate and buffer size. Defaults: 48000 and 512. |
| `--backend dummy` | Run without any sound or MIDI device. |
| `--help` | All options. |

For example:

```
modal-grand --midi-input "Digital Piano" --period-size 256
```

## Play

**A MIDI keyboard** plays the piano with all three pedals: sustain (CC 64, with half-pedalling),
sostenuto (CC 66) and una corda (CC 67).

**The mouse:** click a key. The lower on the key, the louder the note. Drag across the keys to play
each in turn.

**The computer keyboard:** the bottom letter row from Z (Z S X D C V G B H N J M) plays one octave,
the top row with the digits from Q (Q 2 W 3 E R 5 T 6 Y 7 U I 9 O 0 P) the next.

- The arrow keys Up and Down move both rows by an octave. A faint bracket under the keys shows
  where they are.
- Space holds the sustain pedal.
- "Typed velocity" sets how loud these notes are.
- On a QWERTZ keyboard choose "QWERTZ" next to the octave buttons.
- Click the window once so that it gets the keys. Caps Lock must be off.

**The pedal buttons** hold a pedal down until clicked again. Their bars show where each pedal is,
also when MIDI moves it.

**"All notes off"** releases everything. Use it if a note hangs: on Windows the window is not told
when it loses the keyboard, so a key that was down when you switched windows stays down.

## Settings

Drag a slider, with Shift for fine steps. Double-click it to go back to the default. Click its value
to type one. Every setting is a plugin parameter, so a DAW can automate it.

| Setting | What it does |
|---|---|
| Volume | Output level, dB. |
| Velocity curve | How key velocity becomes hammer speed. Lower: soft playing gets louder. |
| Hammer hardness | Stiffness of the felt. Higher is brighter. |
| Strike point | Where the hammer hits the string, as a factor on the design. |
| A4, Stretch tuning, Unison width | Tuning: the reference pitch, how far octaves are stretched, how far apart the three strings of a note are tuned. |
| String decay | How long strings ring. |
| Soundboard damping | How fast the soundboard itself falls silent. |
| Bridge coupling | How strongly the strings drive the soundboard. |
| Mic: Player, Close, Room | Levels of three microphone pairs: at the pianist's ears, inside the piano, out in front. |
| Stereo width | 1 as the microphones hear it, 0 mono. |
| Reverb | Loudness of the small hall around the piano, 0 for none. |
| Action noise, Pedal noise | Knocks of the keys, thump and rustle of the pedal. |
| Quality | Eco, Standard or Ultra: how many vibrations per string are computed. |

**Load**, at the top, is the share of real time the last blocks took. Above 100 % the sound breaks
up. The heaviest case is the sustain pedal held through many notes, because every string that moves
costs time.

## The spectrum

The right half shows what the piano is sounding now, after the volume.

- **Upper plot:** level over frequency. The filled curve is now, the thin line the peak hold. The
  strongest peaks are labelled with frequency, nearest note with its offset in cents, and level,
  for example `261.7 Hz  C4 +1  -32 dB`. Point at the plot to read any place in it.
- **Lower plot:** the last 10 seconds, scrolling left. A held note is a stack of horizontal lines,
  one per partial.
- **Resolution:** Fine separates close peaks and low notes better, but reacts more slowly.
- **Range:** Full (20 Hz to 20 kHz), Low (20 to 500 Hz) or Mid (200 Hz to 5 kHz).
- **Hold** shows the peak hold, **Freeze** stops both plots.
- **Partials** marks where the engine puts the first 16 partials of the last four keys. Real
  strings are stiff, so their partials lie a little sharper than exact multiples, more with every
  step. The marks include that. Peaks between them come from other strings, the soundboard or the
  hammer.

## No sound, crackles, high sample rates

**No sound:** look at what the program prints. "falling back to the dummy audio backend" means no
device was opened. On Windows the sample rate must be the one set for the device in the Sound
settings (Properties, Advanced). Try another device from the list that `--output-device ""` prints,
and set the device to stereo.

**Crackles:** the computer is too slow for a moment. Use a larger buffer (`--period-size 1024`, or
the buffer size in a DAW) or set Quality to "Eco".

**Delay:** a limiter that keeps loud chords from clipping looks 1.5 ms ahead, so everything is 1.5 ms
late. The plugin reports this to its host.

**88.2 kHz and above:** the piano is computed at half the rate, or a quarter from 176.4 kHz up, and
raised to the host's rate by filters. Nothing changes below 20 kHz, it costs little more than
48 kHz, and it adds 0.4 to 0.8 ms of delay.

## Use it in a DAW

```
cargo xtask bundle piano-plugin --release
```

This writes the CLAP plugin to `target/bundled/Modal Grand.clap`. Copy it to the folder where your
DAW looks for CLAP plugins (Windows: `%COMMONPROGRAMFILES%\CLAP`) and let it rescan.

For VST3 as well:

```
cargo xtask bundle piano-plugin --release --features vst3
```

and copy `target/bundled/Modal Grand.vst3` to `%COMMONPROGRAMFILES%\VST3`. Read
[THIRD-PARTY.md](../THIRD-PARTY.md) before you pass a VST3 build on to others: it falls under the
GPLv3.

> The plugins build and use the same code as the app, but they have not been tried in a DAW yet.
> If you do, please open an issue and say how it went.

On Windows a click on the plugin's window takes the computer keyboard from the host until you click
the host again. Until then Space is the sustain pedal, not play and stop.

## Render files from the command line

```
cargo build --release
target/release/piano render --midi demos/slow-orbit.mid --out slow-orbit.wav --tail 6
target/release/piano render --notes 48,55,64 --velocity 0.6 --hold 4 --out chord.wav
```

The WAV files are 32-bit float and are not limited, so a loud piece may go over full scale: turn it
down in your editor, nothing is lost. `--quality ultra`, `--rate 96000`, `--mics 1,1,0` (player,
close, room) and `--room 0` do what the settings in the app do. `piano --help` lists the other
commands; [development.md](development.md#tools) describes them.
