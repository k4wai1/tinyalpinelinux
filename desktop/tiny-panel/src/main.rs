// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-panel` — a layer-shell control bar for TinyAlpine.
//!
//! The panel is a single `zwlr_layer_surface_v1` anchored to the top edge.
//! It toggles prebuilt SquashFS extensions and starts `tiny-persist` / `tiny-apk`
//! through absolute, operator-configurable paths, so it does not link against
//! or assume the core-rs build tree.

mod config;

use std::error::Error;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use tiny_ui::canvas::{rgb, Canvas};
use tiny_ui::shm::{self, ShmBuffer};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_compositor::WlCompositor,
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

const PANEL: u32 = rgb(0x11, 0x18, 0x22);
const PANEL_HI: u32 = rgb(0x1c, 0x2a, 0x38);
const BORDER: u32 = rgb(0x25, 0x36, 0x46);
const TEXT: u32 = rgb(0xe6, 0xed, 0xf3);
const DIM: u32 = rgb(0x8b, 0x9b, 0xab);
const ACCENT: u32 = tiny_ui::logo::ACCENT;
const ACCENT_DARK: u32 = rgb(0x0d, 0x3b, 0x5c);
const ERROR: u32 = rgb(0xf8, 0x71, 0x71);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Toggle(usize),
    Persist,
    Launcher,
}

#[derive(Clone, Copy)]
struct Hitbox {
    x: i32,
    width: i32,
    action: Action,
}

struct Options {
    config: Option<PathBuf>,
    help: bool,
}

fn parse_args() -> Options {
    let mut options = Options {
        config: std::env::var_os("TINY_PANEL_CONFIG").map(PathBuf::from),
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
        eprintln!("tiny-panel: {err}");
        exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let options = parse_args();
    if options.help {
        println!(
            "tiny-panel {}\n\nUSAGE:\n  tiny-panel [--config PATH]\n\n\
             Reads desktop.conf and extensions.conf, then opens a \
             zwlr_layer_shell_v1 bar. MangoWC is the reference compositor.",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }

    let config = config::Config::load(options.config.as_deref());
    let extensions = config::load_extensions(&config.extensions_conf);

    let connection = Connection::connect_to_env()?;
    let (globals, mut event_queue) = registry_queue_init::<Panel>(&connection)?;
    let qh = event_queue.handle();

    let compositor: WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&qh, 4..=7, ())?;
    let layer_shell: ZwlrLayerShellV1 = globals
        .bind(&qh, 1..=4, ())
        .map_err(|err| format!("this compositor lacks zwlr_layer_shell_v1: {err}"))?;

    let height = config.height;
    let surface = compositor.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        None,
        Layer::Top,
        "tiny-panel".to_string(),
        &qh,
        (),
    );
    layer_surface.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
    layer_surface.set_size(0, height);
    layer_surface.set_exclusive_zone(height as i32);
    layer_surface.set_keyboard_interactivity(KeyboardInteractivity::None);
    surface.commit();

    let mut panel = Panel {
        running: true,
        width: 1024,
        height,
        config,
        extensions,
        status: String::from("TinyAlpine desktop"),
        status_error: false,
        hover: None,
        hitboxes: Vec::new(),
        _compositor: compositor,
        _seat: seat,
        shm,
        surface,
        _layer_surface: layer_surface,
        pointer: None,
        pointer_pos: (0.0, 0.0),
        pointer_inside: false,
        buffers: Vec::new(),
    };

    event_queue.roundtrip(&mut panel)?;
    while panel.running {
        event_queue.blocking_dispatch(&mut panel)?;
    }
    Ok(())
}

struct Panel {
    running: bool,
    width: u32,
    height: u32,
    config: config::Config,
    extensions: Vec<config::Extension>,
    status: String,
    status_error: bool,
    hover: Option<usize>,
    hitboxes: Vec<Hitbox>,
    _compositor: WlCompositor,
    _seat: WlSeat,
    shm: WlShm,
    surface: WlSurface,
    _layer_surface: ZwlrLayerSurfaceV1,
    pointer: Option<WlPointer>,
    pointer_pos: (f64, f64),
    pointer_inside: bool,
    buffers: Vec<ShmBuffer>,
}

impl Panel {
    fn set_status(&mut self, message: impl Into<String>, error: bool) {
        self.status = format!("{} {}", now_hms(), message.into());
        self.status_error = error;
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

    fn paint(&mut self, canvas: &mut Canvas<'_>) {
        self.hitboxes.clear();
        let width = self.width as i32;
        let height = self.height as i32;
        canvas.fill(PANEL);

        tiny_ui::logo::draw(canvas, 8, 7, 18);
        canvas.text(32, height / 2 - 4, 1, TEXT, "TinyAlpine");

        let persist_w = 64;
        let apps_w = 44;
        let persist_x = width - 8 - persist_w;
        let apps_x = persist_x - 8 - apps_w;
        let status_w = 168;
        let status_x = apps_x - 10 - status_w;
        let chips_end = status_x - 10;

        canvas.text_clipped(
            status_x,
            height / 2 - 4,
            1,
            if self.status_error { ERROR } else { DIM },
            &self.status,
            status_w,
        );

        let mut x = 104;
        let mut hidden = 0usize;
        for (index, extension) in self.extensions.iter().enumerate() {
            let label = format!(
                "{} {}",
                if extension.enabled { "[x]" } else { "[ ]" },
                extension.id
            );
            let chip_w = Canvas::text_width(&label, 1) + 14;
            if x + chip_w > chips_end {
                hidden += 1;
                continue;
            }
            let action = Action::Toggle(index);
            let hovered = self.hover == Some(self.hitboxes.len());
            draw_button(
                canvas,
                x,
                5,
                chip_w,
                height - 10,
                &label,
                extension.enabled,
                hovered,
            );
            self.hitboxes.push(Hitbox {
                x,
                width: chip_w,
                action,
            });
            x += chip_w + 6;
        }
        if self.extensions.is_empty() {
            canvas.text(104, height / 2 - 4, 1, DIM, "sin extensiones");
        } else if hidden > 0 {
            canvas.text(x, height / 2 - 4, 1, DIM, &format!("+{hidden}"));
        }

        let apps_hovered = self.hover == Some(self.hitboxes.len());
        draw_button(canvas, apps_x, 5, apps_w, height - 10, "Apps", false, apps_hovered);
        self.hitboxes.push(Hitbox {
            x: apps_x,
            width: apps_w,
            action: Action::Launcher,
        });

        let persist_hovered = self.hover == Some(self.hitboxes.len());
        draw_button(
            canvas,
            persist_x,
            5,
            persist_w,
            height - 10,
            "Persist",
            true,
            persist_hovered,
        );
        self.hitboxes.push(Hitbox {
            x: persist_x,
            width: persist_w,
            action: Action::Persist,
        });

        canvas.fill_rect(0, height - 1, width, 1, BORDER);
    }

    fn hitbox_at(&self, x: f64, y: f64) -> Option<(usize, Action)> {
        if y < 0.0 || y >= self.height as f64 {
            return None;
        }
        self.hitboxes
            .iter()
            .enumerate()
            .find(|(_, hit)| x >= hit.x as f64 && x < (hit.x + hit.width) as f64)
            .map(|(index, hit)| (index, hit.action))
    }

    fn activate(&mut self, action: Action, qh: &QueueHandle<Self>) {
        match action {
            Action::Toggle(index) => self.toggle_extension(index),
            Action::Persist => self.persist(),
            Action::Launcher => self.start_launcher(),
        }
        self.draw(qh);
    }

    fn toggle_extension(&mut self, index: usize) {
        let Some(extension) = self.extensions.get_mut(index) else {
            return;
        };
        extension.enabled = !extension.enabled;
        let id = extension.id.clone();
        let image = extension.image.clone();
        let enabled = extension.enabled;

        match config::write_extensions(&self.config.extensions_conf, &self.extensions) {
            Ok(()) => {
                let state = if enabled { "on" } else { "off" };
                self.set_status(format!("{id}: {state}"), false);
            }
            Err(err) => {
                self.set_status(format!("{id}: no se pudo guardar ({err})"), true);
                return;
            }
        }

        let invocation = if self.config.extension_mode == "apk" {
            self.config.tiny_apk.as_ref().map(|program| {
                let args = if enabled {
                    vec![
                        OsString::from("add"),
                        OsString::from(id.as_str()),
                        OsString::from("--image"),
                        image.clone().into_os_string(),
                    ]
                } else {
                    vec![OsString::from("del"), OsString::from(id.as_str())]
                };
                (program.clone(), args)
            })
        } else {
            self.config.ext_toggle_hook.as_ref().map(|program| {
                (
                    program.clone(),
                    vec![
                        OsString::from(id.as_str()),
                        OsString::from(if enabled { "on" } else { "off" }),
                        image.clone().into_os_string(),
                    ],
                )
            })
        };

        if let Some((program, args)) = invocation {
            if let Err(err) = self.spawn_logged(&program, &args) {
                self.set_status(format!("hook: {err}"), true);
            }
        }
    }

    fn persist(&mut self) {
        if self.config.backup_target.is_empty() {
            self.set_status("persist: falta backup_target", true);
            return;
        }
        // tiny-persist writes to `/` and needs CAP_SYS_ADMIN.
        if unsafe { libc::geteuid() } != 0 {
            self.set_status("persist: requiere root", true);
            return;
        }
        let args = vec![
            OsString::from("backup"),
            OsString::from(self.config.backup_target.as_str()),
        ];
        match self.spawn_logged(&self.config.tiny_persist.clone(), &args) {
            Ok(()) => self.set_status("persist: iniciado", false),
            Err(err) => self.set_status(format!("persist: {err}"), true),
        }
    }

    fn start_launcher(&mut self) {
        let Some(launcher) = self.config.launcher.clone() else {
            self.set_status("launcher no configurado", true);
            return;
        };
        match self.spawn_logged(&launcher, &[]) {
            Ok(()) => self.set_status("launcher abierto", false),
            Err(err) => self.set_status(format!("launcher: {err}"), true),
        }
    }

    fn spawn_logged(&self, program: &Path, args: &[OsString]) -> std::io::Result<()> {
        if !program.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} no existe", program.display()),
            ));
        }
        let log = open_log(&self.config.log_file);
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        match log {
            Some(file) => {
                let stderr = file.try_clone()?;
                command.stdout(Stdio::from(file)).stderr(Stdio::from(stderr));
            }
            None => {
                command.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        let child = command.spawn()?;
        drop(child);
        Ok(())
    }
}

fn draw_button(
    canvas: &mut Canvas<'_>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    label: &str,
    active: bool,
    hovered: bool,
) {
    let fill = if active { ACCENT_DARK } else { PANEL_HI };
    let fill = if hovered {
        if active {
            rgb(0x12, 0x53, 0x7d)
        } else {
            rgb(0x28, 0x3a, 0x4c)
        }
    } else {
        fill
    };
    canvas.fill_rect(x, y, width, height, fill);
    if active {
        canvas.stroke_rect(x, y, width, height, ACCENT);
    }
    let text_color = if active { TEXT } else { DIM };
    let label_w = Canvas::text_width(label, 1);
    canvas.text(x + (width - label_w) / 2, y + (height - 8) / 2, 1, text_color, label);
}

fn open_log(path: &Path) -> Option<std::fs::File> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

fn now_hms() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day = seconds % 86_400;
    format!("{:02}:{:02}", day / 3_600, (day % 3_600) / 60)
}

impl Dispatch<WlRegistry, GlobalListContents> for Panel {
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

delegate_noop!(Panel: ignore WlCompositor);
delegate_noop!(Panel: ignore WlSurface);
delegate_noop!(Panel: ignore WlShm);
delegate_noop!(Panel: ignore WlShmPool);
delegate_noop!(Panel: ignore ZwlrLayerShellV1);

impl Dispatch<WlBuffer, ()> for Panel {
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

impl Dispatch<WlSeat, ()> for Panel {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            if let WEnum::Value(caps) = capabilities {
                if caps.contains(Capability::Pointer) && state.pointer.is_none() {
                    state.pointer = Some(seat.get_pointer(qh, ()));
                }
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for Panel {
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
                    if let Some((index, _)) = state.hitbox_at(surface_x, surface_y) {
                        if state.hover != Some(index) {
                            state.hover = Some(index);
                            state.draw(qh);
                        }
                    }
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if surface.id() == state.surface.id() {
                    state.pointer_inside = false;
                    if state.hover.take().is_some() {
                        state.draw(qh);
                    }
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_pos = (surface_x, surface_y);
                if state.pointer_inside {
                    let hover = state
                        .hitbox_at(surface_x, surface_y)
                        .map(|(index, _)| index);
                    if hover != state.hover {
                        state.hover = hover;
                        state.draw(qh);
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
                    if let Some((_, action)) =
                        state.hitbox_at(state.pointer_pos.0, state.pointer_pos.1)
                    {
                        state.activate(action, qh);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for Panel {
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
