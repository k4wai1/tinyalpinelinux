// SPDX-License-Identifier: GPL-3.0-or-later
//! SquashFS layer construction and OverlayFS planning.
//!
//! Package data is extracted to a **staging directory on real disk** (never
//! `tmpfs`/`/run`/`/tmp`), then packed with:
//!
//! ```text
//! mksquashfs <staging> <group>.sqfs -comp zstd -noappend -all-root
//! ```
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
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
        let _ = run_command(&[
            "umount".into(),
            self.merged.display().to_string(),
        ]);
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

/// Extract every package into `staging` (on disk).
pub fn stage_packages(packages: &[ApkContainer], staging: &Path) -> Result<StageReport> {
    ensure_disk_staging(staging)?;
    fs::create_dir_all(staging)?;
    let mut report = StageReport::default();
    for package in packages {
        let extracted = package
            .extract_data_to_staging(staging)
            .map_err(|error| LayerError::Config(error.to_string()))?;
        report.packages += 1;
        report.merge(extracted);
    }
    Ok(report)
}

impl StageReport {
    fn merge(&mut self, extracted: ExtractionReport) {
        self.files += extracted.files;
        self.bytes += extracted.bytes;
        self.skipped_special.extend(extracted.skipped_special);
    }
}

/// Stage `packages` into `staging`, then build `image` with zstd.
pub fn build_layer(
    packages: &[ApkContainer],
    staging: &Path,
    image: &Path,
    name: &str,
    priority: u16,
) -> Result<LayerBuildReport> {
    let stage = stage_packages(packages, staging)?;
    let spec = LayerSpec {
        name: name.to_string(),
        image: image.to_path_buf(),
        priority,
        packages: packages
            .iter()
            .map(|package| package.control.pkginfo.pkgname.clone())
            .collect(),
    };
    spec.build(staging)?;
    let image_size = fs::metadata(image).map(|meta| meta.len()).unwrap_or(0);
    Ok(LayerBuildReport {
        stage,
        image: image.to_path_buf(),
        image_size,
    })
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
}
