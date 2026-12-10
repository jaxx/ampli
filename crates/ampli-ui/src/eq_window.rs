//! The equalizer window: preamp and ten band sliders, on/auto toggles, presets and the
//! response graph. Windowshade mode shows volume and balance only.

use ampli_core::EQ_MAX_DB;
use ampli_skin::sprites::{self, Sprite};
use ampli_skin::{Bitmap, Rect, Skin};

use crate::render::Renderer;
use crate::view::{Action, MenuKind, Pane, Pointer, View};

pub const WIDTH: i32 = 275;
pub const HEIGHT: i32 = 116;
pub const SHADE_HEIGHT: i32 = 14;

const TITLE_BAR: Rect = Rect::new(0, 0, WIDTH, 14);
const CLOSE: Rect = Rect::new(264, 3, 9, 9);
const SHADE: Rect = Rect::new(254, 3, 9, 9);
const ON: Rect = Rect::new(14, 18, 26, 12);
const AUTO: Rect = Rect::new(40, 18, 32, 12);
const PRESETS: Rect = Rect::new(217, 18, 44, 12);
const GRAPH: Rect = Rect::new(86, 17, 113, 19);
const PREAMP: Rect = Rect::new(21, 38, sprites::EQ_SLIDER_WIDTH, sprites::EQ_SLIDER_HEIGHT);
const FIRST_BAND_X: i32 = 78;
const BAND_STRIDE: i32 = 18;
const THUMB: i32 = 11;
const SHADE_VOLUME: Rect = Rect::new(61, 4, 97, 7);
const SHADE_BALANCE: Rect = Rect::new(164, 4, 43, 7);
const SHADE_THUMB: i32 = 3;

fn band_rect(band: usize) -> Rect {
    PREAMP.at(FIRST_BAND_X + BAND_STRIDE * band as i32, PREAMP.y)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    TitleBar,
    Close,
    Shade,
    On,
    Auto,
    Presets,
    Preamp,
    Band(usize),
    ShadeVolume,
    ShadeBalance,
}

#[derive(Debug, Clone, Default)]
pub struct EqWindow {
    pub shade: bool,
    pub focused: bool,
    pressed: Option<Control>,
    /// Value of the slider being dragged (dB, or volume/balance in shade mode).
    drag_value: Option<f32>,
}

/// Slider position (0 = bottom, 1 = top) to gain in dB. Snaps to 0 dB near the middle.
fn fraction_to_db(t: f32) -> f32 {
    let db = (t.clamp(0.0, 1.0) * 2.0 - 1.0) * EQ_MAX_DB;
    if db.abs() < 0.6 { 0.0 } else { db }
}

fn db_to_fraction(db: f32) -> f32 {
    ((db / EQ_MAX_DB + 1.0) / 2.0).clamp(0.0, 1.0)
}

impl EqWindow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn control_at(&self, x: i32, y: i32) -> Option<Control> {
        let mut controls = vec![(CLOSE, Control::Close), (SHADE, Control::Shade)];
        if self.shade {
            controls.push((SHADE_VOLUME, Control::ShadeVolume));
            controls.push((SHADE_BALANCE, Control::ShadeBalance));
        } else {
            controls.extend([
                (ON, Control::On),
                (AUTO, Control::Auto),
                (PRESETS, Control::Presets),
                (PREAMP, Control::Preamp),
            ]);
            controls.extend((0..10).map(|b| (band_rect(b), Control::Band(b))));
        }
        controls.push((TITLE_BAR, Control::TitleBar));
        controls
            .into_iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, c)| c)
    }

    fn drag(&mut self, x: i32, y: i32) -> Option<Action> {
        let vertical = |r: Rect| 1.0 - (y - r.y - THUMB / 2) as f32 / (r.h - THUMB) as f32;
        let horizontal = |r: Rect| {
            ((x - r.x - SHADE_THUMB / 2) as f32 / (r.w - SHADE_THUMB) as f32).clamp(0.0, 1.0)
        };
        let (value, action) = match self.pressed? {
            Control::Preamp => {
                let db = fraction_to_db(vertical(PREAMP));
                (db, Action::SetPreamp(db))
            }
            Control::Band(b) => {
                let db = fraction_to_db(vertical(band_rect(b)));
                (db, Action::SetEqBand(b, db))
            }
            Control::ShadeVolume => {
                let v = horizontal(SHADE_VOLUME);
                (v, Action::SetVolume(v))
            }
            Control::ShadeBalance => {
                let mut b = horizontal(SHADE_BALANCE) * 2.0 - 1.0;
                if b.abs() < 0.1 {
                    b = 0.0;
                }
                (b, Action::SetBalance(b))
            }
            _ => return None,
        };
        self.drag_value = Some(value);
        Some(action)
    }

    fn value(&self, control: Control, actual: f32) -> f32 {
        match (self.pressed, self.drag_value) {
            (Some(c), Some(v)) if c == control => v,
            _ => actual,
        }
    }

    fn is_pressed(&self, control: Control) -> bool {
        self.pressed == Some(control)
    }

    fn render_full(&self, r: &mut Renderer, view: &View) {
        r.draw(sprites::EQ_BACKGROUND, 0, 0);
        r.draw(
            if self.focused {
                sprites::EQ_TITLE_BAR_ACTIVE
            } else {
                sprites::EQ_TITLE_BAR_INACTIVE
            },
            0,
            0,
        );
        r.button(
            sprites::EQ_CLOSE_BUTTON,
            self.is_pressed(Control::Close),
            CLOSE.x,
            CLOSE.y,
        );
        if self.is_pressed(Control::Shade) {
            r.draw(sprites::EQ_SHADE_PRESSED, SHADE.x, SHADE.y);
        }
        r.draw(
            sprites::EQ_ON_BUTTON.get(view.eq.enabled, self.is_pressed(Control::On)),
            ON.x,
            ON.y,
        );
        r.draw(
            sprites::EQ_AUTO_BUTTON.get(view.eq_auto, self.is_pressed(Control::Auto)),
            AUTO.x,
            AUTO.y,
        );
        r.button(
            sprites::EQ_PRESETS_BUTTON,
            self.is_pressed(Control::Presets),
            PRESETS.x,
            PRESETS.y,
        );

        let preamp = self.value(Control::Preamp, view.eq.preamp_db);
        let mut bands = view.eq.bands_db;
        for (b, db) in bands.iter_mut().enumerate() {
            *db = self.value(Control::Band(b), *db);
        }
        self.render_slider(r, PREAMP, preamp, Control::Preamp);
        for (b, &db) in bands.iter().enumerate() {
            self.render_slider(r, band_rect(b), db, Control::Band(b));
        }
        render_graph(r, preamp, &bands);
    }

    fn render_slider(&self, r: &mut Renderer, rect: Rect, db: f32, control: Control) {
        let t = db_to_fraction(db);
        let frame = (t * (sprites::EQ_SLIDER_FRAMES - 1) as f32).round() as i32;
        r.draw(sprites::eq_slider_frame(frame), rect.x, rect.y);
        let travel = (rect.h - THUMB) as f32;
        r.button(
            sprites::EQ_SLIDER_THUMB,
            self.is_pressed(control),
            rect.x + 1,
            rect.y + ((1.0 - t) * travel).round() as i32,
        );
    }

    fn render_shade(&self, r: &mut Renderer, view: &View) {
        r.draw(
            if self.focused {
                sprites::EQ_SHADE_ACTIVE
            } else {
                sprites::EQ_SHADE_INACTIVE
            },
            0,
            0,
        );
        r.button(
            sprites::EQ_SHADE_CLOSE_BUTTON,
            self.is_pressed(Control::Close),
            CLOSE.x,
            CLOSE.y,
        );
        if self.is_pressed(Control::Shade) {
            r.draw(sprites::EQ_UNSHADE_PRESSED, SHADE.x, SHADE.y);
        }
        let third = |t: f32, thumbs: [Sprite; 3]| thumbs[((t * 3.0) as usize).min(2)];
        let volume = self.value(Control::ShadeVolume, view.volume);
        r.draw(
            third(volume, sprites::EQ_SHADE_VOLUME_THUMBS),
            SHADE_VOLUME.x + (volume * (SHADE_VOLUME.w - SHADE_THUMB) as f32).round() as i32,
            SHADE_VOLUME.y,
        );
        let balance = self.value(Control::ShadeBalance, view.balance);
        let t = (balance + 1.0) / 2.0;
        r.draw(
            third(t, sprites::EQ_SHADE_BALANCE_THUMBS),
            SHADE_BALANCE.x + (t * (SHADE_BALANCE.w - SHADE_THUMB) as f32).round() as i32,
            SHADE_BALANCE.y,
        );
    }
}

/// Row in the graph for a gain: 0 = +12 dB, `GRAPH.h - 1` = -12 dB.
fn graph_row(db: f32) -> i32 {
    let max = (GRAPH.h - 1) as f32;
    ((1.0 - db_to_fraction(db)) * max).round() as i32
}

/// Gain at `x` pixels into the graph: a Catmull-Rom curve through the ten bands.
fn curve_at(bands: &[f32; 10], x: f32) -> f32 {
    let span = (GRAPH.w - 1) as f32 / 9.0;
    let pos = (x / span).clamp(0.0, 9.0);
    let i = (pos.floor() as usize).min(8);
    let t = pos - i as f32;
    let p = |k: isize| bands[k.clamp(0, 9) as usize];
    let (p0, p1, p2, p3) = (
        p(i as isize - 1),
        p(i as isize),
        p(i as isize + 1),
        p(i as isize + 2),
    );
    0.5 * (2.0 * p1
        + (p2 - p0) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
        + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t)
}

fn render_graph(r: &mut Renderer, preamp: f32, bands: &[f32; 10]) {
    r.draw(sprites::EQ_GRAPH_BACKGROUND, GRAPH.x, GRAPH.y);
    r.draw(
        sprites::EQ_PREAMP_LINE,
        GRAPH.x,
        GRAPH.y + graph_row(preamp),
    );
    let colors = sprites::EQ_GRAPH_LINE_COLORS.rect;
    let sheet = r.skin.sheet(sprites::EQ_GRAPH_LINE_COLORS.sheet);
    let mut previous: Option<i32> = None;
    for x in 0..GRAPH.w {
        let row = graph_row(curve_at(bands, x as f32));
        let (from, to) = match previous {
            Some(p) if p < row => (p + 1, row),
            Some(p) if p > row => (row, p - 1),
            _ => (row, row),
        };
        for y in from..=to {
            let color = sheet.get(colors.x, colors.y + y).unwrap_or(0xFFFFFF);
            r.canvas.set(GRAPH.x + x, GRAPH.y + y, color);
        }
        previous = Some(row);
    }
}

impl Pane for EqWindow {
    fn size(&self) -> (i32, i32) {
        (WIDTH, if self.shade { SHADE_HEIGHT } else { HEIGHT })
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn pointer_down(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        let control = self.control_at(p.x, p.y)?;
        if control == Control::TitleBar {
            if p.clicks == 2 {
                return Some(Action::ToggleShade);
            }
            return Some(Action::DragWindow);
        }
        self.pressed = Some(control);
        self.drag(p.x, p.y)
    }

    fn pointer_move(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        self.drag(p.x, p.y)
    }

    fn pointer_up(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        let pressed = self.pressed.take()?;
        if self.drag_value.take().is_some() {
            return None;
        }
        if self.control_at(p.x, p.y) != Some(pressed) {
            return None;
        }
        match pressed {
            Control::Close => Some(Action::ToggleEqualizer),
            Control::Shade => Some(Action::ToggleShade),
            Control::On => Some(Action::ToggleEqEnabled),
            Control::Auto => Some(Action::ToggleEqAuto),
            Control::Presets => Some(Action::OpenMenu(MenuKind::EqPresets)),
            _ => None,
        }
    }

    fn render(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let mut r = Renderer { skin, canvas };
        if self.shade {
            self.render_shade(&mut r, view);
        } else {
            self.render_full(&mut r, view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag_band(w: &mut EqWindow, band: usize, y: i32) -> Option<Action> {
        let x = band_rect(band).x + 5;
        let view = View::default();
        let first = w.pointer_down(Pointer::at(x, band_rect(band).y + 30), &view);
        assert!(first.is_some());
        let action = w.pointer_move(Pointer::at(x, y), &view);
        assert_eq!(w.pointer_up(Pointer::at(x, y), &view), None);
        action
    }

    #[test]
    fn band_sliders_map_top_to_plus_12_and_clamp() {
        let mut w = EqWindow::new();
        assert_eq!(drag_band(&mut w, 3, 0), Some(Action::SetEqBand(3, 12.0)));
        assert_eq!(drag_band(&mut w, 9, 500), Some(Action::SetEqBand(9, -12.0)));
        let middle = PREAMP.y + PREAMP.h / 2;
        assert_eq!(
            drag_band(&mut w, 0, middle),
            Some(Action::SetEqBand(0, 0.0))
        );
    }

    #[test]
    fn buttons_and_title_bar() {
        let mut w = EqWindow::new();
        let view = View::default();
        let click = |w: &mut EqWindow, r: Rect| {
            w.pointer_down(Pointer::at(r.x + 2, r.y + 2), &view);
            w.pointer_up(Pointer::at(r.x + 2, r.y + 2), &view)
        };
        assert_eq!(click(&mut w, ON), Some(Action::ToggleEqEnabled));
        assert_eq!(click(&mut w, AUTO), Some(Action::ToggleEqAuto));
        assert_eq!(
            click(&mut w, PRESETS),
            Some(Action::OpenMenu(MenuKind::EqPresets))
        );
        assert_eq!(click(&mut w, CLOSE), Some(Action::ToggleEqualizer));
        assert_eq!(
            w.pointer_down(Pointer::at(100, 5), &view),
            Some(Action::DragWindow)
        );
    }

    #[test]
    fn shade_mode_has_volume_and_balance() {
        let mut w = EqWindow::new();
        w.shade = true;
        assert_eq!(w.size(), (WIDTH, SHADE_HEIGHT));
        let view = View::default();
        assert_eq!(
            w.pointer_down(Pointer::at(SHADE_VOLUME.x + SHADE_VOLUME.w - 1, 6), &view),
            Some(Action::SetVolume(1.0))
        );
        w.pointer_up(Pointer::at(0, 0), &view);
        let center = SHADE_BALANCE.x + SHADE_BALANCE.w / 2;
        assert_eq!(
            w.pointer_down(Pointer::at(center, 6), &view),
            Some(Action::SetBalance(0.0))
        );
    }

    #[test]
    fn graph_curve_passes_through_band_values() {
        let mut bands = [0.0; 10];
        bands[0] = 12.0;
        bands[9] = -12.0;
        assert!((curve_at(&bands, 0.0) - 12.0).abs() < 1e-4);
        assert!((curve_at(&bands, (GRAPH.w - 1) as f32) + 12.0).abs() < 1e-4);
        assert_eq!(graph_row(12.0), 0);
        assert_eq!(graph_row(-12.0), GRAPH.h - 1);
    }

    #[test]
    fn renders_both_modes() {
        let skin = Skin::builtin();
        let mut canvas = Bitmap::new(WIDTH, HEIGHT, 0);
        let mut w = EqWindow::new();
        let mut view = View::default();
        view.eq.bands_db = [12.0, 8.0, 4.0, 0.0, -4.0, -8.0, -12.0, 0.0, 6.0, -6.0];
        w.render(&skin, &view, &mut canvas);
        w.shade = true;
        w.render(&skin, &view, &mut canvas);
    }
}
