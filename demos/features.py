"""Writes three short demonstrations of what the model does, as MIDI files next to this script:

  touch.mid      the same chord six times, from very soft to very loud
  range.mid      every A from the lowest key up and the top C, then a run over the whole keyboard
  resonance.mid  a short chord three times: over silently held bass keys, over nothing, and with
                 the sustain pedal down. What rings on after it are strings nobody struck.

Run from the repository root:  python demos/features.py
Then, for example:  target/release/piano render --midi demos/touch.mid --out out/demo/touch.wav --tail 4
"""

import struct
from pathlib import Path

TICKS_PER_SECOND = 960  # 480 per quarter note at 120 beats per minute
NAMES = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}


def key(name):
    """MIDI number of a white key: C4 is 60."""
    return NAMES[name[0]] + 12 * (int(name[1:]) + 1)


class Track:
    def __init__(self):
        self.events = []

    def at(self, seconds, data):
        self.events.append((round(seconds * TICKS_PER_SECOND), len(self.events), bytes(data)))

    def note(self, start, length, name, velocity):
        self.at(start, [0x90, key(name), velocity])
        self.at(start + length, [0x80, key(name), 64])

    def pedal(self, seconds, down):
        self.at(seconds, [0xB0, 64, 127 if down else 0])

    def save(self, file):
        def varlen(n):
            out = [n & 0x7F]
            while n > 0x7F:
                n >>= 7
                out.append(0x80 | (n & 0x7F))
            return bytes(reversed(out))

        data = varlen(0) + bytes([0xFF, 0x51, 3]) + struct.pack(">I", 500_000)[1:]
        last = 0
        for tick, _, message in sorted(self.events):
            data += varlen(tick - last) + message
            last = tick
        data += varlen(0) + bytes([0xFF, 0x2F, 0])
        path = Path(__file__).with_name(file)
        path.write_bytes(b"MThd" + struct.pack(">IHHH", 6, 0, 1, 480) + b"MTrk" + struct.pack(">I", len(data)) + data)
        print(f"{path}: {last / TICKS_PER_SECOND:.0f} s")


def touch():
    t = Track()
    for i, velocity in enumerate([36, 52, 68, 84, 100, 120]):
        for name in ["C3", "G3", "C4", "E4", "G4"]:
            t.note(0.5 + 2.6 * i, 2.3, name, velocity)
    t.save("touch.mid")


def whole_range():
    t = Track()
    for i, name in enumerate(["A0", "A1", "A2", "A3", "A4", "A5", "A6", "A7", "C8"]):
        t.note(0.5 + 1.4 * i, 1.3, name, 78)
    # The run: a C major arpeggio over seven octaves with the pedal down, left to ring.
    start = 0.5 + 1.4 * 9 + 0.6
    t.pedal(start - 0.1, True)
    steps = [f"{n}{octave}" for octave in range(1, 8) for n in "CEG"] + ["C8"]
    for i, name in enumerate(steps):
        t.note(start + 0.085 * i, 0.3, name, 62 + round(30 * i / len(steps)))
    t.pedal(start + 0.085 * len(steps) + 5.0, False)
    t.save("range.mid")


def resonance():
    t = Track()
    chord = ["C4", "E4", "G4", "C5"]

    def strike(at):
        for name in chord:
            t.note(at, 0.25, name, 100)

    # At velocity 1 the hammers do not reach the strings: the keys are down, the dampers off.
    for name in ["C2", "G2", "C3"]:
        t.note(0.3, 5.2, name, 1)
    strike(1.5)
    strike(6.5)
    t.pedal(9.5, True)
    strike(10.0)
    t.pedal(16.0, False)
    t.save("resonance.mid")


if __name__ == "__main__":
    touch()
    whole_range()
    resonance()
