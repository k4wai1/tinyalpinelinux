// SPDX-License-Identifier: GPL-3.0-or-later
//! Package lifecycle modes and mount reference counting.
//!
//! TinyAlpine runs from a read-only SquashFS/OverlayFS root, so a package does
//! not have a single "installed" lifetime. Each package is assigned one of four
//! policies:
//!
//! | Mode        | Network | Mount lifetime                                     |
//! |-------------|---------|----------------------------------------------------|
//! | `onboot`    | no      | available from the first boot, never auto-unmounted |
//! | `ondemand`  | no      | mounted on first use, stays until explicitly released |
//! | `ephemeral` | no      | mounted on use, unmounted when the last user exits   |
//! | `offline`   | **no**  | local index/signature only, fail-closed              |
//!
//! `offline` is a *resolution policy* rather than a mount policy: it forbids
//! every network operation and refuses to proceed when a local index or
//! signature is missing. It can therefore be combined with one of the mount
//! modes in other tools.
//!
//! The reference counter is keyed by mount point and is intentionally a plain
//! data structure so that it can be unit-tested without root or loop devices.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Package lifecycle policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LifecycleMode {
    /// Available from boot; no automatic unmount.
    OnBoot,
    /// Mounted on demand; stays mounted until explicitly released.
    OnDemand,
    /// Mounted for a single use and automatically unmounted at refcount zero.
    Ephemeral,
    /// Local index/signature only; every network operation fails.
    Offline,
}

impl LifecycleMode {
    /// Every mode, for help/listing.
    pub const ALL: [LifecycleMode; 4] = [
        LifecycleMode::OnBoot,
        LifecycleMode::OnDemand,
        LifecycleMode::Ephemeral,
        LifecycleMode::Offline,
    ];

    /// Parse a mode name (case-insensitive).
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "onboot" | "on-boot" | "boot" => Some(LifecycleMode::OnBoot),
            "ondemand" | "on-demand" | "demand" => Some(LifecycleMode::OnDemand),
            "ephemeral" | "eph" => Some(LifecycleMode::Ephemeral),
            "offline" => Some(LifecycleMode::Offline),
            _ => None,
        }
    }

    /// Canonical name.
    pub fn as_str(self) -> &'static str {
        match self {
            LifecycleMode::OnBoot => "onboot",
            LifecycleMode::OnDemand => "ondemand",
            LifecycleMode::Ephemeral => "ephemeral",
            LifecycleMode::Offline => "offline",
        }
    }

    /// True when the mode may access the network.
    pub fn allows_network(self) -> bool {
        self != LifecycleMode::Offline
    }

    /// True when the mount is released automatically when its last user exits.
    pub fn auto_unmount(self) -> bool {
        self == LifecycleMode::Ephemeral
    }

    /// True for modes that participate in the non-offline mount lifecycle.
    pub fn is_mount_mode(self) -> bool {
        matches!(
            self,
            LifecycleMode::OnBoot | LifecycleMode::OnDemand | LifecycleMode::Ephemeral
        )
    }
}

impl fmt::Display for LifecycleMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// On-disk `package -> mode` assignment table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeTable {
    entries: BTreeMap<String, LifecycleMode>,
}

impl ModeTable {
    /// Parse the text format: one `<mode> <package>` per line; `#` comments.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut table = Self::default();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let first = parts.next().unwrap_or_default();
            // Accept `<mode> <package>` and `<package> <mode>`.
            let (mode, package) = match LifecycleMode::parse(first) {
                Some(mode) => {
                    let package = parts.next().ok_or_else(|| {
                        format!("line {}: missing package after mode", index + 1)
                    })?;
                    (mode, package)
                }
                None => {
                    let second = parts.next().ok_or_else(|| {
                        format!("line {}: expected '<mode> <package>'", index + 1)
                    })?;
                    let mode = LifecycleMode::parse(second).ok_or_else(|| {
                        format!("line {}: unknown mode {second:?}", index + 1)
                    })?;
                    (mode, first)
                }
            };
            if parts.next().is_some() {
                return Err(format!("line {}: too many fields", index + 1));
            }
            table.validate_package(package)?;
            table.set(package, mode);
        }
        Ok(table)
    }

    /// Serialize deterministically (sorted by package name).
    pub fn format(&self) -> String {
        let mut out = String::from("# tiny-apk lifecycle modes\n");
        for (package, mode) in &self.entries {
            out.push_str(&format!("{mode} {package}\n"));
        }
        out
    }

    /// Mode assigned to `package`, if any.
    pub fn get(&self, package: &str) -> Option<LifecycleMode> {
        self.entries.get(package).copied()
    }

    /// Assign `package` to `mode`.
    pub fn set(&mut self, package: &str, mode: LifecycleMode) {
        self.entries.insert(package.to_string(), mode);
    }

    /// Remove an assignment, returning the previous mode.
    pub fn remove(&mut self, package: &str) -> Option<LifecycleMode> {
        self.entries.remove(package)
    }

    /// Packages assigned to `mode`, sorted.
    pub fn packages_with(&self, mode: LifecycleMode) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|(_, value)| **value == mode)
            .map(|(package, _)| package.as_str())
            .collect()
    }

    /// Iterate over `(package, mode)` in sorted order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, LifecycleMode)> {
        self.entries
            .iter()
            .map(|(package, mode)| (package.as_str(), *mode))
    }

    /// Load a table; a missing file means an empty table.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("cannot read {}: {error}", path.display())),
        }
    }

    /// Persist the table atomically.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        let temp = path.with_extension("tmp");
        fs::write(&temp, self.format())
            .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
        fs::rename(&temp, path)
            .map_err(|error| format!("cannot publish {}: {error}", path.display()))
    }

    fn validate_package(&self, package: &str) -> Result<(), String> {
        if package.is_empty()
            || package.contains('/')
            || package.contains('\\')
            || package.chars().any(char::is_control)
        {
            return Err(format!("invalid package name: {package:?}"));
        }
        Ok(())
    }
}

/// Reference counter for shared mounts (SquashFS images, OverlayFS views, …).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MountRefs {
    counts: BTreeMap<String, usize>,
}

impl MountRefs {
    /// Add one user of `key` and return the new reference count.
    pub fn acquire(&mut self, key: &str) -> usize {
        let count = self.counts.entry(key.to_string()).or_insert(0);
        *count += 1;
        *count
    }

    /// Drop one user of `key`; returns the remaining reference count.
    ///
    /// Releasing an unknown key is a no-op that returns `0`, so a late unmount
    /// from a crashed process cannot underflow the counter.
    pub fn release(&mut self, key: &str) -> usize {
        match self.counts.get_mut(key) {
            Some(count) if *count > 1 => {
                *count -= 1;
                *count
            }
            Some(_) => {
                self.counts.remove(key);
                0
            }
            None => 0,
        }
    }

    /// Current reference count for `key`.
    pub fn refs(&self, key: &str) -> usize {
        self.counts.get(key).copied().unwrap_or(0)
    }

    /// True when at least one user holds `key`.
    pub fn is_mounted(&self, key: &str) -> bool {
        self.refs(key) > 0
    }

    /// Every `(key, refcount)` pair, sorted.
    pub fn mounted(&self) -> Vec<(&str, usize)> {
        self.counts
            .iter()
            .map(|(key, count)| (key.as_str(), *count))
            .collect()
    }
}

/// Search/list a package and mount it for a single run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralPlan {
    /// Package name.
    pub package: String,
    /// Lifecycle mode (determines automatic unmount).
    pub mode: LifecycleMode,
    /// SquashFS image to mount.
    pub image: PathBuf,
    /// Mount point.
    pub mountpoint: PathBuf,
    /// Command to run inside the mounted tree.
    pub command: Vec<String>,
}

impl EphemeralPlan {
    /// `mount -t squashfs -o loop,ro <image> <mountpoint>`.
    pub fn mount_argv(&self) -> Vec<String> {
        vec![
            "mount".into(),
            "-t".into(),
            "squashfs".into(),
            "-o".into(),
            "loop,ro".into(),
            self.image.display().to_string(),
            self.mountpoint.display().to_string(),
        ]
    }

    /// `umount <mountpoint>`.
    pub fn umount_argv(&self) -> Vec<String> {
        vec!["umount".into(), self.mountpoint.display().to_string()]
    }

    /// Command run while the package is mounted.
    pub fn run_argv(&self) -> Vec<String> {
        self.command.clone()
    }

    /// Stable key used by [`MountRefs`].
    pub fn mount_key(&self) -> String {
        self.mountpoint.display().to_string()
    }
}

/// Result of an ephemeral/ondemand session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionOutcome {
    /// Exit status of the executed command.
    pub exit_code: i32,
    /// Remaining users of the mount after this session.
    pub remaining_refs: usize,
    /// True when the mount was unmounted at the end of the session.
    pub unmounted: bool,
}

/// Side effects needed by [`EphemeralSession`]; implemented for real mounts by
/// the binary and by a fake in tests.
pub trait MountOps {
    /// Mount `plan`.
    fn mount(&mut self, plan: &EphemeralPlan) -> Result<(), String>;
    /// Unmount `plan`.
    fn unmount(&mut self, plan: &EphemeralPlan) -> Result<(), String>;
    /// Run the package command.
    fn run(&mut self, plan: &EphemeralPlan) -> Result<i32, String>;
}

/// Serializes mount/run/unmount with reference counting.
#[derive(Debug, Clone, Default)]
pub struct EphemeralSession {
    refs: MountRefs,
}

impl EphemeralSession {
    /// New session with an empty reference table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current reference table.
    pub fn refs(&self) -> &MountRefs {
        &self.refs
    }

    /// Mount (only for the first user), run, then either release (and, for
    /// [`LifecycleMode::Ephemeral`], unmount at refcount zero) or retain the
    /// reference so `onboot`/`ondemand` stay mounted until explicitly
    /// released with [`EphemeralSession::release`].
    pub fn run<O: MountOps>(
        &mut self,
        ops: &mut O,
        plan: &EphemeralPlan,
    ) -> Result<SessionOutcome, String> {
        if plan.mode == LifecycleMode::Offline {
            return Err("offline is not a mount lifecycle mode".into());
        }
        let key = plan.mount_key();
        let first = !self.refs.is_mounted(&key);
        if first {
            ops.mount(plan)?;
        }
        self.refs.acquire(&key);

        let run_result = ops.run(plan);

        if !plan.mode.auto_unmount() {
            let remaining_refs = self.refs.refs(&key);
            let exit_code = run_result?;
            return Ok(SessionOutcome {
                exit_code,
                remaining_refs,
                unmounted: false,
            });
        }

        let remaining_refs = self.refs.release(&key);
        let mut unmounted = false;
        if remaining_refs == 0 {
            match ops.unmount(plan) {
                Ok(()) => unmounted = true,
                Err(error) => {
                    if run_result.is_ok() {
                        return Err(error);
                    }
                }
            }
        }

        let exit_code = run_result?;
        Ok(SessionOutcome {
            exit_code,
            remaining_refs,
            unmounted,
        })
    }

    /// Drop one reference for `key` and return the remaining count.
    ///
    /// This is the explicit release used by `ondemand`/`onboot` mounts.
    pub fn release(&mut self, key: &str) -> usize {
        self.refs.release(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeOps {
        log: Rc<RefCell<Vec<String>>>,
        exit_code: i32,
        fail_mount: bool,
        fail_run: bool,
    }

    impl MountOps for FakeOps {
        fn mount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
            if self.fail_mount {
                return Err("mount failed".into());
            }
            self.log.borrow_mut().push(format!("mount {}", plan.package));
            Ok(())
        }

        fn unmount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
            self.log.borrow_mut().push(format!("umount {}", plan.package));
            Ok(())
        }

        fn run(&mut self, plan: &EphemeralPlan) -> Result<i32, String> {
            self.log.borrow_mut().push(format!("run {}", plan.package));
            if self.fail_run {
                return Err("command failed".into());
            }
            Ok(self.exit_code)
        }
    }

    fn plan(package: &str, mode: LifecycleMode) -> EphemeralPlan {
        EphemeralPlan {
            package: package.into(),
            mode,
            image: PathBuf::from(format!("/layers/{package}.sqfs")),
            mountpoint: PathBuf::from(format!("/run/tinyapk/{package}")),
            command: vec!["/bin/true".into()],
        }
    }

    #[test]
    fn parses_every_mode() {
        for mode in LifecycleMode::ALL {
            assert_eq!(LifecycleMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(LifecycleMode::parse("OnDemand"), Some(LifecycleMode::OnDemand));
        assert_eq!(LifecycleMode::parse("on-boot"), Some(LifecycleMode::OnBoot));
        assert_eq!(LifecycleMode::parse("nope"), None);
        assert!(!LifecycleMode::Offline.allows_network());
        assert!(LifecycleMode::OnBoot.allows_network());
        assert!(LifecycleMode::Ephemeral.auto_unmount());
        assert!(!LifecycleMode::OnDemand.auto_unmount());
    }

    #[test]
    fn mode_table_roundtrip() {
        let text = "onboot busybox\nondemand docker\n# comment\nephemeral firefox\n";
        let table = ModeTable::parse(text).unwrap();
        assert_eq!(table.get("busybox"), Some(LifecycleMode::OnBoot));
        assert_eq!(table.get("docker"), Some(LifecycleMode::OnDemand));
        assert_eq!(table.packages_with(LifecycleMode::Ephemeral), vec!["firefox"]);
        let reparsed = ModeTable::parse(&table.format()).unwrap();
        assert_eq!(reparsed, table);
        // Reverse order is accepted too.
        let reverse = ModeTable::parse("busybox onboot\n").unwrap();
        assert_eq!(reverse.get("busybox"), Some(LifecycleMode::OnBoot));
    }

    #[test]
    fn mode_table_rejects_bad_input() {
        assert!(ModeTable::parse("onboot\n").is_err());
        assert!(ModeTable::parse("strange pkg\n").is_err());
        assert!(ModeTable::parse("onboot ../evil\n").is_err());
        assert!(ModeTable::parse("onboot a b\n").is_err());
    }

    #[test]
    fn mount_refs_count_users() {
        let mut refs = MountRefs::default();
        assert_eq!(refs.acquire("/mnt/a"), 1);
        assert_eq!(refs.acquire("/mnt/a"), 2);
        assert_eq!(refs.release("/mnt/a"), 1);
        assert!(refs.is_mounted("/mnt/a"));
        assert_eq!(refs.release("/mnt/a"), 0);
        assert!(!refs.is_mounted("/mnt/a"));
        assert_eq!(refs.release("/mnt/a"), 0);
        assert!(refs.mounted().is_empty());
    }

    #[test]
    fn ephemeral_mounts_once_and_unmounts_at_zero() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut ops = FakeOps {
            log: log.clone(),
            exit_code: 0,
            fail_mount: false,
            fail_run: false,
        };
        let mut session = EphemeralSession::new();
        let plan = plan("firefox", LifecycleMode::Ephemeral);

        let first = session.run(&mut ops, &plan).unwrap();
        assert!(first.unmounted);
        assert_eq!(first.remaining_refs, 0);

        // Two overlapping users: mount happens once, unmount after the last.
        let mut nested = EphemeralSession::new();
        nested.refs.acquire(&plan.mount_key());
        let outcome = nested.run(&mut ops, &plan).unwrap();
        assert_eq!(outcome.remaining_refs, 1);
        assert!(!outcome.unmounted);
        assert_eq!(log.borrow().iter().filter(|line| line.starts_with("mount")).count(), 1);
    }

    #[test]
    fn ondemand_keeps_mount_until_released() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut ops = FakeOps {
            log: log.clone(),
            exit_code: 0,
            fail_mount: false,
            fail_run: false,
        };
        let mut session = EphemeralSession::new();
        let plan = plan("docker", LifecycleMode::OnDemand);
        let outcome = session.run(&mut ops, &plan).unwrap();
        assert!(!outcome.unmounted);
        assert_eq!(outcome.remaining_refs, 1);
        assert!(session.refs().is_mounted(&plan.mount_key()));
        assert!(log.borrow().iter().all(|line| !line.starts_with("umount")));

        // A second run reuses the mount instead of mounting twice.
        let outcome = session.run(&mut ops, &plan).unwrap();
        assert_eq!(outcome.remaining_refs, 2);
        assert_eq!(
            log.borrow().iter().filter(|line| line.starts_with("mount")).count(),
            1
        );

        assert_eq!(session.release(&plan.mount_key()), 1);
        assert_eq!(session.release(&plan.mount_key()), 0);
        assert!(!session.refs().is_mounted(&plan.mount_key()));
    }

    #[test]
    fn offline_is_not_a_mount_mode() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut ops = FakeOps {
            log,
            exit_code: 0,
            fail_mount: false,
            fail_run: false,
        };
        let mut session = EphemeralSession::new();
        assert!(session
            .run(&mut ops, &plan("pkg", LifecycleMode::Offline))
            .is_err());
    }

    #[test]
    fn failed_run_still_releases_ephemeral_mount() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut ops = FakeOps {
            log: log.clone(),
            exit_code: 0,
            fail_mount: false,
            fail_run: true,
        };
        let mut session = EphemeralSession::new();
        let plan = plan("tool", LifecycleMode::Ephemeral);
        assert!(session.run(&mut ops, &plan).is_err());
        assert!(session.refs().mounted().is_empty());
        assert!(log.borrow().contains(&"umount tool".to_string()));
    }

    #[test]
    fn argv_builders_are_read_only_loop() {
        let plan = plan("zlib", LifecycleMode::Ephemeral);
        let mount = plan.mount_argv();
        assert_eq!(mount[0], "mount");
        assert!(mount.iter().any(|arg| arg == "loop,ro"));
        assert_eq!(plan.umount_argv(), vec!["umount", "/run/tinyapk/zlib"]);
        assert_eq!(plan.run_argv(), vec!["/bin/true"]);
    }
}
