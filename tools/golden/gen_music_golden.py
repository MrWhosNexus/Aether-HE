"""Golden vectors for rust/aether-effects/src/music.rs: what music.py derives.
Reference only: no audio device, and no numpy (it is not installed here).

music.NumpySpectrum needs numpy, so the spectrum step is re-done here with a
plain-Python DFT that follows NumpySpectrum line by line (newest n_fft samples,
numpy.hanning window = 0.5 - 0.5*cos(2*pi*n/(N-1)), |X|^2 * (2/sum(win))^2,
band sum * weight). Everything after the spectrum (band_edges, band_bins,
band_powers, BandAnalyzer, grid_layout) is music.py's own code, imported and
called unmodified.

Run (from the repo root):  python tools/golden/gen_music_golden.py
"""
import json
import math
import os
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import device_state  # noqa: E402
import music  # noqa: E402

N = music.N_FFT
RATE = music.RATE
EDGES = music.band_edges()
BINS = music.band_bins(N, RATE, EDGES)
TOP = max(hi for _, hi, _ in BINS)          # highest bin any band reads (exclusive)
WIN = [0.5 - 0.5 * math.cos(2 * math.pi * i / (N - 1)) for i in range(N)]
K = (2.0 / sum(WIN)) ** 2
COS = [[math.cos(2 * math.pi * k * n / N) for n in range(N)] for k in range(TOP)]
SIN = [[math.sin(2 * math.pi * k * n / N) for n in range(N)] for k in range(TOP)]


def f32(x):
    return struct.unpack("f", struct.pack("f", x))[0]


class Spec:
    def __init__(self):
        self.buf = [0.0] * N

    def __call__(self, block):
        k = len(block)
        if k >= N:
            self.buf = list(block[-N:])
        elif k:
            self.buf = self.buf[k:] + list(block)
        x = [b * w for b, w in zip(self.buf, WIN)]
        power = [0.0] * (N // 2 + 1)
        for b in range(1, TOP):
            re = sum(v * c for v, c in zip(x, COS[b]))
            im = -sum(v * s for v, s in zip(x, SIN[b]))
            power[b] = (re * re + im * im) * K
        return music.band_powers(power, BINS)


def sine(freq, amp, n, start):
    return [f32(amp * math.sin(2 * math.pi * freq * (start + i) / RATE)) for i in range(n)]


class Lcg:
    def __init__(self, seed):
        self.s = seed

    def next(self):
        self.s = (self.s * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return ((self.s >> 11) / float(1 << 53)) * 2.0 - 1.0


def scenario(name, blocks):
    spec = Spec()
    an = music.BandAnalyzer()
    rec = []
    for b in blocks:
        p = spec(b)
        levels, beat = an.feed(p, len(b) / float(RATE))
        rec.append({"samples": b, "powers": p, "levels": levels, "beat": beat})
    return {"name": name, "blocks": rec}


scen = []
scen.append(scenario("sine_1k", [sine(1000.0, 0.5, 480, 480 * i) for i in range(10)]))
scen.append(scenario("silence", [[0.0] * 480 for _ in range(4)]))
scen.append(scenario("sine_100_full_scale", [sine(100.0, 1.0, 480, 480 * i) for i in range(8)]))
rng = Lcg(12345)
scen.append(scenario("noise", [[f32(0.3 * rng.next()) for _ in range(480)] for _ in range(8)]))
# a kick drum pattern: 80 Hz bursts over silence -> beats
kick = []
pos = 0
for i in range(40):
    if i % 12 < 3:
        kick.append(sine(80.0, 0.8, 480, pos))
    else:
        kick.append([0.0] * 480)
    pos += 480
scen.append(scenario("kick_pattern", kick))
# odd block sizes: shorter than a hop, longer than the FFT window
mix = [sine(440.0, 0.4, 256, 0), sine(440.0, 0.4, 1500, 256), sine(2000.0, 0.2, 480, 0), sine(2000.0, 0.2, 100, 480)]
scen.append(scenario("mixed_block_sizes", mix))

# BandAnalyzer alone, driven by hand-made powers (no FFT involved)
pw = []
seq = []
for i in range(60):
    base = [10 ** (-6 - 0.3 * b) for b in range(14)]
    if i % 15 in (5, 6):
        base = [p * 1e3 for p in base[:6]] + base[6:]
    if 30 <= i < 36:
        base = [0.0] * 14
    seq.append(base)
an = music.BandAnalyzer()
ana = []
for i, p in enumerate(seq):
    dt = 0.01 if i != 40 else 0.0
    levels, beat = an.feed(p, dt)
    ana.append({"powers": p, "dt": dt, "levels": levels, "beat": beat})

km = device_state.KeyMap()
pos_map = {i: (km.by_index[i]["x"], km.by_index[i]["y"]) for i in km.by_index}
lay = music.grid_layout(pos_map)
toy = {1: (0.0, 0.0), 2: (10.0, 0.0), 3: (20.0, 0.0), 4: (0.0, 10.0), 5: (30.0, 10.0), 6: (5.0, 20.0)}

out = {
    "source": "music.py (band maths unmodified) + plain-Python DFT standing in for NumpySpectrum",
    "edges": EDGES,
    "bins": [list(b) for b in BINS],
    "bins_44100": [list(b) for b in music.band_bins(N, 44100, music.band_edges())],
    "bins_narrow": [list(b) for b in music.band_bins(256, 8000, music.band_edges())],
    "scenarios": scen,
    "analyzer": ana,
    "layout": {str(i): [list(v[0]), v[1], v[2]] for i, v in sorted(lay.items())},
    "layout_toy": {str(i): [list(v[0]), v[1], v[2]] for i, v in sorted(music.grid_layout(toy).items())},
    "toy_pos": {str(i): list(p) for i, p in toy.items()},
    "keys": {str(i): list(p) for i, p in sorted(pos_map.items())},
}
path = os.path.join(ROOT, "rust", "aether-effects", "tests", "golden", "music.json")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, separators=(",", ":"))
    f.write("\n")
print("wrote %d scenarios to %s (%d bytes); beats per scenario: %s" % (
    len(scen), os.path.relpath(path, ROOT), os.path.getsize(path),
    [sum(1 for b in s["blocks"] if b["beat"]) for s in scen]))
