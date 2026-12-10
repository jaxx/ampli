//! Popup menus (options, equalizer presets, playlist sort...), drawn with the list font in
//! the skin's playlist colors and shown in their own small window.

use ampli_skin::{Bitmap, LIST_FONT_HEIGHT, Rect, Skin, draw_list_text, list_text_width, mix};

use crate::view::Action;

const ROW: i32 = LIST_FONT_HEIGHT + 4;
const SEPARATOR: i32 = 5;
const PAD_LEFT: i32 = 12;
const PAD_RIGHT: i32 = 8;

#[derive(Debug, Clone, PartialEq)]
pub enum MenuItem {
    /// A choosable item; `checked` draws a tick.
    Item {
        label: String,
        action: Action,
        checked: bool,
    },
    /// Shown greyed out.
    Disabled(String),
    Separator,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, action: Action) -> Self {
        MenuItem::Item {
            label: label.into(),
            action,
            checked: false,
        }
    }

    pub fn checked(label: impl Into<String>, action: Action, checked: bool) -> Self {
        MenuItem::Item {
            label: label.into(),
            action,
            checked,
        }
    }

    fn height(&self) -> i32 {
        match self {
            MenuItem::Separator => SEPARATOR,
            _ => ROW,
        }
    }

    fn label(&self) -> &str {
        match self {
            MenuItem::Item { label, .. } | MenuItem::Disabled(label) => label,
            MenuItem::Separator => "",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
    hover: Option<usize>,
}

impl Menu {
    pub fn new(items: Vec<MenuItem>) -> Self {
        Menu { items, hover: None }
    }

    /// Size in skin pixels.
    pub fn size(&self) -> (i32, i32) {
        let w = self
            .items
            .iter()
            .map(|i| list_text_width(i.label()))
            .max()
            .unwrap_or(0)
            + PAD_LEFT
            + PAD_RIGHT;
        let h = self.items.iter().map(MenuItem::height).sum::<i32>() + 4;
        (w.max(60), h)
    }

    /// Index of the choosable item at `y`.
    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let (w, _) = self.size();
        if x < 0 || x >= w {
            return None;
        }
        let mut top = 2;
        for (i, item) in self.items.iter().enumerate() {
            let h = item.height();
            if y >= top && y < top + h {
                return matches!(item, MenuItem::Item { .. }).then_some(i);
            }
            top += h;
        }
        None
    }

    pub fn hover(&mut self, x: i32, y: i32) {
        self.hover = self.item_at(x, y);
    }

    /// The action of the item at (`x`, `y`), if any.
    pub fn choose(&self, x: i32, y: i32) -> Option<Action> {
        match &self.items[self.item_at(x, y)?] {
            MenuItem::Item { action, .. } => Some(action.clone()),
            _ => None,
        }
    }

    pub fn render(&self, skin: &Skin, canvas: &mut Bitmap) {
        let style = &skin.playlist_style;
        let (w, h) = self.size();
        let all = Rect::new(0, 0, w, h);
        canvas.fill(all, style.normal_bg);
        canvas.frame(all, mix(style.normal_bg, style.normal, 0.5));
        let mut top = 2;
        for (i, item) in self.items.iter().enumerate() {
            let row = Rect::new(1, top, w - 2, item.height());
            match item {
                MenuItem::Separator => canvas.fill(
                    Rect::new(4, top + 2, w - 8, 1),
                    mix(style.normal_bg, style.normal, 0.35),
                ),
                MenuItem::Item { label, checked, .. } => {
                    let color = if self.hover == Some(i) {
                        canvas.fill(row, style.selected_bg);
                        style.current
                    } else {
                        style.normal
                    };
                    if *checked {
                        canvas.fill(Rect::new(4, top + 5, 3, 3), color);
                    }
                    draw_list_text(canvas, PAD_LEFT, top + 2, label, color, row);
                }
                MenuItem::Disabled(label) => {
                    let color = mix(style.normal_bg, style.normal, 0.45);
                    draw_list_text(canvas, PAD_LEFT, top + 2, label, color, row);
                }
            }
            top += item.height();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_skips_separators_and_disabled_items() {
        let mut menu = Menu::new(vec![
            MenuItem::new("Play", Action::Play),
            MenuItem::Separator,
            MenuItem::Disabled("Nothing".into()),
            MenuItem::checked("Shuffle", Action::ToggleShuffle, true),
        ]);
        let (w, h) = menu.size();
        assert!(w >= 60);
        assert_eq!(h, ROW * 3 + SEPARATOR + 4);
        assert_eq!(menu.choose(10, 3), Some(Action::Play));
        assert_eq!(menu.choose(10, 2 + ROW + 1), None);
        assert_eq!(menu.choose(10, 2 + ROW + SEPARATOR + 1), None);
        assert_eq!(
            menu.choose(10, 2 + 2 * ROW + SEPARATOR + 1),
            Some(Action::ToggleShuffle)
        );
        assert_eq!(menu.choose(w + 1, 3), None);
        menu.hover(10, 3);
        let mut canvas = Bitmap::new(w, h, 0);
        menu.render(&Skin::builtin(), &mut canvas);
    }
}
