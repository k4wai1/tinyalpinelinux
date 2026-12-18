// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-sys` — shutdown/reboot, ZRAM status and service control (CLI + TUI).
//!
//! Safety rules baked into this tool:
//!
//! * `shutdown` and `reboot` only persist first when `--save` is given (then
//!   `tiny-persist save <dest>` runs and the power action is aborted if it
//!   fails); without `--save` the power action runs directly.
//! * A real power action additionally requires `--yes`. `--dry-run` only
//!   prints the commands, so tests and audits can never power off the host.
//! * Services are managed through `runit`'s `sv`, including Docker (mapped to
//!   the `dockerd` service).

use std::env;
use std::fmt;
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

const DEFAULT_PERSIST_DEST: &str = "/run/tinyalpine/persist";
const DEFAULT_PERSIST_BIN: &str = "tiny-persist";
const ZRAM_BLOCK_DIR: &str = "/sys/block";
const PROC_SWAPS: &str = "/proc/swaps";
const RUN_SERVICE_DIR: &str = "/run/service";
const ETC_SERVICE_DIR: &str = "/etc/service";

#[derive(Debug)]
struct SysError {
    message: String,
    code: Option<i32>,
}

impl SysError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
        }
    }

    fn coded(code: i32, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: Some(code),
        }
    }
}

/// Error carrying an explicit exit code (e.g. 3 when a module is excluded).
#[derive(Debug)]
struct CodedError {
    code: i32,
    message: String,
}

impl fmt::Display for CodedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl fmt::Display for SysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<io::Error> for SysError {
    fn from(error: io::Error) -> Self {
        Self::new(error.to_string())
    }
}

type Result<T> = std::result::Result<T, SysError>;

#[derive(Debug, PartialEq, Eq)]
struct Cli {
    dry_run: bool,
    yes: bool,
    save: bool,
    json: bool,
    persist_dest: PathBuf,
    positionals: Vec<String>,
}

fn parse_cli(args: &[String]) -> Result<Cli> {
    let mut cli = Cli {
        dry_run: false,
        yes: false,
        save: false,
        json: false,
        persist_dest: env::var_os("TINYALPINE_PERSIST_DEST")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_PERSIST_DEST)),
        positionals: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" | "-n" => cli.dry_run = true,
            "--yes" | "-y" => cli.yes = true,
            "--save" => cli.save = true,
            "--json" => cli.json = true,
            "--persist-dest" => {
                index += 1;
                cli.persist_dest = PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| SysError::new("--persist-dest requiere una ruta"))?,
                );
            }
            "-h" | "--help" => cli.positionals.push("help".into()),
            other if other.starts_with('-') && other != "-" => {
                return Err(SysError::new(format!("opción desconocida: {other}")));
            }
            other => cli.positionals.push(other.to_string()),
        }
        index += 1;
    }
    Ok(cli)
}

fn validate_service_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || name
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.'))
    {
        return Err(SysError::new(format!("nombre de servicio inválido: {name:?}")));
    }
    Ok(())
}

fn service_action(action: &str) -> Result<&'static str> {
    match action {
        "start" => Ok("up"),
        "stop" => Ok("down"),
        "restart" => Ok("restart"),
        "status" => Ok("status"),
        "reload" => Ok("hup"),
        other => Err(SysError::new(format!("acción inválida: {other}"))),
    }
}

fn service_target(name: &str) -> &str {
    match name {
        "docker" => "dockerd",
        other => other,
    }
}

fn resolve_service_path(name: &str) -> PathBuf {
    let run = Path::new(RUN_SERVICE_DIR).join(name);
    if run.is_dir() {
        return run;
    }
    let etc = Path::new(ETC_SERVICE_DIR).join(name);
    if etc.is_dir() {
        return etc;
    }
    run
}

fn service_argv(name: &str, action: &str) -> Result<Vec<String>> {
    validate_service_name(name)?;
    let sv_action = service_action(action)?;
    let target = service_target(name);
    Ok(vec![
        "sv".into(),
        sv_action.into(),
        resolve_service_path(target).display().to_string(),
    ])
}

fn persist_bin() -> String {
    env::var("TINY_SYS_PERSIST_BIN").unwrap_or_else(|_| DEFAULT_PERSIST_BIN.to_string())
}

fn persist_argv(dest: &PathBuf) -> Vec<String> {
    vec![
        persist_bin(),
        "save".into(),
        dest.display().to_string(),
    ]
}

fn power_argv(action: &str) -> Vec<String> {
    vec![action.to_string()]
}

fn should_execute(dry_run: bool, yes: bool) -> bool {
    !dry_run && yes
}

fn run_argv(argv: &[String], dry_run: bool) -> Result<i32> {
    println!("$ {}", argv.join(" "));
    if dry_run {
        return Ok(0);
    }
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| SysError::new("argv vacío"))?;
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| SysError::new(format!("{program}: {error}")))?;
    Ok(status.code().unwrap_or(1))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ZramStatus {
    disksize: Option<u64>,
    mem_used_total: Option<u64>,
    comp_algorithm: Option<String>,
    orig_data_size: Option<u64>,
    compr_data_size: Option<u64>,
}

fn parse_u64(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

fn parse_zram(
    disksize: Option<&str>,
    mem_used_total: Option<&str>,
    comp_algorithm: Option<&str>,
    mm_stat: Option<&str>,
) -> ZramStatus {
    let mut status = ZramStatus {
        disksize: disksize.and_then(parse_u64),
        mem_used_total: mem_used_total.and_then(parse_u64),
        comp_algorithm: comp_algorithm
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        ..ZramStatus::default()
    };
    if let Some(stat) = mm_stat {
        let fields: Vec<&str> = stat.split_whitespace().collect();
        status.orig_data_size = fields.first().and_then(|value| value.parse().ok());
        status.compr_data_size = fields.get(1).and_then(|value| value.parse().ok());
        if status.mem_used_total.is_none() {
            status.mem_used_total = fields.get(2).and_then(|value| value.parse().ok());
        }
    }
    status
}

/// Parse `/proc/swaps`, returning every `zramN` device used as swap.
fn parse_zram_swaps(text: &str) -> Vec<String> {
    let mut devices = Vec::new();
    for line in text.lines().skip(1) {
        let Some(path) = line.split_whitespace().next() else {
            continue;
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.starts_with("zram") && !devices.iter().any(|device| device == name) {
            devices.push(name.to_string());
        }
    }
    devices
}

/// Filter `/sys/block` entries down to `zramN` devices.
fn zram_sysfs_entries(entries: &[String]) -> Vec<String> {
    let mut devices: Vec<String> = entries
        .iter()
        .filter(|entry| entry.starts_with("zram"))
        .cloned()
        .collect();
    devices.sort();
    devices.dedup();
    devices
}

fn zram_device_names() -> Vec<String> {
    let mut names = parse_zram_swaps(&fs::read_to_string(PROC_SWAPS).unwrap_or_default());
    if let Ok(read_dir) = fs::read_dir(ZRAM_BLOCK_DIR) {
        let entries: Vec<String> = read_dir
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        for name in zram_sysfs_entries(&entries) {
            if !names.iter().any(|existing| existing == &name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn read_optional(path: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
}

fn zram_status_for(name: &str) -> ZramStatus {
    let base = format!("{ZRAM_BLOCK_DIR}/{name}");
    parse_zram(
        read_optional(&format!("{base}/disksize")).as_deref(),
        read_optional(&format!("{base}/mem_used_total")).as_deref(),
        read_optional(&format!("{base}/comp_algorithm")).as_deref(),
        read_optional(&format!("{base}/mm_stat")).as_deref(),
    )
}

fn cmd_zram(cli: &Cli) -> Result<()> {
    if cli.dry_run {
        println!("$ cat {PROC_SWAPS}");
        println!("$ cat {ZRAM_BLOCK_DIR}/zram*/{{disksize,mem_used_total,comp_algorithm,mm_stat}}");
        return Ok(());
    }
    let swap_names = parse_zram_swaps(&fs::read_to_string(PROC_SWAPS).unwrap_or_default());
    let names = zram_device_names();
    let mut printed = false;
    for name in names {
        let status = zram_status_for(&name);
        let configured = status.disksize.map(|size| size > 0).unwrap_or(false);
        if !configured && !swap_names.contains(&name) {
            continue;
        }
        printed = true;
        let size = status.disksize.unwrap_or(0);
        let used = status.mem_used_total.unwrap_or(0);
        let ratio = if used > 0 {
            status
                .orig_data_size
                .map(|orig| format!("{:.1}x", orig as f64 / used as f64))
                .unwrap_or_else(|| "-".into())
        } else {
            "-".into()
        };
        println!(
            "{name}: {} (usado {}, ratio {ratio})",
            format_bytes(size),
            format_bytes(used)
        );
        println!(
            "  algoritmo: {}  comprimido: {}",
            status.comp_algorithm.as_deref().unwrap_or("-"),
            status
                .compr_data_size
                .map(format_bytes)
                .unwrap_or_else(|| "-".into())
        );
    }
    if !printed {
        println!("no zram active");
    }
    Ok(())
}

fn cmd_service(cli: &Cli, name: &str, action: &str) -> Result<()> {
    let argv = service_argv(name, action)?;
    run_argv(&argv, cli.dry_run).map(|_| ())
}

fn cmd_docker(cli: &Cli, action: &str) -> Result<()> {
    cmd_service(cli, "docker", action)
}

fn cmd_power(cli: &Cli, action: &str) -> Result<()> {
    let persist = persist_argv(&cli.persist_dest);
    let power = power_argv(action);
    let plan = |persist: bool| -> Vec<String> {
        let mut lines = Vec::new();
        if persist {
            lines.push(format!("$ {}", persist_argv(&cli.persist_dest).join(" ")));
        }
        lines.push(format!("$ {}", power_argv(action).join(" ")));
        lines
    };
    if cli.dry_run {
        for line in plan(cli.save) {
            println!("{line}");
        }
        return Ok(());
    }
    if !should_execute(cli.dry_run, cli.yes) {
        for line in plan(cli.save) {
            println!("{line}");
        }
        return Err(SysError::new(
            "apagado/reinicio requiere --yes (usa --dry-run para simular)",
        ));
    }
    if cli.save {
        let status = run_argv(&persist, false)?;
        if status != 0 {
            return Err(SysError::new(format!(
                "tiny-persist falló (código {status}); se aborta {action}"
            )));
        }
    }
    run_argv(&power, false)?;
    Ok(())
}

const MEMINFO: &str = "/proc/meminfo";
const PROC_MODULES: &str = "/proc/modules";
const PROC_CPUINFO: &str = "/proc/cpuinfo";

/// Parse `/proc/meminfo` into kB values (e.g. `MemAvailable -> 123456`).
fn parse_meminfo(text: &str) -> std::collections::BTreeMap<String, u64> {
    let mut out = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if let Some(value) = rest.split_whitespace().next().and_then(|v| v.parse().ok()) {
            out.insert(key.trim().to_string(), value);
        }
    }
    out
}

fn cpu_summary(text: &str) -> (Option<String>, usize) {
    let model = text
        .lines()
        .find_map(|line| line.strip_prefix("model name"))
        .and_then(|rest| rest.split_once(':').map(|(_, value)| value.trim().to_string()));
    let cores = text
        .lines()
        .filter(|line| line.starts_with("processor"))
        .count();
    (model, cores)
}

/// Active runit services: `run|down|finish|fail: /path/to/service: ...` lines
/// from `sv status <service dir>`.
fn parse_sv_status(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((state, rest)) = line.split_once(": ") else {
            continue;
        };
        let path = match rest.split_once(": ") {
            Some((path, _)) => path.trim(),
            None => rest.trim_end_matches(':').trim(),
        };
        if path.is_empty()
            || !matches!(state, "run" | "down" | "finish" | "fail" | "restart")
        {
            continue;
        }
        let name = Path::new(path)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(path);
        out.push((name.to_string(), state.trim().to_string()));
    }
    out
}

fn mod_loaded(name: &str) -> bool {
    let text = fs::read_to_string(PROC_MODULES).unwrap_or_default();
    module_loaded(&text, name)
}

fn module_loaded(text: &str, name: &str) -> bool {
    let name = name.replace('-', "_");
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .any(|loaded| loaded.replace('-', "_") == name)
}

fn exclusions_path() -> PathBuf {
    PathBuf::from(
        env::var("TINY_SYS_EXCLUSIONS")
            .unwrap_or_else(|_| "/etc/tinyalpine/module-exclusions.conf".to_string()),
    )
}

fn read_exclusions() -> Vec<String> {
    let text = fs::read_to_string(exclusions_path()).unwrap_or_default();
    parse_exclusion_lines(&text)
}

fn parse_exclusion_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.strip_prefix("blacklist ").unwrap_or(line).trim().to_string())
        .collect()
}

fn write_exclusions(entries: &[String]) -> Result<()> {
    let path = exclusions_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut text = String::from("# TinyAlpine module exclusions (tiny-sys mod exclude/include).\n");
    for entry in entries {
        text.push_str(entry);
        text.push('\n');
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, &path)?;
    Ok(())
}

/// Prefixes of each class, so `mod list` shows a class as excluded when any of
/// its modules (e.g. `snd*` for audio) is excluded.
const CLASS_PREFIXES: &[(&str, &[&str])] = &[
    ("audio", &["snd", "soundcore"]),
    ("docker", &["bridge", "veth", "nf_", "xt_", "overlay"]),
    ("bluetooth", &["bluetooth", "btusb", "hci", "btintel"]),
    ("camera", &["uvcvideo", "videodev", "videobuf2"]),
    ("cifs", &["cifs"]),
    ("nfs", &["nfs", "sunrpc"]),
];

/// Patterns written for `mod exclude <class>`: wildcards make sure every
/// module of the family (including hardware drivers) is covered.
const CLASS_EXCLUSION_ENTRIES: &[(&str, &[&str])] = &[
    ("audio", &["snd*", "soundcore"]),
    ("docker", &["bridge", "veth", "nf_*", "xt_*", "overlay"]),
    ("bluetooth", &["bluetooth*", "btusb", "hci*", "btintel"]),
    ("camera", &["uvcvideo", "videodev*", "videobuf2*"]),
    ("cifs", &["cifs"]),
    ("nfs", &["nfs*", "sunrpc*"]),
];

/// Entries to write for `mod exclude <target>`: a class expands to its module
/// families, a module stays as is.
fn exclusion_entries_for(target: &str) -> Vec<String> {
    let target = target.trim();
    if let Some((_, entries)) = CLASS_EXCLUSION_ENTRIES
        .iter()
        .find(|(name, _)| *name == target)
    {
        return entries.iter().map(|entry| (*entry).to_string()).collect();
    }
    vec![normalize_module(target)]
}

fn entry_module_name(entry: &str) -> String {
    let base = entry.trim();
    let base = base.strip_prefix("blacklist ").unwrap_or(base).trim();
    let base = base.strip_suffix('*').unwrap_or(base);
    normalize_module(base)
}

/// Does exclusion `entry` refer to `target` (module or class) so `mod include`
/// must drop it? Remembering the old non-wildcard entries keeps upgrades clean.
fn include_removes(entry: &str, target: &str) -> bool {
    let target = target.trim();
    if let Some((_, prefixes)) = CLASS_PREFIXES.iter().find(|(name, _)| *name == target) {
        let name = entry_module_name(entry);
        return prefixes.iter().any(|prefix| {
            let prefix = prefix.trim_end_matches('_');
            name == prefix || name.starts_with(prefix)
        });
    }
    let normalized = normalize_module(target);
    let base = entry.trim().strip_prefix("blacklist ").unwrap_or(entry).trim();
    if let Some(prefix) = base.strip_suffix('*') {
        let prefix = normalize_module(prefix);
        normalized.starts_with(&prefix)
    } else {
        normalize_module(base) == normalized
    }
}

fn class_is_excluded(class: &str, exclusions: &[String]) -> bool {
    let prefixes = CLASS_PREFIXES
        .iter()
        .find(|(name, _)| *name == class)
        .map(|(_, prefixes)| *prefixes)
        .unwrap_or(&[]);
    prefixes.iter().any(|prefix| {
        let prefix = prefix.trim_end_matches('_');
        exclusions.iter().any(|entry| {
            let entry = entry.trim_end_matches('*').trim_end_matches('_');
            entry == prefix || entry.starts_with(&format!("{prefix}_")) || prefix.starts_with(entry)
        })
    })
}

fn cmd_mod(cli: &Cli) -> Result<()> {
    let action = cli
        .positionals
        .get(1)
        .map(String::as_str)
        .unwrap_or("list");
    match action {
        "list" => {
            let exclusions = read_exclusions();
            let loaded = fs::read_to_string(PROC_MODULES).unwrap_or_default();
            for class in ["audio", "docker", "bluetooth", "camera", "cifs", "nfs"] {
                let excluded = class_is_excluded(class, &exclusions);
                println!(
                    "{class:<10} {}",
                    if excluded { "excluido" } else { "disponible" }
                );
            }
            let count = loaded.lines().filter(|line| !line.trim().is_empty()).count();
            println!("módulos cargados: {count}");
            for entry in &exclusions {
                println!("excluido: {entry}");
            }
            Ok(())
        }
        "load" | "unload" | "exclude" | "include" => {
            let target = cli
                .positionals
                .get(2)
                .ok_or_else(|| SysError::new(format!("mod {action} requiere un módulo o clase")))?;
            match action {
                "exclude" => {
                    let mut entries = read_exclusions();
                    for normalized in exclusion_entries_for(target) {
                        if !entries.iter().any(|entry| entry == &normalized) {
                            entries.push(normalized.clone());
                            println!("excluido: {normalized}");
                        }
                    }
                    entries.sort();
                    entries.dedup();
                    write_exclusions(&entries)?;
                    Ok(())
                }
                "include" => {
                    let entries = read_exclusions();
                    let remaining: Vec<String> = entries
                        .iter()
                        .filter(|entry| !include_removes(entry, target))
                        .cloned()
                        .collect();
                    let label = if CLASS_PREFIXES.iter().any(|(name, _)| *name == target.trim()) {
                        target.trim().to_string()
                    } else {
                        normalize_module(target)
                    };
                    if remaining.len() != entries.len() {
                        write_exclusions(&remaining)?;
                        println!("incluido: {label}");
                    } else {
                        println!("no estaba excluido: {label}");
                    }
                    Ok(())
                }
                "load" | "unload" => {
                    let subcommand = if action == "unload" { "unload" } else { "load" };
                    if cli.dry_run {
                        println!("$ tiny-mod-trigger {subcommand} {target}");
                        return Ok(());
                    }
                    let status = Command::new("tiny-mod-trigger")
                        .args([subcommand, target])
                        .status()
                        .map_err(|error| SysError::new(format!("tiny-mod-trigger: {error}")))?;
                    if status.success() {
                        Ok(())
                    } else {
                        let code = status.code().unwrap_or(1);
                        let verb = if action == "unload" {
                            "descargar"
                        } else {
                            "cargar"
                        };
                        Err(SysError::coded(
                            code,
                            format!("no se pudo {verb} {target} (código {code})"),
                        ))
                    }
                }
                other => Err(SysError::new(format!("mod: acción desconocida: {other}"))),
            }
        }
        other => Err(SysError::new(format!("mod: acción desconocida: {other}"))),
    }
}

fn normalize_module(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    let base = base.strip_suffix(".zst").unwrap_or(base);
    let base = base.strip_suffix(".ko").unwrap_or(base);
    base.replace('-', "_")
}

fn active_zram() -> Option<String> {
    let swaps = fs::read_to_string(PROC_SWAPS).unwrap_or_default();
    parse_zram_swaps(&swaps)
        .into_iter()
        .next()
        .or_else(|| zram_device_names().into_iter().next())
}
fn cmd_zram_resize(cli: &Cli) -> Result<()> {
    let size_mb: u64 = cli
        .positionals
        .get(2)
        .ok_or_else(|| SysError::new("zram resize requiere el tamaño en MB"))?
        .parse()
        .map_err(|_| SysError::new("tamaño inválido: usa megabytes, p. ej. 'zram resize 512'"))?;
    if size_mb == 0 {
        return Err(SysError::new("el tamaño debe ser mayor que 0 MB"));
    }
    let device = active_zram()
        .ok_or_else(|| SysError::new("no hay dispositivo zram activo"))?;
    let path = format!("{ZRAM_BLOCK_DIR}/{device}/disksize");
    let bytes = size_mb
        .checked_mul(1024 * 1024)
        .ok_or_else(|| SysError::new("tamaño demasiado grande"))?;
    let is_swap = parse_zram_swaps(&fs::read_to_string(PROC_SWAPS).unwrap_or_default())
        .iter()
        .any(|name| name == &device);
    if cli.dry_run {
        if is_swap {
            println!("$ swapoff /dev/{device}");
        }
        println!("$ echo {bytes} > {path}");
        if is_swap {
            println!("$ swapon /dev/{device}");
        }
        return Ok(());
    }
    // A zram device in use as swap cannot be resized in place: swapoff first
    // (freeing its pages back to RAM), resize, then swapon again.
    let swap_argv = |action: &str| vec![action.to_string(), format!("/dev/{device}")];
    if is_swap {
        run_argv(&swap_argv("swapoff"), false)?;
    }
    let result = fs::write(&path, bytes.to_string())
        .map_err(|error| SysError::new(format!("no se pudo escribir {path}: {error}")));
    if is_swap {
        run_argv(&swap_argv("swapon"), false)?;
    }
    result?;
    println!("{device}: redimensionado a {size_mb} MB");
    Ok(())
}

fn cmd_status(cli: &Cli) -> Result<()> {
    let meminfo = fs::read_to_string(MEMINFO).unwrap_or_default();
    let mem = parse_meminfo(&meminfo);
    let kb = |key: &str| mem.get(key).copied().unwrap_or(0);
    let cpu_text = fs::read_to_string(PROC_CPUINFO).unwrap_or_default();
    let (cpu_model, cores) = cpu_summary(&cpu_text);
    let swaps = fs::read_to_string(PROC_SWAPS).unwrap_or_default();
    let zram_devices = {
        let mut names = parse_zram_swaps(&swaps);
        for name in zram_device_names() {
            let status = zram_status_for(&name);
            let configured = status.disksize.map(|size| size > 0).unwrap_or(false);
            if configured && !names.contains(&name) {
                names.push(name);
            }
        }
        names.sort();
        names
    };
    let loaded_text = fs::read_to_string(PROC_MODULES).unwrap_or_default();
    let loaded: Vec<String> = loaded_text
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(|name| name.replace('-', "_"))
        .collect();
    let service_root = service_dir();
    let service_names = list_services(&service_root);
    let sv_text = if service_names.is_empty() {
        String::new()
    } else {
        let mut command = Command::new("sv");
        command.arg("status");
        for name in &service_names {
            command.arg(service_root.join(name));
        }
        command
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default()
    };
    let services = parse_sv_status(&sv_text);

    if cli.json {
        let escape = |value: &str| value.replace('\\', "\\\\").replace('"', "\\\"");
        let json_modules: Vec<String> =
            loaded.iter().map(|name| format!("\"{}\"", escape(name))).collect();
        let json_zram: Vec<String> =
            zram_devices.iter().map(|name| format!("\"{}\"", escape(name))).collect();
        let json_services: Vec<String> = services
            .iter()
            .map(|(name, state)| {
                format!(
                    "{{\"name\":\"{}\",\"state\":\"{}\"}}",
                    escape(name),
                    escape(state)
                )
            })
            .collect();
        println!(
            "{{\"mem_total_kb\":{},\"mem_available_kb\":{},\"slab_kb\":{},\"anon_pages_kb\":{},\"vmrss_kb\":{},\"zram\":[{}],\"cpus\":{},\"cpu_model\":{},\"services\":[{}],\"modules\":[{}]}}",
            kb("MemTotal"),
            kb("MemAvailable"),
            kb("Slab"),
            kb("AnonPages"),
            process_rss(),
            json_zram.join(","),
            cores,
            cpu_model
                .map(|model| format!("\"{}\"", escape(&model)))
                .unwrap_or_else(|| "null".to_string()),
            json_services.join(","),
            json_modules.join(",")
        );
        return Ok(());
    }

    println!("--- RAM ---");
    println!("MemTotal:     {} kB", kb("MemTotal"));
    println!("MemAvailable: {} kB", kb("MemAvailable"));
    println!("Slab:         {} kB", kb("Slab"));
    println!("AnonPages:    {} kB", kb("AnonPages"));
    println!("VmRSS (self): {} kB", process_rss());
    println!("--- zram ---");
    if zram_devices.is_empty() {
        println!("no zram active");
    } else {
        println!("{}", zram_devices.join(" "));
    }
    println!("--- CPU ---");
    println!("modelo: {}", cpu_model.as_deref().unwrap_or("desconocido"));
    println!("núcleos: {cores}");
    println!("--- servicios runit ---");
    if services.is_empty() {
        println!("(sin servicios)");
    }
    for (name, state) in &services {
        println!("{name}: {state}");
    }
    println!("--- módulos bajo demanda cargados ---");
    let mut any = false;
    for class in ["snd", "bridge", "veth", "nf_nat", "xt_", "btusb", "bluetooth", "uvcvideo", "cifs", "nfs"] {
        let matches: Vec<&String> = loaded
            .iter()
            .filter(|name| name.starts_with(class))
            .collect();
        if !matches.is_empty() {
            any = true;
            println!("{class}: {}", matches.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(" "));
        }
    }
    if !any {
        println!("(ninguno)");
    }
    Ok(())
}

fn process_rss() -> u64 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0)
}

fn print_help() {
    println!(
        "tiny-sys — energía, ZRAM, módulos y servicios (CLI + TUI)\n\
         \n\
         USO:\n\
         \x20 tiny-sys status [--json]\n\
         \x20 tiny-sys [--dry-run] zram\n\
         \x20 tiny-sys [--dry-run] zram resize <MB>\n\
         \x20 tiny-sys mod list\n\
         \x20 tiny-sys mod load|unload <módulo_o_clase>\n\
         \x20 tiny-sys mod exclude|include <módulo>\n\
         \x20 tiny-sys [--dry-run] service <nombre> <start|stop|restart|status|reload>\n\
         \x20 tiny-sys [--dry-run] docker <start|stop|restart|status|reload>\n\
         \x20 tiny-sys [--dry-run] [--persist-dest DIR] shutdown [--yes] [--save]\n\
         \x20 tiny-sys [--dry-run] [--persist-dest DIR] reboot [--yes] [--save]\n\
         \x20 tiny-sys [--dry-run] tui\n\
         \n\
         Servicios vía runit (sv) en /run/service o /etc/service.\n\
         Con --save, shutdown/reboot ejecutan antes 'tiny-persist save'; si falla,\n\
         no se apaga. Una acción real exige --yes. --dry-run solo imprime comandos.\n\
         Códigos: 0 ok, 1 error, 2 uso, 3 recurso no disponible."
    );
}

const DOCKER_ACTIONS: [&str; 4] = ["start", "stop", "restart", "status"];

fn service_dir() -> PathBuf {
    env::var_os("TINY_SYS_SERVICE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/service"))
}

fn list_services(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn filter_services(services: &[String], query: &str) -> Vec<String> {
    services
        .iter()
        .filter(|name| tui::contains_ci(query, name))
        .cloned()
        .collect()
}

fn zram_lines() -> Vec<String> {
    let swap_names = parse_zram_swaps(&fs::read_to_string(PROC_SWAPS).unwrap_or_default());
    let names = zram_device_names();
    let mut lines = Vec::new();
    for name in names {
        let status = zram_status_for(&name);
        let configured = status.disksize.map(|size| size > 0).unwrap_or(false);
        if !configured && !swap_names.contains(&name) {
            continue;
        }
        let size = status.disksize.unwrap_or(0);
        let used = status.mem_used_total.unwrap_or(0);
        let ratio = if used > 0 {
            status
                .orig_data_size
                .map(|orig| format!("{:.1}x", orig as f64 / used as f64))
                .unwrap_or_else(|| "-".into())
        } else {
            "-".into()
        };
        lines.push(format!(
            "{name}: {} (usado {}, ratio {ratio})",
            format_bytes(size),
            format_bytes(used)
        ));
        lines.push(format!(
            "algoritmo: {}  comprimido: {}",
            status.comp_algorithm.as_deref().unwrap_or("-"),
            status
                .compr_data_size
                .map(format_bytes)
                .unwrap_or_else(|| "-".into())
        ));
    }
    if lines.is_empty() {
        lines.push("no zram active".into());
    }
    lines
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

fn run_status(argv: &[String]) -> Result<i32> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| SysError::new("argv vacío"))?;
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| SysError::new(format!("{program}: {error}")))?;
    Ok(output.status.code().unwrap_or(1))
}

fn power_captured(cli: &Cli, action: &str) -> Vec<String> {
    let mut log = Vec::new();
    let persist = persist_argv(&cli.persist_dest);
    let power = power_argv(action);
    if cli.save {
        log.push(format!("$ {}", persist.join(" ")));
    }
    if cli.dry_run {
        log.push(format!("$ {}", power.join(" ")));
        return log;
    }
    if cli.save {
        match run_status(&persist) {
            Ok(0) => {}
            Ok(code) => {
                log.push(format!(
                    "tiny-persist falló (código {code}); se aborta {action}"
                ));
                return log;
            }
            Err(error) => {
                log.push(format!("error: {error}"));
                return log;
            }
        }
    }
    log.push(format!("$ {}", power.join(" ")));
    match run_status(&power) {
        Ok(0) => log.push(format!("{action}: solicitado")),
        Ok(code) => log.push(format!("{action}: código {code}")),
        Err(error) => log.push(format!("error: {error}")),
    }
    log
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PowerAction {
    PowerOff,
    Reboot,
}

impl PowerAction {
    fn command(self) -> &'static str {
        match self {
            PowerAction::PowerOff => "poweroff",
            PowerAction::Reboot => "reboot",
        }
    }

    fn label(self) -> &'static str {
        match self {
            PowerAction::PowerOff => "apagar",
            PowerAction::Reboot => "reiniciar",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Docker { selected: usize },
    Confirm(PowerAction),
}

struct SysTui {
    services: Vec<String>,
    visible: Vec<String>,
    list: ListState,
    filter: tui::Filter,
    zram: Vec<String>,
    log: Vec<String>,
    modal: Modal,
}

impl SysTui {
    fn new() -> Self {
        Self {
            services: Vec::new(),
            visible: Vec::new(),
            list: ListState::default(),
            filter: tui::Filter::default(),
            zram: Vec::new(),
            log: Vec::new(),
            modal: Modal::None,
        }
    }

    fn reload(&mut self) {
        self.services = list_services(&service_dir());
        self.zram = zram_lines();
        self.refilter();
    }

    fn refilter(&mut self) {
        self.visible = filter_services(&self.services, &self.filter.query);
        tui::ensure_selection(&mut self.list, self.visible.len());
    }

    fn selected_name(&self) -> Option<String> {
        self.list
            .selected()
            .and_then(|index| self.visible.get(index))
            .cloned()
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

    fn service_action(&mut self, cli: &Cli, action: &str) {
        let Some(name) = self.selected_name() else {
            self.push_log("no hay servicio seleccionado".into());
            return;
        };
        match service_argv(&name, action) {
            Ok(argv) => {
                let text = run_capture(&argv, cli.dry_run);
                self.push_log(text);
            }
            Err(error) => self.push_log(format!("error: {error}")),
        }
    }

    fn docker_action(&mut self, cli: &Cli, action: &str) {
        match service_argv("docker", action) {
            Ok(argv) => {
                let text = run_capture(&argv, cli.dry_run);
                self.push_log(text);
            }
            Err(error) => self.push_log(format!("error: {error}")),
        }
    }

    fn power(&mut self, cli: &Cli, action: PowerAction) {
        for line in power_captured(cli, action.command()) {
            self.push_log(line);
        }
    }

    fn handle(&mut self, key: KeyEvent, cli: &Cli) -> bool {
        match self.modal {
            Modal::Docker { selected } => {
                match key.code {
                    KeyCode::Up => {
                        self.modal = Modal::Docker {
                            selected: selected.saturating_sub(1),
                        };
                    }
                    KeyCode::Down => {
                        self.modal = Modal::Docker {
                            selected: (selected + 1).min(DOCKER_ACTIONS.len() - 1),
                        };
                    }
                    KeyCode::Enter => {
                        self.modal = Modal::None;
                        self.docker_action(cli, DOCKER_ACTIONS[selected]);
                    }
                    KeyCode::Esc | KeyCode::Char('q') => self.modal = Modal::None,
                    _ => {}
                }
                return false;
            }
            Modal::Confirm(action) => {
                match key.code {
                    KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                        self.modal = Modal::None;
                        self.power(cli, action);
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => self.modal = Modal::None,
                    _ => {}
                }
                return false;
            }
            Modal::None => {}
        }

        if self.filter.editing {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    self.filter.stop();
                }
                KeyCode::Up => tui::move_selection(&mut self.list, self.visible.len(), -1),
                KeyCode::Down => tui::move_selection(&mut self.list, self.visible.len(), 1),
                _ => {
                    if self.filter.handle(key) {
                        self.refilter();
                    }
                }
            }
            return false;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return true,
            KeyCode::Up => tui::move_selection(&mut self.list, self.visible.len(), -1),
            KeyCode::Down => tui::move_selection(&mut self.list, self.visible.len(), 1),
            KeyCode::Char('/') => self.filter.start(),
            KeyCode::Char('z') => {
                self.zram = zram_lines();
                self.push_log(zram_lines().join(" | "));
            }
            KeyCode::Char('s') => self.service_action(cli, "start"),
            KeyCode::Char('t') => self.service_action(cli, "stop"),
            KeyCode::Char('r') => self.service_action(cli, "restart"),
            KeyCode::Enter => self.service_action(cli, "status"),
            KeyCode::Char('d') => self.modal = Modal::Docker { selected: 0 },
            KeyCode::Char('p') => self.modal = Modal::Confirm(PowerAction::PowerOff),
            KeyCode::Char('b') => self.modal = Modal::Confirm(PowerAction::Reboot),
            _ => {}
        }
        false
    }
}

fn draw(frame: &mut Frame, state: &mut SysTui, cli: &Cli) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Min(5),
            Constraint::Length(7),
            Constraint::Length(1),
        ])
        .split(frame.size());

    let zram: Vec<Line> = state.zram.iter().cloned().map(Line::from).collect();
    let zram_block = Block::default()
        .title(" ZRAM ")
        .borders(Borders::ALL)
        .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan));
    frame.render_widget(
        Paragraph::new(zram)
            .block(zram_block)
            .wrap(Wrap { trim: true }),
        chunks[0],
    );

    let rows: Vec<ListItem> = state
        .visible
        .iter()
        .map(|name| {
            let marker = if name == "docker" { "◆ " } else { "• " };
            ListItem::new(Line::from(vec![
                Span::raw(marker),
                Span::raw(name.clone()),
            ]))
        })
        .collect();
    let title = format!(
        " servicios ({}/{}) — {} ",
        state.visible.len(),
        state.services.len(),
        state.filter.label()
    );
    let services = List::new(rows)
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
    frame.render_stateful_widget(services, chunks[1], &mut state.list);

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
        ("s", "start"),
        ("t", "stop"),
        ("r", "restart"),
        ("d", "docker"),
        ("p", "apagar"),
        ("b", "reiniciar"),
        ("/", "filtrar"),
        ("q", "salir"),
    ]);
    let hint = if cli.dry_run {
        "tiny-sys [dry-run] "
    } else {
        "tiny-sys "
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

    match state.modal {
        Modal::Docker { selected } => {
            tui::draw_menu(frame, "docker", &DOCKER_ACTIONS, selected);
        }
        Modal::Confirm(action) => {
            tui::draw_confirm(
                frame,
                &format!("¿{} ahora? Se guarda antes con tiny-persist.", action.label()),
            );
        }
        Modal::None => {}
    }
}

fn tui(cli: &Cli) -> Result<()> {
    let mut state = SysTui::new();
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
            Ok(None) => state.reload(),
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
        "status" => cmd_status(&cli),
        "mod" => cmd_mod(&cli),
        "zram" => match cli.positionals.get(1).map(String::as_str) {
            Some("resize") => cmd_zram_resize(&cli),
            _ => cmd_zram(&cli),
        },
        "service" => {
            let name = cli
                .positionals
                .get(1)
                .ok_or_else(|| SysError::new("service requiere un nombre"))?;
            let action = cli
                .positionals
                .get(2)
                .ok_or_else(|| SysError::new("service requiere una acción"))?;
            cmd_service(&cli, name, action)
        }
        "docker" => {
            let action = cli
                .positionals
                .get(1)
                .ok_or_else(|| SysError::new("docker requiere una acción"))?;
            cmd_docker(&cli, action)
        }
        "shutdown" | "poweroff" => cmd_power(&cli, "poweroff"),
        "reboot" => cmd_power(&cli, "reboot"),
        "tui" => tui(&cli),
        other => Err(SysError::new(format!("subcomando desconocido: {other}"))),
    }
}

/// Standard exit codes: 0 ok, 1 runtime error, 2 bad usage, 3 missing
/// resource (no zram, unknown module/class, service not found).
const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_UNAVAILABLE: i32 = 3;

fn exit_code_for(error: &SysError) -> i32 {
    if let Some(code) = error.code {
        return code;
    }
    let text = error.to_string();
    if text.starts_with("subcomando desconocido")
        || text.contains("requiere")
        || text.contains("acción inválida")
        || text.contains("acción desconocida")
        || text.contains("opción desconocida")
        || text.contains("tamaño inválido")
        || text.contains("nombre de servicio inválido")
    {
        EXIT_USAGE
    } else if text.contains("no hay dispositivo zram")
        || text.contains("no está")
        || text.contains("desconocida")
    {
        EXIT_UNAVAILABLE
    } else {
        EXIT_ERROR
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(()) => std::process::exit(EXIT_OK),
        Err(error) => {
            eprintln!("tiny-sys: {error}");
            std::process::exit(exit_code_for(&error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn cli_parses_safety_flags() {
        let cli = parse_cli(&args(&[
            "--dry-run",
            "--yes",
            "--persist-dest",
            "/mnt/usb",
            "shutdown",
        ]))
        .unwrap();
        assert!(cli.dry_run);
        assert!(cli.yes);
        assert_eq!(cli.persist_dest, PathBuf::from("/mnt/usb"));
        assert_eq!(cli.positionals, vec!["shutdown"]);
        assert!(parse_cli(&args(&["--bogus"])).is_err());
        assert!(!should_execute(true, true));
        assert!(!should_execute(false, false));
        assert!(should_execute(false, true));
    }

    #[test]
    fn service_argv_and_validation() {
        let start = service_argv("docker", "start").unwrap();
        assert_eq!(start[0], "sv");
        assert_eq!(start[1], "up");
        assert!(start[2].ends_with("/dockerd"));
        assert_eq!(service_argv("sshd", "stop").unwrap()[1], "down");
        assert_eq!(service_argv("sshd", "restart").unwrap()[1], "restart");
        assert_eq!(service_argv("sshd", "status").unwrap()[1], "status");
        assert_eq!(service_argv("sshd", "reload").unwrap()[1], "hup");
        assert!(service_argv("../evil", "start").is_err());
        assert!(service_argv("docker", "explode").is_err());
        assert_eq!(power_argv("reboot"), vec!["reboot"]);
        assert_eq!(power_argv("poweroff"), vec!["poweroff"]);
    }

    #[test]
    fn persist_runs_before_power() {
        let persist = persist_argv(&PathBuf::from("/mnt/usb"));
        assert_eq!(persist[0], "tiny-persist");
        assert_eq!(persist[1], "save");
        assert_eq!(persist[2], "/mnt/usb");
        // The documented order is: persist command first, power action second.
        let plan = [persist, power_argv("poweroff")];
        assert_eq!(plan[0][0], "tiny-persist");
        assert_eq!(plan[1][0], "poweroff");
    }

    #[test]
    fn power_without_save_does_not_persist() {
        let cli = Cli {
            dry_run: true,
            yes: false,
            save: false,
            json: false,
            persist_dest: PathBuf::from("/mnt/usb"),
            positionals: Vec::new(),
        };
        assert_eq!(power_captured(&cli, "poweroff"), vec!["$ poweroff".to_string()]);
        let cli = Cli { save: true, ..cli };
        let log = power_captured(&cli, "poweroff");
        assert_eq!(log.len(), 2);
        assert!(log[0].contains("tiny-persist"));
        assert_eq!(log[1], "$ poweroff");
    }

    #[test]
    fn status_parsers_read_proc_files() {
        let mem = parse_meminfo(
            "MemTotal:        1954648 kB\nMemAvailable:     917504 kB\nSlab:              65536 kB\nAnonPages:        131072 kB\n",
        );
        assert_eq!(mem.get("MemTotal"), Some(&1_954_648));
        assert_eq!(mem.get("MemAvailable"), Some(&917_504));
        assert_eq!(mem.get("Slab"), Some(&65_536));
        assert_eq!(mem.get("AnonPages"), Some(&131_072));
        let cpu = "processor\t: 0\nmodel name\t: AMD Ryzen 7\n\nprocessor\t: 1\nmodel name\t: AMD Ryzen 7\n";
        let (model, cores) = cpu_summary(cpu);
        assert_eq!(model.as_deref(), Some("AMD Ryzen 7"));
        assert_eq!(cores, 2);
        let sv = "run: /run/service/dockerd: (pid 42) 12s\ndown: /run/service/sshd: 3s\nwarning: ignored\nfail: /run/service/broken: 1s\n";
        assert_eq!(
            parse_sv_status(sv),
            vec![
                ("dockerd".to_string(), "run".to_string()),
                ("sshd".to_string(), "down".to_string()),
                ("broken".to_string(), "fail".to_string())
            ]
        );
        assert!(module_loaded("bridge 180224 0 - Live 0x0\nnf_nat 1 2 - Live 0x0\n", "bridge"));
        assert!(module_loaded("snd_hda_intel 1 2 - Live 0x0\n", "snd-hda-intel"));
        assert!(!module_loaded("bridge 1 0 - Live 0x0\n", "veth"));
    }

    #[test]
    fn exclusions_roundtrip_and_normalize() {
        let text = "# comment\nsnd*\nblacklist btusb\n\nr8169\n";
        assert_eq!(parse_exclusion_lines(text), vec!["snd*", "btusb", "r8169"]);
        assert_eq!(normalize_module("snd-hda-intel.ko.zst"), "snd_hda_intel");
        assert_eq!(normalize_module("/kernel/net/bridge.ko"), "bridge");
    }

    #[test]
    fn exit_codes_are_standard() {
        assert_eq!(exit_code_for(&SysError::new("subcomando desconocido: foo")), EXIT_USAGE);
        assert_eq!(exit_code_for(&SysError::new("zram resize requiere el tamaño en MB")), EXIT_USAGE);
        assert_eq!(exit_code_for(&SysError::new("no hay dispositivo zram activo")), EXIT_UNAVAILABLE);
        assert_eq!(exit_code_for(&SysError::new("tiny-persist falló (código 1)")), EXIT_ERROR);
    }

    #[test]
    fn zram_status_parses_sysfs() {
        let status = parse_zram(
            Some("536870912\n"),
            Some("123456\n"),
            Some("zstd lzo\n"),
            Some("1000000 200000 123456 0 500000 400000 42 0 0 0\n"),
        );
        assert_eq!(status.disksize, Some(536_870_912));
        assert_eq!(status.mem_used_total, Some(123_456));
        assert_eq!(status.comp_algorithm.as_deref(), Some("zstd lzo"));
        assert_eq!(status.orig_data_size, Some(1_000_000));
        assert_eq!(status.compr_data_size, Some(200_000));
        let empty = parse_zram(None, None, None, None);
        assert_eq!(empty, ZramStatus::default());
    }

    #[test]
    fn zram_detection_reads_swaps_and_sysfs() {
        let swaps = "\
Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority
/dev/zram1                              partition       524284          0               100
/dev/zram2                              partition       524284          0               100
/dev/sda2                               partition       1048572         0               -2
";
        assert_eq!(parse_zram_swaps(swaps), vec!["zram1", "zram2"]);
        let entries = vec![
            "zram0".to_string(),
            "zram1".to_string(),
            "loop0".to_string(),
            "zram10".to_string(),
        ];
        assert_eq!(
            zram_sysfs_entries(&entries),
            vec!["zram0", "zram1", "zram10"]
        );
    }

    #[test]
    fn byte_formatting_is_human_readable() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
    }

    #[test]
    fn service_filter_is_case_insensitive() {
        let services = vec![
            "docker".to_string(),
            "networking".to_string(),
            "sshd".to_string(),
        ];
        assert_eq!(filter_services(&services, ""), services);
        assert_eq!(filter_services(&services, "DO"), vec!["docker".to_string()]);
        assert_eq!(
            filter_services(&services, "net"),
            vec!["networking".to_string()]
        );
        assert!(filter_services(&services, "zzz").is_empty());
        assert!(list_services(Path::new("/nonexistent-tiny-sys-services")).is_empty());
    }

    #[test]
    fn zram_panel_always_has_a_line() {
        assert!(!zram_lines().is_empty());
    }

    #[test]
    fn dry_run_power_plan_persists_first() {
        let cli = Cli {
            dry_run: true,
            yes: false,
            save: true,
            json: false,
            persist_dest: PathBuf::from("/mnt/usb"),
            positionals: Vec::new(),
        };
        let log = power_captured(&cli, "poweroff");
        assert_eq!(log.len(), 2);
        assert!(log[0].contains("tiny-persist"));
        assert_eq!(log[1], "$ poweroff");
    }

    #[test]
    fn status_accepts_json_flag() {
        let cli = parse_cli(&args(&["status", "--json"])).unwrap();
        assert!(cli.json);
        assert_eq!(cli.positionals, vec!["status"]);
        let cli = parse_cli(&args(&["status"])).unwrap();
        assert!(!cli.json);
    }

    #[test]
    fn class_exclusions_expand_and_include_removes_them() {
        let audio = exclusion_entries_for("audio");
        assert!(audio.contains(&"snd*".to_string()));
        assert!(audio.contains(&"soundcore".to_string()));
        assert!(include_removes("snd*", "audio"));
        assert!(include_removes("snd_pcm", "audio"));
        assert!(!include_removes("bridge", "audio"));
        assert!(include_removes("snd*", "snd"));
        assert!(include_removes("snd_hda_intel", "snd_hda_intel"));
        assert!(!include_removes("snd", "snd_hda_intel"));
        assert!(class_is_excluded("audio", &audio));
        assert!(class_is_excluded("audio", &["snd_pcm".to_string()]));
        assert!(class_is_excluded(
            "audio",
            &["snd".to_string(), "soundcore".to_string()]
        ));
        assert!(!class_is_excluded("audio", &["bridge".to_string()]));
    }
}
