// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Window, input and GPU rendering.
//!
//! The UI crate knows nothing about the engine. The app implements [`Delegate`]: it
//! receives [`Input`] and returns a [`Scene`] each frame, built from the latest engine
//! snapshot. That keeps this crate reusable and testable.
//!
//! Not RT-safe; runs on the main thread.

mod gpu;
mod image;
mod insets;
mod rects;
mod scene;
mod text;
mod waveform;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
mod xdnd;

pub use gpu::Offscreen;
pub use scene::{
    Align, Color, Image, ImageView, Rect, Scene, Shape, Text, WaveformStyle, WaveformView, Weight,
};

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::event::{
    ElementState, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::window::{Window, WindowId};

/// For shells that build their own (Android hands the app one).
pub use winit::event_loop::EventLoop;

/// Keys the app cares about. Kept small so winit types don't leak into the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Space,
    Up,
    Down,
    Left,
    Right,
    Escape,
    Enter,
    Tab,
    PageUp,
    PageDown,
    Backspace,
    Char(char),
}

/// Which mouse or finger an input comes from. A finger keeps its id until it is lifted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerId {
    Mouse,
    Touch(u64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    KeyDown {
        key: Key,
        repeat: bool,
    },
    KeyUp {
        key: Key,
    },
    /// Files are being dragged over the window, and have moved. The position is in
    /// physical pixels, where the system says (X11 and XWayland).
    FileHover {
        paths: Vec<PathBuf>,
        at: Option<(f32, f32)>,
    },
    /// They were dragged away again.
    FileHoverEnd,
    /// They were dropped.
    FilesDropped {
        paths: Vec<PathBuf>,
        at: Option<(f32, f32)>,
    },
    /// Left mouse button or a finger went down, in physical pixels.
    PointerDown {
        id: PointerId,
        x: f32,
        y: f32,
    },
    /// The pointer moved (reported whether or not it is down).
    PointerMove {
        id: PointerId,
        x: f32,
        y: f32,
    },
    /// The button or finger was released.
    PointerUp {
        id: PointerId,
        x: f32,
        y: f32,
    },
    /// The system took the finger over (a system gesture, say): let go of what it
    /// holds, without doing what lifting it there would.
    PointerCancel {
        id: PointerId,
    },
    /// The right mouse button went down (for context menus), in physical pixels.
    SecondaryDown {
        x: f32,
        y: f32,
    },
    /// Text typed (with case, shifted symbols and so on), sent after the key's
    /// [`Input::KeyDown`]. For text fields; shortcuts should use `KeyDown`.
    Text(String),
    /// Mouse wheel at the cursor. Positive `lines` is away from the user (scroll up).
    Scroll {
        x: f32,
        y: f32,
        lines: f32,
    },
}

/// Whether the UI should keep running after handling input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Exit,
}

/// Size of the frame being drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSize {
    /// Physical pixels.
    pub width: u32,
    pub height: u32,
    /// Physical pixels per logical pixel (1.0 on the 7" panel, 2.0 on a Retina display).
    pub scale: f32,
}

/// The app side of the UI.
pub trait Delegate {
    fn on_input(&mut self, input: Input) -> Flow;
    /// Everything that must go on whether or not anything is drawn. Called before every
    /// frame, and about every [`TICK`] while there are no frames (the app is in the
    /// background).
    fn tick(&mut self) {}
    /// Build the scene for the next frame, in physical pixels.
    fn scene(&mut self, size: FrameSize) -> Scene;
    /// The window title. Called every frame; the window is only updated on change.
    fn title(&mut self) -> Option<String> {
        None
    }
    /// The app is leaving the screen (phones and tablets). Its fingers are gone, and it
    /// may be ended without another word, so anything worth keeping should be saved.
    fn on_suspend(&mut self) {}
    /// The system is running out of memory (phones and tablets).
    fn on_memory_warning(&mut self) {}
    /// Text can be typed now, so there should be a keyboard (phones and tablets).
    fn wants_text(&self) -> bool {
        false
    }
    /// The app is quitting as asked (not because something failed).
    fn on_exit(&mut self) {}
}

#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    /// Application id: the Wayland app_id and X11 WM_CLASS, which desktops use to
    /// match the window to its launcher and icon.
    pub app_id: String,
    /// Window icon, square RGBA (`size` × `size`). Shown on X11 and Windows; Wayland
    /// and macOS take the icon from the desktop file or app bundle instead.
    pub icon: Option<(Vec<u8>, u32)>,
    /// Logical size of the window at startup.
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    /// Use native Wayland on Linux even when X11 (XWayland) is available.
    pub prefer_wayland: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "DJ".to_string(),
            app_id: "dj".to_string(),
            icon: None,
            // The target 7" panel.
            width: 1280,
            height: 800,
            fullscreen: false,
            prefer_wayland: false,
        }
    }
}

/// Build the event loop. On Linux desktops this prefers X11 (XWayland under a Wayland
/// session) because winit 0.30's Wayland backend doesn't deliver dropped files; native
/// Wayland is used when there is no X server or `prefer_wayland` is set.
fn event_loop(config: &WindowConfig) -> anyhow::Result<EventLoop<()>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
    {
        use winit::platform::wayland::EventLoopBuilderExtWayland;
        use winit::platform::x11::EventLoopBuilderExtX11;
        let mut builder = EventLoop::builder();
        let has_x11 = std::env::var_os("DISPLAY").is_some();
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        if has_x11 && !(config.prefer_wayland && has_wayland) {
            tracing::info!("window: X11 (drag and drop supported)");
            builder.with_x11();
        } else if has_wayland {
            tracing::info!("window: Wayland (drag and drop not supported by winit 0.30)");
            builder.with_wayland();
        }
        Ok(builder.build()?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd")))]
    {
        let _ = config;
        Ok(EventLoop::new()?)
    }
}

/// Run the UI event loop on the current (main) thread until the window closes or the
/// delegate asks to exit.
pub fn run<D: Delegate>(config: WindowConfig, delegate: D) -> anyhow::Result<()> {
    let event_loop = event_loop(&config)?;
    run_on(event_loop, config, delegate)
}

/// [`run`] on an event loop the caller built.
pub fn run_on<D: Delegate>(
    event_loop: EventLoop<()>,
    config: WindowConfig,
    delegate: D,
) -> anyhow::Result<()> {
    // Redraw continuously; presentation is paced by vsync (FIFO).
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        config,
        delegate,
        window: None,
        gpu: None,
        error: None,
        title: String::new(),
        cursor: (0.0, 0.0),
        hovered: Vec::new(),
        hover_at: None,
        dropped: Vec::new(),
        hidden: false,
        insets: insets::Insets::default(),
        keyboard: false,
        keyboard_seen: false,
        last_tick: Instant::now(),
        retry_at: None,
        failed_frames: 0,
    };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

struct App<D> {
    config: WindowConfig,
    delegate: D,
    window: Option<Arc<Window>>,
    gpu: Option<gpu::Gpu>,
    error: Option<anyhow::Error>,
    /// Title currently shown, to avoid setting it every frame.
    title: String,
    /// Last cursor position, for mouse button events (which carry none).
    cursor: (f32, f32),
    /// Files being dragged over the window, and where the delegate was last told (if it
    /// was).
    hovered: Vec<PathBuf>,
    hover_at: Option<Option<(f32, f32)>>,
    /// Files just dropped: they come one by one, and are passed on together.
    dropped: Vec<PathBuf>,
    /// In the background: ticking, but not drawing.
    hidden: bool,
    /// As of the last frame.
    insets: insets::Insets,
    /// An on-screen keyboard was asked for, and whether it has come up.
    keyboard: bool,
    keyboard_seen: bool,
    last_tick: Instant,
    /// The last frame couldn't be shown: when to try the next.
    retry_at: Option<Instant>,
    /// Frames in a row that failed to render; the app gives up after
    /// [`MAX_FAILED_FRAMES`].
    failed_frames: u32,
}

/// About five seconds of frames that all fail to render: something is badly wrong.
const MAX_FAILED_FRAMES: u32 = 300;
/// How often the delegate ticks while nothing is drawn.
pub const TICK: Duration = Duration::from_millis(50);
/// How long to wait when a frame couldn't be shown: nothing else paces the loop then.
const FRAME_RETRY: Duration = Duration::from_millis(16);
/// iOS draws in the pass of the loop that asks for it, and the screen paces that, but the
/// loop itself would spin. Short enough for 120 frames a second.
#[cfg(target_os = "ios")]
const PASS: Duration = Duration::from_millis(4);
/// How long iOS leaves an app to stop using the graphics card, with room to spare.
#[cfg(target_os = "ios")]
const GPU_WAIT: Duration = Duration::from_secs(3);
/// The smallest window the layout works in (logical pixels).
const MIN_WINDOW: (u32, u32) = (800, 500);

impl<D: Delegate> App<D> {
    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        let mut attributes = Window::default_attributes().with_title(self.config.title.clone());
        // Elsewhere the window is the screen (or the share of it the system gives).
        if cfg!(not(any(target_os = "ios", target_os = "android"))) {
            attributes = attributes
                .with_inner_size(winit::dpi::LogicalSize::new(
                    self.config.width,
                    self.config.height,
                ))
                .with_min_inner_size(winit::dpi::LogicalSize::new(MIN_WINDOW.0, MIN_WINDOW.1))
                .with_resizable(true);
        }
        if let Some((rgba, size)) = &self.config.icon {
            match winit::window::Icon::from_rgba(rgba.clone(), *size, *size) {
                Ok(icon) => attributes = attributes.with_window_icon(Some(icon)),
                Err(err) => tracing::warn!("bad window icon: {err}"),
            }
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            use winit::platform::x11::WindowAttributesExtX11;
            let id = self.config.app_id.as_str();
            attributes = WindowAttributesExtWayland::with_name(attributes, id, id);
            attributes = WindowAttributesExtX11::with_name(attributes, id, id);
        }
        #[cfg(target_os = "ios")]
        {
            use winit::platform::ios::{ScreenEdge, ValidOrientations, WindowAttributesExtIOS};
            attributes = attributes.with_valid_orientations(ValidOrientations::Landscape);
            // A swipe from an edge is more likely meant for a fader there.
            attributes = attributes
                .with_prefers_status_bar_hidden(true)
                .with_preferred_screen_edges_deferring_system_gestures(ScreenEdge::ALL);
        }
        if self.config.fullscreen {
            attributes =
                attributes.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        let window = Arc::new(event_loop.create_window(attributes)?);
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
        xdnd::install(&window);
        let gpu = gpu::Gpu::new(event_loop, Arc::clone(&window))?;
        self.window = Some(window);
        self.gpu = Some(gpu);
        Ok(())
    }

    fn send(&mut self, event_loop: &ActiveEventLoop, input: Input) {
        if self.delegate.on_input(input) == Flow::Exit {
            event_loop.exit();
        }
    }

    /// Pass on files dragged over the window or dropped on it.
    fn send_files(&mut self, event_loop: &ActiveEventLoop) {
        if !self.dropped.is_empty() {
            let paths = std::mem::take(&mut self.dropped);
            let at = self.files_at();
            self.hovered.clear();
            self.hover_at = None;
            self.send(event_loop, Input::FilesDropped { paths, at });
        } else if !self.hovered.is_empty() {
            let at = self.files_at();
            if self.hover_at != Some(at) {
                self.hover_at = Some(at);
                let paths = self.hovered.clone();
                self.send(event_loop, Input::FileHover { paths, at });
            }
        }
    }

    /// Where files being dragged are, if the system says.
    fn files_at(&self) -> Option<(f32, f32)> {
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
        {
            xdnd::position(self.window.as_ref()?)
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd")))]
        {
            None
        }
    }

    /// Show the on-screen keyboard while there's text to type, where there is one.
    fn show_keyboard(&mut self, event_loop: &ActiveEventLoop) {
        let up = dj_platform::keyboard_height() > 0.0;
        if self.keyboard && self.keyboard_seen && !up {
            // Put away with its own key: done typing, or it couldn't be had back.
            self.keyboard_seen = false;
            let key = Key::Enter;
            self.send(event_loop, Input::KeyDown { key, repeat: false });
            self.send(event_loop, Input::KeyUp { key });
        }
        let wanted = self.delegate.wants_text();
        if cfg!(any(target_os = "ios", target_os = "android")) && wanted != self.keyboard {
            self.keyboard = wanted;
            if let Some(window) = &self.window {
                window.set_ime_allowed(wanted);
            }
        }
        self.keyboard_seen = self.keyboard && up;
    }

    fn tick(&mut self) {
        self.last_tick = Instant::now();
        self.delegate.tick();
    }

    /// Back on screen: get the window's surface again if it was taken away.
    fn resume(&mut self, event_loop: &ActiveEventLoop, window: &Arc<Window>) -> anyhow::Result<()> {
        let resumed = match self.gpu.as_mut() {
            Some(gpu) => gpu.resume(window),
            None => Err(anyhow::anyhow!("no GPU")),
        };
        if let Err(err) = resumed {
            tracing::warn!("starting the GPU again: {err:#}");
            // The old one goes first: a window has one surface at a time.
            self.gpu = None;
            self.gpu = Some(gpu::Gpu::new(event_loop, Arc::clone(window))?);
        }
        Ok(())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, err: anyhow::Error) {
        tracing::error!("UI error: {err:#}");
        self.error = Some(err);
        event_loop.exit();
    }
}

impl<D: Delegate> ApplicationHandler for App<D> {
    // Not after `run_app`: on macOS quitting from the menu never returns from it.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if self.error.is_none() {
            self.delegate.on_exit();
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let result = match self.window.clone() {
            Some(window) => self.resume(event_loop, &window),
            None => self.create_window(event_loop),
        };
        dj_platform::set_background(false);
        match result {
            Ok(()) => {
                self.hidden = false;
                self.retry_at = None;
                self.failed_frames = 0;
            }
            Err(err) => self.fail(event_loop, err),
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        // Before it goes to the background, if it does.
        dj_platform::set_background(true);
        self.delegate.on_suspend();
        // Android takes the window's surface away. On iOS this only means the app isn't
        // in front (a call, Control Centre): it stays on screen until it's occluded.
        if cfg!(not(target_os = "ios")) {
            self.hidden = true;
            if let Some(gpu) = self.gpu.as_mut() {
                gpu.suspend();
            }
        }
    }

    fn memory_warning(&mut self, _event_loop: &ActiveEventLoop) {
        tracing::warn!("the system is short of memory");
        self.delegate.on_memory_warning();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(size.width, size.height);
                }
            }
            // In the background, where iOS ends apps that draw. (On desktops an occluded
            // window may still be captured, by streaming software say.)
            #[cfg(target_os = "ios")]
            WindowEvent::Occluded(occluded) => {
                self.hidden = occluded;
                if occluded && !dj_platform::wait_for_gpu_work(GPU_WAIT) {
                    tracing::warn!("still using the graphics card in the background");
                }
            }
            // F11 toggles fullscreen, handled here as it is the window's business.
            WindowEvent::KeyboardInput { event, .. }
                if event.logical_key == WinitKey::Named(NamedKey::F11) =>
            {
                if event.state == ElementState::Pressed && !event.repeat {
                    if let Some(window) = self.window.as_ref() {
                        let fullscreen = match window.fullscreen() {
                            Some(_) => None,
                            None => Some(winit::window::Fullscreen::Borderless(None)),
                        };
                        window.set_fullscreen(fullscreen);
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(input) = translate_key(&event) {
                    if self.delegate.on_input(input) == Flow::Exit {
                        event_loop.exit();
                        return;
                    }
                }
                let typed = match (event.state, &event.text) {
                    (ElementState::Pressed, Some(text)) if !text.chars().any(char::is_control) => {
                        Some(text.to_string())
                    }
                    _ => None,
                };
                if let Some(text) = typed {
                    self.send(event_loop, Input::Text(text));
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = self.insets.inside((position.x as f32, position.y as f32));
                let (x, y) = self.cursor;
                let id = PointerId::Mouse;
                self.send(event_loop, Input::PointerMove { id, x, y });
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let (x, y) = self.cursor;
                let id = PointerId::Mouse;
                let input = match state {
                    ElementState::Pressed => Input::PointerDown { id, x, y },
                    ElementState::Released => Input::PointerUp { id, x, y },
                };
                self.send(event_loop, input);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                let (x, y) = self.cursor;
                self.send(event_loop, Input::SecondaryDown { x, y });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    // Touchpads report pixels; about 40 per notch.
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                let (x, y) = self.cursor;
                self.send(event_loop, Input::Scroll { x, y, lines });
            }
            WindowEvent::Touch(touch) => {
                let at = (touch.location.x as f32, touch.location.y as f32);
                let (x, y) = self.insets.inside(at);
                let id = PointerId::Touch(touch.id);
                let input = match touch.phase {
                    TouchPhase::Started => Input::PointerDown { id, x, y },
                    TouchPhase::Moved => Input::PointerMove { id, x, y },
                    TouchPhase::Ended => Input::PointerUp { id, x, y },
                    TouchPhase::Cancelled => Input::PointerCancel { id },
                };
                self.send(event_loop, input);
            }
            WindowEvent::DroppedFile(path) => {
                self.dropped.push(path);
            }
            WindowEvent::HoveredFile(path) => {
                // Sometimes told twice.
                if !self.hovered.contains(&path) {
                    self.hovered.push(path);
                    self.hover_at = None;
                }
            }
            WindowEvent::HoveredFileCancelled => {
                self.hovered.clear();
                self.hover_at = None;
                self.send(event_loop, Input::FileHoverEnd);
            }
            WindowEvent::RedrawRequested => {
                if self.hidden {
                    return;
                }
                self.tick();
                let Some(gpu) = self.gpu.as_mut() else {
                    return;
                };
                if let Some(window) = &self.window {
                    self.insets = insets::Insets::of(window);
                }
                let (width, height) = self.insets.shrink(gpu.size());
                let scale = self
                    .window
                    .as_ref()
                    .map_or(1.0, |w| w.scale_factor() as f32);
                let mut scene = self.delegate.scene(FrameSize {
                    width,
                    height,
                    scale,
                });
                self.insets.place(&mut scene, width as f32);
                // One bad frame (a surface mid-resize, say) shouldn't end the app; only
                // give up if nothing renders for a while.
                self.retry_at = None;
                match gpu.render(&scene) {
                    Ok(shown) => {
                        self.failed_frames = 0;
                        if !shown {
                            self.retry_at = Some(Instant::now() + FRAME_RETRY);
                        }
                    }
                    Err(err) => {
                        self.retry_at = Some(Instant::now() + FRAME_RETRY);
                        self.failed_frames += 1;
                        if self.failed_frames == 1 {
                            tracing::warn!("frame failed to render: {err:#}");
                        }
                        if self.failed_frames >= MAX_FAILED_FRAMES {
                            self.fail(event_loop, err);
                            return;
                        }
                    }
                }
                if let Some(title) = self.delegate.title() {
                    if title != self.title {
                        if let Some(window) = self.window.as_ref() {
                            window.set_title(&title);
                        }
                        self.title = title;
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.send_files(event_loop);
        self.show_keyboard(event_loop);
        // Frames tick too, so this is for when there are none.
        if self.window.is_some() && self.last_tick.elapsed() >= TICK {
            self.tick();
        }
        let wait = match (self.hidden, self.retry_at) {
            (true, _) => Some(self.last_tick + TICK),
            (false, Some(at)) if at > Instant::now() => Some(at),
            (false, _) => None,
        };
        #[cfg(target_os = "ios")]
        let wait = {
            if let (None, Some(window)) = (wait, self.window.as_ref()) {
                window.request_redraw();
            }
            wait.or(Some(Instant::now() + PASS))
        };
        match (wait, self.window.as_ref()) {
            (Some(at), _) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            (None, Some(window)) => {
                event_loop.set_control_flow(ControlFlow::Poll);
                window.request_redraw();
            }
            (None, None) => {}
        }
    }
}

fn translate_key(event: &KeyEvent) -> Option<Input> {
    let key = match &event.logical_key {
        WinitKey::Named(NamedKey::Space) => Key::Space,
        WinitKey::Named(NamedKey::ArrowUp) => Key::Up,
        WinitKey::Named(NamedKey::ArrowDown) => Key::Down,
        WinitKey::Named(NamedKey::ArrowLeft) => Key::Left,
        WinitKey::Named(NamedKey::ArrowRight) => Key::Right,
        WinitKey::Named(NamedKey::Escape) => Key::Escape,
        WinitKey::Named(NamedKey::Enter) => Key::Enter,
        WinitKey::Named(NamedKey::Tab) => Key::Tab,
        WinitKey::Named(NamedKey::PageUp) => Key::PageUp,
        WinitKey::Named(NamedKey::PageDown) => Key::PageDown,
        WinitKey::Named(NamedKey::Backspace) => Key::Backspace,
        // How iOS's on-screen keyboard says it.
        WinitKey::Character(text) if text == "\n" => Key::Enter,
        WinitKey::Character(text) => Key::Char(text.chars().next()?.to_ascii_lowercase()),
        _ => return None,
    };
    let input = match event.state {
        ElementState::Pressed => Input::KeyDown {
            key,
            repeat: event.repeat,
        },
        ElementState::Released => Input::KeyUp { key },
    };
    Some(input)
}
