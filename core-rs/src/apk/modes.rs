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
//!
//! # Releasing `ondemand` references
//!
//! Every [`SharedSession::run`] acquires its own reference (`0 -> 1` mounts)
//! and releases it after the command exits. For `ondemand` (not
//! auto-unmounting) the release drops the count but leaves the SquashFS mount
//! in place, so a later run reuses it. The shared counter lives under
//! `/run/tiny-apk`; `del` uses [`FileRefStore::with_lock`] to unmount only when
//! the count reaches zero and rejects the package as "en uso" while any
//! reference remains. Stale counters whose mountpoint disappeared are reset on
//! the next acquire, and stale mounts with a zero counter are reused until the
//! next explicit release/unmount.
//!
//! # Dependency images
//!
//! [`EphemeralPlan::lower_images`] optionally composes dependency SquashFS
//! images below the package image with a read-only OverlayFS
//! (`lowerdir=<package>:<dep0>:…`, first entry wins), so libraries provided by
//! dependencies resolve in the same mounted tree. Empty means a single
//! SquashFS mount, as before.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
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
    /// Dependency images composed below `image` in a read-only OverlayFS.
    ///
    /// Empty means the legacy single-SquashFS mount. When non-empty, every
    /// image is mounted on its own loop device and the merged view is built
    /// with `lowerdir=<package>:<dep0>:<dep1>…` (first entry wins), so the
    /// package's own files shadow its dependencies and dynamic libraries from
    /// those dependencies are visible in the same tree.
    pub lower_images: Vec<PathBuf>,
}

impl EphemeralPlan {
    /// True when dependency images must be composed with OverlayFS.
    pub fn uses_overlay(&self) -> bool {
        !self.lower_images.is_empty()
    }

    fn lower_base(&self) -> PathBuf {
        let name = self
            .mountpoint
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "package".into());
        self.mountpoint.with_file_name(format!("{name}.lower"))
    }

    /// `(image, mountpoint)` pairs for every loop mount, package first.
    pub fn lower_mounts(&self) -> Vec<(PathBuf, PathBuf)> {
        if !self.uses_overlay() {
            return Vec::new();
        }
        let base = self.lower_base();
        let mut mounts = vec![(self.image.clone(), base.clone())];
        for (index, image) in self.lower_images.iter().enumerate() {
            mounts.push((
                image.clone(),
                PathBuf::from(format!("{}-{index}", base.display())),
            ));
        }
        mounts
    }

    /// Mount command for one loop-mounted SquashFS image.
    pub fn lower_mount_argv(image: &Path, mountpoint: &Path) -> Vec<String> {
        vec![
            "mount".into(),
            "-t".into(),
            "squashfs".into(),
            "-o".into(),
            "loop,ro".into(),
            image.display().to_string(),
            mountpoint.display().to_string(),
        ]
    }

    /// Mount command for the package image: a single SquashFS mount, or a
    /// read-only OverlayFS over the package and its dependencies.
    pub fn mount_argv(&self) -> Vec<String> {
        if self.uses_overlay() {
            let lowers: Vec<String> = self
                .lower_mounts()
                .iter()
                .map(|(_, mountpoint)| mountpoint.display().to_string())
                .collect();
            return vec![
                "mount".into(),
                "-t".into(),
                "overlay".into(),
                "overlay".into(),
                "-o".into(),
                format!("lowerdir={}", lowers.join(":")),
                self.mountpoint.display().to_string(),
            ];
        }
        Self::lower_mount_argv(&self.image, &self.mountpoint)
    }

    /// `umount <mountpoint>`.
    pub fn umount_argv(&self) -> Vec<String> {
        vec!["umount".into(), self.mountpoint.display().to_string()]
    }

    /// Unmount commands for the loop mounts backing an overlay, in reverse
    /// order (dependencies last mounted first).
    pub fn lower_umount_argv(&self) -> Vec<Vec<String>> {
        self.lower_mounts()
            .into_iter()
            .rev()
            .map(|(_, mountpoint)| {
                vec!["umount".into(), mountpoint.display().to_string()]
            })
            .collect()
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
                Err(release_error) => match run_result {
                    Ok(_) => return Err(release_error),
                    Err(run_error) => {
                        return Err(format!(
                            "command failed: {run_error}; release/unmount failed: {release_error}"
                        ));
                    }
                },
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

/// File-backed reference counter shared between processes.
///
/// Every mount key owns a small `ref-<fnv64>.count` file under `dir`
/// (by default `/run/tiny-apk`). Mutations are serialized with an exclusive
/// `flock(2)`, so two `tiny-apk` processes cannot both observe "1 user" and
/// race into an early unmount. A stale counter (a mount whose process died) is
/// reset by [`SharedSession::acquire`] when the mountpoint is gone.
#[derive(Debug, Clone)]
pub struct FileRefStore {
    dir: PathBuf,
}

impl FileRefStore {
    /// Create a store rooted at `dir` (created lazily on first mutation).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Root directory that holds the lock+count files.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn fnv1a(key: &str) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in key.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    /// Lock+count file for `key`.
    pub fn path_for(&self, key: &str) -> PathBuf {
        self.dir
            .join(format!("ref-{:016x}.count", Self::fnv1a(key)))
    }

    fn open_raw(&self, key: &str) -> Result<(fs::File, PathBuf), String> {
        fs::create_dir_all(&self.dir)
            .map_err(|error| format!("cannot create {}: {error}", self.dir.display()))?;
        let path = self.path_for(key);
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        Ok((file, path))
    }

    fn open_locked(&self, key: &str) -> Result<(fs::File, PathBuf), String> {
        let (file, path) = self.open_raw(key)?;
        // flock() blocks until the exclusive lock is granted; the kernel
        // releases it automatically when the file descriptor is closed.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(format!(
                "cannot lock {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok((file, path))
    }

    fn read_count(file: &mut fs::File) -> Result<usize, String> {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(0))
            .map_err(|error| format!("cannot seek refcount: {error}"))?;
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|error| format!("cannot read refcount: {error}"))?;
        Ok(text.trim().parse::<usize>().unwrap_or(0))
    }

    fn write_count(file: &mut fs::File, value: usize) -> Result<(), String> {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(0))
            .map_err(|error| format!("cannot seek refcount: {error}"))?;
        file.set_len(0)
            .map_err(|error| format!("cannot truncate refcount: {error}"))?;
        file.write_all(format!("{value}\n").as_bytes())
            .map_err(|error| format!("cannot write refcount: {error}"))?;
        file.flush()
            .map_err(|error| format!("cannot flush refcount: {error}"))
    }

    /// Add one reference and return the new count, under `LOCK_EX`.
    pub fn acquire(&self, key: &str) -> Result<usize, String> {
        let (mut file, _path) = self.open_locked(key)?;
        let count = Self::read_count(&mut file)?.saturating_add(1);
        Self::write_count(&mut file, count)?;
        Ok(count)
    }

    /// Drop one reference and return the remaining count, under `LOCK_EX`.
    ///
    /// Releasing an already-empty counter is a no-op returning `0`.
    pub fn release(&self, key: &str) -> Result<usize, String> {
        let (mut file, _path) = self.open_locked(key)?;
        let count = Self::read_count(&mut file)?.saturating_sub(1);
        Self::write_count(&mut file, count)?;
        Ok(count)
    }

    /// Run `action` while holding the exclusive lock for `key`.
    ///
    /// `action` receives the current count and returns `(new_count, value)`.
    /// The counter is only written when the action succeeds, so a failed mount
    /// or unmount leaves the previous state intact. Because mount/unmount run
    /// inside the lock, two processes cannot race between "read 0" and
    /// "mount" (double mount) or "read 1" and "unmount" (early unmount).
    pub fn with_lock<T>(
        &self,
        key: &str,
        action: impl FnOnce(usize) -> Result<(usize, T), String>,
    ) -> Result<T, String> {
        let (mut file, _path) = self.open_locked(key)?;
        let current = Self::read_count(&mut file)?;
        let (new_count, value) = action(current)?;
        Self::write_count(&mut file, new_count)?;
        Ok(value)
    }

    /// Current reference count (locked read; missing file means `0`).
    pub fn count(&self, key: &str) -> Result<usize, String> {
        let (mut file, _path) = self.open_locked(key)?;
        Self::read_count(&mut file)
    }

    /// Force the counter back to zero (used to clear a stale reference file).
    pub fn reset(&self, key: &str) -> Result<(), String> {
        let (mut file, _path) = self.open_locked(key)?;
        Self::write_count(&mut file, 0)
    }

    /// Try to take the exclusive lock without blocking.
    ///
    /// Returns `Ok(false)` when another open file description already holds
    /// the lock. This exists so tests (and stale-mount recovery) can prove the
    /// inter-process exclusion without forking.
    pub fn try_lock_exclusive(&self, key: &str) -> Result<bool, String> {
        let (file, _path) = self.open_raw(key)?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            Ok(true)
        } else {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
                Ok(false)
            } else {
                Err(format!("flock failed: {error}"))
            }
        }
    }
}

impl Default for FileRefStore {
    fn default() -> Self {
        Self::new("/run/tiny-apk")
    }
}

/// Guard against unmounting a shared mount that is no longer there.
pub trait MountProbe {
    /// True when `mountpoint` is currently listed as a mount point.
    fn is_mounted(&self, mountpoint: &Path) -> bool;
}

/// [`MountProbe`] backed by `/proc/mounts`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcMounts;

impl MountProbe for ProcMounts {
    fn is_mounted(&self, mountpoint: &Path) -> bool {
        mountpoint_is_mounted(mountpoint)
    }
}

/// True when `mountpoint` appears in `/proc/mounts`.
pub fn mountpoint_is_mounted(mountpoint: &Path) -> bool {
    let Ok(text) = fs::read_to_string("/proc/mounts") else {
        return false;
    };
    let needle = mountpoint.to_string_lossy();
    text.lines().any(|line| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|field| field == needle)
    })
}

/// Cross-process ephemeral/ondemand session built on [`FileRefStore`].
///
/// The mount happens only when the shared counter transitions `0 -> 1`; the
/// unmount happens only when it transitions `1 -> 0`, under the same `flock`.
#[derive(Debug, Clone)]
pub struct SharedSession {
    refs: FileRefStore,
}

impl SharedSession {
    /// New session using `dir` for its lock+count files.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            refs: FileRefStore::new(dir),
        }
    }

    /// Reference store backing this session.
    pub fn refs(&self) -> &FileRefStore {
        &self.refs
    }

    /// Acquire one reference, mounting first if needed.
    ///
    /// The whole decision runs under the file lock, so concurrent processes
    /// cannot double-mount or clobber each other's in-flight reference. Stale
    /// state is handled in both directions:
    /// * counter `> 0` but mountpoint gone: the counter is reset before mounting;
    /// * counter `0` but mountpoint present: the leftover mount is reused (the
    ///   next `release` at zero will unmount it).
    pub fn acquire<O: MountOps, P: MountProbe>(
        &mut self,
        ops: &mut O,
        probe: &P,
        plan: &EphemeralPlan,
    ) -> Result<usize, String> {
        if plan.mode == LifecycleMode::Offline {
            return Err("offline is not a mount lifecycle mode".into());
        }
        let key = plan.mount_key();
        self.refs.with_lock(&key, |count| {
            let mounted = probe.is_mounted(&plan.mountpoint);
            let base = if count > 0 && !mounted { 0 } else { count };
            if base == 0 && !mounted {
                ops.mount(plan)?;
            }
            let next = base.saturating_add(1);
            Ok((next, next))
        })
    }

    /// Release one reference, unmounting only at `0` for auto-unmount modes.
    ///
    /// The release and the conditional unmount happen under the same lock, so
    /// no peer can acquire between "count reached 0" and "unmount". If the
    /// unmount fails the counter is left unchanged rather than losing a ref.
    ///
    /// Returns `(remaining_refs, unmounted)`.
    pub fn release<O: MountOps, P: MountProbe>(
        &mut self,
        ops: &mut O,
        probe: &P,
        plan: &EphemeralPlan,
    ) -> Result<(usize, bool), String> {
        let key = plan.mount_key();
        self.refs.with_lock(&key, |count| {
            let remaining = count.saturating_sub(1);
            let mut unmounted = false;
            if plan.mode.auto_unmount() && remaining == 0 {
                if probe.is_mounted(&plan.mountpoint) {
                    ops.unmount(plan)?;
                }
                // Nothing left to unmount also counts as done: a crashed peer
                // may already have cleaned it up.
                unmounted = true;
            }
            Ok((remaining, (remaining, unmounted)))
        })
    }

    /// Acquire, run and (for ephemeral) release a plan.
    pub fn run<O: MountOps, P: MountProbe>(
        &mut self,
        ops: &mut O,
        probe: &P,
        plan: &EphemeralPlan,
    ) -> Result<SessionOutcome, String> {
        self.acquire(ops, probe, plan)?;
        let run_result = ops.run(plan);
        if !plan.mode.auto_unmount() {
            // `ondemand` keeps the mount, but this process no longer uses it:
            // drop our reference so `del` can unmount once nobody else holds it.
            let release_result = self.release(ops, probe, plan);
            let (remaining_refs, unmounted) = match release_result {
                Ok(values) => values,
                Err(release_error) => match run_result {
                    Ok(_) => return Err(release_error),
                    Err(run_error) => {
                        return Err(format!(
                            "command failed: {run_error}; release/unmount failed: {release_error}"
                        ));
                    }
                },
            };
            let exit_code = run_result?;
            return Ok(SessionOutcome {
                exit_code,
                remaining_refs,
                unmounted,
            });
        }
        let release_result = self.release(ops, probe, plan);
        let (remaining_refs, unmounted) = match release_result {
            Ok(values) => values,
            Err(release_error) => match run_result {
                Ok(_) => return Err(release_error),
                Err(run_error) => {
                    // Never hide a failed release/unmount behind the command
                    // error: report both so the leak is visible.
                    return Err(format!(
                        "command failed: {run_error}; release/unmount failed: {release_error}"
                    ));
                }
            },
        };
        let exit_code = run_result?;
        Ok(SessionOutcome {
            exit_code,
            remaining_refs,
            unmounted,
        })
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
            lower_images: Vec::new(),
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

    #[test]
    fn dependency_images_are_composed_in_lowerdir_order() {
        let mut plan = plan("app", LifecycleMode::Ephemeral);
        plan.lower_images = vec![
            PathBuf::from("/layers/libfoo.sqfs"),
            PathBuf::from("/layers/musl.sqfs"),
        ];
        assert!(plan.uses_overlay());
        let mounts = plan.lower_mounts();
        assert_eq!(mounts.len(), 3);
        assert_eq!(mounts[0].0, PathBuf::from("/layers/app.sqfs"));
        assert_eq!(mounts[1].0, PathBuf::from("/layers/libfoo.sqfs"));
        assert_eq!(mounts[2].0, PathBuf::from("/layers/musl.sqfs"));
        let mount = plan.mount_argv();
        assert_eq!(mount[0], "mount");
        assert_eq!(mount[3], "overlay");
        let options = &mount[5];
        let lowers = options.strip_prefix("lowerdir=").unwrap();
        let ordered: Vec<&str> = lowers.split(':').collect();
        assert_eq!(
            ordered,
            vec![
                "/run/tinyapk/app.lower",
                "/run/tinyapk/app.lower-0",
                "/run/tinyapk/app.lower-1"
            ]
        );
        let unmounts = plan.lower_umount_argv();
        assert_eq!(unmounts[0], vec!["umount", "/run/tinyapk/app.lower-1"]);
        assert_eq!(unmounts[2], vec!["umount", "/run/tinyapk/app.lower"]);
    }

    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tinyalpine-refs-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[derive(Default)]
    struct TrackingOps {
        log: Rc<RefCell<Vec<String>>>,
        mounted: Rc<Cell<bool>>,
        fail_mount: bool,
    }

    impl MountOps for TrackingOps {
        fn mount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
            if self.fail_mount {
                return Err("mount failed".into());
            }
            self.log.borrow_mut().push(format!("mount {}", plan.package));
            self.mounted.set(true);
            Ok(())
        }

        fn unmount(&mut self, plan: &EphemeralPlan) -> Result<(), String> {
            self.log.borrow_mut().push(format!("umount {}", plan.package));
            self.mounted.set(false);
            Ok(())
        }

        fn run(&mut self, plan: &EphemeralPlan) -> Result<i32, String> {
            self.log.borrow_mut().push(format!("run {}", plan.package));
            Ok(0)
        }
    }

    struct TrackingProbe {
        mounted: Rc<Cell<bool>>,
    }

    impl MountProbe for TrackingProbe {
        fn is_mounted(&self, _mountpoint: &Path) -> bool {
            self.mounted.get()
        }
    }

    #[test]
    fn file_ref_store_counts_under_lock() {
        let dir = unique_dir("counts");
        let store = FileRefStore::new(&dir);
        let key = "/run/tinyapk/ephemeral/pkg";
        assert_eq!(store.count(key).unwrap(), 0);
        assert_eq!(store.acquire(key).unwrap(), 1);
        assert_eq!(store.acquire(key).unwrap(), 2);
        assert_eq!(store.count(key).unwrap(), 2);
        assert_eq!(store.release(key).unwrap(), 1);
        assert_eq!(store.release(key).unwrap(), 0);
        assert_eq!(store.release(key).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_ref_store_lock_is_exclusive_between_descriptors() {
        let dir = unique_dir("flock");
        let store = FileRefStore::new(&dir);
        let key = "/run/tinyapk/ephemeral/pkg";
        // Materialize the lock file, then hold LOCK_EX on a separate descriptor.
        store.acquire(key).unwrap();
        let path = store.path_for(key);
        let held = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let rc = unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0, "failed to take the probe lock");
        // A second open file description cannot take the lock while held.
        assert!(!store.try_lock_exclusive(key).unwrap());
        drop(held);
        assert!(store.try_lock_exclusive(key).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_session_keeps_mount_while_other_process_holds_ref() {
        let dir = unique_dir("shared");
        let log = Rc::new(RefCell::new(Vec::new()));
        let mounted = Rc::new(Cell::new(false));
        let probe = TrackingProbe {
            mounted: mounted.clone(),
        };
        let mut ops_a = TrackingOps {
            log: log.clone(),
            mounted: mounted.clone(),
            fail_mount: false,
        };
        let mut ops_b = TrackingOps {
            log: log.clone(),
            mounted: mounted.clone(),
            fail_mount: false,
        };
        let plan = plan("firefox", LifecycleMode::Ephemeral);
        // Two independent sessions model two `tiny-apk` processes sharing /run.
        let mut process_a = SharedSession::new(&dir);
        let mut process_b = SharedSession::new(&dir);

        assert_eq!(process_a.acquire(&mut ops_a, &probe, &plan).unwrap(), 1);
        assert!(mounted.get());
        assert_eq!(process_b.acquire(&mut ops_b, &probe, &plan).unwrap(), 2);
        assert_eq!(log.borrow().iter().filter(|l| l.starts_with("mount")).count(), 1);

        // First user exits: must NOT unmount because one reference remains.
        let (remaining, unmounted) = process_a.release(&mut ops_a, &probe, &plan).unwrap();
        assert_eq!(remaining, 1);
        assert!(!unmounted);
        assert!(mounted.get());
        assert_eq!(log.borrow().iter().filter(|l| l.starts_with("umount")).count(), 0);

        // Last user exits: exactly now the mount goes away.
        let (remaining, unmounted) = process_b.release(&mut ops_b, &probe, &plan).unwrap();
        assert_eq!(remaining, 0);
        assert!(unmounted);
        assert!(!mounted.get());
        assert_eq!(log.borrow().iter().filter(|l| l.starts_with("umount")).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_session_ondemand_releases_own_ref_but_keeps_mount() {
        let dir = unique_dir("shared-ondemand");
        let log = Rc::new(RefCell::new(Vec::new()));
        let mounted = Rc::new(Cell::new(false));
        let probe = TrackingProbe {
            mounted: mounted.clone(),
        };
        let mut ops = TrackingOps {
            log: log.clone(),
            mounted: mounted.clone(),
            fail_mount: false,
        };
        let mut session = SharedSession::new(&dir);
        let plan = plan("docker", LifecycleMode::OnDemand);

        let first = session.run(&mut ops, &probe, &plan).unwrap();
        assert_eq!(first.remaining_refs, 0);
        assert!(!first.unmounted);
        assert!(mounted.get());
        assert_eq!(session.refs().count(&plan.mount_key()).unwrap(), 0);

        let second = session.run(&mut ops, &probe, &plan).unwrap();
        assert_eq!(second.remaining_refs, 0);
        assert!(mounted.get());
        assert_eq!(
            log.borrow().iter().filter(|l| l.starts_with("mount")).count(),
            1
        );
        assert_eq!(
            log.borrow().iter().filter(|l| l.starts_with("umount")).count(),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_session_recovers_stale_mount_and_stale_counter() {
        // Counter 0 but mountpoint still mounted: reuse, then unmount at zero.
        let dir = unique_dir("stale-mount");
        let log = Rc::new(RefCell::new(Vec::new()));
        let mounted = Rc::new(Cell::new(true));
        let probe = TrackingProbe {
            mounted: mounted.clone(),
        };
        let mut ops = TrackingOps {
            log: log.clone(),
            mounted: mounted.clone(),
            fail_mount: false,
        };
        let mut session = SharedSession::new(&dir);
        let plan = plan("pkg", LifecycleMode::Ephemeral);
        assert_eq!(session.acquire(&mut ops, &probe, &plan).unwrap(), 1);
        assert_eq!(log.borrow().iter().filter(|l| l.starts_with("mount")).count(), 0);
        let (remaining, unmounted) = session.release(&mut ops, &probe, &plan).unwrap();
        assert_eq!(remaining, 0);
        assert!(unmounted);
        let _ = std::fs::remove_dir_all(&dir);

        // Counter > 0 but mountpoint gone: the stale refs are reset and the
        // first new user mounts again.
        let dir = unique_dir("stale-counter");
        let log = Rc::new(RefCell::new(Vec::new()));
        let mounted = Rc::new(Cell::new(false));
        let probe = TrackingProbe {
            mounted: mounted.clone(),
        };
        let mut ops = TrackingOps {
            log: log.clone(),
            mounted: mounted.clone(),
            fail_mount: false,
        };
        let mut session = SharedSession::new(&dir);
        session.refs().acquire(&plan.mount_key()).unwrap();
        session.refs().acquire(&plan.mount_key()).unwrap();
        assert_eq!(
            session.acquire(&mut ops, &probe, &plan).unwrap(),
            1,
            "stale counter must be reset, not inherited"
        );
        assert_eq!(log.borrow().iter().filter(|l| l.starts_with("mount")).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_session_rolls_back_ref_on_mount_failure() {
        let dir = unique_dir("mount-fail");
        let log = Rc::new(RefCell::new(Vec::new()));
        let mounted = Rc::new(Cell::new(false));
        let probe = TrackingProbe {
            mounted: mounted.clone(),
        };
        let mut ops = TrackingOps {
            log,
            mounted,
            fail_mount: true,
        };
        let mut session = SharedSession::new(&dir);
        let plan = plan("broken", LifecycleMode::Ephemeral);
        assert!(session.acquire(&mut ops, &probe, &plan).is_err());
        assert_eq!(session.refs().count(&plan.mount_key()).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_session_reports_run_and_release_errors_together() {
        struct FailingOps;
        impl MountOps for FailingOps {
            fn mount(&mut self, _plan: &EphemeralPlan) -> Result<(), String> {
                Ok(())
            }
            fn unmount(&mut self, _plan: &EphemeralPlan) -> Result<(), String> {
                Err("unmount failed".into())
            }
            fn run(&mut self, _plan: &EphemeralPlan) -> Result<i32, String> {
                Err("command failed".into())
            }
        }
        struct AlwaysMounted;
        impl MountProbe for AlwaysMounted {
            fn is_mounted(&self, _mountpoint: &Path) -> bool {
                true
            }
        }

        let dir = unique_dir("both-fail");
        let mut session = SharedSession::new(&dir);
        let plan = plan("tool", LifecycleMode::Ephemeral);
        let error = session
            .run(&mut FailingOps, &AlwaysMounted, &plan)
            .unwrap_err();
        // Both errors must be surfaced, not just the command failure.
        assert!(error.contains("command failed"), "missing run error: {error}");
        assert!(
            error.contains("unmount failed"),
            "release error was swallowed: {error}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
