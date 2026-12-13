// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuration and extension-list handling for `tiny-panel`.
//!
//! `desktop.conf` is a plain `key=value` file. It deliberately uses absolute
//! paths to the core-rs binaries so the panel is not tied to their build tree
//! or installation prefix.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    pub tiny_persist: PathBuf,
    pub tiny_apk: Option<PathBuf>,
    pub backup_target: String,
    pub extensions_conf: PathBuf,
    pub extension_mode: String,
    pub ext_toggle_hook: Option<PathBuf>,
    pub launcher: Option<PathBuf>,
    pub log_file: PathBuf,
    pub height: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tiny_persist: PathBuf::from("/usr/sbin/tiny-persist"),
            tiny_apk: Some(PathBuf::from("/usr/sbin/tiny-apk")),
            backup_target: String::new(),
            extensions_conf: PathBuf::from("/etc/tinyalpine/extensions.conf"),
            extension_mode: "list".into(),
            ext_toggle_hook: Some(PathBuf::from("/usr/lib/tinyalpine/ext-toggle")),
            launcher: Some(PathBuf::from("/usr/bin/tiny-launcher")),
            log_file: PathBuf::from("/var/log/tinyalpine/desktop.log"),
            height: 32,
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Self {
        let mut config = Self::default();
        let Some(path) = path else {
            return config;
        };
        let Ok(text) = fs::read_to_string(path) else {
            return config;
        };
        let mut tiny_apk = config.tiny_apk.take();
        let mut ext_hook = config.ext_toggle_hook.take();
        let mut launcher = config.launcher.take();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "tiny_persist" => config.tiny_persist = PathBuf::from(value),
                "tiny_apk" => tiny_apk = optional_path(value),
                "backup_target" => config.backup_target = value.to_string(),
                "extensions_conf" => config.extensions_conf = PathBuf::from(value),
                "extension_mode" => config.extension_mode = value.to_lowercase(),
                "ext_toggle_hook" => ext_hook = optional_path(value),
                "launcher" => launcher = optional_path(value),
                "log_file" => config.log_file = PathBuf::from(value),
                "height" => {
                    if let Ok(v) = value.parse::<u32>() {
                        config.height = v.clamp(24, 64);
                    }
                }
                _ => {}
            }
        }
        config.tiny_apk = tiny_apk;
        config.ext_toggle_hook = ext_hook;
        config.launcher = launcher;
        config
    }
}

fn optional_path(value: &str) -> Option<PathBuf> {
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

#[derive(Debug, Clone)]
pub struct Extension {
    pub id: String,
    pub image: PathBuf,
    pub enabled: bool,
}

pub fn load_extensions(path: &Path) -> Vec<Extension> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut extensions = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        if fields.len() < 2 || fields[0].is_empty() {
            continue;
        }
        let enabled = fields
            .get(2)
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
            .unwrap_or(false);
        extensions.push(Extension {
            id: fields[0].to_string(),
            image: PathBuf::from(fields[1]),
            enabled,
        });
    }
    extensions
}

pub fn write_extensions(path: &Path, extensions: &[Extension]) -> io::Result<()> {
    let mut text = String::from(
        "# SPDX-License-Identifier: GPL-3.0-or-later\n\
         # TinyAlpine SquashFS extensions: nombre|imagen|activa\n\
         # Editado por tiny-panel; las lineas se ordenan al guardar.\n",
    );
    for ext in extensions {
        text.push_str(&format!(
            "{}|{}|{}\n",
            ext.id,
            ext.image.display(),
            if ext.enabled { 1 } else { 0 }
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_roundtrip() {
        let dir = std::env::temp_dir().join(format!("tiny-panel-test-{}", std::process::id()));
        let path = dir.join("extensions.conf");
        let extensions = vec![
            Extension {
                id: "rust".into(),
                image: PathBuf::from("/run/tinyalpine/ext/rust.sqfs"),
                enabled: true,
            },
            Extension {
                id: "docker".into(),
                image: PathBuf::from("/run/tinyalpine/ext/docker.sqfs"),
                enabled: false,
            },
        ];
        write_extensions(&path, &extensions).unwrap();
        let loaded = load_extensions(&path);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "rust");
        assert!(loaded[0].enabled);
        assert!(!loaded[1].enabled);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_config() {
        let dir = std::env::temp_dir().join(format!("tiny-panel-cfg-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("desktop.conf");
        fs::write(
            &path,
            "tiny_persist=/opt/tiny-persist\nbackup_target=/dev/sda2\nheight=40\n",
        )
        .unwrap();
        let cfg = Config::load(Some(&path));
        assert_eq!(cfg.tiny_persist, PathBuf::from("/opt/tiny-persist"));
        assert_eq!(cfg.backup_target, "/dev/sda2");
        assert_eq!(cfg.height, 40);
        let _ = fs::remove_dir_all(dir);
    }
}
