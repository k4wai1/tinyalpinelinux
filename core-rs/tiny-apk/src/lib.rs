// SPDX-License-Identifier: GPL-3.0-or-later
//! # tiny-apk
//!
//! Puente entre el ecosistema de paquetes de Alpine Linux (`musl` + `.apk`) y
//! el modelo volátil de TinyAlpine (SquashFS + OverlayFS).
//!
//! Este crate es, por ahora, **diseño + stubs**: el host de auditoría no tiene
//! toolchain Rust ni target `x86_64-unknown-linux-musl`, por lo que no se ha
//! compilado. Ver `DESIGN.md` y `docs/reports/REPORT-002-alpine-apk-bridge.md`.
//!
//! ## Módulos
//! * [`index`]     — esquema del parser de `APKINDEX` y `.PKGINFO`.
//! * [`version`]   — `AlpineVersion` y comparación.
//! * [`container`] — contenedor `.apk` v2 (3 streams gzip) y verificación.
//! * [`resolver`]  — grafo de dependencias de Alpine.
//! * [`layer`]     — plan SquashFS + OverlayFS.
//! * [`mutable`]   — rutas de estado mutable y política de persistencia.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod container;
pub mod index;
pub mod layer;
pub mod mutable;
pub mod resolver;
pub mod version;

pub use index::{Checksum, Dependency, DepName, DepOp, IndexEntry, Provides};
pub use layer::{LayerSpec, MountPolicy, OverlayPlan, UpperSpec};
pub use version::AlpineVersion;
