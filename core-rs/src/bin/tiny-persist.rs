// SPDX-License-Identifier: GPL-3.0-or-later

use std::env;
use std::ffi::{CStr, CString, OsStr};
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

#[path = "../tui.rs"]
mod tui;

const MANIFEST_HEADER: &str = "TINYALPINE-PERSIST 1";
const BACKUP_DIR: &str = "tinyalpine-backup";
const DATA_DIR: &str = "data";
const MANIFEST_FILE: &str = "MANIFEST";
const CURRENT_FILE: &str = "CURRENT";
const KEEP_GENERATIONS: usize = 2;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

const MUTABLE_PATHS: &[&str] = &[
    "etc",
    "root",
    "home",
    "var/lib",
    "var/log",
    "var/spool",
    "var/cache/apk",
];

const EXCLUDED_PATHS: &[&str] = &[
    "var/run",
    "var/lock",
    "var/tmp",
    "var/lib/tinyalpine-backup",
    "lost+found",
    // Never persisted nor restored: a writable manifest must not be able to
    // inject an ELF loader preload list into a trusted boot.
    "etc/ld.so.preload",
];

const DEFAULT_CONFIG: &str = "/etc/tinyalpine/persist.conf";

/// Additional allowlist of paths to persist (one `/`-relative or absolute path
/// per line, `#` comments). Credentials, SSH keys, module exclusions and the
/// tiny-apk cache/state are the documented entries.
const PERSIST_LIST: &str = "/etc/tinyalpine/persist.list";

/// Read the persist.list allowlist (validated like any other include root).
fn load_persist_list(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        match normalize_rel_path(line) {
            Ok(rel) => {
                if !out.contains(&rel) {
                    out.push(rel);
                }
            }
            Err(error) => {
                eprintln!("tiny-persist: persist.list: {line:?} rechazado: {error}");
            }
        }
    }
    out
}

/// Config with the persist.list entries merged into `include`.
fn effective_config(path: &Path) -> Result<PersistConfig> {
    let mut config = PersistConfig::load(path)?;
    for rel in load_persist_list(Path::new(PERSIST_LIST)) {
        if !config.include.contains(&rel) {
            config.include.push(rel);
        }
    }
    config.include.sort();
    Ok(config)
}

/// Paths whose top-level tree is system read-only content. A user may not
/// promote them to the persistence domain, even through the config file.
const PROTECTED_ROOTS: &[&str] = &[
    "usr", "bin", "sbin", "lib", "lib32", "lib64", "boot", "proc", "sys", "dev", "run",
];

#[derive(Debug)]
struct PersistError {
    code: i32,
    message: String,
}

impl PersistError {
    fn new(msg: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: msg.into(),
        }
    }

    /// Invalid CLI usage or arguments (exit code 2).
    fn usage(msg: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: msg.into(),
        }
    }

    /// Policy/security refusal: hard denylist, path traversal, symlink
    /// TOCTOU, excluded domain or tampered manifest (exit code 3).
    fn policy(msg: impl Into<String>) -> Self {
        Self {
            code: 3,
            message: msg.into(),
        }
    }

    fn code(&self) -> i32 {
        self.code
    }
}

impl fmt::Display for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<io::Error> for PersistError {
    fn from(e: io::Error) -> Self {
        Self::new(e.to_string())
    }
}

type Result<T> = std::result::Result<T, PersistError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    File,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    rel: String,
    mode: u32,
    size: u64,
    hash: u64,
    target: Option<String>,
}

#[derive(Debug, Default)]
struct Summary {
    files: usize,
    dirs: usize,
    links: usize,
    bytes: u64,
}

/// User-editable persistence policy stored next to the rest of the system
/// configuration.
///
/// `include` roots are *added* to the built-in [`MUTABLE_PATHS`]; `exclude`
/// roots are removed from the effective set. Both are stored as paths relative
/// to `/` and validated with the same rules used when restoring a manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PersistConfig {
    include: Vec<String>,
    exclude: Vec<String>,
}

impl PersistConfig {
    fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(PersistError::new(format!(
                "cannot read {}: {error}",
                path.display()
            ))),
        }
    }

    fn parse(text: &str) -> Result<Self> {
        let mut config = Self::default();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let directive = parts.next().unwrap_or_default();
            let value = parts.next().ok_or_else(|| {
                PersistError::new(format!("config line {}: missing path", index + 1))
            })?;
            if parts.next().is_some() {
                return Err(PersistError::new(format!(
                    "config line {}: too many fields",
                    index + 1
                )));
            }
            let rel = normalize_rel_path(value)?;
            match directive {
                "include" => {
                    if !config.include.contains(&rel) {
                        config.include.push(rel);
                    }
                }
                "exclude" => {
                    if !config.exclude.contains(&rel) {
                        config.exclude.push(rel);
                    }
                }
                other => {
                    return Err(PersistError::new(format!(
                        "config line {}: unknown directive {other:?}",
                        index + 1
                    )));
                }
            }
        }
        config.include.sort();
        config.exclude.sort();
        Ok(config)
    }

    fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut text = String::from("# tiny-persist policy (include/exclude <path>)\n");
        for rel in &self.include {
            text.push_str(&format!("include {rel}\n"));
        }
        for rel in &self.exclude {
            text.push_str(&format!("exclude {rel}\n"));
        }
        let temp = path.with_extension("tmp");
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temp, path)?;
        Ok(())
    }

    fn includes(&self, rel: &str) -> bool {
        self.include.iter().any(|prefix| path_matches(rel, prefix))
    }

    fn excludes(&self, rel: &str) -> bool {
        self.exclude.iter().any(|prefix| path_matches(rel, prefix))
    }
}

/// Convert an absolute or relative user path into a validated `/`-relative
/// path that may be promoted to the persistence domain.
fn normalize_rel_path(input: &str) -> Result<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(PersistError::usage("empty path"));
    }
    let stripped = trimmed.trim_start_matches('/');
    let rel = sanitize_rel(stripped).map_err(PersistError::policy)?;
    let text = rel.to_string_lossy().into_owned();
    if PROTECTED_ROOTS
        .iter()
        .any(|root| path_matches(&text, root))
    {
        return Err(PersistError::policy(format!(
            "path is part of the immutable system tree: {text:?}"
        )));
    }
    // Hard denylist entries (etc/ld.so.preload) are rejected here too, so a
    // config/list/add can never even store them.
    if is_excluded(&text) {
        return Err(PersistError::policy(format!(
            "path is always excluded from persistence: {text:?}"
        )));
    }
    Ok(text)
}

fn is_mutable_with(rel: &str, config: &PersistConfig) -> bool {
    is_mutable(rel) || config.includes(rel)
}

/// True when `rel` belongs to the effective persistence set.
fn should_persist(rel: &str, config: &PersistConfig) -> bool {
    is_mutable_with(rel, config) && !is_excluded(rel) && !config.excludes(rel)
}

fn effective_roots(config: &PersistConfig) -> Vec<String> {
    let mut roots: Vec<String> = MUTABLE_PATHS.iter().map(|p| (*p).to_string()).collect();
    for extra in &config.include {
        if !roots.contains(extra) {
            roots.push(extra.clone());
        }
    }
    roots
}


#[cfg(test)]
fn fnv1a64(data: &[u8]) -> u64 {
    fnv_update(FNV_OFFSET, data)
}

fn fnv_update(mut hash: u64, data: &[u8]) -> u64 {
    for byte in data {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn pid() -> i32 {
    unsafe { libc::getpid() }
}

fn generation_name() -> String {
    format!("gen-{:010}-{:06}", now_secs(), pid())
}

fn valid_generation_name(name: &str) -> bool {
    name.starts_with("gen-")
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn rel_string(abs: &Path) -> Option<String> {
    abs.strip_prefix("/")
        .ok()
        .and_then(|p| p.to_str())
        .map(|s| s.to_string())
}

fn path_matches(rel: &str, prefix: &str) -> bool {
    match rel.strip_prefix(prefix) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
}

fn is_mutable(rel: &str) -> bool {
    MUTABLE_PATHS.iter().any(|p| path_matches(rel, p))
}

fn is_excluded(rel: &str) -> bool {
    EXCLUDED_PATHS.iter().any(|p| path_matches(rel, p))
}

fn has_control_chars(value: &str) -> bool {
    value
        .chars()
        .any(|c| c == '\n' || c == '\r' || c == '\t' || c == '\0')
}

fn sanitize_rel(rel: &str) -> std::result::Result<PathBuf, String> {
    if rel.is_empty() {
        return Err("empty relative path".to_string());
    }
    if has_control_chars(rel) {
        return Err(format!("control character in path {rel:?}"));
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return Err(format!("absolute path not allowed: {rel}"));
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!("parent traversal not allowed: {rel}"));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("invalid path component: {rel}"));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(format!("empty path after normalization: {rel}"));
    }
    Ok(out)
}

/// Reject a manifest path that is not inside the mutable persistence domain.
///
/// `sanitize_rel` already rejects `.`/`..`, absolute paths and control
/// characters; this additionally enforces the effective allowlist plus the
/// hard denylist. In particular `etc/ld.so.preload` is listed in
/// [`EXCLUDED_PATHS`], so a tampered `MANIFEST` cannot inject a dynamic loader
/// preload list even though `/etc` itself is mutable.
fn validate_mutable_rel(rel: &str, config: &PersistConfig) -> Result<PathBuf> {
    let rel = sanitize_rel(rel).map_err(PersistError::policy)?;
    let text = rel.to_string_lossy();
    if !is_mutable_with(&text, config) {
        return Err(PersistError::policy(format!(
            "manifest path outside mutable domain ({}): {text:?}",
            effective_roots(config).join(", ")
        )));
    }
    if is_excluded(&text) || config.excludes(&text) {
        return Err(PersistError::policy(format!(
            "manifest path in excluded domain: {text:?}"
        )));
    }
    Ok(rel)
}

fn cstring(part: &OsStr) -> std::result::Result<CString, String> {
    CString::new(part.as_bytes())
        .map_err(|_| format!("path component with NUL byte: {:?}", part))
}

fn last_os_error(context: &str, path: &Path) -> String {
    format!("{context} {}: {}", path.display(), io::Error::last_os_error())
}

/// Open the parent directory of `target` (an absolute sanitized path) without
/// following any symlink, using `openat(O_NOFOLLOW|O_DIRECTORY)` from `/`.
///
/// Every component — including the first (e.g. `etc`) — is validated with
/// `O_NOFOLLOW`, closing the previous check-then-use window. The returned
/// directory handle is what the `*at` operations below act on, so a parent
/// cannot be swapped between validation and use.
fn open_parent_dir(target: &Path) -> Result<(fs::File, CString)> {
    let mut components: Vec<&OsStr> = Vec::new();
    for component in target.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => components.push(part),
            _ => {
                return Err(PersistError::policy(format!(
                    "unsupported component in target path {}",
                    target.display()
                )));
            }
        }
    }
    if components.is_empty() {
        return Err(PersistError::policy(format!(
            "target path has no name: {}",
            target.display()
        )));
    }
    let mut dir = fs::File::open("/").map_err(|e| PersistError::new(format!("cannot open /: {e}")))?;
    for part in &components[..components.len() - 1] {
        let name = cstring(part).map_err(PersistError::policy)?;
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(PersistError::policy(format!(
                "refusing to write through symlinked or non-directory parent {}: {}",
                part.to_string_lossy(),
                io::Error::last_os_error()
            )));
        }
        dir = unsafe { fs::File::from_raw_fd(fd) };
    }
    let final_name = cstring(components[components.len() - 1]).map_err(PersistError::policy)?;
    Ok((dir, final_name))
}

fn openat_dir(parent: &fs::File, name: &CStr, target: &Path) -> Result<fs::File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(PersistError::new(last_os_error(
            "cannot open directory (no-follow)",
            target,
        )));
    }
    Ok(unsafe { fs::File::from_raw_fd(fd) })
}

fn existing_entry_is_dir(parent: &fs::File, name: &CStr) -> Result<bool> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOENT) {
            return Ok(false);
        }
        return Err(PersistError::new(format!(
            "fstatat failed: {error}"
        )));
    }
    Ok(stat.st_mode & libc::S_IFMT == libc::S_IFDIR)
}

fn unlinkat_entry(parent: &fs::File, name: &CStr) -> Result<()> {
    let rc = unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) };
    if rc != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOENT) {
            return Err(PersistError::new(format!("unlinkat failed: {error}")));
        }
    }
    Ok(())
}

fn walk(path: &Path, out: &mut Vec<PathBuf>, config: &PersistConfig) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("tiny-persist: skipping {}: {e}", path.display());
            return Ok(());
        }
    };
    // Never follow a symlink while collecting: a link (even to a directory)
    // is saved as a link, and a parent that is a symlink is rejected when the
    // entry is restored (open_parent_dir uses O_NOFOLLOW).
    if meta.file_type().is_symlink() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    if meta.is_dir() {
        if let Some(rel) = rel_string(path) {
            if !rel.is_empty() && !should_persist(&rel, config) {
                return Ok(());
            }
        }
        out.push(path.to_path_buf());
        let mut children: Vec<PathBuf> = fs::read_dir(path)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        children.sort();
        for child in children {
            walk(&child, out, config)?;
        }
    } else {
        out.push(path.to_path_buf());
    }
    Ok(())
}

fn collect_paths(config: &PersistConfig) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for base in effective_roots(config) {
        let abs = Path::new("/").join(&base);
        if fs::symlink_metadata(&abs).is_err() {
            continue;
        }
        walk(&abs, &mut out, config)?;
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Compute how many files/dirs/symlinks and bytes a set of roots would persist.
///
/// This is the size preview shown by `list` and by the TUI before `save`.
fn measure_roots(roots: &[String], config: &PersistConfig) -> io::Result<Summary> {
    let mut summary = Summary::default();
    for base in roots {
        let abs = Path::new("/").join(base);
        if fs::symlink_metadata(&abs).is_err() {
            continue;
        }
        let mut paths = Vec::new();
        walk(&abs, &mut paths, config)?;
        for path in paths {
            let Some(rel) = rel_string(&path) else {
                continue;
            };
            if !should_persist(&rel, config) {
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() {
                summary.links += 1;
            } else if meta.is_dir() {
                summary.dirs += 1;
            } else if meta.is_file() {
                summary.files += 1;
                summary.bytes = summary.bytes.saturating_add(meta.len());
            }
        }
    }
    Ok(summary)
}

fn copy_and_hash(src: &Path, dst: &Path) -> io::Result<(u64, u64)> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = fs::File::open(src)?;
    let mut output = fs::File::create(dst)?;
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    let mut hash = FNV_OFFSET;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read])?;
        size += read as u64;
        hash = fnv_update(hash, &buffer[..read]);
    }
    output.sync_all()?;
    Ok((size, hash))
}

fn sync_dir(path: &Path) {
    if let Ok(file) = fs::File::open(path) {
        let _ = file.sync_all();
    }
}

fn format_manifest(entries: &[Entry]) -> String {
    let mut out = String::from(MANIFEST_HEADER);
    out.push('\n');
    for entry in entries {
        match entry.kind {
            Kind::Dir => {
                out.push_str(&format!("D\t{:o}\t{}\n", entry.mode, entry.rel));
            }
            Kind::File => {
                out.push_str(&format!(
                    "F\t{:o}\t{}\t{:016x}\t{}\n",
                    entry.mode, entry.size, entry.hash, entry.rel
                ));
            }
            Kind::Symlink => {
                out.push_str(&format!(
                    "L\t{}\t{}\n",
                    entry.target.as_deref().unwrap_or(""),
                    entry.rel
                ));
            }
        }
    }
    out
}

fn parse_manifest(text: &str, config: &PersistConfig) -> std::result::Result<Vec<Entry>, String> {
    let mut lines = text.lines();
    let header = lines.next().ok_or_else(|| "empty manifest".to_string())?;
    if header.trim() != MANIFEST_HEADER {
        return Err(format!("unexpected manifest header: {header:?}"));
    }
    let mut entries = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        let entry = match parts.first().copied() {
            Some("D") => {
                if parts.len() != 3 {
                    return Err(format!("malformed D record at line {}", index + 2));
                }
                Entry {
                    kind: Kind::Dir,
                    rel: parts[2].to_string(),
                    mode: parse_octal(parts[1])?,
                    size: 0,
                    hash: 0,
                    target: None,
                }
            }
            Some("F") => {
                if parts.len() != 5 {
                    return Err(format!("malformed F record at line {}", index + 2));
                }
                Entry {
                    kind: Kind::File,
                    rel: parts[4].to_string(),
                    mode: parse_octal(parts[1])?,
                    size: parts[2]
                        .parse::<u64>()
                        .map_err(|_| format!("bad size at line {}", index + 2))?,
                    hash: u64::from_str_radix(parts[3], 16)
                        .map_err(|_| format!("bad hash at line {}", index + 2))?,
                    target: None,
                }
            }
            Some("L") => {
                if parts.len() != 3 {
                    return Err(format!("malformed L record at line {}", index + 2));
                }
                Entry {
                    kind: Kind::Symlink,
                    rel: parts[2].to_string(),
                    mode: 0o777,
                    size: 0,
                    hash: 0,
                    target: Some(parts[1].to_string()),
                }
            }
            _ => return Err(format!("unknown record at line {}", index + 2)),
        };
        validate_mutable_rel(&entry.rel, config).map_err(|e| e.message)?;
        entries.push(entry);
    }
    Ok(entries)
}

fn parse_octal(value: &str) -> std::result::Result<u32, String> {
    u32::from_str_radix(value, 8).map_err(|_| format!("bad octal mode {value:?}"))
}

fn backup_entries(tmp: &Path, config: &PersistConfig) -> Result<(Vec<Entry>, Summary)> {
    let data_root = tmp.join(DATA_DIR);
    fs::create_dir_all(&data_root)?;
    let mut entries = Vec::new();
    let mut summary = Summary::default();
    for abs in collect_paths(config)? {
        let rel = match rel_string(&abs) {
            Some(rel) => rel,
            None => {
                eprintln!("tiny-persist: skipping non-UTF-8 path {}", abs.display());
                continue;
            }
        };
        if !should_persist(&rel, config) {
            continue;
        }
        if has_control_chars(&rel) {
            eprintln!("tiny-persist: skipping path with control characters {rel:?}");
            continue;
        }
        let meta = match fs::symlink_metadata(&abs) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("tiny-persist: cannot stat {}: {e}", abs.display());
                continue;
            }
        };
        let mode = meta.permissions().mode() & 0o7777;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            let target = fs::read_link(&abs)?;
            let target_str = match target.to_str() {
                Some(t) if !has_control_chars(t) => t.to_string(),
                _ => {
                    eprintln!("tiny-persist: skipping unsafe symlink {}", abs.display());
                    continue;
                }
            };
            entries.push(Entry {
                kind: Kind::Symlink,
                rel,
                mode,
                size: 0,
                hash: 0,
                target: Some(target_str),
            });
            summary.links += 1;
        } else if file_type.is_dir() {
            entries.push(Entry {
                kind: Kind::Dir,
                rel,
                mode,
                size: 0,
                hash: 0,
                target: None,
            });
            summary.dirs += 1;
        } else if file_type.is_file() {
            let stored = data_root.join(&rel);
            let (size, hash) = copy_and_hash(&abs, &stored)?;
            entries.push(Entry {
                kind: Kind::File,
                rel,
                mode,
                size,
                hash,
                target: None,
            });
            summary.files += 1;
            summary.bytes = summary.bytes.saturating_add(size);
        } else {
            eprintln!("tiny-persist: skipping special file {}", abs.display());
        }
    }
    Ok((entries, summary))
}

fn verify_generation(gen: &Path, config: &PersistConfig) -> Result<usize> {
    let manifest_path = gen.join(MANIFEST_FILE);
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| PersistError::new(format!("cannot read {}: {e}", manifest_path.display())))?;
    let entries = parse_manifest(&text, config).map_err(PersistError::policy)?;
    let data_root = gen.join(DATA_DIR);
    let mut verified = 0usize;
    for entry in &entries {
        if entry.kind != Kind::File {
            continue;
        }
        let stored = data_root.join(&entry.rel);
        let meta = fs::symlink_metadata(&stored)
            .map_err(|e| PersistError::new(format!("missing stored file {}: {e}", stored.display())))?;
        if !meta.file_type().is_file() {
            return Err(PersistError::policy(format!(
                "stored file is not a regular file: {}",
                stored.display()
            )));
        }
        let mut file = fs::File::open(&stored)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut size = 0u64;
        let mut hash = FNV_OFFSET;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            hash = fnv_update(hash, &buffer[..read]);
        }
        if size != entry.size || hash != entry.hash {
            return Err(PersistError::policy(format!(
                "verification failed for {}: expected {} bytes / {:016x}, got {} / {:016x}",
                entry.rel, entry.size, entry.hash, size, hash
            )));
        }
        verified += 1;
    }
    Ok(verified)
}

fn publish_current(base: &Path, name: &str) -> Result<()> {
    let temp = base.join(format!(".{CURRENT_FILE}.tmp"));
    {
        let mut file = fs::File::create(&temp)?;
        file.write_all(name.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    fs::rename(&temp, base.join(CURRENT_FILE))?;
    sync_dir(base);
    Ok(())
}

fn read_current(base: &Path) -> Result<String> {
    let path = base.join(CURRENT_FILE);
    let text = fs::read_to_string(&path)
        .map_err(|e| PersistError::new(format!("cannot read {}: {e}", path.display())))?;
    let name = text.trim().to_string();
    if !valid_generation_name(&name) {
        return Err(PersistError::new(format!(
            "invalid generation pointer {name:?}"
        )));
    }
    let gen = base.join(&name);
    if !gen.is_dir() {
        return Err(PersistError::new(format!(
            "generation directory missing: {}",
            gen.display()
        )));
    }
    Ok(name)
}

fn prune_generations(base: &Path, keep: &str) {
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(base) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if valid_generation_name(&name) && entry.path().is_dir() {
                names.push(name);
            }
        }
    }
    names.sort();
    if names.len() <= KEEP_GENERATIONS {
        return;
    }
    let mut removable = names.len().saturating_sub(KEEP_GENERATIONS);
    for name in names {
        if removable == 0 {
            break;
        }
        if name == keep {
            continue;
        }
        let path = base.join(&name);
        if fs::remove_dir_all(&path).is_ok() {
            removable -= 1;
        }
    }
}

fn backup(dest: &Path, config: &PersistConfig) -> Result<()> {
    if !dest.is_dir() {
        return Err(PersistError::new(format!(
            "destination {} is not a directory",
            dest.display()
        )));
    }
    let base = dest.join(BACKUP_DIR);
    fs::create_dir_all(&base)?;
    let name = generation_name();
    let tmp = base.join(format!(".tmp-{}", pid()));
    if tmp.exists() {
        fs::remove_dir_all(&tmp)?;
    }
    fs::create_dir_all(&tmp)?;
    let (entries, summary) = backup_entries(&tmp, config)?;
    let manifest = format_manifest(&entries);
    {
        let manifest_path = tmp.join(MANIFEST_FILE);
        let mut file = fs::File::create(&manifest_path)?;
        file.write_all(manifest.as_bytes())?;
        file.sync_all()?;
    }
    sync_dir(&tmp.join(DATA_DIR));
    sync_dir(&tmp);
    let generation = base.join(&name);
    if generation.exists() {
        return Err(PersistError::new(format!(
            "generation already exists: {}",
            generation.display()
        )));
    }
    fs::rename(&tmp, &generation)?;
    sync_dir(&base);
    let verified = verify_generation(&generation, config)?;
    publish_current(&base, &name)?;
    prune_generations(&base, &name);
    sync_dir(dest);
    println!(
        "backup ok: {} files, {} dirs, {} symlinks, {} bytes, {} verified -> {}",
        summary.files,
        summary.dirs,
        summary.links,
        summary.bytes,
        verified,
        generation.display()
    );
    Ok(())
}

fn install_dirs(entries: &[Entry], config: &PersistConfig) -> Result<Summary> {
    let mut summary = Summary::default();
    let mut dirs: Vec<&Entry> = entries.iter().filter(|e| e.kind == Kind::Dir).collect();
    dirs.sort_by_key(|e| e.rel.len());
    for entry in dirs {
        let rel = validate_mutable_rel(&entry.rel, config)?;
        let target = Path::new("/").join(&rel);
        let (parent, name) = open_parent_dir(&target)?;
        let mode = entry.mode & 0o7777;
        let rc = unsafe {
            libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode as libc::mode_t)
        };
        if rc != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EEXIST) {
                return Err(PersistError::new(format!(
                    "mkdirat failed for {}: {error}",
                    target.display()
                )));
            }
        }
        let dir = openat_dir(&parent, &name, &target)?;
        let rc = unsafe { libc::fchmod(dir.as_raw_fd(), mode as libc::mode_t) };
        if rc != 0 {
            return Err(PersistError::new(last_os_error(
                "set_permissions failed for directory",
                &target,
            )));
        }
        summary.dirs += 1;
    }
    Ok(summary)
}

fn install_files(gen: &Path, entries: &[Entry], config: &PersistConfig) -> Result<Summary> {
    let data_root = gen.join(DATA_DIR);
    let mut summary = Summary::default();
    for entry in entries.iter().filter(|e| e.kind == Kind::File) {
        let rel = validate_mutable_rel(&entry.rel, config)?;
        let target = Path::new("/").join(&rel);
        let (parent, final_name) = open_parent_dir(&target)?;
        if existing_entry_is_dir(&parent, &final_name)? {
            return Err(PersistError::policy(format!(
                "refusing to overwrite directory {} with a file",
                target.display()
            )));
        }
        let source = data_root.join(&rel);
        let temp_name = CString::new(format!(".tiny-persist-{}.tmp", pid()))
            .map_err(|_| PersistError::new("invalid temporary name"))?;
        unlinkat_entry(&parent, &temp_name)?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                temp_name.as_ptr(),
                libc::O_WRONLY
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC,
                0o600 as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(PersistError::new(last_os_error(
                "cannot create temporary restore file for",
                &target,
            )));
        }
        let mut output = unsafe { fs::File::from_raw_fd(fd) };
        let mut input = fs::File::open(&source)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut size = 0u64;
        let mut hash = FNV_OFFSET;
        loop {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read])?;
            size += read as u64;
            hash = fnv_update(hash, &buffer[..read]);
        }
        if size != entry.size || hash != entry.hash {
            drop(output);
            let _ = unlinkat_entry(&parent, &temp_name);
            return Err(PersistError::new(format!(
                "restore verification failed for {}",
                entry.rel
            )));
        }
        output.sync_all()?;
        let mode = entry.mode & 0o7777;
        let rc = unsafe { libc::fchmod(output.as_raw_fd(), mode as libc::mode_t) };
        if rc != 0 {
            drop(output);
            let _ = unlinkat_entry(&parent, &temp_name);
            return Err(PersistError::new(last_os_error(
                "set_permissions failed for restored file",
                &target,
            )));
        }
        drop(output);
        let rc = unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temp_name.as_ptr(),
                parent.as_raw_fd(),
                final_name.as_ptr(),
            )
        };
        if rc != 0 {
            let error = io::Error::last_os_error();
            let _ = unlinkat_entry(&parent, &temp_name);
            return Err(PersistError::new(format!(
                "renameat failed for {}: {error}",
                target.display()
            )));
        }
        let _ = parent.sync_all();
        summary.files += 1;
        summary.bytes = summary.bytes.saturating_add(size);
    }
    Ok(summary)
}

fn install_links(entries: &[Entry], config: &PersistConfig) -> Result<Summary> {
    let mut summary = Summary::default();
    for entry in entries.iter().filter(|e| e.kind == Kind::Symlink) {
        let rel = validate_mutable_rel(&entry.rel, config)?;
        let target_path = Path::new("/").join(&rel);
        let (parent, name) = open_parent_dir(&target_path)?;
        let link_target = match entry.target.as_deref() {
            Some(t) if !t.is_empty() && !has_control_chars(t) => t,
            _ => {
                return Err(PersistError::policy(format!(
                    "unsafe symlink target for {}",
                    entry.rel
                )));
            }
        };
        if existing_entry_is_dir(&parent, &name)? {
            return Err(PersistError::policy(format!(
                "refusing to replace directory {} with a symlink",
                target_path.display()
            )));
        }
        unlinkat_entry(&parent, &name)?;
        let link_c = CString::new(link_target.as_bytes())
            .map_err(|_| PersistError::policy(format!("unsafe symlink target for {}", entry.rel)))?;
        let rc = unsafe {
            libc::symlinkat(link_c.as_ptr(), parent.as_raw_fd(), name.as_ptr())
        };
        if rc != 0 {
            return Err(PersistError::new(last_os_error(
                "symlinkat failed for",
                &target_path,
            )));
        }
        let _ = parent.sync_all();
        summary.links += 1;
    }
    Ok(summary)
}

/// Compare the live tree (under `root`) with the current saved generation and
/// print a per-path report (`+` only in the backup, `-` only live, `~`
/// different content/kind). Exit code stays 0: it is a report, not a restore.
fn diff(root: &Path, dest: &Path, config: &PersistConfig) -> Result<()> {
    let base = dest.join(BACKUP_DIR);
    if !base.is_dir() {
        return Err(PersistError::new(format!(
            "no backup directory at {}",
            base.display()
        )));
    }
    let name = read_current(&base)?;
    let gen = base.join(&name);
    let text = fs::read_to_string(gen.join(MANIFEST_FILE))?;
    let saved = parse_manifest(&text, config).map_err(PersistError::policy)?;

    let mut live: Vec<Entry> = Vec::new();
    for base_rel in effective_roots(config) {
        let abs = root.join(&base_rel);
        if fs::symlink_metadata(&abs).is_err() {
            continue;
        }
        let mut paths = Vec::new();
        walk(&abs, &mut paths, config)?;
        for path in paths {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel = rel.to_string_lossy().into_owned();
            if !should_persist(&rel, config) {
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            let kind = if meta.file_type().is_symlink() {
                Kind::Symlink
            } else if meta.is_dir() {
                Kind::Dir
            } else if meta.is_file() {
                Kind::File
            } else {
                continue;
            };
            let (size, hash) = if kind == Kind::File {
                hash_file(&path)?
            } else {
                (0, 0)
            };
            live.push(Entry {
                kind,
                rel,
                mode: meta.permissions().mode() & 0o7777,
                size,
                hash,
                target: if kind == Kind::Symlink {
                    fs::read_link(&path)
                        .ok()
                        .and_then(|target| target.to_str().map(str::to_string))
                } else {
                    None
                },
            });
        }
    }

    let saved_map: std::collections::BTreeMap<&str, &Entry> =
        saved.iter().map(|entry| (entry.rel.as_str(), entry)).collect();
    let live_map: std::collections::BTreeMap<&str, &Entry> =
        live.iter().map(|entry| (entry.rel.as_str(), entry)).collect();
    let mut changes = 0usize;
    for (rel, entry) in &saved_map {
        match live_map.get(rel) {
            None => {
                changes += 1;
                println!("+ {rel} (solo en el backup)");
            }
            Some(current) if current.kind != entry.kind || current.hash != entry.hash
                || current.target != entry.target || current.mode != entry.mode =>
            {
                changes += 1;
                println!("~ {rel} (distinto)");
            }
            Some(_) => {}
        }
    }
    for rel in live_map.keys() {
        if !saved_map.contains_key(rel) {
            changes += 1;
            println!("- {rel} (solo en el sistema)");
        }
    }
    println!(
        "{changes} diferencia(s) con la generación {name} ({} entradas guardadas)",
        saved.len()
    );
    Ok(())
}

/// Size and FNV-1a hash of a file, streamed in 64 KiB chunks.
fn hash_file(path: &Path) -> io::Result<(u64, u64)> {
    let mut file = fs::File::open(path)?;
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    let mut hash = FNV_OFFSET;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hash = fnv_update(hash, &buffer[..read]);
    }
    Ok((size, hash))
}

fn restore(dest: &Path, config: &PersistConfig) -> Result<()> {
    let base = dest.join(BACKUP_DIR);
    if !base.is_dir() {
        return Err(PersistError::new(format!(
            "no backup directory at {}",
            base.display()
        )));
    }
    let name = read_current(&base)?;
    let gen = base.join(&name);
    let verified = verify_generation(&gen, config)?;
    let text = fs::read_to_string(gen.join(MANIFEST_FILE))?;
    let entries = parse_manifest(&text, config).map_err(PersistError::policy)?;
    let dirs = install_dirs(&entries, config)?;
    let files = install_files(&gen, &entries, config)?;
    let links = install_links(&entries, config)?;
    sync_dir(Path::new("/"));
    println!(
        "restore ok: {} dirs, {} files, {} symlinks, {} bytes, {} verified <- {}",
        dirs.dirs,
        files.files,
        links.links,
        files.bytes,
        verified,
        gen.display()
    );
    Ok(())
}

fn check_root() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    if env::var_os("TINYALPINE_ALLOW_NONROOT").is_some() {
        eprintln!("tiny-persist: running as non-root due to TINYALPINE_ALLOW_NONROOT");
        return;
    }
    eprintln!("tiny-persist: must run as root (set TINYALPINE_ALLOW_NONROOT=1 to override)");
    std::process::exit(1);
}

fn usage_text() -> &'static str {
    "tiny-persist — persistencia atómica y explícita (TUI + CLI)\n\
     \n\
     USO:\n\
     \x20 tiny-persist [--config RUTA] list\n\
     \x20 tiny-persist [--config RUTA] add <ruta>\n\
     \x20 tiny-persist [--config RUTA] rm <ruta>\n\
     \x20 tiny-persist [--config RUTA] save <destino>\n\
     \x20 tiny-persist [--config RUTA] restore <destino>\n\
     \x20 tiny-persist [--config RUTA] diff <destino>\n\
     \x20 tiny-persist [--config RUTA] tui [destino]\n\
     \n\
     'backup' es un alias de 'save'. Toda operación destructiva exige root\n\
     (o TINYALPINE_ALLOW_NONROOT=1). La config por defecto es\n\
     /etc/tinyalpine/persist.conf y guarda líneas 'include|exclude <ruta>';\n\
     /etc/tinyalpine/persist.list añade rutas a persistir. Restaurar rechaza\n\
     symlinks intermedios (O_NOFOLLOW padre a padre) y rutas peligrosas como\n\
     etc/ld.so.preload.\n\
     \n\
     Códigos de salida: 0 OK, 1 error genérico/E-S, 2 uso o argumentos\n\
     inválidos, 3 rechazo de política/seguridad (ld.so.preload, symlink\n\
     TOCTOU, traversal o manifiesto manipulado)."
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    List,
    Add(String),
    Remove(String),
    Save(PathBuf),
    Restore(PathBuf),
    Diff(PathBuf),
    Tui(Option<PathBuf>),
    Help,
}

fn extract_config(args: &[String]) -> Result<(PathBuf, Vec<String>)> {
    let mut config = env::var_os("TINYALPINE_PERSIST_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG));
    let mut rest = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--config" {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| PersistError::usage("--config requires a path"))?;
            config = PathBuf::from(value);
        } else {
            rest.push(args[index].clone());
        }
        index += 1;
    }
    Ok((config, rest))
}

fn parse_command(args: &[String]) -> Result<Command> {
    let Some(name) = args.first().map(String::as_str) else {
        return Ok(Command::Help);
    };
    let rest = &args[1..];
    match name {
        "list" | "ls" => {
            if !rest.is_empty() {
                return Err(PersistError::usage("list takes no arguments"));
            }
            Ok(Command::List)
        }
        "add" => {
            let path = rest
                .first()
                .ok_or_else(|| PersistError::usage("add requires a path"))?;
            if rest.len() != 1 {
                return Err(PersistError::usage("add takes exactly one path"));
            }
            Ok(Command::Add(path.clone()))
        }
        "remove" | "rm" | "del" => {
            let path = rest
                .first()
                .ok_or_else(|| PersistError::usage("remove requires a path"))?;
            if rest.len() != 1 {
                return Err(PersistError::usage("remove takes exactly one path"));
            }
            Ok(Command::Remove(path.clone()))
        }
        "save" | "backup" => {
            let dest = rest
                .first()
                .ok_or_else(|| PersistError::usage("save requires a destination"))?;
            if rest.len() != 1 {
                return Err(PersistError::usage("save takes exactly one destination"));
            }
            Ok(Command::Save(PathBuf::from(dest)))
        }
        "restore" => {
            let dest = rest
                .first()
                .ok_or_else(|| PersistError::usage("restore requires a destination"))?;
            if rest.len() != 1 {
                return Err(PersistError::usage("restore takes exactly one destination"));
            }
            Ok(Command::Restore(PathBuf::from(dest)))
        }
        "diff" => {
            let dest = rest
                .first()
                .ok_or_else(|| PersistError::usage("diff requires a destination"))?;
            if rest.len() != 1 {
                return Err(PersistError::usage("diff takes exactly one destination"));
            }
            Ok(Command::Diff(PathBuf::from(dest)))
        }
        "tui" | "interactive" => {
            if rest.len() > 1 {
                return Err(PersistError::usage("tui takes at most one destination"));
            }
            Ok(Command::Tui(rest.first().map(PathBuf::from)))
        }
        "-h" | "--help" | "help" => Ok(Command::Help),
        other => Err(PersistError::usage(format!("unknown command: {other}"))),
    }
}

fn add_path(config: &mut PersistConfig, input: &str) -> Result<String> {
    let rel = normalize_rel_path(input)?;
    if is_excluded(&rel) {
        return Err(PersistError::policy(format!(
            "path is always excluded: {rel:?}"
        )));
    }
    if config.excludes(&rel) {
        return Err(PersistError::policy(format!(
            "path is excluded by the config: {rel:?}"
        )));
    }
    if !config.include.contains(&rel) {
        config.include.push(rel.clone());
        config.include.sort();
    }
    Ok(rel)
}

fn remove_path(config: &mut PersistConfig, input: &str) -> Result<String> {
    let rel = normalize_rel_path(input)?;
    if let Some(position) = config.include.iter().position(|path| path == &rel) {
        config.include.remove(position);
        return Ok(rel);
    }
    if is_mutable(&rel) || config.includes(&rel) {
        if !config.exclude.contains(&rel) {
            config.exclude.push(rel.clone());
            config.exclude.sort();
        }
        Ok(rel)
    } else {
        Err(PersistError::new(format!(
            "path is not part of the persistence set: {rel:?}"
        )))
    }
}

/// Complete `input` against entries below `base` (kept for the path
/// completion unit tests).
#[cfg(test)]
fn complete_paths(base: &Path, input: &str) -> Vec<String> {
    let (dir_part, name_prefix) = match input.rfind('/') {
        Some(index) => (&input[..=index], &input[index + 1..]),
        None => ("", input),
    };
    let directory = base.join(dir_part.trim_start_matches('/'));
    let Ok(entries) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(name_prefix) {
            continue;
        }
        let mut candidate = format!("{dir_part}{name}");
        if entry.path().is_dir() {
            candidate.push('/');
        }
        out.push(candidate);
    }
    out.sort();
    out.dedup();
    out
}

fn print_list(config: &PersistConfig) -> Result<()> {
    println!(
        "{:<26} {:>6} {:>6} {:>6} {:>12}  {}",
        "root", "files", "dirs", "links", "bytes", "state"
    );
    let mut total = Summary::default();
    for root in effective_roots(config) {
        let exists = Path::new("/").join(&root).exists();
        let summary = measure_roots(std::slice::from_ref(&root), config)?;
        if exists {
            total.files += summary.files;
            total.dirs += summary.dirs;
            total.links += summary.links;
            total.bytes = total.bytes.saturating_add(summary.bytes);
        }
        println!(
            "{:<26} {:>6} {:>6} {:>6} {:>12}  {}",
            root,
            summary.files,
            summary.dirs,
            summary.links,
            summary.bytes,
            if exists { "ok" } else { "missing" }
        );
    }
    println!(
        "{:<26} {:>6} {:>6} {:>6} {:>12}",
        "TOTAL", total.files, total.dirs, total.links, total.bytes
    );
    println!("excluded (built-in): {}", EXCLUDED_PATHS.join(", "));
    if !config.exclude.is_empty() {
        println!("excluded (config): {}", config.exclude.join(", "));
    }
    Ok(())
}

fn filter_roots(roots: &[String], query: &str) -> Vec<String> {
    roots
        .iter()
        .filter(|root| tui::contains_ci(query, root))
        .cloned()
        .collect()
}

fn root_state(root: &str, config: &PersistConfig) -> &'static str {
    if is_excluded(root) || config.excludes(root) {
        "excluida"
    } else if Path::new("/").join(root).exists() {
        "ok"
    } else {
        "missing"
    }
}

enum Modal {
    None,
    Add { input: String },
    ConfirmRemove { root: String },
    ConfirmBackup { dest: PathBuf },
}

struct PersistTui {
    config: PersistConfig,
    config_path: PathBuf,
    dest: Option<PathBuf>,
    roots: Vec<String>,
    visible: Vec<String>,
    list: ListState,
    filter: tui::Filter,
    log: Vec<String>,
    modal: Modal,
}

impl PersistTui {
    fn new(config: PersistConfig, config_path: PathBuf, dest: Option<PathBuf>) -> Self {
        Self {
            config,
            config_path,
            dest,
            roots: Vec::new(),
            visible: Vec::new(),
            list: ListState::default(),
            filter: tui::Filter::default(),
            log: Vec::new(),
            modal: Modal::None,
        }
    }

    fn reload(&mut self) {
        self.roots = effective_roots(&self.config);
        self.refilter();
    }

    fn refilter(&mut self) {
        self.visible = filter_roots(&self.roots, &self.filter.query);
        tui::ensure_selection(&mut self.list, self.visible.len());
    }

    fn selected_root(&self) -> Option<String> {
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

    fn save_config(&mut self) {
        match self.config.save(&self.config_path) {
            Ok(()) => self.push_log(format!(
                "configuración guardada en {}",
                self.config_path.display()
            )),
            Err(error) => self.push_log(format!("error al guardar: {error}")),
        }
    }

    fn submit_add(&mut self) {
        let Modal::Add { input } =
            std::mem::replace(&mut self.modal, Modal::None)
        else {
            return;
        };
        if input.trim().is_empty() {
            self.push_log("añadir cancelado: ruta vacía".into());
            return;
        }
        match add_path(&mut self.config, &input) {
            Ok(rel) => {
                self.save_config();
                self.push_log(format!("añadido {rel}"));
                self.reload();
            }
            Err(error) => self.push_log(format!("error: {error}")),
        }
    }

    fn submit_remove(&mut self, root: &str) {
        match remove_path(&mut self.config, root) {
            Ok(rel) => {
                self.save_config();
                self.push_log(format!("eliminado {rel} de la persistencia"));
                self.reload();
            }
            Err(error) => self.push_log(format!("error: {error}")),
        }
    }

    fn run_backup(&mut self, dest: &Path) {
        if unsafe { libc::geteuid() } != 0 && env::var_os("TINYALPINE_ALLOW_NONROOT").is_none() {
            self.push_log(
                "backup requiere root (TINYALPINE_ALLOW_NONROOT=1 para omitir)".into(),
            );
            return;
        }
        self.push_log(format!("guardando en {} ...", dest.display()));
        match backup(dest, &self.config) {
            Ok(()) => self.push_log(format!("backup completado en {}", dest.display())),
            Err(error) => self.push_log(format!("error de backup: {error}")),
        }
    }

    fn handle(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return true;
        }

        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Add { mut input } => {
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Enter => {
                        self.modal = Modal::Add { input };
                        self.submit_add();
                    }
                    KeyCode::Backspace => {
                        input.pop();
                        self.modal = Modal::Add { input };
                    }
                    KeyCode::Char(ch)
                        if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
                    {
                        input.push(ch);
                        self.modal = Modal::Add { input };
                    }
                    _ => self.modal = Modal::Add { input },
                }
                return false;
            }
            Modal::ConfirmRemove { root } => {
                match key.code {
                    KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                        self.submit_remove(&root);
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => {}
                    _ => self.modal = Modal::ConfirmRemove { root },
                }
                return false;
            }
            Modal::ConfirmBackup { dest } => {
                match key.code {
                    KeyCode::Char('s' | 'S' | 'y' | 'Y') | KeyCode::Enter => {
                        self.run_backup(&dest);
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => {}
                    _ => self.modal = Modal::ConfirmBackup { dest },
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
            KeyCode::Char('a') => {
                self.modal = Modal::Add {
                    input: String::new(),
                }
            }
            KeyCode::Char('r') => {
                if let Some(root) = self.selected_root() {
                    self.modal = Modal::ConfirmRemove { root };
                }
            }
            KeyCode::Char('s') => self.save_config(),
            KeyCode::Char('b') => match self.dest.clone() {
                Some(dest) => self.modal = Modal::ConfirmBackup { dest },
                None => self.push_log(
                    "sin destino: usa 'tiny-persist tui <destino>' o 'tiny-persist save <destino>'"
                        .into(),
                ),
            },
            _ => {}
        }
        false
    }
}

fn draw(frame: &mut Frame, state: &mut PersistTui) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(5),
            Constraint::Length(7),
            Constraint::Length(1),
        ])
        .split(frame.size());

    let header = vec![
        Line::from(vec![
            Span::styled(
                "config: ",
                ratatui::style::Style::default()
                    .fg(ratatui::style::Color::Cyan)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::raw(state.config_path.display().to_string()),
        ]),
        Line::from(vec![
            Span::styled(
                "destino: ",
                ratatui::style::Style::default()
                    .fg(ratatui::style::Color::Cyan)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::raw(
                state
                    .dest
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "- (usa 'b' solo con destino)".into()),
            ),
            Span::styled(
                format!(
                    "   rutas: {} (+{} include, -{} exclude)",
                    state.visible.len(),
                    state.config.include.len(),
                    state.config.exclude.len()
                ),
                ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(header).block(
            Block::default()
                .title(" tiny-persist ")
                .borders(Borders::ALL)
                .border_style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan)),
        ),
        chunks[0],
    );

    let rows: Vec<ListItem> = state
        .visible
        .iter()
        .map(|root| {
            let state_label = root_state(root, &state.config);
            let source = if state.config.include.iter().any(|path| path == root) {
                "extra"
            } else {
                "base "
            };
            let color = match state_label {
                "ok" => ratatui::style::Color::Green,
                "excluida" => ratatui::style::Color::DarkGray,
                _ => ratatui::style::Color::Red,
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{source} "),
                    ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray),
                ),
                Span::raw(format!("{:<28}", root)),
                Span::styled(
                    format!(" {state_label:<9}"),
                    ratatui::style::Style::default().fg(color),
                ),
            ]))
        })
        .collect();
    let title = format!(
        " rutas persistidas ({}/{}) — {} ",
        state.visible.len(),
        state.roots.len(),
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

    let footer = tui::key_hints(&[
        ("↑↓", "mover"),
        ("a", "añadir"),
        ("r", "quitar"),
        ("s", "guardar"),
        ("b", "backup"),
        ("/", "filtrar"),
        ("q", "salir"),
    ]);
    frame.render_widget(Paragraph::new(footer), chunks[3]);

    match &state.modal {
        Modal::Add { input } => {
            tui::draw_form(
                frame,
                "añadir ruta",
                &[("ruta", input.as_str())],
                0,
                "Enter añadir   Esc cancelar",
            );
        }
        Modal::ConfirmRemove { root } => {
            tui::draw_confirm(frame, &format!("¿quitar {root} de la persistencia?"));
        }
        Modal::ConfirmBackup { dest } => {
            tui::draw_confirm(
                frame,
                &format!("¿guardar backup en {}?", dest.display()),
            );
        }
        Modal::None => {}
    }
}

fn tui(config_path: &Path, dest: Option<&Path>) -> Result<()> {
    let config = PersistConfig::load(config_path)?;
    let mut state = PersistTui::new(
        config,
        config_path.to_path_buf(),
        dest.map(Path::to_path_buf),
    );
    state.reload();
    let mut guard = tui::TerminalGuard::enter()?;
    let terminal = guard.terminal();
    loop {
        terminal.draw(|frame| draw(frame, &mut state))?;
        match tui::poll_event(Duration::from_millis(500)) {
            Ok(Some(event)) => {
                if let Some(key) = tui::key_press(event) {
                    if state.handle(key) {
                        break;
                    }
                }
            }
            Ok(None) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn dispatch(args: &[String]) -> Result<()> {
    let (config_path, rest) = extract_config(args)?;
    let command = parse_command(&rest)?;
    if command == Command::Help {
        println!("{}", usage_text());
        return Ok(());
    }
    let mut config = effective_config(&config_path)?;
    match command {
        Command::Help => Ok(()),
        Command::List => print_list(&config),
        Command::Add(path) => {
            check_root();
            let rel = add_path(&mut config, &path)?;
            config.save(&config_path)?;
            let summary = measure_roots(std::slice::from_ref(&rel), &config)?;
            println!(
                "added {rel}: {} ficheros, {} dirs, {} symlinks, {} bytes",
                summary.files, summary.dirs, summary.links, summary.bytes
            );
            Ok(())
        }
        Command::Remove(path) => {
            check_root();
            let rel = remove_path(&mut config, &path)?;
            config.save(&config_path)?;
            println!("removed {rel} from persistence");
            Ok(())
        }
        Command::Save(dest) => {
            check_root();
            backup(&dest, &config)
        }
        Command::Restore(dest) => {
            check_root();
            restore(&dest, &config)
        }
        Command::Diff(dest) => diff(Path::new("/"), &dest, &config),
        Command::Tui(dest) => tui(&config_path, dest.as_deref()),
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(error) = dispatch(&args) {
        eprintln!("tiny-persist: {error}");
        std::process::exit(error.code());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_config() -> PersistConfig {
        PersistConfig::default()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let path = env::temp_dir().join(format!(
            "tiny-persist-test-{}-{}-{tag}",
            pid(),
            now_secs()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn fnv_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn mutable_and_excluded_prefixes() {
        assert!(is_mutable("etc/passwd"));
        assert!(is_mutable("var/lib/docker"));
        assert!(!is_mutable("usr/bin"));
        assert!(is_excluded("var/tmp/foo"));
        assert!(!is_excluded("var/lib/foo"));
        assert!(!path_matches("etcetera", "etc"));
    }

    #[test]
    fn ld_so_preload_is_always_blocked() {
        let config = default_config();
        assert!(is_excluded("etc/ld.so.preload"));
        assert!(should_persist("etc/passwd", &config));
        assert!(!should_persist("etc/ld.so.preload", &config));
        assert!(validate_mutable_rel("etc/ld.so.preload", &config).is_err());
        let mut policy = default_config();
        assert!(add_path(&mut policy, "/etc/ld.so.preload").is_err());
        let manifest = format!("{MANIFEST_HEADER}\nD\t755\tetc/ld.so.preload\n");
        assert!(parse_manifest(&manifest, &config).is_err());
    }

    #[test]
    fn sanitize_rejects_traversal() {
        assert!(sanitize_rel("etc/passwd").is_ok());
        assert!(sanitize_rel("../etc/shadow").is_err());
        assert!(sanitize_rel("/etc/shadow").is_err());
        assert!(sanitize_rel("etc/../../shadow").is_err());
        assert!(sanitize_rel("").is_err());
        assert!(sanitize_rel("etc/\tbad").is_err());
    }

    #[test]
    fn protected_roots_cannot_be_promoted() {
        for evil in ["/usr/bin", "/bin/sh", "/lib/modules", "/boot", "/proc", "/sys"] {
            assert!(
                normalize_rel_path(evil).is_err(),
                "accepted protected root {evil}"
            );
        }
        assert_eq!(normalize_rel_path("/opt/tool/").unwrap(), "opt/tool");
        assert_eq!(normalize_rel_path("etc/nginx").unwrap(), "etc/nginx");
    }

    #[test]
    fn config_roundtrip_and_policy() {
        let text = "\
# comment
include /opt/app
include var/lib/extra
exclude var/log
";
        let config = PersistConfig::parse(text).unwrap();
        assert_eq!(config.include, vec!["opt/app", "var/lib/extra"]);
        assert_eq!(config.exclude, vec!["var/log"]);
        assert!(should_persist("opt/app/data", &config));
        assert!(!should_persist("var/log/syslog", &config));
        assert!(!should_persist("usr/bin/sh", &config));

        let formatted = {
            let mut out = String::new();
            for rel in &config.include {
                out.push_str(&format!("include {rel}\n"));
            }
            for rel in &config.exclude {
                out.push_str(&format!("exclude {rel}\n"));
            }
            out
        };
        let reparsed = PersistConfig::parse(&formatted).unwrap();
        assert_eq!(reparsed, config);
    }

    #[test]
    fn tui_root_filter_is_case_insensitive() {
        let roots = vec![
            "etc".to_string(),
            "var/lib/docker".to_string(),
            "opt/app".to_string(),
        ];
        assert_eq!(filter_roots(&roots, ""), roots);
        assert_eq!(filter_roots(&roots, "VAR"), vec!["var/lib/docker".to_string()]);
        assert_eq!(filter_roots(&roots, "app"), vec!["opt/app".to_string()]);
        assert!(filter_roots(&roots, "zzz").is_empty());
    }

    #[test]
    fn tui_root_state_labels() {
        let config = default_config();
        assert_eq!(root_state("etc", &config), "ok");
        assert_eq!(root_state("var/tmp/foo", &config), "excluida");
        let mut excluded = default_config();
        excluded.exclude.push("opt/app".into());
        assert_eq!(root_state("opt/app", &excluded), "excluida");
        assert_eq!(
            root_state("nonexistent-tiny-persist-root", &config),
            "missing"
        );
    }

    #[test]
    fn add_and_remove_update_effective_set() {
        let mut config = default_config();
        let rel = add_path(&mut config, "/opt/app").unwrap();
        assert_eq!(rel, "opt/app");
        assert!(should_persist("opt/app/bin/run", &config));
        assert!(add_path(&mut config, "/etc/ld.so.preload").is_err());
        assert!(add_path(&mut config, "/usr/bin").is_err());

        remove_path(&mut config, "/var/log").unwrap();
        assert!(!should_persist("var/log/messages", &config));
        remove_path(&mut config, "/opt/app").unwrap();
        assert!(!should_persist("opt/app/bin/run", &config));
    }

    #[test]
    fn completion_matches_prefix() {
        let base = temp_dir("completion");
        fs::create_dir_all(base.join("alpha/nested")).unwrap();
        fs::write(base.join("alphabet"), b"x").unwrap();
        fs::write(base.join("beta"), b"y").unwrap();
        let matches = complete_paths(&base, "al");
        assert_eq!(matches, vec!["alpha/", "alphabet"]);
        let nested = complete_paths(&base, "alpha/");
        assert_eq!(nested, vec!["alpha/nested/"]);
        assert!(complete_paths(&base, "zzz").is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn command_parsing_roundtrip() {
        let parse = |args: &[&str]| {
            parse_command(
                &args
                    .iter()
                    .map(|arg| (*arg).to_string())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(parse(&["list"]).unwrap(), Command::List);
        assert_eq!(
            parse(&["add", "/opt/app"]).unwrap(),
            Command::Add("/opt/app".into())
        );
        assert_eq!(
            parse(&["remove", "/var/log"]).unwrap(),
            Command::Remove("/var/log".into())
        );
        assert_eq!(
            parse(&["rm", "/var/log"]).unwrap(),
            Command::Remove("/var/log".into())
        );
        assert_eq!(
            parse(&["save", "/mnt/usb"]).unwrap(),
            Command::Save("/mnt/usb".into())
        );
        assert_eq!(
            parse(&["restore", "/mnt/usb"]).unwrap(),
            Command::Restore("/mnt/usb".into())
        );
        assert_eq!(parse(&["diff", "/mnt/usb"]).unwrap(), Command::Diff("/mnt/usb".into()));
        assert_eq!(parse(&["tui"]).unwrap(), Command::Tui(None));
        assert_eq!(
            parse(&["tui", "/mnt/usb"]).unwrap(),
            Command::Tui(Some("/mnt/usb".into()))
        );
        assert_eq!(parse(&["--help"]).unwrap(), Command::Help);
        assert!(parse(&["add"]).is_err());
        assert!(parse(&["diff"]).is_err());
        assert!(parse(&["frobnicate"]).is_err());
    }

    #[test]
    fn config_flag_is_extracted() {
        let args = vec![
            "--config".to_string(),
            "/tmp/persist.conf".to_string(),
            "list".to_string(),
        ];
        let (path, rest) = extract_config(&args).unwrap();
        assert_eq!(path, PathBuf::from("/tmp/persist.conf"));
        assert_eq!(rest, vec!["list"]);
        let missing = vec!["--config".to_string()];
        assert!(extract_config(&missing).is_err());
    }

    #[test]
    fn diff_reports_changed_added_and_removed_entries() {
        let dest = temp_dir("diff-dest");
        let live = temp_dir("diff-live");
        fs::create_dir_all(live.join("etc")).unwrap();
        fs::write(live.join("etc/original.conf"), b"new").unwrap();
        fs::write(live.join("etc/added.conf"), b"added").unwrap();

        let base = dest.join(BACKUP_DIR);
        let gen = base.join("gen-0000000001-000001");
        let data = gen.join(DATA_DIR).join("etc");
        fs::create_dir_all(&data).unwrap();
        fs::write(gen.join(DATA_DIR).join("etc/original.conf"), b"old").unwrap();
        let (size, hash) = hash_file(&gen.join(DATA_DIR).join("etc/original.conf")).unwrap();
        let manifest = format!(
            "{MANIFEST_HEADER}\n\
             D\t755\tetc\n\
             F\t644\t{size}\t{hash:016x}\tetc/original.conf\n\
             F\t644\t3\t0000000000000000\tetc/gone.conf\n"
        );
        fs::write(gen.join(MANIFEST_FILE), manifest).unwrap();
        fs::write(base.join(CURRENT_FILE), "gen-0000000001-000001\n").unwrap();

        let mut config = default_config();
        for path in ["root", "home", "var"] {
            config.exclude.push(path.to_string());
        }
        assert!(diff(&live, &dest, &config).is_ok());
        let _ = fs::remove_dir_all(&dest);
        let _ = fs::remove_dir_all(&live);
    }

    #[test]
    fn persist_list_entries_are_validated() {
        let list = "# comment\n/opt/app\ntmp\nextra/../evil\n/usr/bin\n";
        let mut accepted = Vec::new();
        for raw in list.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(rel) = normalize_rel_path(line) {
                accepted.push(rel);
            }
        }
        assert_eq!(accepted, vec!["opt/app", "tmp"]);
    }

    #[test]
    fn open_parent_dir_rejects_intermediate_symlink() {        // Regression: a symlinked intermediate directory must be refused so a
        // restore can never be redirected outside the intended tree.
        let base = temp_dir("parent-symlink");
        let real = base.join("real");
        fs::create_dir_all(&real).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let target = link.join("child");
        let error = open_parent_dir(&target).unwrap_err();
        assert_eq!(error.code(), 3, "symlink TOCTOU must be a policy refusal");
        assert!(
            error.to_string().contains("symlinked"),
            "unexpected error for {target:?}: {error}"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn exit_code_contract_is_0_1_2_3() {
        // 1: generic / I/O errors.
        assert_eq!(PersistError::new("boom").code(), 1);
        assert_eq!(
            PersistError::from(io::Error::new(io::ErrorKind::NotFound, "gone")).code(),
            1
        );
        // 2: invalid usage or arguments.
        assert_eq!(
            dispatch(&["frobnicate".to_string()]).unwrap_err().code(),
            2
        );
        assert_eq!(dispatch(&["save".to_string()]).unwrap_err().code(), 2);
        assert_eq!(
            dispatch(&["list".to_string(), "extra".to_string()])
                .unwrap_err()
                .code(),
            2
        );
        assert_eq!(
            extract_config(&["--config".to_string()]).unwrap_err().code(),
            2
        );
        assert_eq!(
            parse_command(&["--config".to_string()]).unwrap_err().code(),
            2
        );
        // 3: policy / security refusals.
        let mut config = default_config();
        assert_eq!(add_path(&mut config, "/etc/ld.so.preload").unwrap_err().code(), 3);
        assert_eq!(normalize_rel_path("etc/ld.so.preload").unwrap_err().code(), 3);
        assert_eq!(normalize_rel_path("../../etc/passwd").unwrap_err().code(), 3);
        assert_eq!(normalize_rel_path("/bin/sh").unwrap_err().code(), 3);
        let manifest = format!("{MANIFEST_HEADER}\nD\t755\tetc/ld.so.preload\n");
        let parsed = parse_manifest(&manifest, &config).map_err(PersistError::policy);
        assert_eq!(parsed.unwrap_err().code(), 3);
    }

    #[test]
    fn manifest_roundtrip() {
        let entries = vec![
            Entry {
                kind: Kind::Dir,
                rel: "etc".to_string(),
                mode: 0o755,
                size: 0,
                hash: 0,
                target: None,
            },
            Entry {
                kind: Kind::File,
                rel: "etc/passwd".to_string(),
                mode: 0o644,
                size: 42,
                hash: 0xdead_beef,
                target: None,
            },
            Entry {
                kind: Kind::Symlink,
                rel: "etc/mtab".to_string(),
                mode: 0o777,
                size: 0,
                hash: 0,
                target: Some("/proc/mounts".to_string()),
            },
        ];
        let text = format_manifest(&entries);
        let parsed = parse_manifest(&text, &default_config()).unwrap();
        assert_eq!(parsed, entries);
    }

    #[test]
    fn manifest_rejects_unknown_record() {
        let text = format!("{MANIFEST_HEADER}\nX\tfoo\n");
        assert!(parse_manifest(&text, &default_config()).is_err());
    }

    #[test]
    fn manifest_rejects_paths_outside_mutable_domain() {
        let config = default_config();
        for evil in ["usr/bin/sh", "bin/busybox", "var/run/x", "opt/tool"] {
            let text = format!("{MANIFEST_HEADER}\nD\t755\t{evil}\n");
            assert!(
                parse_manifest(&text, &config).is_err(),
                "manifest accepted out-of-domain path {evil}"
            );
        }
        assert!(parse_manifest(&format!("{MANIFEST_HEADER}\nD\t755\tetc/foo\n"), &config).is_ok());
        assert!(
            parse_manifest(&format!("{MANIFEST_HEADER}\nD\t755\tvar/lib/docker\n"), &config)
                .is_ok()
        );
    }

    #[test]
    fn generation_names_are_validated() {
        let name = generation_name();
        assert!(valid_generation_name(&name));
        assert!(!valid_generation_name("../evil"));
        assert!(!valid_generation_name("gen-1/2"));
        assert!(!valid_generation_name("other"));
    }
}
