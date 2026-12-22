"""Writes demos/slow-orbit.mid: "Slow Orbit", an original piece written for the piano engine.

A slow, cinematic, minimalist piece in D dorian (white keys only): a three-note figure high on
the keyboard turns over a cycle of four chords while the left hand grows from bare fifths to
full bass octaves, then everything falls away. It quotes no existing work. It is written to
use the whole instrument: the lowest octave, the top octave, soft and loud playing, long pedals.

Run from the repository root:  python demos/slow_orbit.py
Then:  target/release/piano render --midi demos/slow-orbit.mid --out out/demo/slow-orbit.wav --tail 6
"""

import random
import struct
import sys
from pathlib import Path

PPQ = 480
BPM = 72.0
EIGHTH = PPQ // 2
BAR = 8 * EIGHTH

# One cycle: four chords of two bars each. For each chord: the bass note, its octave partner,
# the left hand's four notes, the three notes of the high figure, and the spark in the climax.
CYCLE = [
    ("D2", "D1", "D3 A3 D4 F4", "A5 D6 E6", "A7"),
    ("F2", "F1", "F3 A3 C4 F4", "A5 C6 E6", "C8"),
    ("A1", "A0", "A2 E3 A3 C4", "G5 C6 E6", "A7"),
    ("G1", "G2", "D3 G3 B3 D4", "G5 B5 D6", "B7"),
]
CYCLE = [(bass, partner, left.split(), figure.split(), spark) for bass, partner, left, figure, spark in CYCLE]

# The figure plays its notes 1 2 3 1 2 3 2 3: eighths grouped three, three and two.
FIGURE_ORDER = [0, 1, 2, 0, 1, 2, 1, 2]
GROUP_STARTS = (0, 3, 6)

# The two strains of the tune, per chord: (beat it starts on, beats it lasts, note).
STRAIN_1 = [
    [(0, 3, "F4"), (3, 1, "E4"), (4, 2, "D4"), (6, 2, "A4")],
    [(0, 3, "G4"), (3, 1, "F4"), (4, 4, "E4")],
    [(0, 3, "C5"), (3, 1, "B4"), (4, 2, "A4"), (6, 2, "E4")],
    [(0, 3, "B4"), (3, 1, "A4"), (4, 2, "G4"), (6, 2, "D4")],
]
STRAIN_2 = [
    [(0, 2, "A4"), (2, 2, "D5"), (4, 3, "F5"), (7, 1, "E5")],
    [(0, 2, "A4"), (2, 2, "C5"), (4, 3, "E5"), (7, 1, "D5")],
    [(0, 2, "C5"), (2, 2, "E5"), (4, 3, "A5"), (7, 1, "G5")],
    [(0, 2, "D5"), (2, 2, "G5"), (4, 3, "B5"), (7, 1, "A5")],
]

# One pass through the cycle per section. `loud` is the velocity at its first and last chord;
# `figure` is how many octaves up the figure plays for each chord (None: silent).
SECTIONS = [
    dict(loud=(38, 44), figure=(None, 0, 0, 0), left="fifths"),
    dict(loud=(48, 54), figure=(0, 0, 0, 0), left="broken"),
    dict(loud=(56, 62), figure=(0, 0, 0, 0), left="broken", tune=STRAIN_1),
    dict(loud=(66, 88), figure=(0, 0, 1, 1), left="eighths", tune=STRAIN_2, pedal_each_bar=True),
    dict(loud=(100, 104), figure=(1, 1, 1, 1), left="octaves", tune=STRAIN_2, doubled=True,
         sparks=True, pedal_each_bar=True),
    dict(loud=(46, 30), figure=(0, 0, 0, 0), left="fifths", tune=STRAIN_1, tune_up=1, tune_chords=2,
         slowing=True),
]
FINAL_CHORD = "D2 A2 D4 E4 A4".split()

STEP = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}


def midi_number(name):
    return 12 * (int(name[1:]) + 1) + STEP[name[0]]


def varlen(value):
    out = [value & 0x7F]
    value >>= 7
    while value:
        out.append((value & 0x7F) | 0x80)
        value >>= 7
    return bytes(reversed(out))


def main():
    rng = random.Random(72)
    events = []  # (tick, order, bytes); order keeps offs before pedal before ons on one tick

    def note(tick, length, key, velocity):
        velocity = max(1, min(127, round(velocity + rng.uniform(-2.5, 2.5))))
        start = max(0, tick + rng.randint(-4, 4))  # a few milliseconds of human spread
        events.append((start, 2, bytes([0x90, key, velocity])))
        events.append((start + length, 0, bytes([0x80, key, 64])))

    def pedal(tick, down):
        events.append((tick, 1, bytes([0xB0, 64, 127 if down else 0])))

    def change_pedal(tick):
        # Lift on the bar line, press again once the new notes sound.
        pedal(tick, False)
        pedal(tick + 60, True)

    tick = PPQ  # one beat of silence first
    pedal(tick + 60, True)
    for section_index, section in enumerate(SECTIONS):
        for chord_index, (bass, partner, left, figure, spark) in enumerate(CYCLE):
            first, last = section["loud"]
            loud = first + (last - first) * chord_index / 3
            bass, partner = midi_number(bass), midi_number(partner)
            left = [midi_number(name) for name in left]

            # Sixteen eighths; the last chord of the piece slows down as it goes.
            stretch = 0.9 if section.get("slowing") and chord_index == 3 else 0.0
            lengths = [round(EIGHTH * (1.0 + stretch * i / 15)) for i in range(16)]
            starts = [tick + sum(lengths[:i]) for i in range(17)]  # starts[16] is the end
            span = starts[16] - tick

            if section_index or chord_index:
                change_pedal(tick)
            if section.get("pedal_each_bar"):
                change_pedal(starts[8])

            up = section["figure"][chord_index]
            if up is not None:
                for i in range(16):
                    step = i % 8
                    accent = 4 if step in GROUP_STARTS else 0
                    key = midi_number(figure[FIGURE_ORDER[step]]) + 12 * up
                    note(starts[i], lengths[i] - 10, key, loud - 8 + accent)

            style = section["left"]
            if style == "fifths":
                note(tick, span - 20, bass, loud)
                note(tick, span - 20, bass + 7, loud - 4)
            elif style == "broken":
                note(tick, span - 20, bass, loud + 4)
                for beat, which in enumerate([0, 1, 2, 1, 0, 1, 2, 1]):
                    note(starts[2 * beat], PPQ - 20, left[which], loud - 4)
            elif style == "eighths":
                for bar in (0, 8):
                    note(starts[bar], BAR - 20, bass, loud + 6)
                    note(starts[bar], BAR - 20, partner, loud + 2)
                    for step, which in enumerate([0, 1, 2, 3, 2, 1, 2, 3]):
                        note(starts[bar + step], EIGHTH - 10, left[which], loud - 6)
            elif style == "octaves":
                # The bass follows the figure's grouping: octave, fifth, upper octave.
                for bar in (0, 8):
                    note(starts[bar], 3 * EIGHTH - 10, bass, loud + 8)
                    note(starts[bar], 3 * EIGHTH - 10, partner, loud + 6)
                    note(starts[bar + 3], 3 * EIGHTH - 10, bass + 7, loud)
                    note(starts[bar + 6], 2 * EIGHTH - 10, bass + 12, loud + 2)

            tune = section.get("tune")
            if tune and chord_index < section.get("tune_chords", 4):
                for beat, beats, name in tune[chord_index]:
                    key = midi_number(name) + 12 * section.get("tune_up", 0)
                    note(starts[2 * beat], beats * PPQ - 20, key, loud + 6)
                    if section.get("doubled"):
                        note(starts[2 * beat], beats * PPQ - 20, key - 12, loud + 2)

            if section.get("sparks"):
                note(starts[8], PPQ, midi_number(spark), loud - 20)

            tick += span

    # A breath, then an open chord rolled from the bass up, and two last notes far above it.
    tick += EIGHTH
    change_pedal(tick)
    for i, name in enumerate(FINAL_CHORD):
        note(tick + i * 16, 12 * PPQ, midi_number(name), 46 - i)
    note(tick + 4 * PPQ, 6 * PPQ, midi_number("A6"), 34)
    note(tick + 6 * PPQ, 5 * PPQ, midi_number("E7"), 30)
    end = tick + 12 * PPQ
    pedal(end, False)

    events.sort(key=lambda e: (e[0], e[1]))
    down = set()
    for when, _, data in events:  # no key may be struck while it is still held
        if data[0] == 0x90:
            assert data[1] not in down, f"key {data[1]} struck while held, tick {when}"
            down.add(data[1])
        elif data[0] == 0x80:
            down.discard(data[1])

    track = bytearray()
    track += varlen(0) + bytes([0xFF, 0x51, 0x03]) + struct.pack(">I", round(60_000_000 / BPM))[1:]
    track += varlen(0) + bytes([0xFF, 0x58, 0x04, 4, 2, 24, 8])
    last = 0
    for when, _, data in events:
        track += varlen(when - last) + data
        last = when
    track += varlen(0) + bytes([0xFF, 0x2F, 0x00])

    out = Path(__file__).with_name("slow-orbit.mid")
    out.write_bytes(b"MThd" + struct.pack(">IHHH", 6, 0, 1, PPQ) + b"MTrk" + struct.pack(">I", len(track)) + bytes(track))
    seconds = end / PPQ * 60.0 / BPM
    keys = [e[2][1] for e in events if e[2][0] == 0x90]
    print(f"{out}: {8 * len(SECTIONS)} bars, {len(keys)} notes, keys {min(keys)} to {max(keys)}, {seconds:.0f} s")


if __name__ == "__main__":
    sys.exit(main())
