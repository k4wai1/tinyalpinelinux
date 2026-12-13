// SPDX-License-Identifier: GPL-3.0-or-later
//! Procedural rendering of the TinyAlpine mark.
//!
//! This mirrors the geometry and colours of `assets/icon.svg` (read-only
//! reference) so the launcher can draw the mark without shipping an SVG
//! rasteriser or embedding a derived asset. Packaging instructions for the
//! real SVG live in `desktop/README.md`.

use crate::canvas::{rgb, Canvas};

const ALPINE_BLUE: u32 = 0x0d_59_7f;
const LIGHT_BLUE: u32 = 0x7d_d3_fc;
const WHITE: u32 = 0xff_ff_ff;

/// Draw the mark into a `size`×`size` square whose top-left corner is at
/// `(x, y)`. Geometry is scaled from the 128×128 SVG viewBox.
pub fn draw(canvas: &mut Canvas<'_>, x: i32, y: i32, size: i32) {
    if size <= 0 {
        return;
    }
    let s = size as f32 / 128.0;
    let p = |px: f32, py: f32| -> (i32, i32) {
        (
            x + (px * s).round() as i32,
            y + (py * s).round() as i32,
        )
    };

    let hexagon = [
        p(116.0, 64.0),
        p(90.0, 109.03),
        p(38.0, 109.03),
        p(12.0, 64.0),
        p(38.0, 18.97),
        p(90.0, 18.97),
    ];
    canvas.polygon(&hexagon, ALPINE_BLUE);

    let a_body = [
        p(35.13, 83.0),
        p(64.0, 33.0),
        p(75.88, 53.57),
        p(67.25, 58.55),
        p(64.0, 52.92),
        p(46.63, 83.0),
    ];
    canvas.polygon(&a_body, WHITE);

    let a_leg = [
        p(78.12, 57.47),
        p(92.87, 83.0),
        p(81.37, 83.0),
        p(69.5, 62.45),
    ];
    canvas.polygon(&a_leg, LIGHT_BLUE);

    let (cx, cy) = p(64.0, 76.5);
    canvas.circle(cx, cy, (6.5 * s).round() as i32, WHITE);
}

/// Colour used by the rest of the UI to match the mark.
pub const ACCENT: u32 = rgb(0x7d, 0xd3, 0xfc);
