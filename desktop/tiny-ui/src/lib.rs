// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared, toolkit-free rendering and input helpers for the TinyAlpine
//! Wayland clients.
//!
//! Everything here is deliberately small: a software canvas over `wl_shm`
//! memory, an 8x8 bitmap font, a US-layout key map and a procedural version
//! of the TinyAlpine mark. No GTK, Qt, Electron, glibc-only API or systemd
//! dependency is involved.

pub mod canvas;
pub mod font;
pub mod keymap;
pub mod logo;
pub mod shm;

pub use canvas::Canvas;
