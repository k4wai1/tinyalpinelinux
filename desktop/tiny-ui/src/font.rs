// SPDX-License-Identifier: GPL-3.0-or-later
//! Access to the embedded 8x8 bitmap font.
//!
//! `font8x8` is MIT licensed (compatible with GPL-3.0-or-later) and ships the glyph data as
//! plain bytes, so no fontconfig, FreeType, Pango or Cairo is required. Only
//! the Basic Latin subset is used; non-ASCII characters render as `?`.

use font8x8::UnicodeFonts;

pub const GLYPH_W: i32 = 8;
pub const GLYPH_H: i32 = 8;

/// Return the eight rows of `ch`, falling back to `?`.
pub fn glyph(ch: char) -> [u8; 8] {
    font8x8::BASIC_FONTS
        .get(ch)
        .or_else(|| font8x8::BASIC_FONTS.get('?'))
        .unwrap_or([0u8; 8])
}
