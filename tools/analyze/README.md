# Reference beats

A development tool, not part of the app: it scores the app's beatgrids against the
[beat_this] neural beat tracker. `make_refs.py` writes reference beats for a list of tracks
(into a folder of its own, not next to the tracks), and the `grid_eval` example scores the
app's grids against them:

```sh
find ~/Music -name '*.mp3' | shuf -n 100 > sample.txt
tools/analyze/.venv/bin/python tools/analyze/make_refs.py sample.txt refs/
cargo run --release -p dj-loader --example grid_eval -- refs/
```

## Setup (once)

```sh
cd tools/analyze
python3 -m venv .venv
.venv/bin/pip install -r requirements.txt
```

The network is used only to download the beat model (~80 MB, into
`~/.cache/torch/hub/checkpoints/`) the first time.

[beat_this]: https://github.com/CPJKU/beat_this
