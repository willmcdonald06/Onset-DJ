# Changelog

## 0.2.0 (unreleased)

- A new look, the same on desktop and touch: flat panels and buttons with smaller labels;
  lit buttons glow in their colour instead of filling with it; round CUE and PLAY; hot cue
  pads numbered in the corner, filled only when set; flat knobs and fader caps. A deck's
  colour runs along the top of its panel, bright while it plays.
- Windows support.
- iPhone and iPad (in development), with a layout for touch: large controls, the library
  over the decks when asked for, faders that don't jump, pinch to zoom. It can be picked on
  other touch screens too. With a controller connected it shows larger waveforms instead of
  the controls, and the browse knob opens and closes the library. Phones have
  layouts of their own for both. The sound can stay on the built-in speakers with a controller
  plugged in.
- Without an audio device the app starts anyway, says so, and keeps trying to open one.
- The Python analyzer is gone: nothing needs Python any more. Sidecars (`.dj.json`) are
  still read.
- After a crash or power cut, the decks and mixer come back where they were, paused.
- Stems are separated by the app itself, faster than before and without Python. Press
  a stem pad and they work a few seconds later, from wherever the track is playing. On a graphics card where
  there is one that works and is faster. Fast, standard and best quality.
- Faders, knobs and tempo sliders learned on a controller that also has a built-in mapping
  (DDJ-FLX4, DJ-505) no longer jump to the bottom of their range.
- Settings to turn the crossfader off, and to swap a controller's sampler and stem pads.
- Files dragged from a file manager load on the deck they are dropped on, which lights up
  (Linux; elsewhere they go to the selected deck, as before).
- Hot cues have names and colours: right-click a set pad.
- Import cues, loops and crates from Serato (Settings → Library).
- Pioneer DDJ-FLX4 (beta).
- Fixed: the DDJ-FLX4's 4BEAT/EXIT button did nothing until a loop had been set. It starts and
  leaves a 4-beat loop; with SHIFT it brings the last loop back.
- A crossfader.
- Apple Lossless (ALAC) files.
- Fixed: ← and → on the Music folders setting removed a folder.

## 0.1.0 (unreleased)

The first release.

- Two- and four-deck layouts, plus vertical-waveform and browsing layouts.
- Full-width spectrum waveforms, automatic beatgrids with manual correction, key
  detection.
- Sync with a master deck and any number of followers, key lock, quantize, slip,
  reverse, scratching.
- Hot cues, saved loops, loop rolls, beat jump, live stems, an eight-slot sampler.
- Echo, reverb, filter, flanger and roll beat FX.
- Library with search, crates, playlists, ratings, play history and Matching; folders
  can be added by dropping them on the window.
- Four-channel mixer with three-band EQ, filters and headphone cue; internal or
  per-deck outputs.
- Recording with tracklist and CUE sheet.
- MIDI learn for any controller, and a Roland DJ-505 mapping.
- Built-in and custom themes.
- Audio moves to the default output if the chosen device is missing or unplugged.
