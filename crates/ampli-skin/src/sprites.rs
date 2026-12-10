//! Where each sprite lives in the classic skin bitmaps.
//!
//! Coordinates follow the classic skin file format. They were cross-checked against Webamp's
//! MIT-licensed sprite table (`packages/webamp/js/skinSprites.ts`); see CLEAN_ROOM.md.

use crate::bitmap::Rect;

/// The bitmap files a classic skin is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sheet {
    Main,
    CButtons,
    TitleBar,
    Numbers,
    NumsEx,
    PlayPaus,
    MonoSter,
    PosBar,
    Volume,
    Balance,
    ShufRep,
    Text,
    EqMain,
    EqEx,
    PlEdit,
}

impl Sheet {
    pub const ALL: [Sheet; 15] = [
        Sheet::Main,
        Sheet::CButtons,
        Sheet::TitleBar,
        Sheet::Numbers,
        Sheet::NumsEx,
        Sheet::PlayPaus,
        Sheet::MonoSter,
        Sheet::PosBar,
        Sheet::Volume,
        Sheet::Balance,
        Sheet::ShufRep,
        Sheet::Text,
        Sheet::EqMain,
        Sheet::EqEx,
        Sheet::PlEdit,
    ];

    /// File name inside a skin, lowercase. Matching is case-insensitive.
    pub fn file_name(self) -> &'static str {
        match self {
            Sheet::Main => "main.bmp",
            Sheet::CButtons => "cbuttons.bmp",
            Sheet::TitleBar => "titlebar.bmp",
            Sheet::Numbers => "numbers.bmp",
            Sheet::NumsEx => "nums_ex.bmp",
            Sheet::PlayPaus => "playpaus.bmp",
            Sheet::MonoSter => "monoster.bmp",
            Sheet::PosBar => "posbar.bmp",
            Sheet::Volume => "volume.bmp",
            Sheet::Balance => "balance.bmp",
            Sheet::ShufRep => "shufrep.bmp",
            Sheet::Text => "text.bmp",
            Sheet::EqMain => "eqmain.bmp",
            Sheet::EqEx => "eq_ex.bmp",
            Sheet::PlEdit => "pledit.bmp",
        }
    }

    pub(crate) fn index(self) -> usize {
        Sheet::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }
}

/// A rectangle within one sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sprite {
    pub sheet: Sheet,
    pub rect: Rect,
}

const fn sprite(sheet: Sheet, x: i32, y: i32, w: i32, h: i32) -> Sprite {
    Sprite {
        sheet,
        rect: Rect::new(x, y, w, h),
    }
}

/// A sprite with a normal and a pressed look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonSprites {
    pub normal: Sprite,
    pub pressed: Sprite,
}

const fn button(sheet: Sheet, x: i32, y: i32, w: i32, h: i32, px: i32, py: i32) -> ButtonSprites {
    ButtonSprites {
        normal: sprite(sheet, x, y, w, h),
        pressed: sprite(sheet, px, py, w, h),
    }
}

/// A toggle button: off/on, each normal or pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToggleSprites {
    pub off: ButtonSprites,
    pub on: ButtonSprites,
}

impl ToggleSprites {
    pub fn get(&self, on: bool, pressed: bool) -> Sprite {
        let pair = if on { self.on } else { self.off };
        if pressed { pair.pressed } else { pair.normal }
    }
}

pub const MAIN_BACKGROUND: Sprite = sprite(Sheet::Main, 0, 0, 275, 116);

// Title bar (TITLEBAR.BMP)
pub const TITLE_BAR_ACTIVE: Sprite = sprite(Sheet::TitleBar, 27, 0, 275, 14);
pub const TITLE_BAR_INACTIVE: Sprite = sprite(Sheet::TitleBar, 27, 15, 275, 14);
pub const SHADE_BACKGROUND_ACTIVE: Sprite = sprite(Sheet::TitleBar, 27, 29, 275, 14);
pub const SHADE_BACKGROUND_INACTIVE: Sprite = sprite(Sheet::TitleBar, 27, 42, 275, 14);
pub const OPTIONS_BUTTON: ButtonSprites = button(Sheet::TitleBar, 0, 0, 9, 9, 0, 9);
pub const MINIMIZE_BUTTON: ButtonSprites = button(Sheet::TitleBar, 9, 0, 9, 9, 9, 9);
pub const CLOSE_BUTTON: ButtonSprites = button(Sheet::TitleBar, 18, 0, 9, 9, 18, 9);
pub const SHADE_BUTTON: ButtonSprites = button(Sheet::TitleBar, 0, 18, 9, 9, 9, 18);
/// The shade button as drawn while in windowshade mode.
pub const UNSHADE_BUTTON: ButtonSprites = button(Sheet::TitleBar, 0, 27, 9, 9, 9, 27);
pub const CLUTTER_BAR: Sprite = sprite(Sheet::TitleBar, 304, 0, 8, 43);
pub const CLUTTER_BAR_DISABLED: Sprite = sprite(Sheet::TitleBar, 312, 0, 8, 43);
/// The "D" (double size) clutter-bar button when selected.
pub const CLUTTER_D_SELECTED: Sprite = sprite(Sheet::TitleBar, 328, 69, 8, 8);
pub const SHADE_POSITION_BACKGROUND: Sprite = sprite(Sheet::TitleBar, 0, 36, 17, 7);
pub const SHADE_POSITION_THUMB: Sprite = sprite(Sheet::TitleBar, 20, 36, 3, 7);
pub const SHADE_POSITION_THUMB_LEFT: Sprite = sprite(Sheet::TitleBar, 17, 36, 3, 7);
pub const SHADE_POSITION_THUMB_RIGHT: Sprite = sprite(Sheet::TitleBar, 23, 36, 3, 7);

// Transport buttons (CBUTTONS.BMP)
pub const PREVIOUS_BUTTON: ButtonSprites = button(Sheet::CButtons, 0, 0, 23, 18, 0, 18);
pub const PLAY_BUTTON: ButtonSprites = button(Sheet::CButtons, 23, 0, 23, 18, 23, 18);
pub const PAUSE_BUTTON: ButtonSprites = button(Sheet::CButtons, 46, 0, 23, 18, 46, 18);
pub const STOP_BUTTON: ButtonSprites = button(Sheet::CButtons, 69, 0, 23, 18, 69, 18);
pub const NEXT_BUTTON: ButtonSprites = button(Sheet::CButtons, 92, 0, 22, 18, 92, 18);
pub const EJECT_BUTTON: ButtonSprites = button(Sheet::CButtons, 114, 0, 22, 16, 114, 16);

// Time digits (NUMBERS.BMP, or NUMS_EX.BMP when the skin has it)
pub const DIGIT_WIDTH: i32 = 9;
pub const DIGIT_HEIGHT: i32 = 13;

pub const fn digit(n: u8, extended: bool) -> Sprite {
    let sheet = if extended {
        Sheet::NumsEx
    } else {
        Sheet::Numbers
    };
    sprite(sheet, n as i32 * DIGIT_WIDTH, 0, DIGIT_WIDTH, DIGIT_HEIGHT)
}

/// The minus sign of the remaining-time display, and the blank that hides it.
pub const fn minus_sign(extended: bool, visible: bool) -> Sprite {
    match (extended, visible) {
        (true, true) => sprite(Sheet::NumsEx, 99, 0, 9, 13),
        (true, false) => sprite(Sheet::NumsEx, 90, 0, 9, 13),
        (false, true) => sprite(Sheet::Numbers, 20, 6, 5, 1),
        (false, false) => sprite(Sheet::Numbers, 9, 6, 5, 1),
    }
}

// Play state (PLAYPAUS.BMP)
pub const PLAYING_INDICATOR: Sprite = sprite(Sheet::PlayPaus, 0, 0, 9, 9);
pub const PAUSED_INDICATOR: Sprite = sprite(Sheet::PlayPaus, 9, 0, 9, 9);
pub const STOPPED_INDICATOR: Sprite = sprite(Sheet::PlayPaus, 18, 0, 9, 9);
pub const NOT_WORKING_INDICATOR: Sprite = sprite(Sheet::PlayPaus, 36, 0, 3, 9);
pub const WORKING_INDICATOR: Sprite = sprite(Sheet::PlayPaus, 39, 0, 3, 9);

// Mono/stereo (MONOSTER.BMP)
pub const STEREO_ON: Sprite = sprite(Sheet::MonoSter, 0, 0, 29, 12);
pub const STEREO_OFF: Sprite = sprite(Sheet::MonoSter, 0, 12, 29, 12);
pub const MONO_ON: Sprite = sprite(Sheet::MonoSter, 29, 0, 27, 12);
pub const MONO_OFF: Sprite = sprite(Sheet::MonoSter, 29, 12, 27, 12);

// Position bar (POSBAR.BMP)
pub const POSITION_BACKGROUND: Sprite = sprite(Sheet::PosBar, 0, 0, 248, 10);
pub const POSITION_THUMB: ButtonSprites = button(Sheet::PosBar, 248, 0, 29, 10, 278, 0);

// Volume and balance (VOLUME.BMP, BALANCE.BMP): 28 background frames 15 pixels apart.
pub const SLIDER_FRAMES: i32 = 28;
pub const SLIDER_FRAME_STRIDE: i32 = 15;
pub const VOLUME_WIDTH: i32 = 68;
pub const BALANCE_WIDTH: i32 = 38;
pub const SLIDER_HEIGHT: i32 = 13;
pub const SLIDER_THUMB_WIDTH: i32 = 14;
pub const VOLUME_THUMB: ButtonSprites = button(Sheet::Volume, 15, 422, 14, 11, 0, 422);
pub const BALANCE_THUMB: ButtonSprites = button(Sheet::Balance, 15, 422, 14, 11, 0, 422);

/// Background frame `0..SLIDER_FRAMES` of the volume slider.
pub const fn volume_frame(frame: i32) -> Sprite {
    sprite(
        Sheet::Volume,
        0,
        frame * SLIDER_FRAME_STRIDE,
        VOLUME_WIDTH,
        SLIDER_HEIGHT,
    )
}

/// Background frame `0..SLIDER_FRAMES` of the balance slider (0 = centered).
pub const fn balance_frame(frame: i32) -> Sprite {
    sprite(
        Sheet::Balance,
        9,
        frame * SLIDER_FRAME_STRIDE,
        BALANCE_WIDTH,
        SLIDER_HEIGHT,
    )
}

// Shuffle, repeat, EQ and playlist toggles (SHUFREP.BMP)
pub const SHUFFLE_BUTTON: ToggleSprites = ToggleSprites {
    off: button(Sheet::ShufRep, 28, 0, 47, 15, 28, 15),
    on: button(Sheet::ShufRep, 28, 30, 47, 15, 28, 45),
};
pub const REPEAT_BUTTON: ToggleSprites = ToggleSprites {
    off: button(Sheet::ShufRep, 0, 0, 28, 15, 0, 15),
    on: button(Sheet::ShufRep, 0, 30, 28, 15, 0, 45),
};
pub const EQ_BUTTON: ToggleSprites = ToggleSprites {
    off: button(Sheet::ShufRep, 0, 61, 23, 12, 46, 61),
    on: button(Sheet::ShufRep, 0, 73, 23, 12, 46, 73),
};
pub const PLAYLIST_BUTTON: ToggleSprites = ToggleSprites {
    off: button(Sheet::ShufRep, 23, 61, 23, 12, 69, 61),
    on: button(Sheet::ShufRep, 23, 73, 23, 12, 69, 73),
};

// Equalizer window (EQMAIN.BMP)
pub const EQ_BACKGROUND: Sprite = sprite(Sheet::EqMain, 0, 0, 275, 116);
pub const EQ_TITLE_BAR_ACTIVE: Sprite = sprite(Sheet::EqMain, 0, 134, 275, 14);
pub const EQ_TITLE_BAR_INACTIVE: Sprite = sprite(Sheet::EqMain, 0, 149, 275, 14);
pub const EQ_CLOSE_BUTTON: ButtonSprites = button(Sheet::EqMain, 0, 116, 9, 9, 0, 125);
/// Only the pressed look: the normal shade button is part of the title bar.
pub const EQ_SHADE_PRESSED: Sprite = sprite(Sheet::EqEx, 1, 38, 9, 9);
pub const EQ_ON_BUTTON: ToggleSprites = ToggleSprites {
    off: button(Sheet::EqMain, 10, 119, 26, 12, 128, 119),
    on: button(Sheet::EqMain, 69, 119, 26, 12, 187, 119),
};
pub const EQ_AUTO_BUTTON: ToggleSprites = ToggleSprites {
    off: button(Sheet::EqMain, 36, 119, 32, 12, 154, 119),
    on: button(Sheet::EqMain, 95, 119, 32, 12, 213, 119),
};
pub const EQ_PRESETS_BUTTON: ButtonSprites = button(Sheet::EqMain, 224, 164, 44, 12, 224, 176);
pub const EQ_SLIDER_THUMB: ButtonSprites = button(Sheet::EqMain, 0, 164, 11, 11, 0, 176);
pub const EQ_SLIDER_WIDTH: i32 = 14;
pub const EQ_SLIDER_HEIGHT: i32 = 63;
pub const EQ_SLIDER_FRAMES: i32 = 28;
pub const EQ_GRAPH_BACKGROUND: Sprite = sprite(Sheet::EqMain, 0, 294, 113, 19);
/// One pixel column: the color of the graph line at each of its 19 rows.
pub const EQ_GRAPH_LINE_COLORS: Sprite = sprite(Sheet::EqMain, 115, 294, 1, 19);
pub const EQ_PREAMP_LINE: Sprite = sprite(Sheet::EqMain, 0, 314, 113, 1);

/// Slider background frame `0..EQ_SLIDER_FRAMES` (0 = lowest gain): 14 per row, 15x65 cells.
pub const fn eq_slider_frame(frame: i32) -> Sprite {
    sprite(
        Sheet::EqMain,
        13 + (frame % 14) * 15,
        164 + (frame / 14) * 65,
        EQ_SLIDER_WIDTH,
        EQ_SLIDER_HEIGHT,
    )
}

// Equalizer windowshade (EQ_EX.BMP)
pub const EQ_SHADE_ACTIVE: Sprite = sprite(Sheet::EqEx, 0, 0, 275, 14);
pub const EQ_SHADE_INACTIVE: Sprite = sprite(Sheet::EqEx, 0, 15, 275, 14);
pub const EQ_UNSHADE_PRESSED: Sprite = sprite(Sheet::EqEx, 1, 47, 9, 9);
pub const EQ_SHADE_CLOSE_BUTTON: ButtonSprites = button(Sheet::EqEx, 11, 38, 9, 9, 11, 47);
/// Volume thumbs for the low, middle and high third of the range.
pub const EQ_SHADE_VOLUME_THUMBS: [Sprite; 3] = [
    sprite(Sheet::EqEx, 1, 30, 3, 7),
    sprite(Sheet::EqEx, 4, 30, 3, 7),
    sprite(Sheet::EqEx, 7, 30, 3, 7),
];
/// Balance thumbs for left, center and right.
pub const EQ_SHADE_BALANCE_THUMBS: [Sprite; 3] = [
    sprite(Sheet::EqEx, 11, 30, 3, 7),
    sprite(Sheet::EqEx, 14, 30, 3, 7),
    sprite(Sheet::EqEx, 17, 30, 3, 7),
];

// Playlist editor (PLEDIT.BMP). The window is built from tiles so it can be resized.
pub const PL_TOP_LEFT: [Sprite; 2] = [
    sprite(Sheet::PlEdit, 0, 21, 25, 20),
    sprite(Sheet::PlEdit, 0, 0, 25, 20),
];
pub const PL_TOP_TITLE: [Sprite; 2] = [
    sprite(Sheet::PlEdit, 26, 21, 100, 20),
    sprite(Sheet::PlEdit, 26, 0, 100, 20),
];
pub const PL_TOP_TILE: [Sprite; 2] = [
    sprite(Sheet::PlEdit, 127, 21, 25, 20),
    sprite(Sheet::PlEdit, 127, 0, 25, 20),
];
pub const PL_TOP_RIGHT: [Sprite; 2] = [
    sprite(Sheet::PlEdit, 153, 21, 25, 20),
    sprite(Sheet::PlEdit, 153, 0, 25, 20),
];
pub const PL_LEFT_TILE: Sprite = sprite(Sheet::PlEdit, 0, 42, 12, 29);
pub const PL_RIGHT_TILE: Sprite = sprite(Sheet::PlEdit, 31, 42, 20, 29);
pub const PL_BOTTOM_TILE: Sprite = sprite(Sheet::PlEdit, 179, 0, 25, 38);
pub const PL_BOTTOM_LEFT: Sprite = sprite(Sheet::PlEdit, 0, 72, 125, 38);
pub const PL_BOTTOM_RIGHT: Sprite = sprite(Sheet::PlEdit, 126, 72, 150, 38);
pub const PL_VISUALIZER: Sprite = sprite(Sheet::PlEdit, 205, 0, 75, 38);
pub const PL_SHADE_LEFT: Sprite = sprite(Sheet::PlEdit, 72, 42, 25, 14);
pub const PL_SHADE_TILE: Sprite = sprite(Sheet::PlEdit, 72, 57, 25, 14);
pub const PL_SHADE_RIGHT: [Sprite; 2] = [
    sprite(Sheet::PlEdit, 99, 57, 50, 14),
    sprite(Sheet::PlEdit, 99, 42, 50, 14),
];
pub const PL_SCROLL_HANDLE: ButtonSprites = button(Sheet::PlEdit, 52, 53, 8, 18, 61, 53);
pub const PL_CLOSE_PRESSED: Sprite = sprite(Sheet::PlEdit, 52, 42, 9, 9);
pub const PL_SHADE_PRESSED: Sprite = sprite(Sheet::PlEdit, 62, 42, 9, 9);
pub const PL_UNSHADE_PRESSED: Sprite = sprite(Sheet::PlEdit, 150, 42, 9, 9);
pub const PL_MENU_ITEM_WIDTH: i32 = 22;
pub const PL_MENU_ITEM_HEIGHT: i32 = 18;

/// A playlist menu item: normal and hovered.
pub const fn pl_menu_item(x: i32, y: i32) -> ButtonSprites {
    button(Sheet::PlEdit, x, y, 22, 18, x + 23, y)
}

/// The bar at the left of an open playlist menu.
pub const fn pl_menu_bar(x: i32, items: i32) -> Sprite {
    sprite(Sheet::PlEdit, x, 111, 3, items * 18)
}

// Bitmap font (TEXT.BMP): 31 columns x 3 rows of 5x6 glyphs.
pub const GLYPH_WIDTH: i32 = 5;
pub const GLYPH_HEIGHT: i32 = 6;

/// Glyph cell (column, row) for a character. Letters are case-insensitive; characters the
/// font lacks map to a space.
pub fn glyph_cell(c: char) -> (i32, i32) {
    let c = c.to_ascii_lowercase();
    if c.is_ascii_lowercase() {
        return (c as i32 - 'a' as i32, 0);
    }
    if c.is_ascii_digit() {
        return (c as i32 - '0' as i32, 1);
    }
    match c {
        '"' => (26, 0),
        '@' => (27, 0),
        '…' => (10, 1),
        '.' => (11, 1),
        ':' => (12, 1),
        '(' => (13, 1),
        ')' => (14, 1),
        '-' => (15, 1),
        '\'' | '`' => (16, 1),
        '!' => (17, 1),
        '_' => (18, 1),
        '+' => (19, 1),
        '\\' => (20, 1),
        '/' => (21, 1),
        '[' | '<' | '{' => (22, 1),
        ']' | '>' | '}' => (23, 1),
        '^' => (24, 1),
        '&' => (25, 1),
        '%' => (26, 1),
        ',' => (27, 1),
        '=' => (28, 1),
        '$' => (29, 1),
        '#' => (30, 1),
        'Å' | 'å' => (0, 2),
        'Ö' | 'ö' => (1, 2),
        'Ä' | 'ä' => (2, 2),
        '?' => (3, 2),
        '*' => (4, 2),
        _ => (30, 0), // space
    }
}

pub fn glyph(c: char) -> Sprite {
    let (col, row) = glyph_cell(c);
    sprite(
        Sheet::Text,
        col * GLYPH_WIDTH,
        row * GLYPH_HEIGHT,
        GLYPH_WIDTH,
        GLYPH_HEIGHT,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_are_case_insensitive_and_default_to_space() {
        assert_eq!(glyph_cell('A'), glyph_cell('a'));
        assert_eq!(glyph_cell('7'), (7, 1));
        assert_eq!(glyph_cell('€'), glyph_cell(' '));
        assert_eq!(glyph('b').rect, Rect::new(5, 0, 5, 6));
    }

    #[test]
    fn slider_frames_step_by_stride() {
        assert_eq!(volume_frame(2).rect.y, 30);
        assert_eq!(balance_frame(27).rect, Rect::new(9, 405, 38, 13));
    }
}
