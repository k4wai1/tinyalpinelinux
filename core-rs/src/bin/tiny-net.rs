// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-net` — small Wi-Fi/network front-end (CLI + TUI).
//!
//! It never links a wireless stack: it drives the Alpine/system tools `iw`,
//! `wpa_supplicant`, `wpa_cli`, `ip` and `udhcpc`. Every command can be printed
//! with `--dry-run`, which is also what the unit tests exercise; no hardware or
//! root is required to validate the planners.
//!
//! Subcommands: `scan`, `connect <ssid> [--password P]`, `status`, `disconnect`
//! and `tui`. Global options: `--interface IFACE` (default `wlan0`) and
//! `--dry-run`.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;

const DEFAULT_INTERFACE: &str = "wlan0";
const WPA_CONF_DIR: &str = "/run/tiny-net";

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
    interface: String,
    password: Option<String>,
    positionals: Vec<String>,
}

fn parse_cli(args: &[String]) -> Result<Cli> {
    let mut cli = Cli {
        dry_run: false,
        interface: DEFAULT_INTERFACE.to_string(),
        password: None,
        positionals: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => cli.dry_run = true,
            "--interface" | "-i" => {
                index += 1;
                cli.interface = args
                    .get(index)
                    .ok_or_else(|| NetError::new("--interface requiere un nombre"))?
                    .clone();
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

fn scan_argv(interface: &str) -> Vec<String> {
    vec!["iw".into(), "dev".into(), interface.into(), "scan".into()]
}

fn status_argv(interface: &str) -> Vec<String> {
    vec!["iw".into(), "dev".into(), interface.into(), "link".into()]
}

fn disconnect_argv(interface: &str) -> Vec<String> {
    vec!["wpa_cli".into(), "-i".into(), interface.into(), "disconnect".into()]
}

fn connect_argv(interface: &str, config: &PathBuf) -> Vec<Vec<String>> {
    vec![
        vec!["ip".into(), "link".into(), "set".into(), interface.into(), "up".into()],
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

fn cmd_scan(cli: &Cli) -> Result<()> {
    validate_interface(&cli.interface)?;
    let argv = scan_argv(&cli.interface);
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
    validate_interface(&cli.interface)?;
    if ssid.trim().is_empty() {
        return Err(NetError::new("SSID vacío"));
    }
    let config = PathBuf::from(WPA_CONF_DIR).join(format!("{}.conf", cli.interface));
    let text = wpa_config(ssid, cli.password.as_deref());
    if cli.dry_run {
        println!("--- {} ---", config.display());
        print!("{text}");
    } else {
        fs::create_dir_all(WPA_CONF_DIR)?;
        fs::write(&config, &text)?;
        println!("configuración escrita en {}", config.display());
    }
    for argv in connect_argv(&cli.interface, &config) {
        run_argv(&argv, cli.dry_run)?;
    }
    Ok(())
}

fn cmd_status(cli: &Cli) -> Result<()> {
    validate_interface(&cli.interface)?;
    run_argv(&status_argv(&cli.interface), cli.dry_run).map(|_| ())
}

fn cmd_disconnect(cli: &Cli) -> Result<()> {
    validate_interface(&cli.interface)?;
    run_argv(&disconnect_argv(&cli.interface), cli.dry_run).map(|_| ())
}

fn print_help() {
    println!(
        "tiny-net — Wi-Fi/red (CLI + TUI)\n\
         \n\
         USO:\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] scan\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] connect <ssid> [--password P]\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] status\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] disconnect\n\
         \x20 tiny-net [--interface IFACE] [--dry-run] tui\n\
         \n\
         Usa iw, wpa_supplicant, wpa_cli, ip y udhcpc del sistema."
    );
}

fn read_line(prompt: &str) -> Result<Option<String>> {
    print!("{prompt}: ");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn tui(cli: &Cli) -> Result<()> {
    loop {
        println!("\n== tiny-net ({}) ==", cli.interface);
        println!(" 1=escanear  2=conectar  3=estado  4=desconectar  q=salir");
        let Some(choice) = read_line("opción")? else {
            break;
        };
        match choice.as_str() {
            "1" | "scan" => {
                if let Err(error) = cmd_scan(cli) {
                    println!("error: {error}");
                }
            }
            "2" | "connect" => {
                let Some(ssid) = read_line("SSID")? else {
                    break;
                };
                let password = read_line("contraseña (enter = abierta)")?;
                let mut selected = Cli {
                    dry_run: cli.dry_run,
                    interface: cli.interface.clone(),
                    password: password.filter(|value| !value.is_empty()),
                    positionals: Vec::new(),
                };
                selected.password = selected.password.or_else(|| cli.password.clone());
                if let Err(error) = cmd_connect(&selected, &ssid) {
                    println!("error: {error}");
                }
            }
            "3" | "status" => {
                if let Err(error) = cmd_status(cli) {
                    println!("error: {error}");
                }
            }
            "4" | "disconnect" => {
                if let Err(error) = cmd_disconnect(cli) {
                    println!("error: {error}");
                }
            }
            "q" | "quit" | "exit" | "" => break,
            other => println!("opción desconocida: {other}"),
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
        "scan" | "list" => cmd_scan(&cli),
        "connect" => {
            let ssid = cli
                .positionals
                .get(1)
                .ok_or_else(|| NetError::new("connect requiere un SSID"))?;
            cmd_connect(&cli, ssid)
        }
        "status" => cmd_status(&cli),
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
        assert_eq!(cli.interface, "wlan1");
        assert_eq!(cli.password.as_deref(), Some("secret"));
        assert_eq!(cli.positionals, vec!["connect", "cafe"]);
        assert!(parse_cli(&args(&["--bogus"])).is_err());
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
        assert_eq!(
            scan_argv("wlan0"),
            vec!["iw", "dev", "wlan0", "scan"]
        );
        assert_eq!(
            status_argv("wlan0"),
            vec!["iw", "dev", "wlan0", "link"]
        );
        assert_eq!(
            disconnect_argv("wlan0"),
            vec!["wpa_cli", "-i", "wlan0", "disconnect"]
        );
        let config = PathBuf::from("/run/tiny-net/wlan0.conf");
        let commands = connect_argv("wlan0", &config);
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0][0], "ip");
        assert_eq!(commands[1][0], "wpa_supplicant");
        assert_eq!(commands[2][0], "udhcpc");
    }
}
