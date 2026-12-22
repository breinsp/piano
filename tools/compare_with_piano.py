"""Measure the engine's single notes against recordings of a real grand piano.

usage: python tools/compare_with_piano.py PIANO_EXE RECORDINGS [--out DIR] [--jobs N] [--takes]

  PIANO_EXE    target/release/piano (or piano.exe)
  RECORDINGS   folder with the mezzo-forte notes of the University of Iowa's "Musical Instrument
               Samples", files named Piano.mf.C4.aiff and so on. They are not part of this
               repository: https://theremin.music.uiowa.edu/mispiano.html
  --out DIR    where the report and the renders go (default: out/compare)
  --jobs N     notes rendered at the same time (default: 4)
  --takes      also write one WAV per key to listen to: the real note, then ours, equally loud

Needs Python 3.8 or newer and numpy. Run it from the repository root.

The recorded piano is a Steinway & Sons model B, one held note per file, two microphones 8 inches
above the strings. Ours is struck at key velocity 72. Three things are not the same and limit how
far the numbers can be pushed: where the microphones hang, the room, and what "mf" is in key
velocity.
"""
import argparse
import os
import struct
import subprocess
from concurrent.futures import ThreadPoolExecutor

import numpy as np

FLATS = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"]
LOW, HIGH = 36, 95            # C2 to B6
VELOCITY = 72
STRIKE, HOLD = 0.5, 8.0       # s, in our renders
RATE = 48000                  # Hz, of the takes to listen to
FIGURES = [
    ("level", "loudness of the first half second against the median of C4 to B4 (dB)"),
    ("early", "how fast the fundamental falls from 0.06 to 0.4 s after the strike (dB/s)"),
    ("late", "the same from 1.3 to 2.5 s (dB/s)"),
    ("fall 2 s", "the whole note (20 Hz to 10 kHz) 2 s after the strike against its start (dB)"),
    ("fall 5 s", "the same after 5 s (dB)"),
    ("p1", "share of the first second's power in the fundamental (dB)"),
    ("p2-5", "in partials 2 to 5 (dB)"),
    ("p6-15", "in partials 6 to 15, up to 10 kHz (dB)"),
]


def name(note):
    return f"{FLATS[note % 12]}{note // 12 - 1}"


def read_aiff(path):
    """Sample rate and samples (frames, channels) of a 16-bit AIFF file."""
    data = open(path, "rb").read()
    if data[:4] != b"FORM" or data[8:12] != b"AIFF":
        raise ValueError(f"{path}: not an AIFF file")
    at, channels, rate, samples = 12, 0, 0, None
    while at + 8 <= len(data):
        kind, size = data[at:at + 4], struct.unpack(">I", data[at + 4:at + 8])[0]
        body = data[at + 8:at + 8 + size]
        if kind == b"COMM":
            channels, _, bits = struct.unpack(">hIh", body[:8])
            if bits != 16:
                raise ValueError(f"{path}: {bits} bits per sample, only 16 are read")
            # The rate is an 80-bit float.
            exponent, mantissa = struct.unpack(">HQ", body[8:18])
            rate = mantissa * 2.0 ** (exponent - 16383 - 63)
        elif kind == b"SSND":
            offset = struct.unpack(">I", body[:4])[0]
            samples = np.frombuffer(body[8 + offset:], ">i2")
        at += 8 + size + (size & 1)
    samples = samples[:len(samples) // channels * channels]
    return rate, samples.reshape(-1, channels) / 32768.0


def read_wav(path):
    """Sample rate and samples (frames, channels) of a 32-bit float WAV file, as `piano` writes it."""
    data = open(path, "rb").read()
    at, channels, rate = 12, 0, 0
    while at + 8 <= len(data):
        kind, size = data[at:at + 4], struct.unpack("<I", data[at + 4:at + 8])[0]
        if kind == b"fmt ":
            _, channels, rate = struct.unpack("<HHI", data[at + 8:at + 16])
        elif kind == b"data":
            samples = np.frombuffer(data[at + 8:at + 8 + size], "<f4")
            return rate, samples.reshape(-1, channels).astype(float)
        at += 8 + size + (size & 1)
    raise ValueError(f"{path}: no samples")


def write_wav(path, x):
    pcm = np.clip(np.round(x * 32767.0), -32768, 32767).astype("<i2").tobytes()
    channels = x.shape[1]
    head = struct.pack("<IHHIIHH", 16, 1, channels, RATE, RATE * channels * 2, channels * 2, 16)
    with open(path, "wb") as f:
        f.write(b"RIFF" + struct.pack("<I", 36 + len(pcm)) + b"WAVEfmt " + head + b"data" + struct.pack("<I", len(pcm)) + pcm)


def write_midi(path, note):
    def length(n):
        out = [n & 0x7F]
        while n := n >> 7:
            out.append(0x80 | (n & 0x7F))
        return bytes(reversed(out))
    ticks = 960               # per second: 480 per quarter at 120 bpm
    track = length(0) + bytes([0xFF, 0x51, 3]) + (500000).to_bytes(3, "big")
    track += length(int(STRIKE * ticks)) + bytes([0x90, note, VELOCITY])
    track += length(int(HOLD * ticks)) + bytes([0x80, note, 64])
    track += length(ticks) + bytes([0xFF, 0x2F, 0])
    with open(path, "wb") as f:
        f.write(b"MThd" + struct.pack(">IHHH", 6, 0, 1, 480) + b"MTrk" + struct.pack(">I", len(track)) + track)


def onset(x, rate, start, end):
    """First moment from `start` to `end` (s) at which the power is within 20 dB of its peak there."""
    part = x[int(start * rate):int(end * rate)]
    n, hop = int(0.010 * rate), int(0.002 * rate)
    power = np.array([(part[i:i + n] ** 2).sum() for i in range(0, len(part) - n, hop)])
    return start + (int(np.argmax(power >= power.max() * 0.01)) * hop + n) / rate


def db(power):
    return 10.0 * np.log10(power + 1e-30)


def band(part, rate, low, high):
    """Power between two frequencies, all channels together."""
    window = np.hanning(len(part))[:, None]
    power = (np.abs(np.fft.rfft(part * window, axis=0)) ** 2).sum(axis=1) / len(part) ** 2
    f = np.fft.rfftfreq(len(part), 1.0 / rate)
    return power[(f >= low) & (f < high)].sum()


def measure(x, rate, start, f0, recorded):
    """The figures of FIGURES. In a recording, those that would read its noise and not the note are
    left out (nan)."""
    cut = lambda a, b: x[int((start + a) * rate):int((start + b) * rate)]
    half = max(0.03 * f0, 12.0)
    times = np.arange(0.05, 2.55, 0.0107)
    tone = np.array([db(band(cut(t - 0.0425, t + 0.0425), rate, f0 - half, f0 + half)) for t in times])
    slope = lambda a, b: np.polyfit(times[(times >= a) & (times <= b)], tone[(times >= a) & (times <= b)], 1)[0]
    early, late = slope(0.06, 0.40), slope(1.3, 2.5)

    whole = lambda a, b: db(band(cut(a, b), rate, 20.0, 10000.0))
    begin, after2, after5 = whole(0.06, 0.16), whole(1.8, 2.2), whole(4.8, 5.2)
    second = cut(0.1, 1.0)
    total = band(second, rate, 20.0, 10000.0)
    share = lambda a, b: db(band(second, rate, a * f0, min(b * f0, 10000.0)) / total)
    level = db((cut(0.0, 0.5) ** 2).mean())
    upper = share(5.5, 15.5) if 5.5 * f0 < 10000.0 else np.nan
    out = [level, early, late, after2 - begin, after5 - begin, share(0.7, 1.5), share(1.5, 5.5), upper]

    before = x[max(0, int((start - 0.35) * rate)):int((start - 0.05) * rate)]
    if recorded and len(before) > 0.1 * rate:
        end = tone[(times >= 1.8) & (times <= 2.2)].mean()
        if end - db(band(before, rate, f0 - half, f0 + half)) < 10.0:
            out[2] = np.nan
        noise = db(band(before, rate, 20.0, 10000.0))
        out[3] = out[3] if after2 - noise >= 6.0 else np.nan
        out[4] = out[4] if after5 - noise >= 6.0 else np.nan
        top = min(15.5 * f0, 10000.0)
        if 5.5 * f0 < top and db(band(second, rate, 5.5 * f0, top)) - db(band(before, rate, 5.5 * f0, top)) < 6.0:
            out[7] = np.nan
    return out


def take(x, rate, start):
    """Six seconds of a note at RATE, faded in and out, as loud as every other take."""
    part = x[int((start - 0.05) * rate):int((start + 6.4) * rate)].copy()
    n, m = int(0.004 * rate), int(0.4 * rate)
    part[:n] *= np.linspace(0.0, 1.0, n)[:, None]
    part[-m:] *= (0.5 + 0.5 * np.cos(np.linspace(0.0, np.pi, m)))[:, None]
    if rate != RATE:
        size = int(round(len(part) * RATE / rate))
        spectrum = np.fft.rfft(part, axis=0)
        new = np.zeros((size // 2 + 1, part.shape[1]), complex)
        k = min(len(spectrum), len(new))
        new[:k] = spectrum[:k]
        part = np.fft.irfft(new, size, axis=0) * (size / len(part))
    return part / np.sqrt((part[:RATE] ** 2).mean())


def median(rows, keys, figure):
    values = [rows[k][figure] for k in keys if k in rows and not np.isnan(rows[k][figure])]
    return np.median(values) if values else np.nan


def text(value):
    return "" if np.isnan(value) else f"{value:.1f}"


def main():
    p = argparse.ArgumentParser(description="Measure the engine's single notes against a real grand.")
    p.add_argument("piano")
    p.add_argument("recordings")
    p.add_argument("--out", default="out/compare")
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--takes", action="store_true")
    a = p.parse_args()
    exe = os.path.abspath(a.piano)
    file = lambda k: os.path.join(a.recordings, f"Piano.mf.{name(k)}.aiff")
    keys = [k for k in range(LOW, HIGH + 1) if os.path.exists(file(k))]
    if not keys:
        raise SystemExit(f"no recordings named like {file(60)}")
    os.makedirs(os.path.join(a.out, "notes"), exist_ok=True)

    def render(k):
        midi, wav = (os.path.join(a.out, "notes", f"{k}.{e}") for e in ("mid", "wav"))
        write_midi(midi, k)
        subprocess.run([exe, "render", "--midi", midi, "--tail", "1", "--out", wav], check=True, stdout=subprocess.DEVNULL)
        return wav

    with ThreadPoolExecutor(a.jobs) as pool:
        wavs = dict(zip(keys, pool.map(render, keys)))

    real, ours = {}, {}
    for k in keys:
        f0 = 440.0 * 2.0 ** ((k - 69) / 12)
        rate, x = read_aiff(file(k))
        start = onset(x, rate, 0.0, min(len(x) / rate, 4.0))
        real[k] = measure(x, rate, start, f0, True)
        our_rate, y = read_wav(wavs[k])
        our_start = onset(y, our_rate, STRIKE - 0.1, STRIKE + 0.5)
        ours[k] = measure(y, our_rate, our_start, f0, False)
        if a.takes:
            both = [take(x, rate, start), take(y, our_rate, our_start)]
            peak = max(np.abs(t).max() for t in both)
            gap = np.zeros((int(0.6 * RATE), both[0].shape[1]))
            write_wav(os.path.join(a.out, f"{k:03d}-{name(k)}.wav"), 0.89 / peak * np.concatenate([both[0], gap, both[1]]))
    for rows in (real, ours):
        middle = median(rows, range(60, 72), 0)
        for row in rows.values():
            row[0] -= middle

    lines = ["# Single notes against a real grand piano", ""]
    lines += [f"- `{short}`: {what}" for short, what in FIGURES]
    lines += ["", "Median over the keys of each octave. Empty: the recording's noise is too close, or the partials lie above 10 kHz."]
    for low in range(LOW, HIGH + 1, 12):
        octave = range(low, low + 12)
        lines += ["", f"## {name(low)} to {name(low + 11)}", "", "| | " + " | ".join(s for s, _ in FIGURES) + " |", "|---|" + "---|" * len(FIGURES)]
        for who, rows in (("real piano", real), ("ours", ours)):
            lines.append(f"| {who} | " + " | ".join(text(median(rows, octave, i)) for i in range(len(FIGURES))) + " |")
        lines.append("| difference | " + " | ".join(text(median(ours, octave, i) - median(real, octave, i)) for i in range(len(FIGURES))) + " |")
    report = os.path.join(a.out, "report.md")
    with open(report, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(keys)} keys: {report}")


if __name__ == "__main__":
    main()
