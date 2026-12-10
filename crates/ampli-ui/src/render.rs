//! Drawing sprites from a skin onto a canvas.

use ampli_skin::sprites::{self, ButtonSprites, Sprite};
use ampli_skin::{Bitmap, Rect, Skin};

pub(crate) struct Renderer<'a> {
    pub skin: &'a Skin,
    pub canvas: &'a mut Bitmap,
}

impl Renderer<'_> {
    pub fn draw(&mut self, sprite: Sprite, x: i32, y: i32) {
        self.canvas
            .blit(self.skin.sheet(sprite.sheet), sprite.rect, x, y);
    }

    pub fn draw_clipped(&mut self, sprite: Sprite, x: i32, y: i32, clip: Rect) {
        self.canvas
            .blit_clipped(self.skin.sheet(sprite.sheet), sprite.rect, x, y, clip);
    }

    pub fn button(&mut self, sprites: ButtonSprites, pressed: bool, x: i32, y: i32) {
        self.draw(
            if pressed {
                sprites.pressed
            } else {
                sprites.normal
            },
            x,
            y,
        );
    }

    /// Repeats `sprite` to fill `area`, starting at its top-left corner.
    pub fn tile(&mut self, sprite: Sprite, area: Rect) {
        let (w, h) = (sprite.rect.w.max(1), sprite.rect.h.max(1));
        let mut y = area.y;
        while y < area.y + area.h {
            let mut x = area.x;
            while x < area.x + area.w {
                self.draw_clipped(sprite, x, y, area);
                x += w;
            }
            y += h;
        }
    }

    /// Text in the skin's TEXT.BMP font.
    pub fn text(&mut self, text: &str, x: i32, y: i32) {
        for (i, c) in text.chars().enumerate() {
            self.draw(sprites::glyph(c), x + i as i32 * sprites::GLYPH_WIDTH, y);
        }
    }

    /// Right-aligns `text` in a field `chars` characters wide.
    pub fn text_right(&mut self, text: &str, x: i32, y: i32, chars: usize) {
        let pad = chars.saturating_sub(text.chars().count()) as i32;
        self.text(text, x + pad * sprites::GLYPH_WIDTH, y);
    }

    pub fn text_clipped(&mut self, text: &str, x: i32, y: i32, clip: Rect) {
        for (i, c) in text.chars().enumerate() {
            let gx = x + i as i32 * sprites::GLYPH_WIDTH;
            if gx >= clip.x + clip.w {
                break;
            }
            if gx + sprites::GLYPH_WIDTH <= clip.x {
                continue;
            }
            self.draw_clipped(sprites::glyph(c), gx, y, clip);
        }
    }
}
