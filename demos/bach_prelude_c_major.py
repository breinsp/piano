"""Writes demos/bach-prelude-c-major.mid: J. S. Bach, Prelude in C major, BWV 846
(The Well-Tempered Clavier, book 1; public domain), as a performance for the piano engine.

Run from the repository root:  python demos/bach_prelude_c_major.py
Then:  target/release/piano render --midi demos/bach-prelude-c-major.mid --out out/demo/bach-prelude.wav --tail 5
"""

import random
import struct
import sys
from pathlib import Path

PPQ = 480
BPM = 68.0
SIXTEENTH = PPQ // 4

# Bars 1 to 32: five notes each, played as 1 2 3 4 5 3 4 5, twice per bar.
BARS = """
C4 E4 G4 C5 E5
C4 D4 A4 D5 F5
B3 D4 G4 D5 F5
C4 E4 G4 C5 E5
C4 E4 A4 E5 A5
C4 D4 F#4 A4 D5
B3 D4 G4 D5 G5
B3 C4 E4 G4 C5
A3 C4 E4 G4 C5
D3 A3 D4 F#4 C5
G3 B3 D4 G4 B4
G3 Bb3 E4 G4 C#5
F3 A3 D4 A4 D5
F3 Ab3 D4 F4 B4
E3 G3 C4 G4 C5
E3 F3 A3 C4 F4
D3 F3 A3 C4 F4
G2 D3 G3 B3 F4
C3 E3 G3 C4 E4
C3 G3 Bb3 C4 E4
F2 F3 A3 C4 E4
F#2 C3 A3 C4 Eb4
Ab2 F3 B3 C4 D4
G2 F3 G3 B3 D4
G2 E3 G3 C4 E4
G2 D3 G3 C4 F4
G2 D3 G3 B3 F4
G2 Eb3 A3 C4 F#4
G2 E3 G3 C4 G4
G2 D3 G3 C4 F4
G2 D3 G3 B3 F4
C2 C3 G3 Bb3 E4
""".split("\n")
BARS = [line.split() for line in BARS if line.strip()]

# Bars 33 and 34: sixteen sixteenths each, the two bass notes held under the run.
BAR_33 = "C2 C3 F3 A3 C4 F4 C4 A3 C4 A3 F3 A3 F3 D3 F3 D3".split()
BAR_34 = "C2 B2 G4 B4 D5 F5 D5 B4 D5 B4 G4 B4 D4 F4 E4 D4".split()
FINAL_CHORD = "C2 C3 E4 G4 C5".split()

# How loud each bar is (MIDI velocity of the upper notes): a gentle rise through the first
# phrase, a swell into the diminished bars, a long build over the dominant pedal, and a quiet close.
LOUDNESS = [
    54, 56, 58, 56,          # 1-4
    58, 60, 62, 60,          # 5-8
    58, 61, 60,              # 9-11
    63, 61, 63, 60,          # 12-15
    58, 56, 57, 55,          # 16-19
    57, 60, 64, 66,          # 20-23
    62, 63, 65, 67,          # 24-27
    70, 72, 71, 69,          # 28-31
    64,                      # 32
]

STEP = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}


def midi_number(name):
    letter, rest = name[0], name[1:]
    shift = 0
    while rest[0] in "#b":
        shift += 1 if rest[0] == "#" else -1
        rest = rest[1:]
    return 12 * (int(rest) + 1) + STEP[letter] + shift


def varlen(value):
    out = [value & 0x7F]
    value >>= 7
    while value:
        out.append((value & 0x7F) | 0x80)
        value >>= 7
    return bytes(reversed(out))


def main():
    rng = random.Random(846)
    events = []  # (tick, order, bytes); order keeps offs before pedal before ons on one tick

    def note(tick, length, name, velocity):
        key = midi_number(name)
        velocity = max(1, min(127, round(velocity + rng.uniform(-2.5, 2.5))))
        start = max(0, tick + rng.randint(-4, 4))  # a few milliseconds of human spread
        events.append((start, 2, bytes([0x90, key, velocity])))
        events.append((start + length, 0, bytes([0x80, key, 64])))

    def pedal(tick, down):
        events.append((tick, 1, bytes([0xB0, 64, 127 if down else 0])))

    def change_pedal(bar_start):
        # Lift on the bar line, press again once the new bass note sounds.
        pedal(bar_start, False)
        pedal(bar_start + 60, True)

    tick = PPQ  # one beat of silence first
    pedal(tick + 60, True)
    for index, names in enumerate(BARS):
        if index:
            change_pedal(tick)
        loud = LOUDNESS[index]
        for half in range(2):
            t = tick + half * 8 * SIXTEENTH
            soften = 0 if half == 0 else -3
            note(t, 8 * SIXTEENTH - 10, names[0], loud + 7 + soften)
            note(t + SIXTEENTH, 7 * SIXTEENTH - 10, names[1], loud + 1 + soften)
            for step, which in enumerate([2, 3, 4, 2, 3, 4]):
                accent = 2 if which == 4 else 0
                note(t + (2 + step) * SIXTEENTH, SIXTEENTH + 20, names[which], loud - 2 + accent + soften)
        tick += 16 * SIXTEENTH

    # Bars 33 and 34 slow down toward the final chord.
    for names, loud, slow_from, slow_to in [(BAR_33, 62, 1.0, 1.12), (BAR_34, 57, 1.12, 1.75)]:
        change_pedal(tick)
        lengths = [round(SIXTEENTH * (slow_from + (slow_to - slow_from) * i / 15)) for i in range(16)]
        bar_length = sum(lengths)
        t = tick
        for i, name in enumerate(names):
            if i == 0:
                note(t, bar_length - 10, name, loud + 7)
            elif i == 1:
                note(t, bar_length - lengths[0] - 10, name, loud + 2)
            else:
                note(t, lengths[i] + 20, name, loud - 2 - i * 0.6)
            t += lengths[i]
        tick += bar_length

    # A breath, then the last chord, rolled very slightly from the bass up and left to ring.
    tick += SIXTEENTH
    change_pedal(tick)
    for i, name in enumerate(FINAL_CHORD):
        note(tick + i * 14, 12 * PPQ, name, 50 - i)
    end = tick + 12 * PPQ
    pedal(end, False)

    events.sort(key=lambda e: (e[0], e[1]))
    track = bytearray()
    track += varlen(0) + bytes([0xFF, 0x51, 0x03]) + struct.pack(">I", round(60_000_000 / BPM))[1:]
    track += varlen(0) + bytes([0xFF, 0x58, 0x04, 4, 2, 24, 8])
    last = 0
    for when, _, data in events:
        track += varlen(when - last) + data
        last = when
    track += varlen(0) + bytes([0xFF, 0x2F, 0x00])

    out = Path(__file__).with_name("bach-prelude-c-major.mid")
    out.write_bytes(b"MThd" + struct.pack(">IHHH", 6, 0, 1, PPQ) + b"MTrk" + struct.pack(">I", len(track)) + bytes(track))
    seconds = end / PPQ * 60.0 / BPM
    print(f"{out}: {len(BARS) + 3} bars, {sum(1 for e in events if e[2][0] == 0x90)} notes, {seconds:.0f} s")


if __name__ == "__main__":
    sys.exit(main())
