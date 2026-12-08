//! 1:1 modular Discord-style out-of-process Windows overlay: a transparent,
//! always-on-top (`HWND_TOPMOST`), anti-cheat-safe window (zero DLL injection)
//! covering the active monitor.
//!
//! - **Locked mode:** pure click-through HUD (`WS_EX_TRANSPARENT |
//!   WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`) rendering only pinned widgets at
//!   their configured locked opacity. Hides cleanly when nothing pinned is
//!   active.
//! - **Unlocked mode (`Shift + \`` / `Shift + \`, or custom shortcut):**
//!   interactive full-monitor edit mode with dark scrim, top-right close `X` +
//!   keybind pill, bottom-center Action Dock (in-call controls or out-of-call
//!   status), and independently draggable, resizable, pinnable widgets (Voice,
//!   Streams, Webcams, Notifications). Re-locks on hotkey, `Esc`, or `X` and
//!   restores focus to the previously active game/window.

use std::time::Duration;

use iced::{
    Alignment, Border, Color, Element, Length, Padding, Point, Size, Task,
    widget::{Space, button, column, container, mouse_area, pin, row, slider, stack, text},
    window,
};
use yapfast_core::{
    application::Action,
    chat::Alert,
    voice::{self, Phase},
    volume::{self, Kind, MAX_PERCENT},
};

use crate::{
    app::{App, Message},
    call::{Event, Focus, stage, voice_ready},
    controls,
    desktop::{MonitorRect, desktop},
    fonts::{BOLD, MEDIUM, SEMIBOLD},
    layout::{
        OverlayDisplayNames, OverlayDisplayUsers, OverlayFpsSource, OverlaySettings,
        OverlayWidgetLayout,
    },
    pictures::Icon,
    style::{faded, hex, rounded},
    widgets::scroll_view,
};

/// Discord's `--green-360` speaking / connected colour (`#23A55A`).
const SPEAKING_GREEN: u32 = 0x23a55a;
/// Discord's `--red-400` danger / LIVE / mute colour (`#F23F42`).
const DISCORD_RED: u32 = 0xf23f42;
/// Discord Blurple accent (`#5865F2`).
const DISCORD_BLURPLE: u32 = 0x5865f2;
/// Discord dark dock background (`#111214`).
const DOCK_BG: u32 = 0x111214;
/// Discord dark name pill / card background (`#1E1F22`).
const PILL_BG: u32 = 0x1e1f22;

const VIDEO_ASPECT: f32 = 9.0 / 16.0;
const RESIZE_EDGE: f32 = 5.0;
const RESIZE_CORNER_SMALL: f32 = 8.0;
const RESIZE_CORNER: f32 = 14.0;
const TOAST_LIFETIME: Duration = Duration::from_secs(6);
const MAX_TOASTS: usize = 3;

/// One of the modular Discord overlay widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WidgetId {
    Voice,
    Streams,
    Webcams,
    Notifications,
    Fps,
}

impl WidgetId {
    pub const ALL: [Self; 5] = [
        Self::Notifications,
        Self::Voice,
        Self::Streams,
        Self::Webcams,
        Self::Fps,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Voice => "VOICE",
            Self::Streams => "STREAMS",
            Self::Webcams => "WEBCAMS",
            Self::Notifications => "NOTIFICATIONS",
            Self::Fps => "FPS",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Voice => Icon::Voice,
            Self::Streams => Icon::ScreenShare,
            Self::Webcams => Icon::Video,
            Self::Notifications => Icon::Bell,
            Self::Fps => Icon::Gamepad,
        }
    }

    fn min_size(self) -> Size {
        match self {
            Self::Voice => Size::new(220.0, 120.0),
            Self::Streams => Size::new(260.0, 180.0),
            Self::Webcams => Size::new(220.0, 160.0),
            Self::Notifications => Size::new(240.0, 84.0),
            Self::Fps => Size::new(204.0, 76.0),
        }
    }

    fn get(self, settings: &OverlaySettings) -> OverlayWidgetLayout {
        match self {
            Self::Voice => settings.voice,
            Self::Streams => settings.streams,
            Self::Webcams => settings.webcams,
            Self::Notifications => settings.notifications,
            Self::Fps => settings.fps,
        }
    }

    fn get_mut(self, settings: &mut OverlaySettings) -> &mut OverlayWidgetLayout {
        match self {
            Self::Voice => &mut settings.voice,
            Self::Streams => &mut settings.streams,
            Self::Webcams => &mut settings.webcams,
            Self::Notifications => &mut settings.notifications,
            Self::Fps => &mut settings.fps,
        }
    }
}

/// Edge or corner grabbed while resizing a widget in unlocked mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Active pointer drag or resize operation on a widget.
#[derive(Clone, Copy, Debug)]
enum DragOp {
    Move {
        widget: WidgetId,
        start_cursor: Point,
        start_x: f32,
        start_y: f32,
    },
    Resize {
        widget: WidgetId,
        edge: ResizeEdge,
        start_cursor: Point,
        start: OverlayWidgetLayout,
    },
}

/// One transient notification toast shown in the overlay Notifications widget.
#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub call: bool,
    pub mention: bool,
}

/// Events handled by the modular overlay.
#[derive(Clone, Debug)]
pub enum OverlayEvent {
    /// Lock the overlay (top-right X or hotkey while unlocked).
    Lock,
    /// Escape pressed on window `id`: locks the overlay if `id` is the overlay.
    EscapePressed(window::Id),
    /// Open Yapfast's main window (and optionally Settings → Overlay).
    OpenApp { settings: bool },
    /// Toggle screen sharing from the Action Dock.
    ShareToggle,
    /// Pointer moved inside window `id` while overlay is unlocked.
    CursorMoved(window::Id, Point),
    /// Left mouse button released on window `id` (commits move/resize).
    PointerReleased(window::Id),
    /// Start dragging a widget by its header bar.
    StartMove(WidgetId),
    /// Start resizing a widget from an edge or corner grip.
    StartResize(WidgetId, ResizeEdge),
    /// Toggle whether a widget remains visible when locked.
    ToggleWidgetPin(WidgetId),
    /// Update a widget's locked-mode opacity (10..=100, committed).
    WidgetOpacity(WidgetId, u8, bool),
    /// Toggle compact frametime (ms) display on the FPS widget.
    ToggleFpsFrametime,
    /// Periodic refresh tick for live FPS readout.
    FpsTick,
    /// Expand or collapse a participant's quick volume/mute controls while unlocked.
    SelectParticipant(Option<String>),
    /// Adjust a participant's voice volume (person key, 0..=200, committed).
    UserVolume(String, u32, bool),
    /// Toggle local mute on a participant (person key).
    ToggleLocalMute(String),
    /// Hover state for a stream tile (reveals stream controls while unlocked).
    HoverStream(Option<String>),
    /// Stop watching a stream and unpin it from the Streams widget.
    StopAndUnpinStream(String),
    /// Dismiss or expire a notification toast.
    DismissToast(u64),
    /// Click on the dark scrim clears open inline controls.
    ScrimPressed,
}

/// Live OS window state while the overlay window is open.
pub struct Window {
    pub id: window::Id,
    pub locked: bool,
    pub monitor: Option<MonitorRect>,
    pub canvas: Size,
    cursor: Point,
    drag: Option<DragOp>,
    selected_user: Option<String>,
    hovered_stream: Option<String>,
}

/// Persistent overlay state held on `Call` across window hides/reopens.
#[derive(Default)]
pub struct State {
    pub window: Option<Window>,
    /// User IDs whose streams are pinned into the Streams widget.
    pub pinned_streams: Vec<String>,
    /// User IDs whose webcams are pinned into the Webcams widget.
    pub pinned_webcams: Vec<String>,
    /// Active notification toasts.
    pub toasts: Vec<Toast>,
    next_toast_id: u64,
}

impl State {
    /// Pixel dimensions used to request camera frames for pinned webcams.
    pub fn webcam_pixels(&self, settings: &OverlaySettings, scale: f32) -> (u32, u32) {
        let count = self.pinned_webcams.len().max(1);
        let avail_w = (settings.webcams.width - 16.0).max(140.0);
        let cols = if count > 1 && avail_w >= 380.0 {
            2.0
        } else {
            1.0
        };
        let tile_w = (avail_w / cols).max(140.0);
        let tile_h = tile_w * VIDEO_ASPECT;
        (
            (tile_w * scale).round().max(2.0) as u32,
            (tile_h * scale).round().max(2.0) as u32,
        )
    }

    /// Whether the overlay window is currently open and unlocked.
    pub fn is_unlocked(&self) -> bool {
        self.window.as_ref().is_some_and(|w| !w.locked)
    }
}

/// Whether `id` is the overlay window.
pub fn find(app: &App, id: window::Id) -> bool {
    app.call.overlay.window.as_ref().is_some_and(|w| w.id == id)
}

/// Whether the overlay window is currently open and unlocked (used for Esc and
/// pointer drag subscriptions).
pub fn is_unlocked(app: &App) -> bool {
    app.call.overlay.is_unlocked()
}

/// Whether the FPS widget is currently visible in the open overlay window
/// (used to drive a lightweight 500ms refresh tick).
pub fn fps_visible(app: &App) -> bool {
    let Some(win) = app.call.overlay.window.as_ref() else {
        return false;
    };
    !win.locked || app.layout.overlay.fps.pinned
}

/// Ensures the out-of-process ETW FPS session runs only while needed.
fn sync_fps_monitor(app: &App) {
    let cfg = &app.layout.overlay;
    let needed = cfg.enabled
        && cfg.fps_source == OverlayFpsSource::GameEtw
        && (cfg.fps.pinned || app.call.overlay.is_unlocked());
    if needed {
        yapfast_core::fps::start();
    } else {
        yapfast_core::fps::stop();
    }
}

/// Whether any pinned widget currently has active content to display while
/// locked.
fn has_locked_content(app: &App) -> bool {
    let cfg = &app.layout.overlay;
    if !cfg.enabled {
        return false;
    }
    let voice_active = app.client.state().voice.active();
    let voice_shown = cfg.voice.pinned && voice_active;
    let streams_shown =
        cfg.streams.pinned && voice_active && !app.call.overlay.pinned_streams.is_empty();
    let webcams_shown =
        cfg.webcams.pinned && voice_active && !app.call.overlay.pinned_webcams.is_empty();
    let toasts_shown = cfg.notifications.pinned && !app.call.overlay.toasts.is_empty();
    let fps_shown = cfg.fps.pinned;
    voice_shown || streams_shown || webcams_shown || toasts_shown || fps_shown
}

/// Opens the overlay window spanning the active monitor in the requested
/// `locked` state.
fn open(app: &mut App, locked: bool) -> Task<Message> {
    if !app.layout.overlay.enabled {
        return Task::none();
    }
    if let Some(existing) = app.call.overlay.window.as_ref() {
        return if existing.locked == locked {
            Task::none()
        } else {
            set_locked(app, locked)
        };
    }
    let monitor = desktop().active_monitor();
    let (pos, size) = match monitor {
        Some(m) => {
            let scale = m.scale.max(0.5);
            (
                Point::new(m.x as f32 / scale, m.y as f32 / scale),
                Size::new(m.width as f32 / scale, m.height as f32 / scale),
            )
        }
        None => (Point::ORIGIN, Size::new(1920.0, 1080.0)),
    };
    #[cfg(windows)]
    let platform_specific = window::settings::PlatformSpecific {
        drag_and_drop: false,
        skip_taskbar: true,
        undecorated_shadow: false,
        ..Default::default()
    };
    #[cfg(not(windows))]
    let platform_specific = window::settings::PlatformSpecific::default();

    let (id, opened) = window::open(window::Settings {
        size,
        position: window::Position::Specific(pos),
        decorations: false,
        transparent: true,
        resizable: false,
        level: window::Level::AlwaysOnTop,
        exit_on_close_request: false,
        platform_specific,
        ..window::Settings::default()
    });
    app.call.overlay.window = Some(Window {
        id,
        locked,
        monitor,
        canvas: size,
        cursor: Point::ORIGIN,
        drag: None,
        selected_user: None,
        hovered_stream: None,
    });
    opened.map(|id| Message::Shell(crate::shell::Event::Opened(id)))
}

/// Applies Win32 topmost, layered, click-through/interactive, and active
/// monitor bounds to the overlay window.
fn apply_window_mode(id: window::Id, locked: bool, monitor: Option<MonitorRect>) -> Task<Message> {
    let rect = monitor.map(|m| [m.x, m.y, m.width, m.height]);
    let win32 = window::run(id, move |w| {
        desktop().configure_overlay_window(w, locked, rect);
    })
    .discard();
    let passthrough = if locked {
        window::enable_mouse_passthrough(id)
    } else {
        window::disable_mouse_passthrough(id)
    };
    if locked {
        Task::batch([passthrough, win32])
    } else {
        Task::batch([passthrough, win32, window::gain_focus(id)])
    }
}

/// Called once the OS overlay window is created.
pub fn on_opened(app: &App, id: window::Id) -> Task<Message> {
    let Some(win) = app.call.overlay.window.as_ref().filter(|w| w.id == id) else {
        return Task::none();
    };
    desktop().refresh_raw_input();
    apply_window_mode(id, win.locked, win.monitor)
}

/// Toggles the master `overlay.enabled` flag (from the call controls button).
pub fn toggle(app: &mut App) -> Task<Message> {
    let next = !app.layout.overlay.enabled;
    app.layout.overlay.enabled = next;
    persist_settings(app);
    let watch = crate::keybinds::watch_keybinds(app);
    let synced = sync(app);
    Task::batch([watch, synced])
}

/// Global `Shift + \`` / `Shift + \` (or custom) hotkey handler.
/// Works unconditionally anywhere — in-game, on desktop, over any app,
/// minimized/in tray, and both in and out of a voice call — as long as
/// `overlay.enabled` is true.
pub fn toggle_lock_hotkey(app: &mut App) -> Task<Message> {
    if !app.layout.overlay.enabled {
        return Task::none();
    }
    let currently_unlocked = app.call.overlay.is_unlocked();
    tracing::info!(
        unlocked = currently_unlocked,
        in_call = app.client.state().voice.active(),
        "overlay lock hotkey triggered"
    );
    if currently_unlocked {
        lock(app)
    } else {
        unlock(app)
    }
}

/// Unlocks the overlay on the active monitor (opening it if currently hidden).
pub fn unlock(app: &mut App) -> Task<Message> {
    if !app.layout.overlay.enabled {
        return Task::none();
    }
    // Capture the active game/app HWND before our overlay window activates.
    desktop().capture_overlay_foreground();
    let monitor = desktop().active_monitor();
    if let Some(win) = app.call.overlay.window.as_mut() {
        win.monitor = monitor;
        if let Some(m) = monitor {
            let scale = m.scale.max(0.5);
            win.canvas = Size::new(m.width as f32 / scale, m.height as f32 / scale);
        }
        return set_locked(app, false);
    }
    let opened = open(app, false);
    sync_fps_monitor(app);
    opened
}

/// Re-locks the overlay into click-through HUD mode, or hides it cleanly if no
/// pinned widgets have active content, restoring focus to the previous window.
pub fn lock(app: &mut App) -> Task<Message> {
    let Some(id) = app.call.overlay.window.as_ref().map(|w| w.id) else {
        return Task::none();
    };
    if let Some(win) = app.call.overlay.window.as_mut() {
        win.drag = None;
        win.selected_user = None;
        win.hovered_stream = None;
    }
    if has_locked_content(app) {
        set_locked(app, true)
    } else {
        desktop().restore_overlay_foreground();
        close(app, id)
    }
}

/// Toggles lock/unlock on the overlay.
pub fn toggle_lock(app: &mut App) -> Task<Message> {
    if app.call.overlay.is_unlocked() {
        lock(app)
    } else {
        unlock(app)
    }
}

fn set_locked(app: &mut App, locked: bool) -> Task<Message> {
    let Some(win) = app.call.overlay.window.as_mut() else {
        return Task::none();
    };
    let id = win.id;
    win.locked = locked;
    if locked {
        win.drag = None;
        win.selected_user = None;
        win.hovered_stream = None;
    }
    let monitor = win.monitor;
    sync_fps_monitor(app);
    apply_window_mode(id, locked, monitor)
}

/// Tracks the overlay window's logical size as laid out by iced.
pub fn resized(app: &mut App, id: window::Id, size: Size) {
    let Some(win) = app.call.overlay.window.as_mut().filter(|w| w.id == id) else {
        return;
    };
    if (win.canvas.width - size.width).abs() > 1.0 || (win.canvas.height - size.height).abs() > 1.0
    {
        win.canvas = size;
    }
}

/// Pins or unpins a stream (`Focus::Stream`) or webcam (`Focus::Person`) into
/// its dedicated modular overlay widget. Pinning an unwatched stream starts
/// watching it automatically and ensures the target widget is pinned.
pub fn toggle_pin(app: &mut App, target: Focus) -> Task<Message> {
    match target {
        Focus::Stream(user) => {
            if let Some(idx) = app
                .call
                .overlay
                .pinned_streams
                .iter()
                .position(|u| u == &user)
            {
                app.call.overlay.pinned_streams.remove(idx);
                stage::place_videos(app);
                return Task::none();
            }
            app.call.overlay.pinned_streams.push(user.clone());
            if !app.layout.overlay.streams.pinned {
                app.layout.overlay.streams.pinned = true;
                persist_settings(app);
            }
            let already_watching = app
                .client
                .state()
                .voice
                .watching
                .iter()
                .any(|w| w.user == user);
            if !already_watching {
                app.client.dispatch(Action::WatchAlongside(user));
                return app.sync();
            }
            stage::place_videos(app);
            Task::none()
        }
        Focus::Person(user) => {
            if let Some(idx) = app
                .call
                .overlay
                .pinned_webcams
                .iter()
                .position(|u| u == &user)
            {
                app.call.overlay.pinned_webcams.remove(idx);
            } else {
                app.call.overlay.pinned_webcams.push(user);
                if !app.layout.overlay.webcams.pinned {
                    app.layout.overlay.webcams.pinned = true;
                    persist_settings(app);
                }
            }
            stage::place_videos(app);
            Task::none()
        }
        Focus::OwnScreen => Task::none(),
    }
}

/// Pushes an incoming message or call alert into the overlay's Notifications
/// Toast widget (when overlay and the Notifications widget are enabled).
pub fn push_alert(app: &mut App, alert: &Alert, show_text: bool) -> Task<Message> {
    if !app.layout.overlay.enabled || !app.layout.overlay.notifications.pinned {
        return Task::none();
    }
    app.call.overlay.next_toast_id = app.call.overlay.next_toast_id.wrapping_add(1);
    let id = app.call.overlay.next_toast_id;
    let body = if show_text || alert.call {
        alert.body.clone()
    } else {
        "New message".to_owned()
    };
    app.call.overlay.toasts.push(Toast {
        id,
        title: alert.title.clone(),
        body,
        call: alert.call,
        mention: alert.mention,
    });
    if app.call.overlay.toasts.len() > MAX_TOASTS {
        let excess = app.call.overlay.toasts.len() - MAX_TOASTS;
        app.call.overlay.toasts.drain(0..excess);
    }
    let open_task = if app.call.overlay.window.is_none() {
        open(app, true)
    } else {
        Task::none()
    };
    let expire = crate::after(
        TOAST_LIFETIME,
        Message::Call(Event::Overlay(OverlayEvent::DismissToast(id))),
    );
    Task::batch([open_task, expire])
}

/// Handles modular overlay UI events.
pub fn update(app: &mut App, event: OverlayEvent) -> Task<Message> {
    match event {
        OverlayEvent::Lock => lock(app),
        OverlayEvent::EscapePressed(id) => {
            if find(app, id) && is_unlocked(app) {
                lock(app)
            } else {
                Task::none()
            }
        }
        OverlayEvent::OpenApp { settings } => {
            let re_locked = lock(app);
            let opened = app.open_window();
            let extra = if settings {
                app.open_settings(crate::settings::Section::Overlay)
            } else {
                Task::none()
            };
            Task::batch([re_locked, opened, extra])
        }
        OverlayEvent::ShareToggle => {
            let voice = &app.client.state().voice;
            if voice.sharing.is_some() {
                app.client.dispatch(Action::Voice(voice::Command::StopLive));
                app.sync()
            } else {
                // Screen source picker lives in the main window: re-lock, bring
                // Yapfast forward, and open the Share picker popup.
                let re_locked = lock(app);
                let opened = app.open_window();
                let share = crate::call::popups::open_popup(app, crate::call::Popup::Share);
                Task::batch([re_locked, opened, share])
            }
        }
        OverlayEvent::ScrimPressed => {
            if let Some(win) = app.call.overlay.window.as_mut() {
                win.selected_user = None;
            }
            Task::none()
        }
        OverlayEvent::CursorMoved(id, point) => {
            let Some(win) = app.call.overlay.window.as_mut().filter(|w| w.id == id) else {
                return Task::none();
            };
            win.cursor = point;
            let canvas = win.canvas;
            let Some(drag) = win.drag else {
                return Task::none();
            };
            match drag {
                DragOp::Move {
                    widget,
                    start_cursor,
                    start_x,
                    start_y,
                } => {
                    let layout = widget.get_mut(&mut app.layout.overlay);
                    let max_x = (canvas.width - layout.width).max(0.0);
                    let max_y = (canvas.height - layout.height).max(0.0);
                    layout.x = (start_x + (point.x - start_cursor.x))
                        .clamp(0.0, max_x)
                        .round();
                    layout.y = (start_y + (point.y - start_cursor.y))
                        .clamp(0.0, max_y)
                        .round();
                }
                DragOp::Resize {
                    widget,
                    edge,
                    start_cursor,
                    start,
                } => {
                    let min = widget.min_size();
                    let dx = point.x - start_cursor.x;
                    let dy = point.y - start_cursor.y;
                    let layout = widget.get_mut(&mut app.layout.overlay);
                    let mut x = start.x;
                    let mut y = start.y;
                    let mut w = start.width;
                    let mut h = start.height;

                    if matches!(
                        edge,
                        ResizeEdge::East | ResizeEdge::NorthEast | ResizeEdge::SouthEast
                    ) {
                        w = (start.width + dx).clamp(min.width, (canvas.width - x).max(min.width));
                    }
                    if matches!(
                        edge,
                        ResizeEdge::South | ResizeEdge::SouthEast | ResizeEdge::SouthWest
                    ) {
                        h = (start.height + dy)
                            .clamp(min.height, (canvas.height - y).max(min.height));
                    }
                    if matches!(
                        edge,
                        ResizeEdge::West | ResizeEdge::NorthWest | ResizeEdge::SouthWest
                    ) {
                        let right = start.x + start.width;
                        let new_x = (start.x + dx).clamp(0.0, (right - min.width).max(0.0));
                        x = new_x;
                        w = (right - new_x).max(min.width);
                    }
                    if matches!(
                        edge,
                        ResizeEdge::North | ResizeEdge::NorthEast | ResizeEdge::NorthWest
                    ) {
                        let bottom = start.y + start.height;
                        let new_y = (start.y + dy).clamp(0.0, (bottom - min.height).max(0.0));
                        y = new_y;
                        h = (bottom - new_y).max(min.height);
                    }
                    layout.x = x.round();
                    layout.y = y.round();
                    layout.width = w.round();
                    layout.height = h.round();
                }
            }
            Task::none()
        }
        OverlayEvent::PointerReleased(id) => {
            let had_drag = app
                .call
                .overlay
                .window
                .as_mut()
                .filter(|win| win.id == id)
                .and_then(|win| win.drag.take())
                .is_some();
            if had_drag {
                persist_settings(app);
                stage::place_videos(app);
            }
            Task::none()
        }
        OverlayEvent::StartMove(widget) => {
            let layout = widget.get(&app.layout.overlay);
            if let Some(win) = app.call.overlay.window.as_mut() {
                win.drag = Some(DragOp::Move {
                    widget,
                    start_cursor: win.cursor,
                    start_x: layout.x,
                    start_y: layout.y,
                });
            }
            Task::none()
        }
        OverlayEvent::StartResize(widget, edge) => {
            let start = widget.get(&app.layout.overlay);
            if let Some(win) = app.call.overlay.window.as_mut() {
                win.drag = Some(DragOp::Resize {
                    widget,
                    edge,
                    start_cursor: win.cursor,
                    start,
                });
            }
            Task::none()
        }
        OverlayEvent::ToggleWidgetPin(widget) => {
            let layout = widget.get_mut(&mut app.layout.overlay);
            layout.pinned = !layout.pinned;
            persist_settings(app);
            sync_fps_monitor(app);
            Task::none()
        }
        OverlayEvent::WidgetOpacity(widget, percent, done) => {
            let opacity = (f32::from(percent.clamp(10, 100)) / 100.0).clamp(0.1, 1.0);
            widget.get_mut(&mut app.layout.overlay).opacity = opacity;
            if done {
                persist_settings(app);
            }
            Task::none()
        }
        OverlayEvent::ToggleFpsFrametime => {
            app.layout.overlay.fps_show_frametime = !app.layout.overlay.fps_show_frametime;
            persist_settings(app);
            Task::none()
        }
        OverlayEvent::FpsTick => Task::none(),
        OverlayEvent::SelectParticipant(user) => {
            if let Some(win) = app.call.overlay.window.as_mut() {
                if win.selected_user == user {
                    win.selected_user = None;
                } else {
                    win.selected_user = user;
                }
            }
            Task::none()
        }
        OverlayEvent::UserVolume(person, value, done) => {
            let value = value.min(u32::from(MAX_PERCENT));
            let default = Kind::Voice.default_gain();
            let gain = if (value as f32 - volume::to_slider(default)).abs() < 1.0 {
                default
            } else {
                volume::from_slider(value as f32)
            };
            volume::set(Kind::Voice, &person, gain);
            if done {
                let kept = &mut app.layout.voice.volumes;
                if gain == default {
                    kept.remove(&person);
                } else {
                    kept.insert(person, gain);
                }
                crate::layout::store(app.client.root(), "volumes", &*kept);
            }
            Task::none()
        }
        OverlayEvent::ToggleLocalMute(person) => {
            let muted = if app.layout.voice.muted_people.remove(&person) {
                false
            } else {
                app.layout.voice.muted_people.insert(person.clone());
                true
            };
            volume::mute(&person, muted);
            crate::layout::store(
                app.client.root(),
                "muted_people",
                &app.layout.voice.muted_people,
            );
            Task::none()
        }
        OverlayEvent::HoverStream(user) => {
            if let Some(win) = app.call.overlay.window.as_mut() {
                win.hovered_stream = user;
            }
            Task::none()
        }
        OverlayEvent::StopAndUnpinStream(user) => {
            app.call.overlay.pinned_streams.retain(|u| u != &user);
            app.client
                .dispatch(Action::Voice(voice::Command::StopWatching(user)));
            app.sync()
        }
        OverlayEvent::DismissToast(id) => {
            app.call.overlay.toasts.retain(|t| t.id != id);
            sync(app)
        }
    }
}

/// Closes the overlay window if `id` matches it.
pub fn close(app: &mut App, id: window::Id) -> Task<Message> {
    if !find(app, id) {
        return Task::none();
    }
    closed(app, id);
    window::close(id)
}

/// Notes that the overlay window has closed.
pub fn closed(app: &mut App, id: window::Id) {
    if find(app, id) {
        app.call.overlay.window = None;
        sync_fps_monitor(app);
        stage::place_videos(app);
    }
}

/// Synchronizes overlay state with voice call & settings:
/// - Prunes ended streams & webcams.
/// - Closes the window if overlay is disabled.
/// - While unlocked, keeps the window open (even out of a call!).
/// - While locked, opens the window when pinned widgets have active content
///   and hides/closes it cleanly when nothing pinned is active.
pub fn sync(app: &mut App) -> Task<Message> {
    let voice = &app.client.state().voice;
    if !voice.active() {
        app.call.overlay.pinned_streams.clear();
        app.call.overlay.pinned_webcams.clear();
    } else {
        app.call.overlay.pinned_streams.retain(|id| {
            voice
                .participants
                .iter()
                .any(|p| &p.id == id && p.streaming && !p.local)
        });
        app.call.overlay.pinned_webcams.retain(|id| {
            voice
                .participants
                .iter()
                .any(|p| &p.id == id && p.video.is_some())
        });
    }

    if !app.layout.overlay.enabled {
        yapfast_core::fps::stop();
        if let Some(id) = app.call.overlay.window.as_ref().map(|w| w.id) {
            return close(app, id);
        }
        return Task::none();
    }

    sync_fps_monitor(app);

    // Never auto-close while the user is actively interacting in unlocked mode.
    if app.call.overlay.is_unlocked() {
        return Task::none();
    }

    let wanted = has_locked_content(app);
    match (app.call.overlay.window.as_ref().map(|w| w.id), wanted) {
        (None, true) => open(app, true),
        (Some(id), false) => close(app, id),
        _ => Task::none(),
    }
}

/// Persists `app.layout.overlay` into `layout.json`.
pub fn persist_settings(app: &App) {
    crate::layout::store(app.client.root(), "overlay", &app.layout.overlay);
}

/// Window title for the overlay.
pub fn title(_app: &App) -> String {
    "Yapfast Overlay".to_owned()
}

fn channel_display(app: &App) -> String {
    let state = app.client.state();
    if !state.voice.name.is_empty() {
        return state.voice.name.clone();
    }
    state
        .voice
        .room
        .as_deref()
        .and_then(|id| state.rooms.iter().find(|r| r.id == id))
        .map_or_else(|| "Voice Call".to_owned(), |r| r.name.clone())
}

/// Scales a color's alpha by `opacity` (in `0.0..=1.0`).
fn with_alpha(color: Color, opacity: f32) -> Color {
    Color {
        a: (color.a * opacity).clamp(0.0, 1.0),
        ..color
    }
}

// ---------------------------------------------------------------------------
// Voice Widget
// ---------------------------------------------------------------------------

fn participant_row<'a>(
    app: &'a App,
    win: &'a Window,
    person: &'a voice::Participant,
    opacity: f32,
) -> Element<'a, Message> {
    let cfg = &app.layout.overlay;
    let unlocked = !win.locked;
    let speaking = stage::speaking(person);
    let avatar_side = cfg.avatar_size.px();
    let outer_side = avatar_side + 4.0;
    let ring_color = if speaking {
        with_alpha(hex(SPEAKING_GREEN), opacity)
    } else {
        with_alpha(Color::from_rgba(0.0, 0.0, 0.0, 0.45), opacity)
    };
    let ring_width = if speaking { 2.5 } else { 1.5 };
    let base_avatar_opacity = if !person.connected {
        0.45
    } else if speaking {
        1.0
    } else {
        0.82
    };
    let uid = person.id.parse::<u64>().ok();
    let synced_dec =
        uid.and_then(yapfast_core::yapfast_discord::collectibles::local_avatar_decoration_for);
    let synced_avatar =
        uid.and_then(yapfast_core::yapfast_discord::collectibles::local_custom_avatar_for);
    let local_dec = synced_dec.as_deref().or_else(|| {
        person
            .local
            .then(|| app.client.state().account_decoration.as_deref())
            .flatten()
    });
    let local_dec = app.client.state().cosmetics.decoration(local_dec);
    let effective_avatar = synced_avatar.as_deref().or(person.avatar.as_deref());
    let play_dec = app.client.state().cosmetics.moving && speaking;
    let avatar = app.ctx().face(
        crate::pictures::Face::new(effective_avatar, &person.user, avatar_side)
            .opacity((base_avatar_opacity * opacity).clamp(0.05, 1.0))
            .decoration(local_dec, play_dec)
            .animate(play_dec),
    );
    let avatar_ring = container(avatar)
        .width(outer_side)
        .height(outer_side)
        .center(outer_side)
        .style(move |_| container::Style {
            background: Some(with_alpha(Color::from_rgba(0.0, 0.0, 0.0, 0.35), opacity).into()),
            border: Border {
                color: ring_color,
                width: ring_width,
                radius: (outer_side / 2.0).into(),
            },
            ..Default::default()
        });

    let show_name = unlocked
        || match cfg.display_names {
            OverlayDisplayNames::Always => true,
            OverlayDisplayNames::OnlyWhileSpeaking => speaking,
            OverlayDisplayNames::Never => false,
        };

    let red = with_alpha(hex(DISCORD_RED), opacity);
    let locally_muted = !person.local && app.layout.voice.muted_people.contains(&person.person);
    let is_muted = person.speaking_blocked || (person.muted && !person.deafened) || locally_muted;

    let mut line = row![avatar_ring].spacing(8).align_y(Alignment::Center);

    if show_name {
        let pill_bg = with_alpha(hex(PILL_BG), if speaking { 0.90 } else { 0.66 } * opacity);
        let name_color = if speaking {
            with_alpha(Color::WHITE, opacity)
        } else {
            with_alpha(
                Color::from_rgba(220.0 / 255.0, 221.0 / 255.0, 222.0 / 255.0, 0.90),
                opacity,
            )
        };
        let font_size = if avatar_side <= 26.0 { 12 } else { 14 };
        let mut pill_row = row![
            container(
                text(&person.user)
                    .size(font_size)
                    .font(if speaking { SEMIBOLD } else { MEDIUM })
                    .color(name_color)
                    .wrapping(text::Wrapping::None)
            )
            .max_width(140.0)
            .clip(true),
        ]
        .spacing(5)
        .align_y(Alignment::Center);

        if person.streaming {
            pill_row = pill_row.push(
                container(
                    text("LIVE")
                        .size(9)
                        .font(BOLD)
                        .color(with_alpha(Color::WHITE, opacity)),
                )
                .padding([1, 5])
                .style(move |_| rounded(red, 3)),
            );
        }
        if is_muted {
            pill_row = pill_row.push(app.look().glyph(Icon::MicOff, 13, red));
        }
        if person.deafened {
            pill_row = pill_row.push(app.look().glyph(Icon::HeadphoneOff, 13, red));
        }

        let name_pill = container(pill_row)
            .padding([3, 8])
            .height(if avatar_side <= 26.0 { 22 } else { 26 })
            .align_y(Alignment::Center)
            .style(move |_| rounded(pill_bg, 4));
        line = line.push(name_pill);
    }

    if !unlocked {
        return line.into();
    }

    let theme = &app.theme;
    let pin_btn = |icon: Icon, label: &'static str, pinned: bool, target: Focus| {
        let bg = if pinned {
            faded(hex(SPEAKING_GREEN), 0.36)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.10)
        };
        let hover = if pinned {
            faded(hex(SPEAKING_GREEN), 0.52)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.22)
        };
        let btn = button(app.look().glyph(icon, 13, Color::WHITE).boxed(24))
            .padding(0)
            .width(24)
            .height(24)
            .on_press(Message::Call(Event::OverlayPin(target)))
            .style(controls::lit_style(Some(bg), hover, 12.0));
        iced::widget::tooltip(
            btn,
            controls::tip(theme, label),
            iced::widget::tooltip::Position::Top,
        )
        .gap(4)
    };

    line = line.push(Space::new().width(Length::Fill));

    if person.streaming && !person.local {
        let pinned = app.call.overlay.pinned_streams.contains(&person.id);
        line = line.push(pin_btn(
            Icon::ScreenShare,
            if pinned {
                "Unpin stream from overlay"
            } else {
                "Pin stream to overlay"
            },
            pinned,
            Focus::Stream(person.id.clone()),
        ));
    }
    if person.video.is_some() {
        let pinned = app.call.overlay.pinned_webcams.contains(&person.id);
        line = line.push(pin_btn(
            Icon::Video,
            if pinned {
                "Unpin webcam from overlay"
            } else {
                "Pin webcam to overlay"
            },
            pinned,
            Focus::Person(person.id.clone()),
        ));
    }

    let selected = !person.local && win.selected_user.as_deref() == Some(person.person.as_str());
    if !person.local {
        let person_key = person.person.clone();
        let vol_btn = button(
            app.look()
                .glyph(
                    if locally_muted {
                        Icon::VolumeOff
                    } else {
                        Icon::Volume
                    },
                    13,
                    if locally_muted {
                        hex(DISCORD_RED)
                    } else {
                        Color::WHITE
                    },
                )
                .boxed(24),
        )
        .padding(0)
        .width(24)
        .height(24)
        .on_press(Message::Call(Event::Overlay(
            OverlayEvent::SelectParticipant(Some(person_key)),
        )))
        .style(controls::lit_style(
            Some(if selected {
                faded(hex(DISCORD_BLURPLE), 0.45)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.10)
            }),
            Color::from_rgba(1.0, 1.0, 1.0, 0.22),
            12.0,
        ));
        line = line.push(vol_btn);
    }

    let header_row: Element<'_, Message> = if !person.local {
        let person_key = person.person.clone();
        mouse_area(line)
            .on_press(Message::Call(Event::Overlay(
                OverlayEvent::SelectParticipant(Some(person_key)),
            )))
            .into()
    } else {
        line.into()
    };

    if !selected {
        return header_row;
    }

    // Inline quick Per-User Volume Slider + Local Mute bar when selected.
    let person_key = person.person.clone();
    let person_key_release = person.person.clone();
    let person_key_mute = person.person.clone();
    let current_vol = volume::to_slider(volume::get(Kind::Voice, &person.person)).round() as u32;

    let mute_btn = button(
        row![
            app.look()
                .glyph(
                    if locally_muted {
                        Icon::VolumeOff
                    } else {
                        Icon::Volume
                    },
                    12,
                    Color::WHITE,
                )
                .boxed(16),
            text(if locally_muted { "Unmute" } else { "Mute" })
                .size(11)
                .font(MEDIUM)
                .color(Color::WHITE),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding([3, 8])
    .on_press(Message::Call(Event::Overlay(
        OverlayEvent::ToggleLocalMute(person_key_mute),
    )))
    .style(controls::lit_style(
        Some(if locally_muted {
            faded(hex(DISCORD_RED), 0.55)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.12)
        }),
        Color::from_rgba(1.0, 1.0, 1.0, 0.24),
        4.0,
    ));

    let vol_slider = slider(0..=u32::from(MAX_PERCENT), current_vol, move |v| {
        Message::Call(Event::Overlay(OverlayEvent::UserVolume(
            person_key.clone(),
            v,
            false,
        )))
    })
    .on_release(Message::Call(Event::Overlay(OverlayEvent::UserVolume(
        person_key_release,
        current_vol,
        true,
    ))))
    .width(Length::Fill);

    let controls_bar = container(
        row![
            mute_btn,
            vol_slider,
            text(format!("{current_vol}%"))
                .size(11)
                .font(MEDIUM)
                .color(Color::from_rgba(0.86, 0.87, 0.89, 0.90))
                .width(34),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 8])
    .width(Length::Fill)
    .style(|_| rounded(Color::from_rgba(0.0, 0.0, 0.0, 0.42), 6));

    column![header_row, controls_bar]
        .spacing(4)
        .width(Length::Fill)
        .into()
}

fn voice_widget_body<'a>(app: &'a App, win: &'a Window, opacity: f32) -> Element<'a, Message> {
    let voice = &app.client.state().voice;
    let unlocked = !win.locked;
    if !voice.active() {
        return container(
            text("Join a voice channel to see participants here.")
                .size(12)
                .color(with_alpha(
                    Color::from_rgba(0.76, 0.78, 0.82, 0.72),
                    opacity,
                )),
        )
        .padding(12)
        .center(Length::Fill)
        .into();
    }

    let filter = app.layout.overlay.display_users;
    let mut list = column![].spacing(6).padding(8);
    let mut shown = 0usize;
    for person in &voice.participants {
        if !unlocked && filter == OverlayDisplayUsers::OnlyWhileSpeaking && !stage::speaking(person)
        {
            continue;
        }
        list = list.push(participant_row(app, win, person, opacity));
        shown += 1;
    }
    if shown == 0 && unlocked {
        list = list.push(text("No participants yet.").size(12).color(with_alpha(
            Color::from_rgba(0.76, 0.78, 0.82, 0.72),
            opacity,
        )));
    }
    if unlocked {
        scroll_view(list)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else if shown == 0 {
        Space::new().into()
    } else {
        list.width(Length::Fill).into()
    }
}

// ---------------------------------------------------------------------------
// Streams Widget
// ---------------------------------------------------------------------------

fn stream_tile<'a>(
    app: &'a App,
    win: &'a Window,
    user: &'a str,
    width: f32,
    height: f32,
    opacity: f32,
) -> Option<Element<'a, Message>> {
    let voice = &app.client.state().voice;
    let person = voice.participants.iter().find(|p| p.id == user)?;
    let content = match voice.watching.iter().find(|w| w.user == user) {
        Some(watching) => stage::frame_with_opacity(app, &stage::stream_key(user), None, opacity)
            .unwrap_or_else(|| {
                container(
                    text(stage::watch_status(watching))
                        .size(12)
                        .color(with_alpha(
                            Color::from_rgba(0.84, 0.86, 0.90, 0.85),
                            opacity,
                        )),
                )
                .center(Length::Fill)
                .into()
            }),
        None => container(text("Connecting...").size(12).color(with_alpha(
            Color::from_rgba(0.84, 0.86, 0.90, 0.85),
            opacity,
        )))
        .center(Length::Fill)
        .into(),
    };

    let red = with_alpha(hex(DISCORD_RED), opacity);
    let live_badge = container(
        text("LIVE")
            .size(10)
            .font(BOLD)
            .color(with_alpha(Color::WHITE, opacity)),
    )
    .padding([2, 6])
    .style(move |_| rounded(red, 4));

    let name_chip = container(
        text(&person.user)
            .size(11)
            .font(BOLD)
            .color(with_alpha(Color::WHITE, opacity))
            .wrapping(text::Wrapping::None),
    )
    .padding([3, 7])
    .style(move |_| rounded(Color::from_rgba(0.0, 0.0, 0.0, 0.70 * opacity), 4));

    let mut layers = stack![
        container(content)
            .width(width)
            .height(height)
            .style(move |_| rounded(with_alpha(Color::BLACK, opacity), 8)),
        container(live_badge)
            .width(width)
            .height(height)
            .padding(6)
            .align_x(Alignment::End)
            .align_y(Alignment::Start),
        container(name_chip)
            .width(width)
            .height(height)
            .padding(6)
            .align_x(Alignment::Start)
            .align_y(Alignment::End),
    ];

    let unlocked = !win.locked;
    let hovered = unlocked && win.hovered_stream.as_deref() == Some(user);

    if hovered {
        let person_key = person.person.clone();
        let person_key_release = person.person.clone();
        let person_key_mute = person.person.clone();
        let vol = volume::to_slider(volume::get(Kind::Stream, &person.person)).round() as u32;
        let stream_muted = vol == 0;

        let mute_btn = button(
            app.look()
                .glyph(
                    if stream_muted {
                        Icon::VolumeOff
                    } else {
                        Icon::Volume
                    },
                    13,
                    Color::WHITE,
                )
                .boxed(24),
        )
        .padding(0)
        .width(24)
        .height(24)
        .on_press(Message::Call(Event::ToggleStreamMute(person_key_mute)))
        .style(controls::lit_style(
            Some(Color::from_rgba(0.0, 0.0, 0.0, 0.55)),
            Color::from_rgba(1.0, 1.0, 1.0, 0.20),
            12.0,
        ));

        let vol_slider = slider(0..=u32::from(MAX_PERCENT), vol, move |v| {
            Message::Call(Event::StreamVolume(person_key.clone(), v, false))
        })
        .on_release(Message::Call(Event::StreamVolume(
            person_key_release,
            vol,
            true,
        )))
        .width(Length::Fill);

        let stop_btn = button(
            app.look()
                .glyph(Icon::CircleStop, 13, Color::WHITE)
                .boxed(24),
        )
        .padding(0)
        .width(24)
        .height(24)
        .on_press(Message::Call(Event::Overlay(
            OverlayEvent::StopAndUnpinStream(user.to_owned()),
        )))
        .style(controls::lit_style(
            Some(faded(hex(DISCORD_RED), 0.72)),
            hex(DISCORD_RED),
            12.0,
        ));

        let unpin_btn = button(app.look().glyph(Icon::PinOff, 13, Color::WHITE).boxed(24))
            .padding(0)
            .width(24)
            .height(24)
            .on_press(Message::Call(Event::OverlayPin(Focus::Stream(
                user.to_owned(),
            ))))
            .style(controls::lit_style(
                Some(Color::from_rgba(0.0, 0.0, 0.0, 0.65)),
                Color::from_rgba(1.0, 1.0, 1.0, 0.25),
                12.0,
            ));

        let hover_bar = container(
            row![mute_btn, vol_slider, stop_btn, unpin_btn]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .width(Length::Fill)
        .style(|_| {
            rounded(
                Color::from_rgba(17.0 / 255.0, 18.0 / 255.0, 20.0 / 255.0, 0.88),
                6,
            )
        });

        layers = layers.push(
            container(hover_bar)
                .width(width)
                .height(height)
                .padding(Padding {
                    top: 6.0,
                    right: 6.0,
                    bottom: 32.0,
                    left: 6.0,
                })
                .align_y(Alignment::End),
        );
    }

    let card = container(layers)
        .width(width)
        .height(height)
        .clip(true)
        .style(move |_| container::Style {
            border: if unlocked {
                Border {
                    color: with_alpha(Color::from_rgba(1.0, 1.0, 1.0, 0.14), opacity),
                    width: 1.0,
                    radius: 8.0.into(),
                }
            } else {
                Border {
                    radius: 8.0.into(),
                    ..Border::default()
                }
            },
            ..Default::default()
        });

    if unlocked {
        let enter_id = user.to_owned();
        Some(
            mouse_area(card)
                .on_enter(Message::Call(Event::Overlay(OverlayEvent::HoverStream(
                    Some(enter_id),
                ))))
                .on_exit(Message::Call(Event::Overlay(OverlayEvent::HoverStream(
                    None,
                ))))
                .into(),
        )
    } else {
        Some(card.into())
    }
}

fn streams_widget_body<'a>(
    app: &'a App,
    win: &'a Window,
    layout: OverlayWidgetLayout,
    opacity: f32,
) -> Element<'a, Message> {
    let streams = &app.call.overlay.pinned_streams;
    let unlocked = !win.locked;
    if streams.is_empty() {
        let voice = &app.client.state().voice;
        let mut empty = column![
            text("No pinned streams")
                .size(13)
                .font(SEMIBOLD)
                .color(Color::from_rgba(0.90, 0.91, 0.93, 0.85)),
            text("Pin any active screen share from Voice or below.")
                .size(11)
                .color(Color::from_rgba(0.72, 0.74, 0.78, 0.72)),
        ]
        .spacing(6)
        .align_x(Alignment::Center);

        if voice.active() {
            let mut quick = row![].spacing(6).align_y(Alignment::Center);
            let mut any = false;
            for p in &voice.participants {
                if p.streaming && !p.local {
                    any = true;
                    quick = quick.push(
                        button(
                            row![
                                app.look().glyph(Icon::ScreenShare, 12, Color::WHITE),
                                text(&p.user).size(11).font(MEDIUM).color(Color::WHITE),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 8])
                        .on_press(Message::Call(Event::OverlayPin(Focus::Stream(
                            p.id.clone(),
                        ))))
                        .style(controls::lit_style(
                            Some(faded(hex(DISCORD_BLURPLE), 0.75)),
                            hex(DISCORD_BLURPLE),
                            5.0,
                        )),
                    );
                }
            }
            if any {
                empty = empty.push(quick);
            }
        }
        return container(empty).padding(12).center(Length::Fill).into();
    }

    let header_h = if unlocked { 36.0 } else { 0.0 };
    let pad = 8.0;
    let gap = 6.0;
    let avail_w = (layout.width - pad * 2.0).max(160.0);
    let avail_h = (layout.height - header_h - pad * 2.0).max(90.0);
    let cols = if streams.len() > 1 && avail_w >= 420.0 {
        2
    } else {
        1
    };
    let rows = streams.len().div_ceil(cols);
    let tile_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let max_tile_h = ((avail_h - gap * (rows as f32 - 1.0)) / rows as f32).floor();
    let tile_h = (tile_w * VIDEO_ASPECT).min(max_tile_h).max(64.0).floor();

    let mut grid = column![].spacing(gap).padding(pad);
    for chunk in streams.chunks(cols) {
        let mut r = row![].spacing(gap).align_y(Alignment::Center);
        for user in chunk {
            if let Some(tile) = stream_tile(app, win, user, tile_w, tile_h, opacity) {
                r = r.push(tile);
            }
        }
        grid = grid.push(r);
    }
    grid.width(Length::Fill).height(Length::Fill).into()
}

// ---------------------------------------------------------------------------
// Webcams Widget
// ---------------------------------------------------------------------------

fn webcam_tile<'a>(
    app: &'a App,
    win: &'a Window,
    user: &'a str,
    width: f32,
    height: f32,
    opacity: f32,
) -> Option<Element<'a, Message>> {
    let voice = &app.client.state().voice;
    let person = voice.participants.iter().find(|p| p.id == user)?;
    let content = stage::frame_with_opacity(app, &person.id, None, opacity).unwrap_or_else(|| {
        container(text("Waiting for camera...").size(12).color(with_alpha(
            Color::from_rgba(0.84, 0.86, 0.90, 0.85),
            opacity,
        )))
        .center(Length::Fill)
        .into()
    });

    let name_chip = container(
        text(&person.user)
            .size(11)
            .font(BOLD)
            .color(with_alpha(Color::WHITE, opacity))
            .wrapping(text::Wrapping::None),
    )
    .padding([3, 7])
    .style(move |_| rounded(Color::from_rgba(0.0, 0.0, 0.0, 0.68 * opacity), 4));

    let mut layers = stack![
        container(content)
            .width(width)
            .height(height)
            .style(move |_| rounded(with_alpha(Color::BLACK, opacity), 8)),
        container(name_chip)
            .width(width)
            .height(height)
            .padding(6)
            .align_x(Alignment::Start)
            .align_y(Alignment::End),
    ];

    if !win.locked {
        let unpin = button(app.look().glyph(Icon::X, 12, Color::WHITE).boxed(22))
            .padding(0)
            .width(22)
            .height(22)
            .on_press(Message::Call(Event::OverlayPin(Focus::Person(
                user.to_owned(),
            ))))
            .style(controls::lit_style(
                Some(Color::from_rgba(0.0, 0.0, 0.0, 0.68)),
                hex(DISCORD_RED),
                11.0,
            ));
        layers = layers.push(
            container(unpin)
                .width(width)
                .height(height)
                .padding(6)
                .align_x(Alignment::End)
                .align_y(Alignment::Start),
        );
    }

    let unlocked = !win.locked;
    Some(
        container(layers)
            .width(width)
            .height(height)
            .clip(true)
            .style(move |_| container::Style {
                border: if unlocked {
                    Border {
                        color: with_alpha(Color::from_rgba(1.0, 1.0, 1.0, 0.14), opacity),
                        width: 1.0,
                        radius: 8.0.into(),
                    }
                } else {
                    Border {
                        radius: 8.0.into(),
                        ..Border::default()
                    }
                },
                ..Default::default()
            })
            .into(),
    )
}

fn webcams_widget_body<'a>(
    app: &'a App,
    win: &'a Window,
    layout: OverlayWidgetLayout,
    opacity: f32,
) -> Element<'a, Message> {
    let cams = &app.call.overlay.pinned_webcams;
    let unlocked = !win.locked;
    if cams.is_empty() {
        let voice = &app.client.state().voice;
        let mut empty = column![
            text("No pinned webcams")
                .size(13)
                .font(SEMIBOLD)
                .color(Color::from_rgba(0.90, 0.91, 0.93, 0.85)),
            text("Pin participant cameras from Voice or below.")
                .size(11)
                .color(Color::from_rgba(0.72, 0.74, 0.78, 0.72)),
        ]
        .spacing(6)
        .align_x(Alignment::Center);

        if voice.active() {
            let mut quick = row![].spacing(6).align_y(Alignment::Center);
            let mut any = false;
            for p in &voice.participants {
                if p.video.is_some() {
                    any = true;
                    quick = quick.push(
                        button(
                            row![
                                app.look().glyph(Icon::Video, 12, Color::WHITE),
                                text(&p.user).size(11).font(MEDIUM).color(Color::WHITE),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 8])
                        .on_press(Message::Call(Event::OverlayPin(Focus::Person(
                            p.id.clone(),
                        ))))
                        .style(controls::lit_style(
                            Some(faded(hex(DISCORD_BLURPLE), 0.75)),
                            hex(DISCORD_BLURPLE),
                            5.0,
                        )),
                    );
                }
            }
            if any {
                empty = empty.push(quick);
            }
        }
        return container(empty).padding(12).center(Length::Fill).into();
    }

    let header_h = if unlocked { 36.0 } else { 0.0 };
    let pad = 8.0;
    let gap = 6.0;
    let avail_w = (layout.width - pad * 2.0).max(140.0);
    let avail_h = (layout.height - header_h - pad * 2.0).max(80.0);
    let cols = if cams.len() > 1 && avail_w >= 360.0 {
        2
    } else {
        1
    };
    let rows = cams.len().div_ceil(cols);
    let tile_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let max_tile_h = ((avail_h - gap * (rows as f32 - 1.0)) / rows as f32).floor();
    let tile_h = (tile_w * VIDEO_ASPECT).min(max_tile_h).max(60.0).floor();

    let mut grid = column![].spacing(gap).padding(pad);
    for chunk in cams.chunks(cols) {
        let mut r = row![].spacing(gap).align_y(Alignment::Center);
        for user in chunk {
            if let Some(tile) = webcam_tile(app, win, user, tile_w, tile_h, opacity) {
                r = r.push(tile);
            }
        }
        grid = grid.push(r);
    }
    grid.width(Length::Fill).height(Length::Fill).into()
}

// ---------------------------------------------------------------------------
// Notifications Toast Widget
// ---------------------------------------------------------------------------

fn notifications_widget_body<'a>(
    app: &'a App,
    win: &'a Window,
    opacity: f32,
) -> Element<'a, Message> {
    let toasts = &app.call.overlay.toasts;
    let unlocked = !win.locked;
    if toasts.is_empty() {
        return container(
            row![
                app.look().glyph(
                    Icon::Bell,
                    16,
                    with_alpha(Color::from_rgba(0.75, 0.78, 0.86, 0.80), opacity)
                ),
                text("Message & call notifications appear here.")
                    .size(12)
                    .color(with_alpha(
                        Color::from_rgba(0.76, 0.78, 0.82, 0.72),
                        opacity,
                    )),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(10)
        .center(Length::Fill)
        .into();
    }

    let mut col = column![].spacing(6).padding(6);
    for toast in toasts.iter().rev() {
        let accent = if toast.call {
            hex(SPEAKING_GREEN)
        } else if toast.mention {
            hex(DISCORD_RED)
        } else {
            hex(DISCORD_BLURPLE)
        };
        let icon = if toast.call { Icon::Phone } else { Icon::Bell };
        let bg = with_alpha(hex(PILL_BG), 0.92 * opacity);
        let border_col = with_alpha(accent, 0.55 * opacity);

        let mut card_row = row![
            container(
                app.look()
                    .glyph(icon, 14, with_alpha(Color::WHITE, opacity))
                    .boxed(26)
            )
            .width(26)
            .height(26)
            .center(26)
            .style(move |_| rounded(with_alpha(accent, 0.85 * opacity), 13)),
            column![
                text(&toast.title)
                    .size(12)
                    .font(BOLD)
                    .color(with_alpha(Color::WHITE, opacity))
                    .wrapping(text::Wrapping::None),
                text(&toast.body)
                    .size(11)
                    .color(with_alpha(
                        Color::from_rgba(0.84, 0.85, 0.88, 0.92),
                        opacity
                    ))
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if unlocked {
            card_row = card_row.push(
                button(app.look().glyph(Icon::X, 11, Color::WHITE).boxed(20))
                    .padding(0)
                    .width(20)
                    .height(20)
                    .on_press(Message::Call(Event::Overlay(OverlayEvent::DismissToast(
                        toast.id,
                    ))))
                    .style(controls::lit_style(
                        None,
                        Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                        10.0,
                    )),
            );
        }

        col = col.push(
            container(card_row)
                .padding([7, 10])
                .width(Length::Fill)
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(bg.into()),
                    border: Border {
                        color: border_col,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                }),
        );
    }
    col.width(Length::Fill).into()
}

// ---------------------------------------------------------------------------
// FPS Counter Widget (Anti-Cheat Safe Windows ETW + Watched-Stream Mode)
// ---------------------------------------------------------------------------

fn fps_widget_body<'a>(app: &'a App, win: &'a Window, opacity: f32) -> Element<'a, Message> {
    use yapfast_core::fps::{self, Status};

    let cfg = &app.layout.overlay;
    let unlocked = !win.locked;
    let show_ft = cfg.fps_show_frametime;
    let mono = iced::Font::MONOSPACE;

    let (primary, secondary, accent, status_note): (
        String,
        Option<String>,
        Color,
        Option<&'static str>,
    ) = match cfg.fps_source {
        OverlayFpsSource::GameEtw => {
            let m = fps::read();
            match m.status {
                Status::Active => {
                    let rounded = m.fps.round() as u32;
                    let color = if rounded >= 60 {
                        hex(SPEAKING_GREEN)
                    } else if rounded >= 30 {
                        hex(0xf0b232)
                    } else {
                        hex(DISCORD_RED)
                    };
                    let ft = show_ft.then(|| format!("{:.1} ms", m.frametime_ms));
                    (format!("{rounded} FPS"), ft, color, None)
                }
                Status::Waiting => (
                    "-- FPS".to_owned(),
                    show_ft.then(|| "--.- ms".to_owned()),
                    Color::from_rgba(0.84, 0.86, 0.90, 0.90),
                    Some("Waiting for game frames..."),
                ),
                Status::AccessDenied => (
                    "ETW Denied".to_owned(),
                    None,
                    hex(0xf0b232),
                    Some("FPS requires Admin or Performance Log Users"),
                ),
                Status::Unavailable => (
                    "FPS N/A".to_owned(),
                    None,
                    Color::from_rgba(0.74, 0.76, 0.80, 0.85),
                    Some("ETW unavailable on this system"),
                ),
            }
        }
        OverlayFpsSource::WatchedStream => {
            let watched = app
                .client
                .state()
                .voice
                .link
                .as_ref()
                .and_then(|link| link.read().watching);
            match watched {
                Some(stats) if stats.fps > 0 => {
                    let ft = show_ft.then(|| format!("{:.1} ms", 1000.0 / stats.fps as f32));
                    (
                        format!("{} FPS", stats.fps),
                        ft,
                        hex(DISCORD_BLURPLE),
                        Some("Watched stream"),
                    )
                }
                _ => (
                    "-- FPS".to_owned(),
                    show_ft.then(|| "--.- ms".to_owned()),
                    Color::from_rgba(0.84, 0.86, 0.90, 0.90),
                    Some("Not watching a stream"),
                ),
            }
        }
    };

    let mut readout_row = row![
        text(primary)
            .size(18)
            .font(mono)
            .color(with_alpha(accent, opacity))
            .wrapping(text::Wrapping::None),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    if let Some(ft) = secondary {
        readout_row = readout_row.push(
            text(ft)
                .size(12)
                .font(mono)
                .color(with_alpha(
                    Color::from_rgba(0.84, 0.86, 0.90, 0.88),
                    opacity,
                ))
                .wrapping(text::Wrapping::None),
        );
    }

    if unlocked {
        let ft_bg = if show_ft {
            faded(hex(DISCORD_BLURPLE), 0.72)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.10)
        };
        readout_row = readout_row.push(Space::new().width(Length::Fill)).push(
            button(text("ms").size(10).font(mono).color(Color::WHITE))
                .padding([2, 6])
                .on_press(Message::Call(Event::Overlay(
                    OverlayEvent::ToggleFpsFrametime,
                )))
                .style(controls::lit_style(Some(ft_bg), hex(DISCORD_BLURPLE), 4.0)),
        );
    }

    let mut col = column![readout_row].spacing(3);
    if let Some(note) = status_note {
        col = col.push(text(note).size(10).color(with_alpha(
            Color::from_rgba(0.76, 0.78, 0.82, 0.82),
            opacity,
        )));
    }

    if unlocked {
        container(col)
            .padding([6, 10])
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .into()
    } else {
        container(col)
            .padding([6, 10])
            .style(move |_| container::Style {
                background: Some(with_alpha(hex(PILL_BG), 0.88 * opacity).into()),
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..Default::default()
            })
            .into()
    }
}

// ---------------------------------------------------------------------------
// Modular Widget Frame (Unlocked Chrome + Resize Grips / Locked Bare Content)
// ---------------------------------------------------------------------------

fn widget_resize_grips<'a>(widget: WidgetId) -> Element<'a, Message> {
    let edge = |w: Length, h: Length, dir: ResizeEdge, cursor: iced::mouse::Interaction| {
        mouse_area(Space::new().width(w).height(h))
            .on_press(Message::Call(Event::Overlay(OverlayEvent::StartResize(
                widget, dir,
            ))))
            .interaction(cursor)
    };
    let se_grip = mouse_area(
        container(Space::new().width(RESIZE_CORNER).height(RESIZE_CORNER)).style(|_| {
            container::Style {
                background: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.18).into()),
                border: Border {
                    radius: iced::border::Radius {
                        top_left: 6.0,
                        top_right: 0.0,
                        bottom_right: 10.0,
                        bottom_left: 0.0,
                    },
                    ..Border::default()
                },
                ..Default::default()
            }
        }),
    )
    .on_press(Message::Call(Event::Overlay(OverlayEvent::StartResize(
        widget,
        ResizeEdge::SouthEast,
    ))))
    .interaction(iced::mouse::Interaction::ResizingDiagonallyDown);

    stack![
        container(edge(
            Length::Fill,
            Length::Fixed(RESIZE_EDGE),
            ResizeEdge::North,
            iced::mouse::Interaction::ResizingVertically,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::Start),
        container(edge(
            Length::Fill,
            Length::Fixed(RESIZE_EDGE),
            ResizeEdge::South,
            iced::mouse::Interaction::ResizingVertically,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::End),
        container(edge(
            Length::Fixed(RESIZE_EDGE),
            Length::Fill,
            ResizeEdge::West,
            iced::mouse::Interaction::ResizingHorizontally,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Start),
        container(edge(
            Length::Fixed(RESIZE_EDGE),
            Length::Fill,
            ResizeEdge::East,
            iced::mouse::Interaction::ResizingHorizontally,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End),
        container(edge(
            Length::Fixed(RESIZE_CORNER_SMALL),
            Length::Fixed(RESIZE_CORNER_SMALL),
            ResizeEdge::NorthWest,
            iced::mouse::Interaction::ResizingDiagonallyDown,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Start)
        .align_y(Alignment::Start),
        container(edge(
            Length::Fixed(RESIZE_CORNER_SMALL),
            Length::Fixed(RESIZE_CORNER_SMALL),
            ResizeEdge::NorthEast,
            iced::mouse::Interaction::ResizingDiagonallyUp,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::Start),
        container(edge(
            Length::Fixed(RESIZE_CORNER_SMALL),
            Length::Fixed(RESIZE_CORNER_SMALL),
            ResizeEdge::SouthWest,
            iced::mouse::Interaction::ResizingDiagonallyUp,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Start)
        .align_y(Alignment::End),
        container(se_grip)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn widget_box<'a>(app: &'a App, win: &'a Window, widget: WidgetId) -> Option<Element<'a, Message>> {
    let layout = widget.get(&app.layout.overlay);
    let unlocked = !win.locked;

    let opacity = layout.opacity.clamp(0.1, 1.0);

    if !unlocked {
        if !layout.pinned {
            return None;
        }
        let voice_active = app.client.state().voice.active();
        let has_content = match widget {
            WidgetId::Voice => voice_active,
            WidgetId::Streams => voice_active && !app.call.overlay.pinned_streams.is_empty(),
            WidgetId::Webcams => voice_active && !app.call.overlay.pinned_webcams.is_empty(),
            WidgetId::Notifications => !app.call.overlay.toasts.is_empty(),
            WidgetId::Fps => true,
        };
        if !has_content {
            return None;
        }
        let body = match widget {
            WidgetId::Voice => voice_widget_body(app, win, opacity),
            WidgetId::Streams => streams_widget_body(app, win, layout, opacity),
            WidgetId::Webcams => webcams_widget_body(app, win, layout, opacity),
            WidgetId::Notifications => notifications_widget_body(app, win, opacity),
            WidgetId::Fps => fps_widget_body(app, win, opacity),
        };
        return Some(
            container(body)
                .width(layout.width)
                .height(layout.height)
                .clip(true)
                .style(|_| container::Style {
                    background: None,
                    border: Border::default(),
                    ..Default::default()
                })
                .into(),
        );
    }

    // Unlocked edit chrome: translucent card, drag bar, live opacity slider, pin toggle, resize grips.
    let body = match widget {
        WidgetId::Voice => voice_widget_body(app, win, opacity),
        WidgetId::Streams => streams_widget_body(app, win, layout, opacity),
        WidgetId::Webcams => webcams_widget_body(app, win, layout, opacity),
        WidgetId::Notifications => notifications_widget_body(app, win, opacity),
        WidgetId::Fps => fps_widget_body(app, win, opacity),
    };
    let opacity_pct = (opacity * 100.0).round().clamp(10.0, 100.0) as u8;
    let next_toggle_pct = if opacity_pct >= 90 { 50 } else { 100 };

    let drag_title = mouse_area(
        row![
            app.look()
                .glyph(widget.icon(), 13, Color::from_rgba(0.86, 0.88, 0.92, 0.92)),
            text(widget.title())
                .size(11)
                .font(BOLD)
                .color(Color::from_rgba(0.92, 0.93, 0.96, 0.95))
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .on_press(Message::Call(Event::Overlay(OverlayEvent::StartMove(
        widget,
    ))))
    .interaction(iced::mouse::Interaction::Grab);

    let opacity_slider = slider(10..=100, opacity_pct, move |v| {
        Message::Call(Event::Overlay(OverlayEvent::WidgetOpacity(
            widget, v, false,
        )))
    })
    .on_release(Message::Call(Event::Overlay(OverlayEvent::WidgetOpacity(
        widget,
        opacity_pct,
        true,
    ))))
    .width(56);

    let opacity_pill = button(
        text(format!("{opacity_pct}%"))
            .size(10)
            .font(MEDIUM)
            .color(Color::from_rgba(0.86, 0.87, 0.90, 0.90)),
    )
    .padding([2, 5])
    .on_press(Message::Call(Event::Overlay(OverlayEvent::WidgetOpacity(
        widget,
        next_toggle_pct,
        true,
    ))))
    .style(controls::lit_style(
        Some(Color::from_rgba(1.0, 1.0, 1.0, 0.08)),
        Color::from_rgba(1.0, 1.0, 1.0, 0.18),
        4.0,
    ));

    let pin_bg = if layout.pinned {
        faded(hex(DISCORD_BLURPLE), 0.72)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
    };
    let pin_hover = if layout.pinned {
        hex(DISCORD_BLURPLE)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.20)
    };
    let pin_btn = iced::widget::tooltip(
        button(
            app.look()
                .glyph(
                    if layout.pinned {
                        Icon::Pin
                    } else {
                        Icon::PinOff
                    },
                    13,
                    Color::WHITE,
                )
                .boxed(22),
        )
        .padding(0)
        .width(22)
        .height(22)
        .on_press(Message::Call(Event::Overlay(
            OverlayEvent::ToggleWidgetPin(widget),
        )))
        .style(controls::lit_style(Some(pin_bg), pin_hover, 11.0)),
        controls::tip(
            &app.theme,
            if layout.pinned {
                "Pinned — visible when locked (click to unpin)"
            } else {
                "Unpinned — hidden when locked (click to pin)"
            },
        ),
        iced::widget::tooltip::Position::Top,
    )
    .gap(4);

    let header = container(
        row![drag_title, opacity_slider, opacity_pill, pin_btn]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .padding([6, 10])
    .width(Length::Fill)
    .style(|_| container::Style {
        background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.32).into()),
        ..Default::default()
    });

    let divider =
        container(Space::new().width(Length::Fill).height(1)).style(|_| container::Style {
            background: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.08).into()),
            ..Default::default()
        });

    let border_col = if layout.pinned {
        faded(hex(DISCORD_BLURPLE), 0.72)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.16)
    };

    let card = container(
        column![header, divider, body]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(layout.width)
    .height(layout.height)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(faded(hex(DOCK_BG), (0.30 + 0.58 * opacity).clamp(0.32, 0.88)).into()),
        border: Border {
            color: border_col,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    });

    Some(
        stack![card, widget_resize_grips(widget)]
            .width(layout.width)
            .height(layout.height)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Unlocked Chrome: Top-Right Close Control & Bottom-Center Action Dock
// ---------------------------------------------------------------------------

fn top_right_close<'a>(app: &'a App) -> Element<'a, Message> {
    let close_btn = button(app.look().glyph(Icon::X, 18, Color::WHITE).boxed(38))
        .padding(0)
        .width(38)
        .height(38)
        .on_press(Message::Call(Event::Overlay(OverlayEvent::Lock)))
        .style(controls::lit_style(
            Some(faded(hex(DOCK_BG), 0.90)),
            hex(DISCORD_RED),
            19.0,
        ));

    let pill = container(
        text(app.layout.overlay.lock_shortcut_label())
            .size(10)
            .font(BOLD)
            .color(Color::from_rgba(0.88, 0.90, 0.94, 0.92)),
    )
    .padding([3, 8])
    .style(|_| container::Style {
        background: Some(faded(hex(DOCK_BG), 0.88).into()),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            width: 1.0,
            radius: 5.0.into(),
        },
        ..Default::default()
    });

    container(
        column![close_btn, pill]
            .spacing(6)
            .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(20)
    .align_x(Alignment::End)
    .align_y(Alignment::Start)
    .into()
}

fn action_dock<'a>(app: &'a App) -> Element<'a, Message> {
    let theme = &app.theme;
    let voice = &app.client.state().voice;
    let red = hex(DISCORD_RED);
    let green = hex(SPEAKING_GREEN);
    let rest_bg = Color::from_rgba(1.0, 1.0, 1.0, 0.10);
    let hover_bg = Color::from_rgba(1.0, 1.0, 1.0, 0.22);
    let danger_bg = faded(red, 0.36);
    let active_bg = faded(green, 0.34);

    let dock_btn =
        |icon: Icon, label: &'static str, bg: Color, hover: Color, msg: Option<Message>| {
            let btn = button(app.look().glyph(icon, 18, Color::WHITE).boxed(38))
                .padding(0)
                .width(38)
                .height(38)
                .on_press_maybe(msg)
                .style(controls::lit_style(Some(bg), hover, 19.0));
            iced::widget::tooltip(
                btn,
                controls::tip(theme, label),
                iced::widget::tooltip::Position::Top,
            )
            .gap(6)
        };

    let content: Element<'_, Message> = if voice.active() {
        let ready = voice_ready(voice);
        let speaking_blocked = voice.speaking_blocked();
        let mic_off = voice.muted || speaking_blocked;
        let cam_on = voice.camera_phase != voice::CameraPhase::Off;
        let sharing = voice.sharing.is_some();

        let top_row = row![
            dock_btn(
                if mic_off { Icon::MicOff } else { Icon::Mic },
                if mic_off { "Unmute" } else { "Mute" },
                if mic_off { danger_bg } else { rest_bg },
                hover_bg,
                (ready && !speaking_blocked).then_some(Message::Call(Event::Mute)),
            ),
            dock_btn(
                if voice.deafened {
                    Icon::HeadphoneOff
                } else {
                    Icon::Headphones
                },
                if voice.deafened { "Undeafen" } else { "Deafen" },
                if voice.deafened { danger_bg } else { rest_bg },
                hover_bg,
                ready.then_some(Message::Call(Event::Deafen)),
            ),
            dock_btn(
                if cam_on { Icon::Video } else { Icon::VideoOff },
                if cam_on {
                    "Turn Off Camera"
                } else {
                    "Turn On Camera"
                },
                if cam_on { active_bg } else { rest_bg },
                hover_bg,
                ready.then_some(Message::Call(Event::Camera)),
            ),
            dock_btn(
                if sharing {
                    Icon::ScreenShareOff
                } else {
                    Icon::ScreenShare
                },
                if sharing {
                    "Stop Sharing Screen"
                } else {
                    "Share Your Screen"
                },
                if sharing { active_bg } else { rest_bg },
                hover_bg,
                ready.then_some(Message::Call(Event::Overlay(OverlayEvent::ShareToggle))),
            ),
            dock_btn(
                Icon::Settings,
                "Overlay Settings",
                rest_bg,
                hover_bg,
                Some(Message::Call(Event::Overlay(OverlayEvent::OpenApp {
                    settings: true
                }))),
            ),
            dock_btn(
                Icon::PhoneOff,
                "Disconnect",
                red,
                theme.danger_hover,
                (voice.phase != Phase::Leaving).then_some(Message::Call(Event::Leave)),
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let (status_label, dot_color) = match voice.phase {
            Phase::Connected => ("Voice Connected", green),
            Phase::Reconnecting => ("Reconnecting...", hex(0xf0b232)),
            Phase::Disconnected => ("Disconnected", red),
            _ => ("Connecting...", hex(DISCORD_BLURPLE)),
        };
        let sub_line = row![
            container(Space::new().width(8).height(8)).style(move |_| rounded(dot_color, 4)),
            text(status_label).size(11).font(BOLD).color(dot_color),
            text(format!("· {}", channel_display(app)))
                .size(11)
                .font(MEDIUM)
                .color(Color::from_rgba(0.82, 0.84, 0.88, 0.86))
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        column![top_row, sub_line]
            .spacing(8)
            .align_x(Alignment::Center)
            .into()
    } else {
        let open_btn = button(
            row![
                app.look().glyph(Icon::Logo, 14, Color::WHITE),
                text("Open Yapfast")
                    .size(12)
                    .font(SEMIBOLD)
                    .color(Color::WHITE),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 14])
        .on_press(Message::Call(Event::Overlay(OverlayEvent::OpenApp {
            settings: false,
        })))
        .style(controls::lit_style(
            Some(hex(DISCORD_BLURPLE)),
            faded(hex(DISCORD_BLURPLE), 0.85),
            16.0,
        ));

        row![
            container(Space::new().width(8).height(8))
                .style(|_| rounded(Color::from_rgba(0.62, 0.65, 0.70, 0.85), 4)),
            text("Not in a voice call")
                .size(13)
                .font(SEMIBOLD)
                .color(Color::from_rgba(0.88, 0.90, 0.94, 0.90)),
            Space::new().width(6),
            open_btn,
            dock_btn(
                Icon::Settings,
                "Overlay Settings",
                rest_bg,
                hover_bg,
                Some(Message::Call(Event::Overlay(OverlayEvent::OpenApp {
                    settings: true
                }))),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    };

    let pill = container(content)
        .padding([12, 20])
        .style(|_| container::Style {
            background: Some(faded(hex(DOCK_BG), 0.94).into()),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                width: 1.0,
                radius: 24.0.into(),
            },
            ..Default::default()
        });

    container(pill)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            bottom: 28.0,
            ..Padding::ZERO
        })
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .into()
}

// ---------------------------------------------------------------------------
// Root Overlay View
// ---------------------------------------------------------------------------

pub fn view(app: &App, id: window::Id) -> Element<'_, Message> {
    let Some(win) = app.call.overlay.window.as_ref().filter(|w| w.id == id) else {
        return Space::new().into();
    };
    let unlocked = !win.locked;

    let mut layers = stack![];

    if unlocked {
        // Subtle dark scrim catching stray clicks so they never bleed into the game.
        let scrim = mouse_area(
            container(Space::new().width(Length::Fill).height(Length::Fill)).style(|_| {
                container::Style {
                    background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.45).into()),
                    ..Default::default()
                }
            }),
        )
        .on_press(Message::Call(Event::Overlay(OverlayEvent::ScrimPressed)));
        layers = layers.push(scrim);
    } else {
        layers = layers.push(Space::new().width(Length::Fill).height(Length::Fill));
    }

    // Modular widgets positioned independently on the monitor canvas.
    for widget in WidgetId::ALL {
        let rect = widget.get(&app.layout.overlay);
        if let Some(el) = widget_box(app, win, widget) {
            layers = layers.push(pin(el).x(rect.x).y(rect.y));
        }
    }

    if unlocked {
        layers = layers.push(top_right_close(app));
        layers = layers.push(action_dock(app));
    }

    let root = layers.width(Length::Fill).height(Length::Fill);

    iced::widget::sensor(root)
        .on_resize(move |size| Message::Call(Event::OverlayResized(id, size)))
        .into()
}
