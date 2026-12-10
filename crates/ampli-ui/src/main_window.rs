//! The main window: layout, rendering and pointer handling.
//!
//! Window-system independent: it draws into a [`Bitmap`] and turns pointer events (in skin
//! pixels) into [`Action`]s, so it can be tested without opening a window.

use std::time::Duration;

use ampli_skin::sprites::{self, ButtonSprites};
use ampli_skin::{Bitmap, Rect, Skin};

use crate::render::Renderer;
use ampli_vis::{THICK_BANDS, VisMode};

use crate::view::{Action, MenuKind, Pane, Pointer, Preferences, Transport, View};

pub const WIDTH: i32 = 275;
pub const HEIGHT: i32 = 116;
pub const SHADE_HEIGHT: i32 = 14;

/// Interactive parts of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Options,
    Minimize,
    Shade,
    Close,
    TitleBar,
    DoubleSize,
    Time,
    Volume,
    Balance,
    Position,
    Previous,
    Play,
    Pause,
    Stop,
    Next,
    Eject,
    Shuffle,
    Repeat,
    Equalizer,
    Playlist,
    Visualizer,
}

// Layout in window pixels (classic skin format).
const OPTIONS: Rect = Rect::new(6, 3, 9, 9);
const MINIMIZE: Rect = Rect::new(244, 3, 9, 9);
const SHADE: Rect = Rect::new(254, 3, 9, 9);
const CLOSE: Rect = Rect::new(264, 3, 9, 9);
const TITLE_BAR: Rect = Rect::new(0, 0, WIDTH, 14);
const CLUTTER: (i32, i32) = (10, 22);
const DOUBLE_SIZE: Rect = Rect::new(10, 22 + 25, 8, 8);
const PLAY_STATE: (i32, i32) = (26, 28);
const WORK_STATE: (i32, i32) = (24, 28);
const TIME: Rect = Rect::new(39, 26, 59, 13);
const TIME_DIGITS_X: [i32; 4] = [48, 60, 78, 90];
const MARQUEE: Rect = Rect::new(111, 27, 154, 6);
const KBPS: (i32, i32) = (111, 43);
const KHZ: (i32, i32) = (156, 43);
const MONO: (i32, i32) = (212, 41);
const STEREO: (i32, i32) = (239, 41);
const VOLUME: Rect = Rect::new(107, 57, sprites::VOLUME_WIDTH, sprites::SLIDER_HEIGHT);
const BALANCE: Rect = Rect::new(177, 57, sprites::BALANCE_WIDTH, sprites::SLIDER_HEIGHT);
const EQUALIZER: Rect = Rect::new(219, 58, 23, 12);
const PLAYLIST: Rect = Rect::new(242, 58, 23, 12);
const VISUALIZER: Rect = Rect::new(24, 43, 76, 16);
const POSITION: Rect = Rect::new(16, 72, 248, 10);
const POSITION_THUMB_WIDTH: i32 = 29;
const PREVIOUS: Rect = Rect::new(16, 88, 23, 18);
const PLAY: Rect = Rect::new(39, 88, 23, 18);
const PAUSE: Rect = Rect::new(62, 88, 23, 18);
const STOP: Rect = Rect::new(85, 88, 23, 18);
const NEXT: Rect = Rect::new(108, 88, 22, 18);
const EJECT: Rect = Rect::new(136, 89, 22, 16);
const SHUFFLE: Rect = Rect::new(164, 89, 47, 15);
const REPEAT: Rect = Rect::new(210, 89, 28, 15);

// Windowshade layout.
const SHADE_PREVIOUS: Rect = Rect::new(169, 2, 7, 10);
const SHADE_PLAY: Rect = Rect::new(176, 2, 10, 10);
const SHADE_PAUSE: Rect = Rect::new(186, 2, 9, 10);
const SHADE_STOP: Rect = Rect::new(195, 2, 9, 10);
const SHADE_NEXT: Rect = Rect::new(204, 2, 10, 10);
const SHADE_EJECT: Rect = Rect::new(215, 2, 10, 10);
const SHADE_POSITION: Rect = Rect::new(226, 4, 17, 7);
const SHADE_TIME: (i32, i32) = (127, 4);

/// Marquee scrolling: pixels per step and time per step.
const MARQUEE_STEP_PX: i32 = 5;
const MARQUEE_STEP: Duration = Duration::from_millis(200);
const MARQUEE_SEPARATOR: &str = "  ***  ";

/// UI-only state of the main window.
#[derive(Debug, Clone, Default)]
pub struct MainWindow {
    pub shade: bool,
    pub double_size: bool,
    pub focused: bool,
    /// Whether the equalizer and playlist windows are open (lights their buttons).
    pub equalizer_open: bool,
    pub playlist_open: bool,
    /// Show remaining instead of elapsed time.
    pub time_remaining: bool,
    /// The control the pointer went down on, while the button is held.
    pressed: Option<Control>,
    /// Slider value while dragging (volume 0..1, balance -1..1, position 0..1).
    drag_value: Option<f32>,
    /// Text shown in the marquee while dragging a slider.
    marquee_override: Option<String>,
    marquee_offset: i32,
    marquee_clock: Duration,
    /// Total time rendered, for blinking.
    clock: Duration,
}

impl MainWindow {
    pub fn new() -> Self {
        MainWindow {
            focused: true,
            ..Default::default()
        }
    }

    /// Size in skin pixels.
    pub fn size(&self) -> (i32, i32) {
        (WIDTH, if self.shade { SHADE_HEIGHT } else { HEIGHT })
    }

    /// Advances animations (marquee, blinking).
    pub fn tick(&mut self, dt: Duration) {
        self.clock += dt;
        self.marquee_clock += dt;
        while self.marquee_clock >= MARQUEE_STEP {
            self.marquee_clock -= MARQUEE_STEP;
            self.marquee_offset += MARQUEE_STEP_PX;
        }
    }

    pub fn control_at(&self, x: i32, y: i32) -> Option<Control> {
        let controls: &[(Rect, Control)] = if self.shade {
            &[
                (OPTIONS, Control::Options),
                (MINIMIZE, Control::Minimize),
                (SHADE, Control::Shade),
                (CLOSE, Control::Close),
                (SHADE_PREVIOUS, Control::Previous),
                (SHADE_PLAY, Control::Play),
                (SHADE_PAUSE, Control::Pause),
                (SHADE_STOP, Control::Stop),
                (SHADE_NEXT, Control::Next),
                (SHADE_EJECT, Control::Eject),
                (SHADE_POSITION, Control::Position),
                (TITLE_BAR, Control::TitleBar),
            ]
        } else {
            &[
                (OPTIONS, Control::Options),
                (MINIMIZE, Control::Minimize),
                (SHADE, Control::Shade),
                (CLOSE, Control::Close),
                (TITLE_BAR, Control::TitleBar),
                (DOUBLE_SIZE, Control::DoubleSize),
                (TIME, Control::Time),
                (VISUALIZER, Control::Visualizer),
                (VOLUME, Control::Volume),
                (BALANCE, Control::Balance),
                (EQUALIZER, Control::Equalizer),
                (PLAYLIST, Control::Playlist),
                (POSITION, Control::Position),
                (PREVIOUS, Control::Previous),
                (PLAY, Control::Play),
                (PAUSE, Control::Pause),
                (STOP, Control::Stop),
                (NEXT, Control::Next),
                (EJECT, Control::Eject),
                (SHUFFLE, Control::Shuffle),
                (REPEAT, Control::Repeat),
            ]
        };
        controls
            .iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|&(_, c)| c)
    }

    /// Pointer pressed at (`x`, `y`) in skin pixels.
    pub fn pointer_down(&mut self, x: i32, y: i32, view: &View) -> Option<Action> {
        let control = self.control_at(x, y)?;
        self.pressed = Some(control);
        match control {
            Control::TitleBar => {
                self.pressed = None;
                Some(Action::DragWindow)
            }
            Control::Time => {
                self.time_remaining = !self.time_remaining;
                None
            }
            Control::Volume | Control::Balance | Control::Position => self.drag(x, view),
            _ => None,
        }
    }

    /// Pointer moved; only matters while dragging a slider.
    pub fn pointer_move(&mut self, x: i32, _y: i32, view: &View) -> Option<Action> {
        match self.pressed? {
            Control::Volume | Control::Balance | Control::Position => self.drag(x, view),
            _ => None,
        }
    }

    /// Pointer released. Buttons fire only if released over the control they were pressed on.
    pub fn pointer_up(&mut self, x: i32, y: i32, view: &View) -> Option<Action> {
        let pressed = self.pressed.take()?;
        let value = self.drag_value.take();
        self.marquee_override = None;
        if pressed == Control::Position {
            return value.map(Action::Seek);
        }
        if self.control_at(x, y) != Some(pressed) {
            return None;
        }
        Some(match pressed {
            Control::Minimize => Action::Minimize,
            Control::Shade => Action::ToggleShade,
            Control::Close => Action::Close,
            Control::DoubleSize => Action::ToggleDoubleSize,
            Control::Previous => Action::Previous,
            Control::Play => Action::Play,
            Control::Pause => Action::Pause,
            Control::Stop => Action::Stop,
            Control::Next => Action::Next,
            Control::Eject => Action::Eject,
            Control::Shuffle => Action::ToggleShuffle,
            Control::Repeat => Action::ToggleRepeat,
            Control::Equalizer => Action::ToggleEqualizer,
            Control::Playlist => Action::TogglePlaylist,
            Control::Options => Action::OpenMenu(MenuKind::Options),
            Control::Visualizer => Action::SetPreferences(Preferences {
                vis: view.prefs.vis.cycled(),
                ..view.prefs
            }),
            Control::TitleBar | Control::Time => return None,
            Control::Volume | Control::Balance | Control::Position => return None,
        })
    }

    /// Updates the dragged slider from pointer x.
    fn drag(&mut self, x: i32, view: &View) -> Option<Action> {
        let fraction = |track: Rect, thumb: i32| {
            let travel = (track.w - thumb).max(1) as f32;
            ((x - track.x - thumb / 2) as f32 / travel).clamp(0.0, 1.0)
        };
        match self.pressed? {
            Control::Volume => {
                let v = fraction(VOLUME, sprites::SLIDER_THUMB_WIDTH);
                self.drag_value = Some(v);
                self.marquee_override = Some(format!("Volume: {:.0}%", v * 100.0));
                Some(Action::SetVolume(v))
            }
            Control::Balance => {
                let mut b = fraction(BALANCE, sprites::SLIDER_THUMB_WIDTH) * 2.0 - 1.0;
                if b.abs() < 0.08 {
                    b = 0.0; // snap to center
                }
                self.drag_value = Some(b);
                self.marquee_override = Some(match b {
                    b if b < 0.0 => format!("Balance: {:.0}% Left", -b * 100.0),
                    b if b > 0.0 => format!("Balance: {:.0}% Right", b * 100.0),
                    _ => "Balance: Center".into(),
                });
                Some(Action::SetBalance(b))
            }
            Control::Position => {
                let duration = view
                    .duration
                    .filter(|_| view.transport != Transport::Stopped)?;
                let (track, thumb) = if self.shade {
                    (SHADE_POSITION, 3)
                } else {
                    (POSITION, POSITION_THUMB_WIDTH)
                };
                let f = fraction(track, thumb);
                self.drag_value = Some(f);
                self.marquee_override = Some(format!(
                    "Seek to: {}/{}",
                    ampli_core::format_time(duration.mul_f32(f)),
                    ampli_core::format_time(duration)
                ));
                None // seek on release
            }
            _ => None,
        }
    }

    fn is_pressed(&self, control: Control) -> bool {
        self.pressed == Some(control)
    }

    /// Draws the window into `canvas`, which must be at least [`MainWindow::size`].
    pub fn render(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let mut r = Renderer { skin, canvas };
        if self.shade {
            self.render_shade(&mut r, view);
            return;
        }
        r.draw(sprites::MAIN_BACKGROUND, 0, 0);
        r.draw(
            if self.focused {
                sprites::TITLE_BAR_ACTIVE
            } else {
                sprites::TITLE_BAR_INACTIVE
            },
            0,
            0,
        );
        self.render_title_buttons(&mut r, sprites::SHADE_BUTTON);

        r.draw(sprites::CLUTTER_BAR, CLUTTER.0, CLUTTER.1);
        if self.double_size {
            r.draw(sprites::CLUTTER_D_SELECTED, DOUBLE_SIZE.x, DOUBLE_SIZE.y);
        }

        let (indicator, work) = match view.transport {
            Transport::Playing => (sprites::PLAYING_INDICATOR, sprites::WORKING_INDICATOR),
            Transport::Paused => (sprites::PAUSED_INDICATOR, sprites::NOT_WORKING_INDICATOR),
            Transport::Stopped => (sprites::STOPPED_INDICATOR, sprites::NOT_WORKING_INDICATOR),
        };
        r.draw(indicator, PLAY_STATE.0, PLAY_STATE.1);
        r.draw(work, WORK_STATE.0, WORK_STATE.1);
        self.render_time(&mut r, view);
        render_visualizer(&mut r, view);

        // Title marquee.
        let text = self.marquee_override.as_deref().unwrap_or(&view.title);
        self.render_marquee(&mut r, text);

        // Track format.
        if view.transport != Transport::Stopped {
            if let Some(kbps) = view.kbps {
                r.text_right(&format!("{:>3}", kbps.min(999)), KBPS.0, KBPS.1, 3);
            }
            if let Some(khz) = view.khz {
                r.text_right(&format!("{:>2}", khz.min(99)), KHZ.0, KHZ.1, 2);
            }
        }
        let (mono, stereo) = match (view.transport, view.channels) {
            (Transport::Stopped, _) | (_, None) => (sprites::MONO_OFF, sprites::STEREO_OFF),
            (_, Some(1)) => (sprites::MONO_ON, sprites::STEREO_OFF),
            _ => (sprites::MONO_OFF, sprites::STEREO_ON),
        };
        r.draw(mono, MONO.0, MONO.1);
        r.draw(stereo, STEREO.0, STEREO.1);

        // Volume and balance.
        let volume = self.slider_value(Control::Volume, view.volume);
        let frame = (volume * (sprites::SLIDER_FRAMES - 1) as f32).round() as i32;
        r.draw(sprites::volume_frame(frame), VOLUME.x, VOLUME.y);
        let travel = (VOLUME.w - sprites::SLIDER_THUMB_WIDTH) as f32;
        r.button(
            sprites::VOLUME_THUMB,
            self.is_pressed(Control::Volume),
            VOLUME.x + (volume * travel).round() as i32,
            VOLUME.y + 1,
        );
        let balance = self.slider_value(Control::Balance, view.balance);
        let frame = (balance.abs() * (sprites::SLIDER_FRAMES - 1) as f32).round() as i32;
        r.draw(sprites::balance_frame(frame), BALANCE.x, BALANCE.y);
        let travel = (BALANCE.w - sprites::SLIDER_THUMB_WIDTH) as f32;
        r.button(
            sprites::BALANCE_THUMB,
            self.is_pressed(Control::Balance),
            BALANCE.x + ((balance + 1.0) / 2.0 * travel).round() as i32,
            BALANCE.y + 1,
        );

        r.draw(
            sprites::EQ_BUTTON.get(self.equalizer_open, self.is_pressed(Control::Equalizer)),
            EQUALIZER.x,
            EQUALIZER.y,
        );
        r.draw(
            sprites::PLAYLIST_BUTTON.get(self.playlist_open, self.is_pressed(Control::Playlist)),
            PLAYLIST.x,
            PLAYLIST.y,
        );

        // Position bar.
        r.draw(sprites::POSITION_BACKGROUND, POSITION.x, POSITION.y);
        if let Some(f) = self.position_fraction(view) {
            let travel = (POSITION.w - POSITION_THUMB_WIDTH) as f32;
            r.button(
                sprites::POSITION_THUMB,
                self.is_pressed(Control::Position),
                POSITION.x + (f * travel).round() as i32,
                POSITION.y,
            );
        }

        // Transport.
        for (sprites, control, rect) in [
            (sprites::PREVIOUS_BUTTON, Control::Previous, PREVIOUS),
            (sprites::PLAY_BUTTON, Control::Play, PLAY),
            (sprites::PAUSE_BUTTON, Control::Pause, PAUSE),
            (sprites::STOP_BUTTON, Control::Stop, STOP),
            (sprites::NEXT_BUTTON, Control::Next, NEXT),
            (sprites::EJECT_BUTTON, Control::Eject, EJECT),
        ] {
            r.button(sprites, self.is_pressed(control), rect.x, rect.y);
        }
        r.draw(
            sprites::SHUFFLE_BUTTON.get(view.shuffle, self.is_pressed(Control::Shuffle)),
            SHUFFLE.x,
            SHUFFLE.y,
        );
        r.draw(
            sprites::REPEAT_BUTTON.get(view.repeat, self.is_pressed(Control::Repeat)),
            REPEAT.x,
            REPEAT.y,
        );
    }

    fn render_title_buttons(&self, r: &mut Renderer, shade_button: ButtonSprites) {
        r.button(
            sprites::OPTIONS_BUTTON,
            self.is_pressed(Control::Options),
            OPTIONS.x,
            OPTIONS.y,
        );
        r.button(
            sprites::MINIMIZE_BUTTON,
            self.is_pressed(Control::Minimize),
            MINIMIZE.x,
            MINIMIZE.y,
        );
        r.button(
            shade_button,
            self.is_pressed(Control::Shade),
            SHADE.x,
            SHADE.y,
        );
        r.button(
            sprites::CLOSE_BUTTON,
            self.is_pressed(Control::Close),
            CLOSE.x,
            CLOSE.y,
        );
    }

    fn render_shade(&self, r: &mut Renderer, view: &View) {
        r.draw(
            if self.focused {
                sprites::SHADE_BACKGROUND_ACTIVE
            } else {
                sprites::SHADE_BACKGROUND_INACTIVE
            },
            0,
            0,
        );
        self.render_title_buttons(r, sprites::UNSHADE_BUTTON);
        if view.transport != Transport::Stopped && self.time_visible(view) {
            let (negative, minutes, seconds) = self.time_parts(view);
            let text = format!(
                "{}{minutes:>2}:{seconds:02}",
                if negative { "-" } else { " " }
            );
            r.text(&text, SHADE_TIME.0 - 5, SHADE_TIME.1);
        }
        r.draw(
            sprites::SHADE_POSITION_BACKGROUND,
            SHADE_POSITION.x,
            SHADE_POSITION.y,
        );
        if let Some(f) = self.position_fraction(view) {
            let thumb = match f {
                f if f < 0.33 => sprites::SHADE_POSITION_THUMB_LEFT,
                f if f > 0.66 => sprites::SHADE_POSITION_THUMB_RIGHT,
                _ => sprites::SHADE_POSITION_THUMB,
            };
            let travel = (SHADE_POSITION.w - 3) as f32;
            r.draw(
                thumb,
                SHADE_POSITION.x + (f * travel).round() as i32,
                SHADE_POSITION.y,
            );
        }
    }

    fn slider_value(&self, control: Control, actual: f32) -> f32 {
        match (self.pressed, self.drag_value) {
            (Some(c), Some(v)) if c == control => v,
            _ => actual,
        }
    }

    fn position_fraction(&self, view: &View) -> Option<f32> {
        if view.transport == Transport::Stopped {
            return None;
        }
        if let (Some(Control::Position), Some(v)) = (self.pressed, self.drag_value) {
            return Some(v);
        }
        let duration = view.duration.filter(|d| !d.is_zero())?;
        Some((view.position.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0))
    }

    /// Paused time blinks: one second on, one off.
    fn time_visible(&self, view: &View) -> bool {
        view.transport != Transport::Paused || self.clock.as_secs().is_multiple_of(2)
    }

    /// (negative, minutes, seconds) for the time display.
    fn time_parts(&self, view: &View) -> (bool, u64, u64) {
        let remaining = self.time_remaining && view.duration.is_some();
        let shown = match view.duration {
            Some(d) if remaining => d.saturating_sub(view.position),
            _ => view.position,
        };
        let secs = shown.as_secs();
        (remaining, (secs / 60).min(99), secs % 60)
    }

    fn render_time(&self, r: &mut Renderer, view: &View) {
        if view.transport == Transport::Stopped || !self.time_visible(view) {
            return;
        }
        let (negative, minutes, seconds) = self.time_parts(view);
        let ex = r.skin.has_nums_ex();
        let minus = sprites::minus_sign(ex, negative);
        if ex {
            r.draw(minus, TIME.x - 1, TIME.y);
        } else {
            r.draw(minus, TIME.x - 1, TIME.y + 6);
        }
        let digits = [minutes / 10, minutes % 10, seconds / 10, seconds % 10];
        for (x, d) in TIME_DIGITS_X.iter().zip(digits) {
            r.draw(sprites::digit(d as u8, ex), *x, TIME.y);
        }
    }

    fn render_marquee(&self, r: &mut Renderer, text: &str) {
        let width = text.chars().count() as i32 * sprites::GLYPH_WIDTH;
        if width <= MARQUEE.w || self.marquee_override.is_some() {
            r.text_clipped(text, MARQUEE.x, MARQUEE.y, MARQUEE);
            return;
        }
        let looped = format!("{text}{MARQUEE_SEPARATOR}");
        let period = looped.chars().count() as i32 * sprites::GLYPH_WIDTH;
        let offset = self.marquee_offset % period;
        r.text_clipped(&looped, MARQUEE.x - offset, MARQUEE.y, MARQUEE);
        r.text_clipped(&looped, MARQUEE.x - offset + period, MARQUEE.y, MARQUEE);
    }
}

/// The spectrum analyzer or oscilloscope, in the skin's `viscolor.txt` colors.
fn render_visualizer(r: &mut Renderer, view: &View) {
    let frame = &view.vis;
    if view.transport == Transport::Stopped || frame.mode == VisMode::Off {
        return;
    }
    let colors = r.skin.vis_colors;
    let canvas = &mut *r.canvas;
    let (x0, y0) = (VISUALIZER.x, VISUALIZER.y);
    let height = i32::from(ampli_vis::HEIGHT);
    for y in 0..height {
        for x in 0..VISUALIZER.w {
            let dot = x % 2 == 1 && y % 2 == 1;
            canvas.set(x0 + x, y0 + y, colors[usize::from(dot)]);
        }
    }
    match frame.mode {
        VisMode::Spectrum => {
            let (width, step) = if frame.bands == THICK_BANDS {
                (3, 4)
            } else {
                (1, 1)
            };
            for i in 0..frame.bands {
                let x = x0 + i as i32 * step;
                let bar = i32::from(frame.bars[i]);
                for row in height - bar..height {
                    canvas.fill(Rect::new(x, y0 + row, width, 1), colors[2 + row as usize]);
                }
                let peak = i32::from(frame.peaks[i]);
                if peak > 0 {
                    canvas.fill(Rect::new(x, y0 + height - peak, width, 1), colors[23]);
                }
            }
        }
        VisMode::Oscilloscope => {
            let center = height / 2;
            let mut previous: Option<i32> = None;
            for (x, &row) in frame.scope.iter().enumerate() {
                let row = i32::from(row);
                // Connect to the previous column so steep waves stay visible.
                let (from, to) = match previous {
                    Some(p) if p < row => (p + 1, row),
                    Some(p) if p > row => (row, p - 1),
                    _ => (row, row),
                };
                for y in from..=to {
                    let distance = (y - center).unsigned_abs() as usize;
                    let color = colors[18 + (distance / 2).min(4)];
                    canvas.set(x0 + x as i32, y0 + y, color);
                }
                previous = Some(row);
            }
        }
        VisMode::Off => {}
    }
}

impl Pane for MainWindow {
    fn size(&self) -> (i32, i32) {
        MainWindow::size(self)
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn tick(&mut self, dt: Duration) {
        MainWindow::tick(self, dt);
    }

    fn pointer_down(&mut self, p: Pointer, view: &View) -> Option<Action> {
        MainWindow::pointer_down(self, p.x, p.y, view)
    }

    fn pointer_move(&mut self, p: Pointer, view: &View) -> Option<Action> {
        MainWindow::pointer_move(self, p.x, p.y, view)
    }

    fn pointer_up(&mut self, p: Pointer, view: &View) -> Option<Action> {
        MainWindow::pointer_up(self, p.x, p.y, view)
    }

    fn context_menu(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        Some(Action::OpenMenu(
            if !self.shade && VISUALIZER.contains(p.x, p.y) {
                MenuKind::Visualizer
            } else {
                MenuKind::Context
            },
        ))
    }

    fn render(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        MainWindow::render(self, skin, view, canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing_view() -> View {
        View {
            transport: Transport::Playing,
            position: Duration::from_secs(83),
            duration: Some(Duration::from_secs(225)),
            title: "1. Some Artist - A Rather Long Song Title That Scrolls (3:45)".into(),
            kbps: Some(320),
            khz: Some(44),
            channels: Some(2),
            volume: 0.75,
            balance: 0.0,
            shuffle: true,
            ..Default::default()
        }
    }

    #[test]
    fn buttons_fire_on_release_over_the_same_button() {
        let mut w = MainWindow::new();
        let view = playing_view();
        assert_eq!(w.pointer_down(45, 95, &view), None);
        assert_eq!(w.pointer_up(45, 95, &view), Some(Action::Play));
        // Pressed on play, released on stop: nothing.
        w.pointer_down(45, 95, &view);
        assert_eq!(w.pointer_up(90, 95, &view), None);
    }

    #[test]
    fn volume_drag_reports_values_and_clamps() {
        let mut w = MainWindow::new();
        let view = playing_view();
        assert_eq!(
            w.pointer_down(VOLUME.x, 60, &view),
            Some(Action::SetVolume(0.0))
        );
        assert_eq!(
            w.pointer_move(1000, 60, &view),
            Some(Action::SetVolume(1.0))
        );
        assert_eq!(w.pointer_up(1000, 60, &view), None);
    }

    #[test]
    fn balance_snaps_to_center() {
        let mut w = MainWindow::new();
        let center = BALANCE.x + BALANCE.w / 2;
        assert_eq!(
            w.pointer_down(center, 60, &playing_view()),
            Some(Action::SetBalance(0.0))
        );
    }

    #[test]
    fn position_seeks_on_release_only_when_playing() {
        let mut w = MainWindow::new();
        let view = playing_view();
        assert_eq!(w.pointer_down(POSITION.x + POSITION.w / 2, 75, &view), None);
        match w.pointer_up(0, 0, &view) {
            Some(Action::Seek(f)) => assert!((f - 0.5).abs() < 0.05, "{f}"),
            other => panic!("expected a seek, got {other:?}"),
        }
        let stopped = View::default();
        w.pointer_down(POSITION.x + 50, 75, &stopped);
        assert_eq!(w.pointer_up(POSITION.x + 50, 75, &stopped), None);
    }

    #[test]
    fn title_bar_drags_and_shade_mode_changes_layout() {
        let mut w = MainWindow::new();
        let view = playing_view();
        assert_eq!(w.pointer_down(100, 5, &view), Some(Action::DragWindow));
        w.shade = true;
        assert_eq!(w.size(), (WIDTH, SHADE_HEIGHT));
        assert_eq!(w.control_at(180, 6), Some(Control::Play));
        assert_eq!(w.control_at(100, 6), Some(Control::TitleBar));
    }

    #[test]
    fn remaining_time_counts_down() {
        let mut w = MainWindow::new();
        let view = playing_view();
        assert_eq!(w.time_parts(&view), (false, 1, 23));
        w.pointer_down(TIME.x + 10, TIME.y + 5, &view);
        w.pointer_up(TIME.x + 10, TIME.y + 5, &view);
        assert_eq!(w.time_parts(&view), (true, 2, 22));
    }

    #[test]
    fn renders_every_state_without_panicking() {
        let skin = Skin::builtin();
        let mut canvas = Bitmap::new(WIDTH, HEIGHT, 0);
        let mut w = MainWindow::new();
        for transport in [Transport::Stopped, Transport::Playing, Transport::Paused] {
            for shade in [false, true] {
                w.shade = shade;
                w.tick(Duration::from_secs(3));
                let view = View {
                    transport,
                    ..playing_view()
                };
                w.render(&skin, &view, &mut canvas);
            }
        }
    }
}
