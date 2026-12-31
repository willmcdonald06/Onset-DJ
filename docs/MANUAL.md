# Onset DJ manual

How everything works. For installing, see the [README](../README.md); for working on
the code, [CONTRIBUTING.md](../CONTRIBUTING.md).

## The screen

```text
 top bar: audio health · QUANTIZE · zoom − / + · HELP
 deck A scrolling waveform (full width)
 phase meter
 deck B scrolling waveform (full width)
 deck A panel  │  mixer  │  deck B panel
 browser
```

The two scrolling waveforms always span the window, one above the other, around a
shared centre playhead; each is scaled by its deck's tempo so matched beats line up (a
nudge slides it along rather than stretching it). They are coloured by spectrum (red
bass, green mids, blue highs; `--waveform bands` gives the layered blue/orange/white
style instead) and dimmed where already played. The beatgrid shows as grey ticks on
every beat and a numbered white line on every bar; hot cues are numbered flags, the
loop is green and the cue point is a pair of orange triangles. Between the waveforms,
each deck's transients are spikes standing on a centre line (deck A's pointing up,
deck B's down), so decks in phase have spikes that line up. The phase meter in the top
bar says which deck's kicks land first, and by how many ms, while both decks play.

Each deck panel has the track header (deck letter, title, artist, key in its colour on
the circle of fifths, outlined green when it mixes with the other deck, BPM, tempo and
range, remaining and elapsed time), the overview strip, then CUE (hold), PLAY, SYNC
(MASTER when the other deck follows this one), KEY lock, bend ◂ ▸ and fine tempo − +
(both repeat while held); IN, OUT, the auto-loop length with ◂ ▸ (halves or doubles the
active loop too), LOOP and RELOOP; pad modes and the eight pads; and a vertical tempo
fader on the outer edge (up is slower, as on a CDJ) under its range button. The mixer
has trim, high, mid, low and filter knobs, a fader, a meter and headphone CUE per
channel, and main level, headphone level, cue/main blend and SPLIT in the middle.

## Four decks

The engine always runs four decks, A to D; the **4 decks** layout (Settings → Layout,
or `--layout four`) shows them all, like Rekordbox's 4 Deck Horizontal: four
full-width waveforms stacked A to D around one playhead (no transient strip), then
compact deck panels two a side, A over C on the left and B over D on the right, around
a four-channel mixer laid out C A · master · B D. A compact panel keeps the header,
overview, CUE, PLAY, SYNC, KEY, the auto loop, SLIP/REV when there is room, the pad
tabs and pads, and the tempo fader. The beat FX can target any of the four decks, the
browser gets LOAD C and LOAD D, and up to four files on the command line load onto A
to D. The two-deck layouts hide C and D but don't stop them: a track left playing there
keeps playing. In per-deck output mode, C goes out with A on outputs 1–2 and D with B
on 3–4. MIDI-learn mappings can target decks C and D (`deck c play`); the built-in
DJ-505 mapping drives A and B.

## Touch

iPads and iPhones start with the **Touch** layout; anywhere else it is under Settings →
Layout, or `--layout touch`. The waveforms are full width and stacked as always, with two
decks and the mixer at sizes fingers hit. **LIBRARY** opens the library over the decks and
mixer, leaving a strip per deck with its track, CUE, PLAY and SYNC; **FX** opens the beat
FX. On a phone the waveforms run downwards in the middle, between the faders, with a deck at
each side; the EQ, loops, FX and main levels are among the deck's tools: tap the tool's name to
pick another.

- Faders move as far as the finger does, so touching one never makes it jump. Double-tap
  resets.
- Spread or close two fingers on a waveform to zoom. Drag it with one to scratch.
- Flick the track list and the sidebar to scroll them. Tap a track to choose it, tap it
  twice to load it on the selected deck, drag it sideways to carry it to a deck or a crate,
  or rest on it for its menu. Stars rate the chosen track (not on a phone).
- **EDIT**, then a hot cue, names and colours it.

With a controller connected it changes to the **controller view**: larger waveforms, the beat
FX and pads to read, and only what controllers tend to have no buttons for. It changes back
when the controller goes, and while MIDI learn needs the controls. **CONTROLS** in the top bar
brings them back by hand, and Settings → Display → Touch layout's view keeps either one.
On a phone it is only waveforms with a strip for each deck, like a CDJ's screen: **MENU** has
the rest, and the effect's name at the bottom opens it too.
Pressing the controller's browse knob (or **B**) opens and closes the library; turning it opens
it too, and BACK closes it.

## Using it

Everything works with a mouse or a single-finger touch. Drag knobs up or down; drag
faders; double-click either to reset it. Click an overview strip to move the playhead
there, or a deck letter to select the deck. Drag a scrolling waveform to scratch it, like a
hand on the record: the track moves with the pointer, forwards or backwards, at the
speed you drag, and a playing deck carries on when you let go; the mouse wheel
over the waveforms zooms. Loaded tracks are cued at their first beat, skipping leading
silence (only until you touch the deck). HELP (or **H**) lists every key.

Keys act on the selected deck: **Tab** selects the next deck (A/B, or A to D with four), **Space** play/pause, **C**
(hold) CUE, **Left/Right** seek 4 s, **Up/Down** tempo ±0.02% (**PgUp/PgDn** ±1%),
**,/.** nudge, **S** sync on/off, **K** key lock, **Q** quantize, **J** slip, **D** reverse, **R**
tempo range, **P** headphone cue, **E** eject (a stopped deck), **W** record, **U** settings, **N** sampler pads, **T** test tone, **F11** fullscreen (close the window to quit). Drop a file from
your file manager on a deck (its panel or its waveform) to load it there; a deck that is
playing refuses it. (On macOS and Windows it goes to the selected deck, which lights up.)

CUE works like a CDJ: while playing, CUE returns to the cue point and stops. While
stopped, CUE sets the cue point at the playhead and plays while held; releasing it
returns to the cue point. Pressing Space during that preview keeps playing.

`--play` starts the files given on the command line as soon as they load.

## Pioneer DDJ-FLX4

Plug it in and it works. **Beta:** the mapping follows its documented MIDI messages; please
report anything that feels wrong.

- **Decks:** PLAY (SHIFT: reverse), CUE (SHIFT: back to the start), BEAT SYNC (SHIFT: tempo
  range), tempo fader, jog wheels (top: scratch, side: bend, SHIFT + top: search).
- **Loops:** IN, OUT, 4BEAT/EXIT (SHIFT: reloop), CUE/LOOP CALL ◂ ▸ halve and double
  (SHIFT: 4 beats back or forward).
- **Pads:** HOT CUE (SHIFT + pad clears), PAD FX 1 and BEAT LOOP as rolls, BEAT JUMP,
  SAMPLER, KEYBOARD and PAD FX 2 as stems, KEY SHIFT as beatgrid fixes. The pads on screen
  follow the mode.
- **Mixer:** trim, EQ, CFX knobs as filters, faders, crossfader, headphone cue and mix,
  SHIFT + headphone cue for quantize.
- **Beat FX:** ON, SELECT (SHIFT: previous), BEAT ◂ ▸, LEVEL/DEPTH, the channel switch
  (1, 2, or both for the main mix), SHIFT + ON taps the tempo.
- The master and headphone level knobs work on the controller itself. Smart CFX and Smart
  Fader do nothing here.

Its sound card has the main mix on outputs 1–2 and headphones on 3–4, as Onset expects: pick
it in Settings → Audio. On an iPad or iPhone it has the sound as soon as it is plugged in; to
hear the built-in speakers instead, set Settings → Audio → Output device to **Built-in
speakers**. There are no headphone outputs then: iOS plays on one or the other.

## Roland DJ-505

The app finds the DJ-505 by its MIDI port name and connects whenever it is plugged in
(`--midi NAME` picks another port, `--no-midi` turns this off). It switches the 505 into
Serato mode (the software drives every LED), keeps it there with keep-alives, and reads
the starting position of every fader and knob. Mapped: PLAY, CUE, PFL (the channel CUE
button), pad modes (HOT CUE, ROLL, LOOP as beat jump, SAMPLER as stems), tempo fader, SHIFT+KEY LOCK (tempo range), jog wheels (side: nudge;
top touched: scratch, playing or stopped, like a record under the hand), trim, EQ, filter, channel faders. The 505's own
master, booth, phones and cue/master mix knobs act on its hardware mixer, so the app's
headphone bus carries only the cue signal.

The mapping was built from the 505's documented MIDI messages and tested against a
simulated 505 (`cargo test -p dj-control --test virtual_dj505 -- --ignored`, Linux
only). With the real controller, check with `--midi-monitor` that the tempo fader runs
the right way and that jog nudge and scratch feel right; the constants are
`NUDGE_PER_TICK` and `SCRATCH_SECONDS_PER_TICK` (512 ticks per turn, 45 rpm) in
`crates/control/src/dj505.rs`, and `SCRATCH_SMOOTHING_SECONDS` in the engine's deck. Top right is
the debug overlay, a histogram of callback duration as a share of the period budget; a
red bar under it means at least one xrun.

## Key

Each track's musical key is detected during analysis and shown in the deck header,
in Open Key by default (change it in the settings, or with `--key-notation camelot` or
`musical` for one run). It turns green when it mixes with the other deck's key:
the same key, one step round the wheel, or the relative major/minor. With key lock off,
it shows the key the tempo has moved the track to, e.g. `5m (+1)`.

Detection folds each track's spectrum onto the 12 pitch classes and matches it against
Temperley's key profiles. On songs with published keys it gets most right; its usual
slip is reporting the relative major for a minor key (same wheel number, other letter).
A [sidecar](#analysis-from-elsewhere)'s key, if there is one, wins.

## Library and browser

The library database (`~/.local/share/dj/library.db`) holds every track found in the
music folders and on USB drives, which are picked up when mounted. The music folder is
`~/Music` to begin with. **Drop a folder on the window** to add it; Settings → Library
lists the folders and can remove the last one added (its tracks leave the lists, but
their cues stay saved). `--music DIR` (repeatable) uses other folders for one run. A
background thread rescans every two minutes (or on RESCAN) and reads tags from new and
changed files. Tracks are analysed when they're loaded, or when you pick them
(right-click → Analyse); Settings → Library → What to analyse does the whole library in
the background instead.

The browser fills the bottom of the screen. Clicking it (or **B**) gives it the arrow
keys, shown by an outline in the selected deck's colour; clicking anywhere else, or
**Esc**, gives them back to the decks.

- Sources on the left (all tracks, each folder, each USB drive).
- Click a column header to sort; again to reverse.
- **/** or click the search box, then type; every word must match the title, artist,
  album or file name. Enter or Esc leaves the search box.
- ↑/↓ and Page Up/Down select, ←/→ step through the sidebar's views, **Enter** loads
  onto the selected deck (Tab switches), LOAD A / LOAD B (and C / D) load onto that deck, and a
  double-click loads onto the selected deck.
- **Drag a track onto a deck** (its panel or its waveform) to load it there. The deck
  lights up in its colour, or red if it's playing (a playing deck never takes a new
  track).
- Tracks on a deck are marked A/B. Keys are in their wheel colour, filled when they mix
  with what's loaded.
- **Matching** (like Rekordbox's): the tracks that fit the one leading the mix (the sync
  master, else the playing deck with its fader higher), within a BPM tolerance (±3, ±6
  or ±10%, the button in the toolbar; half and double time count) and in a compatible
  key (the same key first, then a step round the wheel or the relative major/minor).
  It follows the tempo and, with key lock off, the key the track really sounds in. The
  tracks on the decks, and copies of them (the same song in another folder or on a USB
  drive), are left out.
- **History**: the tracks played this session, in order. A track counts as played after
  30 seconds with its fader up; played tracks are ticked and dimmed everywhere, so the
  ones still to play stand out. History is saved: if the app restarts within 30
  minutes of the last track played, it carries on the same session. Earlier sessions
  are under **EARLIER SETS** (named by when they started, the last six). SAVE AS
  PLAYLIST keeps any history as a playlist (`Set Tue 10 Nov 21:30`); FORGET (press
  twice) deletes an earlier one.
- **Ratings**: click a star in the RATING column to rate a track (click the same star
  again to clear it). Sorting by rating puts the best first.
- **Crates** (unordered, sorted like the rest) and **playlists** (your order, shown in
  the # column) are in the sidebar. The + by CRATES or PLAYLISTS makes one and you
  type its name (Enter to keep it). Drag a track onto one to add it. While viewing one:
  RENAME, DELETE (press twice), REMOVE the selected track, and in playlists UP / DOWN
  to reorder. All of it is saved in the library at once.

On the DJ-505, turning the browse knob moves the selection (and gives the browser the
arrow keys), pressing it toggles that, and LOAD loads onto that deck.

## Crossfader

Along the bottom of the mixer: left is decks A and C, right is B and D. In the middle
every deck is at full level; moving it either way fades the other side out. It comes after
the channel faders and the beat FX, and doesn't touch the headphone cue. Double-click to
centre it. (Four decks on a very short window hide it while it's centred.) It is bypassed
with per-deck outputs. Settings → Decks → **Crossfader** turns it off: it's hidden, and a
controller's is ignored.

## Importing from Serato

Settings → Library → **Import from Serato** brings in the cues (with their names and
colours) and saved loops that Serato keeps in your files' tags (MP3 and FLAC), and the
crates in a `_Serato_` folder inside a music folder or USB drive. Onset only reads: it
never changes Serato's files or your music.

- Tracks that already have hot cues here keep them, so importing again adds only what's
  new. The library is copied first, to `library before import ….db` beside it.
- Cues keep their slots and loops take free ones; there are eight in all. What doesn't
  fit is counted in the message at the end.
- Serato counts an MP3's time from a little before the music starts (about 51 ms for most
  files). Onset corrects for that from each file's header.
- Beatgrids come across only for tracks Onset's own analysis can't grid, and only with
  one steady tempo: its own grids line up with each other, which sync relies on.
- Crates from another computer are matched by file name, where only one track has it.
- M4A and AIFF tags aren't read yet.

### Analysis from elsewhere

Another program can supply a track's key and beats in a sidecar, `<track>.dj.json` next to
it, which the library imports on its next scan:

```json
{
 "format": "dj-analysis", "version": 1,
 "bpm": 128.0, "first_downbeat": 0.123,
 "key": {"pitch_class": 9, "mode": "minor", "strength": 0.4}
}
```

`first_downbeat` is in seconds, `pitch_class` counts semitones up from C, and each value
may be `null`. The key replaces the app's own. The beatgrid is used only when the app isn't
sure of its own, since the app's grids sit on the attacks the same way on every track
(trackers tend to mark the beat as heard, 10–20 ms later), which is what sync needs.

### Beatgrids

The app finds every track's grid itself (`crates/analysis/src/tempo.rs`): the tempo
from the whole track's onsets, the period and phase from folding them, a straight-line
fit to the attacks on the beats, a whole-number BPM when it stays within 8 ms over the
track, the phase set on the kick markers, and the downbeat where the harmony changes
from bar to bar. `cargo run --release -p dj-loader --example grid_eval -- REFS_DIR`
scores it against reference beats from a neural tracker (see that file). On a sample
of 109 tracks from a real library, against beat_this:

- the grid is on the beat for practically every steady dance track;
- for all tracks with a steady tempo, about 90% of beats land within 25 ms;
- bar starts are right about 85% of the time; and
- tracks without a steady tempo (live drummers, tempo changes, acapellas) can't have
  one constant grid, and are mostly flagged as unsure (not used for sync).

When a grid is wrong, the **GRID** pad mode fixes it by hand: **1 HERE** makes the beat
nearest the playhead the first of the bar, **BEAT ›** moves the bar start by a beat,
**½ BEAT** shifts the grid half a beat, **‹ 2 ms / 2 ms ›** nudge it (hold to repeat),
**BPM ×2 / ÷2** double or halve the tempo, and **RESET** goes back to the analysis.
Each change applies at once and is saved in the library, where it beats re-analysis
and sidecars.

### Phrases

Every track with a beatgrid is split into phrases of 8 or 16 bars, each named for the
part of the song it is: **Intro**, **Groove**, **Buildup**, **Drop**, **Break** or
**Outro** (`crates/analysis/src/phrase.rs`). The phrases start on the bar where the
sound changes, and the names come from how loud each phrase is and whether its drums
and bass are in, compared with the rest of the track. It is made for dance music;
other music still gets phrases, but the names mean less.

- The scrolling waveform has a coloured strip along its bottom edge, with a tag where
  each phrase starts.
- Beside the deck letter, the phrase playing and its bar (**Drop 5/16**), and the next
  different one with how many bars until it starts (**› Break in 12**).
- Under each deck's overview, the whole track's phrases in a row, the one playing
  brighter.

Phrases follow the grid: fixing the grid (GRID pads) moves them too. Their colours are
in themes (`phrases`).

## Hot cues, loops and pads

Each deck has eight pads, with these modes:

- **HOT CUE:** an empty pad stores the playhead, or the current loop if one is playing.
  A set pad jumps there while playing (keeping the beat with quantize on), or plays from
  it while held on a stopped deck, like CUE. **DELETE** then a pad clears it.
  **Right-click** a set pad to name it, pick its colour (A is the slot's own) or delete
  it. Names and colours show on the pads, and colours on the waveforms too.
- **LOOP:** loops of 1/4 to 32 beats that stay on. Another pad changes the length; the
  lit pad again leaves the loop.
- **ROLL:** hold for a loop roll of 1/16 to 8 beats; the track keeps running underneath
  (shown as a faint playhead) and playback rejoins it when you let go.
- **JUMP:** jump 1, 2, 4 or 8 beats back (top row) or forward (bottom row).
- **GRID:** fix the beatgrid by hand (see Beatgrids).
- **STEMS:** pads 1–4 mute and unmute vocals, melody, bass and drums; pads 5–8 play one
  stem alone (press again for all of them). See [Stems](#stems).

The loop row has IN, OUT, 4 BEAT (EXIT while looping), ½X, 2X and RELOOP. Keys: **1–8**
hot cues (hold), **I/O** loop in/out, **L** 4-beat loop / exit, **[ ]** halve/double,
**M** switches the pads between HOT CUE and STEMS (in STEMS mode **1–8** are the stem
pads).

Hot cues live in the library database, `~/.local/share/dj/library.db` by default
(`--library FILE` to choose another).

## After a crash

What is on the decks, where, at what tempo, and the mixer are saved every two seconds
while they change, in `session.toml` next to the library. If the app stops without being
quit (a crash, a power cut), the next start loads the same tracks at the same places,
**paused**. Quitting normally, or starting with tracks on the command line, starts afresh.
If restoring itself goes wrong it isn't tried again.

## Stems

The app separates tracks into vocals, melody, bass and drums by itself, on your
computer. It needs the stem model (84 MB), downloaded once when you ask for it: Settings
→ Library → **Stem model**. (Without a network, put `htdemucs.safetensors` in
`~/.local/share/dj/models/`, `~/Library/Application Support/dj/models/` on macOS or
`%LOCALAPPDATA%\dj\models\` on Windows.)

Then a track gets its stems in any of three ways:

- **Press a stem pad** on a deck whose track has none. They are separated at once, even
  while decks play (on a quarter of the cores, at the lowest priority), starting where the
  deck is, and work from there on after two to four seconds.
- With **Stems** on in Settings → Library, when it is **loaded onto a deck**.
- With Stems on, when it is **analysed** in the library (right-click, or everything with
  *What to analyse* on all tracks). These wait while a deck plays.

The line along the bottom of the deck's overview shows which parts have stems so far. If
the playhead gets to a part that has none (after a jump, say), the whole mix plays until
they come, with a short fade; the pads are grey meanwhile. With several decks waiting, the
one that will run out soonest goes first.

A four-minute track takes about 50 seconds on a 2022 laptop's processor with the decks
stopped, and 30 to 40 on its graphics card (slower as the laptop heats up), which leaves
the processor almost idle. It writes `<track>.stems.flac` next to the track, four stereo stems in one 8-channel FLAC
(50–80 MB), which the library ignores and which also loads with the track from then on.
Four chips (**V M B D**) then appear at the right of the pad tabs: lit while that stem
plays, dark while muted, click to toggle. Mutes pressed before the stems arrive apply
when they do. While separating, the app uses about 700 MB more memory.

**Quality** is chosen in Settings → Library → **Stem quality**:

| | Time | Against the true stems of 50 songs |
| --- | --- | --- |
| Fast | 0.7 × | 0.04 to 0.2 dB worse |
| Standard | 1 | |
| Best | 2.7 × | about 0.1 dB better |

Differences this small are hard to hear; Fast is for computers that can't keep up. Best
does the standard pass first, so stems can be played just as soon, and improves the file
when the decks are stopped; the better stems are there the next time the track is loaded.
Tracks that have stems keep them: *Analyse again* (with Stems on) separates again those of
a lower quality than is set.

**Graphics cards** are used through Vulkan, Metal or Direct3D 12, with no drivers to
install beyond the usual. Because drivers have bugs, each card is tried first: the app
separates a piece on the processor and again on the card, and only uses the card if the
results agree and it is faster. Any failure later on goes back to the processor. What came
of it is in `graphics-cards.toml` next to the library; delete that to try again. Settings →
Library → **Stems on the graphics card** turns it off. The card's other work comes first:
drawing was delayed by 3 ms at most on the cards measured.

The separator is [Demucs](https://github.com/adefossez/demucs) (`htdemucs`), rewritten in
Rust (`crates/separate`): on the same audio it gives what the original gives, to within
rounding.

How it works (`crates/engine/src/stems.rs`):

- **Subtraction, not summing.** The deck plays the original track and subtracts the
  muted stems from it, so with every stem on you hear the file untouched, only muted
  stems cost any CPU, and a stem fades in or out over 12 ms with no click. Muting all
  four leaves the separator's residual (typically 30 dB down).
- **Before the stretcher.** Stems are taken out of the source frames, so key lock costs
  the same with or without them.
- **Compressed in memory.** Stems are re-encoded on load with a small FLAC-like
  lossless codec (`stem_codec.rs`: fixed predictors, Rice codes, 1024-frame blocks) that
  the audio thread can decode without allocating: about 8 µs per block per muted stem.
  A 3.5-minute track's stems take about 80 MB, roughly half their 16-bit size; two
  decks of long tracks fit the spec's ~300 MB.
- **Lined up with the track.** On load the stems are cross-correlated with the decoded
  track (decoders can disagree about where an MP3 starts) and rejected, with a notice,
  if they don't rebuild it to within 12 dB (a stems file from another version of the
  track, say).

`cargo run --release -p dj-loader --example stems -- TRACK [OUT.wav]` reports a stems
file's alignment, residual, size and load time, and can write 20 s with the vocals
taken out to check by ear.

## Bluetooth controllers

Turn the controller on and press **Connect** in Settings → Controller → **Bluetooth
controller**. On a Mac that opens Apple's list to pick it from. On Linux and Windows the app
shows its own list of the Bluetooth LE MIDI controllers nearby: press **Connect** beside
yours (or **↑ ↓** and **Enter**). It is then used rather than any other controller, and
reconnects by itself within about ten seconds of being switched on. **Disconnect** in the
same list lets it go and stops that.

If yours isn't listed, check that no other computer or phone is connected to it. On Linux,
if the list says Bluetooth is off, `rfkill list bluetooth` must not say "blocked: yes";
`rfkill unblock bluetooth` fixes a soft block. On Windows, don't pair the controller in
Windows' own settings: Windows then keeps it to itself. The controllers to reconnect are
kept in `bluetooth.toml` next to the settings file there; on Linux the system keeps them.

## MIDI learn

Any MIDI controller works through MIDI learn. Open the settings (**U**) and click the
**MIDI controller** row: a bar comes up along the bottom. Click a button, knob or fader
on screen, then press or move the one on the controller you want for it; repeat, then
**DONE** (or **Esc**). **CLEAR ALL** forgets the controller's learned controls. Learned
controls win over a built-in mapping.

- Buttons can be learned from notes or CCs; knobs and faders need a CC or pitch bend
  (14-bit), and a button offered for a fader is refused with a message. The track list
  stands for the browse knob, which takes an endless encoder (either common encoding is
  recognised).
- **Platters**: click the deck's waveform (or a bend ◂ ▸ button), then touch the
  platter's top and turn it, then turn it by its side too. A touch-sensitive platter's
  touch note becomes its touch sensor and the turns its jog: turning with a hand on top
  scratches, turning the side nudges. Many platters send a different CC for each way
  of turning, so the jog keeps every one it's turned with until another control is
  picked. A platter without a touch sensor just nudges.
- **Pads**: clicking a pad learns *that pad*, not what it does now, so it follows the
  deck's pad mode (hot cue, loop, roll, jump, grid, stems, sampler) like the on-screen pad.
  The mode tabs above the pads learn as mode buttons, lit while their mode is on.
- Learned controls win over a built-in mapping, so the DJ-505's can be changed too.
- Buttons with a state (play, sync, key lock, hot cues, pads, pad modes, loop, slip,
  reverse, headphone cue, quantize, FX on, sampler pads) get their LED lit by sending the note back, which
  most controllers understand.
- With no controller that the app knows, it connects to the first MIDI input it finds
  (or the one `--midi NAME` names), so it can be taught.

Each controller's controls are saved to `~/.config/dj/mappings/<controller>.toml`
(next to the settings file), one line per control, and can be edited by hand:

```toml
port = "DDJ-400:DDJ-400 MIDI 1"
bindings = [
  { midi = "note 1 0x0B", action = "deck A play" },
  { midi = "cc 1 0x13", action = "deck A fader" },
]
```

`midi` is `note CH NUM`, `cc CH NUM` or `pitch CH` (channels 1–16). Deck actions are
`deck A …` or `deck B …` followed by: play, cue, sync, key lock, pad 1–8 (follows
the pad mode), pad mode hot cue/roll/jump/grid/stems/sampler, hot cue 1–8 (always a
hot cue), loop, loop halve, loop double, loop in, loop out, reloop, slip, reverse,
headphone cue, load, tempo, fader, trim, eq low, eq mid, eq high, filter, jog, jog
touch. The others: quantize,
fx on, fx next, fx tap, fx level, main level, phones level, cue mix, sampler 1–8,
sampler level, browse, browse press, back, crossfader, fx previous, fx shorter, fx longer,
fx switch a, fx switch b. Decks also have: tempo range, start, jump back, jump forward, jog
search, clear hot cue 1–8, and pad 1–8 as MODE (which switches the pads to that mode).

`cargo run -p dj-control --example fake_controller` makes a virtual controller (Linux)
for trying it without hardware.

## Slip and reverse

**REV** (or **D**) plays the deck backwards at its tempo, fading in and out so the
switch doesn't click; it stops at the start of the track. Backwards playback is
varispeed (the stretcher only reads forwards), so key lock doesn't apply while
reversing; at 0% tempo nothing changes pitch.

**SLIP** (or **J**) is CDJ-style slip mode: the track keeps running underneath (shown as
a thin marker on the waveform) while a loop, reverse, a scratch or a held hot cue takes
the playhead away, and playback rejoins it when that ends. Reverse with slip on is a
censor. Roll pads always slip, with or without SLIP.

## Sampler

One bank of eight sample slots, shared by both decks' pads: the **SAMPLER** pad mode
(or **N**; keys 1–8 play the pads). Samples go to the main output, at the level of the
small knob next to SYNC, and come back after a restart (the bank is kept in the
settings file).

- **Loading:** pick a file in the browser and press an empty pad (they say LOAD).
  Samples can be up to 60 s; whole tracks belong on a deck. **DELETE** then a pad
  empties it.
- **Play modes** (**MODE** then a pad cycles them): **ONE SHOT** (orange) plays to the
  end and restarts on a second press, **GATE** (purple) plays while held, **LOOP**
  (green) repeats until pressed again.
- **Quantize:** with quantize on and a deck playing, a press starts on the next beat.
- **SYNC:** loops play at the main deck's tempo (the sync master, else the playing deck
  with the higher fader). They're sped up or slowed down to fit, so their pitch moves
  with the tempo, as with key lock off. The sample's own tempo comes from its length,
  assuming it's a whole number of bars (1, 2, 4… beats between 85 and 170 BPM), so
  trim loops to the bar. One-shots and gated samples always play at their own speed.

## Beat FX

One effect unit, in the top bar either side of the phase meter: **FX** (on/off), the
effect (◂ ▸ or click the name), its length in beats (◂ ▸: 1/4, 1/2, 3/4, 1, 2, 4, 8,
16), the target (**A**, **B** or **MAIN**), the LEVEL knob, and **TAP** with the FX
tempo. Keys: **F** on/off, **G** next effect, **Z / X** shorter/longer, **V** tap.

- **ECHO** repeats every length, darker each time; **REVERB** decays over the length.
  Both are sends: turning the FX off stops feeding them and the tail rings out. While
  on, the dry signal dips slightly as LEVEL rises, so the sum doesn't get louder.
- **FILTER** sweeps a resonant low-pass down and back up once per length, open on the
  beat; **FLANGER** sweeps once per length; **ROLL** repeats the current division of
  the beat, starting on the grid, and rejoins the track when switched off. These are
  inserts: LEVEL is the dry/wet balance.

The FX tempo and beat phase come from the target deck's grid (for MAIN: the sync
master, else the playing deck with the higher fader). TAP (two or more taps) overrides
it; click the tempo next to TAP to follow the decks again. The unit sits after the
channel faders, so an echo tail carries on after the fader comes down, and it is
bypassed with per-deck outputs. Changing the effect or the target fades rather than
clicks.

`cargo run --release -p dj-loader --example fx_render -- TRACK OUT_DIR` renders 16 s of
a track through each effect (on from 4 s to 10 s) into WAVs, and prints what each
costs per 128-frame callback (about 2–3% here, both decks' playback included).

## Settings

The sliders button at the top right (or **U**) opens the settings. **↑/↓** choose a
row, **◂ ▸** (or **←/→**, or a click on the value) change it, **Esc** closes. Every
change applies at once and is saved to `~/.config/dj/settings.toml` (macOS:
`~/Library/Application Support/dj/settings.toml`; `--settings FILE` uses another).

- **Audio:** output device, buffer size and outputs (internal mix, or per deck: A on
  1–2 and B on 3–4 for an external mixer, with the software EQ, faders and filter
  bypassed). These reopen the audio stream on the spot; the decks carry on after a
  short gap. If the new setup won't open (say, per-deck outputs on a 2-channel device),
  the old one is kept and the row says why. When the dropout watchdog has had to raise
  the buffer, the buffer row says so.
  If the saved device is missing at start, or is unplugged while playing, the app moves
  to the system's default output and says so.
- **Decks:** tempo range and key lock, for both decks now and at every start (**R**
  and **K** still change one deck), quantize (on by default), and whether there is a
  [crossfader](#crossfader).
- **Display:** key notation (Open Key, Camelot, musical), waveform colours and the
  [theme](#themes).
- **Library:** music folders, and what is analysed and when.
- **Controller:** the MIDI controller and [MIDI learn](#midi-learn), and whether its SAMPLER
  button and pads do stems (its stem pads then do the sampler).
- **About:** the version, copyright and licence.

Command-line options (`--device`, `--buffer`, `--rate`, `--key-notation`,
`--waveform`) override the file for that run and are never written into it. A file
that can't be read is kept as `settings.toml.bad` and the defaults are used.

## Themes

The built-in themes include **dark** (the default), **contrast** (brighter text and
edges), **daylight** (light panels for bright rooms; the waveform lanes stay dark),
gruvbox, catppuccin, everforest, nord, dracula, tokyo-night, solarized-dark and
rose-pine. Pick one in the settings, or `--theme NAME` for one run.

Your own themes are TOML files in `~/.config/dj/themes/` (next to the settings file).
`dj --write-theme NAME` writes `themes/NAME.toml` with every colour listed and what it's
for, starting from the current built-in theme; pick NAME in the settings and edit the
file: saved changes show within a second, no restart. Colours are `"#rrggbb"` or
`"#rrggbbaa"`; a file can name a `base` theme and list only the colours it changes:

```toml
base = "daylight"
[colors]
panel = "#e8e0d0"
decks = ["#0060ff", "#ff6000"]
hot_cues = ["#ff0000", "#ff8000", "#ffd000", "#00c040", "#00c0d0", "#0060ff", "#8040ff", "#ff40c0"]
```

Mistakes (an unknown colour name, a value that isn't a colour) are listed on the
settings screen's Theme row and the rest of the file still applies. The waveforms keep
their own colours (the waveform colours setting).

## Recording

**REC** in the top bar (or **W**) records the main output, exactly as sent to the
speakers, to a 24-bit WAV at the engine's sample rate. The button shows how long it
has been recording; press it again to stop. Files are named by the local date and time
(`2026-11-10 21-04-33.wav`) and go into `Recordings` in the music folder
(`~/Music/Recordings`, or `--recordings DIR`), so they appear in the library.
With per-deck outputs the mix happens in the external mixer, so REC captures only what
goes to outputs 1–2 (deck A).

The audio thread only copies the main bus into a 4-second lock-free queue; a writer
thread saves it. If the disk stalls for longer than that, the gap is filled with
silence (keeping the timing right) and reported when the recording stops. While
recording, the file is called `….wav.part` with its header updated every second; if
the app dies, the next start repairs and renames it. A recording longer than WAV's
4 GB limit (about 4 hours at 48 kHz) carries on in `… part 2.wav`.

Each recording gets a **tracklist** next to it: `<name>.txt`, one line per track with
its time (`3. 12:41 Artist – Title`, ready to paste into a mix's description), and
`<name>.cue`, a CUE sheet so players can skip between tracks. A track is listed once it
has been heard for 30 seconds, at the time it was first heard (playing with its fader
up). Both files are rewritten as each track is added, so a crash loses nothing.

## Real-time audio and memory

The app is meant to run on a Raspberry Pi with 2 GB, so it keeps its memory small and
keeps everything else away from the audio thread:

- **Tracks are held as 16-bit samples** (with 2× headroom, about 90 dB of range): a
  six-minute track takes 69 MB rather than 138 MB. One deck playing a 6½-minute track
  is about 120 MB for the whole app without the UI.
- **Background work gives way.** Decoding and analysing a track being loaded runs at a
  lower priority (nice 10), the library thread at the lowest (nice 19), and the
  library's analysis and timed rescans pause while any deck plays: decoding whole
  tracks allocates and frees a lot of memory, which on a machine short of memory
  stalls everything.
- **Memory is locked** (never swapped out, code included) when the system allows it:
  `ulimit -l unlimited`, or `LimitMEMLOCK=infinity` in the systemd unit. With the usual
  desktop limit of 8 MB it isn't, and the log says so.
- **The audio thread should be real-time.** The settings screen's device row says
  whether it is. cpal only promotes the thread for a
  hardware device (`--device hw:…`, as on the Pi), and needs permission: `ulimit -r`
  above 0 (or `LimitRTPRIO=95` in the systemd unit, or membership of a group that
  `/etc/security/limits.d` gives `rtprio`). Through a sound server's ALSA plugin (the
  desktop default) it stays a normal thread, so a busy desktop can still cause
  dropouts.

## Key lock and sync

Key lock runs each deck through a time-stretcher; on this machine two locked decks use
about 2% of each 2.7 ms callback (7% worst case): `cargo run --release -p dj-stretch
--example stretch_cost`. The stretcher's C++ is in `third_party/` and only needs a C++
compiler. The playhead always shows the frame you hear: the stretcher is primed on every
start and jump so its first output is exactly that frame.

The beatgrid is fitted to the kick markers; grids with a confidence under 0.6 are not
used (the header shows `~BPM` and sync is unavailable for that deck).

SYNC works as in Serato or Rekordbox. Turning it on for a deck when no deck leads syncs
another deck with a track too and makes that one the **master** (a playing deck first,
else the one across: A↔B, C↔D; or this deck becomes master if no other has a track).
Followers take the master's tempo and stay on its beat, correcting drift with a
rate offset of at most ±4%. Tempo changes on any synced deck move them all. Turning SYNC
off keeps the deck's current tempo; if the master turns it off, another synced deck leads.
Master always moves to a deck that is playing: when the master stops (paused, or its
track runs out) while another synced deck plays, that deck takes over at its tempo,
and loading a new track onto the master hands over first. So the tempo carries on from
track to track and never jumps to the next track's BPM. If the new master's tempo is
past its fader's range, the range widens to fit.
Nudging either synced deck (jog, bend buttons, **,/.**, or a scratch) moves where the
follower sits against the master's beat, and sync then holds that offset instead of
pulling back to the beatgrids, so a nudge fixes a sync that's slightly off. Turning
SYNC on again, or loading a track, goes back to the grids.
A following deck you start lands on the master's beat (plus any nudged offset). Pressing S says on screen what
happened, or why sync isn't possible (an empty deck, or a deck with no beatgrid).

Quantize (**Q**, on at start unless the settings say otherwise) makes cue points snap to the nearest beat and ←/→ jump by whole bars
(4 beats), so jumping never knocks a deck off the beat. Hot cues, loops and beat jump snap too.
