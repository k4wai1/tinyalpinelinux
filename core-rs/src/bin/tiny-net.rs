// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-net` — small Ethernet/Wi-Fi network front-end (CLI + TUI).
//!
//! It never links a networking stack: it drives the Alpine/system tools `ip`,
//! `udhcpc`, `iw`, `wpa_supplicant` and `wpa_cli`. Interfaces are auto-detected
//! from `/sys/class/net` (excluding `lo`). Every command can be printed with
//! `--dry-run`, which is also what the unit tests exercise; no hardware or root
//! is required to validate the planners.
//!
//! Subcommands: `up [iface]`, `status [iface]`, `scan`, `connect <ssid>
//! [--password P]`, `disconnect` and `tui`. Global options: `--interface IFACE`
//! (optional; auto-detected when omitted) and `--dry-run`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

#[path = "../tui.rs"]
mod tui;

const WPA_CONF_DIR: &str = "/run/tiny-net";
const SYS_CLASS_NET: &str = "/sys/class/net";

#[derive(Debug)]
struct NetError(String);

impl NetError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<io::Error> for NetError {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

type Result<T> = std::result::Result<T, NetError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InterfaceKind {
    Ethernet,
    Wifi,
    Other,
}

impl InterfaceKind {
    fn label(self) -> &'static str {
        match self {
            InterfaceKind::Ethernet => "ethernet",
            InterfaceKind::Wifi => "wifi",
            InterfaceKind::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Interface {
    name: String,
    kind: InterfaceKind,
}

/// One entry of `/sys/class/net`, pre-resolved into the flags we care about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NetEntry {
    name: String,
    has_device: bool,
    has_wireless: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WifiNetwork {
    ssid: String,
    signal_dbm: Option<i32>,
    frequency_mhz: Option<u32>,
    security: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct Cli {
    dry_run: bool,
    interface: Option<String>,
    password: Option<String>,
    positionals: Vec<String>,
}

fn parse_cli(args: &[String]) -> Result<Cli> {
    let mut cli = Cli {
        dry_run: false,
        interface: None,
        password: None,
        positionals: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => cli.dry_run = true,
            "--interface" | "-i" => {
                index += 1;
                cli.interface = Some(
                    args.get(index)
                        .ok_or_else(|| NetError::new("--interface requiere un nombre"))?
                        .clone(),
                );
            }
            "--password" | "-p" => {
                index += 1;
                cli.password = Some(
                    args.get(index)
                        .ok_or_else(|| NetError::new("--password requiere un valor"))?
                        .clone(),
                );
            }
            "-h" | "--help" => cli.positionals.push("help".into()),
            other if other.starts_with('-') => {
                return Err(NetError::new(format!("opción desconocida: {other}")));
            }
            other => cli.positionals.push(other.to_string()),
        }
        index += 1;
    }
    Ok(cli)
}

fn validate_interface(interface: &str) -> Result<()> {
    if interface.is_empty()
        || interface.len() > 32
        || interface
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.'))
    {
        return Err(NetError::new(format!(
            "nombre de interfaz inválido: {interface:?}"
        )));
    }
    Ok(())
}

/// Classify an interface using its name plus `/sys/class/net` flags.
fn classify_interface(name: &str, has_device: bool, has_wireless: bool) -> InterfaceKind {
    if has_wireless || name.starts_with("wlan") {
        InterfaceKind::Wifi
    } else if name.starts_with("eth") || name.starts_with("en") || has_device {
        InterfaceKind::Ethernet
    } else {
        InterfaceKind::Other
    }
}

/// Pure detection helper: classify a list of `/sys/class/net` entries.
fn detect_interfaces_from_entries(entries: &[NetEntry]) -> Vec<Interface> {
    let mut interfaces: Vec<Interface> = entries
        .iter()
        .filter(|entry| entry.name != "lo")
        .map(|entry| Interface {
            name: entry.name.clone(),
            kind: classify_interface(&entry.name, entry.has_device, entry.has_wireless),
        })
        .collect();
    interfaces.sort_by(|left, right| left.name.cmp(&right.name));
    interfaces
}

fn detect_interfaces() -> Vec<Interface> {
    let Ok(read_dir) = fs::read_dir(SYS_CLASS_NET) else {
        return Vec::new();
    };
    let entries: Vec<NetEntry> = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let base = entry.path();
            NetEntry {
                has_device: base.join("device").exists(),
                has_wireless: base.join("wireless").exists(),
                name,
            }
        })
        .collect();
    detect_interfaces_from_entries(&entries)
}

fn is_wifi_interface(interface: &str) -> bool {
    let base = PathBuf::from(SYS_CLASS_NET).join(interface);
    base.join("wireless").exists() || interface.starts_with("wlan")
}

/// Resolve the interface to use: explicit positional, `--interface`, or the
/// first suitable auto-detected interface.
fn chosen_interface(cli: &Cli, positional: Option<&str>, want_wifi: bool) -> Result<String> {
    if let Some(name) = positional.or(cli.interface.as_deref()) {
        validate_interface(name)?;
        return Ok(name.to_string());
    }
    let interfaces = detect_interfaces();
    let chosen = if want_wifi {
        interfaces
            .iter()
            .find(|interface| interface.kind == InterfaceKind::Wifi)
    } else {
        interfaces
            .iter()
            .find(|interface| interface.kind == InterfaceKind::Ethernet)
            .or_else(|| {
                interfaces
                    .iter()
                    .find(|interface| interface.kind == InterfaceKind::Wifi)
            })
    };
    chosen.map(|interface| interface.name.clone()).ok_or_else(|| {
        NetError::new(if want_wifi {
            "no se detectó ninguna interfaz Wi-Fi (usa --interface)"
        } else {
            "no se detectó ninguna interfaz de red (usa --interface)"
        })
    })
}

fn scan_argv(interface: &str) -> Vec<String> {
    vec!["iw".into(), "dev".into(), interface.into(), "scan".into()]
}

fn status_argv(interface: &str) -> Vec<String> {
    vec!["iw".into(), "dev".into(), interface.into(), "link".into()]
}

fn addr_argv(interface: &str) -> Vec<String> {
    vec![
        "ip".into(),
        "addr".into(),
        "show".into(),
        "dev".into(),
        interface.into(),
    ]
}

fn all_addr_argv() -> Vec<String> {
    vec!["ip".into(), "-br".into(), "addr".into()]
}

fn up_argv(interface: &str) -> Vec<Vec<String>> {
    vec![
        vec![
            "ip".into(),
            "link".into(),
            "set".into(),
            interface.into(),
            "up".into(),
        ],
        vec!["udhcpc".into(), "-i".into(), interface.into()],
    ]
}

fn disconnect_argv(interface: &str) -> Vec<String> {
    vec!["wpa_cli".into(), "-i".into(), interface.into(), "disconnect".into()]
}

fn connect_argv(interface: &str, config: &PathBuf) -> Vec<Vec<String>> {
    vec![
        vec![
            "ip".into(),
            "link".into(),
            "set".into(),
            interface.into(),
            "up".into(),
        ],
        vec![
            "iw".into(),
            "dev".into(),
            interface.into(),
            "set".into(),
            "power_save".into(),
            "off".into(),
        ],
        vec![
            "wpa_supplicant".into(),
            "-B".into(),
            "-i".into(),
            interface.into(),
            "-c".into(),
            config.display().to_string(),
        ],
        vec!["udhcpc".into(), "-i".into(), interface.into()],
    ]
}

fn escape_wpa(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn wpa_config(ssid: &str, password: Option<&str>) -> String {
    let mut out = String::from(
        "ctrl_interface=/run/wpa_supplicant\nupdate_config=1\n\nnetwork={\n",
    );
    out.push_str(&format!("\tssid=\"{}\"\n", escape_wpa(ssid)));
    match password {
        Some(password) if !password.is_empty() => {
            out.push_str(&format!("\tpsk=\"{}\"\n", escape_wpa(password)));
        }
        _ => out.push_str("\tkey_mgmt=NONE\n"),
    }
    out.push_str("}\n");
    out
}

/// Parse the text output of `iw dev <iface> scan`.
fn parse_iw_scan(text: &str) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();
    let mut current: Option<WifiNetwork> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("BSS ") {
            if let Some(network) = current.take() {
                networks.push(network);
            }
            current = Some(WifiNetwork {
                ssid: String::new(),
                signal_dbm: None,
                frequency_mhz: None,
                security: Vec::new(),
            });
            continue;
        }
        let Some(network) = current.as_mut() else {
            continue;
        };
        if let Some(value) = trimmed.strip_prefix("SSID:") {
            network.ssid = value.trim().to_string();
        } else if let Some(value) = trimmed.strip_prefix("signal:") {
            network.signal_dbm = value
                .split_whitespace()
                .next()
                .and_then(|token| token.parse::<f64>().ok())
                .map(|signal| signal as i32);
        } else if let Some(value) = trimmed.strip_prefix("freq:") {
            network.frequency_mhz = value
                .split_whitespace()
                .next()
                .and_then(|token| token.parse::<f32>().ok())
                .map(|freq| freq as u32);
        } else if trimmed.starts_with("RSN:") {
            if !network.security.iter().any(|item| item == "WPA2") {
                network.security.push("WPA2".into());
            }
        } else if trimmed.starts_with("WPA:") {
            if !network.security.iter().any(|item| item == "WPA") {
                network.security.push("WPA".into());
            }
        }
    }
    if let Some(network) = current {
        networks.push(network);
    }
    networks.retain(|network| !network.ssid.is_empty());
    networks.sort_by(|left, right| {
        right
            .signal_dbm
            .unwrap_or(-999)
            .cmp(&left.signal_dbm.unwrap_or(-999))
            .then_with(|| left.ssid.cmp(&right.ssid))
    });
    networks
}

fn run_argv(argv: &[String], dry_run: bool) -> Result<i32> {
    println!("$ {}", argv.join(" "));
    if dry_run {
        return Ok(0);
    }
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| NetError::new("argv vacío"))?;
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| NetError::new(format!("{program}: {error}")))?;
    Ok(status.code().unwrap_or(1))
}

fn cmd_up(cli: &Cli, explicit: Option<&str>) -> Result<()> {
    let interface = chosen_interface(cli, explicit, false)?;
    for argv in up_argv(&interface) {
        run_argv(&argv, cli.dry_run)?;
    }
    Ok(())
}

fn cmd_scan(cli: &Cli) -> Result<()> {
    let interface = chosen_interface(cli, None, true)?;
    let argv = scan_argv(&interface);
    if cli.dry_run {
        return run_argv(&argv, true).map(|_| ());
    }
    let output = Command::new(&argv[0])
        .args(&argv[1..])
        .output()
        .map_err(|error| NetError::new(format!("iw: {error}")))?;
    if !output.status.success() {
        return Err(NetError::new(format!(
            "iw scan falló: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let networks = parse_iw_scan(&String::from_utf8_lossy(&output.stdout));
    if networks.is_empty() {
        println!("sin redes visibles");
        return Ok(());
    }
    println!("{:<32} {:>8} {:>8}  {}", "SSID", "señal", "freq", "seguridad");
    for network in networks {
        println!(
            "{:<32} {:>8} {:>8}  {}",
            network.ssid,
            network
                .signal_dbm
                .map(|value| format!("{value} dBm"))
                .unwrap_or_else(|| "-".into()),
            network
                .frequency_mhz
                .map(|value| format!("{value} MHz"))
                .unwrap_or_else(|| "-".into()),
            if network.security.is_empty() {
                "abierta".to_string()
            } else {
                network.security.join("+")
            }
        );
    }
    Ok(())
}

fn cmd_connect(cli: &Cli, ssid: &str) -> Result<()> {
    let interface = chosen_interface(cli, None, true)?;
    if ssid.trim().is_empty() {
        return Err(NetError::new("SSID vacío"));
    }
    let config = PathBuf::from(WPA_CONF_DIR).join(format!("{interface}.conf"));
    let text = wpa_config(ssid, cli.password.as_deref());
    if cli.dry_run {
        println!("--- {} ---", config.display());
        print!("{text}");
    } else {
        fs::create_dir_all(WPA_CONF_DIR)?;
        fs::write(&config, &text)?;
        println!("configuración escrita en {}", config.display());
    }
    for argv in connect_argv(&interface, &config) {
        run_argv(&argv, cli.dry_run)?;
    }
    Ok(())
}

fn cmd_status(cli: &Cli, explicit: Option<&str>) -> Result<()> {
    if let Some(interface) = explicit.or(cli.interface.as_deref()) {
        validate_interface(interface)?;
        run_argv(&addr_argv(interface), cli.dry_run)?;
        if is_wifi_interface(interface) {
            run_argv(&status_argv(interface), cli.dry_run)?;
        }
        return Ok(());
    }
    let interfaces = detect_interfaces();
    if interfaces.is_empty() {
        println!("no se detectaron interfaces (excluyendo lo)");
    } else {
        for interface in &interfaces {
            println!("{} ({})", interface.name, interface.kind.label());
        }
    }
    run_argv(&all_addr_argv(), cli.dry_run)?;
    for interface in &interfaces {
        if interface.kind == InterfaceKind::Wifi {
            run_argv(&status_argv(&interface.name), cli.dry_run)?;
        }
    }
    Ok(())
}

fn cmd_disconnect(cli: &Cli) -> Result<()> {
    let interface = chosen_interface(cli, None, true)?;
    run_argv(&disconnect_argv(&interface), cli.dry_run).map(|_| ())
}

fn print_help() {
    println!(
        "tiny-net — red Ethernet/Wi-Fi (CLI + TUI)\n\
         \n\
         USO:\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] status [iface]\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] up [iface]\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] scan\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] connect <ssid> [--password P]\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] disconnect\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] tui\n\
         \n\
         Sin --interface se autodetecta desde /sys/class/net (excluye lo).\n\
         Usa ip, udhcpc, iw, wpa_supplicant y wpa_cli del sistema."
    );
}

fn net_sysfs() -> PathBuf {
    env::var_os("TINY_NET_SYSFS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(SYS_CLASS_NET))
}

fn list_interfaces(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn filter_interfaces(names: &[String], query: &str) -> Vec<String> {
    names
        .iter()
        .filter(|name| tui::contains_ci(query, name))
        .cloned()
        .collect()
}

fn interface_operstate(dir: &Path) -> String {
    fs::read_to_string(dir.join("operstate"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn interface_carrier(dir: &Path) -> String {
    fs::read_to_string(dir.join("carrier"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "-".into())
}

fn is_wireless(dir: &Path) -> bool {
    dir.join("wireless").exists() || dir.join("phy80211").exists()
}

fn run_capture(argv: &[String], dry_run: bool) -> String {
    let rendered = format!("$ {}", argv.join(" "));
    if dry_run {
        return rendered;
    }
    let Some((program, args)) = argv.split_first() else {
        return "argv vacío".into();
    };
    match Command::new(program).args(args).output() {
        Ok(output) => {
            let mut text = rendered;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stdout.trim().is_empty() {
                text.push('\n');
                text.push_str(stdout.trim_end());
            }
            if !stderr.trim().is_empty() {
                text.push('\n');
                text.push_str(stderr.trim_end());
            }
            if !output.status.success() {
                text.push_str(&format!("\n[exit {}]", output.status.code().unwrap_or(1)));
            }
            text
        }
        Err(error) => format!("{rendered}\n{program}: {error}"),
    }
}

fn scan_captured(interface: &str, dry_run: bool) -> (String, Vec<WifiNetwork>) {
    let argv = scan_argv(interface);
    if dry_run {
        return (run_capture(&argv, true), Vec::new());
    }
    match Command::new(&argv[0]).args(&argv[1..]).output() {
        Ok(output) if output.status.success() => {
            let networks = parse_iw_scan(&String::from_utf8_lossy(&output.stdout));
            let text = format!("$ {}\n{} redes visibles", argv.join(" "), networks.len());
            (text, networks)
        }
        Ok(output) => (
            format!(
                "$ {}\niw scan falló: {}",
                argv.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Vec::new(),
        ),
        Err(error) => (format!("$ {}\niw: {error}", argv.join(" ")), Vec::new()),
    }
}

fn status_captured(cli: &Cli, interface: &str) -> String {
    let dir = net_sysfs().join(interface);
    let argv = if is_wireless(&dir) {
        status_argv(interface)
    } else {
        addr_argv(interface)
    };
    run_capture(&argv, cli.dry_run)
}

fn connect_captured(cli: &Cli, interface: &str, ssid: &str, password: Option<&str>) -> String {
    if ssid.trim().is_empty() {
        return "SSID vacío".into();
    }
    let config = PathBuf::from(WPA_CONF_DIR).join(format!("{interface}.conf"));
    let text = wpa_config(ssid, password);
    let mut log = String::new();
    if cli.dry_run {
        log.push_str(&format!("--- {} ---\n{text}", config.display()));
    } else {
        match fs::create_dir_all(WPA_CONF_DIR).and_then(|_| fs::write(&config, &text)) {
            Ok(()) => log.push_str(&format!("configuración escrita en {}\n", config.display())),
            Err(error) => return format!("error: {error}"),
        }
    }
    for argv in connect_argv(interface, &config) {
        log.push_str(&run_capture(&argv, cli.dry_run));
        log.push('\n');
    }
    log.trim_end().to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Ssid,
    Password,
}

struct ConnectForm {
    interface: String,
    ssid: String,
    password: String,
    field: Field,
}

struct ScanState {
    interface: String,
    networks: Vec<WifiNetwork>,
    selected: usize,
}

enum Modal {
    None,
    Connect(ConnectForm),
    Scan(ScanState),
}

struct NetTui {
    interfaces: Vec<String>,
    visible: Vec<String>,
    list: ListState,
    filter: tui::Filter,
    detail: Vec<String>,
    log: Vec<String>,
    modal: Modal,
}

impl NetTui {
    fn new() -> Self {
        Self {
            interfaces: Vec::new(),
            visible: Vec::new(),
            list: ListState::default(),
            filter: tui::Filter::default(),
            detail: Vec::new(),
            log: Vec::new(),
            modal: Modal::None,
        }
    }

    fn reload(&mut self) {
        self.interfaces = list_interfaces(&net_sysfs());
        self.refilter();
        self.refresh_detail();
    }

    fn refilter(&mut self) {
        self.visible = filter_interfaces(&self.interfaces, &self.filter.query);
        tui::ensure_selection(&mut self.list, self.visible.len());
    }

    fn selected_interface(&self) -> Option<String> {
        self.list
            .selected()
            .and_then(|index| self.visible.get(index))
            .cloned()
    }

    fn refresh_detail(&mut self) {
        self.detail.clear();
        let Some(name) = self.selected_interface() else {
            self.detail.push("sin interfaces".into());
            return;
        };
        let dir = net_sysfs().join(&name);
        let kind = if is_wireless(&dir) { "Wi-Fi" } else { "Ethernet" };
        self.detail.push(format!("interfaz: {name}"));
        self.detail.push(format!("tipo: {kind}"));
        self.detail.push(format!("estado: {}", interface_operstate(&dir)));
        self.detail.push(format!("carrier: {}", interface_carrier(&dir)));
    }

    fn push_log(&mut self, text: String) {
        for line in text.lines() {
            self.log.push(line.to_string());
        }
        if self.log.len() > 200 {
            let excess = self.log.len() - 200;
            self.log.drain(0..excess);
        }
    }

    fn status(&mut self, cli: &Cli) {
        let Some(interface) = self.selected_interface() else {
            self.push_log("no hay interfaz seleccionada".into());
            return;
        };
        let text = status_captured(cli, &interface);
        self.push_log(text);
    }

    fn bring_up(&mut self, cli: &Cli) {
        let Some(interface) = self.selected_interface() else {
            self.push_log("no hay interfaz seleccionada".into());
            return;
        };
        for argv in up_argv(&interface) {
            let text = run_capture(&argv, cli.dry_run);
            self.push_log(text);
        }
        self.refresh_detail();
    }

    fn disconnect(&mut self, cli: &Cli) {
        let Some(interface) = self.selected_interface() else {
            self.push_log("no hay interfaz seleccionada".into());
            return;
        };
        let dir = net_sysfs().join(&interface);
        if !is_wireless(&dir) {
            self.push_log(format!("{interface}: no es Wi-Fi"));
            return;
        }
        let argv = disconnect_argv(&interface);
        let text = run_capture(&argv, cli.dry_run);
        self.push_log(text);
    }

    fn start_scan(&mut self, cli: &Cli) {
        let Some(interface) = self.selected_interface() else {
            self.push_log("no hay interfaz seleccionada".into());
            return;
        };
        let dir = net_sysfs().join(&interface);
        if !is_wireless(&dir) {
            self.push_log(format!("{interface}: el escaneo requiere Wi-Fi"));
            return;
        }
        let (text, networks) = scan_captured(&interface, cli.dry_run);
        self.push_log(text);
        self.modal = Modal::Scan(ScanState {
            interface,
            networks,
            selected: 0,
        });
    }

    fn open_connect(&mut self, ssid: String) {
        let Some(interface) = self.selected_interface() else {
            self.push_log("no hay interfaz seleccionada".into());
            return;
        };
        let dir = net_sysfs().join(&interface);
        if !is_wireless(&dir) {
            self.push_log(format!("{interface}: conectar requiere Wi-Fi"));
            return;
        }
        self.modal = Modal::Connect(ConnectForm {
            interface,
            ssid,
            password: String::new(),
            field: Field::Ssid,
        });
    }

    fn submit_connect(&mut self, cli: &Cli) {
        let Modal::Connect(form) =
            std::mem::replace(&mut self.modal, Modal::None)
        else {
            return;
        };
        let password = if form.password.is_empty() {
            None
        } else {
            Some(form.password.as_str())
        };
        let text = connect_captured(cli, &form.interface, &form.ssid, password);
        self.push_log(text);
        self.refresh_detail();
    }

    fn handle(&mut self, key: KeyEvent, cli: &Cli) -> bool {
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Connect(mut form) => {
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Tab | KeyCode::BackTab => {
                        form.field = match form.field {
                            Field::Ssid => Field::Password,
                            Field::Password => Field::Ssid,
                        };
                        self.modal = Modal::Connect(form);
                    }
                    KeyCode::Enter => {
                        self.modal = Modal::Connect(form);
                        self.submit_connect(cli);
                    }
                    KeyCode::Backspace => {
                        match form.field {
                            Field::Ssid => {
                                form.ssid.pop();
                            }
                            Field::Password => {
                                form.password.pop();
                            }
                        }
                        self.modal = Modal::Connect(form);
                    }
                    KeyCode::Char(ch)
                        if key.modifiers.is_empty()
                            || key.modifiers == crossterm::event::KeyModifiers::SHIFT =>
                    {
                        match form.field {
                            Field::Ssid => form.ssid.push(ch),
                            Field::Password => form.password.push(ch),
                        }
                        self.modal = Modal::Connect(form);
                    }
                    _ => self.modal = Modal::Connect(form),
                }
                return false;
            }
            Modal::Scan(scan) => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {}
                    KeyCode::Up => {
                        self.modal = Modal::Scan(ScanState {
                            selected: scan.selected.saturating_sub(1),
                            ..scan
                        });
                    }
                    KeyCode::Down => {
                        self.modal = Modal::Scan(ScanState {
                            selected: (scan.selected + 1)
                                .min(scan.networks.len().saturating_sub(1)),
                            ..scan
                        });
                    }
                    KeyCode::Enter => {
                        if let Some(network) = scan.networks.get(scan.selected) {
                            let ssid = network.ssid.clone();
                            let interface = scan.interface.clone();
                            self.modal = Modal::Connect(ConnectForm {
                                interface,
                                ssid,
                                password: String::new(),
                                field: Field::Password,
                            });
                        }
                    }
                    _ => self.modal = Modal::Scan(scan),
                }
                return false;
            }
            Modal::None => {}
        }

        if self.filter.editing {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.filter.stop(),
                KeyCode::Up => {
                    tui::move_selection(&mut self.list, self.visible.len(), -1);
                    self.refresh_detail();
                }
                KeyCode::Down => {
                    tui::move_selection(&mut self.list, self.visible.len(), 1);
                    self.refresh_detail();
                }
                _ => {
                    if self.filter.handle(key) {
                        self.refilter();
                        self.refresh_detail();
                    }
                }
            }
            return false;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return true,
            KeyCode::Up => {
                tui::move_selection(&mut self.list, self.visible.len(), -1);
                self.refresh_detail();
            }
            KeyCode::Down => {
                tui::move_selection(&mut self.list, self.visible.len(), 1);
                self.refresh_detail();
            }
            KeyCode::Char('/') => self.filter.start(),
            KeyCode::Char('r') => self.reload(),
            KeyCode::Enter => self.status(cli),
            KeyCode::Char('u') => self.bring_up(cli),
            KeyCode::Char('s') => self.start_scan(cli),
            KeyCode::Char('c') => self.open_connect(String::new()),
            KeyCode::Char('d') => self.disconnect(cli),
            _ => {}
        }
        false
    }
}

fn draw(frame: &mut Frame, state: &mut NetTui, cli: &Cli) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(6),
            Constraint::Min(5),
            Constraint::Length(7),
            Constraint::Length(1),
        ])
        .split(frame.size());

    let detail: Vec<Line> = state.detail.iter().cloned().map(Line::from).collect();
    frame.render_widget(
        Paragraph::new(detail)
            .block(
                Block::default()
                    .title(" interfaz seleccionada ")
                    .borders(Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan)),
            )
            .wrap(Wrap { trim: true }),
        chunks[0],
    );

    let rows: Vec<ListItem> = state
        .visible
        .iter()
        .map(|name| {
            let dir = net_sysfs().join(name);
            let kind = if is_wireless(&dir) { "wifi" } else { "eth " };
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{kind} "),
                    ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray),
                ),
                Span::raw(name.clone()),
            ]))
        })
        .collect();
    let title = format!(
        " interfaces ({}/{}) — {} ",
        state.visible.len(),
        state.interfaces.len(),
        state.filter.label()
    );
    let list = List::new(rows)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::Blue)),
        )
        .highlight_style(
            ratatui::style::Style::default()
                .bg(ratatui::style::Color::Blue)
                .fg(ratatui::style::Color::White)
                .add_modifier(ratatui::style::Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, chunks[1], &mut state.list);

    let log: Vec<Line> = state.log.iter().cloned().map(Line::from).collect();
    frame.render_widget(
        Paragraph::new(log)
            .block(
                Block::default()
                    .title(" registro ")
                    .borders(Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray)),
            )
            .wrap(Wrap { trim: false }),
        chunks[2],
    );

    let mut footer = tui::key_hints(&[
        ("↑↓", "mover"),
        ("Enter", "estado"),
        ("u", "up+dhcp"),
        ("s", "scan"),
        ("c", "conectar"),
        ("d", "desconectar"),
        ("/", "filtrar"),
        ("q", "salir"),
    ]);
    let hint = if cli.dry_run {
        "tiny-net [dry-run] "
    } else {
        "tiny-net "
    };
    footer.spans.insert(
        0,
        Span::styled(
            hint,
            ratatui::style::Style::default()
                .fg(ratatui::style::Color::Cyan)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ),
    );
    frame.render_widget(Paragraph::new(footer), chunks[3]);

    match &state.modal {
        Modal::Connect(form) => {
            tui::draw_form(
                frame,
                "conectar Wi-Fi",
                &[("SSID", form.ssid.as_str()), ("contraseña", form.password.as_str())],
                if form.field == Field::Ssid { 0 } else { 1 },
                "Enter conectar   Tab campo   Esc cancelar",
            );
        }
        Modal::Scan(scan) => {
            let rows: Vec<String> = scan
                .networks
                .iter()
                .map(|network| {
                    format!(
                        "{}  {}",
                        network.ssid,
                        network
                            .signal_dbm
                            .map(|value| format!("{value} dBm"))
                            .unwrap_or_else(|| "-".into())
                    )
                })
                .collect();
            let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
            tui::draw_menu(frame, "redes (Enter conectar)", &refs, scan.selected);
        }
        Modal::None => {}
    }
}

fn tui(cli: &Cli) -> Result<()> {
    let mut state = NetTui::new();
    state.reload();
    let mut guard = tui::TerminalGuard::enter()?;
    let terminal = guard.terminal();
    loop {
        terminal.draw(|frame| draw(frame, &mut state, cli))?;
        match tui::poll_event(Duration::from_millis(500)) {
            Ok(Some(event)) => {
                if let Some(key) = tui::key_press(event) {
                    if state.handle(key, cli) {
                        break;
                    }
                }
            }
            Ok(None) => {
                state.reload();
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn dispatch(args: &[String]) -> Result<()> {
    let cli = parse_cli(args)?;
    let Some(command) = cli.positionals.first().map(String::as_str) else {
        print_help();
        return Ok(());
    };
    match command {
        "help" | "-h" | "--help" => {
            print_help();
            Ok(())
        }
        "up" => {
            let explicit = cli.positionals.get(1).map(String::as_str);
            cmd_up(&cli, explicit)
        }
        "scan" | "list" => cmd_scan(&cli),
        "connect" => {
            let ssid = cli
                .positionals
                .get(1)
                .ok_or_else(|| NetError::new("connect requiere un SSID"))?;
            cmd_connect(&cli, ssid)
        }
        "status" => {
            let explicit = cli.positionals.get(1).map(String::as_str);
            cmd_status(&cli, explicit)
        }
        "disconnect" => cmd_disconnect(&cli),
        "tui" => tui(&cli),
        other => Err(NetError::new(format!("subcomando desconocido: {other}"))),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = dispatch(&args) {
        eprintln!("tiny-net: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn cli_parses_global_options() {
        let cli = parse_cli(&args(&[
            "--dry-run",
            "--interface",
            "wlan1",
            "connect",
            "cafe",
            "--password",
            "secret",
        ]))
        .unwrap();
        assert!(cli.dry_run);
        assert_eq!(cli.interface.as_deref(), Some("wlan1"));
        assert_eq!(cli.password.as_deref(), Some("secret"));
        assert_eq!(cli.positionals, vec!["connect", "cafe"]);
        assert!(parse_cli(&args(&["--bogus"])).is_err());
        let auto = parse_cli(&args(&["status"])).unwrap();
        assert_eq!(auto.interface, None);
    }

    #[test]
    fn interface_names_are_validated() {
        assert!(validate_interface("wlan0").is_ok());
        assert!(validate_interface("eth-0.1").is_ok());
        assert!(validate_interface("../evil").is_err());
        assert!(validate_interface("bad iface").is_err());
        assert!(validate_interface("").is_err());
    }

    #[test]
    fn interface_detection_classifies_entries() {
        assert_eq!(
            classify_interface("eth0", true, false),
            InterfaceKind::Ethernet
        );
        assert_eq!(
            classify_interface("enp3s0", false, false),
            InterfaceKind::Ethernet
        );
        assert_eq!(
            classify_interface("wlan0", false, false),
            InterfaceKind::Wifi
        );
        assert_eq!(
            classify_interface("wlp2s0", false, true),
            InterfaceKind::Wifi
        );
        assert_eq!(
            classify_interface("usb0", true, false),
            InterfaceKind::Ethernet
        );
        assert_eq!(
            classify_interface("br0", false, false),
            InterfaceKind::Other
        );

        let entries = vec![
            NetEntry {
                name: "lo".into(),
                has_device: false,
                has_wireless: false,
            },
            NetEntry {
                name: "eth0".into(),
                has_device: true,
                has_wireless: false,
            },
            NetEntry {
                name: "wlan0".into(),
                has_device: false,
                has_wireless: true,
            },
            NetEntry {
                name: "docker0".into(),
                has_device: false,
                has_wireless: false,
            },
        ];
        let detected = detect_interfaces_from_entries(&entries);
        assert_eq!(detected.len(), 3);
        assert_eq!(detected[0].name, "docker0");
        assert_eq!(detected[0].kind, InterfaceKind::Other);
        assert_eq!(detected[1].name, "eth0");
        assert_eq!(detected[1].kind, InterfaceKind::Ethernet);
        assert_eq!(detected[2].name, "wlan0");
        assert_eq!(detected[2].kind, InterfaceKind::Wifi);
    }

    #[test]
    fn scan_parser_reads_real_output() {
        let text = "\
BSS 00:11:22:33:44:55(on wlan0)
\tfreq: 2412
\tsignal: -42.00 dBm
\tSSID: CafeGuest
\tRSN:
\t\t* Version: 1
BSS 66:77:88:99:aa:bb(on wlan0)
\tfreq: 5180
\tsignal: -71.50 dBm
\tSSID: Office-5G
";
        let networks = parse_iw_scan(text);
        assert_eq!(networks.len(), 2);
        assert_eq!(networks[0].ssid, "CafeGuest");
        assert_eq!(networks[0].signal_dbm, Some(-42));
        assert_eq!(networks[0].frequency_mhz, Some(2412));
        assert_eq!(networks[0].security, vec!["WPA2"]);
        assert_eq!(networks[1].ssid, "Office-5G");
    }

    #[test]
    fn scan_parser_skips_hidden_and_sorts_by_signal() {
        let text = "\
BSS aa
\tSSID:
\tSSID: weak
\tsignal: -80 dBm
BSS bb
\tSSID: strong
\tsignal: -40 dBm
";
        let networks = parse_iw_scan(text);
        assert_eq!(networks.len(), 2);
        assert_eq!(networks[0].ssid, "strong");
        assert_eq!(networks[1].ssid, "weak");
    }

    #[test]
    fn wpa_config_escapes_values() {
        let text = wpa_config("my\"net", Some("p\\ass"));
        assert!(text.contains("ssid=\"my\\\"net\""));
        assert!(text.contains("psk=\"p\\\\ass\""));
        let open = wpa_config("open", None);
        assert!(open.contains("key_mgmt=NONE"));
        assert!(!open.contains("psk="));
    }

    #[test]
    fn argv_builders_are_explicit() {
        assert_eq!(scan_argv("wlan0"), vec!["iw", "dev", "wlan0", "scan"]);
        assert_eq!(status_argv("wlan0"), vec!["iw", "dev", "wlan0", "link"]);
        assert_eq!(
            addr_argv("eth0"),
            vec!["ip", "addr", "show", "dev", "eth0"]
        );
        assert_eq!(all_addr_argv(), vec!["ip", "-br", "addr"]);
        assert_eq!(
            disconnect_argv("wlan0"),
            vec!["wpa_cli", "-i", "wlan0", "disconnect"]
        );

        let up = up_argv("eth0");
        assert_eq!(up.len(), 2);
        assert_eq!(up[0], vec!["ip", "link", "set", "eth0", "up"]);
        assert_eq!(up[1], vec!["udhcpc", "-i", "eth0"]);

        let config = PathBuf::from("/run/tiny-net/wlan0.conf");
        let commands = connect_argv("wlan0", &config);
        assert_eq!(commands.len(), 4);
        assert_eq!(commands[0][0], "ip");
        assert_eq!(commands[1][0], "iw");
        assert_eq!(commands[2][0], "wpa_supplicant");
        assert_eq!(commands[3][0], "udhcpc");
    }

    #[test]
    fn interface_filter_is_case_insensitive() {
        let names = vec![
            "eth0".to_string(),
            "lo".to_string(),
            "wlan0".to_string(),
        ];
        assert_eq!(filter_interfaces(&names, ""), names);
        assert_eq!(filter_interfaces(&names, "WLAN"), vec!["wlan0".to_string()]);
        assert_eq!(filter_interfaces(&names, "eth"), vec!["eth0".to_string()]);
        assert!(filter_interfaces(&names, "zzz").is_empty());
        assert!(list_interfaces(Path::new("/nonexistent-tiny-net-sysfs")).is_empty());
    }

    #[test]
    fn ethernet_up_plan_uses_ip_and_udhcpc() {
        let plan = up_argv("eth0");
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0], vec!["ip", "link", "set", "eth0", "up"]);
        assert_eq!(plan[1], vec!["udhcpc", "-i", "eth0"]);
        assert_eq!(addr_argv("eth0"), vec!["ip", "addr", "show", "dev", "eth0"]);
    }
}
