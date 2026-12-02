#!/usr/bin/env python3
"""Write "Orbit Lounge", an original 4-channel ProTracker module made for
SyllaslopOS, to assets/music/Orbit Lounge.mod.

Everything in it is generated here: the five instruments are synthesized
(no sampled audio from anywhere else) and the patterns are composed in
this file, so the module is released under CC0 like the script. It uses
the effects the Media Player implements: arpeggio (0), slides (1/2), tone
portamento (3), volume slide (A), set volume (C), pattern break (D) and
set speed (F).
"""
import math, random, struct
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
random.seed(1985)

def clip(v):
    return max(-128, min(127, int(round(v))))

def sample(fn, n):
    return bytes((clip(fn(i)) & 0xFF) for i in range(n))

# Instruments at C-3 (period 214 -> 16574 Hz playback).
SR = 16574
def lead(i):  # soft pulse with vibrato-free warmth
    t = i / SR; f = 261.63
    return 70 * math.copysign(1, math.sin(2*math.pi*f*t)) * 0.6 + 40 * math.sin(4*math.pi*f*t)
def bass(i):
    t = i / SR; f = 130.81
    v = math.sin(2*math.pi*f*t) + 0.35*math.sin(4*math.pi*f*t)
    return 90 * v * min(1, i/40)
def pad(i):
    t = i / SR; f = 261.63
    return 34*(math.sin(2*math.pi*f*t) + math.sin(2*math.pi*f*1.004*t) + 0.5*math.sin(2*math.pi*f*2.01*t))
def kick(i):
    t = i / SR
    f = 50 + 120*math.exp(-t*30)
    return 120 * math.sin(2*math.pi*f*t) * math.exp(-t*9)
def snare(i):
    t = i / SR
    return (random.uniform(-1, 1)*100 + 30*math.sin(2*math.pi*190*t)) * math.exp(-t*18)

def period_len(n):  # a whole number of cycles of C at 16574 Hz for clean loops
    return n

instruments = [
    ("syllaslop lead", sample(lead, 2 * 1900), 48, 0, 2 * 1900),     # looped
    ("deep bass", sample(bass, 2 * 2534), 64, 0, 2 * 2534),         # looped
    ("glass pad", sample(pad, 2 * 3800), 32, 0, 2 * 3800),          # looped
    ("kick", sample(kick, 5000), 64, 0, 0),
    ("snare", sample(snare, 4000), 50, 0, 0),
]
# Make the looped samples loop on zero-ish crossings: they span whole cycles.

PERIODS = {}
names = ['C-', 'C#', 'D-', 'D#', 'E-', 'F-', 'F#', 'G-', 'G#', 'A-', 'A#', 'B-']
table = [856,808,762,720,678,640,604,570,538,508,480,453,
         428,404,381,360,339,320,302,285,269,254,240,226,
         214,202,190,180,170,160,151,143,135,127,120,113]
for octave in (1, 2, 3):
    for k, nm in enumerate(names):
        PERIODS[f"{nm}{octave}"] = table[(octave-1)*12 + k]

def cell(note=None, ins=0, eff=0, par=0):
    p = PERIODS[note] if note else 0
    return bytes([(ins & 0xF0) | (p >> 8), p & 0xFF, ((ins & 0x0F) << 4) | eff, par])

def pattern(rows):
    out = b""
    for r in range(64):
        out += b"".join(rows[c].get(r, cell()) for c in range(4))
    return out

CH = [
    ["C-2", "A-1", "F-1", "G-1"],
]
prog = [("C-2", "E-2", "G-2", 0x47), ("A-1", "C-2", "E-2", 0x37), ("F-1", "A-1", "C-2", 0x47), ("G-1", "B-1", "D-2", 0x37)]
melody_a = ["E-3", None, "G-3", None, "A-3", None, "G-3", "E-3", "D-3", None, "E-3", None, "C-3", None, None, None]
melody_b = ["C-3", None, "E-3", "G-3", "B-2", None, "C-3", None, "A-2", None, "G-2", None, "E-3", None, "D-3", None]

def drums(variant):
    d = {}
    for bar in range(4):
        base = bar * 16
        d[base] = cell("C-2", 4)
        d[base + 8] = cell("C-2", 4)
        d[base + 4] = cell("C-2", 5)
        d[base + 12] = cell("C-2", 5)
        if variant and bar == 3:
            d[base + 14] = cell("C-2", 5, 0xC, 0x20)
            d[base + 15] = cell("C-2", 5, 0xC, 0x30)
    return d

def bassline(fill):
    d = {}
    for bar, (root, third, fifth, arp) in enumerate(prog):
        base = bar * 16
        d[base] = cell(root, 2)
        d[base + 6] = cell(root, 2, 0xC, 0x30)
        d[base + 8] = cell(fifth, 2)
        if fill:
            d[base + 12] = cell(third, 2)
            d[base + 14] = cell(root, 2, 0x3, 0x08)  # glide
    return d

def pads():
    d = {}
    for bar, (root, third, fifth, arp) in enumerate(prog):
        d[bar * 16] = cell(third.replace("1", "2").replace("-2", "-2"), 3, 0x0, arp)  # arpeggiated chord
        d[bar * 16 + 8] = cell(None, 0, 0xA, 0x02)  # fade a little
    return d

def lead_line(mel, octave_up=False):
    d = {}
    for bar in range(4):
        for i, n in enumerate(mel):
            if n:
                d[bar * 16 + i] = cell(n, 1)
        d[bar * 16 + 15] = cell(None, 0, 0xA, 0x04)
    return d

intro = pattern([{0: cell(None, 0, 0xF, 0x06)} | {r: cell("C-3", 3, 0x0, 0x47) for r in (0,)} , bassline(False), pads(), {}])
verse = pattern([lead_line(melody_a), bassline(False), pads(), drums(False)])
chorus = pattern([lead_line(melody_b), bassline(True), pads(), drums(True)])
bridge_rows = drums(False)
bridge_rows[63] = cell("C-2", 5, 0xD, 0x00)
bridge = pattern([{0: cell("G-3", 1, 0x0, 0x00), 16: cell("E-3", 1, 0x1, 0x01), 32: cell("A-3", 1, 0x2, 0x01), 48: cell("C-3", 1)}, bassline(True), pads(), bridge_rows])
patterns = [intro, verse, chorus, bridge]
order = [0, 1, 1, 2, 3, 2, 1]

title = b"orbit lounge".ljust(20, b"\0")
header = title
for name, data, vol, ls, ll in instruments:
    length = len(data) // 2
    header += name.encode().ljust(22, b"\0")[:22]
    header += struct.pack(">HBBHH", length, 0, vol, ls // 2, max(1, ll // 2))
for _ in range(31 - len(instruments)):
    header += b"\0" * 22 + struct.pack(">HBBHH", 0, 0, 0, 0, 1)
header += bytes([len(order), 127]) + bytes(order + [0] * (128 - len(order))) + b"M.K."
body = b"".join(patterns) + b"".join(d for _, d, *_ in instruments)
out = ROOT / "assets" / "music" / "Orbit Lounge.mod"
out.write_bytes(header + body)
print(out.relative_to(ROOT), len(header + body), "bytes")
