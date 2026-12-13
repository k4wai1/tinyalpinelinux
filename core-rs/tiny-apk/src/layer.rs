// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan de capas SquashFS + OverlayFS.
//!
//! Cada *grupo lógico* (o la base) se materializa como una imagen **SquashFS
//! (`zstd`)** de solo lectura. En arranque/activación se montan con `loop,ro`
//! como `lowerdir` de un OverlayFS, y el estado mutable va a un `upperdir`
//! explícito. El primer `lowerdir` de la lista tiene prioridad.
//!
//! ```text
//! lowerdir = /run/tinyapk/lower/<app> : /run/tinyapk/lower/<common> : /run/tinyapk/lower/base
//! upperdir = <persistente> | tmpfs(zram)
//! workdir  = <en el mismo fs que upperdir>
//! ```

use std::path::PathBuf;

/// Especificación de una capa SquashFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSpec {
    /// Nombre lógico (`base`, `common`, `docker`, …).
    pub name: String,
    /// Ruta de la imagen `.sqfs`.
    pub image: PathBuf,
    /// Prioridad (mayor = se coloca más a la izquierda en `lowerdir`).
    pub priority: u16,
    /// Paquetes Alpine que contiene esta capa.
    pub packages: Vec<String>,
}

impl LayerSpec {
    /// Genera el argumento para `mksquashfs` con compresión `zstd`.
    ///
    /// Se ejecuta en el **host de build** (offline), nunca en el sistema vivo.
    /// `mksquashfs <staging_dir> <image> -comp zstd -noappend -all-root`.
    pub fn mksquashfs_argv(&self, staging_dir: &std::path::Path) -> Vec<String> {
        vec![
            "mksquashfs".into(),
            staging_dir.display().to_string(),
            self.image.display().to_string(),
            "-comp".into(),
            "zstd".into(),
            "-noappend".into(),
            "-all-root".into(),
        ]
    }

    /// Argumento `mount` para montar la imagen con loopback de solo lectura.
    ///
    /// `mount -t squashfs -o loop,ro <image> <target>`.
    pub fn mount_argv(&self, target: &std::path::Path) -> Vec<String> {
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
}

/// Backend de la capa superior (estado mutable) del OverlayFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpperSpec {
    /// Persistente en una partición de datos (sobrevive al apagado).
    Persistent(PathBuf),
    /// Volátil en `tmpfs` respaldado por `zram` (se pierde al apagar).
    Volatile,
}

/// Plan completo de composición de una raíz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPlan {
    /// Capas ordenadas de mayor a menor prioridad (izquierda→derecha).
    pub lowers: Vec<LayerSpec>,
    /// Backend del estado mutable.
    pub upper: UpperSpec,
    /// Directorio `workdir` (mismo filesystem que `upperdir`).
    pub work_dir: PathBuf,
    /// Punto de montaje final (destino de `pivot_root`).
    pub merged: PathBuf,
}

impl OverlayPlan {
    /// Construye el valor de la opción `-o` para montar el OverlayFS.
    ///
    /// `lowerdir=A:B:C,upperdir=U,workdir=W`. El orden de `lowers` se respeta
    /// tal cual (el primero tiene prioridad).
    pub fn overlay_options(&self, lower_root: &std::path::Path) -> String {
        let lowers: Vec<String> = self
            .lowers
            .iter()
            .map(|l| lower_root.join(&l.name).display().to_string())
            .collect();
        let upper = match &self.upper {
            UpperSpec::Persistent(p) => p.display().to_string(),
            UpperSpec::Volatile => "/run/tinyapk/upper".to_string(),
        };
        format!(
            "lowerdir={},upperdir={},workdir={}",
            lowers.join(":"),
            upper,
            self.work_dir.display()
        )
    }

    /// Argumento `mount -t overlay` para aplicar el plan.
    pub fn mount_argv(&self, lower_root: &std::path::Path) -> Vec<String> {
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
}

/// Política de persistencia de una ruta mutable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountPolicy {
    /// Persistente entre reinicios (capa `upper` en partición de datos).
    Persistent,
    /// Volátil en RAM (`zram`/`tmpfs`); se pierde al apagar.
    Volatile,
    /// `tmpfs` dedicado, nunca entra en la capa persistente (p. ej. `/run`).
    Ephemeral,
    /// Montaje especial del kernel (`/proc`, `/sys`, `/dev`).
    KernelMount,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_option_order_is_preserved() {
        let plan = OverlayPlan {
            lowers: vec![
                LayerSpec {
                    name: "docker".into(),
                    image: PathBuf::from("/img/docker.sqfs"),
                    priority: 200,
                    packages: vec!["docker".into()],
                },
                LayerSpec {
                    name: "base".into(),
                    image: PathBuf::from("/img/base.sqfs"),
                    priority: 0,
                    packages: vec!["musl".into()],
                },
            ],
            upper: UpperSpec::Volatile,
            work_dir: PathBuf::from("/run/tinyapk/work"),
            merged: PathBuf::from("/run/tinyapk/merged"),
        };
        let opts = plan.overlay_options(std::path::Path::new("/run/tinyapk/lower"));
        assert_eq!(
            opts,
            "lowerdir=/run/tinyapk/lower/docker:/run/tinyapk/lower/base,\
             upperdir=/run/tinyapk/upper,workdir=/run/tinyapk/work"
        );
    }
}
