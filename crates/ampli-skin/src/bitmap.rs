//! A simple 32-bit RGB bitmap with the few drawing operations skins and the UI need.

/// A rectangle in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }

    /// The same size at another position.
    pub const fn at(self, x: i32, y: i32) -> Self {
        Rect {
            x,
            y,
            w: self.w,
            h: self.h,
        }
    }
}

/// Packs a color as `0x00RRGGBB`, the format the window surface uses.
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

/// Mixes two colors; `t` = 0 gives `a`, 1 gives `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        ((ca + (cb - ca) * t.clamp(0.0, 1.0)).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Pixels stored row by row as `0x00RRGGBB`.
#[derive(Clone, PartialEq, Eq)]
pub struct Bitmap {
    width: i32,
    height: i32,
    pixels: Vec<u32>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bitmap({}x{})", self.width, self.height)
    }
}

impl Bitmap {
    pub fn new(width: i32, height: i32, color: u32) -> Self {
        let (width, height) = (width.max(0), height.max(0));
        Bitmap {
            width,
            height,
            pixels: vec![color; (width * height) as usize],
        }
    }

    pub fn from_pixels(width: i32, height: i32, pixels: Vec<u32>) -> Self {
        assert_eq!(
            pixels.len(),
            (width * height) as usize,
            "pixel count must match size"
        );
        Bitmap {
            width,
            height,
            pixels,
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        (x >= 0 && y >= 0 && x < self.width && y < self.height)
            .then(|| self.pixels[(y * self.width + x) as usize])
    }

    pub fn set(&mut self, x: i32, y: i32, color: u32) {
        if x >= 0 && y >= 0 && x < self.width && y < self.height {
            self.pixels[(y * self.width + x) as usize] = color;
        }
    }

    pub fn fill(&mut self, r: Rect, color: u32) {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                self.set(x, y, color);
            }
        }
    }

    /// A one-pixel outline.
    pub fn frame(&mut self, r: Rect, color: u32) {
        self.bevel(r, color, color);
    }

    /// A one-pixel 3D border: `light` on the top and left, `dark` on the bottom and right.
    pub fn bevel(&mut self, r: Rect, light: u32, dark: u32) {
        for x in r.x..r.x + r.w {
            self.set(x, r.y, light);
            self.set(x, r.y + r.h - 1, dark);
        }
        for y in r.y..r.y + r.h {
            self.set(r.x, y, light);
            self.set(r.x + r.w - 1, y, dark);
        }
    }

    /// Fills `r` with a top-to-bottom gradient.
    pub fn vgradient(&mut self, r: Rect, top: u32, bottom: u32) {
        for row in 0..r.h {
            let t = if r.h > 1 {
                row as f32 / (r.h - 1) as f32
            } else {
                0.0
            };
            self.fill(Rect::new(r.x, r.y + row, r.w, 1), mix(top, bottom, t));
        }
    }

    /// Copies `src_rect` of `src` to (`dx`, `dy`), clipping to both bitmaps. Parts of
    /// `src_rect` outside `src` are skipped, so undersized skin bitmaps draw what they have.
    pub fn blit(&mut self, src: &Bitmap, src_rect: Rect, dx: i32, dy: i32) {
        for row in 0..src_rect.h {
            let (sy, ty) = (src_rect.y + row, dy + row);
            if sy < 0 || sy >= src.height || ty < 0 || ty >= self.height {
                continue;
            }
            for col in 0..src_rect.w {
                let (sx, tx) = (src_rect.x + col, dx + col);
                if sx < 0 || sx >= src.width || tx < 0 || tx >= self.width {
                    continue;
                }
                self.pixels[(ty * self.width + tx) as usize] =
                    src.pixels[(sy * src.width + sx) as usize];
            }
        }
    }

    /// Like [`Bitmap::blit`] but only inside `clip`.
    pub fn blit_clipped(&mut self, src: &Bitmap, src_rect: Rect, dx: i32, dy: i32, clip: Rect) {
        let x0 = dx.max(clip.x);
        let y0 = dy.max(clip.y);
        let x1 = (dx + src_rect.w).min(clip.x + clip.w);
        let y1 = (dy + src_rect.h).min(clip.y + clip.h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let trimmed = Rect::new(
            src_rect.x + (x0 - dx),
            src_rect.y + (y0 - dy),
            x1 - x0,
            y1 - y0,
        );
        self.blit(src, trimmed, x0, y0);
    }

    /// Copies this bitmap scaled up by an integer factor into `out` (nearest neighbour).
    pub fn scale_into(&self, factor: i32, out: &mut [u32]) {
        let factor = factor.max(1);
        let out_w = (self.width * factor) as usize;
        for (y, row) in self
            .pixels
            .chunks_exact(self.width.max(1) as usize)
            .enumerate()
        {
            for rep in 0..factor as usize {
                let start = (y * factor as usize + rep) * out_w;
                let Some(out_row) = out.get_mut(start..start + out_w) else {
                    return;
                };
                for (x, &p) in row.iter().enumerate() {
                    out_row[x * factor as usize..(x + 1) * factor as usize].fill(p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_clips_to_source_and_target() {
        let src = Bitmap::new(4, 4, 7);
        let mut dst = Bitmap::new(5, 5, 0);
        // Source rect hangs off the source bitmap; target hangs off the target.
        dst.blit(&src, Rect::new(2, 2, 4, 4), 3, 3);
        assert_eq!(dst.get(3, 3), Some(7));
        assert_eq!(dst.get(4, 4), Some(7));
        assert_eq!(dst.get(2, 2), Some(0));
    }

    #[test]
    fn blit_clipped_respects_clip() {
        let src = Bitmap::new(10, 1, 9);
        let mut dst = Bitmap::new(10, 1, 0);
        dst.blit_clipped(&src, Rect::new(0, 0, 10, 1), -3, 0, Rect::new(2, 0, 4, 1));
        assert_eq!(dst.pixels(), &[0, 0, 9, 9, 9, 9, 0, 0, 0, 0]);
    }

    #[test]
    fn scale_doubles_pixels() {
        let bmp = Bitmap::from_pixels(2, 1, vec![1, 2]);
        let mut out = vec![0; 8];
        bmp.scale_into(2, &mut out);
        assert_eq!(out, [1, 1, 2, 2, 1, 1, 2, 2]);
    }

    #[test]
    fn mix_endpoints() {
        assert_eq!(mix(rgb(0, 0, 0), rgb(255, 255, 255), 0.0), 0);
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 1.0), rgb(200, 100, 50));
    }
}
