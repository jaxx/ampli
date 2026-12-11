//! The native windows: winit event loop, softbuffer surfaces, input mapping, docking and
//! popup menus. The window contents come from the [`Pane`] models.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ampli_skin::{Bitmap, Rect, Skin};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey};
use winit::window::{Icon, Window, WindowAttributes, WindowId, WindowLevel};

use crate::browser_window::BrowserWindow;
use crate::dialog::{PrefsWindow, PromptWindow};
use crate::eq_window::EqWindow;
use crate::lyrics_window::LyricsWindow;
use crate::main_window::MainWindow;
use crate::menu::{Menu, MenuItem};
use crate::playlist_window::PlaylistWindow;
use crate::view::{Action, Key, MenuKind, Pane, Pointer, Preferences, View};
use crate::{dock, system_pointer};
use ampli_vis::{Falloff, VisMode};

/// Time between frames when nothing else happens.
const FRAME: Duration = Duration::from_millis(33);
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// The application behind the UI.
pub trait Controller {
    /// Current state to display. Called once per frame; a good place to poll the player.
    fn view(&mut self) -> View;
    /// A user action that isn't about the windows themselves.
    fn handle(&mut self, action: Action);
    /// Files, folders or playlists dropped on the main window: replace the playlist and play.
    fn open(&mut self, paths: Vec<PathBuf>);
    /// Files dropped on the playlist window: append.
    fn enqueue(&mut self, paths: Vec<PathBuf>);
    /// Items of the application's menus: equalizer presets and the playlist's sort and
    /// remove menus. The UI builds the others.
    fn menu(&mut self, kind: MenuKind) -> Vec<MenuItem>;
    /// Skin files to offer in the skins menu.
    fn skins(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// The main window exists; e.g. to connect system media controls to it.
    fn main_window_created(&mut self, _window: &dyn winit::raw_window_handle::HasWindowHandle) {}
    /// Asks the user for a skin file.
    fn choose_skin(&mut self) -> Option<PathBuf> {
        None
    }
    /// The browser window was shown: a good time to load what it lists.
    fn browser_shown(&mut self) {}
    /// Extra entries for the right-click menu of these browser rows (the source's own
    /// commands).
    /// The lyrics window was shown (`true`) or hidden: lyrics are only looked up while it
    /// is open.
    fn lyrics_shown(&mut self, _open: bool) {}
    /// Commands for the selected browser rows; with no rows, commands for the shown list.
    fn browser_commands(&mut self, _rows: &[usize]) -> Vec<MenuItem> {
        Vec::new()
    }
    /// Whether the application wants to close (checked every frame), e.g. to install an
    /// update.
    fn wants_to_quit(&mut self) -> bool {
        false
    }
    /// Something worth telling the user, e.g. a skin that failed to load.
    fn notify(&mut self, message: String) {
        eprintln!("{message}");
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UiError {
    #[error("windowing error: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),
}

/// Window placement and state that persists between runs. Positions are in physical
/// screen pixels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub main_position: Option<(i32, i32)>,
    pub equalizer_position: Option<(i32, i32)>,
    pub playlist_position: Option<(i32, i32)>,
    pub equalizer_open: bool,
    pub playlist_open: bool,
    pub main_shade: bool,
    pub equalizer_shade: bool,
    pub playlist_shade: bool,
    pub double_size: bool,
    /// Playlist size beyond the minimum, in resize steps.
    pub playlist_size: (i32, i32),
    pub browser_position: Option<(i32, i32)>,
    pub browser_open: bool,
    pub browser_shade: bool,
    /// Browser size beyond the minimum, in resize steps.
    pub browser_size: (i32, i32),
    pub lyrics_position: Option<(i32, i32)>,
    pub lyrics_open: bool,
    pub lyrics_shade: bool,
    /// Lyrics window size beyond the minimum, in resize steps.
    pub lyrics_size: (i32, i32),
    /// The skin in use; `None` is the built-in one.
    pub skin: Option<PathBuf>,
}

/// Opens the windows and runs until the main window is closed. `layout` is updated with
/// the final window placement.
pub fn run<C: Controller>(
    controller: &mut C,
    skin: Skin,
    layout: &mut Layout,
) -> Result<(), UiError> {
    let event_loop = EventLoop::new()?;
    let mut main = MainWindow::new();
    main.shade = layout.main_shade;
    main.double_size = layout.double_size;
    let mut eq = EqWindow::new();
    eq.shade = layout.equalizer_shade;
    let mut pl = PlaylistWindow::new();
    pl.shade = layout.playlist_shade;
    (pl.width_steps, pl.height_steps) = layout.playlist_size;
    let mut browser = BrowserWindow::new();
    browser.shade = layout.browser_shade;
    (browser.width_steps, browser.height_steps) = layout.browser_size;
    let mut lyrics = LyricsWindow::new();
    lyrics.shade = layout.lyrics_shade;
    (lyrics.width_steps, lyrics.height_steps) = layout.lyrics_size;
    let mut app = App {
        controller,
        skin,
        layout,
        main,
        eq,
        pl,
        prefs: PrefsWindow::new(),
        prompt: PromptWindow::new(),
        browser,
        browser_wanted: false,
        lyrics,
        hosts: [None, None, None, None, None, None, None],
        open: [true, false, false, false, false, false, false],
        popup: None,
        cursor: [PhysicalPosition::new(0.0, 0.0); KINDS.len()],
        always_on_top: false,
        modifiers: ModifiersState::empty(),
        dropped: Vec::new(),
        last_frame: Instant::now(),
        next_frame: Instant::now(),
        view: View::default(),
        drag: None,
        last_click: None,
    };
    app.open[Kind::Equalizer as usize] = app.layout.equalizer_open;
    app.open[Kind::Playlist as usize] = app.layout.playlist_open;
    app.open[Kind::Lyrics as usize] = app.layout.lyrics_open;
    // Shown once the controller has something to browse (see `resumed`).
    app.open[Kind::Browser as usize] = false;
    app.browser_wanted = app.layout.browser_open;
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Main = 0,
    Equalizer = 1,
    Playlist = 2,
    Preferences = 3,
    Prompt = 4,
    Browser = 5,
    Lyrics = 6,
}

const KINDS: [Kind; 7] = [
    Kind::Main,
    Kind::Equalizer,
    Kind::Playlist,
    Kind::Preferences,
    Kind::Prompt,
    Kind::Browser,
    Kind::Lyrics,
];

impl Kind {
    /// The classic windows, the browser and the lyrics dock and snap; dialogs float on their
    /// own.
    fn docks(self) -> bool {
        matches!(
            self,
            Kind::Main | Kind::Equalizer | Kind::Playlist | Kind::Browser | Kind::Lyrics
        )
    }

    /// Windows the user resizes by dragging their corner.
    fn resizable(self) -> bool {
        matches!(self, Kind::Playlist | Kind::Browser | Kind::Lyrics)
    }
}

/// A native window with its drawing surface.
struct Host {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    canvas: Bitmap,
}

impl Host {
    fn new(event_loop: &ActiveEventLoop, attributes: WindowAttributes) -> Result<Self, String> {
        let window = Rc::new(
            event_loop
                .create_window(attributes)
                .map_err(|e| e.to_string())?,
        );
        let surface = softbuffer::Context::new(Rc::clone(&window))
            .and_then(|context| softbuffer::Surface::new(&context, Rc::clone(&window)))
            .map_err(|e| e.to_string())?;
        Ok(Host {
            window,
            surface,
            canvas: Bitmap::new(1, 1, 0),
        })
    }

    fn position(&self) -> Option<PhysicalPosition<i32>> {
        self.window.outer_position().ok()
    }

    /// Scales the canvas onto the window surface.
    fn present(&mut self, scale: i32) {
        let (w, h) = (self.canvas.width(), self.canvas.height());
        // Draw at the size the window actually has; it may lag a resize request.
        let size = self.window.inner_size();
        let (Some(pw), Some(ph)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };
        if self.surface.resize(pw, ph).is_err() {
            return;
        }
        let Ok(mut buffer) = self.surface.buffer_mut() else {
            return;
        };
        let needed = (w * scale * h * scale) as usize;
        if buffer.len() >= needed && size.width as i32 == w * scale {
            self.canvas.scale_into(scale, &mut buffer[..needed]);
            buffer[needed..].fill(0);
        } else {
            let mut scaled = vec![0u32; needed];
            self.canvas.scale_into(scale, &mut scaled);
            let (sw, bw) = ((w * scale) as usize, size.width as usize);
            for (y, row) in buffer.chunks_exact_mut(bw).enumerate() {
                let Some(src) = scaled.get(y * sw..(y + 1) * sw) else {
                    row.fill(0);
                    continue;
                };
                let n = bw.min(sw);
                row[..n].copy_from_slice(&src[..n]);
                row[n..].fill(0);
            }
        }
        let _ = buffer.present();
    }
}

struct Popup {
    host: Host,
    menu: Menu,
    /// The window the menu was opened from; window actions apply to it.
    source: Kind,
    cursor: PhysicalPosition<f64>,
}

/// A window move or resize in progress.
struct Drag {
    kind: Kind,
    resize: bool,
    /// Screen position of the pointer when the drag started.
    grab: PhysicalPosition<f64>,
    /// Windows that move, with their starting positions.
    start: Vec<(Kind, PhysicalPosition<i32>)>,
    start_size: (i32, i32),
}

struct App<'a, C> {
    controller: &'a mut C,
    skin: Skin,
    layout: &'a mut Layout,
    main: MainWindow,
    eq: EqWindow,
    pl: PlaylistWindow,
    prefs: PrefsWindow,
    prompt: PromptWindow,
    browser: BrowserWindow,
    /// The browser was open last time: show it once there is something to browse.
    browser_wanted: bool,
    lyrics: LyricsWindow,
    hosts: [Option<Host>; KINDS.len()],
    /// Which windows are shown.
    open: [bool; KINDS.len()],
    popup: Option<Popup>,
    cursor: [PhysicalPosition<f64>; KINDS.len()],
    /// The window level currently applied.
    always_on_top: bool,
    modifiers: ModifiersState,
    dropped: Vec<(Kind, PathBuf)>,
    last_frame: Instant,
    next_frame: Instant,
    view: View,
    drag: Option<Drag>,
    /// Where and when the last press was, for double clicks.
    last_click: Option<(Kind, Instant, (i32, i32))>,
}

impl<C: Controller> App<'_, C> {
    fn pane(&self, kind: Kind) -> &dyn Pane {
        match kind {
            Kind::Main => &self.main,
            Kind::Equalizer => &self.eq,
            Kind::Playlist => &self.pl,
            Kind::Preferences => &self.prefs,
            Kind::Prompt => &self.prompt,
            Kind::Browser => &self.browser,
            Kind::Lyrics => &self.lyrics,
        }
    }

    fn pane_mut(&mut self, kind: Kind) -> &mut dyn Pane {
        match kind {
            Kind::Main => &mut self.main,
            Kind::Equalizer => &mut self.eq,
            Kind::Playlist => &mut self.pl,
            Kind::Preferences => &mut self.prefs,
            Kind::Prompt => &mut self.prompt,
            Kind::Browser => &mut self.browser,
            Kind::Lyrics => &mut self.lyrics,
        }
    }

    /// Full (not windowshaded) size of a resizable window, in skin pixels.
    fn full_size(&self, kind: Kind) -> (i32, i32) {
        match kind {
            Kind::Browser => (self.browser.width(), self.browser.height()),
            Kind::Lyrics => (self.lyrics.width(), self.lyrics.height()),
            _ => (self.pl.width(), self.pl.height()),
        }
    }

    /// Resizes a resizable window to about `w` x `h` skin pixels (it snaps to its steps).
    /// Returns whether the size changed.
    fn resize_pane(&mut self, kind: Kind, w: i32, h: i32) -> bool {
        let before = self.full_size(kind);
        match kind {
            Kind::Browser => self.browser.resize_to(w, h),
            Kind::Lyrics => self.lyrics.resize_to(w, h),
            _ => self.pl.resize_to(w, h),
        }
        self.full_size(kind) != before
    }

    /// Whether the browser has anything to show (it stays hidden otherwise).
    fn can_browse(&self) -> bool {
        !self.view.browser.sources.is_empty()
    }

    fn host(&self, kind: Kind) -> Option<&Host> {
        self.hosts[kind as usize].as_ref()
    }

    fn kind_of(&self, id: WindowId) -> Option<Kind> {
        KINDS
            .into_iter()
            .find(|&k| self.host(k).is_some_and(|h| h.window.id() == id))
    }

    /// Physical pixels per skin pixel.
    fn scale(&self) -> i32 {
        let dpi = self
            .host(Kind::Main)
            .map_or(1.0, |h| h.window.scale_factor());
        let base = (dpi.round() as i32).max(1);
        if self.main.double_size {
            base * 2
        } else {
            base
        }
    }

    fn physical_size(&self, kind: Kind) -> PhysicalSize<u32> {
        let (w, h) = self.pane(kind).size();
        let s = self.scale();
        PhysicalSize::new((w * s) as u32, (h * s) as u32)
    }

    fn resize_window(&self, kind: Kind) {
        if let Some(h) = self.host(kind) {
            let _ = h.window.request_inner_size(self.physical_size(kind));
        }
    }

    /// Screen rectangle of a window as it should be (pane size, not a lagging window size).
    fn rect(&self, kind: Kind) -> Option<Rect> {
        let pos = self.host(kind)?.position()?;
        let size = self.physical_size(kind);
        Some(Rect::new(
            pos.x,
            pos.y,
            size.width as i32,
            size.height as i32,
        ))
    }

    /// Rectangles of the shown windows that dock.
    fn shown_rects(&self) -> Vec<(Kind, Rect)> {
        KINDS
            .into_iter()
            .filter(|&k| k.docks() && self.open[k as usize])
            .filter_map(|k| Some((k, self.rect(k)?)))
            .collect()
    }

    /// Shown windows docked (directly or through others) to `kind`, excluding it.
    fn docked_to(&self, kind: Kind) -> Vec<(Kind, Rect)> {
        let rects = self.shown_rects();
        let Some(root) = rects.iter().position(|&(k, _)| k == kind) else {
            return Vec::new();
        };
        let plain: Vec<Rect> = rects.iter().map(|&(_, r)| r).collect();
        dock::docked_group(&plain, root)
            .into_iter()
            .filter(|&i| i != root)
            .map(|i| rects[i])
            .collect()
    }

    fn move_window(&self, kind: Kind, x: i32, y: i32) {
        if let Some(h) = self.host(kind) {
            h.window.set_outer_position(PhysicalPosition::new(x, y));
        }
    }

    fn screen_cursor(&self, kind: Kind) -> Option<PhysicalPosition<f64>> {
        let pos = self.host(kind)?.position()?;
        let c = self.cursor[kind as usize];
        Some(PhysicalPosition::new(
            f64::from(pos.x) + c.x,
            f64::from(pos.y) + c.y,
        ))
    }

    /// Cursor position in skin pixels.
    fn skin_cursor(&self, kind: Kind) -> (i32, i32) {
        let s = f64::from(self.scale());
        let c = self.cursor[kind as usize];
        ((c.x / s).floor() as i32, (c.y / s).floor() as i32)
    }

    fn pointer(&self, kind: Kind, clicks: u8) -> Pointer {
        let (x, y) = self.skin_cursor(kind);
        Pointer {
            x,
            y,
            clicks,
            ctrl: self.modifiers.control_key(),
            shift: self.modifiers.shift_key(),
        }
    }

    /// Changes a window's size while keeping windows docked below it attached.
    fn resize_keeping_dock(&mut self, kind: Kind, change: impl FnOnce(&mut Self)) {
        let before = self.rect(kind);
        let docked = self.docked_to(kind);
        change(self);
        self.resize_window(kind);
        let (Some(before), Some(after)) = (before, self.rect(kind)) else {
            return;
        };
        let dy = after.h - before.h;
        for (k, r) in docked {
            if dy != 0 && r.y >= before.y + before.h {
                self.move_window(k, r.x, r.y + dy);
            }
        }
    }

    fn toggle_shade(&mut self, kind: Kind) {
        self.resize_keeping_dock(kind, |app| match kind {
            Kind::Main => app.main.shade = !app.main.shade,
            Kind::Equalizer => app.eq.shade = !app.eq.shade,
            Kind::Playlist => app.pl.shade = !app.pl.shade,
            Kind::Browser => app.browser.shade = !app.browser.shade,
            Kind::Lyrics => app.lyrics.shade = !app.lyrics.shade,
            Kind::Preferences | Kind::Prompt => {}
        });
    }

    fn toggle_double_size(&mut self) {
        let old = self.scale();
        let main_rect = self.rect(Kind::Main);
        let docked = self.docked_to(Kind::Main);
        self.main.double_size = !self.main.double_size;
        let new = self.scale();
        for kind in KINDS {
            self.resize_window(kind);
        }
        // Docked windows keep their place relative to the main window.
        if let Some(m) = main_rect {
            for (k, r) in docked {
                let x = m.x + (r.x - m.x) * new / old;
                let y = m.y + (r.y - m.y) * new / old;
                self.move_window(k, x, y);
            }
        }
    }

    fn set_open(&mut self, kind: Kind, open: bool) {
        self.open[kind as usize] = open;
        if let Some(h) = self.host(kind) {
            h.window.set_visible(open);
            if open {
                h.window.focus_window();
            }
        }
    }

    fn start_drag(&mut self, kind: Kind, resize: bool) {
        if resize && !kind.resizable() {
            return;
        }
        let (Some(grab), Some(pos)) = (
            system_pointer::position().or_else(|| self.screen_cursor(kind)),
            self.host(kind).and_then(Host::position),
        ) else {
            // No window positions on this platform (e.g. Wayland): let the system move it.
            if !resize && let Some(h) = self.host(kind) {
                let _ = h.window.drag_window();
            }
            return;
        };
        let mut start = vec![(kind, pos)];
        if kind == Kind::Main && !resize {
            start.extend(
                self.docked_to(kind)
                    .into_iter()
                    .map(|(k, r)| (k, PhysicalPosition::new(r.x, r.y))),
            );
        }
        self.drag = Some(Drag {
            kind,
            resize,
            grab,
            start,
            start_size: self.full_size(kind),
        });
    }

    fn continue_drag(&mut self, kind: Kind) {
        let Some(drag) = &self.drag else {
            return;
        };
        if drag.kind != kind {
            return;
        }
        // The button was let go where this window didn't see it (e.g. over a dialog).
        if system_pointer::left_button_down() == Some(false) {
            self.drag = None;
            return;
        }
        let Some(now) = system_pointer::position().or_else(|| self.screen_cursor(kind)) else {
            return;
        };
        let (dx, dy) = ((now.x - drag.grab.x) as i32, (now.y - drag.grab.y) as i32);
        if drag.resize {
            let s = self.scale();
            let (w, h) = drag.start_size;
            if self.resize_pane(kind, w + dx / s, h + dy / s) {
                self.resize_window(kind);
            }
            return;
        }
        let moving: Vec<Kind> = drag.start.iter().map(|&(k, _)| k).collect();
        let proposed: Vec<(Kind, Rect)> = drag
            .start
            .iter()
            .map(|&(k, p)| {
                let size = self.physical_size(k);
                (
                    k,
                    Rect::new(p.x + dx, p.y + dy, size.width as i32, size.height as i32),
                )
            })
            .collect();
        let others: Vec<Rect> = self
            .shown_rects()
            .into_iter()
            .filter(|(k, _)| !moving.contains(k))
            .map(|(_, r)| r)
            .collect();
        let screen = self
            .host(kind)
            .and_then(|h| h.window.current_monitor())
            .map(|m| {
                let (p, s) = (m.position(), m.size());
                Rect::new(p.x, p.y, s.width as i32, s.height as i32)
            });
        let rects: Vec<Rect> = proposed.iter().map(|&(_, r)| r).collect();
        let (sx, sy) = if self.view.prefs.snap_windows && kind.docks() {
            dock::snap(&rects, &others, screen, dock::SNAP_DISTANCE * self.scale())
        } else {
            (0, 0)
        };
        for (k, r) in proposed {
            self.move_window(k, r.x + sx, r.y + sy);
        }
    }

    /// "Equalizer", "Playlist editor" and, when there is something to browse, "Browser".
    fn window_items(&self) -> Vec<MenuItem> {
        let open = |k: Kind| self.open[k as usize];
        let mut items = vec![
            MenuItem::checked("Equalizer", Action::ToggleEqualizer, open(Kind::Equalizer)),
            MenuItem::checked(
                "Playlist editor",
                Action::TogglePlaylist,
                open(Kind::Playlist),
            ),
        ];
        if self.can_browse() {
            items.push(MenuItem::checked(
                "Browser",
                Action::ToggleBrowser,
                open(Kind::Browser),
            ));
        }
        items.push(MenuItem::checked(
            "Lyrics",
            Action::ToggleLyrics,
            open(Kind::Lyrics),
        ));
        items
    }

    /// The lyrics window's right-click menu.
    fn lyrics_menu(&self) -> Vec<MenuItem> {
        let lyrics = &self.view.lyrics;
        let mut items = Vec::new();
        if lyrics.synced() {
            items.extend([
                MenuItem::new("Show lyrics earlier (-0.1 s)", Action::LyricsOffset(-100)),
                MenuItem::new("Show lyrics later (+0.1 s)", Action::LyricsOffset(100)),
                MenuItem::new("Show lyrics earlier (-1 s)", Action::LyricsOffset(-1000)),
                MenuItem::new("Show lyrics later (+1 s)", Action::LyricsOffset(1000)),
            ]);
            if lyrics.offset_ms != 0 {
                items.push(MenuItem::new("Reset offset", Action::LyricsResetOffset));
            }
            items.push(MenuItem::Separator);
        }
        items.extend([
            MenuItem::new("Search again", Action::LyricsSearchAgain),
            MenuItem::Separator,
            MenuItem::new("Close", Action::ToggleLyrics),
        ]);
        items
    }

    fn options_menu(&self) -> Vec<MenuItem> {
        let mut items = self.window_items();
        items.extend([
            MenuItem::Separator,
            MenuItem::checked(
                "Double size",
                Action::ToggleDoubleSize,
                self.main.double_size,
            ),
            MenuItem::checked(
                "Always on top",
                Action::SetPreferences(Preferences {
                    always_on_top: !self.view.prefs.always_on_top,
                    ..self.view.prefs
                }),
                self.view.prefs.always_on_top,
            ),
            MenuItem::checked("Repeat", Action::ToggleRepeat, self.view.repeat),
            MenuItem::checked("Shuffle", Action::ToggleShuffle, self.view.shuffle),
            MenuItem::Separator,
            MenuItem::new("Cast to >", Action::OpenMenu(MenuKind::Cast)),
            MenuItem::new("Skins >", Action::OpenMenu(MenuKind::Skins)),
            MenuItem::new("Visualizer >", Action::OpenMenu(MenuKind::Visualizer)),
            MenuItem::new("Preferences...", Action::ShowPreferences),
            MenuItem::Separator,
            MenuItem::new("Exit", Action::Close),
        ]);
        items
    }

    /// The right-click menu of every window.
    fn context_menu(&self) -> Vec<MenuItem> {
        let mut items = vec![
            MenuItem::new("Play file...", Action::Eject),
            MenuItem::new(
                "Play internet stream...",
                Action::OpenUrlPrompt { play: true },
            ),
            MenuItem::Separator,
            MenuItem::new("Previous", Action::Previous),
            MenuItem::new("Play", Action::Play),
            MenuItem::new("Pause", Action::Pause),
            MenuItem::new("Stop", Action::Stop),
            MenuItem::new("Next", Action::Next),
            MenuItem::Separator,
        ];
        items.extend(self.window_items());
        items.extend([
            MenuItem::new("Cast to >", Action::OpenMenu(MenuKind::Cast)),
            MenuItem::new("Skins >", Action::OpenMenu(MenuKind::Skins)),
            MenuItem::new("Visualizer >", Action::OpenMenu(MenuKind::Visualizer)),
            MenuItem::new("Options >", Action::OpenMenu(MenuKind::Options)),
            MenuItem::new("Preferences...", Action::ShowPreferences),
            MenuItem::Separator,
            MenuItem::new("Check for updates...", Action::CheckForUpdates),
            MenuItem::new("About ampli...", Action::About),
            MenuItem::new("Exit", Action::Close),
        ]);
        items
    }

    /// The right-click menu of browser results.
    fn browser_items_menu(&mut self) -> Vec<MenuItem> {
        let selection = self.browser.selection(&self.view);
        let commands = self.controller.browser_commands(&selection);
        // Nothing selected: the list's own commands, or the usual menu.
        let Some(&first) = selection.first() else {
            return if commands.is_empty() {
                self.context_menu()
            } else {
                commands
            };
        };
        let browser = &self.view.browser;
        let mut items = Vec::new();
        if selection.len() == 1 && browser.rows.get(first).is_some_and(|r| r.folder) {
            items.push(MenuItem::new("Open", Action::BrowserOpen(first)));
        }
        items.extend([
            MenuItem::new("Play", Action::BrowserPlay(selection.clone())),
            MenuItem::new("Add to playlist", Action::BrowserAdd(selection)),
        ]);
        if !commands.is_empty() {
            items.push(MenuItem::Separator);
            items.extend(commands);
        }
        if browser.can_go_back {
            items.extend([
                MenuItem::Separator,
                MenuItem::new("Back", Action::BrowserBack),
            ]);
        }
        items
    }

    fn visualizer_menu(&self) -> Vec<MenuItem> {
        let prefs = self.view.prefs;
        let vis = prefs.vis;
        let with = |change: &dyn Fn(&mut Preferences)| {
            let mut p = prefs;
            change(&mut p);
            Action::SetPreferences(p)
        };
        let mut items = Vec::new();
        for (label, mode) in [
            ("Spectrum analyzer", VisMode::Spectrum),
            ("Oscilloscope", VisMode::Oscilloscope),
            ("Off", VisMode::Off),
        ] {
            items.push(MenuItem::checked(
                label,
                with(&|p| p.vis.mode = mode),
                vis.mode == mode,
            ));
        }
        items.push(MenuItem::Separator);
        items.push(MenuItem::checked(
            "Thick bars",
            with(&|p| p.vis.thick_bars = !vis.thick_bars),
            vis.thick_bars,
        ));
        items.push(MenuItem::checked(
            "Peaks",
            with(&|p| p.vis.peaks = !vis.peaks),
            vis.peaks,
        ));
        items.push(MenuItem::Separator);
        for (label, falloff) in [
            ("Slow falloff", Falloff::Slow),
            ("Medium falloff", Falloff::Medium),
            ("Fast falloff", Falloff::Fast),
        ] {
            items.push(MenuItem::checked(
                label,
                with(&|p| p.vis.falloff = falloff),
                vis.falloff == falloff,
            ));
        }
        items
    }

    fn skins_menu(&mut self) -> Vec<MenuItem> {
        let current = self.layout.skin.clone();
        let mut skins = self.controller.skins();
        if let Some(path) = &current
            && !skins.contains(path)
        {
            skins.push(path.clone());
        }
        let mut items = vec![MenuItem::checked(
            "ampli (built-in)",
            Action::SelectSkin(None),
            current.is_none(),
        )];
        for path in skins {
            let name = path.file_stem().map_or_else(
                || path.display().to_string(),
                |s| s.to_string_lossy().into(),
            );
            let checked = current.as_ref() == Some(&path);
            items.push(MenuItem::checked(
                name,
                Action::SelectSkin(Some(path)),
                checked,
            ));
        }
        items.extend([
            MenuItem::Separator,
            MenuItem::new("Load skin...", Action::LoadSkin),
            MenuItem::new("Open skins folder", Action::OpenSkinsFolder),
        ]);
        items
    }

    /// The playlist's right-click menu: for the selected entries, or (with none selected, from
    /// below the rows) for the list as a whole.
    fn playlist_items_menu(&self) -> Vec<MenuItem> {
        let selection = self.pl.selection(&self.view.playlist.rows);
        let mut items = match selection.first() {
            Some(&first) => vec![
                MenuItem::new("Play", Action::PlayEntry(first)),
                MenuItem::new("Remove", Action::RemoveEntries(selection.clone())),
                MenuItem::new("Crop", Action::CropEntries(selection.clone())),
                MenuItem::new("File info...", Action::FileInfo(selection)),
                MenuItem::Separator,
            ],
            None => Vec::new(),
        };
        items.extend([
            MenuItem::new("Add files...", Action::AddFiles),
            MenuItem::new("Add folder...", Action::AddFolder),
            MenuItem::new("Add internet stream...", Action::AddUrl),
        ]);
        if !self.view.playlist.rows.is_empty() {
            items.extend([
                MenuItem::Separator,
                MenuItem::new("Clear playlist", Action::ClearPlaylist),
                MenuItem::new("Sort >", Action::OpenMenu(MenuKind::PlaylistSort)),
            ]);
        }
        items
    }

    /// Opens a menu at the pointer, or at `at` (screen pixels) for a menu opened from a menu.
    fn open_menu(
        &mut self,
        kind: MenuRequest,
        at: Option<PhysicalPosition<f64>>,
        event_loop: &ActiveEventLoop,
    ) {
        let MenuRequest(menu_kind, source) = kind;
        let items = match menu_kind {
            MenuKind::Options => self.options_menu(),
            MenuKind::Context => self.context_menu(),
            MenuKind::Visualizer => self.visualizer_menu(),
            MenuKind::Skins => self.skins_menu(),
            MenuKind::PlaylistItems => self.playlist_items_menu(),
            MenuKind::BrowserItems => self.browser_items_menu(),
            MenuKind::Lyrics => self.lyrics_menu(),
            other => self.controller.menu(other),
        };
        if items.is_empty() {
            return;
        }
        let menu = Menu::new(items);
        let Some(at) = at.or_else(|| self.screen_cursor(source)) else {
            return;
        };
        let s = self.scale();
        let (w, h) = menu.size();
        let size = PhysicalSize::new((w * s) as u32, (h * s) as u32);
        // Keep it on the screen.
        let mut x = at.x as i32;
        let mut y = at.y as i32;
        if let Some(m) = self.host(source).and_then(|h| h.window.current_monitor()) {
            let (mp, ms) = (m.position(), m.size());
            x = x.min(mp.x + ms.width as i32 - size.width as i32).max(mp.x);
            y = y
                .min(mp.y + ms.height as i32 - size.height as i32)
                .max(mp.y);
        }
        let attributes = self
            .child_attributes(source)
            .with_title("ampli menu")
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_position(PhysicalPosition::new(x, y))
            .with_inner_size(size);
        match Host::new(event_loop, attributes) {
            Ok(host) => {
                host.window.focus_window();
                self.popup = Some(Popup {
                    host,
                    menu,
                    source,
                    cursor: PhysicalPosition::new(-1.0, -1.0),
                });
            }
            Err(e) => self.controller.notify(format!("cannot open menu: {e}")),
        }
    }

    /// Attributes for windows that belong to the main window (no taskbar entry of their
    /// own; minimized and kept above with it on Windows).
    fn child_attributes(&self, _owner: Kind) -> WindowAttributes {
        let attributes = Window::default_attributes()
            .with_window_icon(window_icon())
            .with_decorations(false)
            .with_resizable(false);
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let hwnd = self
                .host(Kind::Main)
                .and_then(|h| h.window.window_handle().ok())
                .and_then(|handle| match handle.as_raw() {
                    RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                    _ => None,
                });
            if let Some(hwnd) = hwnd {
                return attributes.with_owner_window(hwnd);
            }
            attributes.with_skip_taskbar(true)
        }
        #[cfg(not(windows))]
        attributes
    }

    fn load_skin(&mut self, path: PathBuf) {
        match Skin::load(&path) {
            Ok(skin) => {
                for warning in skin.warnings() {
                    self.controller
                        .notify(format!("skin {}: {warning}", skin.name()));
                }
                self.skin = skin;
                self.layout.skin = Some(path);
            }
            Err(e) => self
                .controller
                .notify(format!("cannot load skin {}: {e}", path.display())),
        }
    }

    fn apply(&mut self, action: Action, source: Kind, event_loop: &ActiveEventLoop) {
        self.apply_at(action, source, None, event_loop);
    }

    /// Like [`App::apply`]; menus open at `at` (screen pixels) if given.
    fn apply_at(
        &mut self,
        action: Action,
        source: Kind,
        at: Option<PhysicalPosition<f64>>,
        event_loop: &ActiveEventLoop,
    ) {
        match action {
            Action::Close => event_loop.exit(),
            Action::Minimize => {
                if let Some(h) = self.host(Kind::Main) {
                    h.window.set_minimized(true);
                }
            }
            Action::ToggleShade => self.toggle_shade(source),
            Action::ToggleDoubleSize => self.toggle_double_size(),
            Action::ToggleEqualizer => {
                let open = !self.open[Kind::Equalizer as usize];
                self.set_open(Kind::Equalizer, open);
            }
            Action::TogglePlaylist => {
                let open = !self.open[Kind::Playlist as usize];
                self.set_open(Kind::Playlist, open);
            }
            Action::ToggleBrowser => {
                let open = !self.open[Kind::Browser as usize] && self.can_browse();
                self.browser_wanted = false;
                self.set_open(Kind::Browser, open);
                if open {
                    self.controller.browser_shown();
                }
            }
            Action::ToggleLyrics => {
                let open = !self.open[Kind::Lyrics as usize];
                self.set_open(Kind::Lyrics, open);
                self.controller.lyrics_shown(open);
            }
            Action::DragWindow => self.start_drag(source, false),
            Action::ResizeWindow => self.start_drag(source, true),
            Action::OpenMenu(kind) => self.open_menu(MenuRequest(kind, source), at, event_loop),
            Action::LoadSkin => {
                if let Some(path) = self.controller.choose_skin() {
                    self.load_skin(path);
                }
            }
            Action::SelectSkin(Some(path)) => self.load_skin(path),
            Action::SelectSkin(None) => {
                self.skin = Skin::builtin();
                self.layout.skin = None;
            }
            Action::AddUrl => self.apply(Action::OpenUrlPrompt { play: false }, source, event_loop),
            Action::OpenUrlPrompt { play } => {
                // Most people copy a station's address from a web page: offer it.
                let clipboard = self
                    .clipboard_text()
                    .filter(|t| {
                        let t = t.trim().to_ascii_lowercase();
                        (t.starts_with("http://") || t.starts_with("https://")) && !t.contains('\n')
                    })
                    .unwrap_or_default();
                self.prompt.open(play, &clipboard);
                self.show_dialog(Kind::Prompt, event_loop);
            }
            Action::ShowPreferences => self.show_dialog(Kind::Preferences, event_loop),
            Action::CloseDialog => {
                if !source.docks() {
                    self.set_open(source, false);
                }
            }
            Action::UrlEntered { url, play } => {
                self.set_open(Kind::Prompt, false);
                self.controller.handle(Action::UrlEntered { url, play });
            }
            Action::SetPreferences(prefs) => {
                self.controller.handle(Action::SetPreferences(prefs));
                // Show the change right away instead of on the next frame.
                self.view = self.controller.view();
                self.apply_window_level();
            }
            other => self.controller.handle(other),
        }
        self.request_redraw();
    }

    fn clipboard_text(&self) -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    /// Shows a dialog window, creating it on first use, centered over the main window.
    fn show_dialog(&mut self, kind: Kind, event_loop: &ActiveEventLoop) {
        if self.host(kind).is_none() {
            let size = self.physical_size(kind);
            let main = self
                .rect(Kind::Main)
                .unwrap_or(Rect::new(100, 100, 275, 116));
            let x = main.x + (main.w - size.width as i32) / 2;
            let y = main.y + (main.h - size.height as i32) / 2;
            let title = match kind {
                Kind::Prompt => "ampli: internet stream",
                _ => "ampli preferences",
            };
            let mut attributes = self
                .child_attributes(Kind::Main)
                .with_title(title)
                .with_position(PhysicalPosition::new(x, y.max(0)))
                .with_inner_size(size);
            if self.always_on_top {
                attributes = attributes.with_window_level(WindowLevel::AlwaysOnTop);
            }
            match Host::new(event_loop, attributes) {
                Ok(host) => self.hosts[kind as usize] = Some(host),
                Err(e) => {
                    self.controller.notify(format!("cannot open window: {e}"));
                    return;
                }
            }
        }
        self.set_open(kind, true);
    }

    /// Keeps the windows' level in line with the "always on top" preference.
    fn apply_window_level(&mut self) {
        let on_top = self.view.prefs.always_on_top;
        if on_top == self.always_on_top {
            return;
        }
        self.always_on_top = on_top;
        let level = if on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
        for host in self.hosts.iter().flatten() {
            host.window.set_window_level(level);
        }
    }

    fn key_action(&mut self, event: &KeyEvent, focused: Kind) -> Option<Action> {
        let key = &event.logical_key;
        let ctrl = self.modifiers.control_key();
        let alt = self.modifiers.alt_key();
        let shift = self.modifiers.shift_key();
        // Text for a text field.
        let takes_text = self.pane(focused).takes_text();
        if takes_text
            && !ctrl
            && !alt
            && let Some(text) = event
                .text
                .as_deref()
                .filter(|t| t.chars().any(|c| !c.is_control()))
        {
            return self.pane_mut(focused).text(text);
        }
        if takes_text
            && ctrl
            && matches!(key, WinitKey::Character(c) if c.eq_ignore_ascii_case("v"))
        {
            let text = self.clipboard_text().unwrap_or_default();
            return self.pane_mut(focused).text(&text);
        }
        // Keys the focused window handles itself.
        let pane_key = match key {
            WinitKey::Named(NamedKey::ArrowUp) => Some(Key::Up),
            WinitKey::Named(NamedKey::ArrowDown) => Some(Key::Down),
            WinitKey::Named(NamedKey::ArrowLeft) => Some(Key::Left),
            WinitKey::Named(NamedKey::ArrowRight) => Some(Key::Right),
            WinitKey::Named(NamedKey::PageUp) => Some(Key::PageUp),
            WinitKey::Named(NamedKey::PageDown) => Some(Key::PageDown),
            WinitKey::Named(NamedKey::Home) => Some(Key::Home),
            WinitKey::Named(NamedKey::End) => Some(Key::End),
            WinitKey::Named(NamedKey::Enter) => Some(Key::Enter),
            WinitKey::Named(NamedKey::Delete) => Some(Key::Delete),
            WinitKey::Named(NamedKey::Backspace) => Some(Key::Backspace),
            WinitKey::Named(NamedKey::Escape) => Some(Key::Escape),
            WinitKey::Character(c) if ctrl && c.eq_ignore_ascii_case("a") => Some(Key::SelectAll),
            _ => None,
        };
        if let Some(k) = pane_key {
            let view = self.view.clone();
            if let Some(result) = self.pane_mut(focused).key(k, shift, &view) {
                return result;
            }
        }
        if focused == Kind::Prompt {
            return None;
        }
        Some(match key {
            WinitKey::Character(c) => match (c.to_ascii_lowercase().as_str(), ctrl, alt) {
                ("z", false, false) => Action::Previous,
                ("x", false, false) => Action::Play,
                ("c", false, false) => Action::Pause,
                ("v", false, false) => Action::Stop,
                ("b", false, false) => Action::Next,
                ("l", false, false) => Action::Eject,
                ("s", false, false) => Action::ToggleShuffle,
                ("r", false, false) => Action::ToggleRepeat,
                ("g", false, true) => Action::ToggleEqualizer,
                ("e", false, true) => Action::TogglePlaylist,
                ("b", false, true) if self.can_browse() => Action::ToggleBrowser,
                ("y", false, true) => Action::ToggleLyrics,
                ("d", true, false) => Action::ToggleDoubleSize,
                ("l", true, false) => Action::OpenUrlPrompt { play: true },
                ("p", true, false) => Action::ShowPreferences,
                ("w", true, false) => Action::ToggleShade,
                _ => return None,
            },
            WinitKey::Named(NamedKey::ArrowLeft) => Action::SeekBy(-5.0),
            WinitKey::Named(NamedKey::ArrowRight) => Action::SeekBy(5.0),
            WinitKey::Named(NamedKey::ArrowUp) => Action::VolumeBy(0.02),
            WinitKey::Named(NamedKey::ArrowDown) => Action::VolumeBy(-0.02),
            // Media keys, while an ampli window has the focus (unless the system media
            // controls already deliver them).
            WinitKey::Named(
                NamedKey::MediaPlayPause
                | NamedKey::MediaPlay
                | NamedKey::MediaPause
                | NamedKey::MediaStop
                | NamedKey::MediaTrackNext
                | NamedKey::MediaTrackPrevious,
            ) if self.view.media_keys_handled => return None,
            WinitKey::Named(NamedKey::MediaPlayPause) => {
                if self.view.transport == crate::Transport::Stopped {
                    Action::Play
                } else {
                    Action::Pause
                }
            }
            WinitKey::Named(NamedKey::MediaPlay) => Action::Play,
            WinitKey::Named(NamedKey::MediaPause) => Action::Pause,
            WinitKey::Named(NamedKey::MediaStop) => Action::Stop,
            WinitKey::Named(NamedKey::MediaTrackNext) => Action::Next,
            WinitKey::Named(NamedKey::MediaTrackPrevious) => Action::Previous,
            _ => return None,
        })
    }

    fn handle_dropped(&mut self) {
        let dropped = std::mem::take(&mut self.dropped);
        let is_skin = |p: &PathBuf| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("wsz") || e.eq_ignore_ascii_case("zip"))
        };
        if let Some((_, path)) = dropped.iter().rev().find(|(_, p)| is_skin(p)) {
            self.load_skin(path.clone());
        }
        let (to_playlist, to_main): (Vec<_>, Vec<_>) = dropped
            .into_iter()
            .filter(|(_, p)| !is_skin(p))
            .partition(|(k, _)| *k == Kind::Playlist);
        if !to_main.is_empty() {
            self.controller
                .open(to_main.into_iter().map(|(_, p)| p).collect());
        }
        if !to_playlist.is_empty() {
            self.controller
                .enqueue(to_playlist.into_iter().map(|(_, p)| p).collect());
        }
    }

    fn request_redraw(&self) {
        for host in KINDS
            .into_iter()
            .filter(|&k| self.open[k as usize])
            .filter_map(|k| self.host(k))
        {
            host.window.request_redraw();
        }
        if let Some(popup) = &self.popup {
            popup.host.window.request_redraw();
        }
    }

    fn redraw(&mut self, kind: Kind) {
        self.main.equalizer_open = self.open[Kind::Equalizer as usize];
        self.main.playlist_open = self.open[Kind::Playlist as usize];
        let scale = self.scale();
        let (w, h) = self.pane(kind).size();
        let Some(mut host) = self.hosts[kind as usize].take() else {
            return;
        };
        if host.canvas.width() != w || host.canvas.height() != h {
            host.canvas = Bitmap::new(w, h, 0);
        }
        self.pane(kind)
            .render(&self.skin, &self.view, &mut host.canvas);
        host.present(scale);
        self.hosts[kind as usize] = Some(host);
    }

    fn redraw_popup(&mut self) {
        let scale = self.scale();
        let Some(popup) = &mut self.popup else {
            return;
        };
        let (w, h) = popup.menu.size();
        if popup.host.canvas.width() != w || popup.host.canvas.height() != h {
            popup.host.canvas = Bitmap::new(w, h, 0);
        }
        popup.menu.render(&self.skin, &mut popup.host.canvas);
        popup.host.present(scale);
    }

    fn popup_event(&mut self, event: WindowEvent, event_loop: &ActiveEventLoop) {
        let scale = f64::from(self.scale());
        let Some(popup) = &mut self.popup else {
            return;
        };
        match event {
            WindowEvent::RedrawRequested => self.redraw_popup(),
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => self.popup = None,
            WindowEvent::KeyboardInput { event, .. }
                if event.logical_key == WinitKey::Named(NamedKey::Escape) =>
            {
                self.popup = None;
            }
            WindowEvent::CursorMoved { position, .. } => {
                popup.cursor = position;
                popup
                    .menu
                    .hover((position.x / scale) as i32, (position.y / scale) as i32);
                popup.host.window.request_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let (x, y) = (
                    (popup.cursor.x / scale) as i32,
                    (popup.cursor.y / scale) as i32,
                );
                if let Some(action) = popup.menu.choose(x, y) {
                    let source = popup.source;
                    // A menu chosen from a menu opens where the click was.
                    let at = popup.host.position().map(|p| {
                        PhysicalPosition::new(
                            f64::from(p.x) + popup.cursor.x,
                            f64::from(p.y) + popup.cursor.y,
                        )
                    });
                    self.popup = None;
                    self.apply_at(action, source, at, event_loop);
                }
            }
            _ => {}
        }
    }

    fn create_windows(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        // Windows saved off every screen (a screen since unplugged, or a position that went
        // wrong) come back: the main window to the primary screen, the others with it.
        let screens: Vec<Rect> = event_loop
            .primary_monitor()
            .into_iter()
            .chain(event_loop.available_monitors())
            .map(|m| {
                let (p, s) = (m.position(), m.size());
                Rect::new(p.x, p.y, s.width as i32, s.height as i32)
            })
            .collect();
        if let Some((x, y)) = self.layout.main_position {
            let size = self.physical_size(Kind::Main);
            let rect = Rect::new(x, y, size.width as i32, size.height as i32);
            if let Some((nx, ny)) = dock::back_on_screen(rect, &screens) {
                let (dx, dy) = (nx - x, ny - y);
                let layout = &mut *self.layout;
                layout.main_position = Some((nx, ny));
                for p in [
                    &mut layout.equalizer_position,
                    &mut layout.playlist_position,
                    &mut layout.browser_position,
                    &mut layout.lyrics_position,
                ] {
                    *p = p.map(|(x, y)| (x + dx, y + dy));
                }
            }
        }
        let main_attributes = Window::default_attributes()
            .with_title("ampli")
            .with_window_icon(window_icon())
            .with_decorations(false)
            .with_resizable(false)
            .with_inner_size(self.physical_size(Kind::Main));
        let main_attributes = match self.layout.main_position {
            Some((x, y)) => main_attributes.with_position(PhysicalPosition::new(x, y)),
            None => main_attributes,
        };
        self.hosts[0] = Some(Host::new(event_loop, main_attributes)?);
        if let Some(host) = self.host(Kind::Main) {
            let window = Rc::clone(&host.window);
            self.controller.main_window_created(window.as_ref());
        }
        // The DPI scale is only known now.
        self.resize_window(Kind::Main);
        let main_pos = self
            .host(Kind::Main)
            .and_then(Host::position)
            .unwrap_or(PhysicalPosition::new(100, 100));
        let main_size = self.physical_size(Kind::Main);
        let (main_w, main_h) = (main_size.width as i32, main_size.height as i32);
        let eq_h = self.physical_size(Kind::Equalizer).height as i32;
        for (kind, saved, default, title) in [
            (
                Kind::Equalizer,
                self.layout.equalizer_position,
                (main_pos.x, main_pos.y + main_h),
                "ampli equalizer",
            ),
            (
                Kind::Playlist,
                self.layout.playlist_position,
                (main_pos.x, main_pos.y + main_h + eq_h),
                "ampli playlist",
            ),
            // Right of the main window.
            (
                Kind::Browser,
                self.layout.browser_position,
                (main_pos.x + main_w, main_pos.y),
                "ampli browser",
            ),
            // Right of the playlist, below the browser.
            (
                Kind::Lyrics,
                self.layout.lyrics_position,
                (main_pos.x + main_w, main_pos.y + main_h + eq_h),
                "ampli lyrics",
            ),
        ] {
            let size = self.physical_size(kind);
            let (x, y) = saved
                .filter(|&(x, y)| {
                    let rect = Rect::new(x, y, size.width as i32, size.height as i32);
                    screens.is_empty() || dock::reachable(rect, &screens)
                })
                .unwrap_or(default);
            let attributes = self
                .child_attributes(Kind::Main)
                .with_title(title)
                .with_visible(self.open[kind as usize])
                .with_position(PhysicalPosition::new(x, y))
                .with_inner_size(self.physical_size(kind));
            self.hosts[kind as usize] = Some(Host::new(event_loop, attributes)?);
        }
        Ok(())
    }

    fn save_layout(&mut self) {
        // A minimized window reports a position far off screen (-32000 on Windows): keep the
        // positions from before.
        let minimized = self
            .host(Kind::Main)
            .and_then(|h| h.window.is_minimized())
            .unwrap_or(false);
        let position = |k: Kind| {
            self.host(k)
                .filter(|_| !minimized)
                .and_then(Host::position)
                .map(|p| (p.x, p.y))
        };
        let (main, eq, pl, browser) = (
            position(Kind::Main),
            position(Kind::Equalizer),
            position(Kind::Playlist),
            position(Kind::Browser),
        );
        let lyrics = position(Kind::Lyrics);
        let layout = &mut *self.layout;
        layout.lyrics_position = lyrics.or(layout.lyrics_position);
        layout.main_position = main.or(layout.main_position);
        layout.equalizer_position = eq.or(layout.equalizer_position);
        layout.playlist_position = pl.or(layout.playlist_position);
        layout.browser_position = browser.or(layout.browser_position);
        layout.equalizer_open = self.open[Kind::Equalizer as usize];
        layout.playlist_open = self.open[Kind::Playlist as usize];
        layout.browser_open = self.open[Kind::Browser as usize] || self.browser_wanted;
        layout.main_shade = self.main.shade;
        layout.equalizer_shade = self.eq.shade;
        layout.playlist_shade = self.pl.shade;
        layout.browser_shade = self.browser.shade;
        layout.double_size = self.main.double_size;
        layout.playlist_size = (self.pl.width_steps, self.pl.height_steps);
        layout.browser_size = (self.browser.width_steps, self.browser.height_steps);
        layout.lyrics_open = self.open[Kind::Lyrics as usize];
        layout.lyrics_shade = self.lyrics.shade;
        layout.lyrics_size = (self.lyrics.width_steps, self.lyrics.height_steps);
    }
}

/// A menu to open and the window it was opened from.
struct MenuRequest(MenuKind, Kind);

impl<C: Controller> ApplicationHandler for App<'_, C> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.hosts[0].is_some() {
            return;
        }
        if let Err(e) = self.create_windows(event_loop) {
            self.controller.notify(format!("cannot create window: {e}"));
            event_loop.exit();
            return;
        }
        if self.open[Kind::Lyrics as usize] {
            self.controller.lyrics_shown(true);
        }
        self.view = self.controller.view();
        if self.browser_wanted && self.can_browse() {
            self.browser_wanted = false;
            self.open[Kind::Browser as usize] = true;
            if let Some(h) = self.host(Kind::Browser) {
                h.window.set_visible(true);
            }
            self.controller.browser_shown();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self
            .popup
            .as_ref()
            .is_some_and(|p| p.host.window.id() == id)
        {
            self.popup_event(event, event_loop);
            return;
        }
        let Some(kind) = self.kind_of(id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => match kind {
                Kind::Main => event_loop.exit(),
                Kind::Lyrics => {
                    self.set_open(kind, false);
                    self.controller.lyrics_shown(false);
                }
                other => self.set_open(other, false),
            },
            WindowEvent::RedrawRequested => self.redraw(kind),
            WindowEvent::ScaleFactorChanged { .. } => {
                for k in KINDS {
                    self.resize_window(k);
                }
            }
            WindowEvent::Focused(focused) => {
                self.pane_mut(kind).set_focused(focused);
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor[kind as usize] = position;
                if self.drag.is_some() {
                    self.continue_drag(kind);
                    return;
                }
                let (pointer, view) = (self.pointer(kind, 1), self.view.clone());
                if let Some(action) = self.pane_mut(kind).pointer_move(pointer, &view) {
                    self.apply(action, kind, event_loop);
                } else {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let view = self.view.clone();
                let action = match state {
                    ElementState::Pressed => {
                        self.popup = None;
                        let now = Instant::now();
                        let at = self.skin_cursor(kind);
                        let clicks = match self.last_click {
                            Some((k, t, (x, y)))
                                if k == kind
                                    && now - t < DOUBLE_CLICK
                                    && (x - at.0).abs() <= 3
                                    && (y - at.1).abs() <= 3 =>
                            {
                                self.last_click = None;
                                2
                            }
                            _ => {
                                self.last_click = Some((kind, now, at));
                                1
                            }
                        };
                        let pointer = self.pointer(kind, clicks);
                        self.pane_mut(kind).pointer_down(pointer, &view)
                    }
                    ElementState::Released => {
                        self.drag = None;
                        let pointer = self.pointer(kind, 1);
                        self.pane_mut(kind).pointer_up(pointer, &view)
                    }
                };
                if let Some(action) = action {
                    self.apply(action, kind, event_loop);
                }
                self.request_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                self.popup = None;
                let (pointer, view) = (self.pointer(kind, 1), self.view.clone());
                if let Some(action) = self.pane_mut(kind).context_menu(pointer, &view) {
                    self.apply(action, kind, event_loop);
                }
                self.request_redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y / 40.0) as f32,
                };
                let view = self.view.clone();
                if let Some(action) = self.pane_mut(kind).wheel(lines, &view) {
                    self.apply(action, kind, event_loop);
                }
                self.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(action) = self.key_action(&event, kind) {
                    // Window keys (shade) apply to the main window, like the classic player.
                    let target = if action == Action::ToggleShade && kind.docks() {
                        Kind::Main
                    } else {
                        kind
                    };
                    self.apply(action, target, event_loop);
                }
                self.request_redraw();
            }
            WindowEvent::DroppedFile(path) => self.dropped.push((kind, path)),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !self.dropped.is_empty() {
            self.handle_dropped();
        }
        let now = Instant::now();
        if now >= self.next_frame {
            let dt = now - self.last_frame;
            self.last_frame = now;
            for kind in KINDS {
                self.pane_mut(kind).tick(dt);
            }
            self.view = self.controller.view();
            self.apply_window_level();
            if self.controller.wants_to_quit() {
                event_loop.exit();
            }
            self.request_redraw();
            self.next_frame = now + FRAME;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.save_layout();
    }
}

/// ampli's icon for the title bar, taskbar and window switcher. On Windows the exe's own icon
/// covers the taskbar too; macOS and Wayland take the icon from the app bundle or desktop file.
fn window_icon() -> Option<Icon> {
    const SIZE: u32 = 64;
    Icon::from_rgba(ampli_skin::app_icon(SIZE), SIZE, SIZE).ok()
}
