# Third-party code

Everything in this repository is under the [BSD Zero Clause License](LICENSE): the code, the
computed soundboard (`assets/soundboard.bin`), the MIDI files, the sound examples and the
pictures. The music is either in the public domain (Bach, Satie, Schumann, Chopin, Joplin,
Pejačević) or was written for this project (*Slow Orbit* and the short demonstrations).

The notes of the pieces by Satie, Schumann, Chopin, Joplin and Pejačević come from editions of the
[Mutopia Project](https://www.mutopiaproject.org/) that their editors placed in the public domain.
Dynamics, pedalling and tempo were added for the recordings here, and a few repeats and notes were
corrected.

Building it downloads libraries that keep their own licenses. They matter when you pass on a
**built program**: most of them ask that their license text goes with it. To list them all:

```
cargo tree -p piano-plugin -e normal --prefix none -f "{p} {l}"
```

The default build uses these licenses (checked with the versions in `Cargo.lock`, on Windows):

| License | Used by |
|---|---|
| MIT, Apache-2.0, or a choice that includes one of them | nearly everything, among it `egui`, `cpal`, `rustfft`, `clap`, `faer` |
| ISC | `nih_plug` and its parts (plugin formats, standalone program), `libloading` |
| BSL-1.0 | `clipboard-win`, `error-code` |
| MPL-2.0 | `triple_buffer` (used unchanged) |
| Unlicense | `midly` (command-line tool only) |
| OFL-1.1 and the Ubuntu font licence | the fonts inside `epaint_default_fonts` |

None of these stops you from using, changing or selling a program built from this repository.

## VST3 is different

The VST3 format is **off by default**. The bindings it needs (`vst3-sys`) are under the **GPLv3**,
so a plugin built with `--features vst3` may only be passed on under the terms of the GPLv3. The
standalone program and the CLAP plugin do not contain that code. For your own use at home the
difference does not matter.

VST is a trademark of Steinberg Media Technologies GmbH.
