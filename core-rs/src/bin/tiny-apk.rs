// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-apk` command line front-end.
//!
//! Subcommands:
//!
//! | Command      | Purpose                                                        |
//! |--------------|----------------------------------------------------------------|
//! | `update`     | Download and verify `APKINDEX.tar.gz` for every repository.     |
//! | `index`      | Inspect a local `APKINDEX.tar.gz` (optionally verify).           |
//! | `add`        | Resolve requested packages, download, verify and build a layer.  |
//! | `del`        | Remove packages from `world` (layers are rebuilt offline).       |
//! | `upgrade`    | Re-resolve the whole `world` and rebuild its layer.              |
//! | `search`     | Fuzzy package search over the cached indexes.                    |
//! | `mode`       | Assign `onboot`/`ondemand`/`ephemeral`/`offline` to packages.    |
//! | `onboot`     | List or mark packages available from boot.                       |
//! | `ondemand`   | Mount a package layer and keep it until explicitly released.     |
//! | `ephemeral`  | Mount, run and auto-unmount when the last user exits.            |
//! | `offline`    | `add` restricted to local indexes/packages (no network).         |
//! | `tui`        | Line-based fuzzy search + mode assignment.                       |
//!
//! The binary is self-contained: it pulls the library modules in through
//! `#[path = "../apk/mod.rs"]`, so it does not depend on the library crate
//! name. At integration time the orchestrator can instead drop this file and
//! expose `pub mod apk;` from `lib.rs`; see REPORT-005.
//!
//! Downloads use `curl` when present and fall back to busybox `wget`. No HTTP
//! client is linked, keeping the static musl binary small and dependency-free.

#[path = "../apk/mod.rs"]
mod apk;

use apk::container::{
    read_index_text, verify_index_signature, ApkContainer, SignatureStatus,
};
use apk::index::{parse_apkindex, Dependency, IndexEntry};
use apk::layer::{build_layer, ensure_disk_staging};
use apk::modes::{
    EphemeralPlan, LifecycleMode, ModeTable, MountOps, ProcMounts, SharedSession,
};
use apk::resolver::{RepoIndex, RepoPolicy, ResolveRequest, Resolver};
use apk::search;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

#[path = "../tui.rs"]
mod tui;

const DEFAULT_CACHE: &str = "/var/cache/apk/tinyapk";
const DEFAULT_KEYS: &str = "/etc/apk/keys";
const DEFAULT_ARCH: &str = "x86_64";
const DEFAULT_STATE: &str = "/var/lib/tinyapk";
const DEFAULT_REFS: &str = "/run/tiny-apk";

fn main() {
    if let Err(message) = run() {
        eprintln!("tiny-apk: {message}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        return usage();
    };
    let rest: Vec<String> = args.collect();
    match command.as_str() {
        "update" => cmd_update(&rest),
        "index" => cmd_index(&rest),
        "add" => cmd_add(&rest, false),
        "upgrade" => cmd_add(&rest, true),
        "del" | "delete" | "remove" => cmd_del(&rest),
        "search" => cmd_search(&rest),
        "mode" => cmd_mode(&rest),
        "onboot" => cmd_onboot(&rest),
        "ondemand" => cmd_lifecycle(&rest, LifecycleMode::OnDemand),
        "ephemeral" => cmd_lifecycle(&rest, LifecycleMode::Ephemeral),
        "offline" => cmd_offline(&rest),
        "tui" => cmd_tui(&rest),
        "-h" | "--help" | "help" => usage(),
        other => Err(format!("subcomando desconocido: {other}")),
    }
}

fn usage() -> Result<(), String> {
    println!(
        "tiny-apk — puente de paquetes Alpine -> SquashFS/OverlayFS (TUI + CLI)\n\
         \n\
         USO:\n\
         \x20 tiny-apk update [--root DIR] [--repo URL]... [--cache DIR] [--keys DIR] [--arch A]\n\
         \x20 tiny-apk index <APKINDEX.tar.gz> [--verify] [--keys DIR] [--json] [--filter NOMBRE]\n\
         \x20 tiny-apk add [--root DIR] [--repo URL]... [--cache DIR] [--keys DIR] [--arch A]\n\
         \x20             [--stage DIR] [--image PATH] [--name NOMBRE] [--allow-edge]\n\
         \x20             [--offline] [PAQUETE]...\n\
         \x20 tiny-apk upgrade [mismas opciones que add; usa world]\n\
         \x20 tiny-apk del [--root DIR] [--cache DIR] PAQUETE...\n\
         \x20 tiny-apk search [--cache DIR] [--allow-unsigned] <consulta difusa>\n\
         \x20 tiny-apk mode set <onboot|ondemand|ephemeral|offline> PAQUETE...\n\
         \x20 tiny-apk mode list|remove PAQUETE\n\
         \x20 tiny-apk onboot [PAQUETE...]\n\
         \x20 tiny-apk ondemand PAQUETE [--image SQFS] [--mount DIR] [--state DIR] [--dry-run] [-- CMD...]\n\
         \x20 tiny-apk ephemeral PAQUETE [--image SQFS] [--mount DIR] [--state DIR] [--dry-run] [-- CMD...]\n\
         \x20 tiny-apk offline [opciones de add] PAQUETE...\n\
         \x20 tiny-apk tui [--cache DIR] [--state DIR]\n\
         \n\
         Modos de ciclo de vida:\n\
         \x20 onboot     disponible desde el arranque, sin desmontaje automático\n\
         \x20 ondemand   se monta al usarlo y permanece montado hasta liberarlo\n\
         \x20 ephemeral  se monta, ejecuta y desmonta al salir del último usuario\n\
         \x20 offline    solo índice/firma locales, sin red (fail-closed)\n\
         \n\
         Los paquetes nunca se extraen en /: se despliegan en un staging de disco y\n\
         se empaquetan con 'mksquashfs -comp zstd'."
    );
    Ok(())
}

fn cmd_update(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    if opts.offline {
        return Err("modo offline: no se actualizan índices (no hay red)".into());
    }
    let repos = opts.repositories();
    if repos.is_empty() {
        return Err("no hay repositorios (usa --repo o /etc/apk/repositories)".into());
    }
    fs::create_dir_all(&opts.cache).map_err(io_error)?;
    for (index, repo) in repos.iter().enumerate() {
        let tag = repo_tag(repo, index);
        let dir = opts.cache.join(&tag);
        fs::create_dir_all(&dir).map_err(io_error)?;
        let url = format!(
            "{}/{}/APKINDEX.tar.gz",
            repo.trim_end_matches('/'),
            opts.arch
        );
        let dest = dir.join("APKINDEX.tar.gz");
        download(&url, &dest)?;
        let status = verify_index_signature(&dest, &opts.keys).map_err(|e| e.to_string())?;
        enforce_signature(&status, opts.require_signature, &format!("índice {tag}"))?;
        let (text, description) = read_index_text(&dest).map_err(|e| e.to_string())?;
        let entries = parse_apkindex(&text);
        println!(
            "[{tag}] {} paquetes, firma: {}{}",
            entries.len(),
            describe_signature(&status),
            description
                .map(|d| format!(", «{}»", d.trim()))
                .unwrap_or_default()
        );
    }
    Ok(())
}

fn cmd_index(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let Some(path) = opts.positionals.first() else {
        return Err("falta la ruta a APKINDEX.tar.gz".into());
    };
    let path = PathBuf::from(path.as_str());
    if opts.verify {
        let status = verify_index_signature(&path, &opts.keys).map_err(|e| e.to_string())?;
        println!("firma: {}", describe_signature(&status));
        enforce_signature(&status, opts.require_signature, "APKINDEX")?;
    }
    let (text, description) = read_index_text(&path).map_err(|e| e.to_string())?;
    if let Some(description) = description {
        println!("descripción: {}", description.trim());
    }
    let mut entries = parse_apkindex(&text);
    if let Some(filter) = &opts.filter {
        entries.retain(|entry| entry.name == filter.as_str());
    }
    if opts.json {
        print_index_json(&entries);
    } else {
        for entry in &entries {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                entry.name,
                entry.version.as_str(),
                entry.arch,
                entry.size,
                entry.depends.len()
            );
        }
        println!("-- {} paquetes", entries.len());
    }
    Ok(())
}

fn cmd_add(args: &[String], upgrade: bool) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let repos = opts.repositories();
    if repos.is_empty() {
        return Err("no hay repositorios (usa --repo o /etc/apk/repositories)".into());
    }
    ensure_disk_staging(&opts.stage).map_err(|e| e.to_string())?;
    fs::create_dir_all(&opts.stage).map_err(io_error)?;

    let repo_indexes = load_indexes(&opts)?;

    let world_text = fs::read_to_string(opts.world_path()).unwrap_or_default();
    let mut requested: Vec<Dependency> = Vec::new();
    requested.extend(
        world_text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(Dependency::parse),
    );
    for token in &opts.positionals {
        if let Some(dep) = Dependency::parse(token) {
            requested.push(dep);
        }
    }
    if requested.is_empty() {
        return Err("no hay paquetes que instalar (world vacío y sin argumentos)".into());
    }

    let request = ResolveRequest {
        world: requested.clone(),
        arch: opts.arch.clone(),
        policy: if opts.allow_edge {
            RepoPolicy::AllowEdge
        } else {
            RepoPolicy::StableOnly
        },
    };
    let resolver = Resolver::new(&repo_indexes);
    let resolved = resolver.resolve(&request).map_err(|e| e.to_string())?;
    println!("resueltos {} paquetes", resolved.packages.len());

    let mut containers = Vec::new();
    for package in &resolved.packages {
        let tag = &package.repo_tag;
        let file_name = format!(
            "{}-{}.apk",
            package.entry.name,
            package.entry.version.as_str()
        );
        let dest = opts.cache.join(tag).join(&file_name);
        if !dest.is_file() {
            if opts.offline {
                return Err(format!(
                    "modo offline: falta {} en la caché local; no se descarga",
                    dest.display()
                ));
            }
            download(&package.download_url, &dest)?;
        }
        let container = ApkContainer::open(&dest).map_err(|e| e.to_string())?;
        match container.verify_signature(&opts.keys).map_err(|e| e.to_string())? {
            SignatureStatus::Verified => {}
            SignatureStatus::Missing => {
                if opts.require_signature {
                    return Err(format!("{} no está firmado", package.entry.name));
                }
            }
            SignatureStatus::KeyMissing(key) => {
                return Err(format!("falta la clave {key} para {}", package.entry.name));
            }
        }
        if container.control_checksum != package.entry.checksum {
            return Err(format!(
                "checksum del control no coincide con el índice para {}",
                package.entry.name
            ));
        }
        if container.datahash_matches == Some(false) {
            return Err(format!(
                "datahash no coincide para {}",
                package.entry.name
            ));
        }
        containers.push(container);
    }

    let report = build_layer(
        &containers,
        &opts.stage,
        &opts.image,
        &opts.name,
        opts.priority,
    )
    .map_err(|e| e.to_string())?;
    println!(
        "capa '{}': {} paquetes, {} ficheros, {} bytes, imagen {} ({} bytes)",
        opts.name,
        report.stage.packages,
        report.stage.files,
        report.stage.bytes,
        report.image.display(),
        report.image_size
    );
    if !report.stage.skipped_special.is_empty() {
        println!(
            "avisos: {} nodos especiales omitidos",
            report.stage.skipped_special.len()
        );
    }

    if !upgrade {
        update_world(&opts.world_path(), &opts.positionals, true)?;
    }
    Ok(())
}

fn cmd_del(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    if opts.positionals.is_empty() {
        return Err("indica al menos un paquete a eliminar".into());
    }
    let removed = update_world(&opts.world_path(), &opts.positionals, false)?;
    if removed == 0 {
        println!("no había nada que eliminar del world");
        return Ok(());
    }
    println!(
        "world actualizado: {} paquete(s) eliminados. Las capas SquashFS son de solo \
         lectura: reconstruye la capa afectada con 'tiny-apk add'.",
        removed
    );
    Ok(())
}

fn load_repo_index_at(
    opts: &Options,
    repo: &str,
    index: usize,
    total: usize,
) -> Result<RepoIndex, String> {
    let tag = repo_tag(repo, index);
    let index_path = opts.cache.join(&tag).join("APKINDEX.tar.gz");
    if !index_path.is_file() {
        return Err(if opts.offline {
            format!(
                "modo offline: falta el índice local de '{tag}' ({}); no se usa la red",
                index_path.display()
            )
        } else {
            format!(
                "falta el índice de '{tag}' ({}); ejecuta 'tiny-apk update'",
                index_path.display()
            )
        });
    }
    let status = verify_index_signature(&index_path, &opts.keys).map_err(|e| e.to_string())?;
    enforce_signature(
        &status,
        opts.require_signature,
        &format!("índice cacheado {tag}"),
    )?;
    let (text, _) = read_index_text(&index_path).map_err(|e| e.to_string())?;
    Ok(RepoIndex {
        tag,
        base_url: repo.trim_end_matches('/').to_string(),
        priority: (total.saturating_sub(index)).min(usize::from(u16::MAX)) as u16,
        packages: parse_apkindex(&text),
    })
}

fn load_indexes(opts: &Options) -> Result<Vec<RepoIndex>, String> {
    let repos = opts.repositories();
    if repos.is_empty() {
        return Err("no hay repositorios (usa --repo o /etc/apk/repositories)".into());
    }
    let total = repos.len();
    repos
        .iter()
        .enumerate()
        .map(|(index, repo)| load_repo_index_at(opts, repo, index, total))
        .collect()
}

fn cmd_search(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let Some(query) = opts.positionals.first() else {
        return Err("falta la consulta de búsqueda".into());
    };
    let indexes = load_indexes(&opts)?;
    let entries: Vec<IndexEntry> = indexes
        .into_iter()
        .flat_map(|repo| repo.packages)
        .collect();
    let hits = search::search(&entries, query, 20);
    if hits.is_empty() {
        println!("sin resultados para {query:?}");
        return Ok(());
    }
    for (position, hit) in hits.iter().enumerate() {
        println!(
            "{:>2}. {:<28} {:<14} {}",
            position + 1,
            hit.entry.name,
            hit.entry.version.as_str(),
            hit.entry.description
        );
    }
    Ok(())
}

fn modes_path(opts: &Options) -> PathBuf {
    opts.state.join("modes")
}

fn cmd_mode(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let path = modes_path(&opts);
    let mut table = ModeTable::load(&path)?;
    match opts.positionals.first().map(String::as_str) {
        None | Some("list") => {
            if table.iter().count() == 0 {
                println!("no hay modos asignados");
            }
            for (package, mode) in table.iter() {
                println!("{mode}\t{package}");
            }
            Ok(())
        }
        Some("set") => {
            let mode = opts
                .positionals
                .get(1)
                .and_then(|value| LifecycleMode::parse(value))
                .ok_or_else(|| "modo inválido (usa onboot|ondemand|ephemeral|offline)".to_string())?;
            let packages = &opts.positionals[2..];
            if packages.is_empty() {
                return Err("mode set requiere al menos un paquete".into());
            }
            for package in packages {
                table.set(package, mode);
            }
            table.save(&path)?;
            println!("{} paquete(s) -> {mode}", packages.len());
            Ok(())
        }
        Some("remove") | Some("del") => {
            let package = opts
                .positionals
                .get(1)
                .ok_or_else(|| "mode remove requiere un paquete".to_string())?;
            table.remove(package);
            table.save(&path)?;
            println!("modo eliminado: {package}");
            Ok(())
        }
        Some(other) => Err(format!("mode: acción desconocida {other:?}")),
    }
}

fn cmd_onboot(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let path = modes_path(&opts);
    let mut table = ModeTable::load(&path)?;
    if opts.positionals.is_empty() {
        let packages = table.packages_with(LifecycleMode::OnBoot);
        if packages.is_empty() {
            println!("no hay paquetes marcados como onboot");
        } else {
            println!("paquetes onboot:");
            for package in packages {
                println!("  {package}");
            }
        }
        return Ok(());
    }
    for package in &opts.positionals {
        table.set(package, LifecycleMode::OnBoot);
    }
    table.save(&path)?;
    println!(
        "{} paquete(s) marcados como onboot",
        opts.positionals.len()
    );
    Ok(())
}

fn cmd_offline(args: &[String]) -> Result<(), String> {
    let mut forwarded = args.to_vec();
    if !forwarded.iter().any(|arg| arg == "--offline") {
        forwarded.push("--offline".to_string());
    }
    cmd_add(&forwarded, false)
}

#[derive(Debug, PartialEq, Eq)]
struct LifecycleArgs {
    package: String,
    image: Option<PathBuf>,
    mount: Option<PathBuf>,
    state: PathBuf,
    dry_run: bool,
    command: Vec<String>,
}

fn parse_lifecycle_args(args: &[String], default_state: &Path) -> Result<LifecycleArgs, String> {
    let mut package: Option<String> = None;
    let mut image = None;
    let mut mount = None;
    let mut state = default_state.to_path_buf();
    let mut dry_run = false;
    let mut command = Vec::new();
    let mut after_separator = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if after_separator {
            command.push(arg.clone());
            index += 1;
            continue;
        }
        match arg.as_str() {
            "--" => after_separator = true,
            "--image" => {
                index += 1;
                image = Some(PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| "--image requiere una ruta".to_string())?,
                ));
            }
            "--mount" => {
                index += 1;
                mount = Some(PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| "--mount requiere una ruta".to_string())?,
                ));
            }
            "--state" => {
                index += 1;
                state = PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| "--state requiere una ruta".to_string())?,
                );
            }
            "--dry-run" => dry_run = true,
            other if other.starts_with("--") => {
                return Err(format!("opción desconocida: {other}"));
            }
            other => {
                if package.is_some() {
                    return Err(format!(
                        "argumento inesperado {other:?} (la orden va tras '--')"
                    ));
                }
                package = Some(other.to_string());
            }
        }
        index += 1;
    }
    let package = package.ok_or_else(|| "falta el nombre del paquete".to_string())?;
    if command.is_empty() {
        command.push("/bin/sh".into());
    }
    Ok(LifecycleArgs {
        package,
        image,
        mount,
        state,
        dry_run,
        command,
    })
}

struct SystemMountOps;

impl MountOps for SystemMountOps {
    fn mount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
        run_argv(&plan.mount_argv())
    }

    fn unmount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
        run_argv(&plan.umount_argv())
    }

    fn run(&mut self, plan: &EphemeralPlan) -> Result<i32, String> {
        let argv = plan.run_argv();
        let (program, args) = argv
            .split_first()
            .ok_or_else(|| "orden vacía".to_string())?;
        let status = Command::new(program)
            .args(args)
            .status()
            .map_err(|error| format!("{program}: {error}"))?;
        Ok(status.code().unwrap_or(1))
    }
}

fn run_argv(argv: &[String]) -> Result<(), String> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| "argv vacío".to_string())?;
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| format!("{program}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} falló: {status}"))
    }
}

fn describe_plan(plan: &EphemeralPlan) -> String {
    format!(
        "mode={} package={} image={} mount={} cmd={:?}",
        plan.mode,
        plan.package,
        plan.image.display(),
        plan.mountpoint.display(),
        plan.command
    )
}

fn cmd_lifecycle(args: &[String], mode: LifecycleMode) -> Result<(), String> {
    let parsed = parse_lifecycle_args(args, Path::new(DEFAULT_STATE))?;
    let image = parsed.image.unwrap_or_else(|| {
        Path::new(DEFAULT_CACHE)
            .join("layers")
            .join(format!("{}.sqfs", parsed.package))
    });
    let mountpoint = parsed.mount.unwrap_or_else(|| {
        Path::new("/run/tinyapk")
            .join(mode.as_str())
            .join(&parsed.package)
    });
    let plan = EphemeralPlan {
        package: parsed.package.clone(),
        mode,
        image,
        mountpoint,
        command: parsed.command,
    };

    if parsed.dry_run {
        println!("{}", describe_plan(&plan));
        println!("$ {}", plan.mount_argv().join(" "));
        println!("$ {}", plan.run_argv().join(" "));
        println!("$ {}", plan.umount_argv().join(" "));
        return Ok(());
    }
    if !plan.image.is_file() {
        return Err(format!(
            "falta la imagen SquashFS {} (construye la capa con 'tiny-apk add')",
            plan.image.display()
        ));
    }

    // The reference counter lives in /run/tiny-apk so that concurrent
    // processes sharing a mount cannot race into an early unmount. The
    // counter is flock-protected; stale mounts/counters are recovered inside
    // SharedSession.
    let mut ops = SystemMountOps;
    let probe = ProcMounts;
    let mut session = SharedSession::new(DEFAULT_REFS);
    let outcome = session.run(&mut ops, &probe, &plan)?;

    let path = parsed.state.join("modes");
    let mut table = ModeTable::load(&path)?;
    table.set(&plan.package, mode);
    table.save(&path)?;

    println!(
        "{}: exit={} refs={} desmontado={}",
        plan.package, outcome.exit_code, outcome.remaining_refs, outcome.unmounted
    );
    Ok(())
}

const MODE_CHOICES: [Option<LifecycleMode>; 5] = [
    Some(LifecycleMode::OnBoot),
    Some(LifecycleMode::OnDemand),
    Some(LifecycleMode::Ephemeral),
    Some(LifecycleMode::Offline),
    None,
];

fn mode_label(mode: Option<LifecycleMode>) -> &'static str {
    match mode {
        Some(mode) => mode.as_str(),
        None => "ninguno",
    }
}

fn next_mode(mode: Option<LifecycleMode>) -> Option<LifecycleMode> {
    let index = MODE_CHOICES
        .iter()
        .position(|candidate| *candidate == mode)
        .unwrap_or(0);
    MODE_CHOICES[(index + 1) % MODE_CHOICES.len()]
}

enum Modal {
    None,
    Modes { selected: usize },
}

struct ApkTui {
    entries: Vec<IndexEntry>,
    table: ModeTable,
    path: PathBuf,
    visible: Vec<usize>,
    list: ListState,
    filter: tui::Filter,
    log: Vec<String>,
    modal: Modal,
}

impl ApkTui {
    fn new(entries: Vec<IndexEntry>, table: ModeTable, path: PathBuf) -> Self {
        Self {
            entries,
            table,
            path,
            visible: Vec::new(),
            list: ListState::default(),
            filter: tui::Filter::default(),
            log: Vec::new(),
            modal: Modal::None,
        }
    }

    fn refilter(&mut self) {
        self.visible.clear();
        let hits = search::search(&self.entries, &self.filter.query, 500);
        for hit in hits {
            if let Some(index) = self
                .entries
                .iter()
                .position(|entry| std::ptr::eq(entry, hit.entry))
            {
                self.visible.push(index);
            }
        }
        tui::ensure_selection(&mut self.list, self.visible.len());
    }

    fn selected_index(&self) -> Option<usize> {
        self.list
            .selected()
            .and_then(|position| self.visible.get(position).copied())
    }

    fn selected_entry(&self) -> Option<&IndexEntry> {
        self.selected_index().and_then(|index| self.entries.get(index))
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

    fn reload_modes(&mut self) {
        if let Ok(table) = ModeTable::load(&self.path) {
            self.table = table;
        }
    }

    fn apply_mode(&mut self, choice: Option<LifecycleMode>) {
        let Some(name) = self.selected_entry().map(|entry| entry.name.clone()) else {
            self.push_log("no hay paquete seleccionado".into());
            return;
        };
        match choice {
            Some(mode) => self.table.set(&name, mode),
            None => {
                self.table.remove(&name);
            }
        }
        match self.table.save(&self.path) {
            Ok(()) => self.push_log(format!("{name} -> {}", mode_label(choice))),
            Err(error) => self.push_log(format!("error al guardar: {error}")),
        }
    }

    fn handle(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return true;
        }

        match self.modal {
            Modal::Modes { selected } => {
                match key.code {
                    KeyCode::Up => {
                        self.modal = Modal::Modes {
                            selected: selected.saturating_sub(1),
                        };
                    }
                    KeyCode::Down => {
                        self.modal = Modal::Modes {
                            selected: (selected + 1).min(MODE_CHOICES.len() - 1),
                        };
                    }
                    KeyCode::Enter => {
                        self.modal = Modal::None;
                        self.apply_mode(MODE_CHOICES[selected]);
                    }
                    KeyCode::Esc | KeyCode::Char('q') => self.modal = Modal::None,
                    _ => {}
                }
                return false;
            }
            Modal::None => {}
        }

        if self.filter.editing {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.filter.stop(),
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
            KeyCode::Enter => {
                if self.selected_entry().is_some() {
                    self.modal = Modal::Modes { selected: 0 };
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') => self.apply_mode(None),
            KeyCode::Char('m') | KeyCode::Char('M') => {
                let current = self
                    .selected_entry()
                    .and_then(|entry| self.table.get(&entry.name));
                self.apply_mode(next_mode(current));
            }
            KeyCode::Char(ch) if !ch.is_control() => {
                self.filter.start();
                self.filter.handle(KeyEvent::new(KeyCode::Char(ch), key.modifiers));
                self.refilter();
            }
            _ => {}
        }
        false
    }
}

fn detail_lines(state: &ApkTui) -> Vec<Line<'static>> {
    let Some(entry) = state.selected_entry() else {
        return vec![Line::from("sin paquetes (ejecuta tiny-apk update)")];
    };
    vec![
        Line::from(vec![
            Span::styled(
                entry.name.clone(),
                ratatui::style::Style::default()
                    .fg(ratatui::style::Color::Cyan)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::raw(format!("  {}", entry.version.as_str())),
        ]),
        Line::from(format!(
            "modo: {}",
            mode_label(state.table.get(&entry.name))
        )),
        Line::from(format!(
            "tamaño: {}  instalado: {}",
            entry.size, entry.installed_size
        )),
        Line::from(format!("licencia: {}", entry.license)),
        Line::from(format!("url: {}", entry.url)),
        Line::from(format!("desc: {}", entry.description)),
    ]
}

fn draw(frame: &mut Frame, state: &mut ApkTui) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(8),
            Constraint::Length(1),
        ])
        .split(frame.size());

    let caret = if state.filter.editing { "▏" } else { "" };
    let search = Line::from(vec![
        Span::styled(
            " buscar: ",
            ratatui::style::Style::default()
                .fg(ratatui::style::Color::Cyan)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ),
        Span::raw(format!("{}{caret}", state.filter.query)),
        Span::styled(
            format!("   ({} resultados)", state.visible.len()),
            ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(search).block(
            Block::default()
                .title(" tiny-apk ")
                .borders(Borders::ALL)
                .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan)),
        ),
        chunks[0],
    );

    let rows: Vec<ListItem> = state
        .visible
        .iter()
        .filter_map(|index| state.entries.get(*index))
        .map(|entry| {
            let mode = mode_label(state.table.get(&entry.name));
            ListItem::new(Line::from(vec![
                Span::raw(format!("{:<28}", entry.name)),
                Span::styled(
                    format!("{:<14}", entry.version.as_str()),
                    ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray),
                ),
                Span::styled(
                    format!("{mode:<10}"),
                    ratatui::style::Style::default().fg(ratatui::style::Color::Yellow),
                ),
                Span::raw(entry.description.clone()),
            ]))
        })
        .collect();
    let list = List::new(rows)
        .block(
            Block::default()
                .title(" paquetes ")
                .borders(Borders::ALL)
                .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::Blue)),
        )
        .highlight_style(
            ratatui::style::Style::default()
                .bg(ratatui::style::Color::Blue)
                .fg(ratatui::style::Color::White),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, chunks[1], &mut state.list);

    frame.render_widget(
        Paragraph::new(detail_lines(state))
            .block(
                Block::default()
                    .title(" detalle ")
                    .borders(Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray)),
            )
            .wrap(Wrap { trim: true }),
        chunks[2],
    );

    let footer = tui::key_hints(&[
        ("↑↓", "mover"),
        ("Enter", "modo"),
        ("m", "ciclo"),
        ("x", "quitar modo"),
        ("/", "buscar"),
        ("q", "salir"),
    ]);
    frame.render_widget(Paragraph::new(footer), chunks[3]);

    if let Modal::Modes { selected } = state.modal {
        let labels: Vec<&str> = MODE_CHOICES
            .iter()
            .map(|choice| mode_label(*choice))
            .collect();
        tui::draw_menu(frame, "modo de ciclo de vida", &labels, selected);
    }
}

fn cmd_tui(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let indexes = load_indexes(&opts)?;
    let entries: Vec<IndexEntry> = indexes
        .into_iter()
        .flat_map(|repo| repo.packages)
        .collect();
    let path = modes_path(&opts);
    let table = ModeTable::load(&path)?;
    let mut state = ApkTui::new(entries, table, path);
    state.refilter();

    let mut guard = tui::TerminalGuard::enter().map_err(|error| error.to_string())?;
    let terminal = guard.terminal();
    loop {
        terminal
            .draw(|frame| draw(frame, &mut state))
            .map_err(|error| error.to_string())?;
        match tui::poll_event(Duration::from_millis(500)) {
            Ok(Some(event)) => {
                if let Some(key) = tui::key_press(event) {
                    if state.handle(key) {
                        break;
                    }
                }
            }
            Ok(None) => state.reload_modes(),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn update_world(path: &Path, packages: &[String], add: bool) -> Result<usize, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let mut lines: BTreeSet<String> = fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let mut changed = 0;
    for token in packages {
        let name = token
            .trim_start_matches('!')
            .split(|c: char| matches!(c, '=' | '<' | '>' | '~'))
            .next()
            .unwrap_or(token)
            .to_string();
        let touched = if add {
            lines.insert(name)
        } else {
            lines.remove(&name)
        };
        if touched {
            changed += 1;
        }
    }
    let mut text = lines.into_iter().collect::<Vec<_>>().join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    fs::write(path, text).map_err(io_error)?;
    Ok(changed)
}

fn print_index_json(entries: &[IndexEntry]) {
    println!("[");
    for (index, entry) in entries.iter().enumerate() {
        let comma = if index + 1 == entries.len() { "" } else { "," };
        println!(
            "  {{\"name\":\"{}\",\"version\":\"{}\",\"arch\":\"{}\",\"size\":{},\
             \"installed_size\":{},\"checksum\":\"{}\",\"depends\":{}}}{}",
            json_escape(&entry.name),
            json_escape(entry.version.as_str()),
            json_escape(&entry.arch),
            entry.size,
            entry.installed_size,
            entry.checksum.encode(),
            entry.depends.len(),
            comma
        );
    }
    println!("]");
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn describe_signature(status: &SignatureStatus) -> String {
    match status {
        SignatureStatus::Verified => "verificada".into(),
        SignatureStatus::Missing => "ausente".into(),
        SignatureStatus::KeyMissing(key) => format!("clave ausente ({key})"),
    }
}

/// Fail closed: a `Missing`/`KeyMissing` signature is a hard error unless the
/// caller explicitly opted into `--allow-unsigned`.
fn enforce_signature(
    status: &SignatureStatus,
    require_signature: bool,
    what: &str,
) -> Result<(), String> {
    if status.is_verified() || !require_signature {
        return Ok(());
    }
    Err(format!(
        "{what}: firma no verificada ({}); usa --allow-unsigned para aceptar índices no firmados",
        describe_signature(status)
    ))
}

/// True when a URL path segment denotes a release series or a moving branch.
fn is_series(segment: &str) -> bool {
    if segment.eq_ignore_ascii_case("edge") || segment.eq_ignore_ascii_case("testing") {
        return true;
    }
    let Some(rest) = segment.strip_prefix('v') else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
        && rest.chars().any(|c| c.is_ascii_digit())
}

fn repo_tag(repo: &str, index: usize) -> String {
    let trimmed = repo.trim_end_matches('/');
    let mut segments = trimmed.rsplit('/').filter(|s| !s.is_empty());
    let last = segments.next().unwrap_or("repo");
    // For an `.../v3.25/main` or `.../edge/main` URL, the stability policy must
    // see the series too: `edge/main` must not be tagged as plain `main`.
    let series = segments.next().filter(|segment| is_series(segment));
    let mut tag = match series {
        Some(series) => format!("{series}-{last}"),
        None => last.to_string(),
    };
    if tag.ends_with(".git") {
        tag.truncate(tag.len() - 4);
    }
    if tag.is_empty() {
        tag = "repo".to_string();
    }
    let tag: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if index == 0 {
        tag
    } else {
        format!("{tag}-{index}")
    }
}

fn download(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(path) = url.strip_prefix("file://") {
        fs::copy(path, dest).map_err(io_error)?;
        return Ok(());
    }
    if !url.contains("://") {
        fs::copy(url, dest).map_err(io_error)?;
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let attempts: [(&str, Vec<&str>); 2] = [
        ("curl", vec!["-fsSL", "--retry", "3", "-o"]),
        ("wget", vec!["-q", "-O"]),
    ];
    let mut last_failure: Option<String> = None;
    for (program, prefix) in attempts {
        let mut command = Command::new(program);
        command.args(prefix).arg(dest).arg(url);
        match command.status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => {
                let _ = fs::remove_file(dest);
                eprintln!("tiny-apk: {program} terminó con {status} para {url}");
                last_failure = Some(format!("{program} terminó con {status}"));
            }
            Err(_) => continue,
        }
    }
    match last_failure {
        Some(reason) => Err(format!("no se pudo descargar {url} ({reason})")),
        None => Err(format!(
            "no se pudo descargar {url} (ni curl ni wget están disponibles)"
        )),
    }
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

struct Options {
    root: PathBuf,
    cache: PathBuf,
    keys: PathBuf,
    state: PathBuf,
    stage: PathBuf,
    image: PathBuf,
    name: String,
    priority: u16,
    arch: String,
    repos: Vec<String>,
    positionals: Vec<String>,
    filter: Option<String>,
    json: bool,
    verify: bool,
    allow_edge: bool,
    require_signature: bool,
    offline: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            root: PathBuf::from("/"),
            cache: PathBuf::from(DEFAULT_CACHE),
            keys: PathBuf::from(DEFAULT_KEYS),
            state: PathBuf::from(DEFAULT_STATE),
            stage: PathBuf::from(DEFAULT_CACHE).join("staging"),
            image: PathBuf::from(DEFAULT_CACHE).join("layers/default.sqfs"),
            name: "default".into(),
            priority: 100,
            arch: DEFAULT_ARCH.into(),
            repos: Vec::new(),
            positionals: Vec::new(),
            filter: None,
            json: false,
            verify: false,
            allow_edge: false,
            require_signature: true,
            offline: false,
        };
        let mut image_set = false;
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--root" => options.root = PathBuf::from(next(&mut iter, arg)?),
                "--cache" => options.cache = PathBuf::from(next(&mut iter, arg)?),
                "--keys" => options.keys = PathBuf::from(next(&mut iter, arg)?),
                "--state" => options.state = PathBuf::from(next(&mut iter, arg)?),
                "--stage" => {
                    options.stage = PathBuf::from(next(&mut iter, arg)?);
                }
                "--image" => {
                    options.image = PathBuf::from(next(&mut iter, arg)?);
                    image_set = true;
                }
                "--name" => options.name = next(&mut iter, arg)?,
                "--priority" => {
                    options.priority = next(&mut iter, arg)?
                        .parse()
                        .map_err(|_| "prioridad inválida".to_string())?;
                }
                "--arch" => options.arch = next(&mut iter, arg)?,
                "--repo" => options.repos.push(next(&mut iter, arg)?),
                "--filter" => options.filter = Some(next(&mut iter, arg)?),
                "--json" => options.json = true,
                "--verify" => options.verify = true,
                "--allow-edge" => options.allow_edge = true,
                "--allow-unsigned" => options.require_signature = false,
                "--offline" => options.offline = true,
                "-h" | "--help" => {
                    usage()?;
                    std::process::exit(0);
                }
                other if other.starts_with("--") => {
                    return Err(format!("opción desconocida: {other}"));
                }
                other => options.positionals.push(other.to_string()),
            }
        }
        if options.repos.is_empty() {
            options.repos = read_repositories(&options.root);
        }
        if !image_set {
            options.image = options
                .cache
                .join("layers")
                .join(format!("{}.sqfs", options.name));
        }
        Ok(options)
    }

    fn world_path(&self) -> PathBuf {
        self.root.join("etc/apk/world")
    }

    fn repositories(&self) -> Vec<String> {
        self.repos.clone()
    }
}

fn next<'a>(
    iter: &mut impl Iterator<Item = &'a String>,
    flag: &str,
) -> Result<String, String> {
    iter.next()
        .cloned()
        .ok_or_else(|| format!("{flag} requiere un valor"))
}

fn read_repositories(root: &Path) -> Vec<String> {
    let path = root.join("etc/apk/repositories");
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_tag_keeps_release_series() {
        assert_eq!(
            repo_tag("https://dl-cdn.alpinelinux.org/alpine/v3.25/main", 0),
            "v3.25-main"
        );
        assert_eq!(
            repo_tag("https://dl-cdn.alpinelinux.org/alpine/edge/main", 0),
            "edge-main"
        );
        assert_eq!(
            repo_tag("https://dl-cdn.alpinelinux.org/alpine/edge/testing", 0),
            "edge-testing"
        );
        assert_eq!(
            repo_tag("https://dl-cdn.alpinelinux.org/alpine/main", 0),
            "main"
        );
    }

    #[test]
    fn stable_policy_rejects_edge_series_tag() {
        use apk::resolver::RepoPolicy;
        let edge = repo_tag("https://example.invalid/alpine/edge/main", 0);
        assert!(!apk::resolver::repo_allowed_for_test(
            &edge,
            RepoPolicy::StableOnly
        ));
        let stable = repo_tag("https://example.invalid/alpine/v3.25/main", 0);
        assert!(apk::resolver::repo_allowed_for_test(
            &stable,
            RepoPolicy::StableOnly
        ));
    }

    #[test]
    fn offline_flag_parses_and_defaults_off() {
        let defaults = Options::parse(&[]).unwrap();
        assert!(!defaults.offline);
        assert!(defaults.require_signature);
        let offline = Options::parse(&["--offline".to_string(), "foo".to_string()]).unwrap();
        assert!(offline.offline);
        assert_eq!(offline.positionals, vec!["foo"]);
        let unsigned =
            Options::parse(&["--allow-unsigned".to_string()]).unwrap();
        assert!(!unsigned.require_signature);
    }

    #[test]
    fn lifecycle_args_parse_dry_run_and_command() {
        let args: Vec<String> = [
            "firefox",
            "--image",
            "/layers/firefox.sqfs",
            "--mount",
            "/run/m/firefox",
            "--state",
            "/tmp/state",
            "--dry-run",
            "--",
            "/usr/bin/firefox",
            "--safe-mode",
        ]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
        let parsed = parse_lifecycle_args(&args, Path::new("/var/lib/tinyapk")).unwrap();
        assert_eq!(parsed.package, "firefox");
        assert_eq!(parsed.image, Some(PathBuf::from("/layers/firefox.sqfs")));
        assert_eq!(parsed.mount, Some(PathBuf::from("/run/m/firefox")));
        assert_eq!(parsed.state, PathBuf::from("/tmp/state"));
        assert!(parsed.dry_run);
        assert_eq!(parsed.command, vec!["/usr/bin/firefox", "--safe-mode"]);

        let default_cmd = parse_lifecycle_args(
            &["tool".to_string()],
            Path::new("/var/lib/tinyapk"),
        )
        .unwrap();
        assert_eq!(default_cmd.command, vec!["/bin/sh"]);
        assert!(parse_lifecycle_args(&[], Path::new("/x")).is_err());
        assert!(parse_lifecycle_args(
            &["tool".to_string(), "extra".to_string()],
            Path::new("/x")
        )
        .is_err());
    }

    #[test]
    fn mode_assignments_use_lifecycle_modes() {
        let mut table = ModeTable::default();
        table.set("busybox", LifecycleMode::OnBoot);
        table.set("firefox", LifecycleMode::Ephemeral);
        assert_eq!(table.packages_with(LifecycleMode::OnBoot), vec!["busybox"]);
        assert_eq!(table.get("firefox"), Some(LifecycleMode::Ephemeral));
    }

    #[test]
    fn mode_cycle_and_labels_are_stable() {
        assert_eq!(mode_label(None), "ninguno");
        assert_eq!(mode_label(Some(LifecycleMode::OnBoot)), "onboot");
        assert_eq!(
            next_mode(Some(LifecycleMode::OnBoot)),
            Some(LifecycleMode::OnDemand)
        );
        assert_eq!(
            next_mode(Some(LifecycleMode::Ephemeral)),
            Some(LifecycleMode::Offline)
        );
        assert_eq!(next_mode(Some(LifecycleMode::Offline)), None);
        assert_eq!(next_mode(None), Some(LifecycleMode::OnBoot));
    }

    #[test]
    fn update_world_counts_only_real_changes() {
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("tiny-apk-world-{}", std::process::id()));
        let path = dir.join("world");
        let _ = fs::remove_dir_all(&dir);
        let pkgs = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        assert_eq!(update_world(&path, &pkgs(&["tree", "jq"]), true).unwrap(), 2);
        // Re-adding the same packages changes nothing.
        assert_eq!(update_world(&path, &pkgs(&["tree"]), true).unwrap(), 0);
        assert_eq!(update_world(&path, &pkgs(&["tree"]), false).unwrap(), 1);
        // Removing something that is not in the world reports zero.
        assert_eq!(update_world(&path, &pkgs(&["ghost"]), false).unwrap(), 0);
        let text = fs::read_to_string(Path::new(&path)).unwrap();
        assert_eq!(text, "jq\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
