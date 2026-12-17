// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure, testable networking helpers for `tiny-net`.
//!
//! The binary includes this module with `#[path = "../net/mod.rs"]`, the same
//! pattern used for `tui.rs` and `coldplug.rs`. Nothing here links a network
//! stack: the modules only parse `/sys`, `iw`, `ip` and `wpa_cli` output and
//! build the argv/configuration strings the binary runs.

pub mod detect;
pub mod status;
pub mod wpa;
