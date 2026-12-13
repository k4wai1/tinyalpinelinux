// SPDX-License-Identifier: GPL-3.0-or-later
//! Alpine package bridge (`tiny-apk`).
//!
//! This module implements the production side of the Sprint 1 `feat/tiny-apk`
//! scope: parsing `APKINDEX`, reading and verifying `.apk` v2 containers,
//! resolving dependency graphs, staging package data on disk, and planning
//! SquashFS + OverlayFS layers.
//!
//! The modules are deliberately dependency-light. The only external crate used
//! is `flate2` for raw DEFLATE/gzip framing plus the small RustCrypto crates
//! (`sha1`, `sha2`, `rsa`) for checksum and signature verification. See
//! `docs/reports/REPORT-005-tiny-apk.md` for the exact manifest block that the
//! orchestrator must apply to `core-rs/Cargo.toml` at integration time.
//!
//! ```text
//! APKINDEX.tar.gz ──► index ──► resolver ──► container ──► layer ──► overlayfs
//!                                   │             │            │
//!                              versions      checksums     staging on disk
//! ```
//!
//! All paths in this module tree use `crate::apk::…` so that the same files can
//! be compiled either as part of the `core-rs` library (`pub mod apk;`) or
//! directly by the `tiny-apk` binary through `#[path = "../apk/mod.rs"]`.

pub mod container;
pub mod index;
pub mod layer;
pub mod modes;
pub mod mutable;
pub mod resolver;
pub mod search;
pub mod version;

pub use container::{
    ApkContainer, ApkError, ControlSection, ExtractionReport, PkgInfo, Scripts,
};
pub use index::{
    parse_apkindex, Checksum, ChecksumAlgo, Dependency, DepName, DepOp, IndexEntry, InstallIf,
    Provides,
};
pub use layer::{LayerSpec, MountPolicy, OverlayPlan, UpperSpec};
pub use modes::{
    FileRefStore, EphemeralPlan, EphemeralSession, LifecycleMode, ModeTable, MountOps, MountProbe,
    MountRefs, ProcMounts, SessionOutcome, SharedSession,
};
pub use mutable::{classify, policy_for, PathClass};
pub use resolver::{
    RepoIndex, RepoPolicy, ResolveError, ResolveRequest, ResolveResult, ResolvedPackage, Resolver,
};
pub use search::{fuzzy_score, search, SearchHit};
pub use version::{compare, fuzzy_matches, AlpineVersion};
