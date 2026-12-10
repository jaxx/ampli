//! Small dialog windows in ampli's own style (the skin's playlist colors and the list font):
//! the URL box and the preferences window.

use std::time::Duration;

use ampli_skin::{Bitmap, LIST_FONT_HEIGHT, Rect, Skin, draw_list_text, list_text_width, mix};
use ampli_vis::{Falloff, VisMode};

use crate::view::{Action, GainMode, Key, Pane, Pointer, Preferences, View};

const WIDTH: i32 = 275;
const TITLE: Rect = Rect::new(0, 0, WIDTH, 14);
const CLOSE: Rect = Rect::new(WIDTH - 14, 2, 10, 10);
const ROW: i32 = LIST_FONT_HEIGHT + 4;

/// Title bar, border and close box shared by the dialogs.
fn frame(skin: &Skin, canvas: &mut Bitmap, title: &str, focused: bool, close_pressed: bool) {
    let style = &skin.playlist_style;
    let (w, h) = (canvas.width(), canvas.height());
    canvas.fill(Rect::new(0, 0, w, h), style.normal_bg);
    let bar = if focused {
        mix(style.selected_bg, style.normal, 0.25)
    } else {
        mix(style.normal_bg, style.selected_bg, 0.6)
    };
    canvas.fill(TITLE, bar);
    let text = if focused { style.current } else { style.normal };
    draw_list_text(canvas, 6, 3, title, text, TITLE);
    let close = Rect::new(CLOSE.x, CLOSE.y, CLOSE.w, CLOSE.h);
    canvas.fill(
        close,
        if close_pressed {
            style.selected_bg
        } else {
            mix(bar, style.normal_bg, 0.5)
        },
    );
    // A small cross.
    for i in 2..8 {
        canvas.set(close.x + i, close.y + i, text);
        canvas.set(close.x + 9 - i, close.y + i, text);
    }
    canvas.frame(
        Rect::new(0, 0, w, h),
        mix(style.normal_bg, style.normal, 0.5),
    );
}

/// A text button.
fn button(skin: &Skin, canvas: &mut Bitmap, r: Rect, label: &str, pressed: bool) {
    let style = &skin.playlist_style;
    canvas.fill(
        r,
        if pressed {
            style.selected_bg
        } else {
            mix(style.normal_bg, style.selected_bg, 0.5)
        },
    );
    canvas.frame(r, mix(style.normal_bg, style.normal, 0.5));
    let x = r.x + (r.w - list_text_width(label)) / 2;
    draw_list_text(canvas, x, r.y + 2, label, style.current, r);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Title,
    Close,
    Ok,
    Cancel,
    Field,
    Row(usize),
}

/// The URL box: a text field with OK and Cancel.
#[derive(Debug, Clone, Default)]
pub struct PromptWindow {
    /// Play the stream right away instead of adding it to the playlist.
    pub play: bool,
    text: String,
    /// Caret position in characters.
    caret: usize,
    focused: bool,
    pressed: Option<Part>,
    clock: Duration,
}

const PROMPT_HEIGHT: i32 = 66;
const FIELD: Rect = Rect::new(8, 30, WIDTH - 16, 13);
const OK: Rect = Rect::new(WIDTH - 112, 48, 50, 13);
const CANCEL: Rect = Rect::new(WIDTH - 58, 48, 50, 13);

impl PromptWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets the box for a new question, with `initial` in the field and the caret after it.
    pub fn open(&mut self, play: bool, initial: &str) {
        self.play = play;
        self.text = initial.trim().to_owned();
        self.caret = self.text.chars().count();
        self.pressed = None;
        self.clock = Duration::ZERO;
    }

    pub fn value(&self) -> &str {
        &self.text
    }

    fn byte_index(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn insert(&mut self, s: &str) {
        for c in s.chars() {
            if c == '\n' || c == '\r' {
                break;
            }
            if c.is_control() {
                continue;
            }
            let at = self.byte_index(self.caret);
            self.text.insert(at, c);
            self.caret += 1;
        }
        self.clock = Duration::ZERO;
    }

    fn submit(&self) -> Option<Action> {
        let url = self.text.trim();
        (!url.is_empty()).then(|| Action::UrlEntered {
            url: url.to_owned(),
            play: self.play,
        })
    }

    fn part_at(&self, x: i32, y: i32) -> Option<Part> {
        [
            (CLOSE, Part::Close),
            (TITLE, Part::Title),
            (OK, Part::Ok),
            (CANCEL, Part::Cancel),
            (FIELD, Part::Field),
        ]
        .into_iter()
        .find(|(r, _)| r.contains(x, y))
        .map(|(_, p)| p)
    }

    /// First visible character, so the caret stays in view.
    fn scroll(&self) -> usize {
        let room = FIELD.w - 6;
        let chars: Vec<char> = self.text.chars().collect();
        let mut start = 0;
        while start < self.caret {
            let shown: String = chars[start..self.caret].iter().collect();
            if list_text_width(&shown) <= room {
                break;
            }
            start += 1;
        }
        start
    }
}

impl Pane for PromptWindow {
    fn size(&self) -> (i32, i32) {
        (WIDTH, PROMPT_HEIGHT)
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn tick(&mut self, dt: Duration) {
        self.clock += dt;
    }

    fn pointer_down(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        let part = self.part_at(p.x, p.y)?;
        match part {
            Part::Title => return Some(Action::DragWindow),
            Part::Field => {
                // Put the caret at the nearest character boundary.
                let start = self.scroll();
                let chars: Vec<char> = self.text.chars().collect();
                let mut caret = chars.len();
                for i in start..=chars.len() {
                    let shown: String = chars[start..i].iter().collect();
                    if FIELD.x + 3 + list_text_width(&shown) >= p.x {
                        caret = i;
                        break;
                    }
                }
                self.caret = caret;
                self.clock = Duration::ZERO;
            }
            _ => self.pressed = Some(part),
        }
        None
    }

    fn pointer_move(&mut self, _p: Pointer, _view: &View) -> Option<Action> {
        None
    }

    fn pointer_up(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        let pressed = self.pressed.take()?;
        if self.part_at(p.x, p.y) != Some(pressed) {
            return None;
        }
        match pressed {
            Part::Ok => self.submit(),
            Part::Close | Part::Cancel => Some(Action::CloseDialog),
            _ => None,
        }
    }

    fn wheel(&mut self, _lines: f32, _view: &View) -> Option<Action> {
        None
    }

    fn key(&mut self, key: Key, _shift: bool, _view: &View) -> Option<Option<Action>> {
        let len = self.text.chars().count();
        self.clock = Duration::ZERO;
        match key {
            Key::Enter => return Some(self.submit()),
            Key::Escape => return Some(Some(Action::CloseDialog)),
            Key::Left => self.caret = self.caret.saturating_sub(1),
            Key::Right => self.caret = (self.caret + 1).min(len),
            Key::Home | Key::Up | Key::PageUp => self.caret = 0,
            Key::End | Key::Down | Key::PageDown => self.caret = len,
            Key::Backspace => {
                if self.caret > 0 {
                    self.caret -= 1;
                    let at = self.byte_index(self.caret);
                    self.text.remove(at);
                }
            }
            Key::Delete => {
                if self.caret < len {
                    let at = self.byte_index(self.caret);
                    self.text.remove(at);
                }
            }
            Key::SelectAll => {
                self.text.clear();
                self.caret = 0;
            }
        }
        // Every key stays in the box (no playback shortcuts while typing).
        Some(None)
    }

    fn text(&mut self, text: &str) -> Option<Action> {
        self.insert(text);
        None
    }

    fn context_menu(&mut self, _p: Pointer, _view: &View) -> Option<Action> {
        None
    }

    fn render(&self, skin: &Skin, _view: &View, canvas: &mut Bitmap) {
        let title = if self.play {
            "Play internet stream"
        } else {
            "Add internet stream"
        };
        frame(
            skin,
            canvas,
            title,
            self.focused,
            self.pressed == Some(Part::Close),
        );
        let style = &skin.playlist_style;
        let all = Rect::new(0, 0, WIDTH, PROMPT_HEIGHT);
        draw_list_text(
            canvas,
            8,
            18,
            "Address (http:// or https://, .pls and .m3u work too):",
            style.normal,
            all,
        );
        canvas.fill(FIELD, mix(style.normal_bg, style.selected_bg, 0.35));
        canvas.frame(FIELD, mix(style.normal_bg, style.normal, 0.6));
        let start = self.scroll();
        let shown: String = self.text.chars().skip(start).collect();
        let inner = Rect::new(FIELD.x + 1, FIELD.y + 1, FIELD.w - 2, FIELD.h - 2);
        draw_list_text(
            canvas,
            FIELD.x + 3,
            FIELD.y + 2,
            &shown,
            style.current,
            inner,
        );
        if self.focused && (self.clock.as_millis() / 500).is_multiple_of(2) {
            let before: String = self
                .text
                .chars()
                .skip(start)
                .take(self.caret - start)
                .collect();
            let x = FIELD.x + 3 + list_text_width(&before);
            canvas.fill(Rect::new(x, FIELD.y + 2, 1, FIELD.h - 4), style.current);
        }
        button(skin, canvas, OK, "OK", self.pressed == Some(Part::Ok));
        button(
            skin,
            canvas,
            CANCEL,
            "Cancel",
            self.pressed == Some(Part::Cancel),
        );
    }
}

/// One line of the preferences window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    Crossfade,
    ReplayGain,
    Preamp,
    Visualizer,
    Bars,
    Peaks,
    Falloff,
    OnTop,
    Snap,
    MediaControls,
}

const SETTINGS: [Setting; 10] = [
    Setting::Crossfade,
    Setting::ReplayGain,
    Setting::Preamp,
    Setting::Visualizer,
    Setting::Bars,
    Setting::Peaks,
    Setting::Falloff,
    Setting::OnTop,
    Setting::Snap,
    Setting::MediaControls,
];

const CROSSFADE_STEPS: [u8; 9] = [0, 1, 2, 3, 4, 5, 6, 8, 10];
const PREAMP_STEPS: [i8; 7] = [-6, -3, 0, 3, 6, 9, 12];

/// The option after (or before, with `dir` -1) `current`.
fn cycle<T: PartialEq + Copy>(options: &[T], current: T, dir: i32) -> T {
    let n = options.len() as i32;
    let i = options.iter().position(|&o| o == current).unwrap_or(0) as i32;
    options[(i + dir).rem_euclid(n) as usize]
}

fn on_off(value: bool) -> String {
    if value { "On" } else { "Off" }.into()
}

impl Setting {
    fn label(self) -> &'static str {
        match self {
            Setting::Crossfade => "Crossfade between tracks",
            Setting::ReplayGain => "ReplayGain",
            Setting::Preamp => "ReplayGain preamp",
            Setting::Visualizer => "Visualizer",
            Setting::Bars => "Analyzer bars",
            Setting::Peaks => "Analyzer peaks",
            Setting::Falloff => "Analyzer falloff",
            Setting::OnTop => "Always on top",
            Setting::Snap => "Snap windows together",
            Setting::MediaControls => "System media keys and overlay",
        }
    }

    fn value(self, p: &Preferences) -> String {
        match self {
            Setting::Crossfade if p.crossfade_secs == 0 => "Off".into(),
            Setting::Crossfade => format!("{} s", p.crossfade_secs),
            Setting::ReplayGain => match p.replay_gain {
                GainMode::Off => "Off",
                GainMode::Track => "Track",
                GainMode::Album => "Album",
            }
            .into(),
            Setting::Preamp => format!("{:+} dB", p.replay_gain_preamp_db),
            Setting::Visualizer => match p.vis.mode {
                VisMode::Spectrum => "Spectrum",
                VisMode::Oscilloscope => "Oscilloscope",
                VisMode::Off => "Off",
            }
            .into(),
            Setting::Bars => if p.vis.thick_bars { "Thick" } else { "Thin" }.into(),
            Setting::Peaks => on_off(p.vis.peaks),
            Setting::Falloff => match p.vis.falloff {
                Falloff::Slow => "Slow",
                Falloff::Medium => "Medium",
                Falloff::Fast => "Fast",
            }
            .into(),
            Setting::OnTop => on_off(p.always_on_top),
            Setting::Snap => on_off(p.snap_windows),
            Setting::MediaControls => on_off(p.system_media_controls),
        }
    }

    fn step(self, p: &Preferences, dir: i32) -> Preferences {
        let mut p = *p;
        match self {
            Setting::Crossfade => p.crossfade_secs = cycle(&CROSSFADE_STEPS, p.crossfade_secs, dir),
            Setting::ReplayGain => {
                p.replay_gain = cycle(
                    &[GainMode::Off, GainMode::Track, GainMode::Album],
                    p.replay_gain,
                    dir,
                );
            }
            Setting::Preamp => {
                p.replay_gain_preamp_db = cycle(&PREAMP_STEPS, p.replay_gain_preamp_db, dir);
            }
            Setting::Visualizer => {
                p.vis.mode = cycle(
                    &[VisMode::Spectrum, VisMode::Oscilloscope, VisMode::Off],
                    p.vis.mode,
                    dir,
                );
            }
            Setting::Bars => p.vis.thick_bars = !p.vis.thick_bars,
            Setting::Peaks => p.vis.peaks = !p.vis.peaks,
            Setting::Falloff => {
                p.vis.falloff = cycle(
                    &[Falloff::Slow, Falloff::Medium, Falloff::Fast],
                    p.vis.falloff,
                    dir,
                );
            }
            Setting::OnTop => p.always_on_top = !p.always_on_top,
            Setting::Snap => p.snap_windows = !p.snap_windows,
            Setting::MediaControls => p.system_media_controls = !p.system_media_controls,
        }
        p
    }
}

const ROWS_TOP: i32 = 18;
const PREFS_HEIGHT: i32 = ROWS_TOP + SETTINGS.len() as i32 * ROW + 24;
const DONE: Rect = Rect::new(WIDTH - 58, PREFS_HEIGHT - 19, 50, 13);

/// The preferences window: click a line for its next value, right-click for the previous.
#[derive(Debug, Clone, Default)]
pub struct PrefsWindow {
    focused: bool,
    hover: Option<usize>,
    pressed: Option<Part>,
}

impl PrefsWindow {
    pub fn new() -> Self {
        Self::default()
    }

    fn part_at(&self, x: i32, y: i32) -> Option<Part> {
        if CLOSE.contains(x, y) {
            return Some(Part::Close);
        }
        if TITLE.contains(x, y) {
            return Some(Part::Title);
        }
        if DONE.contains(x, y) {
            return Some(Part::Cancel);
        }
        let row = (y - ROWS_TOP).div_euclid(ROW);
        (x > 2 && x < WIDTH - 2 && y >= ROWS_TOP && (row as usize) < SETTINGS.len())
            .then_some(Part::Row(row as usize))
    }
}

impl Pane for PrefsWindow {
    fn size(&self) -> (i32, i32) {
        (WIDTH, PREFS_HEIGHT)
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn pointer_down(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        match self.part_at(p.x, p.y)? {
            Part::Title => Some(Action::DragWindow),
            part => {
                self.pressed = Some(part);
                None
            }
        }
    }

    fn pointer_move(&mut self, p: Pointer, _view: &View) -> Option<Action> {
        self.hover = match self.part_at(p.x, p.y) {
            Some(Part::Row(i)) => Some(i),
            _ => None,
        };
        None
    }

    fn pointer_up(&mut self, p: Pointer, view: &View) -> Option<Action> {
        let pressed = self.pressed.take()?;
        if self.part_at(p.x, p.y) != Some(pressed) {
            return None;
        }
        match pressed {
            Part::Row(i) => Some(Action::SetPreferences(SETTINGS[i].step(&view.prefs, 1))),
            Part::Close | Part::Cancel => Some(Action::CloseDialog),
            _ => None,
        }
    }

    fn wheel(&mut self, _lines: f32, _view: &View) -> Option<Action> {
        None
    }

    fn key(&mut self, key: Key, _shift: bool, _view: &View) -> Option<Option<Action>> {
        match key {
            Key::Escape | Key::Enter => Some(Some(Action::CloseDialog)),
            _ => None,
        }
    }

    fn context_menu(&mut self, p: Pointer, view: &View) -> Option<Action> {
        match self.part_at(p.x, p.y)? {
            Part::Row(i) => Some(Action::SetPreferences(SETTINGS[i].step(&view.prefs, -1))),
            _ => None,
        }
    }

    fn render(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        frame(
            skin,
            canvas,
            "ampli preferences",
            self.focused,
            self.pressed == Some(Part::Close),
        );
        let style = &skin.playlist_style;
        for (i, setting) in SETTINGS.iter().enumerate() {
            let y = ROWS_TOP + i as i32 * ROW;
            let row = Rect::new(2, y, WIDTH - 4, ROW);
            if self.hover == Some(i) || self.pressed == Some(Part::Row(i)) {
                canvas.fill(row, style.selected_bg);
            }
            draw_list_text(canvas, 8, y + 2, setting.label(), style.normal, row);
            let value = setting.value(&view.prefs);
            let x = WIDTH - 8 - list_text_width(&value);
            draw_list_text(canvas, x, y + 2, &value, style.current, row);
        }
        let hint = "Click: next value. Right-click: previous.";
        draw_list_text(
            canvas,
            8,
            DONE.y + 2,
            hint,
            mix(style.normal_bg, style.normal, 0.6),
            Rect::new(0, 0, DONE.x - 4, PREFS_HEIGHT),
        );
        button(
            skin,
            canvas,
            DONE,
            "Close",
            self.pressed == Some(Part::Cancel),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_keys(w: &mut PromptWindow, keys: &[Key]) {
        let view = View::default();
        for &k in keys {
            w.key(k, false, &view);
        }
    }

    #[test]
    fn the_url_box_edits_and_submits() {
        let mut w = PromptWindow::new();
        w.open(true, "  http://radio  ");
        assert_eq!(w.value(), "http://radio");
        Pane::text(&mut w, ".example/live\nignored");
        assert_eq!(w.value(), "http://radio.example/live");
        type_keys(
            &mut w,
            &[Key::Home, Key::Right, Key::Right, Key::Right, Key::Right],
        );
        Pane::text(&mut w, "s");
        type_keys(&mut w, &[Key::End, Key::Backspace]);
        assert_eq!(w.value(), "https://radio.example/liv");
        let view = View::default();
        assert_eq!(
            w.key(Key::Enter, false, &view),
            Some(Some(Action::UrlEntered {
                url: "https://radio.example/liv".into(),
                play: true
            }))
        );
        assert_eq!(
            w.key(Key::Escape, false, &view),
            Some(Some(Action::CloseDialog))
        );
        // Typing never leaks to the global shortcuts.
        assert_eq!(w.key(Key::Up, false, &view), Some(None));
        w.open(false, "");
        assert_eq!(w.key(Key::Enter, false, &view), Some(None), "empty");
    }

    #[test]
    fn preferences_cycle_both_ways() {
        let p = Preferences::default();
        let next = Setting::Crossfade.step(&p, 1);
        assert_eq!(next.crossfade_secs, 1);
        assert_eq!(Setting::Crossfade.step(&p, -1).crossfade_secs, 10);
        assert_eq!(
            Setting::ReplayGain.step(&p, -1).replay_gain,
            GainMode::Album
        );
        assert!(!Setting::Snap.step(&p, 1).snap_windows);

        let mut w = PrefsWindow::new();
        let view = View::default();
        let y = ROWS_TOP + ROW / 2;
        w.pointer_down(Pointer::at(100, y), &view);
        assert_eq!(
            w.pointer_up(Pointer::at(100, y), &view),
            Some(Action::SetPreferences(next))
        );
        assert_eq!(
            w.context_menu(Pointer::at(100, y), &view),
            Some(Action::SetPreferences(Setting::Crossfade.step(&p, -1)))
        );
        w.pointer_down(Pointer::at(DONE.x + 2, DONE.y + 2), &view);
        assert_eq!(
            w.pointer_up(Pointer::at(DONE.x + 2, DONE.y + 2), &view),
            Some(Action::CloseDialog)
        );
    }

    #[test]
    fn dialogs_render() {
        let skin = Skin::builtin();
        let view = View::default();
        let mut prompt = PromptWindow::new();
        prompt.open(
            false,
            "http://example.com/a/very/long/address/that/scrolls/in/the/field",
        );
        prompt.set_focused(true);
        let (w, h) = prompt.size();
        prompt.render(&skin, &view, &mut Bitmap::new(w, h, 0));
        let prefs = PrefsWindow::new();
        let (w, h) = prefs.size();
        prefs.render(&skin, &view, &mut Bitmap::new(w, h, 0));
    }
}
