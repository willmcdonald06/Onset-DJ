# Changelog

## 0.2.0 (unreleased)

- Bar 1 of the beatgrid is found by a small trained model that weighs how each beat's
  sound differs from the beats around it, following Vande Veire & De Bie's automatic
  DJ for drum and bass (2018). On 281 test tracks it put bar 1 right on 97% of tracks
  it hadn't been trained on, against 78% before. Where it is unsure, the old
  harmonic-change method decides. Every phrase starts from bar 1, so phrases improve
  with it.
- A LOOP pad mode: beat loops of 1/4 to 32 beats that stay on until their pad is pressed
  again. The Hercules DJControl Mix Ultra's LOOP button uses it, with rolls under SHIFT.
- On a Mac, Settings → Controller → Bluetooth controller lists the Bluetooth MIDI
  controllers nearby, to connect one without leaving the app.
- Bluetooth LE MIDI controllers work on Linux, also where BlueZ is built without its MIDI
  plugin (as on Fedora), and on Windows. Settings → Controller → Bluetooth controller
  lists the ones nearby to pick from, and the one picked reconnects by itself from then on.
- Phrases: an intro, drop or any other section is one phrase however long it is
  (no more "intro, intro" at bars 1 and 17), and the intro starts with the sound, not
  with the silence before it.

- A redesigned, more professional deck. Controls come in clear tiers instead of a grid
  of equal boxes: PLAY and CUE are large round buttons; sync, key lock, bend and the
  loop are segmented groups; reloop, slip, reverse and the tempo range are plain text;
  pads are slim flat tiles that light with their cue's colour. The overview waveform
  gets the space the buttons gave up. The top bar and mixer follow suit, labels are in
  sentence case rather than capitals, and the Inter font uses tabular figures.
- Decks are told apart by colour rather than by letter: a line in the deck's colour
  along the top of its panel (full strength on the deck that takes the keyboard) and a
  tab beside its waveform. Click a deck's header to select it. The deck colours now come
  from the logo: cyan for A, pink for B, violet for C and silver for D.
- Controls respond to the mouse: buttons, pads, tabs, knobs and sidebar rows brighten
  under the pointer.
- The library's sidebar has icons (folder, drive, crate, playlist, history, matching).
  Every label is in sentence case, and secondary actions (Rescan, Rename, Delete, Slip,
  Esc, the mixer's Cue and Split…) are plain words rather than boxes. Destructive ones
  turn into "Sure?" in red until pressed again.
- The top bar is grouped by job: session at the left, tempo and effects in the centre,
  view at the right. Settings values are ◂ value ▸ groups.
- The touch layout uses the same kinds of control as the desktop: round Play and Cue,
  grouped loops and bends, a tab strip over flat pads, and the deck's cover art.
- An empty deck says how to load a track.
- Cover art: the browser shows each track's embedded art, and a deck shows the art of
  what it has loaded. Thumbnails are made in the background the first time a track is
  seen and kept in the data folder (`artwork/`). The track list is redesigned around
  them: taller rows with the title over the artist, an Album column when there is room,
  hairlines between rows instead of stripes, and a quieter header.
- Waveforms default to a refined three-band style (blue lows, amber mids, white
  highs, softly layered). "Deck colour" and Spectrum remain in the settings. Phrases
  show as quiet labels and hairlines rather than coloured chips; keys read as coloured
  text with a green dot when they mix.
- Phrase analysis: tracks are split into intro, groove, buildup, drop, break and outro
  phrases, shown on the waveforms and overviews, with a bar counter and a countdown to
  the next section.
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
