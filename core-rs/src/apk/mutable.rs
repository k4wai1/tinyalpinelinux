// SPDX-License-Identifier: GPL-3.0-or-later
//! Mutable path table shared by `tiny-apk` and `tiny-persist`.
//!
//! The lower SquashFS layers are read-only. Every write must land either in the
//! OverlayFS `upper` directory or in a dedicated mount. This table is the
//! single source of truth for classifying installed paths:
//!
//! * [`PathClass::ReadOnly`] — shipped by a package, never mutated (`/usr`, `/bin`, `/lib`).
//! * [`PathClass::Persistent`] — must survive reboots (`/etc`, `/var/lib`).
//! * [`PathClass::Volatile`] — survives the session, safe in `zram` (`/var/tmp`, `/var/cache`).
//! * [`PathClass::Ephemeral`] — never persisted (`/run`, `/tmp`, sockets, PID files).
//! * [`PathClass::KernelMount`] — provided by the kernel (`/proc`, `/sys`, `/dev`).
//!
//! The classification uses the **longest matching prefix** so
//! `/var/lib/docker` wins over `/var/lib`, and `/run/docker.sock` wins over
//! `/run`.

use crate::apk::layer::MountPolicy;

/// Coarse class of a filesystem path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathClass {
    /// Read-only package content (`lower`).
    ReadOnly,
    /// Must survive reboots (`upper` on the data partition).
    Persistent,
    /// Session-scoped; suitable for `zram`-backed `tmpfs`.
    Volatile,
    /// Never persisted; `tmpfs` (`/run`, `/tmp`).
    Ephemeral,
    /// Kernel filesystem mounted after `pivot_root`.
    KernelMount,
}

impl PathClass {
    /// Mount policy implied by this class (`None` for read-only content).
    pub fn mount_policy(self) -> Option<MountPolicy> {
        match self {
            PathClass::ReadOnly => None,
            PathClass::Persistent => Some(MountPolicy::Persistent),
            PathClass::Volatile => Some(MountPolicy::Volatile),
            PathClass::Ephemeral => Some(MountPolicy::Ephemeral),
            PathClass::KernelMount => Some(MountPolicy::KernelMount),
        }
    }

    /// True when a write to this path must be redirected to `upper` or a mount.
    pub fn is_writable(self) -> bool {
        self != PathClass::ReadOnly
    }
}

/// One row of the mutable path table.
#[derive(Debug, Clone, Copy)]
pub struct MutablePath {
    /// Absolute path prefix.
    pub path: &'static str,
    /// Persistence policy.
    pub policy: MountPolicy,
    /// Why the path is mutable.
    pub note: &'static str,
}

const fn row(path: &'static str, policy: MountPolicy, note: &'static str) -> MutablePath {
    MutablePath { path, policy, note }
}

/// Known mutable paths (FHS + Alpine conventions).
///
/// Ordering is irrelevant: matching uses the longest prefix.
pub const MUTABLE_PATHS: &[MutablePath] = &[
    // ---- System configuration (persistent) ----
    row("/etc", MountPolicy::Persistent, "configuración global"),
    row("/etc/apk", MountPolicy::Persistent, "repositories, world, arch, trusted keys"),
    row("/etc/apk/keys", MountPolicy::Persistent, "claves RSA de repositorios"),
    row("/etc/apk/repositories", MountPolicy::Persistent, "URLs main/community/edge"),
    row("/etc/apk/world", MountPolicy::Persistent, "paquetes pedidos explícitamente (raíces)"),
    row("/etc/passwd", MountPolicy::Persistent, "cuentas de usuario"),
    row("/etc/shadow", MountPolicy::Persistent, "hashes de contraseñas (0640 root:shadow)"),
    row("/etc/group", MountPolicy::Persistent, "grupos"),
    row("/etc/hostname", MountPolicy::Persistent, "hostname del equipo"),
    row("/etc/hosts", MountPolicy::Persistent, "resolución estática"),
    row("/etc/resolv.conf", MountPolicy::Persistent, "DNS; reescrito por dhcpcd/udhcpc"),
    row("/etc/ssh", MountPolicy::Persistent, "claves de host sshd"),
    row("/etc/ssl", MountPolicy::Persistent, "certificados CA"),
    row("/etc/network", MountPolicy::Persistent, "interfaces, if-up.d"),
    row("/etc/udhcpc", MountPolicy::Persistent, "scripts DHCP"),
    row("/etc/crontabs", MountPolicy::Persistent, "crontab de root"),
    row("/etc/local.d", MountPolicy::Persistent, "scripts locales de arranque"),
    row("/etc/runlevels", MountPolicy::Persistent, "symlinks de servicios OpenRC"),
    // ---- Application state (persistent) ----
    row("/var", MountPolicy::Persistent, "datos variables del sistema"),
    row("/var/lib", MountPolicy::Persistent, "estado de aplicaciones y bases de datos"),
    row("/var/lib/docker", MountPolicy::Persistent, "imágenes/volúmenes/contenedores de dockerd"),
    row("/var/lib/postgresql", MountPolicy::Persistent, "datos de PostgreSQL"),
    row("/var/lib/mysql", MountPolicy::Persistent, "datos de MariaDB/MySQL"),
    row("/var/lib/redis", MountPolicy::Persistent, "RDB/AOF de Redis"),
    row("/var/lib/nginx", MountPolicy::Persistent, "caché/estado de nginx"),
    row("/var/log", MountPolicy::Persistent, "logs"),
    row("/var/spool", MountPolicy::Persistent, "colas (cron, mail)"),
    row("/var/cache/apk", MountPolicy::Persistent, "caché de .apk descargados"),
    // ---- Session-scoped (volatile / zram) ----
    row("/var/tmp", MountPolicy::Volatile, "temporales de sesión"),
    row("/var/cache", MountPolicy::Volatile, "caché reproducible, seguro en zram"),
    // ---- Ephemeral: never persist ----
    row("/run", MountPolicy::Ephemeral, "tmpfs: PID files y sockets"),
    row("/var/run", MountPolicy::Ephemeral, "symlink -> /run"),
    row("/run/docker.sock", MountPolicy::Ephemeral, "socket de control de dockerd"),
    row("/run/postgresql", MountPolicy::Ephemeral, "socket Unix de PostgreSQL"),
    row("/tmp", MountPolicy::Ephemeral, "tmpfs temporal"),
    // ---- Kernel filesystems ----
    row("/proc", MountPolicy::KernelMount, "procfs"),
    row("/sys", MountPolicy::KernelMount, "sysfs"),
    row("/dev", MountPolicy::KernelMount, "devtmpfs"),
    // ---- apk's native database ----
    row(
        "/lib/apk/db",
        MountPolicy::Persistent,
        "BD de apk-tools; tiny-apk mantiene la suya en /var/lib/tinyapk",
    ),
];

/// Classify an absolute path according to the mutable path table.
///
/// Paths that do not match any mutable prefix are [`PathClass::ReadOnly`].
pub fn classify(path: &str) -> PathClass {
    match longest_match(path) {
        Some(policy) => match policy {
            MountPolicy::Persistent => PathClass::Persistent,
            MountPolicy::Volatile => PathClass::Volatile,
            MountPolicy::Ephemeral => PathClass::Ephemeral,
            MountPolicy::KernelMount => PathClass::KernelMount,
        },
        None => PathClass::ReadOnly,
    }
}

/// Mount policy for the most specific mutable prefix of `path`.
pub fn policy_for(path: &str) -> Option<MountPolicy> {
    longest_match(path)
}

fn longest_match(path: &str) -> Option<MountPolicy> {
    let trimmed = path.trim_end_matches('/');
    let mut best: Option<(&MutablePath, usize)> = None;
    for entry in MUTABLE_PATHS {
        if !prefix_matches(trimmed, entry.path) {
            continue;
        }
        if best.map_or(true, |(_, len)| entry.path.len() > len) {
            best = Some((entry, entry.path.len()));
        }
    }
    best.map(|(entry, _)| entry.policy)
}

fn prefix_matches(path: &str, prefix: &str) -> bool {
    if path == prefix {
        return true;
    }
    path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etc_is_persistent() {
        assert_eq!(classify("/etc/passwd"), PathClass::Persistent);
        assert_eq!(policy_for("/etc/apk/world"), Some(MountPolicy::Persistent));
    }

    #[test]
    fn run_is_ephemeral() {
        assert_eq!(classify("/run/docker.sock"), PathClass::Ephemeral);
        assert_eq!(classify("/var/run"), PathClass::Ephemeral);
        assert_eq!(classify("/tmp/build"), PathClass::Ephemeral);
    }

    #[test]
    fn readonly_roots_are_not_mutable() {
        assert_eq!(classify("/usr/bin/busybox"), PathClass::ReadOnly);
        assert_eq!(classify("/bin/sh"), PathClass::ReadOnly);
        assert_eq!(policy_for("/lib/libz.so.1"), None);
    }

    #[test]
    fn longest_prefix_wins() {
        assert_eq!(classify("/var/lib/docker/volumes"), PathClass::Persistent);
        assert_eq!(classify("/var/tmp/work"), PathClass::Volatile);
        assert_eq!(classify("/var/cache/apk/x"), PathClass::Persistent);
        assert_eq!(classify("/var/cache/other"), PathClass::Volatile);
    }

    #[test]
    fn prefix_requires_path_boundary() {
        assert_eq!(classify("/etcetera"), PathClass::ReadOnly);
        assert_eq!(classify("/runtime"), PathClass::ReadOnly);
    }

    #[test]
    fn class_maps_to_policy() {
        assert_eq!(PathClass::Persistent.mount_policy(), Some(MountPolicy::Persistent));
        assert_eq!(PathClass::ReadOnly.mount_policy(), None);
        assert!(PathClass::Ephemeral.is_writable());
        assert!(!PathClass::ReadOnly.is_writable());
    }
}
