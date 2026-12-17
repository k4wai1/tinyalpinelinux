// SPDX-License-Identifier: GPL-3.0-or-later
//! SquashFS layer construction and OverlayFS planning.
//!
//! Package data is extracted to a **staging directory on real disk** (never
//! `tmpfs`/`/run`/`/tmp` unless explicitly allowed), then packed with:
//!
//! ```text
//! mksquashfs <staging> <group>.sqfs -comp zstd -noappend -all-root
//! ```
//!
//! # Per-package atomic images
//!
//! [`build_package_layer`] builds one `.sqfs` per package inside a unique
//! temporary directory below the staging root. Extraction streams entries one
//! by one, the image is written to a sibling temporary file and atomically
//! renamed, and the package's temporary assembly directory is deleted
//! immediately afterwards (even on failure). This keeps RAM/ZRAM usage bounded
//! when installing large packages such as `python3` or `git`.
//!
//! # Maintainer scripts (opt-in)
//!
//! Alpine `.post-install` and `.trigger` scripts are **not** executed by
//! default. Only when `--run-scripts` is requested by the caller or
//! `TINYAPK_RUN_SCRIPTS=1` is set in the environment are they run inside a
//! `chroot(2)` of the package staging tree with `cwd=/`, a cleared environment
//! and a 120 s timeout. They run as **root** (the caller must already hold
//! `CAP_SYS_CHROOT`/root) and the staging tree must provide `/bin/sh`.
//!
//! At activation time each image is mounted `loop,ro` and composed with
//! OverlayFS:
//!
//! ```text
//! lowerdir=<app>:<common>:<base>   (first entry wins)
//! upperdir=<persistent disk> | <zram-backed tmpfs>
//! workdir=<same filesystem as upperdir>
//! ```
//!
//! Building layers is an **offline build-host** operation; mounting requires
//! `CAP_SYS_ADMIN` and loop-device support. The functions that execute
//! commands are kept separate from the pure planners so they can be unit
//! tested without root.

use crate::apk::container::{ApkContainer, ExtractionReport};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Default timeout for maintainer scripts.
pub const DEFAULT_SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Layer / mount error.
#[derive(Debug)]
pub enum LayerError {
    /// I/O error.
    Io(std::io::Error),
    /// A staging directory is on a volatile filesystem.
    VolatileStaging(String),
    /// A child process failed.
    Command(String),
    /// Invalid configuration.
    Config(String),
}

impl From<std::io::Error> for LayerError {
    fn from(value: std::io::Error) -> Self {
        LayerError::Io(value)
    }
}

impl core::fmt::Display for LayerError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            LayerError::Io(e) => write!(f, "E/S: {e}"),
            LayerError::VolatileStaging(path) => {
                write!(f, "staging volátil prohibido (usa disco): {path}")
            }
            LayerError::Command(message) => write!(f, "comando: {message}"),
            LayerError::Config(message) => write!(f, "configuración: {message}"),
        }
    }
}

impl std::error::Error for LayerError {}

/// Result alias.
pub type Result<T> = std::result::Result<T, LayerError>;

/// Persistence policy for a mutable path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountPolicy {
    /// Persist across reboots (`upper` on the data partition).
    Persistent,
    /// Volatile in RAM (`zram`/`tmpfs`).
    Volatile,
    /// Dedicated `tmpfs`, never persisted (`/run`, `/tmp`).
    Ephemeral,
    /// Kernel filesystem (`/proc`, `/sys`, `/dev`).
    KernelMount,
}

/// Specification of one SquashFS layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSpec {
    /// Logical name (`base`, `common`, `docker`, …).
    pub name: String,
    /// Image path.
    pub image: PathBuf,
    /// Priority (higher is placed first / leftmost in `lowerdir`).
    pub priority: u16,
    /// Packages contained in the layer.
    pub packages: Vec<String>,
}

impl LayerSpec {
    /// Arguments for `mksquashfs` (zstd, deterministic, root-owned).
    pub fn mksquashfs_argv(&self, staging_dir: &Path) -> Vec<String> {
        vec![
            "mksquashfs".into(),
            staging_dir.display().to_string(),
            self.image.display().to_string(),
            "-comp".into(),
            "zstd".into(),
            "-noappend".into(),
            "-all-root".into(),
            "-no-progress".into(),
            "-quiet".into(),
        ]
    }

    /// Arguments for mounting the image read-only through the loop driver.
    pub fn mount_argv(&self, target: &Path) -> Vec<String> {
        vec![
            "mount".into(),
            "-t".into(),
            "squashfs".into(),
            "-o".into(),
            "loop,ro".into(),
            self.image.display().to_string(),
            target.display().to_string(),
        ]
    }

    /// Build the image (offline; requires `mksquashfs` on the build host).
    pub fn build(&self, staging_dir: &Path) -> Result<()> {
        if let Some(parent) = self.image.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ = fs::remove_file(&self.image);
        let argv = self.mksquashfs_argv(staging_dir);
        run_command(&argv)
    }

    /// Build the image into a sibling temporary file and rename it into place
    /// atomically, so a partial `.sqfs` is never visible at `self.image`.
    pub fn build_atomic(&self, staging_dir: &Path) -> Result<()> {
        if let Some(parent) = self.image.parent() {
            fs::create_dir_all(parent)?;
        }
        let file_name = self
            .image
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "layer.sqfs".into());
        let tmp = self.image.with_file_name(format!(
            ".{file_name}.tmp-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_file(&tmp);
        let mut tmp_spec = self.clone();
        tmp_spec.image = tmp.clone();
        let result = tmp_spec.build(staging_dir);
        match result {
            Ok(()) => {
                if let Err(error) = fs::rename(&tmp, &self.image) {
                    let _ = fs::remove_file(&tmp);
                    return Err(error.into());
                }
                Ok(())
            }
            Err(error) => {
                let _ = fs::remove_file(&tmp);
                Err(error)
            }
        }
    }

    /// Mount the image at `target`.
    pub fn mount(&self, target: &Path) -> Result<()> {
        fs::create_dir_all(target)?;
        run_command(&self.mount_argv(target))
    }
}

/// Upper layer backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpperSpec {
    /// Persistent directory on the data partition.
    Persistent(PathBuf),
    /// Volatile directory (zram-backed tmpfs), sibling of `work_dir`.
    Volatile,
}

/// Full OverlayFS composition plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPlan {
    /// Layers, in input order; the planner sorts them by priority.
    pub lowers: Vec<LayerSpec>,
    /// Mutable upper backend.
    pub upper: UpperSpec,
    /// `workdir` (must be on the same filesystem as `upperdir`).
    pub work_dir: PathBuf,
    /// Final merged mount point (`pivot_root` target).
    pub merged: PathBuf,
}

impl OverlayPlan {
    /// Layers ordered from highest to lowest priority (stable by name).
    pub fn sorted_lowers(&self) -> Vec<&LayerSpec> {
        let mut lowers: Vec<&LayerSpec> = self.lowers.iter().collect();
        lowers.sort_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.name.as_str().cmp(right.name.as_str()))
        });
        lowers
    }

    fn upper_dir(&self) -> PathBuf {
        match &self.upper {
            UpperSpec::Persistent(path) => path.clone(),
            UpperSpec::Volatile => self
                .work_dir
                .parent()
                .unwrap_or_else(|| Path::new("/run/tinyapk"))
                .join("upper"),
        }
    }

    /// Value for `mount -o`.
    pub fn overlay_options(&self, lower_root: &Path) -> String {
        let lowers: Vec<String> = self
            .sorted_lowers()
            .iter()
            .map(|layer| lower_root.join(layer.name.as_str()).display().to_string())
            .collect();
        format!(
            "lowerdir={},upperdir={},workdir={}",
            lowers.join(":"),
            self.upper_dir().display(),
            self.work_dir.display()
        )
    }

    /// Arguments for `mount -t overlay`.
    pub fn mount_argv(&self, lower_root: &Path) -> Vec<String> {
        vec![
            "mount".into(),
            "-t".into(),
            "overlay".into(),
            "overlay".into(),
            "-o".into(),
            self.overlay_options(lower_root),
            self.merged.display().to_string(),
        ]
    }

    /// Mount every lower SquashFS image and then the overlay.
    pub fn mount(&self, lower_root: &Path) -> Result<()> {
        fs::create_dir_all(lower_root)?;
        for layer in self.sorted_lowers() {
            layer.mount(&lower_root.join(layer.name.as_str()))?;
        }
        fs::create_dir_all(self.upper_dir())?;
        fs::create_dir_all(&self.work_dir)?;
        fs::create_dir_all(&self.merged)?;
        run_command(&self.mount_argv(lower_root))
    }

    /// Unmount the merged view, then the lower layers (best effort).
    pub fn unmount(&self, lower_root: &Path) {
        let _ = run_command(&["umount".into(), self.merged.display().to_string()]);
        for layer in self.sorted_lowers().iter().rev() {
            let _ = run_command(&[
                "umount".into(),
                lower_root.join(layer.name.as_str()).display().to_string(),
            ]);
        }
    }
}

/// Aggregate result of staging several packages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageReport {
    /// Packages processed.
    pub packages: usize,
    /// Total regular files written.
    pub files: usize,
    /// Total bytes written.
    pub bytes: u64,
    /// Special nodes skipped across packages.
    pub skipped_special: Vec<String>,
}

impl StageReport {
    fn merge(&mut self, extracted: ExtractionReport) {
        self.files += extracted.files;
        self.bytes += extracted.bytes;
        self.skipped_special.extend(extracted.skipped_special);
    }
}

/// Report for a built layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerBuildReport {
    /// Stage totals.
    pub stage: StageReport,
    /// Image path.
    pub image: PathBuf,
    /// Image size in bytes (`0` when not stat-able).
    pub image_size: u64,
}

/// Options for building layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageBuildOptions {
    /// Execute `.post-install` and `.trigger` inside the staging chroot.
    pub run_scripts: bool,
    /// Per-script timeout.
    pub script_timeout: Duration,
}

impl Default for PackageBuildOptions {
    fn default() -> Self {
        Self {
            run_scripts: false,
            script_timeout: DEFAULT_SCRIPT_TIMEOUT,
        }
    }
}

impl PackageBuildOptions {
    /// Options honouring `TINYAPK_RUN_SCRIPTS=1`.
    pub fn from_env() -> Self {
        Self {
            run_scripts: env_run_scripts(),
            script_timeout: DEFAULT_SCRIPT_TIMEOUT,
        }
    }
}

/// Report for one per-package SquashFS image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageLayerReport {
    /// Package name.
    pub package: String,
    /// Stage totals for this package only.
    pub stage: StageReport,
    /// Output image path.
    pub image: PathBuf,
    /// Output image size in bytes.
    pub image_size: u64,
}

/// True when `TINYAPK_RUN_SCRIPTS=1` is set.
pub fn env_run_scripts() -> bool {
    matches!(std::env::var("TINYAPK_RUN_SCRIPTS").as_deref(), Ok("1"))
}

/// Effective staging root: `TINYAPK_STAGE_DIR` when set and non-empty,
/// otherwise the caller-provided directory (`--stage`).
pub fn effective_staging_dir(requested: &Path) -> PathBuf {
    match std::env::var_os("TINYAPK_STAGE_DIR") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => requested.to_path_buf(),
    }
}

/// Refuse volatile staging directories.
///
/// TinyAlpine policy forbids decompressing packages into RAM. A build host may
/// explicitly override this with `TINYAPK_ALLOW_VOLATILE_STAGING=1` when it
/// knows `/tmp` is backed by disk.
pub fn ensure_disk_staging(path: &Path) -> Result<()> {
    if std::env::var_os("TINYAPK_ALLOW_VOLATILE_STAGING").is_some() {
        return Ok(());
    }
    let owned = path.to_string_lossy();
    let text: &str = owned.as_ref();
    for forbidden in ["/tmp", "/run", "/dev/shm", "/proc", "/sys"] {
        if text == forbidden || text.starts_with(&format!("{forbidden}/")) {
            return Err(LayerError::VolatileStaging(text.to_string()));
        }
    }
    Ok(())
}

/// Removes its temporary assembly directory on drop (also on error paths).
struct TempStaging {
    path: PathBuf,
    active: bool,
}

impl TempStaging {
    fn create(root: &Path, label: &str) -> Result<Self> {
        let safe_label: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let safe_label = if safe_label.is_empty() {
            "pkg".into()
        } else {
            safe_label
        };
        loop {
            let path = root.join(format!(
                ".tinyapk-{safe_label}-{}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
                    return Ok(Self { path, active: true });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn cleanup(&mut self) {
        if self.active {
            let _ = fs::remove_dir_all(&self.path);
            self.active = false;
        }
    }
}

impl Drop for TempStaging {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Extract every package into `staging` (on disk).
pub fn stage_packages(packages: &[ApkContainer], staging: &Path) -> Result<StageReport> {
    let staging = effective_staging_dir(staging);
    ensure_disk_staging(&staging)?;
    fs::create_dir_all(&staging)?;
    let mut report = StageReport::default();
    for package in packages {
        let extracted = package
            .extract_data_to_staging(&staging)
            .map_err(|error| LayerError::Config(error.to_string()))?;
        report.packages += 1;
        report.merge(extracted);
    }
    Ok(report)
}

/// Build one `.sqfs` image for a single package.
///
/// Extracts the `.apk` in streaming mode into a unique temporary directory
/// under the effective staging root, optionally runs `.post-install` and
/// `.trigger` in a chroot, writes the SquashFS image atomically, and deletes
/// the temporary directory immediately after `mksquashfs` finishes.
pub fn build_package_layer(
    package: &ApkContainer,
    staging_root: &Path,
    image: &Path,
) -> Result<PackageLayerReport> {
    build_package_layer_with(package, staging_root, image, &PackageBuildOptions::from_env())
}

/// Same as [`build_package_layer`] with explicit options and env-driven
/// script opt-in (`options.run_scripts || TINYAPK_RUN_SCRIPTS=1`).
pub fn build_package_layer_with(
    package: &ApkContainer,
    staging_root: &Path,
    image: &Path,
    options: &PackageBuildOptions,
) -> Result<PackageLayerReport> {
    let root = effective_staging_dir(staging_root);
    ensure_disk_staging(&root)?;
    fs::create_dir_all(&root)?;

    let pkgname = package.control.pkginfo.pkgname.clone();
    let mut temp = TempStaging::create(&root, &pkgname)?;
    let extracted = package
        .extract_data_to_staging(temp.path())
        .map_err(|error| LayerError::Config(error.to_string()))?;
    let mut stage = StageReport {
        packages: 1,
        ..StageReport::default()
    };
    stage.merge(extracted);

    if options.run_scripts || env_run_scripts() {
        run_package_scripts(package, temp.path(), options.script_timeout)?;
    }

    let spec = LayerSpec {
        name: pkgname.clone(),
        image: image.to_path_buf(),
        priority: 0,
        packages: vec![pkgname.clone()],
    };
    spec.build_atomic(temp.path())?;
    temp.cleanup();

    let image_size = fs::metadata(image).map(|meta| meta.len()).unwrap_or(0);
    Ok(PackageLayerReport {
        package: pkgname,
        stage,
        image: image.to_path_buf(),
        image_size,
    })
}

/// Build one `.sqfs` per package into `image_dir`, named `<pkg>-<ver>.sqfs`.
pub fn build_package_layers(
    packages: &[ApkContainer],
    staging_root: &Path,
    image_dir: &Path,
    options: &PackageBuildOptions,
) -> Result<Vec<PackageLayerReport>> {
    fs::create_dir_all(image_dir)?;
    let mut reports = Vec::with_capacity(packages.len());
    for package in packages {
        let name = safe_image_component(&package.control.pkginfo.pkgname);
        let version = safe_image_component(package.control.pkginfo.pkgver.as_str());
        let image = image_dir.join(format!("{name}-{version}.sqfs"));
        reports.push(build_package_layer_with(package, staging_root, &image, options)?);
    }
    Ok(reports)
}

fn safe_image_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "pkg".into()
    } else {
        cleaned
    }
}

/// Stage `packages` into a temporary assembly directory, then build `image`
/// with zstd and remove the assembly directory immediately afterwards.
pub fn build_layer(
    packages: &[ApkContainer],
    staging: &Path,
    image: &Path,
    name: &str,
    priority: u16,
) -> Result<LayerBuildReport> {
    build_layer_with_options(
        packages,
        staging,
        image,
        name,
        priority,
        &PackageBuildOptions::from_env(),
    )
}

/// Same as [`build_layer`] with explicit script options.
pub fn build_layer_with_options(
    packages: &[ApkContainer],
    staging: &Path,
    image: &Path,
    name: &str,
    priority: u16,
    options: &PackageBuildOptions,
) -> Result<LayerBuildReport> {
    if packages.len() == 1 {
        let report = build_package_layer_with(&packages[0], staging, image, options)?;
        return Ok(LayerBuildReport {
            stage: report.stage,
            image: report.image,
            image_size: report.image_size,
        });
    }

    let root = effective_staging_dir(staging);
    ensure_disk_staging(&root)?;
    fs::create_dir_all(&root)?;

    let mut temp = TempStaging::create(&root, name)?;
    let mut stage = StageReport::default();
    for package in packages {
        let extracted = package
            .extract_data_to_staging(temp.path())
            .map_err(|error| LayerError::Config(error.to_string()))?;
        stage.packages += 1;
        stage.merge(extracted);
        if options.run_scripts || env_run_scripts() {
            run_package_scripts(package, temp.path(), options.script_timeout)?;
        }
    }

    let spec = LayerSpec {
        name: name.to_string(),
        image: image.to_path_buf(),
        priority,
        packages: packages
            .iter()
            .map(|package| package.control.pkginfo.pkgname.clone())
            .collect(),
    };
    spec.build_atomic(temp.path())?;
    temp.cleanup();

    let image_size = fs::metadata(image).map(|meta| meta.len()).unwrap_or(0);
    Ok(LayerBuildReport {
        stage,
        image: image.to_path_buf(),
        image_size,
    })
}

/// Run the package's `.post-install` and `.trigger` scripts inside a chroot of
/// `root`. The scripts execute as root in the isolated staging tree.
fn run_package_scripts(
    package: &ApkContainer,
    root: &Path,
    timeout: Duration,
) -> Result<()> {
    let scripts = &package.control.scripts;
    if let Some(body) = &scripts.post_install {
        run_script_in_chroot(root, ".tinyapk-post-install", body, timeout)?;
    }
    if let Some(body) = &scripts.trigger {
        run_script_in_chroot(root, ".tinyapk-trigger", body, timeout)?;
    }
    Ok(())
}

fn run_script_in_chroot(
    root: &Path,
    script_name: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<()> {
    let host_script = root.join(script_name);
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&host_script)?;
        file.write_all(body)?;
        file.flush()?;
    }
    fs::set_permissions(&host_script, fs::Permissions::from_mode(0o755))?;

    let result = (|| -> Result<()> {
        let c_root = CString::new(root.as_os_str().as_encoded_bytes())
            .map_err(|_| LayerError::Config("staging contiene NUL".into()))?;
        let c_slash = CString::new("/").expect("literal sin NUL");

        let mut command = Command::new("/bin/sh");
        command.arg(format!("/{script_name}"));
        command.env_clear();
        command.env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin");
        command.env("HOME", "/root");
        command.env("TMPDIR", "/tmp");
        command.env("LC_ALL", "C");
        command.stdin(Stdio::null());
        command.stdout(Stdio::null());
        command.stderr(Stdio::null());

        // SAFETY: pre_exec runs between fork and exec; chroot(2)/chdir(2) are
        // async-signal-safe syscalls and the CStrings live in the closure.
        unsafe {
            command.pre_exec(move || {
                if libc::chroot(c_root.as_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::chdir(c_slash.as_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        let mut child = command
            .spawn()
            .map_err(|error| LayerError::Command(format!("chroot {script_name}: {error}")))?;
        let start = Instant::now();
        loop {
            match child.try_wait()? {
                Some(status) => {
                    if status.success() {
                        return Ok(());
                    }
                    return Err(LayerError::Command(format!(
                        "script {script_name} falló ({status})"
                    )));
                }
                None => {
                    if start.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(LayerError::Command(format!(
                            "script {script_name} agotó el timeout de {}s",
                            timeout.as_secs()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    })();

    let _ = fs::remove_file(&host_script);
    result
}

fn run_command(argv: &[String]) -> Result<()> {
    let Some((program, args)) = argv.split_first() else {
        return Err(LayerError::Config("argv vacío".into()));
    };
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| LayerError::Command(format!("{program}: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(LayerError::Command(format!(
            "{program} falló ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apk::container::{
        is_protected_path, safe_join, symlink_escapes, ApkContainer,
    };
    use flate2::write::GzEncoder;
    use flate2::Compression;

    fn layer(name: &str, priority: u16) -> LayerSpec {
        LayerSpec {
            name: name.into(),
            image: PathBuf::from(format!("/img/{name}.sqfs")),
            priority,
            packages: Vec::new(),
        }
    }

    #[test]
    fn overlay_order_is_highest_priority_first() {
        let plan = OverlayPlan {
            lowers: vec![layer("base", 0), layer("docker", 200), layer("common", 100)],
            upper: UpperSpec::Volatile,
            work_dir: PathBuf::from("/run/tinyapk/work"),
            merged: PathBuf::from("/run/tinyapk/merged"),
        };
        let options = plan.overlay_options(Path::new("/run/tinyapk/lower"));
        assert!(options.starts_with(
            "lowerdir=/run/tinyapk/lower/docker:/run/tinyapk/lower/common:/run/tinyapk/lower/base"
        ));
        assert!(options.contains("upperdir=/run/tinyapk/upper"));
        assert!(options.contains("workdir=/run/tinyapk/work"));
    }

    #[test]
    fn persistent_upper_uses_explicit_path() {
        let plan = OverlayPlan {
            lowers: vec![layer("base", 0)],
            upper: UpperSpec::Persistent(PathBuf::from("/data/tinyapk/upper")),
            work_dir: PathBuf::from("/data/tinyapk/work"),
            merged: PathBuf::from("/run/tinyapk/merged"),
        };
        let options = plan.overlay_options(Path::new("/run/tinyapk/lower"));
        assert!(options.contains("upperdir=/data/tinyapk/upper"));
    }

    #[test]
    fn mksquashfs_uses_zstd_and_disk_staging() {
        let spec = layer("base", 0);
        let argv = spec.mksquashfs_argv(Path::new("/var/lib/tinyapk/staging/base"));
        assert_eq!(argv[0], "mksquashfs");
        assert!(argv.windows(2).any(|pair| pair[0] == "-comp" && pair[1] == "zstd"));
        assert!(argv.iter().any(|arg| arg == "-all-root"));
        assert!(argv.iter().any(|arg| arg == "-noappend"));
    }

    #[test]
    fn rejects_tmpfs_staging() {
        assert!(ensure_disk_staging(Path::new("/tmp/opencode/stage")).is_err());
        assert!(ensure_disk_staging(Path::new("/run/stage")).is_err());
        assert!(ensure_disk_staging(Path::new("/var/lib/tinyapk/staging")).is_ok());
    }

    #[test]
    fn mount_argv_is_read_only_loop() {
        let spec = layer("base", 0);
        let argv = spec.mount_argv(Path::new("/run/tinyapk/lower/base"));
        assert_eq!(argv[0], "mount");
        assert!(argv.iter().any(|arg| arg == "loop,ro"));
    }

    #[test]
    fn pure_path_helpers_reject_escapes_and_protected_paths() {
        let dest = Path::new("/staging");
        assert_eq!(
            safe_join(dest, "./usr/bin/foo"),
            Some(PathBuf::from("/staging/usr/bin/foo"))
        );
        assert_eq!(safe_join(dest, "../etc/passwd"), None);
        assert_eq!(safe_join(dest, "/etc/passwd"), None);

        assert!(is_protected_path("sbin/modprobe"));
        assert!(is_protected_path("./usr/lib/kmod/modprobe"));
        assert!(is_protected_path("etc/tinyalpine/module-exclusions.conf"));
        assert!(is_protected_path("etc/modprobe.d/tinyalpine-blacklist.conf"));
        assert!(!is_protected_path("usr/bin/modprobe"));

        assert!(symlink_escapes("usr/bin/evil", "/etc/passwd"));
        assert!(symlink_escapes("usr/bin/evil", "../../../etc/passwd"));
        assert!(!symlink_escapes("usr/bin/evil", "hello"));
        assert!(!symlink_escapes("usr/bin/evil", "../lib/hello"));
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn tar_block(
        name: &str,
        size: usize,
        mode: u32,
        typeflag: u8,
        linkname: &str,
    ) -> [u8; 512] {
        let mut block = [0u8; 512];
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(100);
        block[..name_len].copy_from_slice(&name_bytes[..name_len]);
        let mode_text = format!("{mode:07o}\0");
        block[100..108].copy_from_slice(mode_text.as_bytes());
        let size_text = format!("{size:011o}\0");
        block[124..136].copy_from_slice(size_text.as_bytes());
        block[156] = typeflag;
        let link_bytes = linkname.as_bytes();
        let link_len = link_bytes.len().min(100);
        block[157..157 + link_len].copy_from_slice(&link_bytes[..link_len]);
        block[257..263].copy_from_slice(b"ustar\0");
        block[263..265].copy_from_slice(b"00");
        block
    }

    fn build_tar(entries: &[(&str, &[u8], u32, u8, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data, mode, typeflag, linkname) in entries {
            out.extend_from_slice(&tar_block(name, data.len(), *mode, *typeflag, linkname));
            out.extend_from_slice(data);
            let pad = (512 - (data.len() % 512)) % 512;
            out.extend(std::iter::repeat(0u8).take(pad));
        }
        out.extend(std::iter::repeat(0u8).take(1024));
        out
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "tinyapk-test-{label}-{}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&base).unwrap();
        base
    }

    fn synthetic_apk(path: &Path, entries: &[(&str, &[u8], u32, u8, &str)]) -> ApkContainer {
        let sig_tar = vec![0u8; 1024];
        let pkginfo = b"pkgname = testpkg\npkgver = 1.0-r0\narch = x86_64\n";
        let control_tar = build_tar(&[(".PKGINFO", pkginfo, 0o644, b'0', "")]);
        let data_tar = build_tar(entries);
        let mut apk = gzip(&sig_tar);
        apk.extend(gzip(&control_tar));
        apk.extend(gzip(&data_tar));
        fs::write(path, apk).unwrap();
        ApkContainer::open(path).unwrap()
    }

    fn mksquashfs_available() -> bool {
        Command::new("mksquashfs")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[test]
    fn extracts_normal_entry_and_rejects_unsafe_entries() {
        let dir = unique_test_dir("extract");
        let apk_path = dir.join("normal.apk");
        let pkg = synthetic_apk(
            &apk_path,
            &[("usr/bin/hello", b"hi\n", 0o755, b'0', "")],
        );
        let dest = dir.join("out");
        let report = pkg.extract_data_to_staging(&dest).unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(fs::read(dest.join("usr/bin/hello")).unwrap(), b"hi\n");

        for (label, entry) in [
            ("dotdot", ("../escape.txt", b"bad".as_slice(), 0o644, b'0', "")),
            ("abs-symlink", ("usr/bin/evil", b"".as_slice(), 0o777, b'2', "/etc/passwd")),
            ("protected", ("sbin/modprobe", b"bad".as_slice(), 0o755, b'0', "")),
        ] {
            let apk_path = dir.join(format!("{label}.apk"));
            let pkg = synthetic_apk(&apk_path, &[entry]);
            let dest = dir.join(format!("out-{label}"));
            let result = pkg.extract_data_to_staging(&dest);
            assert!(result.is_err(), "la entrada {label} debe rechazarse");
            assert!(!dest.join("sbin/modprobe").exists());
            assert!(!dir.join("escape.txt").exists());
            if label == "abs-symlink" {
                assert!(!dest.join("usr/bin/evil").exists());
            }
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn package_build_removes_temp_dir_after_packaging() {
        if !mksquashfs_available() {
            eprintln!("skip: mksquashfs no está disponible");
            return;
        }
        let dir = unique_test_dir("sqfs");
        let staging = dir.join("staging");
        let image = dir.join("layers/testpkg.sqfs");
        let apk_path = dir.join("testpkg.apk");
        let pkg = synthetic_apk(
            &apk_path,
            &[("usr/bin/hello", b"hi\n", 0o755, b'0', "")],
        );
        let options = PackageBuildOptions {
            run_scripts: false,
            script_timeout: Duration::from_secs(5),
        };
        let report = build_package_layer_with(&pkg, &staging, &image, &options).unwrap();
        assert_eq!(report.package, "testpkg");
        assert_eq!(report.stage.files, 1);
        assert!(image.is_file());
        assert!(report.image_size > 0);
        let leftovers: Vec<_> = fs::read_dir(&staging)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name())
            .collect();
        assert!(
            leftovers.is_empty(),
            "el staging temporal debe borrarse: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn package_build_failure_also_cleans_temp_dir() {
        let dir = unique_test_dir("cleanup");
        let staging = dir.join("staging");
        let image = dir.join("layers/testpkg.sqfs");
        let apk_path = dir.join("testpkg.apk");
        let pkg = synthetic_apk(
            &apk_path,
            &[("usr/bin/hello", b"hi\n", 0o755, b'0', "")],
        );
        let options = PackageBuildOptions {
            run_scripts: false,
            script_timeout: Duration::from_secs(5),
        };
        let _ = build_package_layer_with(&pkg, &staging, &image, &options);
        let leftovers: Vec<_> = fs::read_dir(&staging)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name())
            .collect();
        assert!(
            leftovers.is_empty(),
            "no deben quedar directorios temporales: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
