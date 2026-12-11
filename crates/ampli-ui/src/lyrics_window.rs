//! The lyrics window: the playing song's lyrics, drawn in the dialogs' style (the skin's
//! playlist colors and the list font). Synced lyrics follow the song: the line being sung is
//! highlighted and glides to the middle, and clicking a line seeks there. Plain lyrics scroll
//! by hand. Windowshaded, the title bar shows just the current line.

use std::time::Duration;

use ampli_skin::{
    Bitmap, LIST_FONT_HEIGHT, Rect, Skin, draw_list_text, ellipsize, list_text_width, mix,
};

use crate::dialog::{
    TITLE_HEIGHT, TitleGlyph, button, close_rect, frame, shade_rect, title_button,
};
use crate::view::{Action, LyricsView, MenuKind, Pane, Pointer, View};

pub const MIN_WIDTH: i32 = 275;
pub const MIN_HEIGHT: i32 = 116;
/// The window grows in the playlist window's steps, so the two line up when docked.
pub const WIDTH_STEP: i32 = 25;
pub const HEIGHT_STEP: i32 = 29;
pub const SHADE_HEIGHT: i32 = TITLE_HEIGHT;
pub const ROW_HEIGHT: i32 = LIST_FONT_HEIGHT + 3;
const HEADING_Y: i32 = 18;
const TEXT_TOP: i32 = 29;
const BOTTOM: i32 = 20;
const SMALL_BUTTON: i32 = 13;
/// How long a new line takes to glide to the middle.
const GLIDE: Duration = Duration::from_millis(300);
/// After scrolling by hand, synced lyrics stay put this long before following the song again.
const MANUAL_HOLD: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Title,
    Close,
    Shade,
    Text,
    ScrollBar,
    Earlier,
    Later,
    Resize,
}

/// One drawn row: wrapped text and the lyric line it belongs to.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    line: usize,
    text: String,
}

#[derive(Debug, Clone, Default)]
pub struct LyricsWindow {
    /// Extra size in steps beyond the minimum.
    pub width_steps: i32,
    pub height_steps: i32,
    pub shade: bool,
    focused: bool,
    /// The lyrics revision `manual` belongs to.
    revision: u64,
    /// The row at the middle of the text area when scrolled by hand; for synced lyrics only
    /// until `hold` runs out.
    manual: Option<f32>,
    hold: Duration,
    pressed: Option<Part>,
}

impl LyricsWindow {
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

    fn text_rect(&self) -> Rect {
        Rect::new(
            4,
            TEXT_TOP,
            self.width() - 17,
            self.height() - TEXT_TOP - BOTTOM,
        )
    }

    fn scroll_track(&self) -> Rect {
        let text = self.text_rect();
        Rect::new(text.x + text.w + 2, text.y, 7, text.h)
    }

    fn later_rect(&self) -> Rect {
        Rect::new(
            self.width() - 14 - SMALL_BUTTON,
            self.height() - 17,
            SMALL_BUTTON,
            13,
        )
    }

    fn earlier_rect(&self) -> Rect {
        let later = self.later_rect();
        Rect::new(later.x - SMALL_BUTTON - 2, later.y, SMALL_BUTTON, 13)
    }

    fn resize_rect(&self) -> Rect {
        Rect::new(self.width() - 12, self.height() - 12, 12, 12)
    }

    fn visible_rows(&self) -> f32 {
        ((self.text_rect().h - 2) / ROW_HEIGHT).max(1) as f32
    }

    /// The lines wrapped to the text area's width.
    fn rows(&self, lyrics: &LyricsView) -> Vec<Row> {
        let width = self.text_rect().w - 8;
        let mut rows = Vec::new();
        for (line, l) in lyrics.lines.iter().enumerate() {
            for text in wrap(&l.text, width) {
                rows.push(Row { line, text });
            }
        }
        rows
    }

    /// Forgets hand scrolling when the lyrics were replaced.
    fn sync(&mut self, view: &View) {
        if self.revision != view.lyrics.revision {
            self.revision = view.lyrics.revision;
            self.manual = None;
        }
    }

    /// The line being sung.
    fn current_line(view: &View) -> Option<usize> {
        let lines = &view.lyrics.lines;
        if !view.lyrics.synced() {
            return None;
        }
        let started = lines.partition_point(|l| l.time.is_some_and(|t| t <= view.position));
        started.checked_sub(1)
    }

    /// The (fractional) row at the middle of the text area.
    fn center(&self, view: &View, rows: &[Row]) -> f32 {
        let half = (self.visible_rows() - 1.0) / 2.0;
        let clamp = |c: f32| {
            // Plain text starts at the top and stops at the end; synced lines may sit
            // in the middle with nothing above or below.
            if view.lyrics.synced() {
                c.clamp(0.0, (rows.len() as f32 - 1.0).max(0.0))
            } else {
                c.clamp(half, (rows.len() as f32 - 1.0 - half).max(half))
            }
        };
        let manual = (self.revision == view.lyrics.revision)
            .then_some(self.manual)
            .flatten();
        if let Some(c) = manual {
            return clamp(c);
        }
        if !view.lyrics.synced() {
            return clamp(half);
        }
        let middle = |line: usize| {
            let first = rows.iter().position(|r| r.line == line).unwrap_or(0);
            let count = rows.iter().filter(|r| r.line == line).count().max(1);
            first as f32 + (count as f32 - 1.0) / 2.0
        };
        let Some(line) = Self::current_line(view) else {
            return 0.0;
        };
        let target = middle(line);
        let (Some(previous), Some(start)) = (line.checked_sub(1), view.lyrics.lines[line].time)
        else {
            return target;
        };
        let t = (view.position.saturating_sub(start).as_secs_f32() / GLIDE.as_secs_f32()).min(1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        let from = middle(previous);
        from + (target - from) * eased
    }

    /// Screen y of a row's top, given the middle row.
    fn row_y(&self, row: f32, center: f32) -> i32 {
        let text = self.text_rect();
        let middle = text.y as f32 + text.h as f32 / 2.0;
        (middle + (row - center) * ROW_HEIGHT as f32 - ROW_HEIGHT as f32 / 2.0).round() as i32
    }

    fn row_at(&self, y: i32, view: &View, rows: &[Row]) -> Option<usize> {
        let center = self.center(view, rows);
        (0..rows.len()).find(|&i| {
            let top = self.row_y(i as f32, center);
            (top..top + ROW_HEIGHT).contains(&y)
        })
    }

    fn scroll_by(&mut self, rows: f32, view: &View, all: &[Row]) {
        let center = self.center(view, all);
        self.manual = Some(center + rows);
        self.hold = hold_for(view);
        // Store it clamped, so scrolling back starts at once.
        self.manual = Some(self.center(view, all));
    }

    fn scroll_to_pointer(&mut self, y: i32, view: &View, rows: &[Row]) {
        let track = self.scroll_track();
        let t = ((y - track.y) as f32 / track.h.max(1) as f32).clamp(0.0, 1.0);
        self.manual = Some(t * (rows.len() as f32 - 1.0).max(0.0));
        self.hold = hold_for(view);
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
        let synced = view.lyrics.synced();
        [
            (self.text_rect(), Part::Text, true),
            (self.scroll_track(), Part::ScrollBar, true),
            (self.resize_rect(), Part::Resize, true),
            (self.earlier_rect(), Part::Earlier, synced),
            (self.later_rect(), Part::Later, synced),
        ]
        .into_iter()
        .find(|&(r, _, shown)| shown && r.contains(x, y))
        .map(|(_, part, _)| part)
    }

    fn render_full(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let style = &skin.playlist_style;
        let lyrics = &view.lyrics;
        let (w, h) = (self.width(), self.height());
        let dim = mix(style.normal_bg, style.normal, 0.55);
        frame(
            skin,
            canvas,
            "ampli lyrics",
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
        let heading = Rect::new(4, HEADING_Y, w - 8, LIST_FONT_HEIGHT);
        draw_list_text(
            canvas,
            5,
            HEADING_Y,
            &ellipsize(&lyrics.title, heading.w - 2),
            style.current,
            heading,
        );

        // Text.
        let text = self.text_rect();
        canvas.fill(text, mix(style.normal_bg, style.selected_bg, 0.15));
        canvas.frame(text, mix(style.normal_bg, style.normal, 0.3));
        let inner = Rect::new(text.x + 1, text.y + 1, text.w - 2, text.h - 2);
        let rows = self.rows(lyrics);
        if rows.is_empty() {
            let message = if lyrics.status.is_empty() {
                "No lyrics"
            } else {
                lyrics.status.as_str()
            };
            let message = ellipsize(message, inner.w - 4);
            let x = text.x + (text.w - list_text_width(&message)) / 2;
            draw_list_text(canvas, x, text.y + text.h / 2 - 4, &message, dim, inner);
        }
        let center = self.center(view, &rows);
        let current = Self::current_line(view);
        for (i, row) in rows.iter().enumerate() {
            let y = self.row_y(i as f32, center);
            if y + ROW_HEIGHT < inner.y || y > inner.y + inner.h {
                continue;
            }
            let color = match current {
                Some(c) if row.line == c => style.current,
                // Sung lines fade a little.
                Some(c) if row.line < c => dim,
                _ => style.normal,
            };
            let x = inner.x + (inner.w - list_text_width(&row.text)) / 2;
            draw_list_text(canvas, x, y + 1, &row.text, color, inner);
        }

        // Scroll bar: where the middle row is.
        let track = self.scroll_track();
        canvas.fill(track, mix(style.normal_bg, style.selected_bg, 0.35));
        if rows.len() > 1 {
            // Plain text scrolls between "first row at the top" and "last row at the bottom".
            let first = if lyrics.synced() {
                0.0
            } else {
                (self.visible_rows() - 1.0) / 2.0
            };
            let last = (rows.len() as f32 - 1.0 - first).max(first + 1.0);
            let t = ((center - first) / (last - first)).clamp(0.0, 1.0);
            let handle_h = 12;
            let y = track.y + (t * (track.h - handle_h) as f32).round() as i32;
            let color = if self.pressed == Some(Part::ScrollBar) {
                style.normal
            } else {
                mix(style.normal_bg, style.normal, 0.5)
            };
            canvas.fill(Rect::new(track.x, y, track.w, handle_h), color);
        }

        // Bottom bar: where the lyrics came from; for synced lyrics, the offset buttons.
        let mut status_end = w - 16;
        if lyrics.synced() {
            let (earlier, later) = (self.earlier_rect(), self.later_rect());
            button(
                skin,
                canvas,
                earlier,
                "-",
                self.pressed == Some(Part::Earlier),
            );
            button(skin, canvas, later, "+", self.pressed == Some(Part::Later));
            let offset = format_offset(lyrics.offset_ms);
            let ow = list_text_width(&offset);
            let ox = earlier.x - 4 - ow;
            let color = if lyrics.offset_ms == 0 {
                dim
            } else {
                style.normal
            };
            draw_list_text(
                canvas,
                ox,
                h - 15,
                &offset,
                color,
                Rect::new(ox, h - 15, ow, 9),
            );
            status_end = ox - 6;
        }
        let status = Rect::new(5, h - 15, status_end - 5, LIST_FONT_HEIGHT);
        if !rows.is_empty() {
            draw_list_text(
                canvas,
                status.x,
                status.y,
                &ellipsize(&lyrics.status, status.w),
                dim,
                status,
            );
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

    fn render_shade(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        let lyrics = &view.lyrics;
        let line = Self::current_line(view)
            .map(|i| lyrics.lines[i].text.as_str())
            .filter(|t| !t.trim().is_empty());
        let title = match line {
            Some(line) => line.to_owned(),
            None if lyrics.lines.is_empty() && !lyrics.status.is_empty() => {
                format!("Lyrics - {}", lyrics.status)
            }
            None => format!("Lyrics - {}", lyrics.title),
        };
        let title = ellipsize(&title, shade_rect(self.width()).x - 14);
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
            shade_rect(self.width()),
            TitleGlyph::Shade,
            self.focused,
            self.pressed == Some(Part::Shade),
        );
    }
}

/// How long hand scrolling lasts: a while for synced lyrics, for good (zero) for plain text.
fn hold_for(view: &View) -> Duration {
    if view.lyrics.synced() {
        MANUAL_HOLD
    } else {
        Duration::ZERO
    }
}

/// "+0.3 s", "-1.2 s", "0.0 s".
fn format_offset(ms: i32) -> String {
    let tenths = (ms as f32 / 100.0).round() as i32;
    let sign = match tenths {
        t if t > 0 => "+",
        t if t < 0 => "-",
        _ => "",
    };
    format!(
        "{sign}{}.{} s",
        tenths.unsigned_abs() / 10,
        tenths.unsigned_abs() % 10
    )
}

/// Splits text into rows no wider than `width` pixels, at spaces. A word too long for a row
/// is cut short. An empty line is one empty row.
fn wrap(text: &str, width: i32) -> Vec<String> {
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in text.split_whitespace() {
        let candidate = if row.is_empty() {
            word.to_owned()
        } else {
            format!("{row} {word}")
        };
        if list_text_width(&candidate) <= width || row.is_empty() {
            row = candidate;
        } else {
            rows.push(std::mem::take(&mut row));
            row = word.to_owned();
        }
        if list_text_width(&row) > width {
            rows.push(ellipsize(&row, width));
            row.clear();
        }
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

impl Pane for LyricsWindow {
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
        // Synced lyrics go back to following the song after a while.
        if self.manual.is_some() && self.hold > Duration::ZERO {
            self.hold = self.hold.saturating_sub(dt);
            if self.hold.is_zero() {
                self.manual = None;
            }
        }
    }

    fn pointer_down(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        let part = self.part_at(p.x, p.y, view)?;
        match part {
            Part::Title if p.clicks >= 2 => return Some(Action::ToggleShade),
            Part::Title => return Some(Action::DragWindow),
            Part::Resize => return Some(Action::ResizeWindow),
            Part::ScrollBar => {
                let rows = self.rows(&view.lyrics);
                self.scroll_to_pointer(p.y, view, &rows);
            }
            _ => {}
        }
        self.pressed = Some(part);
        None
    }

    fn pointer_move(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        if self.pressed == Some(Part::ScrollBar) {
            let rows = self.rows(&view.lyrics);
            self.scroll_to_pointer(p.y, view, &rows);
        }
        None
    }

    fn pointer_up(&mut self, p: Pointer, view: &View) -> Option<Action> {
        self.sync(view);
        let pressed = self.pressed.take()?;
        if self.part_at(p.x, p.y, view) != Some(pressed) {
            return None;
        }
        match pressed {
            Part::Close => Some(Action::ToggleLyrics),
            Part::Shade => Some(Action::ToggleShade),
            // Shift-click: whole seconds.
            Part::Earlier => Some(Action::LyricsOffset(if p.shift { -1000 } else { -100 })),
            Part::Later => Some(Action::LyricsOffset(if p.shift { 1000 } else { 100 })),
            // A click on a synced line plays from there. A stream can't seek: there it means
            // "this line is being sung now", and moves the lyrics to match.
            Part::Text => {
                let rows = self.rows(&view.lyrics);
                let row = self.row_at(p.y, view, &rows)?;
                let time = view.lyrics.lines.get(rows[row].line)?.time?;
                self.manual = None;
                match view.duration.filter(|d| !d.is_zero()) {
                    Some(duration) => Some(Action::Seek(
                        (time.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0),
                    )),
                    None => {
                        let delta = view.position.as_millis() as i64 - time.as_millis() as i64;
                        Some(Action::LyricsOffset(delta.clamp(-60_000, 60_000) as i32))
                    }
                }
            }
            _ => None,
        }
    }

    fn wheel(&mut self, lines: f32, view: &View) -> Option<Action> {
        self.sync(view);
        let rows = self.rows(&view.lyrics);
        self.scroll_by(-lines * 3.0, view, &rows);
        None
    }

    fn context_menu(&mut self, _p: Pointer, _view: &View) -> Option<Action> {
        Some(Action::OpenMenu(MenuKind::Lyrics))
    }

    fn render(&self, skin: &Skin, view: &View, canvas: &mut Bitmap) {
        if self.shade {
            self.render_shade(skin, view, canvas);
        } else {
            self.render_full(skin, view, canvas);
        }
    }
}

/// For tests and the snapshot tool: a song's synced lyrics.
#[doc(hidden)]
pub fn sample_view() -> LyricsView {
    use ampli_core::LyricLine;
    let lines = [
        (5.0, "The kettle hums a quiet tune"),
        (9.5, "While morning paints the kitchen wall"),
        (14.0, "I count the cups, one, two, then three"),
        (18.5, ""),
        (
            21.0,
            "And every little thing sounds like a song when you are near",
        ),
        (27.0, "So sing it slow, so sing it low"),
        (31.5, "Before the day gets in"),
    ];
    LyricsView {
        lines: lines
            .iter()
            .map(|&(t, text)| LyricLine {
                time: Some(Duration::from_secs_f32(t)),
                text: text.into(),
            })
            .collect(),
        revision: 1,
        title: "Example Artist - Kitchen Song".into(),
        status: "Lyrics: LRCLIB".into(),
        offset_ms: 300,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ampli_core::LyricLine;

    fn view(position: f32) -> View {
        View {
            lyrics: sample_view(),
            position: Duration::from_secs_f32(position),
            duration: Some(Duration::from_secs(40)),
            ..View::default()
        }
    }

    #[test]
    fn wrapping() {
        assert_eq!(wrap("", 100), [""]);
        assert_eq!(wrap("short line", 1000), ["short line"]);
        let rows = wrap("one two three four five six", 40);
        assert!(rows.len() > 2);
        assert!(rows.iter().all(|r| list_text_width(r) <= 40));
        assert_eq!(rows.join(" "), "one two three four five six");
        let long = wrap("supercalifragilisticexpialidocious", 30);
        assert_eq!(long.len(), 1);
        assert!(long[0].ends_with(".."));
    }

    #[test]
    fn the_current_line_glides_to_the_middle() {
        let w = LyricsWindow::new();
        let v = view(14.0);
        let rows = w.rows(&v.lyrics);
        assert_eq!(LyricsWindow::current_line(&v), Some(2));
        // Just started: still near the previous line.
        assert!((w.center(&v, &rows) - 1.0).abs() < 0.01);
        // Half way through the glide, then there.
        let half = w.center(&view(14.15), &rows);
        assert!(half > 1.2 && half < 1.8, "{half}");
        assert_eq!(w.center(&view(16.0), &rows), 2.0);
        // Before the first line nothing is highlighted.
        assert_eq!(LyricsWindow::current_line(&view(1.0)), None);
        assert_eq!(w.center(&view(1.0), &rows), 0.0);
    }

    #[test]
    fn clicking_a_line_seeks_to_it() {
        let mut w = LyricsWindow::new();
        let v = view(16.0);
        let rows = w.rows(&v.lyrics);
        let center = w.center(&v, &rows);
        let y = w.row_y(5.0, center) + 2;
        assert!(w.pointer_down(Pointer::at(100, y), &v).is_none());
        let line = rows[5].line;
        let expected = v.lyrics.lines[line].time.unwrap().as_secs_f32() / 40.0;
        assert_eq!(
            w.pointer_up(Pointer::at(100, y), &v),
            Some(Action::Seek(expected))
        );
    }

    #[test]
    fn scrolling_by_hand_holds_then_follows_again() {
        let mut w = LyricsWindow::new();
        let v = view(16.0);
        let rows = w.rows(&v.lyrics);
        w.wheel(-1.0, &v);
        assert_eq!(w.center(&v, &rows), 5.0);
        w.tick(Duration::from_secs(2));
        assert_eq!(w.center(&v, &rows), 5.0);
        w.tick(MANUAL_HOLD);
        assert_eq!(w.center(&v, &rows), 2.0);
        // New lyrics forget the hand scrolling at once.
        w.wheel(-1.0, &v);
        let mut next = view(16.0);
        next.lyrics.revision = 2;
        w.sync(&next);
        assert_eq!(w.center(&next, &rows), 2.0);
    }

    #[test]
    fn plain_lyrics_scroll_from_the_top() {
        let mut w = LyricsWindow::new();
        let mut v = View::default();
        v.lyrics.revision = 1;
        v.lyrics.lines = (0..40)
            .map(|i| LyricLine {
                time: None,
                text: format!("line {i}"),
            })
            .collect();
        let rows = w.rows(&v.lyrics);
        let half = (w.visible_rows() - 1.0) / 2.0;
        assert_eq!(w.center(&v, &rows), half);
        // No offset buttons and no seeking.
        let later = w.later_rect();
        assert_ne!(w.part_at(later.x + 2, later.y + 2, &v), Some(Part::Later));
        w.wheel(-100.0, &v);
        assert_eq!(w.center(&v, &rows), 39.0 - half, "stops at the end");
        w.tick(MANUAL_HOLD * 2);
        assert_eq!(
            w.center(&v, &rows),
            39.0 - half,
            "plain text stays where it was put"
        );
    }

    #[test]
    fn on_a_stream_clicking_the_heard_line_syncs_it() {
        let mut w = LyricsWindow::new();
        let mut v = view(16.0);
        v.duration = None;
        let rows = w.rows(&v.lyrics);
        let center = w.center(&v, &rows);
        // Line 4 starts at 21 s; it is heard now, at 16 s: 5 s earlier.
        let row = rows.iter().position(|r| r.line == 4).unwrap();
        let y = w.row_y(row as f32, center) + 2;
        w.pointer_down(Pointer::at(100, y), &v);
        assert_eq!(
            w.pointer_up(Pointer::at(100, y), &v),
            Some(Action::LyricsOffset(-5_000))
        );
        // Shift-click on the buttons moves a whole second.
        let later = w.later_rect();
        let shifted = Pointer {
            shift: true,
            ..Pointer::at(later.x + 2, later.y + 2)
        };
        w.pointer_down(shifted, &v);
        assert_eq!(w.pointer_up(shifted, &v), Some(Action::LyricsOffset(1000)));
    }

    #[test]
    fn buttons_menu_and_offset_text() {
        let mut w = LyricsWindow::new();
        let v = view(16.0);
        let later = w.later_rect();
        let earlier = w.earlier_rect();
        for (r, action) in [
            (later, Action::LyricsOffset(100)),
            (earlier, Action::LyricsOffset(-100)),
        ] {
            w.pointer_down(Pointer::at(r.x + 2, r.y + 2), &v);
            assert_eq!(
                w.pointer_up(Pointer::at(r.x + 2, r.y + 2), &v),
                Some(action)
            );
        }
        assert_eq!(
            w.context_menu(Pointer::at(50, 50), &v),
            Some(Action::OpenMenu(MenuKind::Lyrics))
        );
        assert_eq!(format_offset(300), "+0.3 s");
        assert_eq!(format_offset(-1250), "-1.3 s");
        assert_eq!(format_offset(0), "0.0 s");
    }

    #[test]
    fn renders_sizes_shade_and_empty_states() {
        let skin = Skin::builtin();
        let mut w = LyricsWindow::new();
        let mut canvas = Bitmap::new(w.width(), w.height(), 0);
        w.render(&skin, &view(16.0), &mut canvas);
        let mut empty = View::default();
        empty.lyrics.status = "No lyrics found".into();
        w.render(&skin, &empty, &mut canvas);
        w.resize_to(330, 200);
        assert_eq!((w.width_steps, w.height_steps), (2, 3));
        assert_eq!(w.size(), (325, 203));
        w.shade = true;
        assert_eq!(w.size(), (325, SHADE_HEIGHT));
        let mut canvas = Bitmap::new(325, SHADE_HEIGHT, 0);
        w.render(&skin, &view(16.0), &mut canvas);
    }
}
