// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolución del grafo de dependencias de Alpine.
//!
//! # Semántica del modelo de dependencias
//!
//! * `D:` (depend) — lista de [`Dependency`]. Puede referenciar:
//!   - paquete: `musl`, `busybox>=1.36`
//!   - SONAME: `so:libz.so.1`
//!   - comando: `cmd:sh`
//!   - pkg-config: `pc:openssl`
//!   - conflicto: `!pkg`
//! * `p:` (provides) — un paquete puede satisfacer un nombre virtual con una
//!   versión concreta (`so:libz.so.1=1.4`, `cmd:busybox=1.38.0-r9`).
//! * `k:` (provider_priority) — desempata entre varios proveedores del mismo
//!   nombre virtual (mayor gana; ausente = 0).
//! * `i:` (install_if) — instalación *condicional*: se activa si el "mundo"
//!   contiene el disparador y se cumplen las condiciones de versión.
//! * `r:` / `q:` (replaces / replaces_priority) — un paquete sustituye a otro
//!   en el conjunto instalado (relevante al actualizar, no al resolver nuevo).
//!
//! # Estrategia
//!
//! Resolución *greedy con backtracking acotado* por BFS/DFS sobre el `world`:
//! 1. Sembrar la cola con las raíces de `/etc/apk/world`.
//! 2. Para cada dependencia, elegir el mejor candidato: mayor versión que
//!    cumpla la restricción, respetando prioridad de repositorio y `k:`.
//! 3. Detectar conflictos (`!`) y ciclos; fallar con diagnóstico.
//! 4. Aplicar `install_if` una vez estabilizado el conjunto.
//!
//! No se ha compilado (sin toolchain musl). Las firmas son el contrato de
//! diseño para `feat/tiny-apk`.

use crate::index::{Dependency, DepName, IndexEntry, Provides};
use crate::version::AlpineVersion;
use std::collections::HashMap;

/// Índice de un repositorio (resultado de parsear su `APKINDEX`).
#[derive(Debug, Clone)]
pub struct RepoIndex {
    /// Etiqueta del repo (`main`, `community`, `edge/testing`, …).
    pub tag: String,
    /// URL base, p. ej. `https://cdn.alpinelinux.org/v3.25/main`.
    pub base_url: String,
    /// Prioridad de repositorio (mayor = preferido).
    pub priority: u16,
    /// Paquetes indexados.
    pub packages: Vec<IndexEntry>,
}

/// Política de selección de repositorios.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoPolicy {
    /// Sólo ramas estables (`main` + `community`).
    StableOnly,
    /// Permite `edge` (y `testing`).
    AllowEdge,
}

/// Petición de resolución.
#[derive(Debug, Clone)]
pub struct ResolveRequest {
    /// Raíces: paquetes de `/etc/apk/world` (y los `group` solicitados).
    pub world: Vec<Dependency>,
    /// Arquitectura objetivo (p. ej. `x86_64`).
    pub arch: String,
    /// Política de repos.
    pub policy: RepoPolicy,
}

/// Un paquete elegido por el resolutor.
#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    /// Entrada del índice de origen.
    pub entry: IndexEntry,
    /// Etiqueta del repo del que proviene.
    pub repo_tag: String,
    /// URL de descarga del `.apk`.
    pub download_url: String,
}

/// Resultado de la resolución.
#[derive(Debug, Clone, Default)]
pub struct ResolveResult {
    /// Cierre transitivo de paquetes, en orden topológico (dependencias antes).
    pub packages: Vec<ResolvedPackage>,
    /// Nombres de paquetes virtuales satisfechos, para diagnóstico.
    pub satisfied: Vec<String>,
}

/// Error de resolución.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// Un nombre de dependencia no tiene proveedor.
    Unsatisfiable(String),
    /// Conflicto explícito (`!pkg`) con un paquete ya elegido.
    Conflict(String, String),
    /// Ninguna versión cumple la restricción pedida.
    VersionMismatch(String),
    /// Ciclo detectado en el grafo.
    Cycle(Vec<String>),
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::Unsatisfiable(n) => write!(f, "dependencia no satisfacible: {n}"),
            ResolveError::Conflict(a, b) => write!(f, "conflicto: {a} vs {b}"),
            ResolveError::VersionMismatch(n) => write!(f, "sin versión válida para {n}"),
            ResolveError::Cycle(c) => write!(f, "ciclo de dependencias: {c:?}"),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Resolutor de dependencias.
pub struct Resolver<'a> {
    /// Repositorios disponibles, en orden de preferencia.
    pub repos: &'a [RepoIndex],
    /// Índice de `provides` → `(repo_idx, pkg_idx, provides)`.
    provides_index: HashMap<DepName, Vec<(usize, usize)>>,
}

impl<'a> Resolver<'a> {
    /// Construye el resolutor e indexa los `provides` de todos los repos.
    pub fn new(repos: &'a [RepoIndex]) -> Self {
        let mut provides_index: HashMap<DepName, Vec<(usize, usize)>> = HashMap::new();
        for (ri, repo) in repos.iter().enumerate() {
            for (pi, pkg) in repo.packages.iter().enumerate() {
                for Provides { name, .. } in &pkg.provides {
                    provides_index
                        .entry(name.clone())
                        .or_default()
                        .push((ri, pi));
                }
            }
        }
        Self {
            repos,
            provides_index,
        }
    }

    /// Resuelve el cierre transitivo de `req.world`.
    ///
    /// Diseño: pendiente de implementación en `feat/tiny-apk`. Aquí se fija el
    /// contrato y se documenta la estrategia (ver cabecera del módulo).
    pub fn resolve(&self, _req: &ResolveRequest) -> Result<ResolveResult, ResolveError> {
        unimplemented!("algoritmo greedy+backtracking; ver cabecera del módulo")
    }

    /// Devuelve los candidatos (repo_idx, pkg_idx) que satisfacen `dep`.
    ///
    /// Considera tanto paquetes con ese nombre como `provides` del nombre.
    pub fn candidates(&self, dep: &Dependency) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for (ri, repo) in self.repos.iter().enumerate() {
            for (pi, pkg) in repo.packages.iter().enumerate() {
                if dep.name == DepName::Package(pkg.name.clone()) {
                    out.push((ri, pi));
                }
            }
        }
        if let Some(extra) = self.provides_index.get(&dep.name) {
            for &(ri, pi) in extra {
                if !out.contains(&(ri, pi)) {
                    out.push((ri, pi));
                }
            }
        }
        out
    }

    /// Elige el mejor candidato para `dep` según repo-priority, `k:` y versión.
    ///
    /// `None` si no hay ninguno que cumpla la restricción de versión.
    pub fn best_candidate(&self, dep: &Dependency) -> Option<(usize, usize)> {
        self.candidates(dep)
            .into_iter()
            .filter(|&(ri, pi)| {
                let pkg = &self.repos[ri].packages[pi];
                satisfies(dep, pkg)
            })
            .max_by(|&(ra, pa), &(rb, pb)| {
                let a = &self.repos[ra];
                let b = &self.repos[rb];
                let pa_pkg = &a.packages[pa];
                let pb_pkg = &b.packages[pb];
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| {
                        pa_pkg
                            .provider_priority
                            .unwrap_or(0)
                            .cmp(&pb_pkg.provider_priority.unwrap_or(0))
                    })
                    .then_with(|| pa_pkg.version.cmp(&pb_pkg.version))
            })
    }
}

/// ¿El paquete `pkg` satisface la dependencia `dep` (nombre + versión)?
pub fn satisfies(dep: &Dependency, pkg: &IndexEntry) -> bool {
    if dep.conflict {
        return false;
    }
    // Coincidencia directa por nombre de paquete.
    if dep.name == DepName::Package(pkg.name.clone()) {
        return version_ok(dep, &pkg.version);
    }
    // Coincidencia vía provides.
    pkg.provides.iter().any(|p| {
        p.name == dep.name
            && match (&dep.version, &p.version) {
                (Some(want), Some(have)) => compare_version(dep, want, have),
                (Some(_), None) => dep.op.is_none(),
                (None, _) => true,
            }
    })
}

fn version_ok(dep: &Dependency, version: &AlpineVersion) -> bool {
    match &dep.version {
        Some(want) => compare_version(dep, want, version),
        None => true,
    }
}

fn compare_version(dep: &Dependency, want: &AlpineVersion, have: &AlpineVersion) -> bool {
    use crate::index::DepOp::*;
    match dep.op {
        Some(Eq) => have == want,
        Some(Gt) => have > want,
        Some(Ge) => have >= want,
        Some(Lt) => have < want,
        Some(Le) => have <= want,
        Some(Fuzzy) => {
            let w = want.parts();
            let h = have.parts();
            w == &h[..w.len().min(h.len())]
        }
        None => true,
    }
}
