// SPDX-License-Identifier: GPL-3.0-or-later
//! `.desktop` discovery, parsing and exec handling.
//!
//! Only the small subset of the Desktop Entry Specification that a launcher
//! needs is implemented: the `[Desktop Entry]` group, `Name`, `Exec`,
//! `Terminal`, `Hidden`, `NoDisplay`, `Type`, `TryExec` and `Keywords`.
//! Localised keys, actions and DBus activation are intentionally ignored.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct DesktopEntry {
    pub id: String,
    pub name: String,
    pub generic: String,
    pub keywords: String,
    pub argv: Vec<String>,
    pub terminal: bool,
}

impl DesktopEntry {
    pub fn search_text(&self) -> String {
        format!(
            "{} {} {} {}",
            self.name, self.generic, self.keywords, self.id
        )
        .to_lowercase()
    }
}

pub struct Loader {
    pub dirs: Vec<PathBuf>,
}

impl Loader {
    pub fn from_environment(extra: &[PathBuf]) -> Self {
        let mut dirs = Vec::new();
        for dir in extra {
            dirs.push(dir.clone());
        }
        if let Some(data_home) = env::var_os("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(data_home).join("applications"));
        } else if let Some(home) = env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/applications"));
        }
        dirs.push(PathBuf::from("/etc/tinyalpine/applications"));
        let data_dirs = env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
        for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
            dirs.push(PathBuf::from(dir).join("applications"));
        }
        dirs.dedup();
        Self { dirs }
    }

    pub fn load(&self) -> Vec<DesktopEntry> {
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        for dir in &self.dirs {
            walk(dir, 0, &mut |path| {
                if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    return;
                }
                let Some(entry) = parse_file(path) else {
                    return;
                };
                if seen.insert(entry.id.clone()) {
                    entries.push(entry);
                }
            });
        }
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        entries
    }
}

fn walk(dir: &Path, depth: usize, visit: &mut impl FnMut(&Path)) {
    if depth > 2 {
        return;
    }
    let Ok(reader) = fs::read_dir(dir) else {
        return;
    };
    for item in reader.flatten() {
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            walk(&item.path(), depth + 1, visit);
        } else if file_type.is_file() {
            visit(&item.path());
        }
    }
}

fn parse_file(path: &Path) -> Option<DesktopEntry> {
    let text = fs::read_to_string(path).ok()?;
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("application");
    parse_desktop(&text, id)
}

/// Parse the body of a desktop entry. `id` is the file stem, used as a stable
/// identity for deduplication and for the fallback initial in the UI.
fn parse_desktop(text: &str, id: &str) -> Option<DesktopEntry> {
    let mut in_entry = false;
    let mut name = String::new();
    let mut generic = String::new();
    let mut keywords = String::new();
    let mut exec = String::new();
    let mut try_exec = String::new();
    let mut entry_type = String::new();
    let mut terminal = false;
    let mut hidden = false;
    let mut no_display = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" => name = value.to_string(),
            "GenericName" => generic = value.to_string(),
            "Keywords" => {
                keywords = value
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            }
            "Exec" => exec = value.to_string(),
            "TryExec" => try_exec = value.to_string(),
            "Type" => entry_type = value.to_string(),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if hidden || no_display {
        return None;
    }
    if !entry_type.is_empty() && entry_type != "Application" {
        return None;
    }
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    if !try_exec.is_empty() && !command_exists(&try_exec) {
        return None;
    }
    let argv = parse_exec(&exec)?;
    if argv.is_empty() {
        return None;
    }

    Some(DesktopEntry {
        id: id.to_string(),
        name,
        generic,
        keywords,
        argv,
        terminal,
    })
}

/// Split a `Exec=` value into argv, removing `%` field codes and handling the
/// simple quoting rules used by real-world desktop files.
pub fn parse_exec(raw: &str) -> Option<Vec<String>> {
    let mut argv = Vec::new();
    let mut token = String::new();
    let mut chars = raw.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;

    while let Some(ch) = chars.next() {
        match ch {
            '\\' if !in_single => {
                if let Some(next) = chars.next() {
                    token.push(next);
                    has_token = true;
                }
            }
            '\'' if !in_double => {
                in_single = !in_single;
                has_token = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                has_token = true;
            }
            '%' if !in_single => match chars.next() {
                Some('%') => {
                    token.push('%');
                    has_token = true;
                }
                Some(code) if "fFuUdDnNickvm".contains(code) => {}
                Some(other) => {
                    token.push('%');
                    token.push(other);
                    has_token = true;
                }
                None => {}
            },
            c if c.is_whitespace() && !in_single && !in_double => {
                if has_token {
                    argv.push(std::mem::take(&mut token));
                    has_token = false;
                }
            }
            c => {
                token.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        argv.push(token);
    }
    if argv.is_empty() {
        None
    } else {
        Some(argv)
    }
}

fn command_exists(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    env::var_os("PATH")
        .map(|paths| env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
        .unwrap_or(false)
}

/// Spawn a desktop entry detached from the launcher.
pub fn launch(entry: &DesktopEntry, terminal: &[String]) -> std::io::Result<()> {
    let mut argv = if entry.terminal {
        terminal.to_vec()
    } else {
        Vec::new()
    };
    argv.extend(entry.argv.iter().cloned());
    let Some((program, rest)) = argv.split_first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty command line",
        ));
    };
    let mut command = Command::new(program);
    command
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn()?;
    drop(child);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_removes_field_codes() {
        assert_eq!(parse_exec("firefox %u"), Some(vec!["firefox".into()]));
        assert_eq!(
            parse_exec("app --file=%f"),
            Some(vec!["app".into(), "--file=".into()])
        );
        assert_eq!(
            parse_exec("app %%"),
            Some(vec!["app".into(), "%".into()])
        );
    }

    #[test]
    fn exec_handles_quotes() {
        assert_eq!(
            parse_exec("sh -c \"echo hello\""),
            Some(vec!["sh".into(), "-c".into(), "echo hello".into()])
        );
        assert_eq!(
            parse_exec("app 'a b' c"),
            Some(vec!["app".into(), "a b".into(), "c".into()])
        );
    }

    #[test]
    fn exec_rejects_empty() {
        assert_eq!(parse_exec("   "), None);
    }

    #[test]
    fn shipped_system_tuis_launch_in_foot() {
        let entries = [
            ("tiny-apk", include_str!("../../applications/tiny-apk.desktop")),
            ("tiny-persist", include_str!("../../applications/tiny-persist.desktop")),
            ("tiny-net", include_str!("../../applications/tiny-net.desktop")),
            ("tiny-sys", include_str!("../../applications/tiny-sys.desktop")),
        ];
        for (id, raw) in entries {
            let entry = parse_desktop(raw, id)
                .unwrap_or_else(|| panic!("{id}.desktop is not a valid Application entry"));
            assert_eq!(entry.id, id);
            assert_eq!(entry.argv, vec!["foot".to_string(), "-e".to_string(), id.to_string()]);
            assert!(!entry.terminal, "{id} runs foot itself; Terminal must stay false");
            assert!(!entry.name.is_empty());
        }
    }
}
