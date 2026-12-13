// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas con estado mutable que requieren OverlayFS / montajes dedicados.
//!
//! En TinyAlpine el `lowerdir` (SquashFS) es de solo lectura. Toda escritura
//! cae en el `upperdir` del OverlayFS o en un montaje dedicado. La siguiente
//! tabla clasifica las rutas que **no** pueden vivir sólo en la capa de solo
//! lectura. Es la fuente de verdad para `tiny-persist` y `tiny-apk`.
//!
//! Regla de oro: **los sockets, PID files y `/run` nunca se persisten**; las
//! claves y configuraciones sí (o se regeneran en el primer arranque).

use crate::layer::MountPolicy;

/// Una ruta mutable y su política.
#[derive(Debug, Clone, Copy)]
pub struct MutablePath {
    /// Ruta absoluta.
    pub path: &'static str,
    /// Política de montaje/persistencia.
    pub policy: MountPolicy,
    /// Motivo / qué escribe ahí.
    pub note: &'static str,
}

/// Tabla de rutas mutables conocidas (FHS + convenciones Alpine).
pub const MUTABLE_PATHS: &[MutablePath] = &[
    // ---- Configuración del sistema (persistente) ----
    MutablePath { path: "/etc", policy: MountPolicy::Persistent, note: "configuración global; gran parte se edita de fábrica" },
    MutablePath { path: "/etc/apk", policy: MountPolicy::Persistent, note: "repositories, world, arch, keys de confianza" },
    MutablePath { path: "/etc/apk/keys", policy: MountPolicy::Persistent, note: "claves RSA de repositorios; rotación manual" },
    MutablePath { path: "/etc/apk/repositories", policy: MountPolicy::Persistent, note: "URLs main/community/edge" },
    MutablePath { path: "/etc/apk/world", policy: MountPolicy::Persistent, note: "paquetes pedidos explícitamente (raíces)" },
    MutablePath { path: "/etc/passwd", policy: MountPolicy::Persistent, note: "cuentas de usuario" },
    MutablePath { path: "/etc/shadow", policy: MountPolicy::Persistent, note: "hashes de contraseñas (modo 640 root:shadow)" },
    MutablePath { path: "/etc/group", policy: MountPolicy::Persistent, note: "grupos (shadow, render, docker…)" },
    MutablePath { path: "/etc/hostname", policy: MountPolicy::Persistent, note: "hostname del equipo" },
    MutablePath { path: "/etc/hosts", policy: MountPolicy::Persistent, note: "resolución estática" },
    MutablePath { path: "/etc/resolv.conf", policy: MountPolicy::Persistent, note: "DNS; reescrito por dhcpcd/udhcpc" },
    MutablePath { path: "/etc/ssh", policy: MountPolicy::Persistent, note: "claves de host sshd; regenerar sólo en primer arranque" },
    MutablePath { path: "/etc/ssl", policy: MountPolicy::Persistent, note: "certificados CA (ca-certificates)" },
    MutablePath { path: "/etc/network", policy: MountPolicy::Persistent, note: "interfaces, if-up.d/…" },
    MutablePath { path: "/etc/udhcpc", policy: MountPolicy::Persistent, note: "scripts DHCP del cliente" },
    MutablePath { path: "/etc/crontabs", policy: MountPolicy::Persistent, note: "crontab de root" },
    MutablePath { path: "/etc/local.d", policy: MountPolicy::Persistent, note: "scripts locales de arranque (OpenRC)" },
    MutablePath { path: "/etc/runlevels", policy: MountPolicy::Persistent, note: "symlinks de servicios OpenRC" },
    // ---- Datos y registros (persistente) ----
    MutablePath { path: "/var", policy: MountPolicy::Persistent, note: "datos variables del sistema" },
    MutablePath { path: "/var/lib", policy: MountPolicy::Persistent, note: "estado de aplicaciones y bases de datos" },
    MutablePath { path: "/var/lib/docker", policy: MountPolicy::Persistent, note: "imágenes/volúmenes/contenedores de dockerd (pesado; ideal partición aparte)" },
    MutablePath { path: "/var/lib/postgresql", policy: MountPolicy::Persistent, note: "datos de PostgreSQL" },
    MutablePath { path: "/var/lib/mysql", policy: MountPolicy::Persistent, note: "datos de MariaDB/MySQL" },
    MutablePath { path: "/var/lib/redis", policy: MountPolicy::Persistent, note: "RDB/AOF de Redis" },
    MutablePath { path: "/var/lib/nginx", policy: MountPolicy::Persistent, note: "caché/estado de nginx" },
    MutablePath { path: "/var/log", policy: MountPolicy::Persistent, note: "logs; puede rotarse y opcionalmente ir a tmpfs/zram" },
    MutablePath { path: "/var/spool", policy: MountPolicy::Persistent, note: "colas (cron, mail)" },
    MutablePath { path: "/var/cache/apk", policy: MountPolicy::Persistent, note: "caché de .apk descargados" },
    MutablePath { path: "/var/tmp", policy: MountPolicy::Volatile, note: "temporales persistentes-ligeros; seguro en zram/tmpfs" },
    // ---- Efímero: nunca persistir ----
    MutablePath { path: "/run", policy: MountPolicy::Ephemeral, note: "tmpfs: PID files y sockets de servicios" },
    MutablePath { path: "/var/run", policy: MountPolicy::Ephemeral, note: "symlink -> /run en Alpine moderno" },
    MutablePath { path: "/run/docker.sock", policy: MountPolicy::Ephemeral, note: "socket de control de dockerd" },
    MutablePath { path: "/run/postgresql", policy: MountPolicy::Ephemeral, note: "socket Unix de PostgreSQL" },
    MutablePath { path: "/tmp", policy: MountPolicy::Ephemeral, note: "tmpfs temporal" },
    // ---- Montajes especiales del kernel ----
    MutablePath { path: "/proc", policy: MountPolicy::KernelMount, note: "procfs" },
    MutablePath { path: "/sys", policy: MountPolicy::KernelMount, note: "sysfs" },
    MutablePath { path: "/dev", policy: MountPolicy::KernelMount, note: "devtmpfs" },
    // ---- BD nativa de apk (¡atención!) ----
    MutablePath { path: "/lib/apk/db", policy: MountPolicy::Persistent, note: "BD de apk-tools (installed/scripts.tar.gz/triggers); escribible; tiny-apk usa /var/lib/tinyapk" },
];

/// Devuelve la política de la ruta mutable que mejor (más específicamente)
/// aplica a `path`.
///
/// Elegimos el prefijo más largo que coincida con `/` como frontera. Las rutas
/// que no sean mutables (`/usr`, `/bin`, `/lib`…) devuelven `None` (solo
/// lectura desde `lower`).
pub fn policy_for(path: &str) -> Option<MountPolicy> {
    let mut best: Option<(&MutablePath, usize)> = None;
    for m in MUTABLE_PATHS {
        if path == m.path || path.starts_with(&format!("{}/", m.path)) {
            let len = m.path.len();
            if best.map_or(true, |(_, l)| len > l) {
                best = Some((m, len));
            }
        }
    }
    best.map(|(m, _)| m.policy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etc_is_persistent() {
        assert_eq!(policy_for("/etc/passwd"), Some(MountPolicy::Persistent));
        assert_eq!(policy_for("/etc/apk/world"), Some(MountPolicy::Persistent));
    }

    #[test]
    fn run_is_ephemeral() {
        assert_eq!(policy_for("/run/docker.sock"), Some(MountPolicy::Ephemeral));
        assert_eq!(policy_for("/var/run"), Some(MountPolicy::Ephemeral));
    }

    #[test]
    fn readonly_roots_have_no_policy() {
        assert_eq!(policy_for("/usr/bin/busybox"), None);
        assert_eq!(policy_for("/bin/sh"), None);
    }

    #[test]
    fn var_lib_is_persistent() {
        assert_eq!(policy_for("/var/lib/docker"), Some(MountPolicy::Persistent));
    }
}
