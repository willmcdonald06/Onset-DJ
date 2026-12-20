#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Will McDonald
# SPDX-License-Identifier: GPL-3.0-or-later
"""Train the downbeat model (crates/analysis/src/downbeat.rs) and write its weights.

Input: the DUMP lines of the grid_eval example, one per beat:
    DUMP <track> <beat> <place in bar 0..3> <feature>...
made with
    DUMP=1 cargo run --release -p dj-loader --example grid_eval -- REFS_DIR > dump.txt

The model is a small neural network (one hidden layer of HIDDEN units, ReLU; four
outputs: first to fourth beat of the bar), trained with torch (in the venv of
README.md). A linear model was tried first: 87% of tracks right against the network's
97%, both held out. It is scored the way the app uses it: for each held-out
track, the four ways to place bar lines are voted on by every beat, and the track counts
as right if the winner matches the reference. Tracks are split into folds, so a track is
never scored by a model that saw it.

    tools/analyze/train_downbeat.py dump.txt [--write crates/analysis/src/downbeat_model.rs]
"""

from __future__ import annotations

import argparse
import re
import sys
from collections import defaultdict

import numpy as np


def load(path):
    tracks = defaultdict(lambda: ([], [], []))
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            if not line.startswith("DUMP\t"):
                continue
            parts = line.rstrip("\n").split("\t")
            name, beat, place = parts[1], int(parts[2]), int(parts[3])
            beats, places, rows = tracks[name]
            beats.append(beat)
            places.append(place)
            rows.append([float(v) for v in parts[4:]])
    return {
        name: (np.array(b), np.array(p), np.array(r, dtype=np.float64))
        for name, (b, p, r) in tracks.items()
    }


HIDDEN = 32
EPOCHS = 8


def fit(tracks, names, seed=0):
    """Train on `names`; returns (mean, scale, w1, b1, w2, b2) as numpy arrays."""
    import torch

    torch.set_num_threads(4)
    torch.manual_seed(seed)
    x = np.concatenate([tracks[n][2] for n in names])
    y = np.concatenate([tracks[n][1] for n in names])
    mean = x.mean(axis=0)
    scale = x.std(axis=0) + 1e-6
    xs = torch.tensor((x - mean) / scale, dtype=torch.float32)
    ys = torch.tensor(y)
    net = torch.nn.Sequential(torch.nn.Linear(xs.shape[1], HIDDEN), torch.nn.ReLU(), torch.nn.Linear(HIDDEN, 4))
    opt = torch.optim.Adam(net.parameters(), 1e-3, weight_decay=1e-4)
    for _ in range(EPOCHS):
        perm = torch.randperm(len(xs))
        for i in range(0, len(xs), 512):
            idx = perm[i : i + 512]
            opt.zero_grad()
            torch.nn.functional.cross_entropy(net(xs[idx]), ys[idx]).backward()
            opt.step()
    w1, b1, w2, b2 = (p.detach().numpy().astype(np.float64) for p in net.parameters())
    return mean, scale, w1, b1, w2, b2


def track_right(model, beats, places, rows):
    """Whether the model's vote over the track's beats picks the reference's bar lines."""
    mean, scale, w1, b1, w2, b2 = model
    h = np.maximum(((rows - mean) / scale) @ w1.T + b1, 0.0)
    z = h @ w2.T + b2
    z -= z.max(axis=1, keepdims=True)
    logp = z - np.log(np.exp(z).sum(axis=1, keepdims=True))
    votes = [logp[np.arange(len(beats)), (beats - s) % 4].sum() for s in range(4)]
    truth = int((beats[0] - places[0]) % 4)
    return int(np.argmax(votes)) == truth


def group(name):
    """Tracks that are probably the same song (copies in two folders) share a fold."""
    n = re.sub(r"\.(mp3|flac|wav|m4a|mp4|aiff)", "", name.lower())
    n = re.sub(r"^[\d\s\-_.]+", "", n)
    return re.sub(r"[^a-z]", "", n)[:14]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("dump", help="grid_eval DUMP output")
    parser.add_argument("--write", help="write the model, trained on every track, to this Rust file")
    parser.add_argument("--folds", type=int, default=5)
    args = parser.parse_args()

    tracks = load(args.dump)
    names = sorted(tracks)
    if len(names) < args.folds * 2:
        print(f"only {len(names)} tracks", file=sys.stderr)
        return 1
    groups = sorted({group(n) for n in names})
    order = np.random.default_rng(1).permutation(len(groups))
    fold_of = {groups[i]: k % args.folds for k, i in enumerate(order)}
    folds = [[n for n in names if fold_of[group(n)] == k] for k in range(args.folds)]
    # The current method put bar lines on beat 0 of our grid: right when the truth is 0.
    current = sum(int((tracks[n][0][0] - tracks[n][1][0]) % 4) == 0 for n in names)
    print(f"{len(names)} tracks, {sum(len(t[0]) for t in tracks.values())} beats")
    print(f"current method: bar 1 right on {current}/{len(names)} ({100 * current / len(names):.1f}%)")
    right = 0
    for k in range(args.folds):
        model = fit(tracks, [n for n in names if fold_of[group(n)] != k])
        right += sum(track_right(model, *tracks[n]) for n in folds[k])
    held_out = 100 * right / len(names)
    print(f"network: bar 1 right on {right}/{len(names)} ({held_out:.1f}%) held out")

    if args.write:
        mean, scale, w1, b1, w2, b2 = fit(tracks, names)
        fmt = lambda v: ", ".join(f"{x:.6}" for x in v)
        with open(args.write, "w", encoding="utf-8") as f:
            f.write("// SPDX-FileCopyrightText: 2026 Will McDonald\n")
            f.write("// SPDX-License-Identifier: GPL-3.0-or-later\n\n")
            f.write("//! Weights for [`crate::downbeat`], written by `tools/analyze/train_downbeat.py`\n")
            f.write(f"//! from {len(names)} tracks ({held_out:.1f}% of tracks right when held out).\n")
            f.write("//! Do not edit by hand.\n\n")
            f.write("#![allow(clippy::excessive_precision, clippy::unreadable_literal)]\n\n")
            f.write("use crate::downbeat::FEATURES;\n\n")
            f.write(f"pub const HIDDEN: usize = {HIDDEN};\n")
            f.write(f"pub const MEAN: [f32; FEATURES] = [{fmt(mean)}];\n")
            f.write(f"pub const SCALE: [f32; FEATURES] = [{fmt(scale)}];\n")
            f.write("pub const W1: [[f32; FEATURES]; HIDDEN] = [\n")
            for row in w1:
                f.write(f"    [{fmt(row)}],\n")
            f.write("];\n")
            f.write(f"pub const B1: [f32; HIDDEN] = [{fmt(b1)}];\n")
            f.write("pub const W2: [[f32; HIDDEN]; 4] = [\n")
            for row in w2:
                f.write(f"    [{fmt(row)}],\n")
            f.write("];\n")
            f.write(f"pub const B2: [f32; 4] = [{fmt(b2)}];\n")
        print(f"wrote {args.write}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
