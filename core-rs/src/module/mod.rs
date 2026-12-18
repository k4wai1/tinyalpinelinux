// SPDX-License-Identifier: GPL-3.0-or-later
//! On-demand kernel module activation shared by `tiny-mod-trigger`, `tiny-sys`
//! and the `tiny-apk` hooks.
//!
//! Nothing here loads a module at boot: [`plan`] only decides *what* would be
//! loaded for a trigger, and the caller runs `modprobe-ta` (never plain
//! `modprobe`) for each step. Order of checks, always:
//!
//! 1. user exclusions (`/etc/tinyalpine/module-exclusions.conf` and the
//!    modprobe.d blacklist) win over everything;
//! 2. a module that is not present in the module tree is reported as missing
//!    instead of pretending a load happened;
//! 3. already loaded modules are skipped.

use std::fs;
use std::path::{Path, PathBuf};

/// Module families that can be activated on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Audio,
    Docker,
    Bluetooth,
    Camera,
    Cifs,
    Nfs,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Audio => "audio",
            Class::Docker => "docker",
            Class::Bluetooth => "bluetooth",
            Class::Camera => "camera",
            Class::Cifs => "cifs",
            Class::Nfs => "nfs",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "audio" => Some(Class::Audio),
            "docker" | "container" | "containers" => Some(Class::Docker),
            "bluetooth" | "bt" => Some(Class::Bluetooth),
            "camera" | "uvc" | "webcam" => Some(Class::Camera),
            "cifs" | "smb" => Some(Class::Cifs),
            "nfs" => Some(Class::Nfs),
            _ => None,
        }
    }

    /// Class needed by a program name (used by the tiny-apk hooks).
    pub fn for_program(program: &str) -> Option<Self> {
        let name = program
            .trim()
            .rsplit('/')
            .next()
            .unwrap_or(program)
            .trim_end_matches(".static");
        match name {
            "mount.cifs" => return Some(Class::Cifs),
            "mount.nfs" => return Some(Class::Nfs),
            _ => {}
        }
        let base = name.split('.').next().unwrap_or(name);
        match base {
            "alsa-utils" | "aplay" | "arecord" | "amixer" | "alsactl" | "mpv" | "mplayer"
            | "pipewire" | "wireplumber" | "pulseaudio" | "pactl" | "paplay" => Some(Class::Audio),
            "docker" | "dockerd" | "containerd" | "podman" | "nerdctl" => Some(Class::Docker),
            "bluetoothctl" | "bluetoothd" | "btmgmt" | "bluetooth" => Some(Class::Bluetooth),
            "guvcview" | "cheese" | "fswebcam" | "v4l2-ctl" | "uvcvideo" => Some(Class::Camera),
            "smbclient" | "smbstatus" | "cifs" => Some(Class::Cifs),
            "showmount" | "nfsstat" | "nfs" => Some(Class::Nfs),
            _ => None,
        }
    }

    /// Classes a package pulls in when installed.
    pub fn for_package(package: &str) -> Option<Self> {
        let name = package.trim();
        let base = name.split(|c: char| matches!(c, '=' | '<' | '>' | '~')).next().unwrap_or(name);
        match base {
            "alsa-utils" | "alsa-lib" | "mpv" | "pipewire" | "pulseaudio" | "wireplumber" => {
                Some(Class::Audio)
            }
            "docker" | "dockerd" | "containerd" | "podman" => Some(Class::Docker),
            "bluez" | "bluez-utils" | "bluetoothctl" => Some(Class::Bluetooth),
            "cifs-utils" | "samba" | "samba-client" => Some(Class::Cifs),
            "nfs-utils" => Some(Class::Nfs),
            "v4l-utils" | "guvcview" | "cheese" | "fswebcam" => Some(Class::Camera),
            _ => None,
        }
    }
}

/// Does the binary at `path` reference `library` (e.g. `libasound.so`)?
/// A plain byte scan of the ELF is enough for a NEEDED/musl-loader check and
/// keeps the tools free of an ELF parser dependency.
pub fn binary_needs_library(path: &Path, library: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let needle = library.as_bytes();
    bytes
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Resolve a program name or path the same way the shell would.
pub fn resolve_program_path(program: &str) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let candidate = Path::new(program);
    if program.contains('/') {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Class needed by a program: by name, or because the binary is linked to
/// `libasound.so` (so any audio program triggers the sound stack, not only
/// the well-known names).
pub fn class_for_program_file(program: &str) -> Option<Class> {
    if let Some(class) = Class::for_program(program) {
        return Some(class);
    }
    let path = resolve_program_path(program)?;
    binary_needs_library(&path, "libasound.so").then_some(Class::Audio)
}

/// Core modules of each class, loaded in this order (dependencies first).
/// Driver-specific modules (e.g. `snd_hda_intel` vs `snd_usb_audio`) are
/// appended by the caller after probing the hardware modalias.
pub fn class_modules(class: Class) -> &'static [&'static str] {
    match class {
        Class::Audio => &["soundcore", "snd", "snd_pcm", "snd_timer"],
        Class::Docker => &[
            "nf_conntrack",
            "nf_nat",
            "xt_conntrack",
            "xt_MASQUERADE",
            "bridge",
            "veth",
        ],
        Class::Bluetooth => &["bluetooth", "btusb"],
        Class::Camera => &["uvcvideo"],
        Class::Cifs => &["cifs"],
        Class::Nfs => &["nfs"],
    }
}

/// Parse an exclusion file: one module name (or prefix ending in `*`) per
/// line, `#` comments, optional `blacklist <name>` from modprobe.d syntax.
pub fn parse_exclusions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let entry = line.strip_prefix("blacklist ").unwrap_or(line).trim();
        if !entry.is_empty() {
            out.push(entry.to_string());
        }
    }
    out
}

/// Is `name` excluded by any entry? A plain entry matches exactly; an entry
/// ending in `*` matches every module with that prefix.
pub fn is_excluded(name: &str, exclusions: &[String]) -> bool {
    exclusions.iter().any(|entry| match entry.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == entry,
    })
}

pub const EXCLUSION_FILES: &[&str] = &[
    "etc/tinyalpine/module-exclusions.conf",
    "etc/modprobe.d/tinyalpine-blacklist.conf",
];

/// Read every exclusion file under `root`.
pub fn load_exclusions(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for rel in EXCLUSION_FILES {
        if let Ok(text) = fs::read_to_string(root.join(rel)) {
            out.extend(parse_exclusions(&text));
        }
    }
    out
}

/// Normalize a module name: `snd-hda-intel` and `/path/snd_hda_intel.ko.zst`
/// both become `snd_hda_intel`.
pub fn normalize_name(raw: &str) -> String {
    let base = raw.trim().rsplit('/').next().unwrap_or(raw);
    // Strip the compression suffix first, then the .ko extension
    // (`snd.ko.zst`, `snd.ko.xz`, `snd.ko.gz`).
    let base = [".zst", ".xz", ".gz"]
        .iter()
        .find_map(|suffix| base.strip_suffix(suffix))
        .unwrap_or(base);
    let base = base.strip_suffix(".ko").unwrap_or(base);
    base.replace('-', "_")
}

/// Is the module (or a builtin of that name) present in the tree?
///
/// `modules.dep` is the authoritative mapping (full nested path -> module), so
/// `kernel/sound/core/snd.ko.zst` is found for `snd`. The flat `kernel/<name>`
/// layout is kept as a fallback for trees without modules.dep.
pub fn module_present(root: &Path, name: &str) -> bool {
    let normalized = normalize_name(name);
    if normalized.is_empty() {
        return false;
    }
    for modules in modules_dirs(root) {
        if let Ok(dep) = fs::read_to_string(modules.join("modules.dep")) {
            for line in dep.lines() {
                let path = line.split(':').next().unwrap_or("").trim();
                if path.is_empty() {
                    continue;
                }
                let stem = module_stem(path);
                if stem == normalized && modules.join(path).exists() {
                    return true;
                }
            }
        }
        let flat = normalized.replace('_', "-");
        let candidates = [
            format!("kernel/{normalized}.ko"),
            format!("kernel/{normalized}.ko.zst"),
            format!("kernel/{normalized}.ko.xz"),
            format!("kernel/{flat}.ko"),
            format!("kernel/{flat}.ko.zst"),
            format!("{normalized}.ko"),
            format!("{normalized}.ko.zst"),
        ];
        if candidates.iter().any(|rel| modules.join(rel).exists()) {
            return true;
        }
        for text in ["modules.builtin", "modules.builtin.modinfo"] {
            if let Ok(content) = fs::read_to_string(modules.join(text)) {
                if content.lines().any(|line| {
                    let line = line.trim();
                    line.ends_with(&format!("/{normalized}.ko"))
                        || line.ends_with(&format!("/{flat}.ko"))
                }) {
                    return true;
                }
            }
        }
    }
    false
}

/// `kernel/sound/core/snd.ko.zst` -> `snd`.
fn module_stem(path: &str) -> String {
    normalize_name(path)
}

fn modules_dirs(root: &Path) -> Vec<PathBuf> {
    let base = root.join("lib/modules");
    let mut dirs = Vec::new();
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    dirs.sort();
    dirs
}

/// Loaded modules from `/proc/modules` (first field of each line).
pub fn loaded_modules(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(|name| name.replace('-', "_"))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Modules to load, in order, through `modprobe-ta`.
    pub load: Vec<String>,
    /// Modules already loaded (skipped).
    pub already: Vec<String>,
    /// Modules not present in the module tree (never faked).
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// A module of the class (or the class prefix) is excluded by the user.
    Excluded(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::Excluded(module) => write!(
                f,
                "módulo excluido por /etc/tinyalpine/module-exclusions.conf: {module}"
            ),
        }
    }
}

/// Decide what to load for `modules` given the module tree, loaded modules and
/// exclusions. Exclusions are checked first and abort with
/// [`PlanError::Excluded`].
pub fn plan(
    modules: &[String],
    root: &Path,
    loaded: &[String],
    exclusions: &[String],
) -> Result<Plan, PlanError> {
    let mut result = Plan {
        load: Vec::new(),
        already: Vec::new(),
        missing: Vec::new(),
    };
    for raw in modules {
        let name = normalize_name(raw);
        if name.is_empty() {
            continue;
        }
        if is_excluded(&name, exclusions) {
            return Err(PlanError::Excluded(name));
        }
        if loaded.iter().any(|item| item == &name) {
            if !result.already.contains(&name) {
                result.already.push(name);
            }
            continue;
        }
        if !module_present(root, &name) {
            if !result.missing.contains(&name) {
                result.missing.push(name);
            }
            continue;
        }
        if !result.load.contains(&name) {
            result.load.push(name);
        }
    }
    Ok(result)
}

/// Family prefixes of each class, used to find loaded modules when unloading.
pub fn class_prefixes(class: Class) -> &'static [&'static str] {
    match class {
        Class::Audio => &["snd", "soundcore"],
        Class::Docker => &[
            "bridge", "veth", "nf_nat", "nf_conntrack", "xt_conntrack", "xt_MASQUERADE",
            "overlay",
        ],
        Class::Bluetooth => &["bluetooth", "btusb", "hci", "btintel"],
        Class::Camera => &["uvcvideo", "videodev", "videobuf2"],
        Class::Cifs => &["cifs"],
        Class::Nfs => &["nfs", "sunrpc"],
    }
}

/// Loaded modules belonging to `class`, in load order (dependencies first) so
/// that a caller can retry the whole family after releasing dependents.
pub fn unload_candidates(class: Class, loaded: &[String]) -> Vec<String> {
    let prefixes = class_prefixes(class);
    let mut out: Vec<String> = loaded
        .iter()
        .filter(|name| prefixes.iter().any(|prefix| name.starts_with(prefix)))
        .cloned()
        .collect();
    out.dedup();
    out
}

/// `modprobe-ta` argv for one module.
pub fn load_argv(name: &str) -> Vec<String> {
    vec!["modprobe-ta".to_string(), normalize_name(name)]
}

/// `modprobe-ta -r` argv for one module (unload).
pub fn unload_argv(name: &str) -> Vec<String> {
    vec!["modprobe-ta".to_string(), "-r".to_string(), normalize_name(name)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    /// Temporary tree under `target/`; the caller removes exactly `base`.
    fn fake_tree(label: &str, modules: &[&str]) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("tinyapk-modtest-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("lib/modules/6.18.67-tinyalpine");
        let mut dep = String::new();
        for module in modules {
            // The real kernel nests modules (kernel/sound/core/snd.ko.zst).
            let nested = dir.join("kernel/core");
            fs::create_dir_all(&nested).unwrap();
            let name = module.replace('_', "-");
            fs::write(nested.join(format!("{name}.ko.zst")), b"").unwrap();
            dep.push_str(&format!("kernel/core/{name}.ko.zst:\n"));
        }
        fs::write(dir.join("modules.dep"), dep).unwrap();
        fs::write(
            dir.join("modules.builtin"),
            "kernel/fs/builtin_fs.ko\n",
        )
        .unwrap();
        base
    }

    #[test]
    fn exclusions_are_parsed_and_matched() {
        let ex = parse_exclusions("# c\nblacklist i915\nsnd*\nr8169\n");
        assert_eq!(ex, vec!["i915", "snd*", "r8169"]);
        assert!(is_excluded("snd_hda_intel", &ex));
        assert!(is_excluded("r8169", &ex));
        assert!(!is_excluded("r8169x", &ex));
    }

    #[test]
    fn names_are_normalized() {
        assert_eq!(normalize_name("snd-hda-intel"), "snd_hda_intel");
        assert_eq!(normalize_name("kernel/sound/snd_hda_intel.ko.zst"), "snd_hda_intel");
        assert_eq!(normalize_name("snd-hda-intel.ko.xz"), "snd_hda_intel");
        assert_eq!(normalize_name("snd.ko.gz"), "snd");
        assert_eq!(normalize_name("xt_MASQUERADE"), "xt_MASQUERADE");
        assert_eq!(normalize_name("bridge.ko"), "bridge");
    }

    #[test]
    fn classes_parse_from_names() {
        assert_eq!(Class::parse("audio"), Some(Class::Audio));
        assert_eq!(Class::parse("docker"), Some(Class::Docker));
        assert_eq!(Class::parse("bt"), Some(Class::Bluetooth));
        assert_eq!(Class::parse("nfs"), Some(Class::Nfs));
        assert_eq!(Class::parse("bogus"), None);
        assert_eq!(Class::Docker.as_str(), "docker");
        assert_eq!(Class::for_program("aplay"), Some(Class::Audio));
        assert_eq!(Class::for_program("mount.cifs"), Some(Class::Cifs));
        assert_eq!(Class::for_program("htop"), None);
        assert_eq!(Class::for_package("alsa-utils=1.2"), Some(Class::Audio));
        assert_eq!(Class::for_package("docker"), Some(Class::Docker));
        assert_eq!(Class::for_package("curl"), None);
    }

    #[test]
    fn plan_orders_exclusions_loaded_and_missing() {
        let root = fake_tree("plan", &["soundcore", "snd", "bridge", "veth"]);
        let modules = args(&["soundcore", "snd", "bridge", "veth", "nosuchmod"]);
        let loaded = args(&["snd"]);
        let decided = plan(&modules, &root, &loaded, &[]).unwrap();
        assert_eq!(decided.already, vec!["snd"]);
        assert_eq!(decided.load, vec!["soundcore", "bridge", "veth"]);
        assert_eq!(decided.missing, vec!["nosuchmod"]);

        let excluded = plan(&modules, &root, &loaded, &args(&["bridge"]));
        assert!(matches!(excluded, Err(PlanError::Excluded(name)) if name == "bridge"));
        let wildcard = plan(&modules, &root, &loaded, &args(&["veth*"]));
        assert!(matches!(wildcard, Err(PlanError::Excluded(name)) if name == "veth"));

        assert!(module_present(&root, "builtin_fs"));
        assert!(module_present(&root, "snd"));
        assert!(!module_present(&root, "btusb"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_and_unload_argv_use_modprobe_ta() {
        assert_eq!(load_argv("snd-hda-intel"), args(&["modprobe-ta", "snd_hda_intel"]));
        assert_eq!(unload_argv("bridge"), args(&["modprobe-ta", "-r", "bridge"]));
    }

    #[test]
    fn unload_candidates_reverse_load_order() {
        let loaded = args(&[
            "soundcore",
            "snd",
            "snd_pcm",
            "snd_timer",
            "snd_hda_core",
            "snd_hda_intel",
            "bridge",
        ]);
        assert_eq!(
            unload_candidates(Class::Audio, &loaded),
            vec![
                "soundcore",
                "snd",
                "snd_pcm",
                "snd_timer",
                "snd_hda_core",
                "snd_hda_intel"
            ]
        );
        assert_eq!(unload_candidates(Class::Docker, &loaded), vec!["bridge"]);
    }

    #[test]
    fn loaded_modules_parse_proc_modules() {
        let text = "snd_hda_intel 614400 3 - Live 0x0000000000000000\nbridge 180224 0 - Live 0x0\n";
        assert_eq!(
            loaded_modules(text),
            vec!["snd_hda_intel".to_string(), "bridge".to_string()]
        );
    }
}
