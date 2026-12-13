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
use std::time::{SystemTime, UNIX_EPOCH};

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
];

#[derive(Debug)]
struct PersistError(String);

impl PersistError {
    fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<io::Error> for PersistError {
    fn from(e: io::Error) -> Self {
        Self(e.to_string())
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
/// characters; this additionally enforces the allowlist so a tampered
/// `MANIFEST` cannot write into `/usr`, `/bin`, `/etc/ld.so.preload`, etc.
fn validate_mutable_rel(rel: &str) -> std::result::Result<PathBuf, String> {
    let rel = sanitize_rel(rel)?;
    let text = rel.to_string_lossy();
    if !is_mutable(&text) {
        return Err(format!(
            "manifest path outside mutable domain ({}): {text:?}",
            MUTABLE_PATHS.join(", ")
        ));
    }
    if is_excluded(&text) {
        return Err(format!("manifest path in excluded domain: {text:?}"));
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
fn open_parent_dir(target: &Path) -> std::result::Result<(fs::File, CString), String> {
    let mut components: Vec<&OsStr> = Vec::new();
    for component in target.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => components.push(part),
            _ => {
                return Err(format!(
                    "unsupported component in target path {}",
                    target.display()
                ));
            }
        }
    }
    if components.is_empty() {
        return Err(format!("target path has no name: {}", target.display()));
    }
    let mut dir = fs::File::open("/").map_err(|e| format!("cannot open /: {e}"))?;
    for part in &components[..components.len() - 1] {
        let name = cstring(part)?;
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(format!(
                "refusing to write through symlinked or non-directory parent {}: {}",
                part.to_string_lossy(),
                io::Error::last_os_error()
            ));
        }
        dir = unsafe { fs::File::from_raw_fd(fd) };
    }
    let final_name = cstring(components[components.len() - 1])?;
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

fn walk(path: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("tiny-persist: skipping {}: {e}", path.display());
            return Ok(());
        }
    };
    if meta.file_type().is_symlink() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    if meta.is_dir() {
        if let Some(rel) = rel_string(path) {
            if !rel.is_empty() && is_excluded(&rel) {
                return Ok(());
            }
        }
        out.push(path.to_path_buf());
        let mut children: Vec<PathBuf> = fs::read_dir(path)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        children.sort();
        for child in children {
            walk(&child, out)?;
        }
    } else {
        out.push(path.to_path_buf());
    }
    Ok(())
}

fn collect_paths() -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for base in MUTABLE_PATHS {
        let abs = Path::new("/").join(base);
        if fs::symlink_metadata(&abs).is_err() {
            continue;
        }
        walk(&abs, &mut out)?;
    }
    out.sort();
    out.dedup();
    Ok(out)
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

fn parse_manifest(text: &str) -> std::result::Result<Vec<Entry>, String> {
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
        validate_mutable_rel(&entry.rel)?;
        entries.push(entry);
    }
    Ok(entries)
}

fn parse_octal(value: &str) -> std::result::Result<u32, String> {
    u32::from_str_radix(value, 8).map_err(|_| format!("bad octal mode {value:?}"))
}

fn backup_entries(tmp: &Path) -> Result<(Vec<Entry>, Summary)> {
    let data_root = tmp.join(DATA_DIR);
    fs::create_dir_all(&data_root)?;
    let mut entries = Vec::new();
    let mut summary = Summary::default();
    for abs in collect_paths()? {
        let rel = match rel_string(&abs) {
            Some(rel) => rel,
            None => {
                eprintln!("tiny-persist: skipping non-UTF-8 path {}", abs.display());
                continue;
            }
        };
        if !is_mutable(&rel) || is_excluded(&rel) {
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

fn verify_generation(gen: &Path) -> Result<usize> {
    let manifest_path = gen.join(MANIFEST_FILE);
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| PersistError::new(format!("cannot read {}: {e}", manifest_path.display())))?;
    let entries = parse_manifest(&text).map_err(PersistError::new)?;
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
            return Err(PersistError::new(format!(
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
            return Err(PersistError::new(format!(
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

fn backup(dest: &Path) -> Result<()> {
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
    let (entries, summary) = backup_entries(&tmp)?;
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
    let verified = verify_generation(&generation)?;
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

fn install_dirs(entries: &[Entry]) -> Result<Summary> {
    let mut summary = Summary::default();
    let mut dirs: Vec<&Entry> = entries.iter().filter(|e| e.kind == Kind::Dir).collect();
    dirs.sort_by_key(|e| e.rel.len());
    for entry in dirs {
        let rel = validate_mutable_rel(&entry.rel).map_err(PersistError::new)?;
        let target = Path::new("/").join(&rel);
        let (parent, name) = open_parent_dir(&target).map_err(PersistError::new)?;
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

fn install_files(gen: &Path, entries: &[Entry]) -> Result<Summary> {
    let data_root = gen.join(DATA_DIR);
    let mut summary = Summary::default();
    for entry in entries.iter().filter(|e| e.kind == Kind::File) {
        let rel = validate_mutable_rel(&entry.rel).map_err(PersistError::new)?;
        let target = Path::new("/").join(&rel);
        let (parent, final_name) = open_parent_dir(&target).map_err(PersistError::new)?;
        if existing_entry_is_dir(&parent, &final_name)? {
            return Err(PersistError::new(format!(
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

fn install_links(entries: &[Entry]) -> Result<Summary> {
    let mut summary = Summary::default();
    for entry in entries.iter().filter(|e| e.kind == Kind::Symlink) {
        let rel = validate_mutable_rel(&entry.rel).map_err(PersistError::new)?;
        let target_path = Path::new("/").join(&rel);
        let (parent, name) = open_parent_dir(&target_path).map_err(PersistError::new)?;
        let link_target = match entry.target.as_deref() {
            Some(t) if !t.is_empty() && !has_control_chars(t) => t,
            _ => {
                return Err(PersistError::new(format!(
                    "unsafe symlink target for {}",
                    entry.rel
                )));
            }
        };
        if existing_entry_is_dir(&parent, &name)? {
            return Err(PersistError::new(format!(
                "refusing to replace directory {} with a symlink",
                target_path.display()
            )));
        }
        unlinkat_entry(&parent, &name)?;
        let link_c = CString::new(link_target.as_bytes())
            .map_err(|_| PersistError::new(format!("unsafe symlink target for {}", entry.rel)))?;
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

fn restore(dest: &Path) -> Result<()> {
    let base = dest.join(BACKUP_DIR);
    if !base.is_dir() {
        return Err(PersistError::new(format!(
            "no backup directory at {}",
            base.display()
        )));
    }
    let name = read_current(&base)?;
    let gen = base.join(&name);
    let verified = verify_generation(&gen)?;
    let text = fs::read_to_string(gen.join(MANIFEST_FILE))?;
    let entries = parse_manifest(&text).map_err(PersistError::new)?;
    let dirs = install_dirs(&entries)?;
    let files = install_files(&gen, &entries)?;
    let links = install_links(&entries)?;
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

fn usage() -> ! {
    eprintln!("usage: tiny-persist backup|restore <destination>");
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 3 {
        usage();
    }
    check_root();
    let dest = Path::new(&args[2]);
    let result = match args[1].as_str() {
        "backup" => backup(dest),
        "restore" => restore(dest),
        _ => usage(),
    };
    if let Err(e) = result {
        eprintln!("tiny-persist: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn sanitize_rejects_traversal() {
        assert!(sanitize_rel("etc/passwd").is_ok());
        assert!(sanitize_rel("../etc/shadow").is_err());
        assert!(sanitize_rel("/etc/shadow").is_err());
        assert!(sanitize_rel("etc/../../shadow").is_err());
        assert!(sanitize_rel("").is_err());
        assert!(sanitize_rel("etc/\tbad").is_err());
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
        let parsed = parse_manifest(&text).unwrap();
        assert_eq!(parsed, entries);
    }

    #[test]
    fn manifest_rejects_unknown_record() {
        let text = format!("{MANIFEST_HEADER}\nX\tfoo\n");
        assert!(parse_manifest(&text).is_err());
    }

    #[test]
    fn manifest_rejects_paths_outside_mutable_domain() {
        for evil in ["usr/bin/sh", "bin/busybox", "var/run/x", "opt/tool"] {
            let text = format!("{MANIFEST_HEADER}\nD\t755\t{evil}\n");
            assert!(
                parse_manifest(&text).is_err(),
                "manifest accepted out-of-domain path {evil}"
            );
        }
        assert!(parse_manifest(&format!("{MANIFEST_HEADER}\nD\t755\tetc/foo\n")).is_ok());
        assert!(parse_manifest(&format!("{MANIFEST_HEADER}\nD\t755\tvar/lib/docker\n")).is_ok());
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
