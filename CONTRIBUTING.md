# Contributing

Bug reports and pull requests are welcome. For a bug, please say what you did, what
happened, your system and audio device, and include the log (run `dj` from a terminal).

By contributing you agree that your contribution is licensed under the GPL, version 3
or later, with the additional terms in [NOTICE](NOTICE). You keep the copyright in what
you write.

You also allow Will McDonald to distribute your contribution, as part of Onset DJ,
through app stores such as Apple's and Google's under those stores' terms, provided the
source of that version remains available under the GPL. (Apple's terms add limits that
the GPL doesn't allow, so without this one contribution could keep the app off iPhones
and iPads.) Please only contribute work you have the right to license this way.

## Building

You need Rust 1.89 or later and a C++ compiler; on Linux also the ALSA headers
(`libasound2-dev` on Debian and Ubuntu, `alsa-lib-devel` on Fedora) and `pkg-config`.

```sh
cargo run --release -- track.flac  # window, track on deck A (a second file goes to B)
cargo run --release -- --help
```

### iPhone and iPad

You need Xcode with an iOS platform, and `rustup target add aarch64-apple-ios
aarch64-apple-ios-sim`. Open `packaging/ios/OnsetDJ.xcodeproj` and run it in a simulator;
the Rust code is built along with it. For a device, copy `Signing.xcconfig.example` to
`Signing.xcconfig` (which git ignores) and put your team in it.

## Crates

| Crate | Purpose | RT-safe |
| --- | --- | --- |
| `engine` | Audio graph, `process(out, frames)`; no hardware deps | `Engine::process`: yes |
| `audio-io` | `cpal` device selection, stream, callback stats | data callback: yes |
| `stretch` | `TimeStretcher` trait; Signalsmith Stretch (vendored C++, MIT) | `process`: yes |
| `loader` | Decoding (`symphonia`), resampling (`rubato`), stems loading and writing, loader thread | no |
| `separate` | Stem separation: HTDemucs on the CPU and on graphics cards (wgpu) | no |
| `control` | MIDI ports, mappings (DJ-505), control thread, MIDI monitor | no |
| `library` | SQLite library: tracks, analysis, hot cues; sidecar import | no |
| `analysis` | Waveform summaries (3-band, multi-resolution), kick markers | no |
| `ui` | `winit` + `wgpu` renderer | no |
| `app` | Wires it all together; a library, so each system can start it its own way | no |
| `desktop` | The `dj` program: starts `app` on desktops | no |
| `ios` | What the Xcode project in `packaging/ios` links: starts `app` on iPhone and iPad | no |

## Rules

- **No one-line conditional expressions** (`let x = if a { b } else { c };`). Use a
  multi-line `if/else` or a `match`. `tools/check-style.sh` enforces this, and
  `rustfmt.toml` stops `cargo fmt` from collapsing if/else onto one line.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` must
  pass (CI runs all three plus the style check on Linux x86_64, Linux ARM64 and macOS).
- The audio callback must not allocate, lock, do I/O or log. In debug builds the binary
  installs `assert_no_alloc::AllocDisabler`, and an allocation inside the callback
  **aborts the process**.
- The audio thread never frees memory either. The loader keeps an `Arc` to every track
  it hands to the engine and drops it on its own thread once the engine has let go.
- **New source files** start with the two `SPDX` lines the others have.
- **After changing dependencies**, run `tools/gen-third-party-notices.py`, which also
  checks that their licences can go into a GPL program.

## Checking the UI

`dj --no-midi --screenshot OUT.png --theme dark FILES...` draws the app without a
window and saves a PNG; `dj --help` lists the options for typing keys and dragging.

## Test data

To tune the kick detector on real music, `cargo run --release -p dj-loader --example
kicks -- FILE` prints how many kicks it found and how steady their spacing is.

`test-data/` holds generated tones only, made by `tools/gen-test-data.sh` (needs
`ffmpeg`). The loader tests decode each of them.

## Releasing

1. Set the version in `Cargo.toml`, and add it to `CHANGELOG.md` and
   `packaging/linux/io.github.willmcdonald06.OnsetDJ.metainfo.xml`.
2. Run `tools/gen-third-party-notices.py` and commit.
3. Tag it and push the tag: `git tag v0.1.0 && git push origin v0.1.0`. The release
   workflow builds every platform and puts the files on a **draft** GitHub release.
4. Try the downloads, then publish the draft.
