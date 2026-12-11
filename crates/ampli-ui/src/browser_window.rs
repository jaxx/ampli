//! The browser: one dockable window for the online sources (station directories, podcasts,
//! the Internet Archive). A tab per source, a search field, a result list and buttons to play
//! or queue what is selected. Drawn in the dialogs' style: the skin's playlist colors and the
//! list font.

use std::collections::BTreeSet;
use std::time::Duration;

use ampli_skin::{
    Bitmap, LIST_FONT_HEIGHT, Rect, Skin, draw_list_text, ellipsize, list_text_width, mix,
};

use crate::dialog::{
    TITLE_HEIGHT, TextField, TitleGlyph, button, close_rect, frame, shade_rect, title_button,
};
use crate::view::{Action, BrowserView, Key, MenuKind, Pane, Pointer, View};

pub const MIN_WIDTH: i32 = 275;
pub const MIN_HEIGHT: i32 = 145;
/// The window grows in the playlist window's steps, so the two line up when docked.
pub const WIDTH_STEP: i32 = 25;
pub const HEIGHT_STEP: i32 = 29;
pub const SHADE_HEIGHT: i32 = TITLE_HEIGHT;
pub const ROW_HEIGHT: i32 = LIST_FONT_HEIGHT + 2;
const TAB_Y: i32 = 17;
const TAB_HEIGHT: i32 = 12;
const FIELD_Y: i32 = 32;
const HEADING_Y: i32 = 48;
const LIST_TOP: i32 = 59;
const BOTTOM: i32 = 20;
const BUTTON_WIDTH: i32 = 40;
const SCROLL_HANDLE_HEIGHT: i32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Title,
    Close,
    Shade,
    Tab(usize),
    Field,
    Search,
    List,
    ScrollBar,
    Back,
    Add,
    Play,
    Resize,
}

/// Where the keyboard goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Focus {
    #[default]
    Field,
    List,
}

#[derive(Debug, Clone, Default)]
pub struct BrowserWindow {
    /// Extra size in steps beyond the minimum.
    pub width_steps: i32,
    pub height_steps: i32,
    pub shade: bool,
    focused: bool,
    field: TextField,
    focus: Focus,
    /// The list revision the selection and scrolling belong to.
    revision: u64,
    scroll: usize,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    pressed: Option<Part>,
}

impl BrowserWindow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn width(&self) -> i32 {
        MIN_WIDTH + WIDTH_STEP * self.width_steps.max(0)
    }

    pub fn height(&self) -> i32 {
        MIN_HEIGHT + HEIGHT_STEP * self.height_steps.max(0)
    }

    /// Sets the size from a requested pixel size, rounding to whole steps.
    pub fn resize_to(&mut self, w: i32, h: i32) {
        let steps = |extra: i32, step: i32| ((extra as f32 / step as f32).round() as i32).max(0);
        self.width_steps = steps(w - MIN_WIDTH, WIDTH_STEP);
        self.height_steps = steps(h - MIN_HEIGHT, HEIGHT_STEP);
    }

    /// The search text.
    pub fn query(&self) -> &str {
        self.field.value()
    }

    /// Selected rows, in order, for the list currently shown.
    pub fn selection(&self, view: &View) -> Vec<usize> {
        if self.revision != view.browser.revision {
            return Vec::new();
        }
        let len = view.browser.rows.len();
        self.selected.iter().copied().filter(|&i| i < len).collect()
    }

    /// Forgets selection and scrolling when the list was replaced.
    fn sync(&mut self, view: &View) {
        if self.revision != view.browser.revision {
            self.revision = view.browser.revision;
            self.scroll = 0;
            self.selected.clear();
            self.anchor = None;
            self.cursor = None;
        }
    }

    /// Scroll position for drawing (the list may have been replaced since the last event).
    fn shown_scroll(&self, view: &View) -> usize {
        if self.revision == view.browser.revision {
            self.scroll
        } else {
            0
        }
    }

    fn field_rect(&self) -> Rect {
        Rect::new(4, FIELD_Y, self.width() - 62, 13)
    }

    fn search_rect(&self) -> Rect {
        Rect::new(self.width() - 54, FIELD_Y, 50, 13)
    }

    fn list_rect(&self) -> Rect {
        Rect::new(
            4,
            LIST_TOP,
            self.width() - 17,
            self.height() - LIST_TOP - BOTTOM,
        )
    }

    fn scroll_track(&self) -> Rect {
        let list = self.list_rect();
        Rect::new(list.x + list.w + 2, list.y, 7, list.h)
    }

    /// The bottom-bar buttons from the right: play, add, back.
    fn button_rect(&self, slot: i32) -> Rect {
        let x = self.width() - 14 - (slot + 1) * BUTTON_WIDTH - slot * 4;
        Rect::new(x, self.height() - 17, BUTTON_WIDTH, 13)
    }

    fn resize_rect(&self) -> Rect {
        Rect::new(self.width() - 12, self.height() - 12, 12, 12)
    }

    /// Tab rectangles, one per source, left to right.
    fn tab_rects(&self, sources: &[String]) -> Vec<Rect> {
        let mut x = 4;
        sources
            .iter()
            .map(|name| {
                let w = list_text_width(name) + 12;
                let r = Rect::new(x, TAB_Y, w, TAB_HEIGHT);
                x += w + 2;
                r
            })
            .collect()
    }

    fn visible_rows(&self) -> usize {
        ((self.list_rect().h - 2) / ROW_HEIGHT).max(1) as usize
    }

    fn part_at(&self, x: i32, y: i32, view: &View) -> Option<Part> {
        let w = self.width();
        if close_rect(w).contains(x, y) {
            return Some(Part::Close);
        }
        if shade_rect(w).contains(x, y) {
            return Some(Part::Shade);
        }
        if Rect::new(0, 0, w, TITLE_HEIGHT).contains(x, y) {
            return Some(Part::Title);
        }
        if self.shade {
            return None;
        }
        if let Some(i) = self
            .tab_rects(&view.browser.sources)
            .iter()
            .position(|r| r.contains(x, y))
        {
            return Some(Part::Tab(i));
        }
        let browser = &view.browser;
        let parts = [
            (self.field_rect(), Part::Field, true),
            (self.search_rect(), Part::Search, true),
            (self.list_rect(), Part::List, true),
            (self.scroll_track(), Part::ScrollBar, true),
            (self.resize_rect(), Part::Resize, true),
            (self.button_rect(0), Part::Play, true),
            (self.button_rect(1), Part::Add, true),
            (self.button_rect(2), Part::Back, browser.can_go_back),
        ];
        parts
            .into_iter()
            .find(|&(r, _, shown)| shown && r.contains(x, y))
            .map(|(_, part, _)| part)
    }

    fn row_at(&self, y: i32, len: usize) -> Option<usize> {
        let offset = y - self.list_rect().y - 1;
        if offset < 0 {
            return None;
        }
        let row = self.scroll + (offset / ROW_HEIGHT) as usize;
        (row < len).then_some(row)
    }

    fn max_scroll(&self, len: usize) -> usize {
        len.saturating_sub(self.visible_rows())
    }

    fn scroll_by(&mut self, rows: isize, len: usize) {
        self.scroll = self
            .scroll
            .saturating_add_signed(rows)
            .min(self.max_scroll(len));
    }

    fn reveal(&mut self, row: usize, len: usize) {
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + self.visible_rows() {
            self.scroll = row + 1 - self.visible_rows();
        }
        self.scroll = self.scroll.min(self.max_scroll(len));
    }

    fn scroll_to_pointer(&mut self, y: i32, len: usize) {
        let track = self.scroll_track();
        let travel = (track.h - SCROLL_HANDLE_HEIGHT).max(1) as f32;
        let t = ((y - track.y - SCROLL_HANDLE_HEIGHT / 2) as f32 / travel).clamp(0.0, 1.0);
        self.scroll = (t * self.max_scroll(len) as f32).round() as usize;
    }

    fn select_only(&mut self, row: usize) {
        self.selected.clear();
        self.selected.insert(row);
        self.anchor = Some(row);
        self.cursor = Some(row);
    }

    fn list_down(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.focus = Focus::List;
        let len = view.browser.rows.len();
        let Some(row) = self.row_at(p.y, len) else {
            if !p.ctrl {
                self.selected.clear();
            }
            return None;
        };
        if p.clicks >= 2 {
            self.select_only(row);
            return Some(Action::BrowserOpen(row));
        }
        if p.shift {
            let anchor = self.anchor.unwrap_or(row);
            if !p.ctrl {
                self.selected.clear();
            }
            self.selected.extend(anchor.min(row)..=anchor.max(row));
        } else if p.ctrl {
            if !self.selected.remove(&row) {
                self.selected.insert(row);
            }
            self.anchor = Some(row);
        } else {
            self.selected.clear();
            self.selected.insert(row);
            self.anchor = Some(row);
        }
        self.cursor = Some(row);
        None
    }

    /// The rows the buttons act on: the selection, or the cursor row.
    fn targets(&self, view: &View) -> Vec<usize> {
        let selection = self.selection(view);
        if selection.is_empty() {
            self.cursor
                .filter(|&c| self.revision == view.browser.revision && c < view.browser.rows.len())
                .into_iter()
                .collect()
        } else {
            selection
        }
    }

    fn list_key(&mut self, key: Key, shift: bool, view: &View) -> Option<Option<Action>> {
        let browser = &view.browser;
        let len = browser.rows.len();
        let page = self.visible_rows().saturating_sub(1).max(1);
        let cursor = self.cursor.filter(|&c| c < len);
        let target = match key {
            Key::Escape => {
                self.focus = Focus::Field;
                return Some(None);
            }
            Key::Enter => return Some(cursor.map(Action::BrowserOpen)),
            Key::Backspace => {
                return Some(browser.can_go_back.then_some(Action::BrowserBack));
            }
            Key::SelectAll => {
                self.selected = (0..len).collect();
                return Some(None);
            }
            Key::Delete => return Some(None),
            // Left and right keep seeking, as in the other windows.
            Key::Left | Key::Right => return None,
            _ if len == 0 => return Some(None),
            Key::Up if cursor == Some(0) => {
                self.focus = Focus::Field;
                return Some(None);
            }
            Key::Up => cursor.map_or(0, |c| c.saturating_sub(1)),
            Key::Down => cursor.map_or(0, |c| (c + 1).min(len - 1)),
            Key::PageUp => cursor.map_or(0, |c| c.saturating_sub(page)),
            Key::PageDown => cursor.map_or(0, |c| (c + page).min(len - 1)),
            Key::Home => 0,
            Key::End => len - 1,
        };
        if shift {
            let anchor = self.anchor.unwrap_or(target);
            self.selected = (anchor.min(target)..=anchor.max(target)).collect();
        } else {
            self.select_only(target);
        }
        self.cursor = Some(target);
        self.reveal(target, len);
        Some(None)
    }

    fn field_key(&mut self, key: Key, view: &View) -> Option<Option<Action>> {
        match key {
            Key::Enter => return Some(Some(Action::BrowserSearch(self.query().trim().into()))),
            Key::Escape => self.field.set(""),
            Key::Down | Key::PageDown => {
                if !view.browser.rows.is_empty() {
                    self.focus = Focus::List;
                    if self.cursor.is_none() {
                        self.select_only(0);
                        self.scroll = 0;
                    }
                }
            }
            Key::Up | Key::PageUp => {}
            other => {
                self.field.key(other);
            }
        }
        // Everything typed stays in the field.
        Some(None)
    }

    fn render_full(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let style = &skin.playlist_style;
        let browser = &view.browser;
        let (w, h) = (self.width(), self.height());
        let dim = mix(style.normal_bg, style.normal, 0.55);
        frame(
            skin,
            canvas,
            "ampli browser",
            self.focused,
            self.pressed == Some(Part::Close),
        );
        title_button(
            skin,
            canvas,
            shade_rect(w),
            TitleGlyph::Shade,
            self.focused,
            self.pressed == Some(Part::Shade),
        );

        // Tabs.
        for (i, (r, name)) in self
            .tab_rects(&browser.sources)
            .into_iter()
            .zip(browser.sources.iter())
            .enumerate()
        {
            let active = i == browser.source;
            if active {
                canvas.fill(r, style.selected_bg);
            }
            canvas.frame(r, mix(style.normal_bg, style.normal, 0.45));
            let color = if active { style.current } else { style.normal };
            draw_list_text(canvas, r.x + 6, r.y + 2, name, color, r);
        }

        // Search.
        let has_sources = !browser.sources.is_empty();
        self.field.render(
            skin,
            canvas,
            self.field_rect(),
            self.focused && self.focus == Focus::Field && has_sources,
            &browser.hint,
        );
        button(
            skin,
            canvas,
            self.search_rect(),
            "Search",
            self.pressed == Some(Part::Search),
        );
        let heading = Rect::new(4, HEADING_Y, w - 8, LIST_FONT_HEIGHT);
        draw_list_text(
            canvas,
            5,
            HEADING_Y,
            &ellipsize(&browser.heading, heading.w - 2),
            style.current,
            heading,
        );

        self.render_list(skin, view, canvas);

        // Bottom bar: status, then the buttons.
        let back = self.button_rect(2);
        let status_end = if browser.can_go_back {
            back.x - 4
        } else {
            self.button_rect(1).x - 4
        };
        let status = Rect::new(5, h - 15, status_end - 5, LIST_FONT_HEIGHT);
        draw_list_text(
            canvas,
            status.x,
            status.y,
            &ellipsize(&browser.status, status.w),
            dim,
            status,
        );
        let has_targets = !self.targets(view).is_empty();
        for (slot, label, part, enabled) in [
            (0, "Play", Part::Play, has_targets),
            (1, "Add", Part::Add, has_targets),
            (2, "Back", Part::Back, browser.can_go_back),
        ] {
            if slot == 2 && !browser.can_go_back {
                continue;
            }
            let r = self.button_rect(slot);
            button(skin, canvas, r, label, self.pressed == Some(part));
            if !enabled {
                // Dim a disabled button by redrawing its label in the faded color.
                let inner = Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2);
                canvas.fill(inner, mix(style.normal_bg, style.selected_bg, 0.5));
                let x = r.x + (r.w - list_text_width(label)) / 2;
                draw_list_text(canvas, x, r.y + 2, label, dim, r);
            }
        }

        // Resize grip: three diagonal lines.
        let grip = self.resize_rect();
        let ink = mix(style.normal_bg, style.normal, 0.5);
        for line in [3, 6, 9] {
            for i in 0..line {
                canvas.set(grip.x + 11 - i, grip.y + 11 - line + i + 1, ink);
            }
        }
    }

    fn render_list(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let style = &skin.playlist_style;
        let browser = &view.browser;
        let list = self.list_rect();
        let dim = mix(style.normal_bg, style.normal, 0.55);
        canvas.fill(list, mix(style.normal_bg, style.selected_bg, 0.15));
        canvas.frame(list, mix(style.normal_bg, style.normal, 0.3));
        let inner = Rect::new(list.x + 1, list.y + 1, list.w - 2, list.h - 2);
        let rows = &browser.rows;
        if rows.is_empty() {
            let message = if browser.sources.is_empty() {
                "There is nothing to browse yet."
            } else if browser.busy {
                "Loading..."
            } else {
                "Nothing found."
            };
            let x = list.x + (list.w - list_text_width(message)) / 2;
            draw_list_text(canvas, x, list.y + list.h / 2 - 4, message, dim, inner);
        }
        let current = self.revision == browser.revision;
        let scroll = self.shown_scroll(view);
        for (i, row) in rows
            .iter()
            .enumerate()
            .skip(scroll)
            .take(self.visible_rows() + 1)
        {
            let y = inner.y + (i - scroll) as i32 * ROW_HEIGHT;
            let line = clip(Rect::new(inner.x, y, inner.w, ROW_HEIGHT), inner);
            if current && self.selected.contains(&i) {
                canvas.fill(line, style.selected_bg);
            }
            if current && self.focused && self.focus == Focus::List && self.cursor == Some(i) {
                canvas.frame(line, style.normal);
            }
            if row.folder {
                // A small triangle: "opens".
                for dx in 0..3 {
                    for dy in dx..(7 - dx) {
                        let (px, py) = (inner.x + 2 + dx, y + 2 + dy);
                        if line.contains(px, py) {
                            canvas.set(px, py, style.normal);
                        }
                    }
                }
            }
            let right = inner.x + inner.w - 3;
            let detail = ellipsize(&row.detail, inner.w / 2);
            let detail_w = list_text_width(&detail);
            draw_list_text(canvas, right - detail_w, y + 1, &detail, dim, line);
            let left = inner.x + 8;
            let room = right - detail_w - 6 - left;
            draw_list_text(
                canvas,
                left,
                y + 1,
                &ellipsize(&row.title, room),
                style.normal,
                line,
            );
        }

        // Scroll bar.
        let track = self.scroll_track();
        canvas.fill(track, mix(style.normal_bg, style.selected_bg, 0.35));
        let max = self.max_scroll(rows.len());
        let t = if max == 0 {
            0.0
        } else {
            scroll as f32 / max as f32
        };
        let travel = (track.h - SCROLL_HANDLE_HEIGHT) as f32;
        let handle = Rect::new(
            track.x,
            track.y + (t * travel).round() as i32,
            track.w,
            SCROLL_HANDLE_HEIGHT,
        );
        let handle_color = if self.pressed == Some(Part::ScrollBar) {
            style.normal
        } else {
            mix(style.normal_bg, style.normal, 0.5)
        };
        canvas.fill(handle, handle_color);
    }

    fn render_shade(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let w = self.width();
        let browser = &view.browser;
        let mut title = String::from("Browse");
        if let Some(name) = browser.sources.get(browser.source) {
            title = format!("{title}: {name}");
        }
        if !browser.status.is_empty() {
            title = format!("{title} - {}", browser.status);
        }
        frame(
            skin,
            canvas,
            &title,
            self.focused,
            self.pressed == Some(Part::Close),
        );
        title_button(
            skin,
            canvas,
            shade_rect(w),
            TitleGlyph::Shade,
            self.focused,
            self.pressed == Some(Part::Shade),
        );
    }
}

fn clip(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let r = (a.x + a.w).min(b.x + b.w);
    let bottom = (a.y + a.h).min(b.y + b.h);
    Rect::new(x, y, (r - x).max(0), (bottom - y).max(0))
}

impl Pane for BrowserWindow {
    fn size(&self) -> (i32, i32) {
        (
            self.width(),
            if self.shade {
                SHADE_HEIGHT
            } else {
                self.height()
            },
        )
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn tick(&mut self, dt: Duration) {
        self.field.tick(dt);
    }

    fn pointer_down(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        let part = self.part_at(p.x, p.y, view)?;
        match part {
            Part::Title if p.clicks >= 2 => return Some(Action::ToggleShade),
            Part::Title => return Some(Action::DragWindow),
            Part::Resize => return Some(Action::ResizeWindow),
            Part::Field => {
                self.focus = Focus::Field;
                self.field.click(self.field_rect(), p.x);
                return None;
            }
            Part::List => {
                self.pressed = Some(part);
                return self.list_down(p, view);
            }
            Part::ScrollBar => self.scroll_to_pointer(p.y, view.browser.rows.len()),
            _ => {}
        }
        self.pressed = Some(part);
        None
    }

    fn pointer_move(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        if self.pressed == Some(Part::ScrollBar) {
            self.scroll_to_pointer(p.y, view.browser.rows.len());
        }
        None
    }

    fn pointer_up(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        let pressed = self.pressed.take()?;
        if self.part_at(p.x, p.y, view) != Some(pressed) {
            return None;
        }
        let targets = self.targets(view);
        match pressed {
            Part::Close => Some(Action::ToggleBrowser),
            Part::Shade => Some(Action::ToggleShade),
            Part::Tab(i) if i != view.browser.source => Some(Action::BrowserSource(i)),
            Part::Search => Some(Action::BrowserSearch(self.query().trim().into())),
            Part::Back => Some(Action::BrowserBack),
            Part::Play if !targets.is_empty() => Some(Action::BrowserPlay(targets)),
            Part::Add if !targets.is_empty() => Some(Action::BrowserAdd(targets)),
            _ => None,
        }
    }

    fn wheel(&mut self, lines: f32, view: &View) -> Option<Action> {
        self.sync(view);
        let rows = (-lines * 3.0).round() as isize;
        self.scroll_by(rows, view.browser.rows.len());
        None
    }

    fn key(&mut self, key: Key, shift: bool, view: &View) -> Option<Option<Action>> {
        self.sync(view);
        if self.shade || view.browser.sources.is_empty() {
            return None;
        }
        match self.focus {
            Focus::Field => self.field_key(key, view),
            Focus::List => self.list_key(key, shift, view),
        }
    }

    fn takes_text(&self) -> bool {
        !self.shade
    }

    fn text(&mut self, text: &str) -> Option<Action> {
        self.focus = Focus::Field;
        self.field.insert(text);
        None
    }

    fn context_menu(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        let on_list = self.part_at(p.x, p.y, view) == Some(Part::List);
        if !on_list {
            return Some(Action::OpenMenu(MenuKind::Context));
        }
        // Below the rows: the list's own menu (e.g. importing podcasts), with nothing selected.
        let Some(row) = self.row_at(p.y, view.browser.rows.len()) else {
            self.selected.clear();
            self.cursor = None;
            return Some(Action::OpenMenu(MenuKind::BrowserItems));
        };
        self.focus = Focus::List;
        if !self.selected.contains(&row) {
            self.select_only(row);
        }
        self.cursor = Some(row);
        Some(Action::OpenMenu(MenuKind::BrowserItems))
    }

    fn render(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        if self.shade {
            self.render_shade(skin, view, canvas);
        } else {
            self.render_full(skin, view, canvas);
        }
    }
}

/// For tests and the snapshot tool: a browser showing `n` made-up rows.
#[doc(hidden)]
pub fn sample_view(n: usize) -> BrowserView {
    use crate::view::BrowserRow;
    BrowserView {
        sources: ["Radio", "Podcasts", "Archive"]
            .map(String::from)
            .into_iter()
            .collect(),
        source: 0,
        heading: "Top stations".into(),
        rows: (0..n)
            .map(|i| BrowserRow {
                title: format!("Station number {i}"),
                detail: format!("{}k MP3", 64 + i * 32),
                folder: i % 4 == 3,
            })
            .collect(),
        revision: 1,
        busy: false,
        status: format!("{n} stations"),
        hint: "Station name or genre".into(),
        can_go_back: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(n: usize) -> View {
        View {
            browser: sample_view(n),
            ..View::default()
        }
    }

    fn row_y(row: usize) -> i32 {
        LIST_TOP + 1 + row as i32 * ROW_HEIGHT + 3
    }

    fn click(w: &mut BrowserWindow, p: Pointer, view: &View) -> Option<Action> {
        let a = w.pointer_down(p, view);
        let b = w.pointer_up(p, view);
        a.or(b)
    }

    #[test]
    fn typing_and_enter_search() {
        let view = view(0);
        let mut w = BrowserWindow::new();
        assert!(w.takes_text());
        w.text("jazz");
        assert_eq!(
            w.key(Key::Enter, false, &view),
            Some(Some(Action::BrowserSearch("jazz".into())))
        );
        // The field keeps every key, so typing never triggers playback shortcuts.
        assert_eq!(w.key(Key::Up, false, &view), Some(None));
        let search = w.search_rect();
        assert_eq!(
            click(&mut w, Pointer::at(search.x + 2, search.y + 2), &view),
            Some(Action::BrowserSearch("jazz".into()))
        );
    }

    #[test]
    fn list_selection_and_buttons() {
        let view = view(10);
        let mut w = BrowserWindow::new();
        let play = w.button_rect(0);
        assert_eq!(
            click(&mut w, Pointer::at(play.x + 2, play.y + 2), &view),
            None,
            "nothing selected"
        );
        click(&mut w, Pointer::at(40, row_y(1)), &view);
        let shift = Pointer {
            shift: true,
            ..Pointer::at(40, row_y(3))
        };
        click(&mut w, shift, &view);
        assert_eq!(w.selection(&view), vec![1, 2, 3]);
        assert_eq!(
            click(&mut w, Pointer::at(play.x + 2, play.y + 2), &view),
            Some(Action::BrowserPlay(vec![1, 2, 3]))
        );
        let add = w.button_rect(1);
        assert_eq!(
            click(&mut w, Pointer::at(add.x + 2, add.y + 2), &view),
            Some(Action::BrowserAdd(vec![1, 2, 3]))
        );
        let double = Pointer {
            clicks: 2,
            ..Pointer::at(40, row_y(4))
        };
        assert_eq!(click(&mut w, double, &view), Some(Action::BrowserOpen(4)));
    }

    #[test]
    fn keyboard_moves_between_field_and_list() {
        let view = view(30);
        let mut w = BrowserWindow::new();
        w.key(Key::Down, false, &view);
        assert_eq!(w.selection(&view), vec![0]);
        w.key(Key::End, false, &view);
        assert_eq!(w.selection(&view), vec![29]);
        assert_eq!(w.scroll, 30 - w.visible_rows());
        assert_eq!(
            w.key(Key::Enter, false, &view),
            Some(Some(Action::BrowserOpen(29)))
        );
        // Left and right still seek.
        assert_eq!(w.key(Key::Left, false, &view), None);
        w.key(Key::Home, false, &view);
        w.key(Key::Up, false, &view);
        w.text("x");
        assert_eq!(w.query(), "x");
    }

    #[test]
    fn a_new_list_resets_selection_and_scrolling() {
        let mut view = view(40);
        let mut w = BrowserWindow::new();
        w.key(Key::Down, false, &view);
        w.key(Key::End, false, &view);
        assert!(w.scroll > 0);
        view.browser.revision += 1;
        assert!(w.selection(&view).is_empty());
        assert_eq!(w.shown_scroll(&view), 0);
        w.wheel(0.0, &view);
        assert_eq!(w.scroll, 0);
    }

    #[test]
    fn tabs_back_and_close() {
        let mut view = view(3);
        view.browser.can_go_back = true;
        let mut w = BrowserWindow::new();
        let tabs = w.tab_rects(&view.browser.sources);
        assert_eq!(
            click(&mut w, Pointer::at(tabs[2].x + 3, tabs[2].y + 3), &view),
            Some(Action::BrowserSource(2))
        );
        assert_eq!(
            click(&mut w, Pointer::at(tabs[0].x + 3, tabs[0].y + 3), &view),
            None,
            "already shown"
        );
        let back = w.button_rect(2);
        assert_eq!(
            click(&mut w, Pointer::at(back.x + 2, back.y + 2), &view),
            Some(Action::BrowserBack)
        );
        let close = close_rect(w.width());
        assert_eq!(
            click(&mut w, Pointer::at(close.x + 2, close.y + 2), &view),
            Some(Action::ToggleBrowser)
        );
    }

    #[test]
    fn right_click_selects_and_opens_the_item_menu() {
        let view = view(5);
        let mut w = BrowserWindow::new();
        assert_eq!(
            w.context_menu(Pointer::at(40, row_y(2)), &view),
            Some(Action::OpenMenu(MenuKind::BrowserItems))
        );
        assert_eq!(w.selection(&view), vec![2]);
        assert_eq!(
            w.context_menu(Pointer::at(40, 5), &view),
            Some(Action::OpenMenu(MenuKind::Context))
        );
        // Below the rows: the list's menu, with nothing selected.
        assert_eq!(
            w.context_menu(Pointer::at(40, row_y(5)), &view),
            Some(Action::OpenMenu(MenuKind::BrowserItems))
        );
        assert!(w.selection(&view).is_empty());
    }

    #[test]
    fn renders_sizes_shade_and_empty_states() {
        let skin = Skin::builtin();
        let mut w = BrowserWindow::new();
        for view in [view(0), view(50), View::default()] {
            for (ws, hs) in [(0, 0), (4, 3)] {
                w.width_steps = ws;
                w.height_steps = hs;
                for shade in [false, true] {
                    w.shade = shade;
                    let (cw, ch) = w.size();
                    let mut canvas = Bitmap::new(cw, ch, 0);
                    w.render(&skin, &view, &mut canvas);
                }
            }
        }
        w.resize_to(10, 10);
        assert_eq!((w.width(), w.height()), (MIN_WIDTH, MIN_HEIGHT));
    }
}
