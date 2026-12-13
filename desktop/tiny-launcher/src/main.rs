// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-launcher` — a toolkit-free application launcher.
//!
//! It speaks the core Wayland protocol plus `zwlr_layer_shell_v1` directly:
//! `wl_seat` for keyboard/pointer input, `wl_shm` for ARGB8888 pixels and a
//! single layer surface in the overlay layer. No xdg-shell toplevel, toolkit,
//! compositor IPC or DBus is involved.

mod desktop;
mod fuzzy;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::exit;

use tiny_ui::canvas::{rgb, Canvas};
use tiny_ui::keymap::{is_modifier, Key, Modifiers};
use tiny_ui::shm::{self, ShmBuffer};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_pointer::{self, WlPointer},
    wl_registry::WlRegistry,
    wl_seat::{self, Capability, WlSeat},
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

const BG: u32 = rgb(0x0b, 0x10, 0x17);
const PANEL: u32 = rgb(0x11, 0x18, 0x22);
const PANEL_HI: u32 = rgb(0x17, 0x22, 0x2e);
const TEXT: u32 = rgb(0xe6, 0xed, 0xf3);
const DIM: u32 = rgb(0x7a, 0x8a, 0x9a);
const UNSELECTED: u32 = rgb(0xc5, 0xd1, 0xdc);
const MUTED: u32 = rgb(0x46, 0x55, 0x69);
const ACCENT: u32 = tiny_ui::logo::ACCENT;
const SELECTED: u32 = rgb(0x14, 0x2b, 0x40);
const ERROR: u32 = rgb(0xf8, 0x71, 0x71);
const HEADER_H: i32 = 64;
const FOOTER_H: i32 = 28;
const ITEM_H: i32 = 36;

struct Config {
    width: u32,
    height: u32,
    font_scale: i32,
    terminal: Vec<String>,
    app_dirs: Vec<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            width: 760,
            height: 440,
            font_scale: 2,
            terminal: vec!["foot".into(), "-e".into()],
            app_dirs: Vec::new(),
        }
    }
}

impl Config {
    fn load(path: Option<&Path>) -> Self {
        let mut config = Self::default();
        let Some(path) = path else {
            return config;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return config;
        };
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "width" => {
                    if let Ok(v) = value.parse::<u32>() {
                        config.width = v.clamp(320, 4096);
                    }
                }
                "height" => {
                    if let Ok(v) = value.parse::<u32>() {
                        config.height = v.clamp(160, 2048);
                    }
                }
                "font_scale" => {
                    if let Ok(v) = value.parse::<i32>() {
                        config.font_scale = v.clamp(1, 4);
                    }
                }
                "terminal" => {
                    if let Some(argv) = desktop::parse_exec(value) {
                        config.terminal = argv;
                    }
                }
                "applications_dirs" => {
                    config.app_dirs = value
                        .split(':')
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .collect();
                }
                _ => {}
            }
        }
        config
    }
}

struct Options {
    config: Option<PathBuf>,
    help: bool,
}

fn parse_args() -> Options {
    let mut options = Options {
        config: None,
        help: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" | "-c" => options.config = args.next().map(PathBuf::from),
            "--help" | "-h" => options.help = true,
            _ => {}
        }
    }
    options
}

fn main() {
    if let Err(err) = run() {
        eprintln!("tiny-launcher: {err}");
        exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let options = parse_args();
    if options.help {
        println!(
            "tiny-launcher {}\n\nUSAGE:\n  tiny-launcher [--config PATH]\n\n\
             Requires a compositor implementing zwlr_layer_shell_v1 (MangoWC).",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }

    let config = Config::load(options.config.as_deref());
    let entries = desktop::Loader::from_environment(&config.app_dirs).load();

    let connection = Connection::connect_to_env()?;
    let (globals, mut event_queue) = registry_queue_init::<Launcher>(&connection)?;
    let qh = event_queue.handle();

    let compositor: WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&qh, 4..=7, ())?;
    let layer_shell: ZwlrLayerShellV1 = globals
        .bind(&qh, 1..=4, ())
        .map_err(|err| format!("this compositor lacks zwlr_layer_shell_v1: {err}"))?;

    let surface = compositor.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        None,
        Layer::Overlay,
        "tiny-launcher".to_string(),
        &qh,
        (),
    );
    layer_surface.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
    layer_surface.set_margin(24, 0, 0, 0);
    layer_surface.set_size(0, config.height);
    layer_surface.set_exclusive_zone(-1);
    layer_surface.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    surface.commit();

    let mut launcher = Launcher {
        running: true,
        width: config.width,
        height: config.height,
        config,
        entries,
        filtered: Vec::new(),
        query: String::new(),
        selected: 0,
        scroll: 0,
        error: None,
        mods: Modifiers::default(),
        _compositor: compositor.clone(),
        _seat: seat.clone(),
        shm,
        surface,
        _layer_surface: layer_surface,
        keyboard: None,
        pointer: None,
        pointer_pos: (0.0, 0.0),
        pointer_inside: false,
        buffers: Vec::new(),
    };
    launcher.filtered = (0..launcher.entries.len()).collect();
    launcher.refresh();

    event_queue.roundtrip(&mut launcher)?;
    while launcher.running {
        event_queue.blocking_dispatch(&mut launcher)?;
    }
    Ok(())
}

struct Launcher {
    running: bool,
    width: u32,
    height: u32,
    config: Config,
    entries: Vec<desktop::DesktopEntry>,
    filtered: Vec<usize>,
    query: String,
    selected: usize,
    scroll: usize,
    error: Option<String>,
    mods: Modifiers,
    _compositor: WlCompositor,
    _seat: WlSeat,
    shm: WlShm,
    surface: WlSurface,
    _layer_surface: ZwlrLayerSurfaceV1,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    pointer_pos: (f64, f64),
    pointer_inside: bool,
    buffers: Vec<ShmBuffer>,
}

impl Launcher {
    fn visible_items(&self) -> usize {
        ((self.height as i32 - HEADER_H - FOOTER_H) / ITEM_H).max(1) as usize
    }

    fn refresh(&mut self) {
        let hits = fuzzy::filter(&self.entries, &self.query);
        self.filtered = hits.into_iter().map(|hit| hit.index).collect();
        if self.filtered.is_empty() {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(self.filtered.len() - 1);
            self.ensure_visible();
        }
    }

    fn ensure_visible(&mut self) {
        let visible = self.visible_items();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        let max_scroll = self.filtered.len().saturating_sub(visible);
        self.scroll = self.scroll.min(max_scroll);
    }

    fn move_selection(&mut self, delta: i32) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as i32;
        self.selected = (self.selected as i32 + delta).clamp(0, len - 1) as usize;
        self.ensure_visible();
    }

    fn launch_selected(&mut self) {
        let Some(&index) = self.filtered.get(self.selected) else {
            return;
        };
        let entry = self.entries[index].clone();
        match desktop::launch(&entry, &self.config.terminal) {
            Ok(()) => self.running = false,
            Err(err) => self.error = Some(format!("cannot launch {}: {err}", entry.name)),
        }
    }

    fn item_at(&self, y: f64) -> Option<usize> {
        let y = y as i32;
        if y < HEADER_H || y >= self.height as i32 - FOOTER_H {
            return None;
        }
        let row = ((y - HEADER_H) / ITEM_H) as usize + self.scroll;
        if row < self.filtered.len() {
            Some(row)
        } else {
            None
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let Ok(mut buffer) = shm::create(&self.shm, qh, self.width, self.height) else {
            return;
        };
        {
            let mut canvas = Canvas::new(self.width, self.height, buffer.pixels_mut());
            self.paint(&mut canvas);
        }
        self.surface.attach(Some(&buffer.buffer), 0, 0);
        self.surface
            .damage_buffer(0, 0, self.width as i32, self.height as i32);
        self.surface.commit();
        self.buffers.push(buffer);
    }

    fn paint(&self, canvas: &mut Canvas<'_>) {
        let width = self.width as i32;
        let height = self.height as i32;
        canvas.fill(BG);
        canvas.fill_rect(0, 0, width, HEADER_H, PANEL);

        tiny_ui::logo::draw(canvas, 18, 14, 36);

        let scale = self.config.font_scale;
        let query_x = 68;
        let query_y = 24;
        if self.query.is_empty() {
            canvas.text(query_x, query_y, scale, MUTED, "Search applications");
        }
        let end = canvas.text(query_x, query_y, scale, TEXT, &self.query);
        canvas.fill_rect(end + 2, query_y, 3, 8 * scale, ACCENT);

        let count = format!("{} apps", self.entries.len());
        let count_x = width - 16 - Canvas::text_width(&count, 1);
        canvas.text(count_x, 28, 1, DIM, &count);
        canvas.fill_rect(0, HEADER_H - 1, width, 1, PANEL_HI);

        if self.filtered.is_empty() {
            canvas.text(24, HEADER_H + 24, 2, DIM, "No matching applications");
        }

        let visible = self.visible_items();
        let list_end = (height - FOOTER_H).min(height);
        for (position, &index) in self
            .filtered
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(visible)
        {
            let y = HEADER_H + (position - self.scroll) as i32 * ITEM_H;
            if y + ITEM_H > list_end {
                break;
            }
            let selected = position == self.selected;
            if selected {
                canvas.fill_rect(0, y, width, ITEM_H, SELECTED);
                canvas.fill_rect(0, y, 3, ITEM_H, ACCENT);
            }
            let entry = &self.entries[index];
            let chip = chip_color(&entry.id);
            canvas.fill_rect(16, y + 8, 20, 20, chip);
            let initial = entry
                .name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .next()
                .unwrap_or('?');
            canvas.text(22, y + 10, 2, rgb(0x0b, 0x10, 0x17), &initial.to_string());
            let name_x = 48;
            let right_pad = if entry.terminal { 48 } else { 16 };
            canvas.text_clipped(
                name_x,
                y + 10,
                scale,
                if selected { TEXT } else { UNSELECTED },
                &entry.name,
                width - name_x - right_pad,
            );
            if entry.terminal {
                canvas.text(width - 34, y + 14, 1, ACCENT, "term");
            }
        }

        if self.filtered.len() > visible {
            let track_x = width - 6;
            let track_h = list_end - HEADER_H;
            canvas.fill_rect(track_x, HEADER_H, 3, track_h, PANEL_HI);
            let thumb_h = ((visible as i32 * track_h) / self.filtered.len() as i32).max(8);
            let max_offset = self.filtered.len().saturating_sub(visible).max(1) as i32;
            let thumb_y = HEADER_H
                + ((self.scroll as i32 * (track_h - thumb_h)) / max_offset).clamp(0, track_h);
            canvas.fill_rect(track_x, thumb_y, 3, thumb_h, DIM);
        }

        canvas.fill_rect(0, height - FOOTER_H, width, FOOTER_H, PANEL);
        canvas.fill_rect(0, height - FOOTER_H, width, 1, PANEL_HI);
        let footer_y = height - FOOTER_H + 10;
        if let Some(error) = &self.error {
            canvas.text_clipped(16, footer_y, 1, ERROR, error, width - 32);
        } else {
            canvas.text(
                16,
                footer_y,
                1,
                DIM,
                "Enter open   Esc close   Up/Down move   Ctrl+U clear",
            );
        }
    }

    fn handle_key(&mut self, keycode: u32, pressed: bool, qh: &QueueHandle<Self>) {
        if !pressed || is_modifier(keycode) {
            return;
        }
        let key = self.mods.translate(keycode);
        if self.mods.ctrl {
            match key {
                Key::Char('u') => self.query.clear(),
                Key::Char('w') => delete_word(&mut self.query),
                Key::Char('n') => self.move_selection(1),
                Key::Char('p') => self.move_selection(-1),
                Key::Escape | Key::Char('c') | Key::Char('q') => {
                    self.running = false;
                    return;
                }
                _ => return,
            }
            self.selected = 0;
            self.scroll = 0;
            self.refresh();
            self.draw(qh);
            return;
        }

        match key {
            Key::Escape => {
                self.running = false;
                return;
            }
            Key::Enter => {
                self.launch_selected();
                if self.running {
                    self.draw(qh);
                }
                return;
            }
            Key::Backspace => {
                self.query.pop();
                self.selected = 0;
            }
            Key::Char(c) if !c.is_control() => {
                if self.query.chars().count() < 128 {
                    self.query.push(c);
                    self.selected = 0;
                }
            }
            Key::Up => self.move_selection(-1),
            Key::Down | Key::Tab => self.move_selection(1),
            Key::PageUp => self.move_selection(-(self.visible_items() as i32)),
            Key::PageDown => self.move_selection(self.visible_items() as i32),
            Key::Home => {
                self.selected = 0;
                self.ensure_visible();
            }
            Key::End => {
                self.selected = self.filtered.len().saturating_sub(1);
                self.ensure_visible();
            }
            _ => return,
        }
        self.refresh();
        self.draw(qh);
    }
}

fn delete_word(query: &mut String) {
    while query.ends_with(' ') {
        query.pop();
    }
    while let Some(ch) = query.chars().last() {
        if ch.is_whitespace() {
            break;
        }
        query.pop();
    }
}

fn chip_color(seed: &str) -> u32 {
    let palette = [
        rgb(0x3b, 0x82, 0xf6),
        rgb(0x22, 0xc5, 0x5e),
        rgb(0xf5, 0x9e, 0x0b),
        rgb(0xef, 0x44, 0x44),
        rgb(0xa8, 0x55, 0xf7),
        rgb(0x14, 0xb8, 0xa6),
    ];
    let hash = seed
        .bytes()
        .fold(0u32, |acc, byte| acc.wrapping_mul(31).wrapping_add(byte as u32));
    palette[(hash as usize) % palette.len()]
}

impl Dispatch<WlRegistry, GlobalListContents> for Launcher {
    fn event(
        _state: &mut Self,
        _proxy: &WlRegistry,
        _event: <WlRegistry as Proxy>::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Launcher: ignore WlCompositor);
delegate_noop!(Launcher: ignore WlSurface);
delegate_noop!(Launcher: ignore WlShm);
delegate_noop!(Launcher: ignore WlShmPool);
delegate_noop!(Launcher: ignore ZwlrLayerShellV1);

impl Dispatch<WlBuffer, ()> for Launcher {
    fn event(
        state: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.buffers.retain(|slot| slot.buffer.id() != buffer.id());
        }
    }
}

impl Dispatch<WlSeat, ()> for Launcher {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            let caps = match capabilities {
                WEnum::Value(caps) => caps,
                WEnum::Unknown(_) => return,
            };
            if caps.contains(Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if caps.contains(Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Launcher {
    fn event(
        state: &mut Self,
        _keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Key { key, state: key_state, .. } => {
                if let WEnum::Value(key_state) = key_state {
                    let pressed = key_state == wl_keyboard::KeyState::Pressed;
                    state.handle_key(key, pressed, qh);
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_locked,
                ..
            } => {
                state.mods.apply(mods_depressed, mods_locked);
            }
            wl_keyboard::Event::Keymap { fd, .. } => {
                drop(fd);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for Launcher {
    fn event(
        state: &mut Self,
        _pointer: &WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                if surface.id() == state.surface.id() {
                    state.pointer_inside = true;
                    state.pointer_pos = (surface_x, surface_y);
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if surface.id() == state.surface.id() {
                    state.pointer_inside = false;
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_pos = (surface_x, surface_y);
                if state.pointer_inside {
                    if let Some(row) = state.item_at(surface_y) {
                        if row != state.selected {
                            state.selected = row;
                            state.draw(qh);
                        }
                    }
                }
            }
            wl_pointer::Event::Button {
                button, state: button_state, ..
            } => {
                if button != 0x110 {
                    return;
                }
                if let WEnum::Value(wl_pointer::ButtonState::Pressed) = button_state {
                    if let Some(row) = state.item_at(state.pointer_pos.1) {
                        state.selected = row;
                        state.launch_selected();
                        if state.running {
                            state.draw(qh);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for Launcher {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: <ZwlrLayerSurfaceV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                if width > 0 {
                    state.width = width;
                }
                if height > 0 {
                    state.height = height;
                }
                state.draw(qh);
            }
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Closed => {
                state.running = false;
            }
            _ => {}
        }
    }
}

