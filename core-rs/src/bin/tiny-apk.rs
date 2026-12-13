// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-apk` command line front-end.
//!
//! Subcommands:
//!
//! | Command  | Purpose                                                        |
//! |----------|----------------------------------------------------------------|
//! | `update` | Download and verify `APKINDEX.tar.gz` for every repository.     |
//! | `index`  | Inspect a local `APKINDEX.tar.gz` (optionally verify).           |
//! | `add`    | Resolve requested packages, download, verify and build a layer.  |
//! | `del`    | Remove packages from `world` (layers are rebuilt offline).       |
//! | `upgrade`| Re-resolve the whole `world` and rebuild its layer.              |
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
use apk::resolver::{RepoIndex, RepoPolicy, ResolveRequest, Resolver};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const DEFAULT_CACHE: &str = "/var/cache/apk/tinyapk";
const DEFAULT_KEYS: &str = "/etc/apk/keys";
const DEFAULT_ARCH: &str = "x86_64";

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
        "-h" | "--help" | "help" => usage(),
        other => Err(format!("subcomando desconocido: {other}")),
    }
}

fn usage() -> Result<(), String> {
    println!(
        "tiny-apk — puente de paquetes Alpine -> SquashFS/OverlayFS\n\
         \n\
         USO:\n\
         \x20 tiny-apk update [--root DIR] [--repo URL]... [--cache DIR] [--keys DIR] [--arch A]\n\
         \x20 tiny-apk index <APKINDEX.tar.gz> [--verify] [--keys DIR] [--json] [--filter NOMBRE]\n\
         \x20 tiny-apk add [--root DIR] [--repo URL]... [--cache DIR] [--keys DIR] [--arch A]\n\
         \x20             [--stage DIR] [--image PATH] [--name NOMBRE] [--allow-edge] [PAQUETE]...\n\
         \x20 tiny-apk upgrade [mismas opciones que add; usa world]\n\
         \x20 tiny-apk del [--root DIR] [--cache DIR] PAQUETE...\n\
         \n\
         Los paquetes nunca se extraen en /: se despliegan en un staging de disco y\n\
         se empaquetan con 'mksquashfs -comp zstd'."
    );
    Ok(())
}

fn cmd_update(args: &[String]) -> Result<(), String> {
    let opts = Options::parse(args)?;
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

    let mut repo_indexes = Vec::new();
    for (index, repo) in repos.iter().enumerate() {
        let tag = repo_tag(repo, index);
        let index_path = opts.cache.join(&tag).join("APKINDEX.tar.gz");
        if !index_path.is_file() {
            return Err(format!(
                "falta el índice de '{tag}' ({}); ejecuta 'tiny-apk update'",
                index_path.display()
            ));
        }
        let status =
            verify_index_signature(&index_path, &opts.keys).map_err(|e| e.to_string())?;
        enforce_signature(
            &status,
            opts.require_signature,
            &format!("índice cacheado {tag}"),
        )?;
        let (text, _) = read_index_text(&index_path).map_err(|e| e.to_string())?;
        repo_indexes.push(RepoIndex {
            tag,
            base_url: repo.trim_end_matches('/').to_string(),
            priority: (repos.len() - index).min(usize::from(u16::MAX)) as u16,
            packages: parse_apkindex(&text),
        });
    }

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
    update_world(&opts.world_path(), &opts.positionals, false)?;
    println!(
        "world actualizado: {} paquete(s) eliminados. Las capas SquashFS son de solo \
         lectura: reconstruye la capa afectada con 'tiny-apk add'.",
        opts.positionals.len()
    );
    Ok(())
}

fn update_world(path: &Path, packages: &[String], add: bool) -> Result<(), String> {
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
    for token in packages {
        let name = token
            .trim_start_matches('!')
            .split(|c: char| matches!(c, '=' | '<' | '>' | '~'))
            .next()
            .unwrap_or(token)
            .to_string();
        if add {
            lines.insert(name);
        } else {
            lines.remove(&name);
        }
    }
    let mut text = lines.into_iter().collect::<Vec<_>>().join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    fs::write(path, text).map_err(io_error)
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
    for (program, prefix) in attempts {
        let mut command = Command::new(program);
        command.args(prefix).arg(dest).arg(url);
        match command.status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => {
                let _ = fs::remove_file(dest);
                eprintln!("tiny-apk: {program} terminó con {status} para {url}");
            }
            Err(_) => continue,
        }
    }
    Err(format!("no se pudo descargar {url} (curl/wget no disponibles)"))
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

struct Options {
    root: PathBuf,
    cache: PathBuf,
    keys: PathBuf,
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
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            root: PathBuf::from("/"),
            cache: PathBuf::from(DEFAULT_CACHE),
            keys: PathBuf::from(DEFAULT_KEYS),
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
        };
        let mut image_set = false;
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--root" => options.root = PathBuf::from(next(&mut iter, arg)?),
                "--cache" => options.cache = PathBuf::from(next(&mut iter, arg)?),
                "--keys" => options.keys = PathBuf::from(next(&mut iter, arg)?),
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
}
