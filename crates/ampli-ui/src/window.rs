//! The native window: winit event loop, softbuffer surface and input mapping.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ampli_skin::{Bitmap, Skin};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::main_window::{Action, MainWindow, View};

const FRAME: Duration = Duration::from_millis(33);

/// The application behind the UI.
pub trait Controller {
    /// Current state to display. Called once per frame; a good place to poll the player.
    fn view(&mut self) -> View;
    /// A user action that isn't purely about the window.
    fn handle(&mut self, action: Action);
    /// Audio files or playlists dropped on the window.
    fn open(&mut self, paths: Vec<PathBuf>);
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

/// Opens the main window and runs until it is closed.
pub fn run<C: Controller>(controller: C, skin: Skin) -> Result<(), UiError> {
    let event_loop = EventLoop::new()?;
    let mut app = App {
        controller,
        skin,
        main: MainWindow::new(),
        window: None,
        canvas: Bitmap::new(1, 1, 0),
        cursor: PhysicalPosition::new(0.0, 0.0),
        modifiers: ModifiersState::empty(),
        dropped: Vec::new(),
        last_frame: Instant::now(),
        last_view: View::default(),
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

struct Surface {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
}

struct App<C> {
    controller: C,
    skin: Skin,
    main: MainWindow,
    window: Option<Surface>,
    canvas: Bitmap,
    cursor: PhysicalPosition<f64>,
    modifiers: ModifiersState,
    dropped: Vec<PathBuf>,
    last_frame: Instant,
    last_view: View,
}

impl<C: Controller> App<C> {
    /// Physical pixels per skin pixel.
    fn scale(&self) -> i32 {
        let dpi = self
            .window
            .as_ref()
            .map_or(1.0, |w| w.window.scale_factor());
        let base = (dpi.round() as i32).max(1);
        if self.main.double_size {
            base * 2
        } else {
            base
        }
    }

    fn physical_size(&self) -> PhysicalSize<u32> {
        let (w, h) = self.main.size();
        let s = self.scale();
        PhysicalSize::new((w * s) as u32, (h * s) as u32)
    }

    fn resize_window(&mut self) {
        let size = self.physical_size();
        if let Some(w) = &self.window {
            let _ = w.window.request_inner_size(size);
        }
    }

    /// Cursor position in skin pixels.
    fn skin_cursor(&self) -> (i32, i32) {
        let s = f64::from(self.scale());
        (
            (self.cursor.x / s).floor() as i32,
            (self.cursor.y / s).floor() as i32,
        )
    }

    fn apply(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        let window = self.window.as_ref().map(|w| Rc::clone(&w.window));
        match action {
            Action::Close => event_loop.exit(),
            Action::Minimize => {
                if let Some(w) = window {
                    w.set_minimized(true);
                }
            }
            Action::ToggleShade => {
                self.main.shade = !self.main.shade;
                self.resize_window();
            }
            Action::ToggleDoubleSize => {
                self.main.double_size = !self.main.double_size;
                self.resize_window();
            }
            Action::DragWindow => {
                if let Some(w) = window {
                    let _ = w.drag_window();
                }
            }
            other => self.controller.handle(other),
        }
    }

    fn key_action(&self, key: &Key) -> Option<Action> {
        let ctrl = self.modifiers.control_key();
        Some(match key {
            Key::Character(c) => match (c.to_ascii_lowercase().as_str(), ctrl) {
                ("z", false) => Action::Previous,
                ("x", false) => Action::Play,
                ("c", false) => Action::Pause,
                ("v", false) => Action::Stop,
                ("b", false) => Action::Next,
                ("l", false) => Action::Eject,
                ("s", false) => Action::ToggleShuffle,
                ("r", false) => Action::ToggleRepeat,
                ("d", true) => Action::ToggleDoubleSize,
                ("w", true) => Action::ToggleShade,
                _ => return None,
            },
            Key::Named(NamedKey::ArrowLeft) => Action::SeekBy(-5.0),
            Key::Named(NamedKey::ArrowRight) => Action::SeekBy(5.0),
            Key::Named(NamedKey::ArrowUp) => Action::VolumeBy(0.02),
            Key::Named(NamedKey::ArrowDown) => Action::VolumeBy(-0.02),
            _ => return None,
        })
    }

    fn handle_dropped(&mut self) {
        let dropped = std::mem::take(&mut self.dropped);
        let (skins, media): (Vec<PathBuf>, Vec<PathBuf>) = dropped.into_iter().partition(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("wsz") || e.eq_ignore_ascii_case("zip"))
        });
        if let Some(path) = skins.last() {
            match Skin::load(path) {
                Ok(skin) => {
                    for warning in skin.warnings() {
                        self.controller
                            .notify(format!("skin {}: {warning}", skin.name()));
                    }
                    self.skin = skin;
                }
                Err(e) => self
                    .controller
                    .notify(format!("cannot load skin {}: {e}", path.display())),
            }
        }
        if !media.is_empty() {
            self.controller.open(media);
        }
    }

    fn redraw(&mut self) {
        let now = Instant::now();
        self.main.tick(now - self.last_frame);
        self.last_frame = now;
        self.last_view = self.controller.view();

        let (w, h) = self.main.size();
        if self.canvas.width() != w || self.canvas.height() != h {
            self.canvas = Bitmap::new(w, h, 0);
        }
        self.main
            .render(&self.skin, &self.last_view, &mut self.canvas);

        let scale = self.scale();
        let Some(target) = &mut self.window else {
            return;
        };
        // Draw at the size the window actually has; it may lag a resize request.
        let size = target.window.inner_size();
        let (Some(pw), Some(ph)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };
        if target.surface.resize(pw, ph).is_err() {
            return;
        }
        let Ok(mut buffer) = target.surface.buffer_mut() else {
            return;
        };
        let needed = (w * scale * h * scale) as usize;
        if buffer.len() >= needed && size.width as i32 == w * scale {
            self.canvas.scale_into(scale, &mut buffer[..needed]);
            buffer[needed..].fill(0);
        } else {
            // Mid-resize: draw what fits, row by row.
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

impl<C: Controller> ApplicationHandler for App<C> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("ampli")
            .with_decorations(false)
            .with_resizable(false)
            .with_inner_size(self.physical_size());
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                self.controller.notify(format!("cannot create window: {e}"));
                event_loop.exit();
                return;
            }
        };
        let surface = softbuffer::Context::new(Rc::clone(&window))
            .and_then(|context| softbuffer::Surface::new(&context, Rc::clone(&window)));
        match surface {
            Ok(surface) => {
                self.window = Some(Surface { window, surface });
                // The DPI scale is only known now.
                self.resize_window();
            }
            Err(e) => {
                self.controller
                    .notify(format!("cannot create drawing surface: {e}"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::ScaleFactorChanged { .. } => self.resize_window(),
            WindowEvent::Focused(focused) => self.main.focused = focused,
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                let (x, y) = self.skin_cursor();
                let view = self.last_view.clone();
                if let Some(action) = self.main.pointer_move(x, y, &view) {
                    self.apply(action, event_loop);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let (x, y) = self.skin_cursor();
                let view = self.last_view.clone();
                let action = match state {
                    ElementState::Pressed => self.main.pointer_down(x, y, &view),
                    ElementState::Released => self.main.pointer_up(x, y),
                };
                if let Some(action) = action {
                    self.apply(action, event_loop);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y,
                    winit::event::MouseScrollDelta::PixelDelta(p) => (p.y / 40.0) as f32,
                };
                self.controller.handle(Action::VolumeBy(lines * 0.02));
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(action) = self.key_action(&event.logical_key) {
                    self.apply(action, event_loop);
                }
            }
            WindowEvent::DroppedFile(path) => self.dropped.push(path),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !self.dropped.is_empty() {
            self.handle_dropped();
        }
        if let Some(w) = &self.window {
            w.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + FRAME));
    }
}
