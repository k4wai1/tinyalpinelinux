// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-net` — small Ethernet/Wi-Fi network front-end (CLI + TUI).
//!
//! It never links a networking stack: it drives the Alpine/system tools `ip`,
//! `udhcpc`, `iw`, `wpa_supplicant` and `wpa_cli`. Interfaces are auto-detected
//! from `/sys/class/net` (excluding `lo`). Every command can be printed with
//! `--dry-run`, which is also what the unit tests exercise; no hardware or root
//! is required to validate the planners.
//!
//! Subcommands: `detect`, `up [iface]`, `status [--json]`, `wifi scan`,
//! `wifi connect <ssid> [psk]`, `disconnect` and `tui`. Global options:
//! `--iface/--interface IFACE`, `--dry-run`, `--static addr/mask,gw,dns`.
//!
//! Exit codes: `0` success, `1` runtime error, `2` bad usage, `3` interface or
//! hardware not found/available.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

#[path = "../tui.rs"]
mod tui;

#[path = "../net/mod.rs"]
mod net;

use net::detect::*;
use net::status::{
    parse_default_gateways, parse_ip_brief, parse_resolv_conf, render_status_json,
    render_status_table, StatusRow,
};
use net::wpa::{
    iw_link_connected, iw_link_ssid, mask_psk, parse_iw_scan, validate_value, wpa_config,
    WifiNetwork,
};

const WPA_CONF_DIR: &str = "/run/tiny-net";
const EXCLUSIONS_FILE: &str = "/etc/tinyalpine/module-exclusions.conf";
const MODULES_ROOT: &str = "/lib/modules";
const CARRIER_TIMEOUT: Duration = Duration::from_secs(5);
const ASSOC_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
struct NetError {
    message: String,
    code: i32,
}

impl NetError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 1,
        }
    }

    fn usage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 2,
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 3,
        }
    }
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<io::Error> for NetError {
    fn from(error: io::Error) -> Self {
        Self::new(error.to_string())
    }
}

type Result<T> = std::result::Result<T, NetError>;

#[derive(Debug, PartialEq, Eq)]
struct Cli {
    dry_run: bool,
    interface: Option<String>,
    static_config: Option<String>,
    json: bool,
    password: Option<String>,
    positionals: Vec<String>,
}

fn parse_cli(args: &[String]) -> Result<Cli> {
    let mut cli = Cli {
        dry_run: false,
        interface: None,
        static_config: None,
        json: false,
        password: None,
        positionals: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => cli.dry_run = true,
            "--json" => cli.json = true,
            "--interface" | "--iface" | "-i" => {
                index += 1;
                cli.interface = Some(
                    args.get(index)
                        .ok_or_else(|| NetError::usage("--iface requiere un nombre"))?
                        .clone(),
                );
            }
            "--static" => {
                index += 1;
                cli.static_config = Some(
                    args.get(index)
                        .ok_or_else(|| NetError::usage("--static requiere addr/mask,gw,dns"))?
                        .clone(),
                );
            }
            "--password" | "-p" => {
                index += 1;
                cli.password = Some(
                    args.get(index)
                        .ok_or_else(|| NetError::usage("--password requiere un valor"))?
                        .clone(),
                );
            }
            "-h" | "--help" => cli.positionals.push("help".into()),
            other if other.starts_with('-') => {
                return Err(NetError::usage(format!("opción desconocida: {other}")));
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
        return Err(NetError::usage(format!(
            "nombre de interfaz inválido: {interface:?}"
        )));
    }
    Ok(())
}

/// Pick an interface from explicit input or a detected list.
fn choose_interface_from(
    explicit: Option<&str>,
    interfaces: &[Interface],
    want_wifi: bool,
) -> Result<String> {
    if let Some(name) = explicit {
        validate_interface(name)?;
        return Ok(name.to_string());
    }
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
        NetError::not_found(if want_wifi {
            "no se detectó ninguna interfaz Wi-Fi (usa --iface)"
        } else {
            "no se detectó ninguna interfaz de red (usa --iface)"
        })
    })
}

/// Resolve the interface to use: explicit positional, `--iface`, or the first
/// suitable auto-detected interface.
fn chosen_interface(cli: &Cli, positional: Option<&str>, want_wifi: bool) -> Result<String> {
    let explicit = positional.or(cli.interface.as_deref());
    if explicit.is_some() {
        return choose_interface_from(explicit, &[], want_wifi);
    }
    let interfaces = detect_interfaces(&net_sysfs());
    choose_interface_from(None, &interfaces, want_wifi)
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

fn route_argv() -> Vec<String> {
    vec!["ip".into(), "route".into()]
}

fn dhcp_argv(interface: &str) -> Vec<String> {
    vec![
        "udhcpc".into(),
        "-i".into(),
        interface.into(),
        "-q".into(),
        "-n".into(),
        "-t".into(),
        "10".into(),
        "-T".into(),
        "3".into(),
    ]
}

fn ip_up_argv(interface: &str) -> Vec<String> {
    vec![
        "ip".into(),
        "link".into(),
        "set".into(),
        interface.into(),
        "up".into(),
    ]
}

fn up_argv(interface: &str) -> Vec<Vec<String>> {
    vec![ip_up_argv(interface), dhcp_argv(interface)]
}

fn disconnect_argv(interface: &str) -> Vec<String> {
    vec!["wpa_cli".into(), "-i".into(), interface.into(), "disconnect".into()]
}

fn connect_argv(interface: &str, config: &Path) -> Vec<Vec<String>> {
    // DHCP is NOT part of this plan: it only runs after the association
    // completes (cmd_connect), otherwise udhcpc waits on a link with no AP.
    vec![
        ip_up_argv(interface),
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
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StaticConfig {
    address: String,
    gateway: String,
    dns: String,
}

fn parse_static(spec: &str) -> Result<StaticConfig> {
    let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(NetError::usage(
            "--static requiere addr/mask,gw,dns (por ejemplo 192.168.1.10/24,192.168.1.1,1.1.1.1)",
        ));
    }
    if !parts[0].contains('/') || parts[1].is_empty() || parts[2].is_empty() {
        return Err(NetError::usage("--static tiene un formato inválido"));
    }
    Ok(StaticConfig {
        address: parts[0].to_string(),
        gateway: parts[1].to_string(),
        dns: parts[2].to_string(),
    })
}

fn static_argv(interface: &str, config: &StaticConfig) -> Vec<Vec<String>> {
    vec![
        vec![
            "ip".into(),
            "addr".into(),
            "add".into(),
            config.address.clone(),
            "dev".into(),
            interface.into(),
        ],
        vec![
            "ip".into(),
            "route".into(),
            "replace".into(),
            "default".into(),
            "via".into(),
            config.gateway.clone(),
            "dev".into(),
            interface.into(),
        ],
    ]
}

fn check_status(program: &str, code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(NetError::new(format!("{program} falló (exit {code})")))
    }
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

fn run_checked(argv: &[String], dry_run: bool) -> Result<()> {
    let code = run_argv(argv, dry_run)?;
    let program = argv.first().map(String::as_str).unwrap_or("comando");
    check_status(program, code)
}

fn capture(argv: &[String], dry_run: bool) -> Result<String> {
    eprintln!("$ {}", argv.join(" "));
    if dry_run {
        return Ok(String::new());
    }
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| NetError::new("argv vacío"))?;
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| NetError::new(format!("{program}: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(NetError::new(format!(
            "{program} falló (exit {}): {}",
            output.status.code().unwrap_or(1),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn command_available(program: &str) -> bool {
    env::var_os("PATH")
        .map(|paths| env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

fn wait_for_carrier(root: &Path, interface: &str, timeout: Duration) -> bool {
    let path = root.join(interface).join("carrier");
    let start = Instant::now();
    loop {
        if let Ok(value) = fs::read_to_string(&path) {
            if value.trim() == "1" {
                return true;
            }
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn wait_for_association(interface: &str, timeout: Duration) -> bool {
    let status: Vec<String> = vec![
        "wpa_cli".into(),
        "-i".into(),
        interface.into(),
        "status".into(),
    ];
    let link = status_argv(interface);
    let start = Instant::now();
    loop {
        if let Ok(output) = Command::new(&status[0]).args(&status[1..]).output() {
            if net::wpa::wpa_status_completed(&String::from_utf8_lossy(&output.stdout)) {
                return true;
            }
        }
        if let Ok(output) = Command::new(&link[0]).args(&link[1..]).output() {
            if iw_link_connected(&String::from_utf8_lossy(&output.stdout)) {
                return true;
            }
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn env_path(name: &str, default: impl Into<PathBuf>) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| default.into())
}

fn cmd_detect(cli: &Cli) -> Result<()> {
    let pci_root = env_path("TINY_NET_PCI", default_pci_root());
    let usb_root = env_path("TINY_NET_USB", default_usb_root());
    let mut devices = scan_devices(&pci_root, &usb_root);
    // Virtual/soft devices (mac80211_hwsim, virtio, tun...) never appear on
    // PCI/USB: merge the real /sys/class/net interfaces so they are detected.
    for iface in detect_interfaces(&net_sysfs()) {
        if devices
            .iter()
            .any(|device| device.iface.as_deref() == Some(iface.name.as_str()))
        {
            continue;
        }
        let base = net_sysfs().join(&iface.name);
        let driver = fs::read_link(base.join("device/driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        devices.push(Device {
            kind: match iface.kind {
                InterfaceKind::Wifi => NetKind::Wifi,
                InterfaceKind::Ethernet => NetKind::Ethernet,
                InterfaceKind::Other => continue,
            },
            iface: Some(iface.name),
            modalias: fs::read_to_string(base.join("modalias"))
                .unwrap_or_default()
                .trim()
                .to_string(),
            driver,
        });
    }
    devices.sort_by(|a, b| a.iface.cmp(&b.iface).then_with(|| a.modalias.cmp(&b.modalias)));
    print!("{}", render_device_table(&devices));

    let wifi: Vec<&Device> = devices
        .iter()
        .filter(|device| device.kind == NetKind::Wifi)
        .collect();
    if wifi.is_empty() {
        println!("wifi: none (0 MB)");
        return Ok(());
    }

    let exclusions = load_exclusions(&env_path("TINY_NET_EXCLUSIONS", EXCLUSIONS_FILE));
    let alias_path = env::var_os("TINY_NET_MODULES_ALIAS").map(PathBuf::from);
    let modules_alias = match alias_path {
        Some(path) => fs::read_to_string(path).unwrap_or_default(),
        None => read_modules_alias(Path::new(MODULES_ROOT)),
    };

    for device in wifi {
        let loaded = device.driver.clone();
        let resolved = loaded
            .clone()
            .or_else(|| resolve_modalias(&device.modalias, &modules_alias).into_iter().next());
        let driver = resolved
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        if is_excluded(&driver, &exclusions) {
            println!("WIFI_EXCLUDED {driver}");
            continue;
        }
        if loaded.is_none() {
            match resolved {
                Some(driver) if !modules_alias.is_empty() => {
                    println!("$ modprobe {driver}");
                    if !cli.dry_run {
                        let loaded_ok = Command::new("modprobe")
                            .arg(&driver)
                            .status()
                            .map(|status| status.success())
                            .unwrap_or(false);
                        if !loaded_ok {
                            println!("WIFI_DRIVER_PENDING {driver}");
                        }
                    }
                }
                _ => println!("WIFI_DRIVER_PENDING {driver}"),
            }
        }
    }

    if !cli.dry_run {
        if let Ok(output) = Command::new("dmesg").output() {
            let text = String::from_utf8_lossy(&output.stdout);
            for firmware in parse_firmware_missing(&text) {
                println!("WIFI_FIRMWARE_MISSING {firmware}");
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum UpMode {
    Static(StaticConfig),
    Dhcp,
}

/// `--static` has priority over DHCP: when passed, `udhcpc` is never run.
fn up_mode(static_config: Option<&str>, have_udhcpc: bool) -> Result<UpMode> {
    if let Some(spec) = static_config {
        return Ok(UpMode::Static(parse_static(spec)?));
    }
    if have_udhcpc {
        Ok(UpMode::Dhcp)
    } else {
        Err(NetError::not_found(
            "udhcpc no disponible y no se pasó --static addr/mask,gw,dns",
        ))
    }
}

fn cmd_up(cli: &Cli, explicit: Option<&str>) -> Result<()> {
    let interface = chosen_interface(cli, explicit, false)?;
    let root = net_sysfs();
    let have_udhcpc = cli.dry_run || command_available("udhcpc");
    let mode = up_mode(cli.static_config.as_deref(), have_udhcpc)?;

    run_checked(&ip_up_argv(&interface), cli.dry_run)?;
    if !cli.dry_run && !wait_for_carrier(&root, &interface, CARRIER_TIMEOUT) {
        eprintln!("tiny-net: aviso: {interface} sin carrier tras {}s", CARRIER_TIMEOUT.as_secs());
    }

    match mode {
        UpMode::Static(config) => {
            println!("configuración estática (sin DHCP)");
            for argv in static_argv(&interface, &config) {
                run_checked(&argv, cli.dry_run)?;
            }
            if !cli.dry_run {
                fs::write("/etc/resolv.conf", format!("nameserver {}\n", config.dns))?;
            } else {
                println!("$ escribir /etc/resolv.conf: nameserver {}", config.dns);
            }
        }
        UpMode::Dhcp => {
            run_checked(&dhcp_argv(&interface), cli.dry_run)?;
        }
    }
    Ok(())
}

fn cmd_scan(cli: &Cli) -> Result<()> {
    let interface = chosen_interface(cli, None, true)?;
    let argv = scan_argv(&interface);
    if cli.dry_run {
        return run_checked(&argv, true);
    }
    let output = Command::new(&argv[0])
        .args(&argv[1..])
        .output()
        .map_err(|error| NetError::not_found(format!("iw: {error}")))?;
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

fn cmd_connect(cli: &Cli, ssid: &str, psk: Option<&str>) -> Result<()> {
    let interface = chosen_interface(cli, None, true)?;
    if ssid.trim().is_empty() {
        return Err(NetError::usage("SSID vacío"));
    }
    validate_value(ssid).map_err(NetError::usage)?;
    let password = psk.or(cli.password.as_deref());
    if let Some(password) = password {
        validate_value(password).map_err(NetError::usage)?;
    }
    let config = PathBuf::from(WPA_CONF_DIR).join(format!("{interface}.conf"));
    let text = wpa_config(ssid, password);
    if cli.dry_run {
        println!("--- {} ---", config.display());
        print!("{}", mask_psk(&text));
    } else {
        fs::create_dir_all(WPA_CONF_DIR)?;
        fs::write(&config, &text)?;
        println!("configuración escrita en {}", config.display());
    }
    for argv in connect_argv(&interface, &config) {
        run_checked(&argv, cli.dry_run)?;
    }
    if !cli.dry_run {
        if !wait_for_association(&interface, ASSOC_TIMEOUT) {
            eprintln!(
                "tiny-net: {interface} no completó la asociación en {}s (¿AP fuera de rango o PSK incorrecta?)",
                ASSOC_TIMEOUT.as_secs()
            );
            return Err(NetError::new("sin asociación Wi-Fi; no se ejecuta DHCP"));
        }
        run_checked(&dhcp_argv(&interface), false)?;
    }
    Ok(())
}

fn driver_name(dir: &Path) -> Option<String> {
    fs::read_link(dir.join("device/driver"))
        .ok()
        .and_then(|target| {
            target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
}

fn cmd_status(cli: &Cli, explicit: Option<&str>) -> Result<()> {
    let root = net_sysfs();
    let interfaces: Vec<String> = if let Some(name) = explicit.or(cli.interface.as_deref()) {
        validate_interface(name)?;
        vec![name.to_string()]
    } else {
        detect_interfaces(&root)
            .into_iter()
            .map(|interface| interface.name)
            .collect()
    };
    if interfaces.is_empty() {
        return Err(NetError::not_found(
            "no se detectaron interfaces (excluyendo lo)",
        ));
    }

    let ip_text = capture(&all_addr_argv(), cli.dry_run)?;
    let ip_map = parse_ip_brief(&ip_text);
    let route_text = capture(&route_argv(), cli.dry_run)?;
    let gateway_map = parse_default_gateways(&route_text);
    let dns = fs::read_to_string("/etc/resolv.conf")
        .map(|text| parse_resolv_conf(&text))
        .unwrap_or_default();

    let mut rows = Vec::new();
    for interface in interfaces {
        let dir = root.join(&interface);
        let ip = ip_map
            .iter()
            .find(|(name, _)| name == &interface)
            .map(|(_, addresses)| addresses.clone())
            .unwrap_or_default();
        let gateway = gateway_map
            .iter()
            .find(|(name, _)| name == &interface)
            .map(|(_, gateway)| gateway.clone());
        let wifi = if is_wireless(&dir) {
            let link = capture(&status_argv(&interface), cli.dry_run)?;
            if iw_link_connected(&link) {
                Some(iw_link_ssid(&link).unwrap_or_else(|| "asociada".into()))
            } else {
                None
            }
        } else {
            None
        };
        rows.push(StatusRow {
            iface: interface.clone(),
            up: interface_operstate(&dir) == "up",
            driver: driver_name(&dir),
            ip,
            gateway,
            dns: dns.clone(),
            wifi,
        });
    }

    if cli.json {
        print!("{}", render_status_json(&rows));
    } else {
        print!("{}", render_status_table(&rows));
    }
    Ok(())
}

fn cmd_disconnect(cli: &Cli) -> Result<()> {
    let interface = chosen_interface(cli, None, true)?;
    run_checked(&disconnect_argv(&interface), cli.dry_run)
}

fn print_help() {
    println!(
        "tiny-net — red Ethernet/Wi-Fi (CLI + TUI)\n\
         \n\
         USO:\n\
         \x20 tiny-net [--dry-run] detect\n\
         \x20 tiny-net [--dry-run] [--iface IFACE] up [--static addr/mask,gw,dns]\n\
         \x20 tiny-net [--dry-run] [--iface IFACE] status [--json]\n\
         \x20 tiny-net [--dry-run] [--iface IFACE] wifi scan\n\
         \x20 tiny-net [--dry-run] [--iface IFACE] wifi connect <ssid> [psk]\n\
         \x20 tiny-net [--dry-run] [--iface IFACE] disconnect\n\
         \x20 tiny-net [--dry-run] tui\n\
         \n\
         ALIASES: scan (wifi scan), connect <ssid> [psk] (wifi connect).\n\
         Sin --iface se autodetecta desde /sys/class/net (excluye lo).\n\
         Usa ip, udhcpc, iw, wpa_supplicant y wpa_cli del sistema.\n\
         \n\
         CÓDIGOS DE SALIDA:\n\
         \x20 0  OK\n\
         \x20 1  error de ejecución\n\
         \x20 2  uso incorrecto\n\
         \x20 3  no encontrado / no disponible"
    );
}

fn net_sysfs() -> PathBuf {
    env::var_os("TINY_NET_SYSFS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(SYS_CLASS_NET))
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
        log.push_str(&format!("--- {} ---\n{}", config.display(), mask_psk(&text)));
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
    if !cli.dry_run {
        if wait_for_association(interface, ASSOC_TIMEOUT) {
            log.push_str(&run_capture(&dhcp_argv(interface), false));
            log.push('\n');
        } else {
            log.push_str(&format!(
                "sin asociación Wi-Fi en {}s: no se ejecuta DHCP\n",
                ASSOC_TIMEOUT.as_secs()
            ));
        }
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

fn dispatch(args: &[String]) -> Result<i32> {
    let cli = parse_cli(args)?;
    let Some(command) = cli.positionals.first().map(String::as_str) else {
        print_help();
        return Ok(0);
    };
    match command {
        "help" | "-h" | "--help" => {
            print_help();
            Ok(0)
        }
        "detect" => {
            cmd_detect(&cli)?;
            Ok(0)
        }
        "up" => {
            let explicit = cli.positionals.get(1).map(String::as_str);
            cmd_up(&cli, explicit)?;
            Ok(0)
        }
        "wifi" => {
            match cli.positionals.get(1).map(String::as_str) {
                Some("scan") => cmd_scan(&cli)?,
                Some("connect") => {
                    let ssid = cli.positionals.get(2).ok_or_else(|| {
                        NetError::usage("wifi connect requiere <ssid> [psk]")
                    })?;
                    let psk = cli.positionals.get(3).map(String::as_str);
                    cmd_connect(&cli, ssid, psk)?;
                }
                _ => {
                    return Err(NetError::usage(
                        "uso: tiny-net wifi <scan|connect> ...",
                    ))
                }
            }
            Ok(0)
        }
        "scan" | "list" => {
            cmd_scan(&cli)?;
            Ok(0)
        }
        "connect" => {
            let ssid = cli
                .positionals
                .get(1)
                .ok_or_else(|| NetError::usage("connect requiere un SSID"))?;
            let psk = cli.positionals.get(2).map(String::as_str);
            cmd_connect(&cli, ssid, psk)?;
            Ok(0)
        }
        "status" => {
            let explicit = cli.positionals.get(1).map(String::as_str);
            cmd_status(&cli, explicit)?;
            Ok(0)
        }
        "disconnect" => {
            cmd_disconnect(&cli)?;
            Ok(0)
        }
        "tui" => {
            tui(&cli)?;
            Ok(0)
        }
        other => Err(NetError::usage(format!("subcomando desconocido: {other}"))),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match dispatch(&args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("tiny-net: {}", error.message);
            error.code
        }
    };
    std::process::exit(code);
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
            "--iface",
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
        let json = parse_cli(&args(&["status", "--json"])).unwrap();
        assert!(json.json);
        let static_cli =
            parse_cli(&args(&["up", "--static", "10.0.0.2/24,10.0.0.1,1.1.1.1"])).unwrap();
        assert_eq!(
            static_cli.static_config.as_deref(),
            Some("10.0.0.2/24,10.0.0.1,1.1.1.1")
        );
    }

    #[test]
    fn usage_errors_use_exit_two() {
        assert_eq!(parse_cli(&args(&["--bogus"])).unwrap_err().code, 2);
        assert_eq!(validate_interface("../evil").unwrap_err().code, 2);
        assert_eq!(parse_static("bad").unwrap_err().code, 2);
        assert_eq!(parse_static("10.0.0.2,10.0.0.1,1.1.1.1").unwrap_err().code, 2);
        let config = parse_static("10.0.0.2/24,10.0.0.1,1.1.1.1").unwrap();
        assert_eq!(config.address, "10.0.0.2/24");
        assert_eq!(config.gateway, "10.0.0.1");
        assert_eq!(config.dns, "1.1.1.1");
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
        assert_eq!(
            up[1],
            vec!["udhcpc", "-i", "eth0", "-q", "-n", "-t", "10", "-T", "3"]
        );

        let config = PathBuf::from("/run/tiny-net/wlan0.conf");
        let commands = connect_argv("wlan0", &config);
        // DHCP is not part of the plan: it runs only after association.
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0][0], "ip");
        assert_eq!(commands[1][0], "iw");
        assert_eq!(commands[2][0], "wpa_supplicant");
        assert!(!commands.iter().any(|argv| argv[0] == "udhcpc"));
    }

    #[test]
    fn static_plan_adds_address_and_route() {
        let config = parse_static("10.0.0.2/24,10.0.0.1,9.9.9.9").unwrap();
        let plan = static_argv("eth0", &config);
        assert_eq!(plan.len(), 2);
        assert_eq!(
            plan[0],
            vec!["ip", "addr", "add", "10.0.0.2/24", "dev", "eth0"]
        );
        assert_eq!(
            plan[1],
            vec![
                "ip", "route", "replace", "default", "via", "10.0.0.1", "dev", "eth0"
            ]
        );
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
        assert_eq!(plan[1][0], "udhcpc");
        assert_eq!(plan[1][1], "-i");
        assert_eq!(plan[1][2], "eth0");
        assert_eq!(addr_argv("eth0"), vec!["ip", "addr", "show", "dev", "eth0"]);
    }

    #[test]
    fn connect_rejects_newlines_before_writing() {
        assert_eq!(validate_value("bad\nssid").unwrap_err(), "el valor no puede contener saltos de línea");
        assert_eq!(validate_value("bad\0").unwrap_err(), "el valor no puede contener NUL");
    }

    fn iface(name: &str, kind: InterfaceKind) -> Interface {
        Interface {
            name: name.to_string(),
            kind,
        }
    }

    #[test]
    fn missing_interface_is_exit_three() {
        let no_ifaces: Vec<Interface> = Vec::new();
        assert_eq!(
            choose_interface_from(None, &no_ifaces, false)
                .unwrap_err()
                .code,
            3
        );
        assert_eq!(
            choose_interface_from(None, &no_ifaces, true)
                .unwrap_err()
                .code,
            3
        );
        let only_wifi = vec![iface("wlan0", InterfaceKind::Wifi)];
        assert_eq!(
            choose_interface_from(None, &only_wifi, true).unwrap(),
            "wlan0"
        );
        assert_eq!(
            choose_interface_from(None, &only_wifi, false).unwrap(),
            "wlan0"
        );
        let mixed = vec![
            iface("wlan0", InterfaceKind::Wifi),
            iface("eth0", InterfaceKind::Ethernet),
        ];
        assert_eq!(
            choose_interface_from(None, &mixed, false).unwrap(),
            "eth0"
        );
        assert_eq!(
            choose_interface_from(None, &mixed, true).unwrap(),
            "wlan0"
        );
    }

    #[test]
    fn invalid_interface_is_exit_two() {
        assert_eq!(
            choose_interface_from(Some("bad iface"), &[], false)
                .unwrap_err()
                .code,
            2
        );
    }

    #[test]
    fn static_has_priority_over_dhcp() {
        let spec = "10.0.0.2/24,10.0.0.1,1.1.1.1";
        let parsed = parse_static(spec).unwrap();
        assert_eq!(
            up_mode(Some(spec), true).unwrap(),
            UpMode::Static(parsed.clone())
        );
        assert_eq!(
            up_mode(Some(spec), false).unwrap(),
            UpMode::Static(parsed)
        );
        assert_eq!(up_mode(None, true).unwrap(), UpMode::Dhcp);
        assert_eq!(up_mode(None, false).unwrap_err().code, 3);
        assert_eq!(up_mode(Some("invalid"), true).unwrap_err().code, 2);
    }

    #[test]
    fn failed_commands_become_exit_one() {
        assert!(check_status("ip", 0).is_ok());
        let error = check_status("ip", 2).unwrap_err();
        assert_eq!(error.code, 1);
        assert!(error.message.contains("ip"));
        assert!(error.message.contains("exit 2"));
        assert_eq!(check_status("iw", 1).unwrap_err().code, 1);
    }
}
