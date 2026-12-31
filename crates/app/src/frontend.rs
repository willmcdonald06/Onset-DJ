// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app's UI delegate: keyboard, pointer and dropped files to commands; engine state
//! to the screen. See [`layout`] for where things go; the views live in the submodules.

mod bluetooth;
mod browser_view;
mod chrome;
mod controller_view;
mod cue_view;
mod deck_view;
mod drop_view;
mod fx_view;
mod grabs;
mod layout;
mod look;
mod menu_view;
mod mixer_view;
mod painter;
mod settings_view;
pub(crate) mod theme;
mod touch;
mod touch_layout;
mod touch_view;
mod waves;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dj_analysis::Key as MusicalKey;
use dj_analysis::KeyNotation;
use dj_analysis::{Parts as AnalysisParts, Phrase, TrackAnalysis, Transient};
use dj_audio_io::{AudioOutput, CallbackStats, Rescue};
use dj_engine::{
    ChannelControl, Command, DECKS, DeckAction, DeckId, DeckSnapshot, EngineHandle, EngineSnapshot,
    FxControl, HOT_CUES, HotCue, MasterControl, OutputMode, SAMPLER_SLOTS, STEM_COUNT,
    SamplerControl, Stem, StemData, TempoRange, Transport,
};
use dj_library::{AnalysisSource, CollectionKind, CueKind, CueLabel, Library, StoredCue};
use dj_ui::WaveformStyle;

use crate::brand;
use crate::browser::{Browser, Column, Filter, MatchRef, track_key};
use crate::library_worker::{LibraryWorker, WorkerEvent, to_library, trusted_grid};
use crate::recorder::{self, RecordEvent, Recorder};
use crate::session::{self, Session, SessionFile};
use crate::settings::{BUFFER_CHOICES, DisplayMode, Settings, TouchView, tempo_range_percent};
use crate::stem_model::{self, StemModel};
use crate::stem_worker::Playhead;
use crate::tracklist::{self, Tracklist};
use dj_control::{ControlRequest, DeckTarget, GlobalTarget, Target, UiEvent};
use dj_engine::BeatGrid;
use dj_loader::{LoadEvent, Loader, TrackInfo};
use dj_separate::Quality;
use dj_ui::{Delegate, Flow, FrameSize, Input, Key, PointerId, Scene};
use std::sync::mpsc;

use bluetooth::BluetoothPicker;
use browser_view::BrowserView;
use chrome::TopBar;
use controller_view::MenuButton;
use cue_view::CueEditor;
use deck_view::{DeckView, KeyDisplay};
use drop_view::{DropDeck, FileDrop, FileHover};
use grabs::{Grab, Grabs, RollAfter};
use layout::{Area, Layout};
use menu_view::{ContextMenu, Entry, MenuItem, MenuView};
use mixer_view::MixerView;
use painter::Painter;
use settings_view::{
    LearnAction, LearnBar, RowView, SettingRow, SettingsAction, SettingsTab, SettingsView,
};
use touch::{TouchAction, TouchState};
use touch_layout::Opened;
use touch_view::DeckTools;

const SEEK_SECONDS: f32 = 4.0;
/// Tempo change per Up/Down press: 0.02%, a CDJ's finest step. Holding the key glides.
const TEMPO_FINE: f32 = 0.0002;
/// Tempo change per Page Up/Down press.
const TEMPO_COARSE: f32 = 0.01;
/// Nudge per ,/. key event; key repeat sends ~30 a second.
const KEY_NUDGE: f32 = 0.01;
const STATS_LOG_INTERVAL: Duration = Duration::from_secs(10);
/// Seconds shown across the scrolling waveforms at 1:1 tempo, and zoom limits.
const DEFAULT_ZOOM_SECONDS: f64 = 8.0;
const ZOOM_RANGE: (f64, f64) = (2.0, 32.0);
/// Phase offsets beyond this are drawn as a full bar.
const PHASE_BAR_MS: f64 = 50.0;
/// How long a notice stays on screen.
const NOTICE_SECONDS: Duration = Duration::from_secs(5);

/// Pointer travel (pixels) before pressing a browser row becomes dragging it.
const DRAG_START: f32 = 8.0;
/// Two clicks on the same browser row within this load it.
const ROW_DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Reload the browser's list from the library at most this often while it changes.
const BROWSER_RELOAD: Duration = Duration::from_millis(700);
/// Held tempo, nudge and zoom buttons start repeating after this, then fire at this rate.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_INTERVAL: Duration = Duration::from_millis(35);
/// Zoom factor per mouse-wheel notch over a waveform.
const WHEEL_ZOOM: f64 = 1.15;
/// Two presses on the same slider within this reset it.
const DOUBLE_CLICK: Duration = Duration::from_millis(350);
/// Centred sliders snap to the centre within this fraction of their travel.
const CENTRE_SNAP: f32 = 0.02;
/// Pixels of vertical drag that turn a knob from one end to the other.
const KNOB_TRAVEL: f32 = 160.0;
/// Meters fall by this fraction of full scale per frame.
const METER_FALL: f32 = 0.025;
/// Auto-loop lengths, in beats.
const LOOP_BEATS: (f32, f32) = (1.0 / 32.0, 32.0);
/// Beat loop pads: label and length in beats.
const LOOP_PADS: [(&str, f32); 8] = [
    ("1/4", 0.25),
    ("1/2", 0.5),
    ("1", 1.0),
    ("2", 2.0),
    ("4", 4.0),
    ("8", 8.0),
    ("16", 16.0),
    ("32", 32.0),
];
/// Roll pads: label and length in beats.
const ROLL_PADS: [(&str, f32); 8] = [
    ("1/16", 0.0625),
    ("1/8", 0.125),
    ("1/4", 0.25),
    ("1/2", 0.5),
    ("1", 1.0),
    ("2", 2.0),
    ("4", 4.0),
    ("8", 8.0),
];
/// Beat jump pads: back on the top row, forward on the bottom.
const JUMP_PADS: [(&str, f32); 8] = [
    ("‹ 1", -1.0),
    ("‹ 2", -2.0),
    ("‹ 4", -4.0),
    ("‹ 8", -8.0),
    ("1 ›", 1.0),
    ("2 ›", 2.0),
    ("4 ›", 4.0),
    ("8 ›", 8.0),
];

/// What a deck's eight pads do (shared with MIDI learn, so learned pads follow it).
pub use dj_control::PadMode;

/// A deck's pad mode, and whether the next hot cue pad press deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct PadState {
    mode: PadMode,
    delete_armed: bool,
    /// MODE was pressed: the next sampler pad pressed changes its play mode.
    mode_armed: bool,
}

/// What the app knows about the track on one deck, beyond the engine snapshot.
#[derive(Default)]
struct DeckInfo {
    track: Option<TrackInfo>,
    analysis: Option<Arc<TrackAnalysis>>,
    /// Attacks found in the analysis's waveform, for the spike markers.
    transients: Vec<Transient>,
    /// The track's phrases, and the grid they were found on (redone when it moves).
    phrases: Vec<Phrase>,
    phrase_grid: Option<BeatGrid>,
    /// The file, as the library knows it.
    path: Option<PathBuf>,
    /// The key from the library: a sidecar's (which beats the app's own), or the
    /// app's from an earlier analysis when it wasn't looked for on loading.
    stored_key: Option<MusicalKey>,
    /// Hot cues as last saved (or restored), to spot changes worth saving.
    saved_cues: [HotCue; HOT_CUES],
    /// Their names and colours.
    cue_labels: [CueLabel; HOT_CUES],
    /// The engine has the restored cues; until then its (empty) cues aren't saved.
    cues_restored: bool,
    pads: PadState,
    /// Length of the next auto loop.
    loop_beats: LoopBeats,
    /// The track's library id, once looked up (`Some(None)`: not in the library).
    library_id: Option<Option<i64>>,
    /// Its id and its copies' (the same song elsewhere), worked out with the id.
    copies: Vec<i64>,
    /// Seconds it has been heard (playing with its fader up), to count it as played.
    heard: f64,
    /// When it was first heard in the running recording (seconds into it).
    on_air_at: Option<f64>,
    /// It is in the recording's tracklist.
    listed: bool,
}

/// A track counts as played (marked, and added to History) after this much listening.
const PLAYED_SECONDS: f64 = 30.0;
/// A restart within this long of the last track played carries on the same session.
const SESSION_RESUME_SECONDS: i64 = 30 * 60;
/// Earlier sessions listed in the browser.
const SESSIONS_SHOWN: usize = 6;

/// Auto-loop length in beats; 4 to start with.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LoopBeats(f32);

impl Default for LoopBeats {
    fn default() -> Self {
        Self(4.0)
    }
}

/// Everything the frontend runs with.
pub struct Parts {
    pub engine: EngineHandle,
    pub loader: Loader,
    pub audio: AudioOutput,
    /// Decks to start as soon as their first track is loaded (`--play`).
    pub play_on_load: [bool; DECKS],
    pub library: Option<Library>,
    /// The settings in use (the file plus command-line overrides).
    pub settings: Settings,
    /// The settings as saved in the file: the settings screen edits and saves these.
    pub saved_settings: Settings,
    pub settings_path: PathBuf,
    /// `--channels`, kept when the settings screen reopens the device.
    pub channels: Option<u16>,
    pub worker: Option<LibraryWorker>,
    /// Browsing and loading from the controller.
    pub controller_events: mpsc::Receiver<UiEvent>,
    /// Records the main output; `None` if it couldn't start.
    pub recorder: Option<Recorder>,
    /// MIDI learn requests to the control thread (`None` with --no-midi).
    pub control_requests: Option<mpsc::Sender<ControlRequest>>,
    /// Problems starting up, to show the user.
    pub notices: Vec<String>,
    /// Where the decks are saved in case of a crash.
    pub session: Option<SessionFile>,
    /// Put back what a crash left there.
    pub restore: bool,
}

/// The connected MIDI controller, as the control thread reported it.
struct Midi {
    name: String,
    built_in: bool,
    learned: usize,
}

/// MIDI learn in progress.
#[derive(Default)]
struct Learning {
    /// The control picked on screen, and where it was drawn.
    waiting: Option<(Target, Area)>,
    status: String,
}

pub struct Frontend {
    engine: EngineHandle,
    loader: Loader,
    audio: AudioOutput,
    stats: Arc<CallbackStats>,
    /// Deck that keys and dropped files act on.
    selected: DeckId,
    decks: [DeckInfo; DECKS],
    /// Deck the held CUE key went to, so its release goes to the same deck.
    cue_held: Option<DeckId>,
    zoom_seconds: f64,
    /// Decks to start as soon as their first track is loaded (`--play`).
    play_on_load: [bool; DECKS],
    /// The analyses each deck's last load asked for.
    load_parts: [AnalysisParts; DECKS],
    /// A message for the user (e.g. why a load failed) and when it was posted.
    notice: Option<(String, Instant)>,
    /// Shown after it, one by one.
    waiting_notices: Vec<String>,
    /// Clickable areas from the last frame.
    hits: Vec<Hit>,
    /// Where the mouse last was, for hover.
    mouse: Option<(f32, f32)>,
    /// The last frame's UI scale (physical pixels per logical pixel).
    scale: f32,
    /// What the mouse and each finger are holding.
    grabs: Grabs,
    /// The last slider pressed and when, for double-click resets.
    last_slider_press: Option<(Slider, Instant)>,
    /// Where hot cues are kept; `None` if it couldn't be opened.
    library: Option<Library>,
    settings: Settings,
    saved_settings: Settings,
    settings_path: PathBuf,
    channels: Option<u16>,
    /// The settings screen is open, with this row selected.
    settings_open: Option<SettingRow>,
    /// The list of Bluetooth controllers, in place of the settings while it is open.
    bluetooth: Option<BluetoothPicker>,
    /// Output devices, read when the settings screen opens.
    device_names: Vec<String>,
    /// What each sampler slot holds, by file name, for the pads.
    sample_names: [Option<String>; SAMPLER_SLOTS],
    /// When the sampler's level, sync or modes were last saved.
    last_sampler_save: Instant,
    /// Why the last audio change didn't work, shown on that row of the settings screen.
    audio_problem: Option<(SettingRow, String)>,
    worker: Option<LibraryWorker>,
    controller_events: mpsc::Receiver<UiEvent>,
    browser: Browser,
    /// Cover art thumbnails for the browser and the deck headers.
    artwork: crate::artwork::Artwork,
    /// The library changed; reload the browser's list soon.
    browser_dirty: bool,
    stem_model: StemModel,
    /// What separated stems last.
    stem_device: Option<String>,
    /// Tracks being separated, and their stems so far.
    stems_coming: Vec<(PathBuf, Arc<StemData>)>,
    last_playheads: Instant,
    /// Each deck's muted stems at the last frame, to notice presses.
    muted_stems: [[bool; STEM_COUNT]; DECKS],
    last_browser_reload: Instant,
    /// Rows the browser showed last frame (for paging and keeping the selection visible).
    browser_visible: usize,
    /// The browser has the arrow keys (it was clicked, or B pressed).
    browser_focus: bool,
    /// The keyboard help is open.
    show_help: bool,
    /// The effects dropdown, open under this button.
    fx_menu: Option<Area>,
    /// Meter levels with a falling release: decks A to D, then main.
    meters: [f32; DECKS + 1],
    /// Last browser row clicked and when, for double-click loading.
    last_row_click: Option<(usize, Instant)>,
    /// A crate or playlist whose name is being typed: its id and the text so far.
    naming: Option<(i64, String)>,
    /// The hot cue whose name and colour are being edited.
    cue_editor: Option<CueEditor>,
    /// The browser's right-click menu, while open.
    menu: Option<ContextMenu>,
    /// DELETE was pressed once on the crate or playlist being viewed.
    delete_armed: bool,
    last_stats_log: Instant,
    last_xruns: u64,
    recorder: Option<Recorder>,
    control_requests: Option<mpsc::Sender<ControlRequest>>,
    /// Each deck's pad mode and whether the UI takes pad presses, as last told to the
    /// control thread.
    pads_told: [Option<(PadMode, bool)>; DECKS],
    midi: Option<Midi>,
    learning: Option<Learning>,
    /// The deck panels and waveform lanes, where a dragged track can be dropped.
    drop_zones: [[Area; 2]; DECKS],
    /// Files being dragged over the window.
    file_hover: Option<FileHover>,
    last_frame: Instant,
    /// The theme file in use (if not a built-in theme) and when it was last changed,
    /// to reload it when it's saved.
    theme_file: Option<(PathBuf, Option<std::time::SystemTime>)>,
    /// What was wrong with the theme, for the settings screen.
    theme_problem: Option<String>,
    last_theme_check: Instant,
    /// The audio thread was found not to be real-time and the user has been told.
    told_not_realtime: bool,
    /// This session's id in the play history: when it started (Unix seconds).
    session: i64,
    /// What has been played in the running recording.
    tracklist: Option<Tracklist>,
    session_file: Option<SessionFile>,
    /// As last saved, and when that was looked at.
    last_session: Session,
    last_session_save: Instant,
    /// What to do to each deck once the track from the session before is loaded.
    restoring: [Option<session::Deck>; DECKS],
    touch: TouchState,
}

/// How often the stem worker is told where the decks are.
const PLAYHEAD_REPORT: Duration = Duration::from_millis(200);
/// How often the session is saved.
const SESSION_SAVE: Duration = Duration::from_secs(2);

impl Frontend {
    pub fn new(parts: Parts) -> Self {
        let Parts {
            engine,
            loader,
            audio,
            play_on_load,
            library,
            settings,
            saved_settings,
            settings_path,
            channels,
            worker,
            controller_events,
            recorder,
            control_requests,
            notices,
            session,
            restore,
        } = parts;
        let mut frontend = Self {
            engine,
            loader,
            stats: audio.stats(),
            audio,
            selected: DeckId::A,
            decks: Default::default(),
            cue_held: None,
            zoom_seconds: DEFAULT_ZOOM_SECONDS,
            play_on_load,
            load_parts: [AnalysisParts::ALL; DECKS],
            notice: None,
            waiting_notices: Vec::new(),
            hits: Vec::new(),
            mouse: None,
            scale: 1.0,
            grabs: Grabs::default(),
            last_slider_press: None,
            library,
            settings,
            saved_settings,
            settings_path,
            channels,
            settings_open: None,
            bluetooth: None,
            sample_names: Default::default(),
            last_sampler_save: Instant::now(),
            device_names: Vec::new(),
            audio_problem: None,
            worker,
            controller_events,
            browser: Browser::new(),
            artwork: crate::artwork::Artwork::new(dj_platform::data_dir().join("artwork")),
            browser_dirty: true,
            stem_model: StemModel::current(),
            stem_device: None,
            stems_coming: Vec::new(),
            last_playheads: Instant::now(),
            muted_stems: Default::default(),
            last_browser_reload: Instant::now(),
            browser_visible: 10,
            browser_focus: false,
            show_help: false,
            fx_menu: None,
            meters: [0.0; DECKS + 1],
            last_row_click: None,
            naming: None,
            cue_editor: None,
            menu: None,
            delete_armed: false,
            last_stats_log: Instant::now(),
            last_xruns: 0,
            recorder,
            control_requests,
            pads_told: [None; DECKS],
            midi: None,
            learning: None,
            drop_zones: [[Area::new(0.0, 0.0, 0.0, 0.0); 2]; DECKS],
            file_hover: None,
            last_frame: Instant::now(),
            theme_file: None,
            theme_problem: None,
            last_theme_check: Instant::now(),
            told_not_realtime: false,
            session: unix_now(),
            tracklist: None,
            session_file: session,
            last_session: Session::default(),
            last_session_save: Instant::now(),
            restoring: Default::default(),
            touch: TouchState::default(),
        };
        frontend.reload_browser();
        frontend.start_session();
        frontend.restore_sampler();
        frontend.apply_theme();
        frontend.restore_session(restore);
        if !notices.is_empty() {
            frontend.waiting_notices = notices;
            let first = frontend.waiting_notices.remove(0);
            frontend.notify(first);
        }
        frontend
    }

    /// Put back what was on the decks when the app last stopped without being quit.
    /// Nothing starts playing.
    fn restore_session(&mut self, wanted: bool) {
        let Some(session) = self.session_file.as_ref().and_then(SessionFile::take) else {
            return;
        };
        if !wanted {
            return;
        }
        for command in session.mixer_commands() {
            self.send(command);
        }
        let mut count = 0;
        for d in session.decks {
            let Some(deck) = DeckId::ALL.get(d.deck).copied() else {
                continue;
            };
            if d.path.is_file() {
                self.load_to(deck, d.path.clone());
                self.restoring[deck.index()] = Some(d);
                count += 1;
            }
        }
        if count > 0 {
            self.notify(
                "The app stopped unexpectedly: the decks are back where they were, paused."
                    .to_string(),
            );
        }
    }

    /// A track finished loading: if it's one being restored, put its deck back.
    fn restore_deck(&mut self, deck: DeckId) {
        let Some(saved) = self.restoring[deck.index()].take() else {
            return;
        };
        let state = self.engine.snapshot();
        let d = *state.deck(deck);
        let same = self.decks[deck.index()]
            .path
            .as_ref()
            .is_some_and(|path| *path == dj_platform::canonical(&saved.path));
        // Not if it's been used already.
        if same && !d.transport.is_moving() && d.position == d.cue {
            for command in saved.commands(deck, state.sample_rate) {
                self.send(command);
            }
        }
    }

    fn save_session(&mut self) {
        if self.last_session_save.elapsed() >= SESSION_SAVE {
            self.write_session();
        }
    }

    fn write_session(&mut self) {
        let Some(file) = &self.session_file else {
            return;
        };
        if self.restoring.iter().any(Option::is_some) {
            return;
        }
        self.last_session_save = Instant::now();
        let state = self.engine.snapshot();
        let paths = std::array::from_fn(|i| self.decks[i].path.as_deref());
        let session = Session::new(&state, paths);
        if session == self.last_session {
            return;
        }
        match session.decks.is_empty() {
            true => file.clear(),
            false => file.save(&session),
        }
        self.last_session = session;
    }

    fn send(&mut self, command: Command) {
        if let Err(err) = self.engine.send(command) {
            tracing::warn!("{err}");
        }
    }

    fn deck_action(&mut self, action: DeckAction) {
        self.send(Command::deck(self.selected, action));
    }

    /// Eject the selected deck, unless it's playing (as everywhere else, so a slip of the
    /// finger never cuts the music).
    fn eject_selected(&mut self) {
        let deck = self.selected;
        match self.engine.snapshot().deck(deck).transport.is_moving() {
            true => self.notify(format!("Deck {deck:?} is playing: pause it to eject.")),
            false => self.deck_action(DeckAction::Eject),
        }
    }

    /// Scan a folder dropped on the window into the library.
    fn add_music_folder(&mut self, folder: PathBuf) {
        let folder = dj_platform::canonical(folder);
        let known = self
            .settings
            .music_folders()
            .iter()
            .any(|f| folder.starts_with(dj_platform::canonical(f)));
        if known {
            self.notify(format!("{} is already in the library.", tilde(&folder)));
            return;
        }
        let Some(worker) = &self.worker else {
            self.notify("The library isn't open, so folders can't be added.".to_string());
            return;
        };
        let mut folders = self.settings.music_folders();
        folders.push(folder.clone());
        worker.set_folders(folders);
        // Said first, so a failure to save replaces it.
        self.notify(format!("Adding {} to the library.", tilde(&folder)));
        self.change_settings(|s| s.add_music_folder(folder.clone()));
    }

    /// Stop scanning the music folder added last.
    fn remove_last_music_folder(&mut self) {
        let Some(folder) = self.settings.music_folders.last().cloned() else {
            if !self.forget_folder() {
                self.notify(format!("{}.", touch::ADDING_FOLDERS));
            }
            return;
        };
        self.notify(format!("{} is no longer scanned.", tilde(&folder)));
        self.change_settings(|s| s.music_folders.retain(|f| *f != folder));
        if let Some(worker) = &self.worker {
            worker.set_folders(self.settings.music_folders());
        }
    }

    /// Change the selected deck's tempo by `step` (a rate change, e.g. 0.0002 = 0.02%).
    fn adjust_tempo(&mut self, step: f32) {
        self.adjust_tempo_of(self.selected, step);
    }

    fn adjust_tempo_of(&mut self, deck: DeckId, step: f32) {
        let state = *self.engine.snapshot().deck(deck);
        let range = state.tempo_range.fraction();
        let fader = (state.tempo_fader + step / range).clamp(-1.0, 1.0);
        self.send(Command::deck(deck, DeckAction::SetTempo { fader }));
    }

    /// Do what a button press asks.
    fn press(&mut self, action: UiAction) {
        match action {
            UiAction::Deck(deck, action) => {
                self.send(Command::deck(deck, action));
            }
            UiAction::Cue(deck) => {
                self.send(Command::deck(deck, DeckAction::CuePress));
            }
            UiAction::Tempo(deck, step) => self.adjust_tempo_of(deck, step),
            UiAction::Nudge(deck, amount) => {
                self.send(Command::deck(deck, DeckAction::Nudge { amount }))
            }
            UiAction::Sync(deck) => self.toggle_sync(deck),
            UiAction::Quantize => self.toggle_quantize(),
            UiAction::Pfl(deck) => self.send(Command::channel(deck, ChannelControl::TogglePfl)),
            UiAction::Zoom(factor) => self.zoom(factor),
            UiAction::Select(deck) => self.selected = deck,
            UiAction::HotCue(deck, slot) if self.edit_armed_cue(deck, slot) => {}
            UiAction::HotCue(deck, slot) => {
                let pads = &mut self.decks[deck.index()].pads;
                match std::mem::take(&mut pads.delete_armed) {
                    true => self.send(Command::deck(deck, DeckAction::HotCueClear(slot))),
                    false => self.send(Command::deck(deck, DeckAction::HotCuePress(slot))),
                }
            }
            UiAction::Roll(deck, beats) => {
                self.send(Command::deck(deck, DeckAction::RollPress { beats }))
            }
            UiAction::PadMode(deck, mode) => {
                let pads = &mut self.decks[deck.index()].pads;
                pads.mode = mode;
                pads.delete_armed = false;
                pads.mode_armed = false;
                self.touch.edit_armed[deck.index()] = false;
                self.touch.tools[deck.index()] = touch::DeckTool::Pads;
            }
            UiAction::Touch(action) => self.touch_action(action),
            UiAction::LoadSelected(deck) => self.load_selected(deck),
            UiAction::Record => self.toggle_recording(),
            UiAction::Settings(action) => self.settings_action(action),
            UiAction::SamplerPad(deck, slot) => self.sampler_pad(deck, slot),
            UiAction::SamplerModeArm(deck) => {
                let pads = &mut self.decks[deck.index()].pads;
                pads.mode_armed = !pads.mode_armed;
                pads.delete_armed = false;
            }
            UiAction::SamplerSync => self.send(Command::Sampler(SamplerControl::ToggleSync)),
            UiAction::MatchTolerance => self.browser.cycle_match_tolerance(),
            UiAction::Learn(LearnAction::Done) => self.stop_learning(),
            UiAction::Learn(LearnAction::Clear) => {
                self.control_request(ControlRequest::ClearLearned)
            }
            UiAction::Rescan => {
                if let Some(worker) = &self.worker {
                    worker.rescan();
                    self.notify("Rescanning the library…".to_string());
                }
            }
            UiAction::AddFolder => self.pick_folder(),
            UiAction::Help => self.show_help = !self.show_help,
            UiAction::FxStrip => {
                let on = !self.settings.fx_strip;
                self.change_settings(|s| s.fx_strip = on);
            }
            UiAction::FxMenu => self.fx_menu = self.fx_menu.is_none().then_some(layout::NONE),
            UiAction::FxPick(kind) => {
                self.fx_menu = None;
                self.send(Command::Fx(FxControl::SetKind(kind)));
            }
            UiAction::Fx(control) => self.send(Command::Fx(control)),
            UiAction::Grid(deck, edit) => self.edit_grid(deck, edit),
            UiAction::SplitCue => {
                let on = !self.engine.snapshot().master.split_cue;
                self.send(Command::Master(MasterControl::SplitCue(on)));
            }
            UiAction::NewCollection(kind) => self.new_collection(kind),
            UiAction::SaveHistory => self.save_history(),
            UiAction::DeleteSession => self.delete_session(),
            UiAction::LoopSize(deck, factor) => {
                let d = *self.engine.snapshot().deck(deck);
                let beats = &mut self.decks[deck.index()].loop_beats;
                beats.0 = (beats.0 * factor).clamp(LOOP_BEATS.0, LOOP_BEATS.1);
                if d.loop_active {
                    let action = match factor < 1.0 {
                        true => DeckAction::LoopHalve,
                        false => DeckAction::LoopDouble,
                    };
                    self.send(Command::deck(deck, action));
                }
            }
            UiAction::AutoLoop(deck) => {
                let beats = self.decks[deck.index()].loop_beats.0;
                self.send(Command::deck(deck, DeckAction::AutoLoop { beats }));
            }
            UiAction::RenameCollection
            | UiAction::DeleteCollection
            | UiAction::RemoveFromCollection
            | UiAction::MoveInPlaylist(_) => self.collection_action(action),
            UiAction::DeleteArm(deck) => {
                let pads = &mut self.decks[deck.index()].pads;
                pads.delete_armed = !pads.delete_armed;
                pads.mode_armed = false;
                self.touch.edit_armed[deck.index()] = false;
            }
        }
    }

    /// Fire held repeating buttons (tempo, nudge, zoom) at the repeat rate.
    fn repeat_held_buttons(&mut self) {
        for action in self.grabs.due(Instant::now(), REPEAT_INTERVAL) {
            self.press(action);
        }
    }

    /// Right click: on a browser row, open the menu for that track.
    fn secondary_down(&mut self, x: f32, y: f32) {
        self.menu = None;
        if self.settings_open.is_some() || self.learning.is_some() || self.show_help {
            return;
        }
        self.finish_cue_editor();
        let pad = self
            .hits
            .iter()
            .find_map(|h| match (h.area.contains(x, y), h.control) {
                (true, Control::Pad(deck, pad)) => Some((deck, pad)),
                _ => None,
            });
        if let Some((deck, slot)) = pad {
            if self.decks[deck.index()].pads.mode == PadMode::HotCue {
                self.edit_cue(deck, slot, (x, y));
            }
            return;
        }
        let row = self
            .hits
            .iter()
            .rev()
            .find(|h| h.area.contains(x, y))
            .and_then(|h| match h.control {
                Control::BrowserRow(row) | Control::Rating(row, _) => Some(row),
                _ => None,
            });
        let Some(row) = row else {
            return;
        };
        self.finish_naming();
        self.browser_focus = true;
        self.browser.search_focused = false;
        self.browser.select_row(row);
        let Some(track) = self.browser.selected_id() else {
            return;
        };
        let member_of = match &self.library {
            Some(library) => self
                .browser
                .collections
                .iter()
                .filter(|c| {
                    library
                        .collection_tracks(c.id)
                        .is_ok_and(|tracks| tracks.contains(&track))
                })
                .map(|c| c.id)
                .collect(),
            None => Vec::new(),
        };
        self.menu = Some(ContextMenu {
            track,
            at: (x, y),
            sub: None,
            member_of,
            hover: None,
        });
    }

    /// A click while the menu is open: on a line, do it; anywhere else, close it.
    fn menu_click(&mut self, x: f32, y: f32) {
        let control = self
            .hits
            .iter()
            .rev()
            .find(|h| h.area.contains(x, y))
            .map(|h| h.control);
        match control {
            Some(Control::Menu(MenuItem::AddTo(kind))) => {
                if let Some(menu) = &mut self.menu {
                    menu.sub = Some(kind);
                }
            }
            Some(Control::Menu(item)) => {
                if let Some(menu) = self.menu.take() {
                    self.menu_pick(menu.track, item);
                }
            }
            Some(Control::MenuBackground) => {}
            _ => self.menu = None,
        }
    }

    fn menu_pick(&mut self, track: i64, item: MenuItem) {
        let Some(path) = self
            .browser
            .rows()
            .find(|t| t.id == track)
            .map(|t| t.path.clone())
        else {
            return;
        };
        match item {
            MenuItem::Load(deck) => self.load_to(deck, path),
            MenuItem::AddTo(_) => {}
            MenuItem::Into(index) => self.add_to_collection(index, track),
            MenuItem::NewInto(kind) => {
                self.new_collection(kind);
                let created = self.naming.as_ref().map(|(id, _)| *id);
                let index =
                    created.and_then(|id| self.browser.collections.iter().position(|c| c.id == id));
                if let Some(index) = index {
                    self.add_to_collection(index, track);
                    self.notify("Added to the new one: type its name, then Enter".to_string());
                }
            }
            MenuItem::Remove => {
                let Some(id) = self.browser.filter.collection_id() else {
                    return;
                };
                if let Some(library) = &mut self.library {
                    match library.remove_from_collection(id, track) {
                        Ok(()) => self.notify(format!("Removed {}", file_name(&path))),
                        Err(err) => tracing::error!("removing: {err}"),
                    }
                }
                self.reload_browser();
            }
            MenuItem::Analyse => self.analyse(vec![path], true),
            MenuItem::AnalyseList => {
                let paths = self.browser.rows().map(|t| t.path.clone()).collect();
                self.analyse(paths, false);
            }
            MenuItem::ShowFolder => self.show_in_folder(&path),
        }
    }

    /// Queue tracks for analysis in the background.
    fn analyse(&mut self, paths: Vec<PathBuf>, force: bool) {
        let a = &self.settings.analysis;
        if !(a.grid || a.key || a.stems) {
            self.notify("Every analysis is off in Settings (Library).".to_string());
            return;
        }
        let Some(worker) = &self.worker else {
            self.notify("No library, so tracks can't be analysed in the background.".into());
            return;
        };
        let count = paths.len();
        let what = match count {
            1 => file_name(&paths[0]),
            n => format!("{n} tracks"),
        };
        worker.analyse(paths, force);
        let playing = DeckId::ALL
            .iter()
            .any(|&deck| self.engine.snapshot().deck(deck).transport.is_moving());
        self.notify(match playing {
            true => format!("{what} will be analysed once the decks stop"),
            false => format!("Analysing {what} in the background"),
        });
    }

    /// The menu's lines, and its open submenu's.
    fn menu_entries(&self, menu: &ContextMenu, state: &EngineSnapshot) -> (Vec<Entry>, Vec<Entry>) {
        let mut entries = Vec::new();
        for &deck in self.shown_decks() {
            let playing = state.deck(deck).transport.is_moving();
            entries.push(
                Entry::new(MenuItem::Load(deck), format!("Load on deck {deck:?}"))
                    .detail(match playing {
                        true => "playing",
                        false => "",
                    })
                    .enabled(!playing),
            );
        }
        entries.push(Entry::separator());
        let library = self.library.is_some();
        entries.push(
            Entry::new(MenuItem::AddTo(CollectionKind::Playlist), "Add to playlist")
                .enabled(library),
        );
        entries.push(
            Entry::new(MenuItem::AddTo(CollectionKind::Crate), "Add to crate").enabled(library),
        );
        let viewed = self
            .browser
            .filter
            .collection_id()
            .and_then(|id| self.browser.collections.iter().find(|c| c.id == id));
        if let Some(collection) = viewed {
            entries.push(Entry::new(
                MenuItem::Remove,
                format!("Remove from {}", collection.name),
            ));
        }
        entries.push(Entry::separator());
        let a = &self.settings.analysis;
        let wanted: Vec<&str> = [(a.grid, "BPM"), (a.key, "key"), (a.stems, "stems")]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
        let analysed = self
            .browser
            .rows()
            .find(|t| t.id == menu.track)
            .is_some_and(|t| t.analysis_source.is_some());
        let label = match analysed {
            true => "Analyse again",
            false => "Analyse",
        };
        let detail = match wanted.is_empty() {
            true => "all off in Settings".to_string(),
            false => wanted.join(" · "),
        };
        let can = self.worker.is_some() && !wanted.is_empty();
        entries.push(
            Entry::new(MenuItem::Analyse, label)
                .detail(detail)
                .enabled(can),
        );
        let count = self.browser.len();
        entries.push(
            Entry::new(MenuItem::AnalyseList, "Analyse this whole list")
                .detail(format!("{count}"))
                .enabled(can && count > 1),
        );
        entries.push(Entry::separator());
        entries.push(Entry::new(MenuItem::ShowFolder, "Show in folder"));

        let mut sub = Vec::new();
        if let Some(kind) = menu.sub {
            for (index, c) in self.browser.collections.iter().enumerate() {
                if c.kind == kind {
                    sub.push(
                        Entry::new(MenuItem::Into(index), c.name.clone())
                            .detail(format!("{}", c.count))
                            .checked(menu.member_of.contains(&c.id)),
                    );
                }
            }
            if !sub.is_empty() {
                sub.push(Entry::separator());
            }
            sub.push(Entry::new(
                MenuItem::NewInto(kind),
                match kind {
                    CollectionKind::Playlist => "New playlist…",
                    CollectionKind::Crate => "New crate…",
                },
            ));
        }
        (entries, sub)
    }

    fn pointer_down(&mut self, pointer: PointerId, x: f32, y: f32) {
        // Its release never came.
        self.pointer_cancel(pointer);
        if self.learning.is_some() && self.learn_pick(x, y) {
            return;
        }
        // Clicking the browser gives it the arrow keys; clicking elsewhere takes them
        // back.
        if !self.show_help {
            self.browser_focus = self
                .hits
                .iter()
                .any(|h| h.control == Control::BrowserArea && h.area.contains(x, y));
            if !self.browser_focus {
                self.browser.search_focused = false;
            }
        }
        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|h| h.area.contains(x, y))
            .copied()
        else {
            return;
        };
        // Two fingers on one control would fight over it: the first keeps it. (On a waveform
        // they zoom.)
        let zooms = match (pointer, hit.control) {
            (PointerId::Touch(_), Control::Waveform(deck, _)) => {
                self.grabs.waveform_finger(deck).is_some()
            }
            _ => false,
        };
        if self.grabs.holds(hit.control) && !zooms {
            return;
        }
        if matches!(pointer, PointerId::Touch(_)) && self.finger_down(pointer, hit.control, (x, y))
        {
            return;
        }
        let mut grab = None;
        match hit.control {
            Control::Button(action) => {
                self.press(action);
                grab = Some(Grab::Button {
                    action,
                    next_repeat: Instant::now() + REPEAT_DELAY,
                });
            }
            Control::Slider(slider, drag) => {
                let double = self
                    .last_slider_press
                    .is_some_and(|(last, at)| last == slider && at.elapsed() < DOUBLE_CLICK);
                self.last_slider_press = Some((slider, Instant::now()));
                let from_unit = slider.unit(&self.engine.snapshot());
                match double {
                    true => self.send(slider.command(slider.default_unit())),
                    false => self.drag_slider(pointer, slider, drag, from_unit, (x, y), (x, y)),
                }
                grab = Some(Grab::Slider {
                    slider,
                    drag,
                    from: (x, y),
                    from_unit,
                });
            }
            Control::Overview(deck, length) => {
                self.scrub(deck, hit.area, length, x);
                grab = Some(Grab::Overview {
                    deck,
                    area: hit.area,
                    length,
                });
            }
            Control::SearchBox => self.browser.search_focused = true,
            Control::Rating(row, stars) => {
                self.browser.select_row(row);
                self.rate(row, stars);
            }
            Control::BrowserList
            | Control::BrowserArea
            | Control::Sidebar
            | Control::Pad(..)
            | Control::CueColor(_)
            | Control::CueDelete
            | Control::Menu(_)
            | Control::MenuBackground => {}
            Control::BrowserSort(column) => self.browser.sort_by(column),
            Control::BrowserSource(_) | Control::BrowserView(_) | Control::Collection(_) => {
                self.pick_source(hit.control);
            }
            Control::BrowserRow(row) => {
                self.browser.search_focused = false;
                let double = self
                    .last_row_click
                    .is_some_and(|(last, at)| last == row && at.elapsed() < ROW_DOUBLE_CLICK);
                self.browser.select_row(row);
                self.last_row_click = Some((row, Instant::now()));
                if double {
                    self.load_selected(self.selected);
                    self.last_row_click = None;
                }
                if let Some(track) = self.browser.selected_id() {
                    grab = Some(Grab::Row {
                        track,
                        from: (x, y),
                        dragging: false,
                    });
                }
            }
            Control::Waveform(deck, frames_per_pixel) => {
                let vertical = self.touch.vertical;
                grab = Some(Grab::Waveform {
                    deck,
                    frames_per_pixel,
                    last_x: if vertical {
                        y
                    } else {
                        x
                    },
                    vertical,
                    moved: false,
                });
            }
        }
        if let Some(grab) = grab {
            self.grabs.take(pointer, (x, y), grab);
        }
    }

    /// Mouse wheel: over a scrolling waveform, zoom (up zooms in).
    fn scroll(&mut self, x: f32, y: f32, lines: f32) {
        if self.bluetooth.is_some() {
            self.choose_bluetooth(-lines.signum() as i32);
            return;
        }
        if let Some(row) = self.settings_open {
            let by = -lines.signum() as i32;
            self.settings_open = Some(row.moved(by));
            return;
        }
        if self.menu.is_some() {
            return;
        }
        let over_list = self
            .hits
            .iter()
            .any(|h| matches!(h.control, Control::BrowserList) && h.area.contains(x, y));
        if over_list {
            self.browser
                .scroll_by((-lines * 3.0).round() as i32, self.browser_visible);
            return;
        }
        let over_waveform = self
            .hits
            .iter()
            .any(|h| matches!(h.control, Control::Waveform(..)) && h.area.contains(x, y));
        if over_waveform {
            self.zoom(WHEEL_ZOOM.powf(-lines as f64));
        }
    }

    fn pointer_move(&mut self, pointer: PointerId, x: f32, y: f32) {
        if pointer == PointerId::Mouse {
            self.mouse = Some((x, y));
        }
        let holding = self.grabs.moved(pointer, (x, y));
        if self.menu.is_some() && !holding {
            let hover = self
                .hits
                .iter()
                .rev()
                .find(|h| h.area.contains(x, y))
                .and_then(|h| match h.control {
                    Control::Menu(item) => Some(item),
                    _ => None,
                });
            if let Some(menu) = &mut self.menu {
                menu.hover = hover;
                match hover {
                    Some(MenuItem::AddTo(kind)) => menu.sub = Some(kind),
                    // Moving onto another line of the main menu closes the submenu.
                    Some(MenuItem::Load(_) | MenuItem::Remove | MenuItem::Analyse)
                    | Some(MenuItem::AnalyseList | MenuItem::ShowFolder) => menu.sub = None,
                    _ => {}
                }
            }
            return;
        }
        match self.grabs.get(pointer) {
            Some(Grab::Row {
                track,
                from,
                dragging: false,
            }) if (x - from.0).abs() + (y - from.1).abs() > self.slop(pointer) => {
                let grab = touch::row_moved(pointer, track, from, (x, y));
                self.grabs.set(pointer, grab);
            }
            Some(Grab::List { from_y, side }) => self.drag_list(pointer, from_y, side, y),
            Some(Grab::Side { from_y, .. }) if (y - from_y).abs() > self.slop(pointer) => {
                self.grabs.set(pointer, Grab::List { from_y, side: true });
            }
            Some(Grab::Pinch {
                from_span,
                from_zoom,
            }) => self.pinch(from_span, from_zoom),
            Some(Grab::Settings { from_y }) => self.drag_settings(pointer, from_y, y),
            Some(Grab::Slider {
                slider,
                drag,
                from,
                from_unit,
            }) => {
                // Two quick moves aren't a double click.
                if (x - from.0).abs() + (y - from.1).abs() > self.slop(pointer) {
                    self.last_slider_press = None;
                }
                self.drag_slider(pointer, slider, drag, from_unit, from, (x, y));
            }
            Some(Grab::Overview { deck, area, length }) => self.scrub(deck, area, length, x),
            Some(Grab::Waveform {
                deck,
                frames_per_pixel,
                last_x,
                vertical,
                moved,
            }) => {
                // Vertical lanes scroll down as they play: dragging down is forward,
                // like dragging left on a horizontal one.
                let (along, dx) = match vertical {
                    true => (y, last_x - y),
                    false => (x, x - last_x),
                };
                let finger = matches!(pointer, PointerId::Touch(_));
                if dx == 0.0 || (finger && !moved && dx.abs() < self.slop(pointer)) {
                    return;
                }
                // The record is taken hold of where the finger has got to.
                let dx = match finger && !moved {
                    true => 0.0,
                    false => dx,
                };
                // Like a hand on the record: the track moves with the pointer (left is
                // forward), smoothly, at the speed it is dragged. The scratch starts
                // with the first movement, so a click alone doesn't stop the track.
                if !moved {
                    self.send(Command::deck(deck, DeckAction::ScratchStart));
                }
                let rate = self.engine.snapshot().sample_rate as f64;
                let seconds = (-dx as f64 * frames_per_pixel / rate) as f32;
                self.send(Command::deck(deck, DeckAction::ScratchMove { seconds }));
                self.grabs.set(
                    pointer,
                    Grab::Waveform {
                        deck,
                        frames_per_pixel,
                        last_x: along,
                        vertical,
                        moved: true,
                    },
                );
            }
            _ => {}
        }
    }

    /// Let go of a button: the ones that act while held stop.
    fn release(&mut self, action: UiAction) {
        match action {
            UiAction::Cue(deck) => {
                self.send(Command::deck(deck, DeckAction::CueRelease));
            }
            UiAction::HotCue(deck, slot) => {
                self.send(Command::deck(deck, DeckAction::HotCueRelease(slot)))
            }
            UiAction::Roll(deck, _) => self.send(Command::deck(deck, DeckAction::RollRelease)),
            UiAction::SamplerPad(_, slot) => {
                self.send(Command::Sampler(SamplerControl::Release(slot)))
            }
            _ => {}
        }
    }

    /// What deck `deck`'s pad `pad` does in its current mode, as drawn.
    fn pad_action(&self, deck: DeckId, pad: usize) -> UiAction {
        let pad = pad % 8;
        match self.decks[deck.index()].pads.mode {
            PadMode::HotCue => UiAction::HotCue(deck, pad),
            PadMode::Loop => UiAction::Deck(
                deck,
                DeckAction::BeatLoop {
                    beats: LOOP_PADS[pad].1,
                },
            ),
            PadMode::Roll => UiAction::Roll(deck, ROLL_PADS[pad].1),
            PadMode::Jump => UiAction::Deck(
                deck,
                DeckAction::BeatJump {
                    beats: JUMP_PADS[pad].1,
                },
            ),
            PadMode::Grid => UiAction::Grid(deck, deck_view::GRID_PADS[pad].1),
            PadMode::Stems => stem_pad(deck, pad),
            PadMode::Sampler => UiAction::SamplerPad(deck, pad),
        }
    }

    /// Tell the control thread about pad changes on screen, so learned pads follow.
    fn sync_pads_to_controller(&mut self) {
        for deck in DeckId::ALL {
            let pads = self.decks[deck.index()].pads;
            let now = (pads.mode, pads.delete_armed || pads.mode_armed);
            if self.pads_told[deck.index()] != Some(now) && self.control_requests.is_some() {
                self.pads_told[deck.index()] = Some(now);
                self.control_request(ControlRequest::Pads {
                    deck,
                    mode: now.0,
                    to_ui: now.1,
                });
            }
        }
    }

    fn pointer_up(&mut self, pointer: PointerId, x: f32, y: f32) {
        match self.grabs.get(pointer) {
            // A track dropped on a crate or playlist goes into it.
            Some(Grab::Row {
                track,
                dragging: true,
                ..
            }) => {
                let target = self.hits.iter().rev().find_map(|h| match h.control {
                    Control::Collection(index) if h.area.contains(x, y) => Some(index),
                    _ => None,
                });
                if let Some(index) = target {
                    self.add_to_collection(index, track);
                } else if let Some(deck) = self.deck_under(x, y) {
                    // Dropped on a deck: load it there.
                    let path = self
                        .browser
                        .rows()
                        .find(|t| t.id == track)
                        .map(|t| t.path.clone());
                    if let Some(path) = path {
                        self.load_to(deck, path);
                    }
                }
            }
            // A click without dragging selects the deck.
            Some(Grab::Waveform {
                deck, moved: false, ..
            }) => self.selected = deck,
            Some(grab) if matches!(pointer, PointerId::Touch(_)) => self.finger_up(grab),
            _ => {}
        }
        self.pointer_cancel(pointer);
    }

    /// A pointer lets go of what it holds: nothing is dropped or picked, but what acts
    /// while held stops.
    fn pointer_cancel(&mut self, pointer: PointerId) {
        match self.grabs.get(pointer) {
            Some(Grab::Button {
                action: UiAction::Roll(deck, _),
                ..
            }) => match self.grabs.roll_after(pointer, deck) {
                RollAfter::Ends => self.send(Command::deck(deck, DeckAction::RollRelease)),
                RollAfter::CarriesOn => {}
                RollAfter::Becomes(action) => self.press(action),
            },
            Some(Grab::Button { action, .. }) => self.release(action),
            Some(Grab::Waveform {
                deck, moved: true, ..
            }) => self.send(Command::deck(deck, DeckAction::ScratchEnd)),
            _ => {}
        }
        self.grabs.release(pointer);
    }

    /// Let go of everything held: by the mouse, fingers and the CUE key.
    fn release_all(&mut self) {
        for pointer in self.grabs.pointers() {
            self.pointer_cancel(pointer);
        }
        if let Some(deck) = self.cue_held.take() {
            self.send(Command::deck(deck, DeckAction::CueRelease));
        }
    }

    /// A stem was muted on a deck (from anywhere) whose track has no stems: get them,
    /// and say so. The mute still goes to the engine, and applies when they arrive.
    fn want_stems(&mut self, deck: DeckId) {
        let d = *self.engine.snapshot().deck(deck);
        let Some(path) = self.decks[deck.index()].path.clone() else {
            return;
        };
        if d.track.is_none() || d.stems.ready || self.stems_coming(deck).is_some() {
            return;
        }
        if dj_loader::stems_path(&path).is_file() {
            self.notify(format!(
                "Deck {deck:?}'s stems are still loading (or failed to; see the log)."
            ));
            return;
        }
        let Some(worker) = &self.worker else {
            self.notify(format!(
                "No stems for deck {deck:?}'s track, and no library to separate them with."
            ));
            return;
        };
        worker.separate_now(path);
        self.notify(match self.stem_model {
            StemModel::Installed => {
                format!("Separating deck {deck:?}'s stems: ready in a few seconds")
            }
            StemModel::Downloading(percent) => {
                format!("Deck {deck:?}'s stems follow once the model is here ({percent}%)")
            }
            StemModel::Missing => format!(
                "Stems need a model, downloaded once ({}): Settings (U), Library, Stem model",
                stem_model::SIZE_TEXT
            ),
        });
    }

    /// The stems of `deck`'s track as far as they are separated, while that goes on.
    fn stems_coming(&self, deck: DeckId) -> Option<&Arc<StemData>> {
        let path = self.decks[deck.index()].path.as_ref()?;
        let coming = self.stems_coming.iter().find(|(p, _)| p == path);
        coming.map(|(_, data)| data)
    }

    /// Tell the stem worker where the decks are.
    fn report_playheads(&mut self, state: &EngineSnapshot) {
        if self.last_playheads.elapsed() < PLAYHEAD_REPORT {
            return;
        }
        self.last_playheads = Instant::now();
        let Some(worker) = &self.worker else {
            return;
        };
        let playheads = DeckId::ALL
            .into_iter()
            .filter(|deck| state.deck(*deck).track.is_some())
            .filter_map(|deck| {
                let d = state.deck(deck);
                Some(Playhead {
                    path: self.decks[deck.index()].path.clone()?,
                    seconds: d.position as f64 / f64::from(state.sample_rate),
                    playing: d.transport.is_moving(),
                })
            })
            .collect();
        worker.set_playheads(playheads);
    }

    /// Notice stems muted since the last frame.
    fn watch_stem_mutes(&mut self) {
        for deck in DeckId::ALL {
            let muted = self.engine.snapshot().deck(deck).stems.muted;
            let before = std::mem::replace(&mut self.muted_stems[deck.index()], muted);
            if muted != before && muted.contains(&true) {
                self.want_stems(deck);
            }
        }
    }

    fn scrub(&mut self, deck: DeckId, area: Area, length: u64, x: f32) {
        let fraction = ((x - area.x) / area.width).clamp(0.0, 1.0) as f64;
        let frame = fraction * length as f64;
        self.send(Command::deck(deck, DeckAction::JumpTo { frame }));
    }

    /// Move a slider for the pointer, which took hold of it at `from`, when it was at
    /// `from_unit`.
    fn drag_slider(
        &mut self,
        pointer: PointerId,
        slider: Slider,
        drag: Drag,
        from_unit: f32,
        from: (f32, f32),
        at: (f32, f32),
    ) {
        if from == at && matches!(pointer, PointerId::Touch(_)) {
            return;
        }
        let mut unit = touch::slider_unit(pointer, drag, from_unit, from, at, self.scale);
        // Centred controls snap to their detent.
        if slider.centred() && (unit - 0.5).abs() < CENTRE_SNAP {
            unit = 0.5;
        }
        self.send(slider.command(unit));
    }

    /// Keys go to the browser first: it has focus, or text is being typed.
    fn browser_wants_keys(&self) -> bool {
        self.browser_focus || self.browser.search_focused || self.naming.is_some()
    }

    fn zoom(&mut self, factor: f64) {
        self.zoom_seconds = (self.zoom_seconds * factor).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
    }

    fn toggle_quantize(&mut self) {
        let on = !self.engine.snapshot().quantize;
        self.send(Command::SetQuantize(on));
        let message = match on {
            true => {
                "Quantize on: cue points snap to the nearest beat and ←/→ jump by whole \
                     bars, keeping you on the beat."
            }
            false => "Quantize off.",
        };
        self.notify(message.to_string());
    }

    /// Toggle SYNC on the selected deck, and say what happened, especially when it
    /// can't do anything.
    fn toggle_sync(&mut self, deck: DeckId) {
        let state = self.engine.snapshot();
        let other = deck.other();
        let (d, o) = (state.deck(deck), state.deck(other));
        if d.sync_lock {
            self.send(Command::deck(deck, DeckAction::SetSyncLock(false)));
            self.notify(format!(
                "Deck {deck:?} sync off; it keeps its current tempo."
            ));
            return;
        }
        let message = match (d.track, d.grid, o.track, o.grid) {
            (None, ..) => format!("Deck {deck:?} is empty: load a track to sync it."),
            (_, None, ..) => format!(
                "Deck {deck:?}'s tempo is unclear (no beatgrid from the analysis), so it \
                 can't sync."
            ),
            (_, _, None, _) => format!(
                "Deck {deck:?} sync on as master. Load a track on deck {other:?} to sync it \
                 to this one."
            ),
            (_, _, _, None) => format!(
                "Deck {other:?}'s tempo is unclear (no beatgrid), so deck {deck:?} can't \
                 follow it. Deck {deck:?} is master."
            ),
            _ if o.sync_lock => format!("Deck {deck:?} now follows deck {other:?}."),
            _ => format!(
                "Deck {deck:?} now follows deck {other:?} (master): tempo matched to {:.2} BPM.",
                o.bpm(state.sample_rate).unwrap_or_default()
            ),
        };
        if d.track.is_some() && d.grid.is_some() {
            self.send(Command::deck(deck, DeckAction::SetSyncLock(true)));
        }
        self.notify(message);
    }

    /// Read `path`'s saved hot cues and send them to `deck` (for track `id`).
    fn restore_cues(
        &mut self,
        deck: DeckId,
        id: dj_engine::TrackId,
        path: &std::path::Path,
    ) -> ([HotCue; HOT_CUES], [CueLabel; HOT_CUES]) {
        let mut cues = [HotCue::Empty; HOT_CUES];
        let mut labels: [CueLabel; HOT_CUES] = Default::default();
        let Some(library) = &self.library else {
            return (cues, labels);
        };
        let rate = self.engine.snapshot().sample_rate as f64;
        match library.hot_cues(path) {
            Ok(stored) => {
                for cue in stored {
                    let slot = cue.slot as usize;
                    if slot >= HOT_CUES {
                        continue;
                    }
                    labels[slot] = cue.label;
                    cues[slot] = match cue.kind {
                        CueKind::Point { seconds } => HotCue::Point(seconds * rate),
                        CueKind::Loop { start, end } => {
                            match dj_engine::LoopRegion::new(start * rate, end * rate) {
                                Some(region) => HotCue::Loop(region),
                                None => HotCue::Empty,
                            }
                        }
                    };
                }
            }
            Err(err) => tracing::warn!("reading hot cues: {err}"),
        }
        for (slot, &cue) in cues.iter().enumerate() {
            if cue.is_set() {
                self.send(Command::deck(
                    deck,
                    DeckAction::SetHotCue {
                        track: id,
                        slot,
                        cue,
                    },
                ));
            }
        }
        (cues, labels)
    }

    /// Change a deck's beatgrid by hand, apply it at once and keep it in the library
    /// (where it beats the analysis from then on).
    fn edit_grid(&mut self, deck: DeckId, edit: GridEdit) {
        let state = self.engine.snapshot();
        let rate = state.sample_rate;
        let d = *state.deck(deck);
        let (Some(track), Some(analysis)) = (d.track, self.info(deck, &d).1) else {
            self.notify("Load a track and let it analyse first.".to_string());
            return;
        };
        let path = self.decks[deck.index()].path.clone();
        let known = path.as_ref().and_then(|p| self.library_grid(p, rate));
        let analysed = trusted_grid(analysis).or(known);
        // With no grid yet, start from the analysis's estimate, sure or not.
        let current = d.grid.or(analysed).or(analysis.grid.map(|g| g.grid));
        let grid = match (edit, current) {
            (GridEdit::Reset, _) => analysed,
            (_, Some(grid)) => Some(edited_grid(grid, edit, d.position as f64, rate)),
            (_, None) => {
                self.notify("This track has no beatgrid to adjust.".to_string());
                return;
            }
        };
        self.send(Command::deck(deck, DeckAction::SetBeatGrid { track, grid }));
        let saved = match edit {
            GridEdit::Reset => None,
            _ => grid.map(|g| (g.bpm(rate), g.anchor / f64::from(rate))),
        };
        if let (Some(library), Some(path)) = (self.library.as_mut(), &path) {
            match library.set_user_grid(path, saved) {
                Ok(()) => self.browser_dirty = true,
                Err(err) => tracing::warn!("saving the beatgrid: {err}"),
            }
        }
    }

    /// Save any hot cue changes to the library straight away.
    fn persist_cues(&mut self, state: &EngineSnapshot) {
        let rate = state.sample_rate as f64;
        for deck in DeckId::ALL {
            let snapshot = state.deck(deck);
            let info = &mut self.decks[deck.index()];
            let (Some(track), Some(_)) = (&info.track, &info.path) else {
                continue;
            };
            if snapshot.track != Some(track.id) {
                continue;
            }
            if !info.cues_restored {
                info.cues_restored = snapshot.hot_cues == info.saved_cues;
                continue;
            }
            if snapshot.hot_cues == info.saved_cues {
                continue;
            }
            info.saved_cues = snapshot.hot_cues;
            // A cleared cue takes its name and colour with it.
            for (label, cue) in info.cue_labels.iter_mut().zip(&snapshot.hot_cues) {
                if !cue.is_set() {
                    *label = CueLabel::default();
                }
            }
            self.save_cues(deck, rate);
        }
    }

    /// After an import: decks whose track had no cues get the ones it now has.
    fn show_imported_cues(&mut self) {
        for deck in DeckId::ALL {
            let info = &self.decks[deck.index()];
            let (Some(track), Some(path)) = (&info.track, info.path.clone()) else {
                continue;
            };
            if info.saved_cues.iter().any(HotCue::is_set) {
                continue;
            }
            let (cues, labels) = self.restore_cues(deck, track.id, &path);
            let info = &mut self.decks[deck.index()];
            info.cues_restored = cues.iter().all(|c| !c.is_set());
            info.saved_cues = cues;
            info.cue_labels = labels;
        }
    }

    fn import_serato(&mut self) {
        match &self.worker {
            Some(worker) => {
                worker.import_serato();
                self.notify("Importing from Serato…".to_string());
            }
            None => self.notify("The library isn't open, so nothing can be imported.".into()),
        }
    }

    /// Write a deck's hot cues to the library.
    fn save_cues(&mut self, deck: DeckId, rate: f64) {
        let info = &self.decks[deck.index()];
        let (Some(path), Some(library)) = (&info.path, &mut self.library) else {
            return;
        };
        let stored: Vec<StoredCue> = info
            .saved_cues
            .iter()
            .zip(&info.cue_labels)
            .enumerate()
            .filter_map(|(slot, (cue, label))| {
                let kind = match cue {
                    HotCue::Empty => return None,
                    HotCue::Point(frame) => CueKind::Point {
                        seconds: frame / rate,
                    },
                    HotCue::Loop(region) => CueKind::Loop {
                        start: region.start / rate,
                        end: region.end / rate,
                    },
                };
                Some(StoredCue {
                    slot: slot as u8,
                    kind,
                    label: label.clone(),
                })
            })
            .collect();
        if let Err(err) = library.save_hot_cues(path, &stored) {
            tracing::error!("saving hot cues: {err}");
        }
    }

    /// Open the name and colour editor for a hot cue that is set.
    fn edit_cue(&mut self, deck: DeckId, slot: usize, at: (f32, f32)) {
        let info = &self.decks[deck.index()];
        if info.saved_cues[slot].is_set() {
            self.cue_editor = Some(CueEditor {
                deck,
                slot,
                at,
                name: info.cue_labels[slot].name.clone(),
            });
        }
    }

    /// Close the cue editor, keeping the name typed.
    fn finish_cue_editor(&mut self) {
        if let Some(editor) = self.cue_editor.take() {
            let color = self.decks[editor.deck.index()].cue_labels[editor.slot].color;
            self.set_cue_label(
                editor.deck,
                editor.slot,
                CueLabel {
                    name: editor.name.trim().to_string(),
                    color,
                },
            );
        }
    }

    fn set_cue_label(&mut self, deck: DeckId, slot: usize, label: CueLabel) {
        let info = &mut self.decks[deck.index()];
        // It may have been deleted (from the controller) while being edited.
        if info.cue_labels[slot] == label || !info.saved_cues[slot].is_set() {
            return;
        }
        info.cue_labels[slot] = label;
        let rate = self.engine.snapshot().sample_rate as f64;
        self.save_cues(deck, rate);
    }

    /// A press while the cue editor is open. One outside it closes it.
    fn cue_editor_click(&mut self, x: f32, y: f32) {
        let Some((deck, slot)) = self.cue_editor.as_ref().map(|e| (e.deck, e.slot)) else {
            return;
        };
        let control = self
            .hits
            .iter()
            .rev()
            .find(|h| h.area.contains(x, y))
            .map(|h| h.control);
        match control {
            Some(Control::CueColor(choice)) => {
                let label = CueLabel {
                    name: self.decks[deck.index()].cue_labels[slot].name.clone(),
                    color: choice.map(|i| cue_view::CUE_COLORS[i]),
                };
                self.set_cue_label(deck, slot, label);
            }
            Some(Control::CueDelete) => {
                self.cue_editor = None;
                self.send(Command::deck(deck, DeckAction::HotCueClear(slot)));
            }
            Some(Control::MenuBackground) => {}
            _ => self.finish_cue_editor(),
        }
    }

    /// Keys while the cue editor is open: it takes them all, so typing a name never
    /// works the decks.
    fn cue_editor_key(&mut self, key: Key) {
        match key {
            Key::Enter | Key::Tab => self.finish_cue_editor(),
            Key::Escape => self.cue_editor = None,
            Key::Backspace => {
                if let Some(editor) = &mut self.cue_editor {
                    editor.name.pop();
                }
            }
            _ => {}
        }
    }

    fn notify(&mut self, message: String) {
        self.notice = Some((message, Instant::now()));
    }

    /// Take the notice down once it has been up long enough, for the next if any.
    fn expire_notice(&mut self) {
        let expired = |(_, posted): &(String, Instant)| posted.elapsed() >= NOTICE_SECONDS;
        if self.notice.as_ref().is_some_and(expired) {
            self.notice = None;
            if !self.waiting_notices.is_empty() {
                let next = self.waiting_notices.remove(0);
                self.notify(next);
            }
        }
    }

    /// The deck files at `at` would be dropped on: the one there, or the selected one
    /// where the system doesn't say where they are.
    fn file_drop_deck(&self, at: Option<(f32, f32)>) -> Option<DeckId> {
        match at {
            Some((x, y)) => self.deck_under(x, y),
            None => Some(self.selected),
        }
    }

    fn drop_files(&mut self, paths: &[PathBuf], at: Option<(f32, f32)>) {
        self.file_hover = None;
        let files = FileDrop::new(paths);
        for folder in files.folders {
            self.add_music_folder(folder);
        }
        let Some(track) = files.track else {
            return;
        };
        match self.file_drop_deck(at) {
            Some(deck) => {
                let name = file_name(&track);
                let loads = !self.engine.snapshot().deck(deck).transport.is_moving();
                self.load_to(deck, track);
                if loads && files.more > 0 {
                    self.notify(format!(
                        "Loading {name} onto deck {deck:?}. A deck takes one track, so the \
                         other files weren't loaded."
                    ));
                }
            }
            None => self.notify("Drop a track on a deck to load it.".to_string()),
        }
    }

    /// `deck` as somewhere to drop a track.
    fn drop_zone(&self, deck: DeckId, state: &EngineSnapshot) -> DropDeck {
        DropDeck {
            deck,
            zones: self.drop_zones[deck.index()],
            busy: state.deck(deck).transport.is_moving(),
        }
    }

    fn load_selected(&mut self, deck: DeckId) {
        match self.browser.selected() {
            Some(track) => {
                let path = track.path.clone();
                self.load_to(deck, path);
            }
            None => self.notify("Pick a track in the browser first.".to_string()),
        }
    }

    fn reload_browser(&mut self) {
        self.browser_dirty = false;
        self.last_browser_reload = Instant::now();
        let Some(library) = &self.library else {
            return;
        };
        match library.collections() {
            Ok(collections) => self.browser.collections = collections,
            Err(err) => tracing::warn!("reading crates and playlists: {err}"),
        }
        // Refresh the crate or playlist being viewed (or leave it if it has gone).
        if let Filter::Collection { id, kind, .. } = self.browser.filter.clone() {
            let exists = self.browser.collections.iter().any(|c| c.id == id);
            let filter = match (exists, library.collection_tracks(id)) {
                (true, Ok(order)) => Filter::Collection { id, kind, order },
                _ => Filter::All,
            };
            self.browser.filter = filter;
        }
        match library.tracks() {
            Ok(tracks) => self.browser.set_tracks(tracks),
            Err(err) => tracing::warn!("reading the library: {err}"),
        }
    }

    /// Library worker news and controller browsing.
    fn settings_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::Open => {
                self.settings_open = Some(SettingRow::Device);
                self.show_help = false;
                self.browser_focus = false;
                self.device_names = list_devices();
            }
            SettingsAction::Close => self.settings_open = None,
            SettingsAction::Tab(tab) => self.settings_open = Some(tab.first_row()),
            SettingsAction::Select(row) => self.settings_open = Some(row),
            SettingsAction::Step(SettingRow::Midi, _) => self.start_learning(),
            SettingsAction::Step(SettingRow::Bluetooth, _) => self.connect_bluetooth(),
            SettingsAction::Step(row, by) => {
                self.settings_open = Some(row);
                self.step_setting(row, by);
            }
            SettingsAction::Bluetooth(action) => self.bluetooth_action(action),
            SettingsAction::Nothing => {}
        }
    }

    /// Keys while the settings screen is open: it takes them all.
    fn settings_key(&mut self, key: Key) {
        let Some(row) = self.settings_open else {
            return;
        };
        match key {
            Key::Escape => self.settings_open = None,
            Key::Up => self.settings_open = Some(row.moved(-1)),
            Key::Down => self.settings_open = Some(row.moved(1)),
            Key::Tab | Key::PageDown => self.settings_open = Some(row.tab().moved(1).first_row()),
            Key::PageUp => self.settings_open = Some(row.tab().moved(-1).first_row()),
            Key::Char(c @ '1'..='9') => {
                if let Some(tab) = SettingsTab::ALL.get(c as usize - '1' as usize) {
                    self.settings_open = Some(tab.first_row());
                }
            }
            // A button isn't pressed by stepping past it.
            Key::Left | Key::Right if row.is_button() => {}
            Key::Left => self.step_setting(row, -1),
            Key::Right | Key::Enter | Key::Space => self.step_setting(row, 1),
            _ => {}
        }
    }

    /// Change one setting to its previous or next value, apply it and save it.
    fn step_setting(&mut self, row: SettingRow, by: i32) {
        let s = &self.settings;
        match row {
            SettingRow::Device => {
                let mut choices: Vec<Option<String>> = vec![None];
                choices.extend(self.device_names.iter().cloned().map(Some));
                // A name typed by hand (or a device that's unplugged) stays choosable.
                if !choices.contains(&s.audio_device) {
                    choices.insert(1, s.audio_device.clone());
                }
                let device = step(&choices, &s.audio_device, by);
                self.change_audio(row, |s| s.audio_device = device.clone());
            }
            SettingRow::Buffer => {
                let mut choices: Vec<Option<u32>> = vec![None];
                choices.extend(BUFFER_CHOICES.map(Some));
                if !choices.contains(&s.buffer_frames) {
                    choices.push(s.buffer_frames);
                    choices.sort();
                }
                let frames = step(&choices, &s.buffer_frames, by);
                self.change_audio(row, |s| s.buffer_frames = frames);
            }
            SettingRow::Output => {
                let modes = [OutputMode::InternalMix, OutputMode::PerDeck];
                let mode = step(&modes, &s.output_mode, by);
                self.change_audio(row, |s| s.output_mode = mode);
            }
            SettingRow::TempoRange => {
                let ranges = [
                    TempoRange::Percent8,
                    TempoRange::Percent16,
                    TempoRange::Percent50,
                ];
                let range = step(&ranges, &s.tempo_range, by);
                self.change_settings(|s| s.tempo_range = range);
                for deck in DeckId::ALL {
                    self.send(Command::deck(deck, DeckAction::SetTempoRange(range)));
                }
            }
            SettingRow::KeyLock => {
                let on = !s.key_lock;
                self.change_settings(|s| s.key_lock = on);
                for deck in DeckId::ALL {
                    self.send(Command::deck(deck, DeckAction::SetKeyLock(on)));
                }
            }
            SettingRow::KeyNotation => {
                let notations = [
                    KeyNotation::OpenKey,
                    KeyNotation::Camelot,
                    KeyNotation::Musical,
                ];
                let notation = step(&notations, &s.key_notation, by);
                self.change_settings(|s| s.key_notation = notation);
            }
            SettingRow::Midi => self.start_learning(),
            SettingRow::Bluetooth => self.connect_bluetooth(),
            SettingRow::MusicFolders => self.remove_last_music_folder(),
            SettingRow::ImportSerato => self.import_serato(),
            SettingRow::StemModel => {
                if self.stem_model == StemModel::Missing {
                    match &self.worker {
                        Some(worker) => worker.download_stem_model(),
                        None => self.notify("No library, so stems can't be separated.".into()),
                    }
                }
            }
            SettingRow::About => {}
            SettingRow::Quantize => {
                let on = !s.quantize;
                self.change_settings(|s| s.quantize = on);
                self.send(Command::SetQuantize(on));
            }
            SettingRow::Theme => {
                let names = theme::available(&self.themes_folder());
                let name = step(&names, &s.theme, by);
                self.change_settings(|s| s.theme = name.clone());
                self.apply_theme();
            }
            SettingRow::Waveform => {
                let styles = [
                    WaveformStyle::ThreeBand,
                    WaveformStyle::Spectrum,
                    WaveformStyle::Tone,
                ];
                let style = step(&styles, &s.waveform, by);
                self.change_settings(|s| s.waveform = style);
            }
            SettingRow::LoopStartsPlay => {
                let on = !s.loop_starts_play;
                self.change_settings(|s| s.loop_starts_play = on);
                self.send(Command::SetLoopStartsPlay(on));
            }
            SettingRow::Crossfader => {
                let on = !s.crossfader;
                self.change_settings(|s| s.crossfader = on);
                self.send(Command::Master(MasterControl::CrossfaderOn(on)));
            }
            SettingRow::SwapPads => {
                let on = !s.swap_sampler_stems;
                self.change_settings(|s| s.swap_sampler_stems = on);
                self.control_request(ControlRequest::SwapSamplerStems(on));
            }
            SettingRow::Layout => {
                let mode = step(&DisplayMode::ALL, &s.display_mode, by);
                self.change_settings(|s| s.display_mode = mode);
            }
            SettingRow::TouchView => {
                let view = step(&TouchView::ALL, &s.touch_view, by);
                self.change_settings(|s| s.touch_view = view);
                self.touch.controls = None;
            }
            SettingRow::StemQuality => {
                let quality = step(&Quality::ALL, &s.analysis.quality, by);
                self.change_settings(|s| s.analysis.quality = quality);
                if let Some(worker) = &self.worker {
                    worker.set_settings(self.settings.analysis.clone());
                }
            }
            SettingRow::AnalyseAuto
            | SettingRow::AnalyseGrid
            | SettingRow::AnalyseKey
            | SettingRow::AnalyseStems
            | SettingRow::StemDevice => {
                fn field(row: SettingRow, s: &mut Settings) -> &mut bool {
                    match row {
                        SettingRow::AnalyseAuto => &mut s.analysis.auto,
                        SettingRow::AnalyseGrid => &mut s.analysis.grid,
                        SettingRow::AnalyseKey => &mut s.analysis.key,
                        SettingRow::StemDevice => &mut s.analysis.gpu,
                        _ => &mut s.analysis.stems,
                    }
                }
                let on = !*field(row, &mut self.settings);
                self.change_settings(|s| *field(row, s) = on);
                if let Some(worker) = &self.worker {
                    worker.set_settings(self.settings.analysis.clone());
                }
            }
        }
    }

    /// Apply `edit` to the settings in use and to the saved ones, and save.
    fn change_settings(&mut self, edit: impl Fn(&mut Settings)) {
        edit(&mut self.settings);
        edit(&mut self.saved_settings);
        if let Err(err) = self.saved_settings.save(&self.settings_path) {
            tracing::error!("can't save {}: {err}", self.settings_path.display());
            self.notify(format!(
                "Couldn't save the settings to {}: {err}",
                self.settings_path.display()
            ));
        }
    }

    /// Change an audio setting: reopen the output with it, and keep it only if that
    /// works.
    fn change_audio(&mut self, row: SettingRow, edit: impl Fn(&mut Settings)) {
        let mut wanted = self.settings.clone();
        edit(&mut wanted);
        if wanted == self.settings {
            return;
        }
        match self
            .audio
            .reconfigure(&wanted.audio(self.channels), wanted.output_mode)
        {
            Ok(()) => {
                self.audio_problem = None;
                self.change_settings(edit);
            }
            Err(err) => {
                tracing::warn!("audio change refused: {err}");
                self.audio_problem = Some((row, capitalise(&err.to_string())));
                self.notify(format!("Kept the old audio setup: {err}"));
            }
        }
    }

    /// What the settings screen shows.
    fn setting_rows(&self) -> Vec<RowView> {
        let s = &self.settings;
        let rate = self.audio.sample_rate() as f64;
        let channels = self.audio.channels();
        let actual_buffer = self.audio.buffer_frames();
        let ms = |frames: u32| frames as f64 / rate * 1000.0;
        SettingRow::ALL
            .into_iter()
            .map(|row| {
                let mut warn = false;
                let (value, detail) = match row {
                    SettingRow::Device => {
                        let value = s
                            .audio_device
                            .clone()
                            .unwrap_or_else(|| "System default".to_string());
                        // Asked for, and the system didn't let it be.
                        warn = value == dj_audio_io::SPEAKERS
                            && self.audio.is_running()
                            && self.audio.device_name() != value;
                        let priority = match self.stats.snapshot().realtime {
                            Some(true) => " · real-time",
                            Some(false) => " · not real-time",
                            None => "",
                        };
                        let detail = format!(
                            "Using {} — {} outputs at {} Hz{priority}",
                            self.audio.device_name(),
                            channels,
                            self.audio.sample_rate()
                        );
                        (value, detail)
                    }
                    SettingRow::Buffer => {
                        let value = match s.buffer_frames {
                            Some(frames) => format!("{frames} frames · {:.1} ms", ms(frames)),
                            None => "Device default".to_string(),
                        };
                        let detail = match (s.buffer_frames, actual_buffer) {
                            (Some(want), Some(got)) if got != want => {
                                warn = true;
                                format!(
                                    "Running at {got} frames ({:.1} ms) after dropouts",
                                    ms(got)
                                )
                            }
                            (None, Some(got)) => format!("Running at {got} frames"),
                            _ => "Smaller is tighter; bigger if the audio crackles".to_string(),
                        };
                        (value, detail)
                    }
                    SettingRow::Output => match s.output_mode {
                        OutputMode::InternalMix => (
                            "Internal mix".to_string(),
                            match channels {
                                0..=3 => "Main on 1–2; no headphone outputs on this device",
                                _ => "Main on 1–2, headphones on 3–4",
                            }
                            .to_string(),
                        ),
                        OutputMode::PerDeck => (
                            "Per deck (external mixer)".to_string(),
                            "Deck A on 1–2, deck B on 3–4; EQ, faders and filter bypassed"
                                .to_string(),
                        ),
                    },
                    SettingRow::TempoRange => (
                        format!("±{}%", tempo_range_percent(s.tempo_range)),
                        "Both decks now, and at start; R changes one deck".to_string(),
                    ),
                    SettingRow::KeyLock => (
                        match s.key_lock {
                            true => "On",
                            false => "Off",
                        }
                        .to_string(),
                        "Both decks now, and at start; K changes one deck".to_string(),
                    ),
                    SettingRow::Quantize => (
                        match s.quantize {
                            true => "On",
                            false => "Off",
                        }
                        .to_string(),
                        "Now, and at start; Q or QUANTIZE changes it for now".to_string(),
                    ),
                    SettingRow::KeyNotation => (
                        match s.key_notation {
                            KeyNotation::OpenKey => "Open Key (8m)",
                            KeyNotation::Camelot => "Camelot (8A)",
                            KeyNotation::Musical => "Musical (Am)",
                        }
                        .to_string(),
                        "How keys are written on the decks and in the browser".to_string(),
                    ),
                    SettingRow::Theme => {
                        let detail = match (&self.theme_problem, &self.theme_file) {
                            (Some(problem), _) => {
                                warn = true;
                                problem.clone()
                            }
                            (None, Some((path, _))) => {
                                format!("{}: saved edits show at once", tilde(path))
                            }
                            (None, None) => format!(
                                "Built in. dj --write-theme NAME makes one to edit in {}",
                                tilde(&self.themes_folder())
                            ),
                        };
                        (s.theme.clone(), detail)
                    }
                    SettingRow::Midi => match &self.midi {
                        Some(midi) => (
                            midi.name.clone(),
                            match (midi.built_in, midi.learned) {
                                (true, 0) => "Built-in mapping".to_string(),
                                (true, n) => {
                                    format!("Built-in mapping, plus {n} learned controls")
                                }
                                (false, 0) => {
                                    "No mapping yet: teach it its controls with MIDI learn"
                                        .to_string()
                                }
                                (false, n) => format!("{n} learned controls"),
                            },
                        ),
                        None => (
                            "None connected".to_string(),
                            match self.control_requests {
                                Some(_) => "Plug one in: it connects within a couple of seconds",
                                None => "MIDI is off (--no-midi)",
                            }
                            .to_string(),
                        ),
                    },
                    SettingRow::Bluetooth => (
                        "Bluetooth LE MIDI".to_string(),
                        touch::BLUETOOTH.to_string(),
                    ),
                    SettingRow::LoopStartsPlay => (
                        on_off(s.loop_starts_play),
                        match s.loop_starts_play {
                            true => "A loop started on a stopped deck plays it (Rekordbox style)",
                            false => "A loop started on a stopped deck waits for PLAY",
                        }
                        .to_string(),
                    ),
                    SettingRow::Crossfader => (
                        on_off(s.crossfader),
                        match s.crossfader {
                            true => "Fades between the left and right decks",
                            false => "Off: ignored on screen and on controllers",
                        }
                        .to_string(),
                    ),
                    SettingRow::SwapPads => (
                        on_off(s.swap_sampler_stems),
                        match s.swap_sampler_stems {
                            true => "The controller's SAMPLER pads do stems, its stem pads samples",
                            false => "The controller's pads do what they say",
                        }
                        .to_string(),
                    ),
                    SettingRow::Layout => (
                        match s.display_mode {
                            DisplayMode::Classic => "Classic",
                            DisplayMode::Vertical => "Vertical waveforms",
                            DisplayMode::Browse => "Browse",
                            DisplayMode::FourDeck => "4 decks",
                            DisplayMode::Touch => "Touch",
                        }
                        .to_string(),
                        match s.display_mode {
                            DisplayMode::Classic => {
                                "Waveforms across the top, decks and mixer below"
                            }
                            DisplayMode::Vertical => "Waveforms side by side, running downwards",
                            DisplayMode::Browse => {
                                "Slim waveforms and a tall library, for preparing sets"
                            }
                            DisplayMode::FourDeck => {
                                "Four waveforms across the top, decks C and D under A and B"
                            }
                            DisplayMode::Touch => {
                                "Large controls for fingers; the library opens over the decks"
                            }
                        }
                        .to_string(),
                    ),
                    SettingRow::TouchView => {
                        let (value, detail) = match s.touch_view {
                            TouchView::Auto => (
                                "Automatic",
                                "The controller's while one is connected, else the controls",
                            ),
                            TouchView::Controls => ("Controls", "Everything is played on screen"),
                            TouchView::Controller => (
                                "Controller",
                                "Larger waveforms, and what a controller has no buttons for",
                            ),
                        };
                        let detail = match s.display_mode {
                            DisplayMode::Touch => detail,
                            _ => "For the Touch layout (above)",
                        };
                        (value.to_string(), detail.to_string())
                    }
                    SettingRow::AnalyseAuto => (
                        match s.analysis.auto {
                            true => "The whole library",
                            false => "Only tracks I pick",
                        }
                        .to_string(),
                        match s.analysis.auto {
                            true => "Everything, in the background (paused while a deck plays)",
                            false => {
                                "Right-click a track > Analyse; loading a track analyses it too"
                            }
                        }
                        .to_string(),
                    ),
                    SettingRow::AnalyseGrid => (
                        on_off(s.analysis.grid),
                        "Tempo and beatgrid, for sync, quantize and loops (a few s a track)"
                            .to_string(),
                    ),
                    SettingRow::MusicFolders => {
                        let folders: Vec<String> =
                            s.music_folders().iter().map(|f| tilde(f)).collect();
                        let value = match folders.as_slice() {
                            [] => "None".to_string(),
                            [one] => one.clone(),
                            many => format!("{} folders", many.len()),
                        };
                        let detail = match folders.len() {
                            0 | 1 => touch::ADDING_FOLDERS.to_string(),
                            _ => {
                                format!("{} (drop one on the window to add it)", folders.join(", "))
                            }
                        };
                        (value, detail)
                    }
                    SettingRow::ImportSerato => (
                        "Cues, loops, crates".to_string(),
                        "From your files' tags and _Serato_ folder. What you set here is kept"
                            .to_string(),
                    ),
                    SettingRow::About => (
                        format!("Version {}", brand::VERSION),
                        brand::COPYRIGHT.to_string(),
                    ),
                    SettingRow::AnalyseKey => (
                        on_off(s.analysis.key),
                        "Musical key, for harmonic mixing (a few s a track)".to_string(),
                    ),
                    SettingRow::AnalyseStems => {
                        let missing = self.stem_model == StemModel::Missing;
                        warn = s.analysis.stems && missing;
                        let detail = match warn {
                            true => "Needs the stem model: download it below".to_string(),
                            false => "About a minute a track, and 70 MB of disk".to_string(),
                        };
                        (on_off(s.analysis.stems), detail)
                    }
                    SettingRow::StemQuality => match s.analysis.quality {
                        Quality::Fast => (
                            "Fast".to_string(),
                            "For slower computers: 1.4 times as fast, very nearly as clean"
                                .to_string(),
                        ),
                        Quality::Standard => ("Standard".to_string(), "One pass".to_string()),
                        Quality::Best => (
                            "Best".to_string(),
                            "As quick to play; improved when the decks stop".to_string(),
                        ),
                    },
                    SettingRow::StemDevice => (
                        on_off(s.analysis.gpu),
                        match (&self.stem_device, s.analysis.gpu) {
                            (Some(device), _) => format!("Last used: {device}"),
                            (None, true) => {
                                "Where there is one that works and is faster".to_string()
                            }
                            (None, false) => "The processor is used".to_string(),
                        },
                    ),
                    SettingRow::StemModel => match &self.stem_model {
                        StemModel::Installed => (
                            "Installed".to_string(),
                            "Separates on this computer".to_string(),
                        ),
                        StemModel::Downloading(percent) => (
                            format!("Downloading {percent}%"),
                            format!("{} from huggingface.co", stem_model::SIZE_TEXT),
                        ),
                        StemModel::Missing => (
                            format!("Download ({})", stem_model::SIZE_TEXT),
                            "Once, from huggingface.co. Tracks never leave this computer"
                                .to_string(),
                        ),
                    },
                    SettingRow::Waveform => (
                        match s.waveform {
                            WaveformStyle::Tone => "Deck colour",
                            WaveformStyle::Spectrum => "Spectrum",
                            WaveformStyle::ThreeBand => "Three bands",
                        }
                        .to_string(),
                        match s.waveform {
                            WaveformStyle::Tone => "Bass, mids and highs in the deck's colour",
                            WaveformStyle::Spectrum => "Red bass, green mids, blue highs",
                            WaveformStyle::ThreeBand => "Low, mid and high bands layered",
                        }
                        .to_string(),
                    ),
                };
                let (detail, warn) = match &self.audio_problem {
                    Some((problem_row, problem)) if *problem_row == row => (problem.clone(), true),
                    _ => (detail, warn),
                };
                RowView {
                    row,
                    on: row.is_switch() && value == on_off(true),
                    value,
                    detail,
                    warn,
                    ready: row != SettingRow::StemModel || self.stem_model == StemModel::Missing,
                }
            })
            .collect()
    }

    /// Log once if the audio thread isn't real-time (the settings' device row shows it
    /// too, but on a desktop it's usual, so it isn't worth a notice): then anything busy on the machine
    /// can delay it, which is the commonest cause of dropouts.
    fn check_realtime(&mut self) {
        if self.told_not_realtime || self.stats.snapshot().realtime != Some(false) {
            return;
        }
        self.told_not_realtime = true;
        tracing::warn!(
            "the audio thread isn't real-time, so a busy machine can delay it and drop out. \
             Through a sound server's ALSA plugin (the desktop default) this is expected; \
             with a hardware device (--device hw:…) allow real-time priority (ulimit -r, \
             or LimitRTPRIO in a systemd unit). See docs/MANUAL.md, \"Real-time audio\"."
        );
    }

    fn themes_folder(&self) -> PathBuf {
        crate::themes_folder(&self.settings_path)
    }

    /// Draw with the theme the settings name; the dark theme if it can't be loaded.
    fn apply_theme(&mut self) {
        let name = self.settings.theme.clone();
        match theme::load(&name, &self.themes_folder()) {
            Ok((loaded, problems, file)) => {
                for problem in &problems {
                    tracing::warn!("theme {name}: {problem}");
                }
                self.theme_problem = match problems.len() {
                    0 => None,
                    1 => Some(problems[0].clone()),
                    n => Some(format!("{} (and {} more; see the log)", problems[0], n - 1)),
                };
                let modified = file.as_ref().and_then(|f| modified(f));
                self.theme_file = file.map(|f| (f, modified));
                theme::set_theme(loaded);
            }
            Err(err) => {
                tracing::error!("theme {name}: {err}");
                self.theme_problem = Some(err);
                self.theme_file = None;
                theme::set_theme(theme::Theme::dark());
            }
        }
    }

    /// Reload the theme file when it has been saved (checked once a second).
    fn watch_theme(&mut self) {
        if self.last_theme_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_theme_check = Instant::now();
        let Some((path, seen)) = &self.theme_file else {
            return;
        };
        if modified(path) != *seen {
            tracing::info!("theme file changed; reloading {}", path.display());
            self.apply_theme();
        }
    }

    fn control_request(&mut self, request: ControlRequest) {
        let sent = self
            .control_requests
            .as_ref()
            .is_some_and(|requests| requests.send(request).is_ok());
        if !sent {
            self.notify("MIDI isn't running (started with --no-midi?).".to_string());
        }
    }

    fn start_learning(&mut self) {
        if self.control_requests.is_none() {
            self.notify("MIDI is off (--no-midi), so there's nothing to learn from.".to_string());
            return;
        }
        self.settings_open = None;
        self.learning = Some(Learning {
            waiting: None,
            status: "Learned controls are saved as you go. DONE when finished.".to_string(),
        });
    }

    fn stop_learning(&mut self) {
        if self.learning.take().is_some() {
            self.control_request(ControlRequest::CancelLearn);
        }
    }

    /// In MIDI learn, a click picks the control to learn rather than using it. Returns
    /// whether the click was taken (the learn bar's own buttons work as usual).
    fn learn_pick(&mut self, x: f32, y: f32) -> bool {
        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|h| h.area.contains(x, y))
            .copied()
        else {
            return true;
        };
        if let Control::Button(
            UiAction::Learn(_) | UiAction::Touch(_) | UiAction::Settings(SettingsAction::Nothing),
        ) = hit.control
        {
            return false;
        }
        // A pad learns as the pad (following the pad mode), not its current action.
        let pad = self
            .hits
            .iter()
            .find(|h| matches!(h.control, Control::Pad(..)) && h.area.contains(x, y))
            .copied();
        let picked = pad.unwrap_or(hit);
        let (target, area) = (learn_target(picked.control), picked.area);
        let Some(learning) = &mut self.learning else {
            return false;
        };
        match target {
            Some(target) => {
                learning.waiting = Some((target, area));
                learning.status = format!("Learning {target}…");
                self.control_request(ControlRequest::Learn(target));
            }
            None => {
                learning.waiting = None;
                learning.status = "That one can't be mapped to MIDI; pick another.".to_string();
                self.control_request(ControlRequest::CancelLearn);
            }
        }
        true
    }

    /// Load the saved sampler bank: its samples, modes, level and sync.
    fn restore_sampler(&mut self) {
        let bank = self.settings.sampler.clone();
        for (slot, mode) in bank.modes.into_iter().enumerate() {
            self.send(Command::Sampler(SamplerControl::SetMode(slot, mode)));
        }
        self.send(Command::Sampler(SamplerControl::SetLevel(bank.level)));
        self.send(Command::Sampler(SamplerControl::SetSync(bank.sync)));
        for (slot, path) in bank.paths.into_iter().enumerate() {
            if let Some(path) = path {
                self.loader.load_sample(slot, path);
            }
        }
    }

    /// Save the sampler's level, sync and modes when they change (at most once a
    /// second, since the level knob changes continuously while dragged).
    fn persist_sampler(&mut self, state: &EngineSnapshot) {
        if self.last_sampler_save.elapsed() >= Duration::from_secs(1) {
            self.write_sampler(state);
        }
    }

    fn write_sampler(&mut self, state: &EngineSnapshot) {
        let sampler = &state.sampler;
        let bank = &self.settings.sampler;
        let modes = sampler.slots.map(|slot| slot.mode);
        let changed = (bank.level - sampler.level).abs() > 0.001
            || bank.sync != sampler.sync
            || bank.modes != modes;
        if !changed {
            return;
        }
        // Until the engine has the saved bank, it reports defaults: don't save those.
        if state.frames_processed == 0 {
            return;
        }
        self.last_sampler_save = Instant::now();
        let (level, sync) = (sampler.level, sampler.sync);
        self.change_settings(|s| {
            s.sampler.level = level;
            s.sampler.sync = sync;
            s.sampler.modes = modes;
        });
    }

    /// A sampler pad press: eject or change mode when armed, load the browser's track
    /// into an empty slot, else play.
    fn sampler_pad(&mut self, deck: DeckId, slot: usize) {
        let pads = &mut self.decks[deck.index()].pads;
        let delete = std::mem::take(&mut pads.delete_armed);
        let mode = std::mem::take(&mut pads.mode_armed);
        let loaded = self.engine.snapshot().sampler.slots[slot].sample.is_some();
        if delete {
            self.send(Command::Sampler(SamplerControl::Eject(slot)));
            self.sample_names[slot] = None;
            self.change_settings(|s| s.sampler.paths[slot] = None);
        } else if mode {
            self.send(Command::Sampler(SamplerControl::CycleMode(slot)));
        } else if loaded {
            self.send(Command::Sampler(SamplerControl::Press(slot)));
        } else {
            match self.browser.selected() {
                Some(track) => {
                    let path = track.path.clone();
                    self.notify(format!(
                        "Loading {} into sampler slot {}…",
                        sample_name(&path),
                        slot + 1
                    ));
                    self.loader.load_sample(slot, path);
                }
                None => self.notify(
                    "Empty slot: pick a sample in the browser, then press the pad to load it."
                        .to_string(),
                ),
            }
        }
    }

    fn toggle_recording(&mut self) {
        match &mut self.recorder {
            Some(recorder) => recorder.toggle(),
            None => self.notify(
                "Recording isn't available: the recorder didn't start (see the log).".to_string(),
            ),
        }
    }

    /// The REC button's state: `None` when stopped, else the elapsed seconds.
    fn recording_state(&self) -> Option<f64> {
        let recorder = self.recorder.as_ref()?;
        match recorder.is_recording() {
            true => Some(recorder.elapsed_seconds()),
            false => None,
        }
    }

    fn poll_recorder(&mut self) {
        let mut events = Vec::new();
        if let Some(recorder) = &mut self.recorder {
            while let Some(event) = recorder.try_event() {
                events.push(event);
            }
        }
        for event in events {
            let mut message = recording_message(&event);
            match &event {
                RecordEvent::Started { path } => {
                    // Tracks start counting from when they are next heard.
                    for info in &mut self.decks {
                        info.on_air_at = None;
                        info.listed = false;
                    }
                    self.tracklist = Some(Tracklist::new(path));
                }
                RecordEvent::Stopped { .. } | RecordEvent::Failed { .. } => {
                    if let Some(list) = self.tracklist.take().filter(|l| l.len() > 0) {
                        message.push_str(&format!(
                            ", with a tracklist of {} tracks ({})",
                            list.len(),
                            file_name(&list.text_path())
                        ));
                    }
                }
                RecordEvent::Recovered { .. } => {}
            }
            self.notify(message);
        }
    }

    fn poll_library(&mut self) {
        let mut notices = Vec::new();
        let mut stems_ready = Vec::new();
        let mut stems_started = Vec::new();
        let mut imported = false;
        if let Some(worker) = &self.worker {
            while let Some(event) = worker.try_event() {
                match event {
                    WorkerEvent::Changed => self.browser_dirty = true,
                    WorkerEvent::Sources(sources) => self.browser.sources = sources,
                    WorkerEvent::Status(status) => self.browser.status = status,
                    WorkerEvent::Problem(problem) => notices.push(problem),
                    WorkerEvent::Imported(summary) => {
                        notices.push(summary);
                        imported = true;
                    }
                    WorkerEvent::StemsStarted(path, data) => stems_started.push((path, data)),
                    WorkerEvent::StemsReady(path) => stems_ready.push(path),
                    WorkerEvent::StemsStopped(path) => {
                        self.stems_coming.retain(|(p, _)| *p != path);
                    }
                    WorkerEvent::StemDevice(device) => self.stem_device = Some(device),
                    WorkerEvent::StemModel(model) => {
                        if model == StemModel::Installed {
                            notices.push("The stem model is ready.".to_string());
                        }
                        self.stem_model = model;
                    }
                }
            }
        }
        for problem in notices {
            self.notify(problem);
        }
        if imported {
            self.show_imported_cues();
        }
        for (path, data) in stems_started {
            self.loader.attach_stems(path.clone(), Arc::clone(&data));
            self.stems_coming.retain(|(p, _)| *p != path);
            self.stems_coming.push((path, data));
        }
        for path in stems_ready {
            // Decks that got them piece by piece have them all.
            let arrived = self.stems_coming.iter().any(|(p, _)| *p == path);
            self.stems_coming.retain(|(p, _)| *p != path);
            if !arrived {
                self.loader.load_stems(path);
            }
        }
        if self.browser_dirty && self.last_browser_reload.elapsed() >= BROWSER_RELOAD {
            self.reload_browser();
        }
        self.sync_pads_to_controller();
        while let Ok(event) = self.controller_events.try_recv() {
            match event {
                UiEvent::Browse(steps) => self.browse(steps),
                UiEvent::BrowsePress => self.browse_press(),
                UiEvent::Load(deck) => self.load_selected(deck),
                UiEvent::Back => self.browse_back(),
                UiEvent::Connected {
                    name,
                    built_in,
                    learned,
                } => {
                    let fresh = self.midi.as_ref().is_none_or(|m| m.name != name);
                    if fresh {
                        self.touch.controls = None;
                        self.notify(format!("MIDI controller connected: {name}"));
                    }
                    self.midi = Some(Midi {
                        name,
                        built_in,
                        learned,
                    });
                }
                UiEvent::Disconnected => {
                    if let Some(midi) = self.midi.take() {
                        self.touch.controls = None;
                        self.notify(format!("MIDI controller disconnected: {}", midi.name));
                    }
                }
                UiEvent::Learned {
                    input,
                    target: target @ Target::Deck(_, DeckTarget::JogTouch),
                } => {
                    // Still waiting for the platter to turn.
                    if let Some(learning) = &mut self.learning {
                        learning.status =
                            format!("Learned: {input} → {target}. Now turn the platter.");
                    }
                }
                UiEvent::Learned {
                    input,
                    target: target @ Target::Deck(_, DeckTarget::Jog),
                } => {
                    // Still listening, for the platter's other way of turning.
                    if let Some(learning) = &mut self.learning {
                        learning.status = format!(
                            "Learned: {input} → {target}. Turn it by the top and by the side, \
                             then pick the next one."
                        );
                    }
                }
                UiEvent::Learned { input, target } => {
                    if let Some(learning) = &mut self.learning {
                        learning.waiting = None;
                        learning.status =
                            format!("Learned: {input} → {target}. Pick the next one.");
                    }
                }
                UiEvent::Pad { deck, pad, pressed } => {
                    let action = self.pad_action(deck, pad);
                    match pressed {
                        true => self.press(action),
                        false => self.release(action),
                    }
                }
                UiEvent::PadMode(deck, mode) => self.press(UiAction::PadMode(deck, mode)),
                UiEvent::LearnRefused { input, target } => {
                    if let Some(learning) = &mut self.learning {
                        let need = match target {
                            Target::Deck(_, DeckTarget::Jog) => "a jog wheel or endless knob",
                            Target::Global(GlobalTarget::Browse) => "an endless knob",
                            _ => "a knob or fader",
                        };
                        learning.status =
                            format!("{input} can't be {target}: that needs {need}. Try another.");
                    }
                }
                UiEvent::Bluetooth(news) => self.bluetooth_news(news),
                UiEvent::LearnCleared => {
                    if let Some(learning) = &mut self.learning {
                        learning.status = "Cleared every learned control.".to_string();
                    }
                }
            }
        }
    }

    /// Typed text goes to the name being edited or the search box.
    fn type_text(&mut self, text: &str) {
        if let Some(editor) = &mut self.cue_editor {
            editor.type_text(text);
            return;
        }
        if let Some((_, name)) = &mut self.naming {
            name.push_str(text);
        } else if self.browser.search_focused {
            let search = format!("{}{text}", self.browser.search);
            self.browser.set_search(search);
        }
    }

    fn show_collection(&mut self, id: i64, kind: CollectionKind) {
        let order = match &self.library {
            Some(library) => library.collection_tracks(id).unwrap_or_default(),
            None => Vec::new(),
        };
        self.browser
            .set_filter(Filter::Collection { id, kind, order });
    }

    fn new_collection(&mut self, kind: CollectionKind) {
        self.finish_naming();
        let name = match kind {
            CollectionKind::Crate => "New crate",
            CollectionKind::Playlist => "New playlist",
        };
        let created = self
            .library
            .as_mut()
            .map(|library| library.create_collection(name, kind, unix_now()));
        match created {
            Some(Ok(id)) => {
                // Stay on the current list, so tracks can be dragged into the new one;
                // type its name straight away.
                self.reload_browser();
                self.naming = Some((id, String::new()));
            }
            Some(Err(err)) => tracing::error!("creating a crate or playlist: {err}"),
            None => self.notify("No library, so crates and playlists can't be saved.".into()),
        }
    }

    /// Save the name being typed (an empty name keeps the old one).
    fn finish_naming(&mut self) {
        let Some((id, name)) = self.naming.take() else {
            return;
        };
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(library) = &mut self.library {
            if let Err(err) = library.rename_collection(id, name) {
                tracing::error!("renaming: {err}");
            }
        }
        self.reload_browser();
    }

    /// The deck whose panel or waveform is at (`x`, `y`).
    fn deck_under(&self, x: f32, y: f32) -> Option<DeckId> {
        DeckId::ALL.into_iter().find(|deck| {
            self.drop_zones[deck.index()]
                .iter()
                .any(|a| a.contains(x, y))
        })
    }

    /// The deck the mix follows: the sync master, else the playing deck with the highest
    /// fader, else the selected deck if it has a track.
    fn lead_deck(&self, state: &EngineSnapshot) -> Option<DeckId> {
        let loaded = |deck: DeckId| state.deck(deck).track.is_some();
        if let Some(master) = DeckId::ALL.into_iter().find(|&d| {
            state.deck(d).sync_master && loaded(d) && state.deck(d).transport.is_moving()
        }) {
            return Some(master);
        }
        let loudest = DeckId::ALL
            .into_iter()
            .filter(|&d| state.deck(d).transport.is_moving())
            .fold(None, |best: Option<DeckId>, d| match best {
                Some(b) if state.channel(b).fader >= state.channel(d).fader => Some(b),
                _ => Some(d),
            });
        loudest.or(Some(self.selected).filter(|&d| loaded(d)))
    }

    /// The decks the layout shows: A and B, or all four.
    fn shown_decks(&self) -> &'static [DeckId] {
        match self.settings.display_mode.deck_count() {
            4 => &DeckId::ALL,
            _ => &DeckId::PAIR,
        }
    }

    /// The library id of the track on `deck`. Found among the browser's tracks (all of
    /// them, not just those shown) and remembered; a file not in the library yet is
    /// looked for again each frame, so it's found once a scan adds it.
    fn deck_library_id(&mut self, deck: DeckId) -> Option<i64> {
        let info = &self.decks[deck.index()];
        if let Some(id) = info.library_id.flatten() {
            return Some(id);
        }
        let id = self.browser.track_at(info.path.as_ref()?).map(|t| t.id)?;
        let copies = self.browser.copies_of(id);
        let info = &mut self.decks[deck.index()];
        info.library_id = Some(Some(id));
        info.copies = copies;
        Some(id)
    }

    /// The key each deck sounds in now, and how far from its track's own in semitones:
    /// without key lock, tempo moves it.
    fn sounding_keys(&self, state: &EngineSnapshot) -> [Option<(MusicalKey, i32)>; DECKS] {
        DeckId::ALL.map(|deck| {
            let d = state.deck(deck);
            let (info, analysis) = self.info(deck, d);
            info?;
            let key = self.decks[deck.index()]
                .stored_key
                .or_else(|| analysis.and_then(|a| a.key).map(|k| k.key))?;
            let shift = match d.key_lock {
                true => 0,
                false => (12.0 * (d.tempo_rate as f64).log2()).round() as i32,
            };
            Some((key.transposed(shift), shift))
        })
    }

    /// Count listening time and mark tracks played; point Matching at the lead deck;
    /// hold off background library work while anything plays.
    fn follow_the_mix(&mut self, state: &EngineSnapshot) {
        let keys = self.sounding_keys(state);
        if let Some(worker) = &self.worker {
            let playing = DeckId::ALL
                .iter()
                .any(|&deck| state.deck(deck).transport.is_moving());
            worker.set_paused(playing);
        }
        self.watch_stem_mutes();
        self.report_playheads(state);
        self.save_session();
        let dt = self.last_frame.elapsed().as_secs_f64().min(0.5);
        self.last_frame = Instant::now();
        let ids = DeckId::ALL.map(|deck| self.deck_library_id(deck));
        let recorded = self.recording_state();
        for deck in DeckId::ALL {
            let audible = state.deck(deck).transport == Transport::Playing
                && state.channel(deck).fader > 0.05;
            let info = &mut self.decks[deck.index()];
            if audible {
                info.heard += dt;
                if let (Some(at), None) = (recorded, info.on_air_at) {
                    info.on_air_at = Some(at);
                }
            }
            let played = info.heard >= PLAYED_SECONDS;
            if let (true, Some(id)) = (played, ids[deck.index()]) {
                if self.browser.mark_played(id) {
                    self.save_play(id);
                }
            }
            if played && !self.decks[deck.index()].listed {
                self.list_in_recording(deck);
            }
        }
        let reference = self.lead_deck(state).map(|deck| {
            let d = state.deck(deck);
            let title = self.decks[deck.index()]
                .track
                .as_ref()
                .map(|t| t.title.clone())
                .unwrap_or_default();
            MatchRef {
                title,
                // Rounded, so a moving fader doesn't re-sort the list every frame.
                bpm: d.bpm(state.sample_rate).map(|b| (b * 10.0).round() / 10.0),
                key: keys[deck.index()].map(|(key, _)| key),
                // The decks' tracks, and copies of them (the same song on a USB drive).
                exclude: self
                    .decks
                    .iter()
                    .flat_map(|d| d.copies.iter().copied())
                    .collect(),
            }
        });
        self.browser.set_matching(reference);
    }

    /// Add a played track to the play history.
    fn save_play(&mut self, id: i64) {
        let Some(library) = &mut self.library else {
            return;
        };
        if let Err(err) = library.record_play(id, self.session, unix_now()) {
            tracing::warn!("saving the play history: {err}");
        }
    }

    /// Carry on the last session if it was only just going (the app was restarted
    /// mid-set); then list the earlier ones.
    fn start_session(&mut self) {
        let Some(library) = &self.library else {
            return;
        };
        let now = unix_now();
        let latest = library.sessions(1).ok().and_then(|s| s.into_iter().next());
        if let Some(last) = latest.filter(|s| now - s.last_played < SESSION_RESUME_SECONDS) {
            let history = library.session_tracks(last.start).unwrap_or_default();
            tracing::info!(
                "carrying on the session from {} ({} tracks played)",
                session_name(last.start),
                history.len()
            );
            self.session = last.start;
            self.browser.set_history(history);
        }
        self.reload_sessions();
    }

    fn reload_sessions(&mut self) {
        let Some(library) = &self.library else {
            return;
        };
        match library.sessions(SESSIONS_SHOWN + 1) {
            Ok(sessions) => {
                self.browser.sessions = sessions
                    .into_iter()
                    .filter(|s| s.start != self.session)
                    .take(SESSIONS_SHOWN)
                    .collect();
            }
            Err(err) => tracing::warn!("reading the play history: {err}"),
        }
    }

    /// Show an earlier session's history.
    fn show_session(&mut self, start: i64) {
        let order = match &self.library {
            Some(library) => library.session_tracks(start).unwrap_or_default(),
            None => Vec::new(),
        };
        self.browser.set_filter(Filter::Session { start, order });
    }

    /// Put the track on `deck` in the running recording's tracklist, from when it was
    /// first heard.
    fn list_in_recording(&mut self, deck: DeckId) {
        let info = &mut self.decks[deck.index()];
        let (Some(list), Some(at), Some(track)) =
            (self.tracklist.as_mut(), info.on_air_at, info.track.as_ref())
        else {
            return;
        };
        info.listed = true;
        let entry = tracklist::Entry {
            seconds: at,
            title: track.title.clone(),
            artist: track.artist.clone(),
        };
        if let Err(err) = list.add(entry) {
            tracing::warn!(
                "can't write the tracklist {}: {err}",
                list.text_path().display()
            );
        }
    }

    /// Stars for the track on browser row `row`: the same stars again clear them.
    fn rate(&mut self, row: usize, stars: u8) {
        let Some(track) = self.browser.rows().nth(row) else {
            return;
        };
        let (id, rating) = match track.rating == stars {
            true => (track.id, 0),
            false => (track.id, stars),
        };
        self.browser.set_rating(id, rating);
        if let Some(library) = &mut self.library {
            if let Err(err) = library.set_rating(id, rating) {
                tracing::error!("saving a rating: {err}");
            }
        }
    }

    /// Save the history being viewed as a playlist.
    fn save_history(&mut self) {
        let (order, name) = match &self.browser.filter {
            Filter::History => (self.browser.history.clone(), session_name(self.session)),
            Filter::Session { start, order } => (order.clone(), session_name(*start)),
            _ => return,
        };
        let Some(library) = &mut self.library else {
            return;
        };
        let name = format!("Set {name}");
        let saved = library
            .create_collection(&name, CollectionKind::Playlist, unix_now())
            .and_then(|id| {
                for &track in &order {
                    library.add_to_collection(id, track)?;
                }
                Ok(())
            });
        match saved {
            Ok(()) => self.notify(format!(
                "Saved {} tracks as the playlist {name}",
                order.len()
            )),
            Err(err) => tracing::error!("saving the history as a playlist: {err}"),
        }
        self.reload_browser();
    }

    /// Press twice to forget the earlier session being viewed.
    fn delete_session(&mut self) {
        let Filter::Session { start, .. } = self.browser.filter else {
            return;
        };
        if !std::mem::take(&mut self.delete_armed) {
            self.delete_armed = true;
            return;
        }
        if let Some(library) = &mut self.library {
            if let Err(err) = library.delete_session(start) {
                tracing::error!("deleting a session: {err}");
            }
        }
        self.browser.set_filter(Filter::History);
        self.reload_sessions();
        self.reload_browser();
    }

    fn add_to_collection(&mut self, index: usize, track: i64) {
        let Some(collection) = self.browser.collections.get(index).cloned() else {
            return;
        };
        let Some(library) = &mut self.library else {
            return;
        };
        match library.add_to_collection(collection.id, track) {
            Ok(true) => self.notify(format!("Added to {}", collection.name)),
            Ok(false) => self.notify(format!("Already in {}", collection.name)),
            Err(err) => tracing::error!("adding to {}: {err}", collection.name),
        }
        self.reload_browser();
    }

    /// Buttons for the crate or playlist being viewed.
    fn collection_action(&mut self, action: UiAction) {
        let Some(id) = self.browser.filter.collection_id() else {
            return;
        };
        let selected = self.browser.selected_id();
        if action != UiAction::DeleteCollection {
            self.delete_armed = false;
        }
        let Some(library) = &mut self.library else {
            return;
        };
        let result = match (action, selected) {
            (UiAction::RenameCollection, _) => {
                self.naming = Some((id, String::new()));
                Ok(())
            }
            (UiAction::DeleteCollection, _) => match std::mem::take(&mut self.delete_armed) {
                true => {
                    let result = library.delete_collection(id);
                    self.browser.set_filter(Filter::All);
                    result
                }
                false => {
                    self.delete_armed = true;
                    Ok(())
                }
            },
            (UiAction::RemoveFromCollection, Some(track)) => {
                library.remove_from_collection(id, track)
            }
            (UiAction::MoveInPlaylist(delta), Some(track)) => {
                let result = library.move_in_collection(id, track, delta);
                // Keep the moved track in view.
                let visible = self.browser_visible;
                self.reload_browser();
                if let Some(row) = self.browser.selected_row() {
                    self.browser.scroll_to(row, visible);
                }
                result
            }
            _ => Ok(()),
        };
        if let Err(err) = result {
            tracing::error!("changing a crate or playlist: {err}");
        }
        self.reload_browser();
    }

    /// Show the previous or next view in the sidebar's order.
    fn step_view(&mut self, by: i32) {
        let mut views = vec![Filter::All];
        views.extend(
            self.browser
                .sources
                .iter()
                .map(|s| Filter::Folder(s.path.clone())),
        );
        views.push(Filter::Matching);
        views.push(Filter::History);
        let current = views.iter().position(|v| *v == self.browser.filter);
        let collection = self.browser.filter.collection_id();
        // In sidebar order: crates, then playlists.
        let mut collections = self.browser.collections.clone();
        collections.sort_by_key(|c| c.kind == CollectionKind::Playlist);
        // Crates and playlists by id, then earlier sets: their track lists are loaded
        // when opened.
        let sessions: Vec<i64> = self.browser.sessions.iter().map(|s| s.start).collect();
        let total = views.len() + collections.len() + sessions.len();
        let session = match self.browser.filter {
            Filter::Session { start, .. } => sessions.iter().position(|&s| s == start),
            _ => None,
        };
        let at = match (current, collection, session) {
            (Some(i), _, _) => i as i32,
            (None, Some(id), _) => {
                (views.len() + collections.iter().position(|c| c.id == id).unwrap_or(0)) as i32
            }
            (None, None, Some(i)) => (views.len() + collections.len() + i) as i32,
            (None, None, None) => 0,
        };
        let next = (at + by).rem_euclid(total as i32) as usize;
        self.finish_naming();
        self.delete_armed = false;
        if let Some(view) = views.get(next) {
            self.browser.set_filter(view.clone());
        } else if let Some(c) = collections.get(next - views.len()) {
            self.show_collection(c.id, c.kind);
        } else if let Some(&start) = sessions.get(next - views.len() - collections.len()) {
            self.show_session(start);
        }
    }

    /// Keys while the browser shows. Returns true if the key was used.
    fn browser_key(&mut self, key: Key, repeat: bool) -> bool {
        if self.naming.is_some() {
            match key {
                Key::Enter | Key::Tab => self.finish_naming(),
                Key::Escape => self.naming = None,
                Key::Backspace => {
                    if let Some((_, name)) = &mut self.naming {
                        name.pop();
                    }
                }
                _ => {}
            }
            return true;
        }
        if self.browser.search_focused {
            let mut search = self.browser.search.clone();
            match key {
                Key::Escape | Key::Enter | Key::Tab => self.browser.search_focused = false,
                Key::Backspace => {
                    search.pop();
                }
                // Characters arrive as `Input::Text`, with their case.
                Key::Space | Key::Char(_) => {}
                Key::Up => self.browser.move_selection(-1, self.browser_visible),
                Key::Down => self.browser.move_selection(1, self.browser_visible),
                _ => return false,
            }
            if search != self.browser.search {
                self.browser.set_search(search);
            }
            return true;
        }
        let page = self.browser_visible.max(1) as i32;
        match key {
            Key::Up => self.browser.move_selection(-1, self.browser_visible),
            Key::Down => self.browser.move_selection(1, self.browser_visible),
            Key::PageUp => self.browser.move_selection(-page, self.browser_visible),
            Key::PageDown => self.browser.move_selection(page, self.browser_visible),
            Key::Enter if !repeat => self.load_selected(self.selected),
            Key::Left => self.step_view(-1),
            Key::Right => self.step_view(1),
            Key::Char('/') => self.browser.search_focused = true,
            Key::Escape => self.browser_focus = false,
            _ => return false,
        }
        true
    }

    fn load_to(&mut self, deck: DeckId, path: PathBuf) {
        let state = *self.engine.snapshot().deck(deck);
        let name = file_name(&path);
        if state.transport.is_moving() {
            tracing::warn!("deck {deck:?} is playing; not loading {}", path.display());
            self.notify(format!(
                "Deck {deck:?} is playing, so {name} wasn't loaded. Pause it or press Tab to pick the other deck."
            ));
            return;
        }
        tracing::info!("deck {deck:?}: loading {}", path.display());
        self.notify(format!("Loading {name} onto deck {deck:?}"));
        let parts = self.load_parts(&path);
        self.load_parts[deck.index()] = parts;
        if let Some(worker) = &self.worker
            && self.settings.analysis.stems
            && !dj_loader::stems_path(&path).is_file()
        {
            worker.separate_now(path.clone());
        }
        self.loader.load_with(deck, path, parts);
    }

    /// The analyses to run on a track being loaded: those the settings ask for, less
    /// what the library knows already (a track analysed before isn't analysed again;
    /// only its waveform is drawn).
    fn load_parts(&self, path: &std::path::Path) -> AnalysisParts {
        let wanted = self.settings.analysis.parts();
        let path = dj_platform::canonical(path);
        let Some(library) = &self.library else {
            return wanted;
        };
        let Ok(Some(track)) = library.track(&path) else {
            return wanted;
        };
        let current = track.analysis_source == Some(AnalysisSource::App)
            && track.analysis_version >= Some(dj_analysis::ANALYSIS_VERSION);
        let by_hand = library.user_grid(&path).ok().flatten().is_some();
        // The app's own grid beats a sidecar's, so only the app's counts as known.
        let grid_known =
            by_hand || (current && library.analysed_grid(&path).ok().flatten().is_some());
        let key_known = track.analysis.key.is_some()
            && (current || track.analysis_source == Some(AnalysisSource::Sidecar));
        AnalysisParts {
            grid: wanted.grid && !grid_known,
            key: wanted.key && !key_known,
        }
    }

    /// The grid the library holds from analysis for `path` (not one set by hand).
    fn library_grid(&self, path: &std::path::Path, rate: u32) -> Option<BeatGrid> {
        let (bpm, anchor) = self.library.as_ref()?.analysed_grid(path).ok().flatten()?;
        Some(BeatGrid::from_bpm(bpm, anchor * rate as f64, rate))
    }

    fn poll_loader(&mut self) {
        while let Some(event) = self.loader.try_event() {
            crate::log_load_event(&event);
            match event {
                LoadEvent::SampleLoaded { slot, path, .. } => {
                    self.sample_names[slot] = Some(sample_name(&path));
                    self.change_settings(|s| s.sampler.paths[slot] = Some(path.clone()));
                }
                LoadEvent::SampleFailed { slot, path, error } => {
                    self.notify(format!(
                        "Couldn't load {} into sampler slot {}: {error}",
                        sample_name(&path),
                        slot + 1
                    ));
                }
                LoadEvent::Loaded {
                    deck, info, path, ..
                } => {
                    let path = dj_platform::canonical(path);
                    if self.cue_editor.as_ref().is_some_and(|e| e.deck == deck) {
                        self.cue_editor = None;
                    }
                    let (cues, cue_labels) = self.restore_cues(deck, info.id, &path);
                    let pads = self.decks[deck.index()].pads;
                    let loop_beats = self.decks[deck.index()].loop_beats;
                    self.decks[deck.index()] = DeckInfo {
                        track: Some(info),
                        analysis: None,
                        transients: Vec::new(),
                        phrases: Vec::new(),
                        phrase_grid: None,
                        path: Some(path),
                        stored_key: None,
                        saved_cues: cues,
                        cue_labels,
                        cues_restored: cues.iter().all(|c| !c.is_set()),
                        pads,
                        loop_beats,
                        library_id: None,
                        copies: Vec::new(),
                        heard: 0.0,
                        on_air_at: None,
                        listed: false,
                    };
                    if let Some(data) = self.stems_coming(deck).cloned() {
                        if let Some(path) = self.decks[deck.index()].path.clone() {
                            self.loader.attach_stems(path, data);
                        }
                    }
                    if std::mem::take(&mut self.play_on_load[deck.index()]) {
                        self.send(Command::deck(deck, DeckAction::PlayPause));
                    }
                }
                LoadEvent::Analyzed {
                    deck, id, analysis, ..
                } => {
                    // The app's grid sits on the attacks, consistently across tracks;
                    // a sidecar's is the fallback when the app isn't
                    // sure. A sidecar's key beats the app's.
                    // What the loader was asked to analyse; the rest the library knows.
                    let parts = self.load_parts[deck.index()];
                    let rate = self.engine.snapshot().sample_rate;
                    let path = self.decks[deck.index()].path.clone();
                    let stored = path
                        .as_ref()
                        .and_then(|path| self.library.as_ref()?.track(path).ok().flatten());
                    let sidecar = stored
                        .as_ref()
                        .filter(|t| t.analysis_source == Some(AnalysisSource::Sidecar));
                    // A grid set by hand beats both.
                    let user = path
                        .as_ref()
                        .and_then(|path| self.library.as_ref()?.user_grid(path).ok().flatten());
                    let known_grid = path.as_ref().and_then(|p| self.library_grid(p, rate));
                    let grid = match user {
                        Some((bpm, anchor)) => {
                            Some(BeatGrid::from_bpm(bpm, anchor * rate as f64, rate))
                        }
                        None => trusted_grid(&analysis).or(known_grid),
                    };
                    // A sidecar's key beats the app's; a key not looked for this time
                    // comes from the library.
                    let stored_key = match (sidecar, analysis.key) {
                        (Some(sidecar), _) => track_key(sidecar),
                        (None, None) => stored.as_ref().and_then(track_key),
                        (None, Some(_)) => None,
                    };
                    // Keep the library up to date with what the app found.
                    if sidecar.is_none() && (parts.grid || parts.key) {
                        if let (Some(library), Some(path)) = (self.library.as_mut(), &path) {
                            let result = library.set_app_analysis(
                                path,
                                &to_library(&analysis),
                                parts.grid,
                                parts.key,
                                dj_analysis::ANALYSIS_VERSION,
                            );
                            if let Err(err) = result {
                                tracing::warn!("saving analysis: {err}");
                            }
                            self.browser_dirty = true;
                        }
                    }
                    let info = &mut self.decks[deck.index()];
                    if info.track.as_ref().is_some_and(|t| t.id == id) {
                        info.stored_key = stored_key;
                        let auto_cue = analysis.auto_cue(grid);
                        info.transients = dj_analysis::transients::detect(&analysis.waveform);
                        info.analysis = Some(analysis);
                        self.send(Command::deck(
                            deck,
                            DeckAction::SetBeatGrid { track: id, grid },
                        ));
                        // Skip leading silence: cue the first beat, as long as the deck
                        // hasn't been touched since loading.
                        if let Some(frame) = auto_cue {
                            self.send(Command::deck(
                                deck,
                                DeckAction::AutoCue { track: id, frame },
                            ));
                        }
                    }
                }
                LoadEvent::Failed { deck, path, error } => {
                    let name = file_name(&path);
                    self.restoring[deck.index()] = None;
                    self.notify(format!("Couldn't load {name} onto deck {deck:?}: {error}"));
                }
                LoadEvent::StemsFailed { deck, error, .. } => {
                    self.notify(format!("Deck {deck:?} stems: {error}"));
                }
                LoadEvent::Finished { deck, .. } => self.restore_deck(deck),
                LoadEvent::StemsLoaded { .. } => {}
            }
        }
    }

    fn maybe_log_stats(&mut self) {
        let xruns = self.stats.snapshot().xruns;
        let xruns_changed = xruns != self.last_xruns;
        if xruns_changed || self.last_stats_log.elapsed() >= STATS_LOG_INTERVAL {
            if xruns_changed {
                tracing::warn!("xrun detected ({xruns} total)");
            }
            crate::log_stats(&self.stats, &mut self.engine);
            self.last_stats_log = Instant::now();
            self.last_xruns = xruns;
        }
    }

    /// The loader's info and analysis for what is on `deck` now, if they match it.
    /// Find each deck's phrases again when its grid has changed (a new analysis, or
    /// the grid moved by hand). They follow the grid the waveform's bar lines do.
    fn refresh_phrases(&mut self, state: &EngineSnapshot) {
        for deck in DeckId::ALL {
            let d = state.deck(deck);
            let info = &mut self.decks[deck.index()];
            let analysis = match info.track.as_ref().filter(|t| Some(t.id) == d.track) {
                Some(_) => info.analysis.as_deref(),
                None => None,
            };
            let grid = analysis.and_then(|a| d.grid.or(a.grid.map(|g| g.grid)));
            if grid == info.phrase_grid {
                continue;
            }
            info.phrase_grid = grid;
            info.phrases = match (analysis, grid) {
                (Some(analysis), Some(grid)) => dj_analysis::phrase::phrases(analysis, &grid),
                _ => Vec::new(),
            };
        }
    }

    /// A deck's phrases, while its analysis is shown.
    fn phrases(&self, deck: DeckId, analysis: Option<&TrackAnalysis>) -> &[Phrase] {
        match analysis {
            Some(_) => &self.decks[deck.index()].phrases,
            None => &[],
        }
    }

    fn info(
        &self,
        deck: DeckId,
        state: &DeckSnapshot,
    ) -> (Option<&TrackInfo>, Option<&TrackAnalysis>) {
        let info = &self.decks[deck.index()];
        let track = info.track.as_ref().filter(|t| Some(t.id) == state.track);
        let analysis = match track {
            Some(_) => info.analysis.as_deref(),
            None => None,
        };
        (track, analysis)
    }
}

impl Delegate for Frontend {
    fn on_exit(&mut self) {
        if let Some(file) = &self.session_file {
            file.clear();
        }
    }

    fn on_input(&mut self, input: Input) -> Flow {
        match input {
            Input::FileHover { paths, at } => self.file_hover = Some(FileHover { paths, at }),
            Input::FileHoverEnd => self.file_hover = None,
            Input::FilesDropped { paths, at } => self.drop_files(&paths, at),
            Input::PointerDown { x, y, .. } if self.menu.is_some() => self.menu_click(x, y),
            Input::PointerDown { x, y, .. } if self.cue_editor.is_some() => {
                self.cue_editor_click(x, y)
            }
            Input::PointerDown { id, x, y } => self.pointer_down(id, x, y),
            Input::SecondaryDown { x, y } => self.secondary_down(x, y),
            Input::PointerMove { id, x, y } => self.pointer_move(id, x, y),
            Input::KeyDown {
                key: Key::Escape, ..
            } if self.menu.is_some() => self.menu = None,
            Input::KeyDown {
                key: Key::Escape, ..
            } if self.fx_menu.is_some() => self.fx_menu = None,
            Input::Text(text) => self.type_text(&text),
            Input::PointerUp { id, x, y } => self.pointer_up(id, x, y),
            Input::PointerCancel { id } => self.pointer_cancel(id),
            Input::Scroll { x, y, lines } => self.scroll(x, y, lines),
            Input::KeyDown { key, .. } if self.cue_editor.is_some() => self.cue_editor_key(key),
            Input::KeyDown { repeat: false, .. } if self.show_help => self.show_help = false,
            Input::KeyDown { key, .. } if self.bluetooth.is_some() => self.bluetooth_key(key),
            Input::KeyDown { key, .. } if self.settings_open.is_some() => self.settings_key(key),
            Input::KeyDown {
                key: Key::Escape, ..
            } if self.learning.is_some() => self.stop_learning(),
            Input::KeyDown { key, repeat }
                if self.browser_wants_keys() && self.browser_key(key, repeat) => {}
            Input::KeyDown { key, repeat } => match key {
                // Esc never quits: it's what people press to leave fullscreen.
                Key::Escape => {}
                Key::Char('b') if !repeat => self.browse_press(),
                Key::Char('/') => {
                    self.show_library();
                    self.browser_focus = true;
                    self.browser.search_focused = true;
                }
                Key::Char('?') | Key::Char('h') if !repeat => self.show_help = true,
                Key::Tab if !repeat => {
                    let shown = self.shown_decks();
                    let at = shown.iter().position(|&d| d == self.selected);
                    self.selected = shown[at.map_or(0, |i| (i + 1) % shown.len())];
                }
                Key::Space if !repeat => self.deck_action(DeckAction::PlayPause),
                Key::Char('c') if !repeat => {
                    self.cue_held = Some(self.selected);
                    self.deck_action(DeckAction::CuePress);
                }
                Key::Left => self.deck_action(DeckAction::SeekBy {
                    seconds: -SEEK_SECONDS,
                }),
                Key::Right => self.deck_action(DeckAction::SeekBy {
                    seconds: SEEK_SECONDS,
                }),
                Key::Up => self.adjust_tempo(TEMPO_FINE),
                Key::Down => self.adjust_tempo(-TEMPO_FINE),
                Key::PageUp => self.adjust_tempo(TEMPO_COARSE),
                Key::PageDown => self.adjust_tempo(-TEMPO_COARSE),
                Key::Char('k') if !repeat => self.deck_action(DeckAction::ToggleKeyLock),
                Key::Char('q') if !repeat => self.toggle_quantize(),
                Key::Char('s') if !repeat => self.toggle_sync(self.selected),
                Key::Char(',') => self.deck_action(DeckAction::Nudge { amount: -KEY_NUDGE }),
                Key::Char('.') => self.deck_action(DeckAction::Nudge { amount: KEY_NUDGE }),
                Key::Char('r') if !repeat => self.deck_action(DeckAction::CycleTempoRange),
                Key::Char('p') if !repeat => {
                    self.send(Command::channel(self.selected, ChannelControl::TogglePfl))
                }
                Key::Char('e') if !repeat => self.eject_selected(),
                Key::Char('t') if !repeat => self.send(Command::ToggleTone),
                Key::Char('w') if !repeat => self.toggle_recording(),
                Key::Char('u') if !repeat => self.settings_action(SettingsAction::Open),
                Key::Char('j') if !repeat => self.deck_action(DeckAction::ToggleSlipMode),
                Key::Char('d') if !repeat => self.deck_action(DeckAction::ToggleReverse),
                Key::Char(c @ '1'..='8') if !repeat => {
                    let slot = c as usize - '1' as usize;
                    match self.decks[self.selected.index()].pads.mode {
                        PadMode::Stems => self.press(stem_pad(self.selected, slot)),
                        PadMode::Sampler => self.press(UiAction::SamplerPad(self.selected, slot)),
                        _ => self.press(UiAction::HotCue(self.selected, slot)),
                    }
                }
                Key::Char('n') if !repeat => {
                    let pads = &mut self.decks[self.selected.index()].pads;
                    pads.mode = match pads.mode {
                        PadMode::Sampler => PadMode::HotCue,
                        _ => PadMode::Sampler,
                    };
                    pads.delete_armed = false;
                    pads.mode_armed = false;
                }
                Key::Char('m') if !repeat => {
                    let pads = &mut self.decks[self.selected.index()].pads;
                    pads.mode = match pads.mode {
                        PadMode::Stems => PadMode::HotCue,
                        _ => PadMode::Stems,
                    };
                    pads.delete_armed = false;
                }
                Key::Char('i') if !repeat => self.deck_action(DeckAction::LoopIn),
                Key::Char('o') if !repeat => self.deck_action(DeckAction::LoopOut),
                Key::Char('l') if !repeat => self.deck_action(DeckAction::AutoLoop { beats: 4.0 }),
                Key::Char('[') => self.deck_action(DeckAction::LoopHalve),
                Key::Char(']') => self.deck_action(DeckAction::LoopDouble),
                Key::Char('f') if !repeat => self.send(Command::Fx(FxControl::ToggleOn)),
                Key::Char('g') if !repeat => self.send(Command::Fx(FxControl::StepKind(1))),
                Key::Char('z') => self.send(Command::Fx(FxControl::StepBeats(-1))),
                Key::Char('x') => self.send(Command::Fx(FxControl::StepBeats(1))),
                Key::Char('v') if !repeat => self.send(Command::Fx(FxControl::Tap)),
                Key::Char('=') | Key::Char('+') => self.zoom(1.0 / 1.25),
                Key::Char('-') => self.zoom(1.25),
                _ => {}
            },
            Input::KeyUp { key } => match key {
                Key::Char('c') => {
                    if let Some(deck) = self.cue_held.take() {
                        self.send(Command::deck(deck, DeckAction::CueRelease));
                    }
                }
                Key::Char(c @ '1'..='8') => {
                    let slot = c as usize - '1' as usize;
                    match self.decks[self.selected.index()].pads.mode {
                        PadMode::Sampler => {
                            self.send(Command::Sampler(SamplerControl::Release(slot)))
                        }
                        _ => self.deck_action(DeckAction::HotCueRelease(slot)),
                    }
                }
                _ => {}
            },
        }
        Flow::Continue
    }

    fn tick(&mut self) {
        self.repeat_held_buttons();
        self.check_long_press();
        self.keep_flinging();
        match self.audio.watchdog() {
            Some(Ok(Rescue::Moved { device })) => {
                self.notify(format!(
                    "The audio output stopped; now playing on {device}."
                ));
            }
            Some(Ok(Rescue::Back { device })) => {
                self.notify(format!("The sound is back, on {device}."));
            }
            Some(Ok(Rescue::BufferGrown { from, to })) => {
                let rate = self.engine.snapshot().sample_rate as f64;
                self.notify(format!(
                    "Audio was dropping out with a {from}-frame buffer, so it now uses {to} \
                     frames ({:.1} ms latency).",
                    to as f64 / rate * 1000.0
                ));
            }
            Some(Err(err)) => self.notify(format!("Audio problem: {err}")),
            None => {}
        }
        self.poll_loader();
        self.poll_library();
        self.poll_recorder();
        self.watch_theme();
        self.check_realtime();
        self.maybe_log_stats();
        let state = self.engine.snapshot();
        self.persist_cues(&state);
        self.persist_sampler(&state);
        self.follow_the_mix(&state);
        self.expire_notice();
    }

    fn on_memory_warning(&mut self) {
        if let Some(worker) = &self.worker {
            worker.free_memory();
        }
    }

    fn wants_text(&self) -> bool {
        self.typing()
    }

    fn on_suspend(&mut self) {
        self.release_all();
        self.poll_loader();
        let state = self.engine.snapshot();
        self.persist_cues(&state);
        // What is saved at most so often is saved now.
        self.write_session();
        self.write_sampler(&state);
    }

    fn scene(&mut self, size: FrameSize) -> Scene {
        self.scale = size.scale;
        self.artwork.pump();
        let state = self.engine.snapshot();
        let stats = self.stats.snapshot();
        let peaks: [f32; DECKS + 1] = std::array::from_fn(|i| match i {
            DECKS => state.main_peak,
            i => state.channels[i].peak,
        });
        for (meter, peak) in self.meters.iter_mut().zip(peaks) {
            *meter = peak.min(1.0).max(*meter - METER_FALL);
        }
        // The on-screen keyboard covers the browser, where there's most to type; this
        // layout fits above it.
        let keyboard = dj_platform::keyboard_height() > 0.0;
        let layout = match (self.settings.display_mode, keyboard) {
            (DisplayMode::Touch, _) => touch_layout::layout(
                size,
                Opened {
                    library: self.touch.opened.library || keyboard,
                    controller: self.controller_view(),
                    ..self.touch.opened
                },
            ),
            (_, true) => Layout::new(size, DisplayMode::Browse, self.settings.fx_strip),
            (mode, false) => Layout::new(size, mode, self.settings.fx_strip),
        };
        self.touch.vertical = layout.vertical();
        let shown = layout.shown();
        // Keys and drops go to a deck on screen.
        if !shown.contains(&self.selected) {
            self.selected = DeckId::A;
        }
        let mut painter = Painter::new(size.scale, self.grabs.buttons());
        painter.touch = layout.touch.is_some();
        painter.hover = match painter.touch || !self.grabs.buttons().is_empty() {
            true => None,
            false => self.mouse.and_then(|(x, y)| {
                self.hits
                    .iter()
                    .rev()
                    .find(|h| h.area.contains(x, y))
                    .map(|h| h.area)
            }),
        };
        painter.cue_labels = std::array::from_fn(|d| self.decks[d].cue_labels.clone());
        let style = self.settings.waveform;

        // Shared scale for both scrolling waveforms: frames per physical pixel at 1:1.
        let base_fpp = self.zoom_seconds * layout.zoom_share() * state.sample_rate as f64
            / layout.wave_length() as f64;
        self.refresh_phrases(&state);
        let analyses = DeckId::ALL.map(|deck| self.info(deck, state.deck(deck)).1);

        let keys = self.sounding_keys(&state);

        // The phase offset only means something while two decks play: those two, or
        // with more, the lead deck against the selected one (or the next playing).
        let playing: Vec<DeckId> = shown
            .iter()
            .copied()
            .filter(|&deck| state.deck(deck).transport.is_moving())
            .collect();
        let pair = match playing.as_slice() {
            [a, b] => Some([*a, *b]),
            [_, _, ..] => self.lead_deck(&state).and_then(|lead| {
                let other = Some(self.selected)
                    .filter(|d| *d != lead && playing.contains(d))
                    .or_else(|| playing.iter().copied().find(|&d| d != lead))?;
                // Keep screen order: the left-hand or upper deck first.
                let mut pair = [lead, other];
                pair.sort_by_key(|d| d.index());
                Some(pair)
            }),
            _ => None,
        };
        let phase_ms = pair.and_then(|pair| {
            phase_offset_ms(&state, analyses, pair).map(|ms| (ms, pair[0], pair[1]))
        });
        let top_bar = TopBar {
            quantize: state.quantize,
            stats: &stats,
            sound: self.audio.is_running(),
            help: self.show_help,
            fx_strip: self.settings.fx_strip,
            phase_ms,
            fx: state.fx,
            recording: self.recording_state(),
        };
        match layout.touch {
            Some(t) => {
                let view = self.view_button();
                match t.bare {
                    true => {}
                    false => {
                        let opened = self.touch.opened;
                        painter.touch_top_bar(layout.top_bar, top_bar, opened, t, view);
                    }
                }
            }
            None => painter.top_bar(layout.top_bar, top_bar),
        }
        let look = waves::WaveLook {
            base_fpp,
            style,
            grid_to: match layout.vertical() {
                true => layout.transients.centre_x(),
                false => layout.transients.y + layout.transients.height / 2.0,
            },
        };
        for &deck in shown {
            let d = state.deck(deck);
            let (area, analysis) = (layout.waveform(deck), analyses[deck.index()]);
            let phrases = self.phrases(deck, analysis);
            // With four lanes and no transient strip, bar lines stay in their lane.
            let look = match layout.compact() {
                true => waves::WaveLook {
                    grid_to: area.y + area.height / 2.0,
                    ..look
                },
                false => look,
            };
            match layout.vertical() {
                true => painter.scrolling_vertical(deck, area, d, analysis, phrases, &look),
                false => painter.scrolling(deck, area, d, analysis, phrases, &look),
            }
        }
        let transients = DeckId::PAIR.map(|deck| match analyses[deck.index()] {
            Some(_) => (
                state.deck(deck),
                self.decks[deck.index()].transients.as_slice(),
            ),
            None => (state.deck(deck), &[][..]),
        });
        let last_wave = layout.waveform(shown[shown.len() - 1]);
        match (layout.vertical(), layout.compact()) {
            (true, _) => {
                painter.transients_vertical(layout.transients, transients, base_fpp, style);
                painter.playhead_vertical(layout.waveforms[0], layout.waveforms[1]);
            }
            (false, false) => {
                painter.transients(layout.transients, transients, base_fpp, style);
                painter.playhead(layout.waveforms[0], layout.waveforms[1]);
            }
            (false, true) => painter.playhead(layout.waveforms[0], last_wave),
        }

        // A deck's key chip is outlined when it mixes with a deck it plays against:
        // the deck across (A↔B, C↔D) when that one isn't playing, else any playing deck.
        let partners = |deck: DeckId| -> Vec<MusicalKey> {
            let playing: Vec<MusicalKey> = shown
                .iter()
                .filter(|&&d| d != deck && state.deck(d).transport.is_moving())
                .filter_map(|&d| keys[d.index()].map(|(k, _)| k))
                .collect();
            match playing.is_empty() {
                true => keys[deck.other().index()]
                    .map(|(k, _)| k)
                    .into_iter()
                    .collect(),
                false => playing,
            }
        };
        let mixer = MixerView {
            area: layout.mixer,
            state: &state,
            meters: self.meters,
            four: layout.compact(),
        };
        for &deck in shown {
            let d = state.deck(deck);
            let (info, analysis) = self.info(deck, d);
            let key = keys[deck.index()].map(|(key, shift)| KeyDisplay {
                key,
                shift,
                compatible: partners(deck).iter().any(|other| key.compatible(other)),
            });
            let deck_info = &self.decks[deck.index()];
            let view = DeckView {
                deck,
                area: layout.deck(deck),
                d,
                info,
                analysis,
                phrases: self.phrases(deck, analysis),
                selected: deck == self.selected,
                sample_rate: state.sample_rate,
                key,
                notation: self.settings.key_notation,
                pads: deck_info.pads,
                loop_beats: deck_info.loop_beats.0,
                style,
                sampler: &state.sampler,
                sample_names: &self.sample_names,
                stems_coming: self.stems_coming(deck).map(|data| &**data),
                art: deck_info.path.as_deref().and_then(|p| self.artwork.get(p)),
            };
            match (layout.touch, layout.full_decks(), layout.compact()) {
                (Some(t), true, _) => {
                    let tools = DeckTools {
                        tool: self.touch.tools[deck.index()],
                        edit_armed: self.touch.edit_armed[deck.index()],
                        mixer: &mixer,
                        fx: &state.fx,
                    };
                    match t.controller {
                        true if t.bare => {
                            let menu = MenuButton {
                                recording: self.recording_state(),
                                sound: self.audio.is_running(),
                            };
                            painter.bare_deck(view, &state.fx, menu);
                        }
                        true => painter.controller_deck(view, tools, t),
                        false => painter.touch_deck(view, tools, t),
                    }
                }
                (Some(t), false, _) => painter.touch_strip(view, t),
                (None, true, true) => painter.deck_compact(view),
                (None, true, false) => painter.deck_panel(view),
                (None, false, _) => painter.deck_strip(view),
            }
        }
        match layout.touch {
            _ if !layout.full_decks() => {}
            Some(t) => {
                painter.touch_fx(&state.fx, t.fx);
                match t.controller {
                    true if t.bare => {}
                    true => painter.controller_meters(&mixer),
                    false => painter.touch_mixer(&mixer, t),
                }
            }
            None => painter.mixer(mixer),
        }
        match layout.fx.height > 0.0 {
            true => {
                let button = painter.fx_strip(layout.fx, &state.fx, shown);
                if self.fx_menu.is_some() {
                    self.fx_menu = Some(button);
                }
            }
            false => self.fx_menu = None,
        }

        let drag = self.grabs.dragged_track().and_then(|(id, at)| {
            let track = self.browser.rows().find(|t| t.id == id)?;
            Some((track.title.clone(), at))
        });
        let loaded = DeckId::ALL.map(|deck| self.decks[deck.index()].library_id.flatten());
        self.drop_zones = DeckId::ALL.map(|deck| [layout.deck(deck), layout.waveform(deck)]);
        let drop_deck = drag
            .as_ref()
            .and_then(|(_, (x, y))| self.deck_under(*x, *y));
        let browser = BrowserView {
            area: layout.browser,
            browser: &self.browser,
            focused: self.browser_focus,
            selected_deck: self.selected,
            loaded,
            deck_keys: std::array::from_fn(|i| {
                keys[i]
                    .filter(|_| shown.contains(&DeckId::ALL[i]))
                    .map(|(key, _)| key)
            }),
            decks: shown,
            notation: self.settings.key_notation,
            drag: drag.as_ref().map(|(title, at)| (title.as_str(), *at)),
            drop_deck: drop_deck.map(|deck| self.drop_zone(deck, &state)),
            naming: self.naming.as_ref().map(|(id, text)| (*id, text.as_str())),
            delete_armed: self.delete_armed,
            side_scroll: self.touch.side_scroll,
            phone: layout.touch.is_some_and(|t| t.phone),
            artwork: &self.artwork,
        };
        // The touch layout only has it while it is asked for.
        if layout.browser.height > 0.0 {
            let drawn = painter.browser(browser);
            self.browser_visible = drawn.rows;
            self.touch.side_hidden = drawn.side_hidden;
            self.touch.side_row = drawn.side_row;
        }

        // The menu's track can go (a rescan, a search typed by the controller).
        if let Some(menu) = &self.menu {
            match self.browser.rows().find(|t| t.id == menu.track) {
                Some(track) => {
                    let (entries, sub) = self.menu_entries(menu, &state);
                    painter.context_menu(
                        &layout,
                        MenuView {
                            menu,
                            title: &track.title,
                            entries: &entries,
                            sub: &sub,
                        },
                    );
                }
                None => self.menu = None,
            }
        }
        if let Some(editor) = &self.cue_editor {
            painter.cue_editor(&layout, editor);
        }
        if let Some(button) = self.fx_menu {
            painter.fx_menu(&layout, button, &state.fx);
        }
        if self.show_help {
            painter.help(&layout);
        }
        if let Some(learning) = &self.learning {
            let waiting = learning
                .waiting
                .map(|(target, area)| (target.to_string(), area));
            painter.learn_bar(
                &layout,
                LearnBar {
                    controller: self.midi.as_ref().map(|m| m.name.as_str()),
                    waiting: waiting.as_ref().map(|(name, area)| (name.as_str(), *area)),
                    status: &learning.status,
                },
            );
        }
        // One or the other: text of popups under a popup would show through it.
        if let Some(picker) = &self.bluetooth {
            painter.bluetooth(&layout, picker);
        } else if let Some(selected) = self.settings_open {
            let rows = self.setting_rows();
            let path = tilde(&self.settings_path);
            painter.settings(
                &layout,
                SettingsView {
                    rows: &rows,
                    selected,
                    path: &path,
                },
            );
        }
        if let Some((message, _)) = &self.notice {
            painter.notice(&layout, message, self.settings_open.is_some());
        }
        if let Some(hover) = &self.file_hover {
            let zones: Vec<DropDeck> = shown.iter().map(|&d| self.drop_zone(d, &state)).collect();
            let over = self.file_drop_deck(hover.at);
            let over = over.map(|deck| self.drop_zone(deck, &state));
            painter.file_drag(hover, over, &zones, size.width as f32);
        }
        self.hits = painter.hits;
        painter.scene
    }
}

/// A change to a deck's beatgrid by hand.
#[derive(Debug, Clone, Copy, PartialEq)]
enum GridEdit {
    /// The beat nearest the playhead starts a bar.
    DownbeatHere,
    /// Bars start one beat later.
    NextBeat,
    /// The grid moves by half a beat.
    HalfBeat,
    /// The grid moves by this many milliseconds (later is positive).
    Nudge(f64),
    /// The tempo is multiplied by this (2 or 0.5), keeping the grid at the playhead.
    Scale(f64),
    /// Back to the analysis's grid.
    Reset,
}

/// `grid` changed by `edit`, with the playhead at `position` (frames).
fn edited_grid(grid: BeatGrid, edit: GridEdit, position: f64, rate: u32) -> BeatGrid {
    let BeatGrid { anchor, period } = grid;
    let nearest_beat = |at: f64| anchor + ((at - anchor) / period).round() * period;
    match edit {
        GridEdit::DownbeatHere => BeatGrid {
            anchor: nearest_beat(position),
            period,
        },
        GridEdit::NextBeat => BeatGrid {
            anchor: anchor + period,
            period,
        },
        GridEdit::HalfBeat => BeatGrid {
            anchor: anchor + period / 2.0,
            period,
        },
        GridEdit::Nudge(ms) => BeatGrid {
            anchor: anchor + ms / 1000.0 * f64::from(rate),
            period,
        },
        // Keep the beat nearest the playhead where it is.
        GridEdit::Scale(factor) => BeatGrid {
            anchor: nearest_beat(position),
            period: period / factor,
        },
        GridEdit::Reset => grid,
    }
}

/// Real-time offset between the kicks nearest two decks' playheads, in milliseconds,
/// wrapped to within half a beat. Positive: the first deck's kick came first (it is
/// ahead).
fn phase_offset_ms(
    state: &EngineSnapshot,
    analyses: [Option<&TrackAnalysis>; DECKS],
    pair: [DeckId; 2],
) -> Option<f64> {
    let rate = state.sample_rate as f64;
    let mut since = [0.0; 2];
    let mut beat_ms = None;
    for (i, deck) in pair.into_iter().enumerate() {
        let d = state.deck(deck);
        d.track?;
        let analysis = analyses[deck.index()]?;
        let position = d.position as f64;
        let kick = analysis.nearest_kick(position)? as f64;
        let speed = (d.tempo_rate + d.nudge).max(0.01) as f64;
        // Seconds of real time since that kick played (negative: still to come).
        since[i] = (position - kick) / rate / speed;
        if i == 0 {
            beat_ms = analysis.kick_bpm().map(|bpm| 60_000.0 / (bpm * speed));
        }
    }
    let offset = (since[0] - since[1]) * 1000.0;
    // Kicks a beat apart are in phase as far as the ear is concerned.
    let offset = match beat_ms {
        Some(beat) => offset - beat * (offset / beat).round(),
        None => offset,
    };
    Some(offset)
}

/// Something a click or tap can do.
#[derive(Debug, Clone, Copy, PartialEq)]
enum UiAction {
    Deck(DeckId, DeckAction),
    /// CUE: pressed while held, released on let go.
    Cue(DeckId),
    /// Tempo step (a rate change); repeats while held.
    Tempo(DeckId, f32),
    /// Pitch bend impulse; repeats while held.
    Nudge(DeckId, f32),
    Sync(DeckId),
    Quantize,
    Pfl(DeckId),
    SplitCue,
    Zoom(f64),
    Select(DeckId),
    /// Hot cue pad: pressed while held (or deleted, when DELETE is armed).
    HotCue(DeckId, usize),
    /// Roll pad, in beats: rolls while held.
    Roll(DeckId, f32),
    PadMode(DeckId, PadMode),
    DeleteArm(DeckId),
    /// Fix the beatgrid by hand.
    Grid(DeckId, GridEdit),
    /// Multiply the auto-loop length (and the active loop) by this.
    LoopSize(DeckId, f32),
    /// Start a loop of the chosen length, or leave the active one.
    AutoLoop(DeckId),
    LoadSelected(DeckId),
    Rescan,
    /// Where the system has the user pick folders.
    AddFolder,
    /// Start or stop recording the main output.
    Record,
    Settings(SettingsAction),
    /// A sampler pad: plays the slot (loads the browser's track into an empty one).
    SamplerPad(DeckId, usize),
    SamplerModeArm(DeckId),
    Touch(TouchAction),
    SamplerSync,
    Learn(LearnAction),
    /// The Matching view's BPM tolerance: next step.
    MatchTolerance,
    Help,
    /// Show or hide the effects strip.
    FxStrip,
    /// Open or close the effects strip's dropdown.
    FxMenu,
    /// An effect from the dropdown.
    FxPick(dj_engine::FxKind),
    NewCollection(CollectionKind),
    RenameCollection,
    /// Press twice to delete the crate or playlist being viewed.
    DeleteCollection,
    RemoveFromCollection,
    MoveInPlaylist(i32),
    /// Save the history being viewed as a playlist.
    SaveHistory,
    /// Press twice to forget the earlier session being viewed.
    DeleteSession,
    /// A beat FX button.
    Fx(FxControl),
}

/// The value `by` steps from `current` in `choices`, wrapping around; the first choice
/// if `current` isn't one of them.
fn step<T: Clone + PartialEq>(choices: &[T], current: &T, by: i32) -> T {
    let n = choices.len() as i32;
    let next = match choices.iter().position(|c| c == current) {
        Some(i) => (i as i32 + by).rem_euclid(n),
        None => 0,
    };
    choices[next as usize].clone()
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `path` with the home folder written as `~`.
fn tilde(path: &std::path::Path) -> String {
    match dj_platform::home().and_then(|home| path.strip_prefix(home).ok().map(PathBuf::from)) {
        Some(rest) => PathBuf::from("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// Output device names, without repeats.
fn list_devices() -> Vec<String> {
    let names = match dj_audio_io::output_device_names() {
        Ok(names) => names,
        Err(err) => {
            tracing::warn!("can't list output devices: {err}");
            return Vec::new();
        }
    };
    let mut seen = Vec::new();
    for name in names {
        let name = name.trim().trim_end_matches(',').to_string();
        // ALSA's null device ("Discard all samples …") is never what anyone wants.
        let null = name.starts_with("Discard all samples");
        if !name.is_empty() && !null && !seen.contains(&name) {
            seen.push(name);
        }
    }
    seen
}

/// The browser views with no data of their own (so they fit in a `Copy` control).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideView {
    Matching,
    History,
    /// An earlier session, by index into the browser's list.
    Session(usize),
}

/// What MIDI learn binds when a control is clicked on screen.
fn learn_target(control: Control) -> Option<Target> {
    use DeckTarget as D;
    use GlobalTarget as G;
    let deck = |deck, target| Some(Target::Deck(deck, target));
    let global = |target| Some(Target::Global(target));
    match control {
        Control::Button(action) => match action {
            UiAction::Deck(d, action) => match action {
                DeckAction::PlayPause => deck(d, D::Play),
                DeckAction::ToggleKeyLock => deck(d, D::KeyLock),
                DeckAction::LoopIn => deck(d, D::LoopIn),
                DeckAction::LoopOut => deck(d, D::LoopOut),
                DeckAction::ReloopExit => deck(d, D::Reloop),
                DeckAction::ToggleSlipMode => deck(d, D::Slip),
                DeckAction::ToggleReverse => deck(d, D::Reverse),
                _ => None,
            },
            UiAction::Cue(d) => deck(d, D::Cue),
            UiAction::Sync(d) => deck(d, D::Sync),
            UiAction::HotCue(d, n) => deck(d, D::HotCue(n as u8)),
            UiAction::AutoLoop(d) => deck(d, D::Loop),
            UiAction::LoopSize(d, factor) if factor < 1.0 => deck(d, D::LoopHalve),
            UiAction::LoopSize(d, _) => deck(d, D::LoopDouble),
            UiAction::Pfl(d) => deck(d, D::HeadphoneCue),
            UiAction::LoadSelected(d) => deck(d, D::Load),
            // The bend buttons stand for the jog wheel.
            UiAction::Nudge(d, _) => deck(d, D::Jog),
            UiAction::PadMode(d, mode) => deck(d, D::PadMode(mode)),
            UiAction::Quantize => global(G::Quantize),
            UiAction::Fx(FxControl::ToggleOn) => global(G::FxOn),
            UiAction::Fx(FxControl::StepKind(_)) => global(G::FxNext),
            UiAction::Fx(FxControl::Tap) => global(G::FxTap),
            UiAction::SamplerPad(_, n) => global(G::SamplerPad(n as u8)),
            _ => None,
        },
        Control::Slider(slider, _) => match slider {
            Slider::Tempo(d) => deck(d, D::Tempo),
            Slider::Trim(d) => deck(d, D::Trim),
            Slider::Eq(d, 0) => deck(d, D::EqLow),
            Slider::Eq(d, 1) => deck(d, D::EqMid),
            Slider::Eq(d, _) => deck(d, D::EqHigh),
            Slider::Filter(d) => deck(d, D::Filter),
            Slider::Fader(d) => deck(d, D::Fader),
            Slider::Main => global(G::MainLevel),
            Slider::Phones => global(G::PhonesLevel),
            Slider::CueMix => global(G::CueMix),
            Slider::Crossfader => global(G::Crossfader),
            Slider::FxLevel => global(G::FxLevel),
            Slider::SamplerLevel => global(G::SamplerLevel),
        },
        Control::BrowserList | Control::BrowserRow(_) => global(G::Browse),
        // The waveform stands for the platter: touch it and turn it.
        Control::Waveform(d, _) => deck(d, D::Jog),
        Control::Pad(d, n) => deck(d, D::Pad(n as u8)),
        _ => None,
    }
}

/// When a file was last changed.
fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// A sample's name for its pad: the file name without the extension.
fn sample_name(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What to tell the user about a recorder event.
fn recording_message(event: &RecordEvent) -> String {
    let name = |path: &std::path::Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    match event {
        RecordEvent::Started { path } => format!("Recording to {}", path.display()),
        RecordEvent::Stopped {
            files,
            seconds,
            dropped_seconds,
        } => {
            let mut message = format!("Recorded {} to ", recorder::clock(*seconds));
            match files.as_slice() {
                [one] => message.push_str(&name(one)),
                [first, ..] => {
                    message.push_str(&format!("{} and {} more", name(first), files.len() - 1))
                }
                [] => message.push_str("nothing"),
            }
            if *dropped_seconds > 0.0 {
                message.push_str(&format!(
                    " ({dropped_seconds:.1} s lost: the disk couldn't keep up, filled with silence)"
                ));
            }
            message
        }
        RecordEvent::Failed { error } => format!("Recording failed: {error}"),
        RecordEvent::Recovered { files } => match files.as_slice() {
            [one] => format!("Recovered an unfinished recording: {}", name(one)),
            _ => format!("Recovered {} unfinished recordings", files.len()),
        },
    }
}

/// What stem pad `pad` (0–7) does: 1–4 toggle a stem, 5–8 solo one.
fn stem_pad(deck: DeckId, pad: usize) -> UiAction {
    let action = match pad < STEM_COUNT {
        true => DeckAction::ToggleStem(Stem::ALL[pad]),
        false => DeckAction::SoloStem(Stem::ALL[(pad - STEM_COUNT) % STEM_COUNT]),
    };
    UiAction::Deck(deck, action)
}

impl UiAction {
    fn repeats(self) -> bool {
        matches!(
            self,
            UiAction::Tempo(..)
                | UiAction::Nudge(..)
                | UiAction::Zoom(_)
                | UiAction::Grid(_, GridEdit::Nudge(_))
                | UiAction::Fx(FxControl::StepBeats(_))
        )
    }
}

/// A control with a continuous value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slider {
    Tempo(DeckId),
    Trim(DeckId),
    /// Band 0 = low, 1 = mid, 2 = high.
    Eq(DeckId, usize),
    Filter(DeckId),
    Fader(DeckId),
    Main,
    Phones,
    CueMix,
    Crossfader,
    /// The beat FX level.
    FxLevel,
    SamplerLevel,
}

impl Slider {
    /// Whether the control has a centre detent (and snaps to it).
    fn centred(self) -> bool {
        matches!(
            self,
            Slider::Tempo(_)
                | Slider::Trim(_)
                | Slider::Eq(..)
                | Slider::Filter(_)
                | Slider::Crossfader
        )
    }

    /// Where the control is now, 0..1.
    fn unit(self, state: &EngineSnapshot) -> f32 {
        match self {
            Slider::Tempo(deck) => (state.deck(deck).tempo_fader + 1.0) / 2.0,
            Slider::Trim(deck) => state.channel(deck).trim,
            Slider::Eq(deck, band) => state.channel(deck).eq[band.min(2)],
            Slider::Filter(deck) => (state.channel(deck).filter + 1.0) / 2.0,
            Slider::Fader(deck) => state.channel(deck).fader,
            Slider::Main => state.master.main_level,
            Slider::Phones => state.master.phones_level,
            Slider::CueMix => state.master.cue_mix,
            Slider::Crossfader => state.master.crossfader,
            Slider::FxLevel => state.fx.level,
            Slider::SamplerLevel => state.sampler.level,
        }
    }

    /// The command that moves the control to `unit` (0..1).
    fn command(self, unit: f32) -> Command {
        let unit = unit.clamp(0.0, 1.0);
        let centred = unit * 2.0 - 1.0;
        match self {
            Slider::Tempo(deck) => Command::deck(deck, DeckAction::SetTempo { fader: centred }),
            Slider::Trim(deck) => Command::channel(deck, ChannelControl::Trim(unit)),
            Slider::Eq(deck, 0) => Command::channel(deck, ChannelControl::EqLow(unit)),
            Slider::Eq(deck, 1) => Command::channel(deck, ChannelControl::EqMid(unit)),
            Slider::Eq(deck, _) => Command::channel(deck, ChannelControl::EqHigh(unit)),
            Slider::Filter(deck) => Command::channel(deck, ChannelControl::Filter(centred)),
            Slider::Fader(deck) => Command::channel(deck, ChannelControl::Fader(unit)),
            Slider::Main => Command::Master(MasterControl::MainLevel(unit)),
            Slider::Phones => Command::Master(MasterControl::PhonesLevel(unit)),
            Slider::CueMix => Command::Master(MasterControl::CueMix(unit)),
            Slider::Crossfader => Command::Master(MasterControl::Crossfader(unit)),
            Slider::FxLevel => Command::Fx(FxControl::SetLevel(unit)),
            Slider::SamplerLevel => Command::Sampler(SamplerControl::SetLevel(unit)),
        }
    }

    /// Where a double-click puts it: the centre, or full for levels, or cue only for
    /// the headphone mix.
    fn default_unit(self) -> f32 {
        match self {
            _ if self.centred() => 0.5,
            Slider::CueMix => 0.0,
            Slider::FxLevel => 0.5,
            Slider::SamplerLevel => dj_engine::SAMPLER_DEFAULT_LEVEL,
            _ => 1.0,
        }
    }
}

/// How dragging a slider maps to its value.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    /// Absolute: the pointer's height on the fader's travel, which starts `top`
    /// pixels down and runs `travel` pixels. Inverted faders are highest at the top.
    Vertical {
        inverted: bool,
        top: f32,
        travel: f32,
    },
    /// Absolute, left to right.
    Horizontal { left: f32, travel: f32 },
    /// Relative: dragging up turns it up, [`KNOB_TRAVEL`] pixels end to end.
    Knob,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Control {
    Button(UiAction),
    Slider(Slider, Drag),
    /// The overview strip: click or drag to move the playhead.
    Overview(DeckId, u64),
    /// A scrolling waveform, with its frames per pixel: drag to scrub or bend, wheel to
    /// zoom, click to select the deck.
    Waveform(DeckId, f64),
    /// Anywhere on the browser: clicking it gives it the arrow keys.
    BrowserArea,
    /// The browser's sidebar, between its lines.
    Sidebar,
    SearchBox,
    /// The browser's track list (for the mouse wheel).
    BrowserList,
    BrowserRow(usize),
    BrowserSort(Column),
    /// 0 is all tracks, then the sources in order.
    BrowserSource(usize),
    /// The sidebar's Matching and History views.
    BrowserView(SideView),
    /// A star on a browser row: row and stars.
    Rating(usize, u8),
    /// A crate or playlist, by index into the browser's list.
    Collection(usize),
    /// A deck's pad, whatever its mode shows (under the pad's own button), so MIDI
    /// learn can bind the pad rather than what it does in this mode.
    Pad(DeckId, usize),
    /// A colour in the cue editor (`None`: the slot's own).
    CueColor(Option<usize>),
    /// Delete the cue in the cue editor.
    CueDelete,
    /// A line of the right-click menu.
    Menu(MenuItem),
    /// The right-click menu between its lines.
    MenuBackground,
}

/// A clickable area recorded while painting.
#[derive(Debug, Clone, Copy)]
struct Hit {
    area: Area,
    control: Control,
}

fn on_off(on: bool) -> String {
    match on {
        true => "On",
        false => "Off",
    }
    .to_string()
}

/// A session's name: when it started, like `Tue 10 Nov 21:30`.
fn session_name(start: i64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    match dj_platform::local_time(start) {
        Some(tm) => format!(
            "{} {} {} {:02}:{:02}",
            DAYS[tm.weekday.min(6) as usize],
            tm.day,
            MONTHS[(tm.month.clamp(1, 12) - 1) as usize],
            tm.hour,
            tm.minute
        ),
        None => format!("{start}"),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// `m:ss.t` for a frame count.
fn clock(frames: u64, sample_rate: u32) -> String {
    let tenths = frames * 10 / sample_rate.max(1) as u64;
    let seconds = tenths / 10;
    format!("{}:{:02}.{}", seconds / 60, seconds % 60, tenths % 10)
}

#[cfg(test)]
mod tests {
    #[test]
    fn learned_pads_play_what_the_screen_pads_show() {
        let loops: Vec<f32> = LOOP_PADS.iter().map(|p| p.1).collect();
        assert_eq!(loops, dj_control::learn::LOOP_BEATS);
        let roll: Vec<f32> = ROLL_PADS.iter().map(|p| p.1).collect();
        let jump: Vec<f32> = JUMP_PADS.iter().map(|p| p.1).collect();
        assert_eq!(roll, dj_control::learn::ROLL_BEATS);
        assert_eq!(jump, dj_control::learn::JUMP_BEATS);
    }

    #[test]
    fn clicked_controls_become_learn_targets() {
        use dj_control::{DeckTarget, GlobalTarget, Target};
        let fader = Control::Slider(
            Slider::Fader(DeckId::B),
            Drag::Vertical {
                inverted: true,
                top: 0.0,
                travel: 1.0,
            },
        );
        assert_eq!(
            learn_target(fader),
            Some(Target::Deck(DeckId::B, DeckTarget::Fader))
        );
        assert_eq!(
            learn_target(Control::Button(UiAction::Deck(
                DeckId::A,
                DeckAction::PlayPause
            ))),
            Some(Target::Deck(DeckId::A, DeckTarget::Play))
        );
        assert_eq!(
            learn_target(Control::Button(UiAction::HotCue(DeckId::A, 6))),
            Some(Target::Deck(DeckId::A, DeckTarget::HotCue(6)))
        );
        assert_eq!(
            learn_target(Control::Button(UiAction::SamplerPad(DeckId::B, 2))),
            Some(Target::Global(GlobalTarget::SamplerPad(2)))
        );
        assert_eq!(
            learn_target(Control::BrowserList),
            Some(Target::Global(GlobalTarget::Browse))
        );
        assert_eq!(learn_target(Control::Button(UiAction::Help)), None);
        // Pads learn as pads (following the mode), tabs as pad mode buttons, and the
        // waveform as the platter.
        assert_eq!(
            learn_target(Control::Pad(DeckId::A, 3)),
            Some(Target::Deck(DeckId::A, DeckTarget::Pad(3)))
        );
        assert_eq!(
            learn_target(Control::Button(UiAction::PadMode(
                DeckId::B,
                PadMode::Stems
            ))),
            Some(Target::Deck(DeckId::B, DeckTarget::PadMode(PadMode::Stems)))
        );
        assert_eq!(
            learn_target(Control::Waveform(DeckId::B, 100.0)),
            Some(Target::Deck(DeckId::B, DeckTarget::Jog))
        );
    }

    use super::*;
    use dj_analysis::analyze_frames;
    use dj_engine::TrackId;

    #[test]
    fn grid_edits() {
        let rate = 48_000;
        let grid = BeatGrid {
            anchor: 1000.0,
            period: 24_000.0,
        };
        // Playhead just after beat 5.
        let here = edited_grid(
            grid,
            GridEdit::DownbeatHere,
            1000.0 + 5.0 * 24_000.0 + 300.0,
            rate,
        );
        assert_eq!(here.anchor, 121_000.0);
        assert_eq!(
            edited_grid(grid, GridEdit::NextBeat, 0.0, rate).anchor,
            25_000.0
        );
        assert_eq!(
            edited_grid(grid, GridEdit::HalfBeat, 0.0, rate).anchor,
            13_000.0
        );
        assert_eq!(
            edited_grid(grid, GridEdit::Nudge(-2.0), 0.0, rate).anchor,
            904.0
        );
        let double = edited_grid(grid, GridEdit::Scale(2.0), 49_500.0, rate);
        assert_eq!(double.period, 12_000.0);
        // The beat at the playhead (beat 2, frame 49 000) stays put.
        assert_eq!(double.anchor, 49_000.0);
    }

    #[test]
    fn slider_commands_round_trip_through_the_snapshot() {
        let mut state = EngineSnapshot::default();
        state.decks[0].tempo_fader = -0.5;
        state.channels[1].filter = 0.5;
        state.master.cue_mix = 0.25;
        assert_eq!(Slider::Tempo(DeckId::A).unit(&state), 0.25);
        assert_eq!(Slider::Filter(DeckId::B).unit(&state), 0.75);
        assert_eq!(
            Slider::Tempo(DeckId::A).command(0.25),
            Command::deck(DeckId::A, DeckAction::SetTempo { fader: -0.5 })
        );
        assert_eq!(
            Slider::CueMix.command(state.master.cue_mix),
            Command::Master(MasterControl::CueMix(0.25))
        );
        // Out-of-range drags are clamped.
        assert_eq!(
            Slider::Fader(DeckId::B).command(1.7),
            Command::channel(DeckId::B, ChannelControl::Fader(1.0))
        );
        assert_eq!(Slider::Eq(DeckId::A, 1).default_unit(), 0.5);
        assert_eq!(Slider::Main.default_unit(), 1.0);
        assert_eq!(Slider::CueMix.default_unit(), 0.0);
    }

    #[test]
    fn clock_formats_minutes_seconds_and_tenths() {
        assert_eq!(clock(0, 48_000), "0:00.0");
        assert_eq!(clock(48_000 * 65 + 24_000, 48_000), "1:05.5");
        assert_eq!(clock(48_000 * 600 + 47_999, 48_000), "10:00.9");
    }

    fn with_kicks(kicks: Vec<u64>) -> TrackAnalysis {
        let mut a = analyze_frames(std::iter::empty(), 48_000, 0);
        a.kicks = kicks;
        a
    }

    #[test]
    fn phase_offset_compares_time_since_nearest_kicks() {
        let mut state = EngineSnapshot::default();
        for d in &mut state.decks {
            d.track = Some(TrackId(1));
        }
        // A is 480 frames (10 ms) past its kick, B is exactly on its kick.
        state.decks[0].position = 48_480;
        state.decks[1].position = 96_000;
        let a = with_kicks(vec![48_000, 72_000]);
        let b = with_kicks(vec![96_000]);
        let ab = [DeckId::A, DeckId::B];
        let offset = phase_offset_ms(&state, [Some(&a), Some(&b), None, None], ab).unwrap();
        assert!((offset - 10.0).abs() < 1e-9, "{offset}");

        // Twice the speed: half the real time since the kick.
        state.decks[0].tempo_rate = 2.0;
        let offset = phase_offset_ms(&state, [Some(&a), Some(&b), None, None], ab).unwrap();
        assert!((offset - 5.0).abs() < 1e-9, "{offset}");

        assert_eq!(
            phase_offset_ms(&state, [Some(&a), None, None, None], ab),
            None
        );

        // Any pair: deck D on B's kick, compared with A.
        state.decks[3].position = 96_000;
        let analyses = [Some(&a), None, None, Some(&b)];
        let offset = phase_offset_ms(&state, analyses, [DeckId::A, DeckId::D]).unwrap();
        assert!((offset - 5.0).abs() < 1e-9, "{offset}");
    }
}
