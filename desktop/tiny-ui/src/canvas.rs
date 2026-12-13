// SPDX-License-Identifier: GPL-3.0-or-later
//! A tiny software canvas that writes directly into a `wl_shm` ARGB8888
//! buffer. Coordinates are clipped, so callers never have to validate them.

use crate::font::{glyph, GLYPH_W};

/// Opaque colour in `0xAARRGGBB` form. The shared-memory layout is
/// little-endian ARGB8888, which matches `u32::to_le_bytes` on x86_64.
pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    argb(0xff, r, g, b)
}

pub struct Canvas<'a> {
    pub width: i32,
    pub height: i32,
    buf: &'a mut [u8],
}

impl<'a> Canvas<'a> {
    pub fn new(width: u32, height: u32, buf: &'a mut [u8]) -> Self {
        Self {
            width: width as i32,
            height: height as i32,
            buf,
        }
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, color: u32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let offset = ((y as usize * self.width as usize) + x as usize) * 4;
        if offset + 4 <= self.buf.len() {
            self.buf[offset..offset + 4].copy_from_slice(&color.to_le_bytes());
        }
    }

    pub fn fill(&mut self, color: u32) {
        let bytes = color.to_le_bytes();
        for chunk in self.buf.chunks_exact_mut(4) {
            chunk.copy_from_slice(&bytes);
        }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        for py in y0..y1 {
            for px in x0..x1 {
                self.set(px, py, color);
            }
        }
    }

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    /// Width in pixels of `text` at the requested integer scale.
    pub fn text_width(text: &str, scale: i32) -> i32 {
        text.chars().count() as i32 * GLYPH_W * scale
    }

    /// Draw `text` with its top-left corner at `(x, y)`.
    ///
    /// Returns the x coordinate just after the last glyph.
    pub fn text(&mut self, x: i32, y: i32, scale: i32, fg: u32, text: &str) -> i32 {
        let scale = scale.max(1);
        let mut pen = x;
        for ch in text.chars() {
            let rows = glyph(ch);
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..GLYPH_W {
                    if (*bits >> col) & 1 == 1 {
                        self.fill_rect(
                            pen + col * scale,
                            y + row as i32 * scale,
                            scale,
                            scale,
                            fg,
                        );
                    }
                }
            }
            pen += GLYPH_W * scale;
        }
        pen
    }

    /// Draw `text` clipped to `max_width`, appending an ASCII ellipsis.
    pub fn text_clipped(
        &mut self,
        x: i32,
        y: i32,
        scale: i32,
        fg: u32,
        text: &str,
        max_width: i32,
    ) -> i32 {
        if max_width <= 0 {
            return x;
        }
        let full = Self::text_width(text, scale);
        if full <= max_width {
            return self.text(x, y, scale, fg, text);
        }
        let per_char = GLYPH_W * scale.max(1);
        let keep = ((max_width - per_char * 2) / per_char).max(0) as usize;
        let mut shortened: String = text.chars().take(keep).collect();
        shortened.push_str("..");
        self.text(x, y, scale, fg, &shortened)
    }

    /// Fill an arbitrary polygon using the even-odd rule.
    pub fn polygon(&mut self, points: &[(i32, i32)], color: u32) {
        if points.len() < 3 {
            return;
        }
        let min_x = points.iter().map(|p| p.0).min().unwrap_or(0).max(0);
        let max_x = points
            .iter()
            .map(|p| p.0)
            .max()
            .unwrap_or(0)
            .min(self.width - 1);
        let min_y = points.iter().map(|p| p.1).min().unwrap_or(0).max(0);
        let max_y = points
            .iter()
            .map(|p| p.1)
            .max()
            .unwrap_or(0)
            .min(self.height - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                if point_in_polygon(px as f32 + 0.5, py as f32 + 0.5, points) {
                    self.set(px, py, color);
                }
            }
        }
    }

    pub fn circle(&mut self, cx: i32, cy: i32, radius: i32, color: u32) {
        let r2 = radius * radius;
        for py in (cy - radius)..=(cy + radius) {
            for px in (cx - radius)..=(cx + radius) {
                let dx = px - cx;
                let dy = py - cy;
                if dx * dx + dy * dy <= r2 {
                    self.set(px, py, color);
                }
            }
        }
    }
}

fn point_in_polygon(x: f32, y: f32, points: &[(i32, i32)]) -> bool {
    let mut inside = false;
    let mut j = points.len() - 1;
    for i in 0..points.len() {
        let (xi, yi) = (points[i].0 as f32, points[i].1 as f32);
        let (xj, yj) = (points[j].0 as f32, points[j].1 as f32);
        let intersects = ((yi > y) != (yj > y))
            && (x < (xj - xi) * (y - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping_does_not_panic() {
        let mut data = vec![0u8; 16 * 8 * 4];
        let mut c = Canvas::new(16, 8, &mut data);
        c.fill_rect(-10, -10, 100, 100, rgb(1, 2, 3));
        c.text(15, 7, 2, rgb(255, 255, 255), "overflow");
        c.circle(0, 0, 5, rgb(0, 0, 0));
    }

    #[test]
    fn pixel_layout_is_argb() {
        let mut data = vec![0u8; 4];
        {
            let mut c = Canvas::new(1, 1, &mut data);
            c.set(0, 0, argb(0x11, 0x22, 0x33, 0x44));
        }
        assert_eq!(data, vec![0x44, 0x33, 0x22, 0x11]);
    }
}
