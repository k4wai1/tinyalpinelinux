// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-apk` command line front-end.
//!
//! Subcommands:
//!
//! | Command      | Purpose                                                        |
//! |--------------|----------------------------------------------------------------|
//! | `update`     | Download and verify `APKINDEX.tar.gz` for every repository.     |
//! | `index`      | Inspect a local `APKINDEX.tar.gz` (optionally verify).           |
//! | `info`       | Show metadata and `.sqfs` size for a package.                    |
//! | `list`       | List installed packages (world + present layers), mode, mount.   |
//! | `add`        | Resolve packages and build one `<pkg>-<version>.sqfs` per package. |
//! | `del`        | Unmount safely, remove layer image and drop from `world`.        |
//! | `upgrade`    | Re-resolve the whole `world` and rebuild its layers.             |
//! | `search`     | Fuzzy package search over the cached indexes.                    |
//! | `mode`       | Assign `onboot`/`ondemand`/`ephemeral`/`offline` to packages.    |
//! | `onboot`     | List or mark packages available from boot.                       |
//! | `ondemand`   | Mount a package layer and keep it until explicitly released.     |
//! | `ephemeral`  | Mount, run and auto-unmount when the last user exits.            |
//! | `run`        | Mount ephemerally, run `<cmd>`, propagate exit code, unmount.    |
//! | `glibc`      | Run a binary inside the isolated `glibc-compat` capsule.         |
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

#[path = "../module/mod.rs"]
mod module;

use apk::container::{read_index_text, verify_index_signature, ApkContainer, SignatureStatus};
use apk::index::{parse_apkindex, DepName, Dependency, IndexEntry};
use apk::layer::{build_layer, cleanup_stale_staging, ensure_disk_staging, LayerBuildReport};
use apk::modes::{
    EphemeralPlan, FileRefStore, LifecycleMode, ModeTable, MountOps, ProcMounts, SharedSession,
};
use apk::resolver::{satisfies, RepoIndex, RepoPolicy, ResolveRequest, Resolver};
use apk::search;
use module::Class;
use std::collections::{BTreeMap, BTreeSet};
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
const DEFAULT_EXTENSIONS: &str = "/ext";
const GLIBC_CAPSULE: &str = "glibc-compat";
const GLIBC_CAPSULE_IMAGE: &str = "glibc-compat.sqfs";
const GLIBC_DEFAULT_MOUNT: &str = "/run/tinyapk/glibc/glibc-compat";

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
        "info" => cmd_info(&rest),
        "list" => cmd_list(&rest),
        "add" => cmd_add(&rest, false),
        "upgrade" => cmd_add(&rest, true),
        "del" | "delete" | "remove" => cmd_del(&rest),
        "search" => cmd_search(&rest),
        "mode" => cmd_mode(&rest),
        "onboot" => cmd_onboot(&rest),
        "ondemand" => cmd_lifecycle(&rest, LifecycleMode::OnDemand),
        "ephemeral" => cmd_lifecycle(&rest, LifecycleMode::Ephemeral),
        "run" => cmd_run(&rest),
        "glibc" => cmd_glibc(&rest),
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
         \x20 tiny-apk info <PAQUETE> [--cache DIR] [--keys DIR] [--root DIR] [--allow-edge] [--allow-unsigned]\n\
         \x20 tiny-apk list [--root DIR] [--cache DIR] [--state DIR]\n\
         \x20 tiny-apk add [--mode onboot|ondemand|ephemeral] [--root DIR] [--repo URL]...\n\
         \x20             [--cache DIR] [--keys DIR] [--arch A] [--stage DIR]\n\
         \x20             [--allow-edge] [--offline] [PAQUETE]...\n\
         \x20 tiny-apk upgrade [mismas opciones que add; usa world]\n\
         \x20 tiny-apk del [--force] [--root DIR] [--cache DIR] [--state DIR] PAQUETE...\n\
         \x20 tiny-apk search [--cache DIR] [--allow-unsigned] <consulta difusa>\n\
         \x20 tiny-apk mode set <onboot|ondemand|ephemeral|offline> PAQUETE...\n\
         \x20 tiny-apk mode list|remove PAQUETE\n\
         \x20 tiny-apk onboot [PAQUETE...]\n\
         \x20 tiny-apk ondemand PAQUETE [--image SQFS] [--mount DIR] [--state DIR] [--dry-run] [-- CMD...]\n\
         \x20 tiny-apk ephemeral PAQUETE [--image SQFS] [--mount DIR] [--state DIR] [--dry-run] [-- CMD...]\n\
         \x20 tiny-apk run PAQUETE [--image SQFS] [--mount DIR] [--state DIR] [--dry-run] -- CMD...\n\
         \x20 tiny-apk glibc [--extensions DIR] [--image SQFS] [--mount DIR] [--dry-run] [--] CMD...\n\
         \x20 tiny-apk offline [opciones de add] PAQUETE...\n\
         \x20 tiny-apk tui [--cache DIR] [--state DIR]\n\
         \n\
         Modos de ciclo de vida:\n\
         \x20 onboot     disponible desde el arranque, sin desmontaje automático\n\
         \x20 ondemand   se monta al usarlo y permanece montado hasta liberarlo\n\
         \x20 ephemeral  se monta, ejecuta y desmonta al salir del último usuario\n\
         \x20 offline    solo índice/firma locales, sin red (fail-closed)\n\
         \x20 glibc      cápsula aislada glibc-compat: usa su propio ld-linux y nunca\n\
         \x20            toca /lib/ld-musl-x86_64.so.1; solo se monta al invocarla\n\
         \n\
         Los paquetes nunca se extraen en /: se despliegan en un staging de disco y\n\
         cada paquete se empaqueta en <cache>/layers/<pkg>-<ver>.sqfs con\n\
         'mksquashfs -comp zstd'. 'info', 'list', 'run', 'ondemand', 'ephemeral'\n\
         y 'del' resuelven esa misma imagen (o la indicada con --image).\n\
         Al montar un paquete por su imagen, las imágenes de sus dependencias\n\
         resueltas se montan como lowerdirs de un OverlayFS de solo lectura; si\n\
         no hay índices cacheados el montaje usa solo la imagen indicada.\n\
         'del' rechaza paquetes montados o en uso por procesos activos. Sin\n\
         --force también rechaza paquetes con dependientes instalados; --force\n\
         omite únicamente esa comprobación de dependientes, nunca desmonta un\n\
         paquete en uso.\n\
         Refs de ondemand: cada ejecución adquiere y libera su propia referencia\n\
         al terminar; el montaje permanece hasta que 'del' lo desmonta cuando el\n\
         contador compartido (/run/tiny-apk) llega a cero."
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

fn cmd_info(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let Some(package) = opts.positionals.first() else {
        return Err("falta el nombre del paquete".into());
    };
    let indexes = load_indexes(&opts)?;
    let dependency = Dependency::parse(package)
        .ok_or_else(|| format!("nombre de paquete inválido: {package:?}"))?;
    validate_package_name(&package_name(package))?;
    let policy = if opts.allow_edge {
        RepoPolicy::AllowEdge
    } else {
        RepoPolicy::StableOnly
    };
    let resolver = Resolver::new(&indexes);
    let (repo_index, package_index) = resolver
        .best_candidate(&dependency, policy, &opts.arch)
        .ok_or_else(|| format!("paquete no encontrado en los índices cacheados: {package}"))?;
    let repo = &indexes[repo_index];
    let entry = &repo.packages[package_index];

    println!("nombre: {}", entry.name);
    println!("versión: {}", entry.version.as_str());
    println!("repo: {} ({})", repo.tag, repo.base_url);
    if !entry.description.is_empty() {
        println!("descripción: {}", entry.description);
    }
    println!("tamaño instalado: {} bytes", entry.installed_size);
    println!("tamaño .apk: {} bytes", entry.size);
    let dependencies = format_dependencies(&entry.depends);
    println!(
        "dependencias: {}",
        if dependencies.is_empty() {
            "ninguna".to_string()
        } else {
            dependencies.join(", ")
        }
    );
    let provides: Vec<String> = entry
        .provides
        .iter()
        .map(|provide| match &provide.version {
            Some(version) => format!("{}={}", format_dep_name(&provide.name), version.as_str()),
            None => format_dep_name(&provide.name),
        })
        .collect();
    println!(
        "provides: {}",
        if provides.is_empty() {
            "ninguno".to_string()
        } else {
            provides.join(", ")
        }
    );

    match info_image(&opts, &entry.name, entry.version.as_str()) {
        Some(path) => {
            let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            println!("imagen: {} ({} bytes)", path.display(), size);
        }
        None => println!("imagen: no construida"),
    }
    let table = ModeTable::load(&modes_path(&opts))?;
    println!("modo: {}", mode_label(table.get(&entry.name)));
    Ok(())
}

fn cmd_list(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let world_text = fs::read_to_string(opts.world_path()).unwrap_or_default();
    let layers = layer_names(&images_dir(&opts));
    let packages = installed_packages(&world_text, &layers);
    if packages.is_empty() {
        println!("no hay paquetes instalados (world vacío y sin capas)");
        return Ok(());
    }
    let table = ModeTable::load(&modes_path(&opts))?;
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    for row in list_entries(&opts, &world_text, &mounts, &table, &layers) {
        println!("{row}");
    }
    Ok(())
}

fn list_entries(
    opts: &Options,
    world_text: &str,
    mounts_text: &str,
    table: &ModeTable,
    layers: &[String],
) -> Vec<String> {
    installed_packages(world_text, layers)
        .into_iter()
        .map(|package| {
            let mounted = if is_image_mounted(mounts_text, &package) {
                "montado"
            } else {
                "no-montado"
            };
            format!(
                "{}\t{}\t{}\t{}",
                package,
                mode_label(table.get(&package)),
                mounted,
                if package_image_exists(opts, &package) {
                    "sqfs"
                } else {
                    "-"
                }
            )
        })
        .collect()
}

fn images_dir(opts: &Options) -> PathBuf {
    opts.cache.join("layers")
}

const IMAGE_MANIFEST: &str = "manifest.tsv";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ImageRecord {
    package: String,
    version: String,
    file: String,
}

fn validate_version_token(version: &str) -> Result<(), String> {
    if version.is_empty()
        || version.len() > 128
        || version.contains("..")
        || version.starts_with('.')
        || version
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '+' | '~' | '-')))
    {
        return Err(format!("versión de paquete inválida: {version:?}"));
    }
    Ok(())
}

fn image_file_name(package: &str, version: &str) -> Result<String, String> {
    validate_package_name(package)?;
    validate_version_token(version)?;
    Ok(format!("{package}-{version}.sqfs"))
}

fn image_stem_matches_package(stem: &str, package: &str) -> bool {
    if stem == package {
        return true;
    }
    // `<pkg>-<version>` is ambiguous when the package name itself ends in a
    // version-looking component (`foo-2-1.0-r0`). Prefer the longest base
    // name, i.e. split at the right-most `-` that starts a valid version
    // token, so `foo` never claims the image of `foo-2`.
    let mut base = None;
    for (index, _) in stem.match_indices('-') {
        let version = &stem[index + 1..];
        if version.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && validate_version_token(version).is_ok()
        {
            base = Some(&stem[..index]);
        }
    }
    base == Some(package)
}

fn manifest_path(dir: &Path) -> PathBuf {
    dir.join(IMAGE_MANIFEST)
}

fn read_image_manifest(dir: &Path) -> Vec<ImageRecord> {
    let Ok(text) = fs::read_to_string(manifest_path(dir)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|raw| {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let mut fields = line.split('\t');
            let package = fields.next()?.to_string();
            let version = fields.next()?.to_string();
            let file = fields.next()?.to_string();
            if validate_package_name(&package).is_err()
                || validate_version_token(&version).is_err()
                || file.is_empty()
                || file.contains('/')
                || file.contains('\\')
                || file == "."
                || file == ".."
            {
                return None;
            }
            Some(ImageRecord {
                package,
                version,
                file,
            })
        })
        .collect()
}

fn write_image_manifest(dir: &Path, records: &[ImageRecord]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(io_error)?;
    let mut sorted = records.to_vec();
    sorted.sort_by(|left, right| {
        left.package
            .cmp(&right.package)
            .then_with(|| left.version.cmp(&right.version))
    });
    let mut text = String::new();
    for record in sorted {
        text.push_str(&format!(
            "{}\t{}\t{}\n",
            record.package, record.version, record.file
        ));
    }
    let path = manifest_path(dir);
    let temp = dir.join(format!("{IMAGE_MANIFEST}.tmp"));
    fs::write(&temp, text).map_err(io_error)?;
    fs::rename(&temp, &path).map_err(io_error)
}

/// Publish a built package image in the manifest so `info`, `list`, `run`,
/// `ondemand`, `ephemeral` and `del` all resolve the same `<pkg>-<ver>.sqfs`.
fn publish_package_image(dir: &Path, package: &str, version: &str) -> Result<PathBuf, String> {
    let file = image_file_name(package, version)?;
    let mut records = read_image_manifest(dir);
    records.retain(|record| record.package != package);
    records.push(ImageRecord {
        package: package.to_string(),
        version: version.to_string(),
        file: file.clone(),
    });
    write_image_manifest(dir, &records)?;
    Ok(dir.join(file))
}

fn remove_package_image_records(dir: &Path, package: &str) -> Result<(), String> {
    if !manifest_path(dir).is_file() {
        return Ok(());
    }
    let mut records = read_image_manifest(dir);
    let before = records.len();
    records.retain(|record| record.package != package);
    if records.len() != before {
        write_image_manifest(dir, &records)?;
    }
    Ok(())
}

fn package_images_in(dir: &Path, package: &str) -> Vec<PathBuf> {
    let mut images: Vec<PathBuf> = read_image_manifest(dir)
        .into_iter()
        .filter(|record| record.package == package)
        .map(|record| dir.join(&record.file))
        .collect();
    images.push(dir.join(format!("{package}.sqfs")));
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("sqfs") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if image_stem_matches_package(stem, package) && !images.contains(&path) {
                images.push(path);
            }
        }
    }
    images.sort();
    images.dedup();
    images
}

fn package_images(opts: &Options, package: &str) -> Vec<PathBuf> {
    package_images_in(&images_dir(opts), package)
}

fn package_image_exists(opts: &Options, package: &str) -> bool {
    package_images(opts, package)
        .into_iter()
        .any(|path| path.is_file())
}

fn info_image(opts: &Options, package: &str, version: &str) -> Option<PathBuf> {
    let canonical = image_file_name(package, version)
        .ok()
        .map(|file| images_dir(opts).join(file));
    canonical
        .into_iter()
        .filter(|path| path.is_file())
        .chain(package_images(opts, package).into_iter())
        .find(|path| path.is_file())
}

/// Images for the transitive dependencies of `package`, best effort.
///
/// Uses the cached indexes next to `primary` (or [`DEFAULT_CACHE`]) and the
/// same resolver as `add`, so `so:`/`cmd:`/`pc:` providers are included. When
/// indexes are missing (or resolution fails) it returns an empty list and the
/// caller mounts only `primary`, which keeps the lifecycle commands usable
/// offline with an aggregated `--image`.
fn dependency_images_for(package: &str, primary: &Path) -> Vec<PathBuf> {
    let base_name = package_name(package);
    if base_name == GLIBC_CAPSULE {
        return Vec::new();
    }
    let cache = primary
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CACHE));
    let args = vec![
        "--cache".to_string(),
        cache.display().to_string(),
        "--allow-unsigned".to_string(),
    ];
    let Ok(opts) = Options::parse(&args) else {
        return Vec::new();
    };
    let Ok(indexes) = load_indexes(&opts) else {
        return Vec::new();
    };
    let Some(dependency) = Dependency::parse(package) else {
        return Vec::new();
    };
    let request = ResolveRequest {
        world: vec![dependency],
        arch: opts.arch.clone(),
        policy: RepoPolicy::AllowEdge,
    };
    let resolver = Resolver::new(&indexes);
    let Ok(resolved) = resolver.resolve(&request) else {
        return Vec::new();
    };
    let mut images: Vec<PathBuf> = resolved
        .packages
        .iter()
        .filter(|resolved| resolved.entry.name != base_name)
        .filter_map(|resolved| {
            info_image(&opts, &resolved.entry.name, resolved.entry.version.as_str())
        })
        .filter(|path| path.is_file() && path != primary)
        .collect();
    images.sort();
    images.dedup();
    images
}

fn default_package_image(cache: &Path, package: &str) -> PathBuf {
    let dir = cache.join("layers");
    package_images_in(&dir, package)
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| dir.join(format!("{package}.sqfs")))
}

fn layer_names(dir: &Path) -> Vec<String> {
    let manifest = read_image_manifest(dir);
    let manifest_files: BTreeSet<String> =
        manifest.iter().map(|record| record.file.clone()).collect();
    let mut names: BTreeSet<String> = manifest
        .into_iter()
        .filter(|record| dir.join(&record.file).is_file())
        .map(|record| record.package)
        .collect();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("sqfs") {
                continue;
            }
            let Some(file) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if manifest_files.contains(file) {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                if validate_package_name(stem).is_ok() {
                    names.insert(stem.to_string());
                }
            }
        }
    }
    names.into_iter().collect()
}

fn installed_packages(world_text: &str, layers: &[String]) -> Vec<String> {
    let mut packages: BTreeSet<String> = world_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let dependency = Dependency::parse(line)?;
            // `!pkg` is a conflict pin, not an installed package.
            (!dependency.conflict).then(|| dependency.name.bare().to_string())
        })
        .collect();
    for layer in layers {
        packages.insert(layer.clone());
    }
    packages.into_iter().collect()
}

fn package_name(token: &str) -> String {
    token
        .trim_start_matches('!')
        .split(|c: char| matches!(c, '=' | '<' | '>' | '~'))
        .next()
        .unwrap_or(token)
        .to_string()
}

fn format_dep_name(name: &DepName) -> String {
    match name {
        DepName::Package(value) => value.clone(),
        DepName::Soname(value) => format!("so:{value}"),
        DepName::Command(value) => format!("cmd:{value}"),
        DepName::PkgConfig(value) => format!("pc:{value}"),
        DepName::Path(value) => value.clone(),
    }
}

fn format_dependencies(dependencies: &[Dependency]) -> Vec<String> {
    dependencies
        .iter()
        .map(|dependency| {
            let mut text = String::new();
            if dependency.conflict {
                text.push('!');
            }
            text.push_str(&format_dep_name(&dependency.name));
            if let Some(op) = dependency.op {
                text.push_str(&op.to_string());
                if let Some(checksum) = &dependency.checksum {
                    text.push_str(checksum);
                } else if let Some(version) = &dependency.version {
                    text.push_str(version.as_str());
                }
            }
            for alternative in &dependency.or {
                text.push(',');
                if alternative.conflict {
                    text.push('!');
                }
                text.push_str(&format_dep_name(&alternative.name));
                if let Some(op) = alternative.op {
                    text.push_str(&op.to_string());
                    if let Some(version) = &alternative.version {
                        text.push_str(version.as_str());
                    }
                }
            }
            text
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MountRecord {
    source: String,
    mountpoint: String,
    fstype: String,
}

fn parse_mounts(text: &str) -> Vec<MountRecord> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let source = fields.next()?;
            let mountpoint = fields.next()?;
            let fstype = fields.next()?;
            Some(MountRecord {
                source: source.to_string(),
                mountpoint: mountpoint.to_string(),
                fstype: fstype.to_string(),
            })
        })
        .collect()
}

fn trim_sqfs(name: &str) -> &str {
    name.strip_suffix(".sqfs").unwrap_or(name)
}

fn mount_matches_package(record: &MountRecord, package: &str) -> bool {
    // SquashFS loop mounts (legacy single-image mode) and the OverlayFS merged
    // view (package + dependency lowerdirs) both belong to the package.
    if record.fstype != "squashfs" && record.fstype != "overlay" {
        return false;
    }
    let source_name = record
        .source
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(&record.source);
    let mount_name = record
        .mountpoint
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(&record.mountpoint);
    let source_stem = trim_sqfs(source_name);
    let mount_stem = trim_sqfs(mount_name).trim_end_matches(".lower");
    let mount_stem = mount_stem
        .rsplit_once(".lower-")
        .map(|(head, _)| head)
        .unwrap_or(mount_stem);
    image_stem_matches_package(source_stem, package)
        || image_stem_matches_package(mount_stem, package)
}

/// Mountpoint holding `image` as a loop-backed lowerdir, if any. Reads the
/// kernel's `/sys/block/loop*/loop/backing_file` and `/proc/mounts`, so a
/// shared dependency image is never deleted while another package uses it.
fn loop_backing_mount(image: &Path) -> Option<String> {
    let target = fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
    let entries = fs::read_dir("/sys/block").ok()?;
    let mut loops: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("loop") {
            continue;
        }
        let Ok(backing) = fs::read_to_string(format!("/sys/block/{name}/loop/backing_file")) else {
            continue;
        };
        let backing = Path::new(backing.trim());
        let backing = fs::canonicalize(backing).unwrap_or_else(|_| backing.to_path_buf());
        if backing == target {
            loops.push(name);
        }
    }
    if loops.is_empty() {
        return None;
    }
    // Only a real mount blocks deletion: an attached-but-unmounted loop keeps
    // the inode alive by itself and is not in use.
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    for record in parse_mounts(&mounts) {
        let source = record
            .source
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(&record.source)
            .to_string();
        if loops.iter().any(|name| name == &source) {
            return Some(record.mountpoint);
        }
    }
    None
}

fn mounted_package_points(mounts_text: &str, package: &str) -> Vec<String> {
    let mut points: Vec<String> = parse_mounts(mounts_text)
        .into_iter()
        .filter(|record| mount_matches_package(record, package))
        .map(|record| record.mountpoint)
        .collect();
    // The OverlayFS merged view must be unmounted before its loop-backed
    // lowerdirs, so sort the merged mountpoint first and the `.lower*`
    // siblings after it, deepest path last.
    points.sort_by(|a, b| {
        let key = |p: &String| (p.contains(".lower"), p.matches('/').count(), p.clone());
        key(a).cmp(&key(b))
    });
    points.dedup();
    points
}

fn is_image_mounted(mounts_text: &str, package: &str) -> bool {
    parse_mounts(mounts_text)
        .iter()
        .any(|record| mount_matches_package(record, package))
}

fn path_under_mount(candidate: &str, mountpoint: &str) -> bool {
    let mountpoint = mountpoint.trim_end_matches('/');
    candidate == mountpoint
        || candidate
            .strip_prefix(mountpoint)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn proc_uses_mountpoint(proc_root: &Path, mountpoint: &Path) -> bool {
    let needle = mountpoint.to_string_lossy().to_string();
    let Ok(entries) = fs::read_dir(proc_root) else {
        return false;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let Some(pid) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !pid.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let base = entry.path();
        for link in ["cwd", "exe", "root"] {
            if let Ok(target) = fs::read_link(base.join(link)) {
                if path_under_mount(&target.to_string_lossy(), &needle) {
                    return true;
                }
            }
        }
        let fd_dir = base.join("fd");
        if let Ok(fds) = fs::read_dir(fd_dir) {
            for fd in fds.filter_map(|fd| fd.ok()) {
                if let Ok(target) = fs::read_link(fd.path()) {
                    if path_under_mount(&target.to_string_lossy(), &needle) {
                        return true;
                    }
                }
            }
        }
        if let Ok(maps) = fs::read_to_string(base.join("maps")) {
            for line in maps.lines() {
                if let Some(path) = line.split_whitespace().last() {
                    if path_under_mount(path, &needle) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Load the on-demand kernel modules a program needs, through
/// `tiny-mod-trigger` (which runs `modprobe-ta` and honours the exclusions).
/// Best effort: a missing trigger, an excluded module or a module absent from
/// the bundle never blocks the program. `TINYAPK_NO_MOD_TRIGGER=1` disables it.
fn trigger_modules_for_program(program: &str) {
    if std::env::var("TINYAPK_NO_MOD_TRIGGER").as_deref() == Ok("1") {
        return;
    }
    let Some(class) = module::class_for_program_file(program) else {
        return;
    };
    run_module_trigger(class);
}

fn trigger_modules_for_packages(packages: &[String]) {
    if std::env::var("TINYAPK_NO_MOD_TRIGGER").as_deref() == Ok("1") {
        return;
    }
    let mut classes: Vec<Class> = Vec::new();
    for package in packages {
        if let Some(class) = Class::for_package(package) {
            if !classes.contains(&class) {
                classes.push(class);
            }
        }
    }
    for class in classes {
        run_module_trigger(class);
    }
}

fn run_module_trigger(class: Class) {
    match Command::new("tiny-mod-trigger")
        .args(["trigger", class.as_str()])
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!(
            "tiny-apk: tiny-mod-trigger {} terminó con {status} (no bloquea)",
            class.as_str()
        ),
        Err(error) => eprintln!(
            "tiny-apk: no se pudo ejecutar tiny-mod-trigger para {}: {error}",
            class.as_str()
        ),
    }
}

fn cmd_add(args: &[String], upgrade: bool) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let repos = opts.repositories();
    if repos.is_empty() {
        return Err("no hay repositorios (usa --repo o /etc/apk/repositories)".into());
    }
    ensure_disk_staging(&opts.stage).map_err(|e| e.to_string())?;
    fs::create_dir_all(&opts.stage).map_err(io_error)?;
    let _ = cleanup_stale_staging(&opts.stage);
    let layers_dir = images_dir(&opts);
    fs::create_dir_all(&layers_dir).map_err(io_error)?;

    let repo_indexes = load_indexes(&opts)?;

    let world_text = fs::read_to_string(opts.world_path()).unwrap_or_default();
    let mut requested: Vec<Dependency> = parse_world_entries(&world_text)?
        .into_iter()
        .map(|(_, _, dependency)| dependency)
        .collect();
    for token in &opts.positionals {
        let token = token.trim();
        let dependency =
            Dependency::parse(token).ok_or_else(|| format!("paquete inválido: {token:?}"))?;
        validate_package_name(&package_name(token))?;
        requested.push(dependency);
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

    let mut verified = Vec::with_capacity(resolved.packages.len());
    for package in &resolved.packages {
        let name = package.entry.name.clone();
        let version = package.entry.version.as_str().to_string();
        validate_package_name(&name)?;
        validate_version_token(&version)?;
        let tag = &package.repo_tag;
        let file_name = format!("{name}-{version}.apk");
        let dest = opts.cache.join(tag).join(&file_name);
        // A cached file is trusted only when its size matches the index
        // (`S:`), so an interrupted download (0-byte or truncated) is fetched
        // again instead of failing later with "failed to fill whole buffer".
        let cached_ok = dest.is_file()
            && (package.entry.size == 0
                || fs::metadata(&dest).map(|meta| meta.len()).ok() == Some(package.entry.size));
        if !cached_ok {
            if opts.offline {
                let reason = if dest.is_file() {
                    "está truncado"
                } else {
                    "falta"
                };
                return Err(format!(
                    "modo offline: {reason} {} en la caché local; no se descarga",
                    dest.display()
                ));
            }
            download(&package.download_url, &dest)?;
        }
        let container = ApkContainer::open(&dest).map_err(|e| e.to_string())?;
        match container
            .verify_signature(&opts.keys)
            .map_err(|e| e.to_string())?
        {
            SignatureStatus::Verified => {}
            SignatureStatus::Missing => {
                if opts.require_signature {
                    return Err(format!("{name} no está firmado"));
                }
            }
            SignatureStatus::KeyMissing(key) => {
                return Err(format!("falta la clave {key} para {name}"));
            }
        }
        if container.control_checksum != package.entry.checksum {
            return Err(format!(
                "checksum del control no coincide con el índice para {name}"
            ));
        }
        if container.datahash_matches == Some(false) {
            return Err(format!("datahash no coincide para {name}"));
        }
        verified.push((name, version, container));
    }

    // Build every image first. New files are removed if any build fails, so
    // an interrupted `add` does not leave half-installed images behind; the
    // manifest, world and modes are only updated after all builds succeed.
    let mut built: Vec<(String, String, PathBuf, bool, LayerBuildReport)> = Vec::new();
    let build_result: Result<(), String> = (|| {
        for (name, version, container) in verified {
            let file = image_file_name(&name, &version)?;
            let image = layers_dir.join(&file);
            let pre_existing = image.is_file();
            let package_stage = opts.stage.join(format!("{name}-{version}"));
            let _ = fs::remove_dir_all(&package_stage);
            let result = build_layer(
                std::slice::from_ref(&container),
                &package_stage,
                &image,
                &format!("{name}-{version}"),
                opts.priority,
            );
            let _ = fs::remove_dir_all(&package_stage);
            let report = result.map_err(|e| e.to_string())?;
            built.push((name, version, image, pre_existing, report));
        }
        Ok(())
    })();
    if let Err(error) = build_result {
        for (_, _, image, pre_existing, _) in built.iter().rev() {
            if !pre_existing {
                let _ = fs::remove_file(image);
            }
        }
        return Err(format!(
            "{error} (se deshicieron las imágenes nuevas de esta invocación)"
        ));
    }

    for (name, version, image, _, report) in built {
        publish_package_image(&layers_dir, &name, &version)?;
        for stale in package_images(&opts, &name) {
            if stale == image || !stale.is_file() {
                continue;
            }
            // Keep an old image that another package still loop-mounts.
            if let Some(holder) = loop_backing_mount(&stale) {
                eprintln!(
                    "tiny-apk: se conserva {} (versión anterior aún montada en {holder})",
                    stale.display()
                );
                continue;
            }
            let _ = fs::remove_file(&stale);
        }
        println!(
            "imagen '{name}-{version}': paquete {}, {} ficheros, {} bytes, imagen {} ({} bytes)",
            report.stage.packages,
            report.stage.files,
            report.stage.bytes,
            report.image.display(),
            report.image_size
        );
        if !report.stage.skipped_special.is_empty() {
            println!(
                "avisos: {} nodos especiales omitidos para {name}",
                report.stage.skipped_special.len()
            );
        }
    }

    if !upgrade || !opts.positionals.is_empty() {
        update_world(&opts.world_path(), &opts.positionals, true)?;
    }
    if !upgrade || opts.mode.is_some() {
        let mode = opts.mode.unwrap_or(LifecycleMode::OnBoot);
        if !opts.positionals.is_empty() {
            let path = modes_path(&opts);
            let mut table = ModeTable::load(&path)?;
            for token in &opts.positionals {
                table.set(&package_name(token), mode);
            }
            table.save(&path)?;
            println!(
                "modo {mode} asignado a {} paquete(s)",
                opts.positionals.len()
            );
        }
    }
    if !upgrade {
        trigger_modules_for_packages(&opts.positionals);
    }
    Ok(())
}

fn cmd_del(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    if opts.positionals.is_empty() {
        return Err("indica al menos un paquete a eliminar".into());
    }
    let mut targets: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for token in &opts.positionals {
        let package = package_name(token);
        validate_package_name(&package)?;
        if seen.insert(package.clone()) {
            targets.push(package);
        }
    }

    let world_text = fs::read_to_string(opts.world_path()).unwrap_or_default();
    parse_world_entries(&world_text)?;
    if !opts.force {
        let indexes = match load_indexes(&opts) {
            Ok(indexes) => indexes,
            Err(error) => {
                return Err(format!(
                    "{error}; no se pueden comprobar dependientes inversos \
                     (usa --force para omitir esa comprobación)"
                ));
            }
        };
        let layers = layer_names(&images_dir(&opts));
        let installed = installed_packages(&world_text, &layers);
        let dependents = reverse_dependents(&targets, &installed, &indexes, &opts.arch);
        if let Some((dependent, target)) = dependents.first() {
            return Err(format!(
                "no se puede eliminar {target}: {dependent} depende de {target} \
                 (usa --force para omitir la comprobación de dependientes; \
                 --force no desmonta paquetes en uso)"
            ));
        }
    }

    let mounts_text = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let refs = FileRefStore::new(DEFAULT_REFS);
    let modes_file = modes_path(&opts);
    let mut table = ModeTable::load(&modes_file)?;
    let layers_dir = images_dir(&opts);
    let mut mode_changed = false;
    let mut unmounted = 0usize;
    let mut removed_images = 0usize;

    for package in &targets {
        let points = mounted_package_points(&mounts_text, package);
        for point in &points {
            // Check references/processes and unmount under the same flock used
            // by `run`, then reset the counter to zero atomically.
            unmount_under_lock(
                &refs,
                package,
                point,
                || {
                    if proc_uses_mountpoint(Path::new("/proc"), Path::new(point)) {
                        Err(format!(
                            "{package} en uso por procesos activos en {point}; \
                             ciérralos antes de eliminar"
                        ))
                    } else {
                        Ok(())
                    }
                },
                || run_argv(&["umount".to_string(), point.clone()]),
            )?;
            println!("desmontado: {point}");
            unmounted += 1;
        }
        for image in package_images(&opts, package) {
            if image.is_file() {
                // An image can be loop-mounted as a lowerdir by another
                // package's overlay view; never delete it underneath that.
                if let Some(holder) = loop_backing_mount(&image) {
                    return Err(format!(
                        "no se puede eliminar {}: está montada como lowerdir en {holder}; \
                         desmóntala antes de eliminar el paquete",
                        image.display()
                    ));
                }
                fs::remove_file(&image)
                    .map_err(|error| format!("no se pudo eliminar {}: {error}", image.display()))?;
                println!("imagen eliminada: {}", image.display());
                removed_images += 1;
            }
        }
        remove_package_image_records(&layers_dir, package)?;
        if table.remove(package).is_some() {
            mode_changed = true;
        }
    }
    if mode_changed {
        table.save(&modes_file)?;
    }

    let removed = update_world(&opts.world_path(), &targets, false)?;
    if removed == 0 && unmounted == 0 && removed_images == 0 {
        println!("no había nada que eliminar");
        return Ok(());
    }
    println!(
        "eliminado: {removed} entrada(s) de world, {unmounted} montaje(s), \
         {removed_images} imagen(es)"
    );
    Ok(())
}

fn unmount_under_lock(
    refs: &FileRefStore,
    package: &str,
    mountpoint: &str,
    check_uses: impl FnOnce() -> Result<(), String>,
    unmount: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    refs.with_lock(mountpoint, |count| {
        if count > 0 {
            return Err(format!(
                "{package} en uso: {count} referencia(s) activas en {mountpoint}; \
                 espera a que terminen antes de eliminar"
            ));
        }
        check_uses()?;
        unmount()?;
        Ok((0, ()))
    })
}

fn parse_world_entries(text: &str) -> Result<Vec<(usize, String, Dependency)>, String> {
    let mut entries = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let dependency = Dependency::parse(line)
            .ok_or_else(|| format!("world inválida en línea {}: {line:?}", index + 1))?;
        valid_world_name(&dependency.name.bare()).map_err(|error| {
            format!("world inválida en línea {}: {line:?} ({error})", index + 1)
        })?;
        entries.push((index + 1, line.to_string(), dependency));
    }
    Ok(entries)
}

/// A world/package token must be a plausible package name: non-empty and only
/// `[A-Za-z0-9._+:@-]`. `not a dep` parses as a name with spaces, which no
/// real APKINDEX entry can match, so it is rejected.
fn valid_world_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | ':' | '@'))
    {
        return Err(format!("nombre de paquete {name:?}"));
    }
    Ok(())
}

/// Find installed packages that would lose a dependency if `targets` are
/// removed.
///
/// Matching reuses [`satisfies`], so `so:`/`cmd:`/`pc:`/path namespaces,
/// virtual `provides`, version constraints and OR alternatives are handled by
/// exactly the same code as the solver. A dependency only counts when **no
/// remaining installed package** still satisfies it, so removing one of two
/// alternative providers is allowed.
fn reverse_dependents(
    targets: &[String],
    installed: &[String],
    indexes: &[RepoIndex],
    arch: &str,
) -> Vec<(String, String)> {
    let resolver = Resolver::new(indexes);
    let entry_for = |name: &str| -> Option<(String, IndexEntry)> {
        let dependency = Dependency::parse(name)?;
        let (repo_index, package_index) =
            resolver.best_candidate(&dependency, RepoPolicy::AllowEdge, arch)?;
        Some((
            name.to_string(),
            indexes[repo_index].packages[package_index].clone(),
        ))
    };

    let mut installed_entries: BTreeMap<String, IndexEntry> = BTreeMap::new();
    for name in installed {
        if let Some((name, entry)) = entry_for(name) {
            installed_entries.insert(name, entry);
        }
    }

    let mut removed: Vec<(String, IndexEntry)> = Vec::new();
    for target in targets {
        if let Some((name, entry)) = entry_for(target) {
            removed.push((name, entry));
        }
    }

    let mut dependents = Vec::new();
    for (name, entry) in &installed_entries {
        if targets.iter().any(|target| target == name) {
            continue;
        }
        for dependency in &entry.depends {
            if dependency.conflict {
                continue;
            }
            let hit = removed
                .iter()
                .find(|(_, removed_entry)| satisfies(dependency, removed_entry))
                .map(|(target, _)| target.clone())
                .or_else(|| {
                    dependency.alternatives().find_map(|alternative| {
                        let bare = alternative.name.bare();
                        targets
                            .iter()
                            .find(|target| target.as_str() == bare)
                            .cloned()
                    })
                });
            let Some(target) = hit else {
                continue;
            };
            let still_satisfied = installed_entries
                .iter()
                .filter(|(other, _)| {
                    *other != name && !targets.iter().any(|target| target == *other)
                })
                .any(|(_, candidate)| satisfies(dependency, candidate));
            if !still_satisfied {
                dependents.push((entry.name.clone(), target));
            }
        }
    }
    dependents.sort();
    dependents.dedup();
    dependents
}

fn validate_package_name(package: &str) -> Result<(), String> {
    if package.is_empty()
        || package.len() > 64
        || package == "."
        || package == ".."
        || package.contains("..")
        || package
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '+' | '-')))
    {
        return Err(format!("nombre de paquete inválido: {package:?}"));
    }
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
    let entries: Vec<IndexEntry> = indexes.into_iter().flat_map(|repo| repo.packages).collect();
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
                .ok_or_else(|| {
                    "modo inválido (usa onboot|ondemand|ephemeral|offline)".to_string()
                })?;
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
    println!("{} paquete(s) marcados como onboot", opts.positionals.len());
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

fn ensure_mountpoint(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::Component;
    if path.as_os_str().is_empty() {
        return Err("punto de montaje vacío".into());
    }
    let mut current = if path.is_absolute() {
        PathBuf::from("/")
    } else {
        PathBuf::from(".")
    };
    let mut missing: Vec<PathBuf> = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => continue,
            Component::ParentDir => {
                return Err(format!(
                    "punto de montaje inválido (contiene '..'): {}",
                    path.display()
                ));
            }
            Component::Normal(part) => {
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(format!(
                                "punto de montaje con symlink rechazado: {}",
                                current.display()
                            ));
                        }
                        if !meta.is_dir() {
                            return Err(format!(
                                "punto de montaje no es un directorio: {}",
                                current.display()
                            ));
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        missing.push(current.clone());
                    }
                    Err(error) => {
                        return Err(format!(
                            "no se pudo inspeccionar {}: {error}",
                            current.display()
                        ));
                    }
                }
            }
            _ => {
                return Err(format!("punto de montaje inválido: {}", path.display()));
            }
        }
    }
    for directory in missing {
        match fs::DirBuilder::new().mode(0o755).create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&directory)
                    .map_err(|err| format!("{}: {err}", directory.display()))?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(format!(
                        "punto de montaje inválido: {}",
                        directory.display()
                    ));
                }
            }
            Err(error) => {
                return Err(format!(
                    "no se pudo crear el punto de montaje {}: {error}",
                    directory.display()
                ));
            }
        }
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("{}: {error}", directory.display()))?;
    }
    Ok(())
}

struct SystemMountOps;

impl MountOps for SystemMountOps {
    fn mount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
        for (image, mountpoint) in plan.lower_mounts() {
            ensure_mountpoint(&mountpoint)?;
            run_argv(&EphemeralPlan::lower_mount_argv(&image, &mountpoint))?;
        }
        ensure_mountpoint(&plan.mountpoint)?;
        run_argv(&plan.mount_argv())
    }

    fn unmount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
        run_argv(&plan.umount_argv())?;
        for argv in plan.lower_umount_argv() {
            let _ = run_argv(&argv);
            if let Some(mountpoint) = argv.last() {
                let _ = fs::remove_dir(mountpoint);
            }
        }
        Ok(())
    }

    fn run(&mut self, plan: &EphemeralPlan) -> Result<i32, String> {
        let argv = plan.run_argv();
        let (program, args) = argv
            .split_first()
            .ok_or_else(|| "orden vacía".to_string())?;
        let mut command = Command::new(program);
        command.args(args);
        // Libraries shipped by the package and its dependency lowerdirs live
        // under the mountpoint, but the musl loader only searches /lib and
        // /usr/lib of the real root. Expose the merged tree to it.
        if let Some(value) = merged_library_path(
            &plan.mountpoint,
            std::env::var("LD_LIBRARY_PATH").ok().as_deref(),
            |path| path.is_dir(),
        ) {
            command.env("LD_LIBRARY_PATH", value);
        }
        let status = command
            .status()
            .map_err(|error| format!("{program}: {error}"))?;
        Ok(status.code().unwrap_or(1))
    }
}

/// `LD_LIBRARY_PATH` value that makes the merged mountpoint visible to the
/// musl loader: `<mount>/usr/lib:<mount>/lib` (only existing dirs) prepended to
/// any previous value. `None` when neither directory exists.
fn merged_library_path(
    mountpoint: &Path,
    previous: Option<&str>,
    is_dir: impl Fn(&Path) -> bool,
) -> Option<String> {
    let joined = [mountpoint.join("usr/lib"), mountpoint.join("lib")]
        .into_iter()
        .filter(|path| is_dir(path))
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(":");
    if joined.is_empty() {
        return None;
    }
    match previous {
        Some(previous) if !previous.is_empty() => Some(format!("{joined}:{previous}")),
        _ => Some(joined),
    }
}

fn run_argv(argv: &[String]) -> Result<(), String> {
    let (program, args) = argv.split_first().ok_or_else(|| "argv vacío".to_string())?;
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
        "mode={} package={} image={} lowerdirs={} mount={} cmd={:?}",
        plan.mode,
        plan.package,
        plan.image.display(),
        plan.lower_images.len(),
        plan.mountpoint.display(),
        plan.command
    )
}

fn print_plan_commands(plan: &EphemeralPlan) {
    for (image, mountpoint) in plan.lower_mounts() {
        println!(
            "$ {}",
            EphemeralPlan::lower_mount_argv(&image, &mountpoint).join(" ")
        );
    }
    println!("$ {}", plan.mount_argv().join(" "));
    println!("$ {}", plan.run_argv().join(" "));
    println!("$ {}", plan.umount_argv().join(" "));
    for argv in plan.lower_umount_argv() {
        println!("$ {}", argv.join(" "));
    }
}

fn cmd_lifecycle(args: &[String], mode: LifecycleMode) -> Result<(), String> {
    let parsed = parse_lifecycle_args(args, Path::new(DEFAULT_STATE))?;
    validate_package_name(&parsed.package)?;
    let image = parsed
        .image
        .unwrap_or_else(|| default_package_image(Path::new(DEFAULT_CACHE), &parsed.package));
    let mountpoint = parsed.mount.unwrap_or_else(|| {
        Path::new("/run/tinyapk")
            .join(mode.as_str())
            .join(&parsed.package)
    });
    let lower_images = dependency_images_for(&parsed.package, &image);
    let plan = EphemeralPlan {
        package: parsed.package.clone(),
        mode,
        image,
        mountpoint,
        command: parsed.command,
        lower_images,
    };

    if parsed.dry_run {
        println!("{}", describe_plan(&plan));
        print_plan_commands(&plan);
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

#[derive(Debug, PartialEq, Eq)]
struct RunArgs {
    package: String,
    image: Option<PathBuf>,
    mount: Option<PathBuf>,
    state: PathBuf,
    extensions: Option<PathBuf>,
    dry_run: bool,
    command: Vec<String>,
}

fn parse_run_args(args: &[String], default_state: &Path) -> Result<RunArgs, String> {
    let mut package: Option<String> = None;
    let mut image = None;
    let mut mount = None;
    let mut state = default_state.to_path_buf();
    let mut extensions = None;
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
            "--extensions" => {
                index += 1;
                extensions =
                    Some(PathBuf::from(args.get(index).ok_or_else(|| {
                        "--extensions requiere una ruta".to_string()
                    })?));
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
        return Err("falta el comando: usa 'tiny-apk run PAQUETE -- CMD...'".into());
    }
    Ok(RunArgs {
        package,
        image,
        mount,
        state,
        extensions,
        dry_run,
        command,
    })
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let parsed = parse_run_args(args, Path::new(DEFAULT_STATE))?;
    validate_package_name(&parsed.package)?;
    if parsed.package == GLIBC_CAPSULE {
        let extensions = parsed
            .extensions
            .unwrap_or_else(|| PathBuf::from(DEFAULT_EXTENSIONS));
        let image = parsed
            .image
            .unwrap_or_else(|| extensions.join(GLIBC_CAPSULE_IMAGE));
        let mountpoint = parsed
            .mount
            .unwrap_or_else(|| PathBuf::from(GLIBC_DEFAULT_MOUNT));
        return run_glibc(image, mountpoint, parsed.dry_run, &parsed.command);
    }
    let _ = &parsed.state;
    let _ = &parsed.extensions;
    let image = parsed
        .image
        .unwrap_or_else(|| default_package_image(Path::new(DEFAULT_CACHE), &parsed.package));
    let mountpoint = parsed
        .mount
        .unwrap_or_else(|| Path::new("/run/tinyapk/ephemeral").join(&parsed.package));
    let lower_images = dependency_images_for(&parsed.package, &image);
    let plan = EphemeralPlan {
        package: parsed.package,
        mode: LifecycleMode::Ephemeral,
        image,
        mountpoint,
        command: parsed.command,
        lower_images,
    };

    if parsed.dry_run {
        println!("{}", describe_plan(&plan));
        print_plan_commands(&plan);
        return Ok(());
    }
    if !plan.image.is_file() {
        return Err(format!(
            "falta la imagen SquashFS {} (construye la capa con 'tiny-apk add')",
            plan.image.display()
        ));
    }

    let mut ops = SystemMountOps;
    let probe = ProcMounts;
    let mut session = SharedSession::new(DEFAULT_REFS);
    // Load the on-demand modules before the program starts, not after it ends.
    trigger_modules_for_program(&plan.command[0]);
    let outcome = session.run(&mut ops, &probe, &plan)?;
    let code = propagated_exit_code(outcome.exit_code);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct GlibcArgs {
    image: Option<PathBuf>,
    mount: Option<PathBuf>,
    extensions: Option<PathBuf>,
    dry_run: bool,
    command: Vec<String>,
}

fn parse_glibc_args(args: &[String]) -> Result<GlibcArgs, String> {
    let mut image = None;
    let mut mount = None;
    let mut extensions = None;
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
            "--extensions" => {
                index += 1;
                extensions =
                    Some(PathBuf::from(args.get(index).ok_or_else(|| {
                        "--extensions requiere una ruta".to_string()
                    })?));
            }
            "--dry-run" => dry_run = true,
            other if other.starts_with("--") => {
                return Err(format!("opción desconocida: {other}"));
            }
            other => {
                // Without `--`, the first non-option starts the command; the
                // remaining arguments belong to it verbatim.
                command.push(other.to_string());
                command.extend(args[index + 1..].iter().cloned());
                index = args.len();
                continue;
            }
        }
        index += 1;
    }
    if command.is_empty() {
        return Err("falta el comando: usa 'tiny-apk glibc [--] CMD...'".into());
    }
    Ok(GlibcArgs {
        image,
        mount,
        extensions,
        dry_run,
        command,
    })
}

/// Build the argv that runs `command` against the capsule's own loader.
///
/// `mount_root` is the directory where `glibc-compat.sqfs` is mounted, so the
/// loader and its libraries are always taken from inside the capsule. The
/// system musl loader (`/lib/ld-musl-x86_64.so.1`) is never referenced.
fn glibc_exec_argv(mount_root: &Path, command: &[String]) -> Vec<String> {
    let libdir = mount_root.join("opt/glibc/lib");
    let usrlib = mount_root.join("opt/glibc/usr/lib");
    let loader = libdir.join("ld-linux-x86-64.so.2");
    let mut argv = vec![
        loader.display().to_string(),
        "--library-path".to_string(),
        format!("{}:{}", libdir.display(), usrlib.display()),
    ];
    argv.extend(command.iter().cloned());
    argv
}

fn cmd_glibc(args: &[String]) -> Result<(), String> {
    let parsed = parse_glibc_args(args)?;
    let extensions = parsed
        .extensions
        .unwrap_or_else(|| PathBuf::from(DEFAULT_EXTENSIONS));
    let image = parsed
        .image
        .unwrap_or_else(|| extensions.join(GLIBC_CAPSULE_IMAGE));
    let mountpoint = parsed
        .mount
        .unwrap_or_else(|| PathBuf::from(GLIBC_DEFAULT_MOUNT));
    run_glibc(image, mountpoint, parsed.dry_run, &parsed.command)
}

fn run_glibc(
    image: PathBuf,
    mountpoint: PathBuf,
    dry_run: bool,
    command: &[String],
) -> Result<(), String> {
    let plan = EphemeralPlan {
        package: GLIBC_CAPSULE.to_string(),
        mode: LifecycleMode::Ephemeral,
        image,
        mountpoint: mountpoint.clone(),
        command: glibc_exec_argv(&mountpoint, command),
        lower_images: Vec::new(),
    };

    if dry_run {
        println!("{}", describe_plan(&plan));
        print_plan_commands(&plan);
        return Ok(());
    }
    if !plan.image.is_file() {
        return Err(format!(
            "falta la cápsula glibc {}; se monta solo al invocar 'tiny-apk glibc'",
            plan.image.display()
        ));
    }

    let mut ops = SystemMountOps;
    let probe = ProcMounts;
    let mut session = SharedSession::new(DEFAULT_REFS);
    let outcome = session.run(&mut ops, &probe, &plan)?;
    let code = propagated_exit_code(outcome.exit_code);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn propagated_exit_code(exit_code: i32) -> i32 {
    match exit_code {
        0 => 0,
        code @ 1..=255 => code,
        _ => 1,
    }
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
        self.selected_index()
            .and_then(|index| self.entries.get(index))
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
                self.filter
                    .handle(KeyEvent::new(KeyCode::Char(ch), key.modifiers));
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
                    .border_style(
                        ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray),
                    ),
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
    let entries: Vec<IndexEntry> = indexes.into_iter().flat_map(|repo| repo.packages).collect();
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
    let original = fs::read_to_string(path).unwrap_or_default();
    let mut comments: Vec<String> = Vec::new();
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    for (index, raw) in original.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            comments.push(raw.to_string());
            continue;
        }
        let Some(dependency) = Dependency::parse(line) else {
            return Err(format!("world inválida en línea {}: {line:?}", index + 1));
        };
        valid_world_name(&dependency.name.bare()).map_err(|error| {
            format!("world inválida en línea {}: {line:?} ({error})", index + 1)
        })?;
        entries.insert(package_name(line), line.to_string());
    }
    let mut changed = 0;
    for token in packages {
        let trimmed = token.trim();
        let Some(dependency) = Dependency::parse(trimmed) else {
            return Err(format!("paquete inválido: {trimmed:?}"));
        };
        if let Err(error) = valid_world_name(&dependency.name.bare()) {
            return Err(format!("paquete inválido: {trimmed:?} ({error})"));
        }
        let name = package_name(trimmed);
        let new_conflict = trimmed.starts_with('!');
        if add {
            match entries.get(&name) {
                Some(existing) if existing == trimmed => {}
                // Keep an existing version pin when adding the bare name, but
                // let `pkg` and `!pkg` replace each other: they are opposite
                // constraints, not the same world entry.
                Some(existing) if trimmed == name && existing.starts_with('!') == new_conflict => {}
                Some(_) | None => {
                    entries.insert(name, trimmed.to_string());
                    changed += 1;
                }
            }
        } else if entries.remove(&name).is_some() {
            changed += 1;
        }
    }
    let mut text = String::new();
    for comment in comments {
        text.push_str(&comment);
        text.push('\n');
    }
    for line in entries.values() {
        text.push_str(line);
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
        && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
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
    force: bool,
    mode: Option<LifecycleMode>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            root: PathBuf::from("/"),
            cache: PathBuf::from(DEFAULT_CACHE),
            keys: PathBuf::from(DEFAULT_KEYS),
            state: PathBuf::from(DEFAULT_STATE),
            stage: PathBuf::from(DEFAULT_CACHE).join("staging"),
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
            force: false,
            mode: None,
        };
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
                "--force" => options.force = true,
                "--mode" => {
                    let value = next(&mut iter, arg)?;
                    let mode = LifecycleMode::parse(&value).ok_or_else(|| {
                        format!("modo inválido {value:?} (usa onboot|ondemand|ephemeral)")
                    })?;
                    if !mode.is_mount_mode() {
                        return Err("--mode solo acepta onboot|ondemand|ephemeral".to_string());
                    }
                    options.mode = Some(mode);
                }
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
        Ok(options)
    }

    fn world_path(&self) -> PathBuf {
        self.root.join("etc/apk/world")
    }

    fn repositories(&self) -> Vec<String> {
        self.repos.clone()
    }
}

fn next<'a>(iter: &mut impl Iterator<Item = &'a String>, flag: &str) -> Result<String, String> {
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
        let unsigned = Options::parse(&["--allow-unsigned".to_string()]).unwrap();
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

        let default_cmd =
            parse_lifecycle_args(&["tool".to_string()], Path::new("/var/lib/tinyapk")).unwrap();
        assert_eq!(default_cmd.command, vec!["/bin/sh"]);
        assert!(parse_lifecycle_args(&[], Path::new("/x")).is_err());
        assert!(
            parse_lifecycle_args(&["tool".to_string(), "extra".to_string()], Path::new("/x"))
                .is_err()
        );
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

        assert_eq!(
            update_world(&path, &pkgs(&["tree", "jq"]), true).unwrap(),
            2
        );
        // Re-adding the same packages changes nothing.
        assert_eq!(update_world(&path, &pkgs(&["tree"]), true).unwrap(), 0);
        assert_eq!(update_world(&path, &pkgs(&["tree"]), false).unwrap(), 1);
        // Removing something that is not in the world reports zero.
        assert_eq!(update_world(&path, &pkgs(&["ghost"]), false).unwrap(), 0);
        let text = fs::read_to_string(Path::new(&path)).unwrap();
        assert_eq!(text, "jq\n");
        let _ = fs::remove_dir_all(&dir);
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn pkgs(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let serial = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("tiny-apk-{label}-{}-{serial}", std::process::id()))
    }

    #[test]
    fn add_mode_flag_parses_and_defaults_to_onboot() {
        let defaults = Options::parse(&args(&["firefox"])).unwrap();
        assert_eq!(defaults.mode, None);
        let ondemand = Options::parse(&args(&["--mode", "ondemand", "docker"])).unwrap();
        assert_eq!(ondemand.mode, Some(LifecycleMode::OnDemand));
        assert_eq!(ondemand.positionals, vec!["docker"]);
        let ephemeral = Options::parse(&args(&["--mode", "ephemeral", "firefox"])).unwrap();
        assert_eq!(ephemeral.mode, Some(LifecycleMode::Ephemeral));
        // offline is a resolution policy, not a mount mode.
        assert!(Options::parse(&args(&["--mode", "offline", "x"])).is_err());
        assert!(Options::parse(&args(&["--mode", "bogus", "x"])).is_err());
        assert!(Options::parse(&args(&["--mode"])).is_err());
    }

    #[test]
    fn run_args_require_separator_and_command() {
        let parsed = parse_run_args(
            &args(&[
                "firefox",
                "--image",
                "/layers/firefox.sqfs",
                "--mount",
                "/run/m/firefox",
                "--state",
                "/tmp/state",
                "--extensions",
                "/caps",
                "--dry-run",
                "--",
                "/usr/bin/firefox",
                "--safe-mode",
            ]),
            Path::new("/var/lib/tinyapk"),
        )
        .unwrap();
        assert_eq!(parsed.package, "firefox");
        assert_eq!(parsed.image, Some(PathBuf::from("/layers/firefox.sqfs")));
        assert_eq!(parsed.mount, Some(PathBuf::from("/run/m/firefox")));
        assert_eq!(parsed.state, PathBuf::from("/tmp/state"));
        assert_eq!(parsed.extensions, Some(PathBuf::from("/caps")));
        assert!(parsed.dry_run);
        assert_eq!(parsed.command, vec!["/usr/bin/firefox", "--safe-mode"]);

        // A command is mandatory and must follow `--`.
        assert!(parse_run_args(&args(&["firefox"]), Path::new("/x")).is_err());
        assert!(parse_run_args(&args(&["firefox", "--"]), Path::new("/x")).is_err());
        assert!(parse_run_args(&args(&["firefox", "/usr/bin/firefox"]), Path::new("/x")).is_err());
        assert!(parse_run_args(
            &args(&["firefox", "extra", "--", "/bin/true"]),
            Path::new("/x")
        )
        .is_err());
        assert!(parse_run_args(&[], Path::new("/x")).is_err());
    }

    #[test]
    fn glibc_args_parse_with_optional_separator() {
        let parsed = parse_glibc_args(&args(&[
            "--extensions",
            "/caps",
            "--dry-run",
            "--",
            "/usr/bin/probe",
            "--flag",
        ]))
        .unwrap();
        assert_eq!(parsed.extensions, Some(PathBuf::from("/caps")));
        assert!(parsed.dry_run);
        assert_eq!(parsed.command, vec!["/usr/bin/probe", "--flag"]);

        let implicit = parse_glibc_args(&args(&["/usr/bin/probe", "--flag"])).unwrap();
        assert_eq!(implicit.command, vec!["/usr/bin/probe", "--flag"]);
        assert!(parse_glibc_args(&args(&["--dry-run"])).is_err());
    }

    #[test]
    fn glibc_exec_uses_capsule_loader_not_musl() {
        let root = Path::new("/run/tinyapk/glibc/glibc-compat");
        let argv = glibc_exec_argv(root, &args(&["/usr/bin/probe", "--flag"]));
        assert_eq!(
            argv[0],
            "/run/tinyapk/glibc/glibc-compat/opt/glibc/lib/ld-linux-x86-64.so.2"
        );
        assert_eq!(argv[1], "--library-path");
        assert_eq!(
            argv[2],
            "/run/tinyapk/glibc/glibc-compat/opt/glibc/lib:\
             /run/tinyapk/glibc/glibc-compat/opt/glibc/usr/lib"
        );
        assert_eq!(&argv[3..], &["/usr/bin/probe", "--flag"]);
        assert!(!argv.iter().any(|arg| arg.contains("ld-musl")));

        let rooted = glibc_exec_argv(Path::new("/"), &args(&["/bin/probe"]));
        assert_eq!(rooted[0], "/opt/glibc/lib/ld-linux-x86-64.so.2");
        assert_eq!(rooted[2], "/opt/glibc/lib:/opt/glibc/usr/lib");
    }

    #[test]
    fn merged_library_path_prepends_mountpoint_dirs() {
        let mount = Path::new("/run/tinyapk/ephemeral/jq");
        let all = |_: &Path| true;
        assert_eq!(
            merged_library_path(mount, None, all).as_deref(),
            Some("/run/tinyapk/ephemeral/jq/usr/lib:/run/tinyapk/ephemeral/jq/lib")
        );
        assert_eq!(
            merged_library_path(mount, Some("/opt/lib"), all).as_deref(),
            Some("/run/tinyapk/ephemeral/jq/usr/lib:/run/tinyapk/ephemeral/jq/lib:/opt/lib")
        );
        let none = |_: &Path| false;
        assert_eq!(merged_library_path(mount, Some("/opt/lib"), none), None);
        let only_usr = |path: &Path| path.ends_with("usr/lib");
        assert_eq!(
            merged_library_path(mount, Some(""), only_usr).as_deref(),
            Some("/run/tinyapk/ephemeral/jq/usr/lib")
        );
    }

    #[test]
    fn exit_codes_propagate_through_the_helper() {
        assert_eq!(propagated_exit_code(0), 0);
        assert_eq!(propagated_exit_code(7), 7);
        assert_eq!(propagated_exit_code(255), 255);
        assert_eq!(propagated_exit_code(-1), 1);
        assert_eq!(propagated_exit_code(300), 1);
    }

    #[test]
    fn proc_mounts_detects_squashfs_package_mounts() {
        let text = "/dev/loop0 /run/tinyapk/ephemeral/firefox squashfs ro 0 0\n\
                    /dev/loop1 /ext/glibc-compat.sqfs squashfs ro 0 0\n\
                    tmpfs /run tmpfs rw 0 0\n";
        assert!(is_image_mounted(text, "firefox"));
        assert!(is_image_mounted(text, "glibc-compat"));
        assert!(!is_image_mounted(text, "run"));
        assert_eq!(
            mounted_package_points(text, "firefox"),
            vec!["/run/tinyapk/ephemeral/firefox"]
        );
        assert_eq!(
            mounted_package_points(text, "glibc-compat"),
            vec!["/ext/glibc-compat.sqfs"]
        );
        assert!(mounted_package_points(text, "missing").is_empty());
    }

    #[test]
    fn proc_mounts_detects_overlay_with_lowerdirs() {
        // `run --mode ephemeral` composes an OverlayFS merged view at <pkg>
        // with the package and its dependencies loop-mounted below it.
        let text = "overlay /run/tinyapk/ephemeral/python3 overlay ro,lowerdir=/x 0 0\n\
                    /dev/loop0 /run/tinyapk/ephemeral/python3.lower squashfs ro 0 0\n\
                    /dev/loop1 /run/tinyapk/ephemeral/python3.lower-0 squashfs ro 0 0\n\
                    tmpfs /run tmpfs rw 0 0\n";
        assert!(is_image_mounted(text, "python3"));
        // The merged view is unmounted first, then the lowerdirs.
        assert_eq!(
            mounted_package_points(text, "python3"),
            vec![
                "/run/tinyapk/ephemeral/python3",
                "/run/tinyapk/ephemeral/python3.lower",
                "/run/tinyapk/ephemeral/python3.lower-0",
            ]
        );
    }

    #[test]
    fn mount_path_prefix_is_component_aware() {
        assert!(path_under_mount("/mnt/a", "/mnt/a"));
        assert!(path_under_mount("/mnt/a/b", "/mnt/a"));
        assert!(!path_under_mount("/mnt/ab", "/mnt/a"));
        assert!(!path_under_mount("/mnt", "/mnt/a"));
    }

    #[test]
    fn installed_list_merges_world_and_present_layers() {
        let world = "busybox\nfirefox>=1\n!conflict\n# comment\n";
        let layers = vec!["docker".to_string(), "firefox".to_string()];
        assert_eq!(
            installed_packages(world, &layers),
            vec!["busybox", "docker", "firefox"]
        );
        assert_eq!(package_name("musl>=1.2-r0"), "musl");
        assert_eq!(package_name("!systemd"), "systemd");
    }

    #[test]
    fn dependency_formatting_keeps_namespaces_and_constraints() {
        let deps = vec![
            Dependency::parse("musl>=1.2").unwrap(),
            Dependency::parse("!systemd").unwrap(),
            Dependency::parse("so:libz.so.1").unwrap(),
            Dependency::parse("foo,bar").unwrap(),
        ];
        assert_eq!(
            format_dependencies(&deps),
            vec!["musl>=1.2", "!systemd", "so:libz.so.1", "foo,bar"]
        );
    }

    #[test]
    fn package_names_reject_paths_before_deletion() {
        assert!(validate_package_name("firefox").is_ok());
        assert!(validate_package_name("glibc-compat").is_ok());
        assert!(validate_package_name("libstdc++").is_ok());
        assert!(validate_package_name("foo_bar-1.2").is_ok());
        assert!(validate_package_name(&"a".repeat(64)).is_ok());
        assert!(validate_package_name("../etc").is_err());
        assert!(validate_package_name("a/b").is_err());
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name(&"a".repeat(65)).is_err());
        assert!(validate_package_name("..").is_err());
        assert!(validate_package_name(".").is_err());
        assert!(validate_package_name("a..b").is_err());
        assert!(validate_package_name("a b").is_err());
        assert!(validate_package_name("a:b").is_err());
        assert!(validate_package_name("a\\b").is_err());
    }

    #[test]
    fn add_publishes_per_package_image_recognized_by_info_and_list() {
        let root = unique_test_dir("images");
        let cache = root.join("cache");
        let state = root.join("state");
        let layers = cache.join("layers");
        let cache_text = cache.to_string_lossy().to_string();
        let state_text = state.to_string_lossy().to_string();
        let root_text = root.to_string_lossy().to_string();
        let opts = Options::parse(&args(&[
            "--cache",
            &cache_text,
            "--state",
            &state_text,
            "--root",
            &root_text,
        ]))
        .unwrap();

        // Equivalent bookkeeping to a per-package `add` build (no mount, no
        // mksquashfs): publish `<pkg>-<ver>.sqfs` and create the image file.
        let image = publish_package_image(&layers, "firefox", "120.0-r0").unwrap();
        assert_eq!(image, layers.join("firefox-120.0-r0.sqfs"));
        fs::write(&image, b"sqfs").unwrap();

        assert_eq!(layer_names(&layers), vec!["firefox"]);
        assert!(package_image_exists(&opts, "firefox"));
        assert!(package_images(&opts, "firefox").contains(&image));
        assert_eq!(
            info_image(&opts, "firefox", "120.0-r0"),
            Some(image.clone())
        );
        assert!(image_stem_matches_package("firefox-120.0-r0", "firefox"));
        assert!(!image_stem_matches_package("firefox-120.0-r0", "fire"));
        assert!(!image_stem_matches_package(
            "firefox-120.0-r0",
            "firefox-120.0"
        ));
        // Prefix collision: `foo-2-1.0-r0` belongs to package `foo-2`, not
        // `foo`, even though the suffix after `foo-` starts with a digit.
        assert!(!image_stem_matches_package("foo-2-1.0-r0", "foo"));
        assert!(image_stem_matches_package("foo-2-1.0-r0", "foo-2"));
        assert!(image_stem_matches_package("foo-1.0-r0", "foo"));
        assert!(image_stem_matches_package("foo", "foo"));
        assert!(mount_matches_package(
            &MountRecord {
                source: "/cache/layers/firefox-120.0-r0.sqfs".into(),
                mountpoint: "/run/tinyapk/ephemeral/firefox".into(),
                fstype: "squashfs".into(),
            },
            "firefox"
        ));
        assert!(is_image_mounted(
            "/dev/loop0 /run/tinyapk/ephemeral/firefox squashfs ro 0 0\n",
            "firefox"
        ));

        let table = ModeTable::default();
        let rows = list_entries(
            &opts,
            "firefox\n",
            "/dev/loop0 /run/tinyapk/ephemeral/firefox squashfs ro 0 0\n",
            &table,
            &layer_names(&layers),
        );
        assert_eq!(rows, vec!["firefox\tninguno\tmontado\tsqfs"]);
        let rows = list_entries(&opts, "busybox\n", "", &table, &[]);
        assert_eq!(rows, vec!["busybox\tninguno\tno-montado\t-"]);

        // Upgrade keeps one manifest entry and resolves the new image.
        let _ = fs::remove_file(&image);
        let upgraded = publish_package_image(&layers, "firefox", "121.0-r0").unwrap();
        fs::write(&upgraded, b"sqfs2").unwrap();
        assert_eq!(layer_names(&layers), vec!["firefox"]);
        assert!(package_images(&opts, "firefox").contains(&upgraded));
        assert_eq!(read_image_manifest(&layers).len(), 1);
        remove_package_image_records(&layers, "firefox").unwrap();
        assert!(read_image_manifest(&layers).is_empty());
        assert!(package_image_exists(&opts, "firefox"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mountpoints_are_created_0755_and_reject_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = unique_test_dir("mountpoint");
        let nested = root.join("a/b/c");
        ensure_mountpoint(&nested).unwrap();
        let meta = fs::symlink_metadata(&nested).unwrap();
        assert!(meta.is_dir());
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
        ensure_mountpoint(&nested).unwrap();

        let link = root.join("link");
        symlink(&root.join("a"), &link).unwrap();
        let error = ensure_mountpoint(&link.join("evil")).unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        let leaf = root.join("leaf");
        symlink(&nested, &leaf).unwrap();
        assert!(ensure_mountpoint(&leaf).is_err());

        let file = root.join("file");
        fs::write(&file, b"x").unwrap();
        assert!(ensure_mountpoint(&file.join("sub")).is_err());
        assert!(ensure_mountpoint(Path::new("")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn del_unmount_uses_shared_flock_and_refcount() {
        let root = unique_test_dir("flock");
        let refs = FileRefStore::new(root.join("refs"));
        let key = "/run/tinyapk/ondemand/docker";
        assert_eq!(refs.acquire(key).unwrap(), 1);
        let mut unmounted = false;
        let error = unmount_under_lock(
            &refs,
            "docker",
            key,
            || Ok(()),
            || {
                unmounted = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.contains("en uso"), "{error}");
        assert!(!unmounted);
        assert_eq!(refs.count(key).unwrap(), 1);

        refs.reset(key).unwrap();
        let error = unmount_under_lock(
            &refs,
            "docker",
            key,
            || Err("proceso activo".into()),
            || {
                unmounted = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.contains("proceso activo"), "{error}");
        assert!(!unmounted);

        unmount_under_lock(
            &refs,
            "docker",
            key,
            || {
                assert!(!refs.try_lock_exclusive(key).unwrap());
                Ok(())
            },
            || {
                assert!(!refs.try_lock_exclusive(key).unwrap());
                unmounted = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(unmounted);
        assert_eq!(refs.count(key).unwrap(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn world_is_strict_and_preserves_constraints() {
        let text = "busybox>=1.36\n# pin\nfirefox~120.0\n";
        let entries = parse_world_entries(text).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].1, "busybox>=1.36");
        assert!(parse_world_entries("busybox>=1.36\nnot a dep\n")
            .unwrap_err()
            .contains("línea 2"));
        let special = parse_world_entries("!systemd\npkg@edge\nso:libz.so.1\n").unwrap();
        assert_eq!(special.len(), 3);
        assert!(special[0].2.conflict);
        assert_eq!(special[0].2.name.bare(), "systemd");
        assert_eq!(special[1].2.name.bare(), "pkg@edge");
        assert!(!special[1].2.conflict);
        assert_eq!(special[2].2.name.bare(), "libz.so.1");

        let root = unique_test_dir("world");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("world");
        fs::write(&path, text).unwrap();
        assert_eq!(update_world(&path, &pkgs(&["busybox"]), true).unwrap(), 0);
        let stored = fs::read_to_string(&path).unwrap();
        assert!(stored.contains("busybox>=1.36"));
        assert!(stored.contains("firefox~120.0"));
        assert!(stored.contains("# pin"));
        assert_eq!(update_world(&path, &pkgs(&["jq>=1.7"]), true).unwrap(), 1);
        assert!(fs::read_to_string(&path).unwrap().contains("jq>=1.7"));
        assert_eq!(update_world(&path, &pkgs(&["busybox"]), false).unwrap(), 1);
        assert!(!fs::read_to_string(&path).unwrap().contains("busybox"));
        assert!(update_world(&path, &pkgs(&["bad token"]), true).is_err());

        // `!pkg` is a conflict pin and `pkg@tag` a valid tagged world entry.
        assert_eq!(update_world(&path, &pkgs(&["!systemd"]), true).unwrap(), 1);
        assert!(fs::read_to_string(&path).unwrap().contains("!systemd"));
        assert_eq!(update_world(&path, &pkgs(&["pkg@edge"]), true).unwrap(), 1);
        assert!(fs::read_to_string(&path).unwrap().contains("pkg@edge"));
        // Opposite constraints replace each other instead of being ignored as
        // if ``pkg`` were just an unpinned alias of ``!pkg``.
        assert_eq!(update_world(&path, &pkgs(&["systemd"]), true).unwrap(), 1);
        let stored = fs::read_to_string(&path).unwrap();
        assert!(stored.contains("systemd"));
        assert!(!stored.contains("!systemd"));
        assert_eq!(update_world(&path, &pkgs(&["pkg@edge"]), false).unwrap(), 1);
        assert!(!fs::read_to_string(&path).unwrap().contains("pkg@edge"));

        fs::write(&path, "ok\nbroken token\n").unwrap();
        let error = update_world(&path, &pkgs(&["ok"]), false).unwrap_err();
        assert!(error.contains("línea 2"), "{error}");
        let _ = fs::remove_dir_all(&root);
    }

    fn test_index_entry(name: &str, depends: &str) -> IndexEntry {
        let checksum = apk::index::Checksum::sha1(&[0u8; 20]).unwrap().encode();
        let mut record = format!(
            "C:{checksum}\nP:{name}\nV:1.0-r0\nA:x86_64\nS:10\nI:10\nT:t\nU:u\n\
             L:MIT\no:o\nm:m\nt:0\nc:c\n"
        );
        if !depends.is_empty() {
            record.push_str(&format!("D:{depends}\n"));
        }
        parse_apkindex(&record).into_iter().next().unwrap()
    }

    fn test_index_entry_with_provides(name: &str, depends: &str, provides: &[&str]) -> IndexEntry {
        let mut entry = test_index_entry(name, depends);
        entry.provides = provides
            .iter()
            .filter_map(|token| apk::index::Provides::parse(token))
            .collect();
        entry
    }

    #[test]
    fn del_rejects_reverse_dependencies_unless_forced() {
        let indexes = vec![RepoIndex {
            tag: "main".into(),
            base_url: "file:///repo".into(),
            priority: 10,
            packages: vec![
                test_index_entry("root", "lib>=1.0"),
                test_index_entry("lib", ""),
                test_index_entry_with_provides("libz", "", &["so:libz.so.1=1.4"]),
                test_index_entry("other", "so:libz.so.1"),
                test_index_entry_with_provides("tool", "", &["cmd:tool=1"]),
                test_index_entry("cmdtool", "cmd:tool"),
                test_index_entry_with_provides("libpc", "", &["pc:foo=1"]),
                test_index_entry("pcdep", "pc:foo"),
                test_index_entry("alt1", ""),
                test_index_entry("alt2", ""),
                test_index_entry("orapp", "alt1,alt2"),
                test_index_entry("provider", "!lib"),
            ],
        }];
        let installed = pkgs(&[
            "root", "lib", "libz", "other", "tool", "cmdtool", "libpc", "pcdep", "alt1", "orapp",
            "provider",
        ]);
        assert_eq!(
            reverse_dependents(&pkgs(&["lib"]), &installed, &indexes, "x86_64"),
            vec![("root".to_string(), "lib".to_string())]
        );
        // `so:`, `cmd:` and `pc:` dependents resolve through provides.
        assert_eq!(
            reverse_dependents(&pkgs(&["libz"]), &installed, &indexes, "x86_64"),
            vec![("other".to_string(), "libz".to_string())]
        );
        assert_eq!(
            reverse_dependents(&pkgs(&["tool"]), &installed, &indexes, "x86_64"),
            vec![("cmdtool".to_string(), "tool".to_string())]
        );
        assert_eq!(
            reverse_dependents(&pkgs(&["libpc"]), &installed, &indexes, "x86_64"),
            vec![("pcdep".to_string(), "libpc".to_string())]
        );
        // OR alternatives: removing alt1 blocks `orapp` when alt2 is absent.
        assert_eq!(
            reverse_dependents(&pkgs(&["alt1"]), &installed, &indexes, "x86_64"),
            vec![("orapp".to_string(), "alt1".to_string())]
        );
        // With alt2 installed as well, removing alt1 leaves the OR satisfied.
        let mut with_alt2 = installed.clone();
        with_alt2.push("alt2".to_string());
        assert!(reverse_dependents(&pkgs(&["alt1"]), &with_alt2, &indexes, "x86_64").is_empty());
        // Conflicts (`!lib`) are not dependents.
        assert!(reverse_dependents(&pkgs(&["root"]), &installed, &indexes, "x86_64").is_empty());
        assert!(
            Options::parse(&args(&["--force", "del", "lib"]))
                .unwrap()
                .force
        );
    }
}
