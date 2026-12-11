//! The playlist editor: a resizable, scrolling list with selection, drag-to-reorder, the
//! classic bottom-bar menus (add, remove, select, misc, list), running time and mini
//! transport.

use std::collections::HashSet;
use std::time::Duration;

use ampli_core::{EntryId, format_time};
use ampli_skin::sprites;
use ampli_skin::{
    Bitmap, LIST_FONT_HEIGHT, Rect, Skin, draw_list_text, ellipsize, list_text_width,
};

use crate::render::Renderer;
use crate::view::{Action, Key, MenuKind, Pane, PlaylistRow, Pointer, View};

pub const MIN_WIDTH: i32 = 275;
pub const MIN_HEIGHT: i32 = 116;
/// The window grows in steps of this many pixels.
pub const WIDTH_STEP: i32 = 25;
pub const HEIGHT_STEP: i32 = 29;
pub const SHADE_HEIGHT: i32 = 14;
const TOP: i32 = 20;
const BOTTOM: i32 = 38;
const LEFT: i32 = 12;
const RIGHT: i32 = 20;
pub const ROW_HEIGHT: i32 = LIST_FONT_HEIGHT + 2;
const SCROLL_HANDLE_HEIGHT: i32 = 18;

/// The bottom-bar menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuButton {
    Add,
    Remove,
    Select,
    Misc,
    List,
}

impl MenuButton {
    /// Items from top to bottom: (normal sprite x, sprite y).
    fn items(self) -> &'static [(i32, i32)] {
        match self {
            MenuButton::Add => &[(0, 111), (0, 130), (0, 149)],
            MenuButton::Remove => &[(54, 111), (54, 130), (54, 149), (54, 168)],
            MenuButton::Select => &[(104, 111), (104, 130), (104, 149)],
            MenuButton::Misc => &[(154, 111), (154, 130), (154, 149)],
            MenuButton::List => &[(204, 111), (204, 130), (204, 149)],
        }
    }

    fn bar_x(self) -> i32 {
        match self {
            MenuButton::Add => 48,
            MenuButton::Remove => 100,
            MenuButton::Select => 150,
            MenuButton::Misc => 200,
            MenuButton::List => 250,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    TitleBar,
    Close,
    Shade,
    List,
    ScrollBar,
    ScrollUp,
    ScrollDown,
    Menu(MenuButton),
    /// Mini transport: previous, play, pause, stop, next, eject.
    Mini(usize),
    Resize,
}

/// An open bottom-bar menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenMenu {
    button: MenuButton,
    hover: Option<usize>,
    /// Stays open after the button is released (it was clicked, not dragged).
    sticky: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PlaylistWindow {
    /// Extra size in steps beyond the minimum.
    pub width_steps: i32,
    pub height_steps: i32,
    pub shade: bool,
    pub focused: bool,
    /// First visible row.
    scroll: usize,
    selected: HashSet<EntryId>,
    /// Row shift-clicks extend from, and keyboard navigation moves.
    anchor: Option<EntryId>,
    cursor: Option<EntryId>,
    pressed: Option<Control>,
    /// Row under the pointer while dragging selected rows.
    drag_row: Option<usize>,
    menu: Option<OpenMenu>,
}

impl PlaylistWindow {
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

    fn list_rect(&self) -> Rect {
        Rect::new(
            LEFT,
            TOP,
            self.width() - LEFT - RIGHT,
            self.height() - TOP - BOTTOM,
        )
    }

    fn visible_rows(&self) -> usize {
        ((self.list_rect().h - 4) / ROW_HEIGHT).max(1) as usize
    }

    fn scroll_track(&self) -> Rect {
        Rect::new(self.width() - 15, TOP, 8, self.height() - TOP - BOTTOM)
    }

    fn close_rect(&self) -> Rect {
        Rect::new(self.width() - 11, 3, 9, 9)
    }

    fn shade_rect(&self) -> Rect {
        Rect::new(self.width() - 21, 3, 9, 9)
    }

    fn menu_button_rect(&self, button: MenuButton) -> Rect {
        let y = self.height() - 30;
        let x = match button {
            MenuButton::Add => 14,
            MenuButton::Remove => 43,
            MenuButton::Select => 72,
            MenuButton::Misc => 101,
            MenuButton::List => self.width() - 44,
        };
        Rect::new(
            x,
            y,
            sprites::PL_MENU_ITEM_WIDTH,
            sprites::PL_MENU_ITEM_HEIGHT,
        )
    }

    /// Item `i` (0 = top) of an open menu. The bottom item covers the button.
    fn menu_item_rect(&self, button: MenuButton, i: usize) -> Rect {
        let b = self.menu_button_rect(button);
        let n = button.items().len();
        Rect::new(b.x, b.y - (n - 1 - i) as i32 * b.h, b.w, b.h)
    }

    fn menu_item_at(&self, button: MenuButton, x: i32, y: i32) -> Option<usize> {
        (0..button.items().len()).find(|&i| self.menu_item_rect(button, i).contains(x, y))
    }

    fn mini_rect(&self, i: usize) -> Rect {
        Rect::new(
            self.width() - 147 + 10 * i as i32,
            self.height() - 16,
            10,
            10,
        )
    }

    pub fn control_at(&self, x: i32, y: i32) -> Option<Control> {
        let (w, h) = (self.width(), self.height());
        if self.close_rect().contains(x, y) {
            return Some(Control::Close);
        }
        if self.shade_rect().contains(x, y) {
            return Some(Control::Shade);
        }
        if self.shade {
            return Rect::new(0, 0, w, SHADE_HEIGHT)
                .contains(x, y)
                .then_some(Control::TitleBar);
        }
        if Rect::new(0, 0, w, TOP).contains(x, y) {
            return Some(Control::TitleBar);
        }
        if self.list_rect().contains(x, y) {
            return Some(Control::List);
        }
        if self.scroll_track().contains(x, y) {
            return Some(Control::ScrollBar);
        }
        for button in [
            MenuButton::Add,
            MenuButton::Remove,
            MenuButton::Select,
            MenuButton::Misc,
            MenuButton::List,
        ] {
            if self.menu_button_rect(button).contains(x, y) {
                return Some(Control::Menu(button));
            }
        }
        if let Some(i) = (0..6).find(|&i| self.mini_rect(i).contains(x, y)) {
            return Some(Control::Mini(i));
        }
        if Rect::new(w - 15, h - 36, 8, 5).contains(x, y) {
            return Some(Control::ScrollUp);
        }
        if Rect::new(w - 15, h - 30, 8, 5).contains(x, y) {
            return Some(Control::ScrollDown);
        }
        if Rect::new(w - 20, h - 20, 20, 20).contains(x, y) {
            return Some(Control::Resize);
        }
        None
    }

    /// The row index under a list position, if any.
    fn row_at(&self, y: i32, len: usize) -> Option<usize> {
        let offset = y - self.list_rect().y - 2;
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

    /// Scrolls just enough to show `row`.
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

    pub fn is_selected(&self, id: EntryId) -> bool {
        self.selected.contains(&id)
    }

    /// Selected entries in display order.
    pub fn selection(&self, rows: &[PlaylistRow]) -> Vec<EntryId> {
        rows.iter()
            .map(|r| r.id)
            .filter(|id| self.selected.contains(id))
            .collect()
    }

    fn select_range(&mut self, rows: &[PlaylistRow], from: usize, to: usize) {
        let (a, b) = (from.min(to), from.max(to));
        self.selected.extend(rows[a..=b].iter().map(|r| r.id));
    }

    fn select_menu_item(&mut self, button: MenuButton, item: usize, view: &View) -> Option<Action> {
        let rows = &view.playlist.rows;
        let selection = self.selection(rows);
        match (button, item) {
            (MenuButton::Add, 0) => Some(Action::AddUrl),
            (MenuButton::Add, 1) => Some(Action::AddFolder),
            (MenuButton::Add, _) => Some(Action::AddFiles),
            (MenuButton::Remove, 0) => Some(Action::ClearPlaylist),
            (MenuButton::Remove, 1) => Some(Action::CropEntries(selection)),
            (MenuButton::Remove, 2) => {
                self.selected.clear();
                Some(Action::RemoveEntries(selection))
            }
            (MenuButton::Remove, _) => Some(Action::OpenMenu(MenuKind::PlaylistRemoveMisc)),
            (MenuButton::Select, 0) => {
                let all: HashSet<EntryId> = rows.iter().map(|r| r.id).collect();
                self.selected = all.difference(&self.selected).copied().collect();
                None
            }
            (MenuButton::Select, 1) => {
                self.selected.clear();
                None
            }
            (MenuButton::Select, _) => {
                self.selected = rows.iter().map(|r| r.id).collect();
                None
            }
            (MenuButton::Misc, 0) => Some(Action::OpenMenu(MenuKind::PlaylistSort)),
            (MenuButton::Misc, 1) => Some(Action::FileInfo(selection)),
            (MenuButton::Misc, _) => Some(Action::OpenMenu(MenuKind::Options)),
            (MenuButton::List, 0) => Some(Action::NewPlaylist),
            (MenuButton::List, 1) => Some(Action::SavePlaylist),
            (MenuButton::List, _) => Some(Action::LoadPlaylist),
        }
    }

    fn list_down(&mut self, p: Pointer, view: &View) -> Option<Action> {
        let rows = &view.playlist.rows;
        let Some(row) = self.row_at(p.y, rows.len()) else {
            if !p.ctrl {
                self.selected.clear();
            }
            return None;
        };
        let id = rows[row].id;
        if p.clicks >= 2 {
            self.selected.clear();
            self.selected.insert(id);
            return Some(Action::PlayEntry(id));
        }
        if p.shift {
            let anchor = self
                .anchor
                .and_then(|a| rows.iter().position(|r| r.id == a))
                .unwrap_or(row);
            if !p.ctrl {
                self.selected.clear();
            }
            self.select_range(rows, anchor, row);
        } else if p.ctrl {
            if !self.selected.remove(&id) {
                self.selected.insert(id);
            }
            self.anchor = Some(id);
        } else {
            if !self.selected.contains(&id) {
                self.selected.clear();
                self.selected.insert(id);
            }
            self.anchor = Some(id);
            // Pressing on a selected row starts moving the selection.
            self.drag_row = Some(row);
        }
        self.cursor = Some(id);
        None
    }

    fn list_drag(&mut self, p: Pointer, view: &View) -> Option<Action> {
        let len = view.playlist.rows.len();
        let from = self.drag_row?;
        let list = self.list_rect();
        // Past the edges: scroll and move one row at a time.
        let to = if p.y < list.y {
            self.scroll_by(-1, len);
            from.saturating_sub(1)
        } else if p.y >= list.y + list.h {
            self.scroll_by(1, len);
            (from + 1).min(len.saturating_sub(1))
        } else {
            self.row_at(p.y, len).unwrap_or(len.saturating_sub(1))
        };
        let delta = to as isize - from as isize;
        if delta == 0 {
            return None;
        }
        let selection = self.selection(&view.playlist.rows);
        // Mirror the playlist's own clamping so the drag row stays on the moved block.
        let positions: Vec<usize> = view
            .playlist
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| self.selected.contains(&r.id))
            .map(|(i, _)| i)
            .collect();
        let (first, last) = (*positions.first()?, *positions.last()?);
        let delta = delta.clamp(-(first as isize), (len - 1 - last) as isize);
        if delta == 0 {
            return None;
        }
        self.drag_row = Some(from.saturating_add_signed(delta));
        Some(Action::MoveEntries(selection, delta))
    }

    fn render_full(&self, r: &mut Renderer, view: &View) {
        let (w, h) = (self.width(), self.height());
        let active = usize::from(self.focused);
        // Title bar: tiles, centered title, corners.
        r.tile(sprites::PL_TOP_TILE[active], Rect::new(25, 0, w - 50, TOP));
        r.draw(sprites::PL_TOP_TITLE[active], (w - 100) / 2, 0);
        r.draw(sprites::PL_TOP_LEFT[active], 0, 0);
        r.draw(sprites::PL_TOP_RIGHT[active], w - 25, 0);
        if self.pressed == Some(Control::Close) {
            let c = self.close_rect();
            r.draw(sprites::PL_CLOSE_PRESSED, c.x, c.y);
        }
        if self.pressed == Some(Control::Shade) {
            let s = self.shade_rect();
            r.draw(sprites::PL_SHADE_PRESSED, s.x, s.y);
        }
        // Sides.
        let middle = h - TOP - BOTTOM;
        r.tile(sprites::PL_LEFT_TILE, Rect::new(0, TOP, LEFT, middle));
        r.tile(
            sprites::PL_RIGHT_TILE,
            Rect::new(w - RIGHT, TOP, RIGHT, middle),
        );
        // Bottom bar.
        let by = h - BOTTOM;
        r.tile(sprites::PL_BOTTOM_TILE, Rect::new(125, by, w - 275, BOTTOM));
        if w >= MIN_WIDTH + 3 * WIDTH_STEP {
            r.draw(sprites::PL_VISUALIZER, w - 225, by);
        }
        r.draw(sprites::PL_BOTTOM_LEFT, 0, by);
        r.draw(sprites::PL_BOTTOM_RIGHT, w - 150, by);

        self.render_list(r, view);
        self.render_scrollbar(r, view.playlist.rows.len());
        self.render_times(r, view);
        if let Some(menu) = self.menu {
            self.render_menu(r, menu);
        }
    }

    fn render_list(&self, r: &mut Renderer, view: &View) {
        let style = &r.skin.playlist_style;
        let (normal, current, normal_bg, selected_bg) = (
            style.normal,
            style.current,
            style.normal_bg,
            style.selected_bg,
        );
        let list = self.list_rect();
        r.canvas.fill(list, normal_bg);
        let rows = &view.playlist.rows;
        let digits = rows.len().max(1).to_string().len();
        for (i, row) in rows
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(self.visible_rows() + 1)
        {
            let y = list.y + 2 + (i - self.scroll) as i32 * ROW_HEIGHT;
            let line = Rect::new(list.x, y, list.w, ROW_HEIGHT).intersect(list);
            if self.selected.contains(&row.id) {
                r.canvas.fill(line, selected_bg);
            }
            if self.focused && self.cursor == Some(row.id) {
                r.canvas.frame(line, normal);
            }
            let color = if view.playlist.current == Some(row.id) {
                current
            } else {
                normal
            };
            let time = row.duration.map(format_time).unwrap_or_default();
            let time_w = list_text_width(&time);
            let text_y = y + 1;
            let right = list.x + list.w - 3;
            draw_list_text(r.canvas, right - time_w, text_y, &time, color, line);
            let label = format!("{:>digits$}. {}", i + 1, row.title);
            let room = right - time_w - 6 - (list.x + 3);
            draw_list_text(
                r.canvas,
                list.x + 3,
                text_y,
                &ellipsize(&label, room),
                color,
                line,
            );
        }
    }

    fn render_scrollbar(&self, r: &mut Renderer, len: usize) {
        let track = self.scroll_track();
        let max = self.max_scroll(len);
        let t = if max == 0 {
            0.0
        } else {
            self.scroll as f32 / max as f32
        };
        let travel = (track.h - SCROLL_HANDLE_HEIGHT) as f32;
        r.button(
            sprites::PL_SCROLL_HANDLE,
            self.pressed == Some(Control::ScrollBar),
            track.x,
            track.y + (t * travel).round() as i32,
        );
    }

    fn render_times(&self, r: &mut Renderer, view: &View) {
        let (w, h) = (self.width(), self.height());
        let rows = &view.playlist.rows;
        let sum = |filter: &dyn Fn(&PlaylistRow) -> bool| {
            let mut total = Duration::ZERO;
            let mut unknown = false;
            for row in rows.iter().filter(|r| filter(r)) {
                match row.duration {
                    Some(d) => total += d,
                    None => unknown = true,
                }
            }
            format!("{}{}", format_time(total), if unknown { "+" } else { "" })
        };
        let selected = sum(&|row| self.selected.contains(&row.id));
        let total = sum(&|_| true);
        let clip = Rect::new(w - 143, h - 28, 90, 6);
        r.text_clipped(&format!("{selected}/{total}"), clip.x, clip.y, clip);
        if view.transport != crate::Transport::Stopped {
            let time = format_time(view.position);
            r.text_right(&time, w - 84, h - 15, 6);
        }
    }

    fn render_menu(&self, r: &mut Renderer, menu: OpenMenu) {
        let items = menu.button.items();
        for (i, &(x, y)) in items.iter().enumerate() {
            let rect = self.menu_item_rect(menu.button, i);
            r.button(
                sprites::pl_menu_item(x, y),
                menu.hover == Some(i),
                rect.x,
                rect.y,
            );
        }
        let top = self.menu_item_rect(menu.button, 0);
        r.draw(
            sprites::pl_menu_bar(menu.button.bar_x(), items.len() as i32),
            top.x - 3,
            top.y,
        );
    }

    fn render_shade(&self, r: &mut Renderer, view: &View) {
        let w = self.width();
        r.draw(sprites::PL_SHADE_LEFT, 0, 0);
        r.tile(
            sprites::PL_SHADE_TILE,
            Rect::new(25, 0, w - 75, SHADE_HEIGHT),
        );
        r.draw(
            sprites::PL_SHADE_RIGHT[usize::from(self.focused)],
            w - 50,
            0,
        );
        if self.pressed == Some(Control::Close) {
            let c = self.close_rect();
            r.draw(sprites::PL_CLOSE_PRESSED, c.x, c.y);
        }
        if self.pressed == Some(Control::Shade) {
            let s = self.shade_rect();
            r.draw(sprites::PL_UNSHADE_PRESSED, s.x, s.y);
        }
        let rows = &view.playlist.rows;
        let current = view
            .playlist
            .current
            .and_then(|id| rows.iter().position(|r| r.id == id));
        if let Some(i) = current {
            let row = &rows[i];
            let time = row.duration.map(format_time).unwrap_or_default();
            let time_x = w - 30 - time.chars().count() as i32 * sprites::GLYPH_WIDTH;
            r.text(&time, time_x, 4);
            let clip = Rect::new(5, 4, time_x - 10, sprites::GLYPH_HEIGHT);
            r.text_clipped(&format!("{}. {}", i + 1, row.title), 5, 4, clip);
        }
    }
}

trait Intersect {
    fn intersect(self, other: Rect) -> Rect;
}

impl Intersect for Rect {
    fn intersect(self, o: Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = (self.x + self.w).min(o.x + o.w);
        let b = (self.y + self.h).min(o.y + o.h);
        Rect::new(x, y, (r - x).max(0), (b - y).max(0))
    }
}

impl Pane for PlaylistWindow {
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

    fn pointer_down(&mut self, p: Pointer, view: &View) -> Option<Action> {
        // A sticky menu is open: a press on an item selects on release, anywhere else closes.
        if let Some(menu) = self.menu {
            match self.menu_item_at(menu.button, p.x, p.y) {
                Some(i) => {
                    self.menu = Some(OpenMenu {
                        hover: Some(i),
                        sticky: false,
                        ..menu
                    });
                    return None;
                }
                None => self.menu = None,
            }
        }
        let control = self.control_at(p.x, p.y)?;
        let len = view.playlist.rows.len();
        match control {
            Control::TitleBar if p.clicks >= 2 => return Some(Action::ToggleShade),
            Control::TitleBar => return Some(Action::DragWindow),
            Control::Resize => return Some(Action::ResizeWindow),
            Control::List => {
                self.pressed = Some(control);
                return self.list_down(p, view);
            }
            Control::ScrollBar => self.scroll_to_pointer(p.y, len),
            Control::ScrollUp => self.scroll_by(-1, len),
            Control::ScrollDown => self.scroll_by(1, len),
            Control::Menu(button) => {
                self.menu = Some(OpenMenu {
                    button,
                    hover: None,
                    sticky: false,
                });
            }
            _ => {}
        }
        self.pressed = Some(control);
        None
    }

    fn pointer_move(&mut self, p: Pointer, view: &View) -> Option<Action> {
        if let Some(button) = self.menu.map(|m| m.button) {
            let hover = self.menu_item_at(button, p.x, p.y);
            if let Some(menu) = &mut self.menu {
                menu.hover = hover;
            }
            return None;
        }
        match self.pressed? {
            Control::List => self.list_drag(p, view),
            Control::ScrollBar => {
                self.scroll_to_pointer(p.y, view.playlist.rows.len());
                None
            }
            _ => None,
        }
    }

    fn pointer_up(&mut self, p: Pointer, view: &View) -> Option<Action> {
        let pressed = self.pressed.take();
        self.drag_row = None;
        if let Some(menu) = self.menu {
            let item = self.menu_item_at(menu.button, p.x, p.y);
            let on_button = self.menu_button_rect(menu.button).contains(p.x, p.y);
            return match item {
                // Released on the button it was opened from, without dragging: keep it open.
                _ if on_button && !menu.sticky && menu.hover.is_none() => {
                    self.menu = Some(OpenMenu {
                        sticky: true,
                        ..menu
                    });
                    None
                }
                Some(i) => {
                    self.menu = None;
                    self.select_menu_item(menu.button, i, view)
                }
                None => {
                    self.menu = None;
                    None
                }
            };
        }
        let pressed = pressed?;
        if self.control_at(p.x, p.y) != Some(pressed) {
            return None;
        }
        match pressed {
            Control::Close => Some(Action::TogglePlaylist),
            Control::Shade => Some(Action::ToggleShade),
            Control::Mini(i) => Some(
                [
                    Action::Previous,
                    Action::Play,
                    Action::Pause,
                    Action::Stop,
                    Action::Next,
                    Action::Eject,
                ][i]
                    .clone(),
            ),
            _ => None,
        }
    }

    fn wheel(&mut self, lines: f32, view: &View) -> Option<Action> {
        let rows = (-lines * 3.0).round() as isize;
        self.scroll_by(rows, view.playlist.rows.len());
        None
    }

    fn key(&mut self, key: Key, shift: bool, view: &View) -> Option<Option<Action>> {
        let rows = &view.playlist.rows;
        if rows.is_empty() {
            return None;
        }
        let len = rows.len();
        let cursor = self
            .cursor
            .and_then(|c| rows.iter().position(|r| r.id == c));
        let page = self.visible_rows().saturating_sub(1).max(1);
        let target = match key {
            Key::Up => cursor.map_or(0, |c| c.saturating_sub(1)),
            Key::Down => cursor.map_or(0, |c| (c + 1).min(len - 1)),
            Key::PageUp => cursor.map_or(0, |c| c.saturating_sub(page)),
            Key::PageDown => cursor.map_or(0, |c| (c + page).min(len - 1)),
            Key::Home => 0,
            Key::End => len - 1,
            Key::Enter => {
                let id = self
                    .cursor
                    .or_else(|| self.selection(rows).first().copied());
                return Some(id.map(Action::PlayEntry));
            }
            Key::Delete => {
                let selection = self.selection(rows);
                self.selected.clear();
                return Some((!selection.is_empty()).then_some(Action::RemoveEntries(selection)));
            }
            Key::SelectAll => {
                self.selected = rows.iter().map(|r| r.id).collect();
                return Some(None);
            }
            Key::Left | Key::Right | Key::Backspace | Key::Escape => return None,
        };
        let id = rows[target].id;
        if shift {
            let anchor = self
                .anchor
                .and_then(|a| rows.iter().position(|r| r.id == a))
                .unwrap_or(target);
            self.selected.clear();
            self.select_range(rows, anchor, target);
        } else {
            self.selected.clear();
            self.selected.insert(id);
            self.anchor = Some(id);
        }
        self.cursor = Some(id);
        self.reveal(target, len);
        Some(None)
    }

    fn context_menu(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.menu = None;
        let rows = &view.playlist.rows;
        let on_list = !self.shade && self.control_at(p.x, p.y) == Some(Control::List);
        if !on_list {
            return Some(Action::OpenMenu(MenuKind::Context));
        }
        // Below the rows: the list's own menu (add, clear, sort), with nothing selected.
        let Some(row) = self.row_at(p.y, rows.len()) else {
            self.selected.clear();
            self.anchor = None;
            self.cursor = None;
            return Some(Action::OpenMenu(MenuKind::PlaylistItems));
        };
        // Like a file manager: right-clicking outside the selection selects that row.
        let id = rows[row].id;
        if !self.selected.contains(&id) {
            self.selected.clear();
            self.selected.insert(id);
            self.anchor = Some(id);
        }
        self.cursor = Some(id);
        Some(Action::OpenMenu(MenuKind::PlaylistItems))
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

/// For tests and the snapshot tool: a list of `n` rows.
#[doc(hidden)]
pub fn sample_rows(ids: &[EntryId]) -> Vec<PlaylistRow> {
    ids.iter()
        .enumerate()
        .map(|(i, &id)| PlaylistRow {
            id,
            title: format!("Artist {i} - Track number {i}"),
            duration: Some(Duration::from_secs(150 + i as u64 * 7)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ampli_core::{Location, Playlist, Track};
    use std::rc::Rc;

    fn view(n: usize) -> (View, Vec<EntryId>) {
        let mut pl = Playlist::new();
        let ids: Vec<EntryId> = (0..n)
            .map(|i| pl.push(Track::new(Location::File(format!("{i}.mp3").into()))))
            .collect();
        let mut view = View::default();
        view.playlist.rows = Rc::from(sample_rows(&ids));
        (view, ids)
    }

    fn row_y(row: usize) -> i32 {
        TOP + 2 + row as i32 * ROW_HEIGHT + 3
    }

    fn click(w: &mut PlaylistWindow, p: Pointer, view: &View) -> Option<Action> {
        let a = w.pointer_down(p, view);
        let b = w.pointer_up(p, view);
        a.or(b)
    }

    #[test]
    fn right_click_on_a_row_selects_it_and_below_the_rows_selects_nothing() {
        let (view, ids) = view(3);
        let mut w = PlaylistWindow::new();
        assert_eq!(
            w.context_menu(Pointer::at(50, row_y(1)), &view),
            Some(Action::OpenMenu(MenuKind::PlaylistItems))
        );
        assert_eq!(w.selection(&view.playlist.rows), vec![ids[1]]);
        // Below the last row: the list's menu (add, clear, sort), with nothing selected.
        assert_eq!(
            w.context_menu(Pointer::at(50, row_y(3)), &view),
            Some(Action::OpenMenu(MenuKind::PlaylistItems))
        );
        assert!(w.selection(&view.playlist.rows).is_empty());
        // Outside the list: the main menu.
        assert_eq!(
            w.context_menu(Pointer::at(50, 5), &view),
            Some(Action::OpenMenu(MenuKind::Context))
        );
    }

    #[test]
    fn click_ctrl_and_shift_selection() {
        let (view, ids) = view(10);
        let mut w = PlaylistWindow::new();
        click(&mut w, Pointer::at(50, row_y(1)), &view);
        assert_eq!(w.selection(&view.playlist.rows), vec![ids[1]]);
        let ctrl = Pointer {
            ctrl: true,
            ..Pointer::at(50, row_y(3))
        };
        click(&mut w, ctrl, &view);
        assert_eq!(w.selection(&view.playlist.rows), vec![ids[1], ids[3]]);
        let shift = Pointer {
            shift: true,
            ..Pointer::at(50, row_y(4))
        };
        click(&mut w, shift, &view);
        assert_eq!(
            w.selection(&view.playlist.rows),
            vec![ids[3], ids[4]],
            "shift extends from the last ctrl-clicked row"
        );
    }

    #[test]
    fn double_click_plays_and_delete_removes() {
        let (view, ids) = view(5);
        let mut w = PlaylistWindow::new();
        let double = Pointer {
            clicks: 2,
            ..Pointer::at(50, row_y(2))
        };
        assert_eq!(
            click(&mut w, double, &view),
            Some(Action::PlayEntry(ids[2]))
        );
        assert_eq!(
            w.key(Key::Delete, false, &view),
            Some(Some(Action::RemoveEntries(vec![ids[2]])))
        );
    }

    #[test]
    fn dragging_a_selected_row_moves_it() {
        let (view, ids) = view(6);
        let mut w = PlaylistWindow::new();
        assert_eq!(w.pointer_down(Pointer::at(50, row_y(1)), &view), None);
        assert_eq!(
            w.pointer_move(Pointer::at(50, row_y(3)), &view),
            Some(Action::MoveEntries(vec![ids[1]], 2))
        );
        // Further moves are relative to where the row now is.
        assert_eq!(w.pointer_move(Pointer::at(50, row_y(3)), &view), None);
        w.pointer_up(Pointer::at(50, row_y(3)), &view);
    }

    #[test]
    fn keyboard_navigation_scrolls_into_view() {
        let (view, ids) = view(50);
        let mut w = PlaylistWindow::new();
        w.key(Key::End, false, &view);
        assert_eq!(w.selection(&view.playlist.rows), vec![ids[49]]);
        assert_eq!(w.scroll, 50 - w.visible_rows());
        w.key(Key::Home, false, &view);
        assert_eq!(w.scroll, 0);
        w.key(Key::Down, true, &view);
        assert_eq!(w.selection(&view.playlist.rows), vec![ids[0], ids[1]]);
    }

    #[test]
    fn menus_open_on_press_and_select_on_release() {
        let (view, _) = view(3);
        let mut w = PlaylistWindow::new();
        let add = w.menu_button_rect(MenuButton::Add);
        // Press and drag up to the top item (URL), release there.
        w.pointer_down(Pointer::at(add.x + 5, add.y + 5), &view);
        let url = w.menu_item_rect(MenuButton::Add, 0);
        w.pointer_move(Pointer::at(url.x + 5, url.y + 5), &view);
        assert_eq!(
            w.pointer_up(Pointer::at(url.x + 5, url.y + 5), &view),
            Some(Action::AddUrl)
        );
        assert!(w.menu.is_none());
        // A click keeps it open; a second click on an item selects it.
        click(&mut w, Pointer::at(add.x + 5, add.y + 5), &view);
        assert!(w.menu.is_some());
        let dir = w.menu_item_rect(MenuButton::Add, 1);
        assert_eq!(
            click(&mut w, Pointer::at(dir.x + 5, dir.y + 5), &view),
            Some(Action::AddFolder)
        );
    }

    #[test]
    fn select_menu_and_resize_steps() {
        let (view, ids) = view(4);
        let mut w = PlaylistWindow::new();
        assert_eq!(w.select_menu_item(MenuButton::Select, 2, &view), None);
        assert_eq!(w.selection(&view.playlist.rows), ids);
        w.select_menu_item(MenuButton::Select, 0, &view);
        assert!(w.selection(&view.playlist.rows).is_empty());
        w.resize_to(340, 180);
        assert_eq!((w.width(), w.height()), (350, 174));
        w.resize_to(10, 10);
        assert_eq!((w.width(), w.height()), (MIN_WIDTH, MIN_HEIGHT));
    }

    #[test]
    fn renders_sizes_and_shade() {
        let (mut view, ids) = view(40);
        view.playlist.current = Some(ids[3]);
        let skin = Skin::builtin();
        let mut w = PlaylistWindow::new();
        for (ws, hs) in [(0, 0), (3, 2), (8, 6)] {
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
}
