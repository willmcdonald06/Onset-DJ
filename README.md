# Onset DJ

Free, open-source DJ software for Linux and macOS, with two or four decks.

![Two decks playing: full-width scrolling waveforms, deck panels either side of the mixer, and the library below](docs/two-decks.webp)

- **Two or four decks**, with full-width stacked waveforms coloured by spectrum.
- **Sync and key lock:** beatgrids are found for you and can be fixed by hand.
- **Performance pads:** hot cues, saved loops, loop rolls, beat jump, stems, sampler.
- **Live stems:** mute or solo vocals, melody, bass and drums (tracks are separated
  beforehand with the [offline analyzer](tools/analyze/README.md)).
- **Beat FX:** echo, reverb, filter, flanger and roll, timed to the beat.
- **Library:** search, crates, playlists, ratings, history, and *Matching*, which lists
  the tracks that fit what's playing by tempo and key. USB drives appear when plugged in.
- **Any MIDI controller** through MIDI learn, with built-in mappings for the
  Pioneer DDJ-FLX4 and Roland DJ-505.
- **Recording** to 24-bit WAV, with a tracklist and CUE sheet.
- **Themes:** a dozen built in, or write your own.
- **Coming from Serato?** Import your cues, loops and crates.
- Plays FLAC, MP3, AAC, Apple Lossless, WAV, AIFF and Ogg Vorbis.

![The four-deck layout](docs/four-decks.webp)

## Install

Download the latest version from the
[releases page](https://github.com/willmcdonald06/Onset-DJ/releases).

**Linux** (x86_64 or ARM64, with a Vulkan or OpenGL driver and glibc 2.39 or later:
Ubuntu 24.04, Debian 13, Fedora 40 or newer):

```sh
tar xf onset-dj-*-linux-*.tar.gz
cd onset-dj-*-linux-*/
./install.sh          # into ~/.local, or run ./dj from here
```

**macOS** 11 or later (Apple silicon and Intel): unzip and move *Onset DJ* to
Applications. The app isn't notarised by Apple, so the first time, open it, dismiss the
warning, and choose **Open Anyway** in System Settings → Privacy & Security.

**From source** (Rust 1.89 or later and a C++ compiler; on Linux also `pkg-config` and
the ALSA headers, `libasound2-dev` or `alsa-lib-devel`):

```sh
git clone https://github.com/willmcdonald06/Onset-DJ.git
cd Onset-DJ
cargo build --release      # target/release/dj
```

## Getting started

1. Your music in `~/Music` is in the library already. Drop any other folder on the
   window to add it.
2. Drag a track onto a deck, or select it and press **LOAD A** or **LOAD B**.
3. Press **?** (or **H**) for the keyboard shortcuts, and **U** for the settings.
4. With a controller, open Settings → Controller → **MIDI LEARN**, click a control on
   screen and move the one on the controller.

For headphone cueing, use an interface with four outputs: main on 1–2, headphones on
3–4. With only two, **SPLIT** puts the cue on the left and the mix on the right.

The [manual](docs/MANUAL.md) covers everything else.

## What to expect from 0.1

This is the first release. Known limits:

- The DJ-505 mapping was written from its documented MIDI messages and has been tested
  against a simulated controller.
- Beatgrids assume a steady tempo. Tracks whose tempo drifts are flagged, and sync is
  unavailable for them.
- Separating stems needs Python and takes minutes per track on a CPU.
- On Linux with native Wayland (`--wayland`) dropping files on the window doesn't work;
  the default, XWayland, does.

## Licence

Copyright © 2026 Will McDonald.

Onset DJ is free software under the [GNU General Public License](LICENSE), version 3 or
later, with the attribution terms in [NOTICE](NOTICE). In short (the licence is what
counts): you may use, change, share and sell it. If you distribute it, or something
built on it, you must make your source available under the same licence, **keep the
credit to Will McDonald and the link to this project visible, including in the app
itself**, and not pass it off as your own or use the Onset DJ name for it.

Third-party components are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
See [CONTRIBUTING.md](CONTRIBUTING.md) to work on it.
