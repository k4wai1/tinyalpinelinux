// SPDX-License-Identifier: GPL-3.0-or-later
//! Dependency graph resolution over one or more Alpine repositories.
//!
//! # Model
//!
//! * A dependency may name a package, a SONAME (`so:`), a command (`cmd:`), a
//!   pkg-config module (`pc:`), an absolute file (`/bin/sh`), and may carry a
//!   version operator or be negated (`!pkg`).
//! * A package satisfies a dependency directly by name or through a virtual
//!   [`Provides`](crate::apk::index::Provides).
//! * Candidate preference is: repository priority, then `k:` provider
//!   priority, then package version. This mirrors REPORT-002 and apk's
//!   provider sorting.
//! * Conflicts are hard constraints. A conflict can come from the world
//!   (`!pkg`), from a selected package's `D:` field, or from `install_if`
//!   conditions.
//! * `install_if` is applied as a fixpoint after the first resolution: every
//!   package whose **entire** `i:` condition list is satisfied becomes a new
//!   root, then resolution is repeated.
//!
//! The solver is a depth-first search with bounded backtracking. It is
//! deterministic and deliberately bounded (`MAX_STEPS`) to keep the 2 GB
//! budget predictable on pathological graphs.

use crate::apk::index::{DepName, Dependency, DepOp, IndexEntry, Provides};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Candidate identity: `(repository index, package index)`.
pub type Candidate = (usize, usize);

/// Upper bound on recursive solver steps per resolution pass.
const MAX_STEPS: usize = 250_000;
/// Upper bound on candidates tried for one dependency before giving up, so a
/// pathological provider list cannot blow up the backtracking search.
const MAX_CANDIDATE_ATTEMPTS: usize = 256;
/// Upper bound on `install_if` fixpoint rounds.
const MAX_INSTALL_IF_ROUNDS: usize = 16;

/// One repository index.
#[derive(Debug, Clone)]
pub struct RepoIndex {
    /// Short repository tag (`main`, `community`, `edge/testing`, …).
    pub tag: String,
    /// Base URL without the architecture component.
    pub base_url: String,
    /// Priority (higher wins).
    pub priority: u16,
    /// Packages from the repository's `APKINDEX`.
    pub packages: Vec<IndexEntry>,
}

/// Repository selection policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoPolicy {
    /// Only stable repositories (tags without `edge`/`testing`).
    StableOnly,
    /// Allow `edge` and `testing` repositories.
    AllowEdge,
}

/// Resolution request.
#[derive(Debug, Clone)]
pub struct ResolveRequest {
    /// Root dependencies (`/etc/apk/world` plus requested packages).
    pub world: Vec<Dependency>,
    /// Target architecture (e.g. `x86_64`).
    pub arch: String,
    /// Repository policy.
    pub policy: RepoPolicy,
}

/// A package selected by the resolver.
#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    /// Index entry.
    pub entry: IndexEntry,
    /// Repository tag.
    pub repo_tag: String,
    /// Canonical download URL.
    pub download_url: String,
}

/// Resolution output.
#[derive(Debug, Clone, Default)]
pub struct ResolveResult {
    /// Selected packages, dependencies before dependents.
    pub packages: Vec<ResolvedPackage>,
    /// Virtual names provided by the selected set (diagnostics).
    pub satisfied: Vec<String>,
}

/// Resolution failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// No provider exists for a dependency.
    Unsatisfiable(String),
    /// Two packages (or a package and a `!name`) conflict.
    Conflict(String, String),
    /// Providers exist but none matches the requested version.
    VersionMismatch(String),
    /// Unexpected cycle handling fallback.
    Cycle(Vec<String>),
    /// Solver or `install_if` fixpoint exceeded its budget.
    TooComplex(String),
}

impl core::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ResolveError::Unsatisfiable(name) => write!(f, "dependencia no satisfacible: {name}"),
            ResolveError::Conflict(left, right) => write!(f, "conflicto: {left} vs {right}"),
            ResolveError::VersionMismatch(name) => write!(f, "ninguna versión válida para {name}"),
            ResolveError::Cycle(nodes) => write!(f, "ciclo de dependencias: {nodes:?}"),
            ResolveError::TooComplex(reason) => write!(f, "resolución demasiado compleja: {reason}"),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Dependency resolver.
pub struct Resolver<'a> {
    /// Repositories, in input order.
    pub repos: &'a [RepoIndex],
    by_name: HashMap<String, Vec<Candidate>>,
    by_provide: HashMap<DepName, Vec<Candidate>>,
}

impl<'a> Resolver<'a> {
    /// Build the resolver and its name/provide indices.
    pub fn new(repos: &'a [RepoIndex]) -> Self {
        let mut by_name: HashMap<String, Vec<Candidate>> = HashMap::new();
        let mut by_provide: HashMap<DepName, Vec<Candidate>> = HashMap::new();
        for (ri, repo) in repos.iter().enumerate() {
            for (pi, pkg) in repo.packages.iter().enumerate() {
                by_name.entry(pkg.name.clone()).or_default().push((ri, pi));
                for provide in &pkg.provides {
                    by_provide
                        .entry(provide.name.clone())
                        .or_default()
                        .push((ri, pi));
                }
            }
        }
        Self {
            repos,
            by_name,
            by_provide,
        }
    }

    /// All candidate packages that name or provide `dep` or any OR alternative.
    pub fn candidates(&self, dep: &Dependency) -> Vec<Candidate> {
        let mut out = Vec::new();
        for dependency in dep.alternatives() {
            if let DepName::Package(name) = &dependency.name {
                if let Some(list) = self.by_name.get(name) {
                    for candidate in list {
                        if !out.contains(candidate) {
                            out.push(*candidate);
                        }
                    }
                }
            }
            if let Some(list) = self.by_provide.get(&dependency.name) {
                for candidate in list {
                    if !out.contains(candidate) {
                        out.push(*candidate);
                    }
                }
            }
        }
        out
    }

    /// Candidates ordered by OR alternative first, then by preference.
    ///
    /// `a,b` is a true OR group: every candidate of alternative `a` is tried
    /// before any candidate of alternative `b`, so the first *satisfiable*
    /// alternative wins (matching apk). Inside one alternative direct package
    /// names are tried before virtual providers, and both are sorted by
    /// repository priority, provider priority and version.
    fn ranked_candidates(&self, dep: &Dependency, policy: RepoPolicy, arch: &str) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = Vec::new();
        for alternative in dep.alternatives() {
            let mut direct = Vec::new();
            if let DepName::Package(name) = &alternative.name {
                if let Some(list) = self.by_name.get(name) {
                    direct.extend(list.iter().copied());
                }
            }
            let mut provided = Vec::new();
            if let Some(list) = self.by_provide.get(&alternative.name) {
                provided.extend(list.iter().copied());
            }
            let keep = |candidate: &Candidate| {
                let pkg = self.package(*candidate);
                self.repo_allowed(*candidate, policy)
                    && arch_allowed(&pkg.arch, arch)
                    && matches_single(alternative, pkg)
            };
            direct.retain(|candidate| keep(candidate));
            provided.retain(|candidate| keep(candidate));
            direct.sort_by(|left, right| self.candidate_order(*right, *left));
            provided.sort_by(|left, right| self.candidate_order(*right, *left));
            for candidate in direct.into_iter().chain(provided) {
                if !out.contains(&candidate) {
                    out.push(candidate);
                }
            }
        }
        out
    }

    /// Classify where `dep` is available, ignoring the version constraint.
    ///
    /// Returns `(exists_any, exists_for_arch, exists_in_allowed_repo,
    /// filtered_repo_tags)`. Used to produce accurate errors: a package that
    /// exists only behind a repository filtered by policy (or for another
    /// architecture) is distinct from a package whose versions are all too
    /// old/new.
    fn availability(
        &self,
        dep: &Dependency,
        policy: RepoPolicy,
        arch: &str,
    ) -> (bool, bool, bool, Vec<String>) {
        let mut exists_any = false;
        let mut exists_arch = false;
        let mut exists_allowed = false;
        let mut filtered: Vec<String> = Vec::new();
        for alternative in dep.alternatives() {
            let mut candidates: Vec<Candidate> = Vec::new();
            if let DepName::Package(name) = &alternative.name {
                if let Some(list) = self.by_name.get(name) {
                    candidates.extend(list.iter().copied());
                }
            }
            if let Some(list) = self.by_provide.get(&alternative.name) {
                candidates.extend(list.iter().copied());
            }
            for candidate in candidates {
                exists_any = true;
                let pkg = self.package(candidate);
                if !arch_allowed(&pkg.arch, arch) {
                    continue;
                }
                exists_arch = true;
                let repo = &self.repos[candidate.0];
                if repo_allowed(&repo.tag, policy) {
                    exists_allowed = true;
                } else if !filtered.contains(&repo.tag) {
                    filtered.push(repo.tag.clone());
                }
            }
        }
        (exists_any, exists_arch, exists_allowed, filtered)
    }

    /// Best candidate for `dep` for `arch`, or `None` if none satisfies it.
    ///
    /// Filtering mirrors [`Resolver::ranked_candidates`]: repository policy,
    /// architecture compatibility (`all`/`noarch`/`any` match every target)
    /// and the dependency itself (including OR alternatives and provides).
    pub fn best_candidate(
        &self,
        dep: &Dependency,
        policy: RepoPolicy,
        arch: &str,
    ) -> Option<Candidate> {
        self.candidates(dep)
            .into_iter()
            .filter(|&candidate| {
                let pkg = self.package(candidate);
                self.repo_allowed(candidate, policy)
                    && arch_allowed(&pkg.arch, arch)
                    && matches_any(dep, pkg)
            })
            .max_by(|&left, &right| self.candidate_order(left, right))
    }

    /// Solve `req` and return dependencies in topological order.
    pub fn resolve(&self, req: &ResolveRequest) -> Result<ResolveResult, ResolveError> {
        let mut roots = req.world.clone();
        for _ in 0..MAX_INSTALL_IF_ROUNDS {
            let mut selection = Selection::default();
            let mut steps = 0usize;
            self.solve(req.policy, &req.arch, &mut selection, &roots, &mut steps)?;
            let result = self.finish(req, &selection);
            let extra = self.install_if_extra(&result, &selection, req.policy, &req.arch);
            if extra.is_empty() {
                return Ok(result);
            }
            for candidate in extra {
                let pkg = self.package(candidate);
                roots.push(Dependency {
                    name: DepName::Package(pkg.name.clone()),
                    op: Some(DepOp::Eq),
                    version: Some(pkg.version.clone()),
                    checksum: None,
                    conflict: false,
                    or: Vec::new(),
                });
            }
        }
        Err(ResolveError::TooComplex(
            "el fixpoint de install_if no converge".into(),
        ))
    }

    fn package(&self, candidate: Candidate) -> &IndexEntry {
        &self.repos[candidate.0].packages[candidate.1]
    }

    fn repo_allowed(&self, candidate: Candidate, policy: RepoPolicy) -> bool {
        repo_allowed(&self.repos[candidate.0].tag, policy)
    }

    fn candidate_order(&self, left: Candidate, right: Candidate) -> core::cmp::Ordering {
        let left_repo = &self.repos[left.0];
        let right_repo = &self.repos[right.0];
        let left_pkg = &left_repo.packages[left.1];
        let right_pkg = &right_repo.packages[right.1];
        left_repo
            .priority
            .cmp(&right_repo.priority)
            .then_with(|| {
                left_pkg
                    .provider_priority
                    .unwrap_or(0)
                    .cmp(&right_pkg.provider_priority.unwrap_or(0))
            })
            .then_with(|| left_pkg.version.cmp_version(&right_pkg.version))
    }

    fn solve(
        &self,
        policy: RepoPolicy,
        arch: &str,
        selection: &mut Selection,
        queue: &[Dependency],
        steps: &mut usize,
    ) -> Result<(), ResolveError> {
        *steps += 1;
        if *steps > MAX_STEPS {
            return Err(ResolveError::TooComplex(
                "se superó el límite de pasos del solver".into(),
            ));
        }
        let Some((dep, rest)) = queue.split_first() else {
            return Ok(());
        };

        if dep.conflict {
            if selection.matches_any_selected(dep, self) {
                return Err(ResolveError::Conflict(
                    dep.name.bare().to_string(),
                    "paquete ya seleccionado".into(),
                ));
            }
            selection.forbidden.push(dep.clone());
            return self.solve(policy, arch, selection, rest, steps);
        }

        if selection.satisfies(dep, self) {
            return self.solve(policy, arch, selection, rest, steps);
        }

        let candidates = self.ranked_candidates(dep, policy, arch);

        if candidates.is_empty() {
            let (exists_any, exists_arch, exists_allowed, filtered) =
                self.availability(dep, policy, arch);
            let bare = dep.name.bare();
            return Err(if exists_allowed {
                ResolveError::VersionMismatch(bare.to_string())
            } else if exists_arch {
                ResolveError::VersionMismatch(format!(
                    "{bare} (disponible solo en {} filtrado por política)",
                    filtered.join(", ")
                ))
            } else if exists_any {
                ResolveError::VersionMismatch(format!(
                    "{bare} (no disponible para arquitectura {arch})"
                ))
            } else {
                ResolveError::Unsatisfiable(bare.to_string())
            });
        }

        let mut last_error = None;
        for candidate in candidates.into_iter().take(MAX_CANDIDATE_ATTEMPTS) {
            if selection.chosen.contains(&candidate) {
                continue;
            }
            let mut alternative = selection.clone();
            let dependencies = match self.try_add(&mut alternative, candidate) {
                Ok(deps) => deps,
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            let mut next_queue = Vec::with_capacity(rest.len() + dependencies.len());
            next_queue.extend_from_slice(rest);
            next_queue.extend(dependencies);
            match self.solve(policy, arch, &mut alternative, &next_queue, steps) {
                Ok(()) => {
                    *selection = alternative;
                    return Ok(());
                }
                Err(error) => last_error = Some(error),
            }
        }

        Err(last_error.unwrap_or_else(|| {
            ResolveError::Unsatisfiable(dep.name.bare().to_string())
        }))
    }

    fn try_add(
        &self,
        selection: &mut Selection,
        candidate: Candidate,
    ) -> Result<Vec<Dependency>, ResolveError> {
        let pkg = self.package(candidate);
        if selection.names.contains(&pkg.name) {
            return Err(ResolveError::VersionMismatch(pkg.name.clone()));
        }
        for forbidden in &selection.forbidden {
            if matches_any(forbidden, pkg) {
                return Err(ResolveError::Conflict(
                    forbidden.name.bare().to_string(),
                    pkg.name.clone(),
                ));
            }
        }
        for dep in &pkg.depends {
            if dep.conflict && (matches_any(dep, pkg) || selection.matches_any_selected(dep, self)) {
                return Err(ResolveError::Conflict(
                    dep.name.bare().to_string(),
                    pkg.name.clone(),
                ));
            }
        }

        selection.names.insert(pkg.name.clone());
        selection.chosen.push(candidate);
        for dep in &pkg.depends {
            if dep.conflict {
                selection.forbidden.push(dep.clone());
            }
        }
        Ok(pkg
            .depends
            .iter()
            .filter(|dep| !dep.conflict)
            .cloned()
            .collect())
    }

    fn finish(&self, req: &ResolveRequest, selection: &Selection) -> ResolveResult {
        let mut order: Vec<Candidate> = Vec::new();
        let mut visited: HashSet<Candidate> = HashSet::new();
        let mut visiting: HashSet<Candidate> = HashSet::new();
        for &candidate in &selection.chosen {
            self.visit(candidate, selection, &mut visited, &mut visiting, &mut order);
        }

        let packages: Vec<ResolvedPackage> = order
            .into_iter()
            .map(|candidate| {
                let repo = &self.repos[candidate.0];
                let entry = repo.packages[candidate.1].clone();
                let download_url = entry.download_url(&repo.base_url, &req.arch);
                ResolvedPackage {
                    entry,
                    repo_tag: repo.tag.clone(),
                    download_url,
                }
            })
            .collect();

        let mut satisfied = Vec::new();
        for package in &packages {
            for provide in &package.entry.provides {
                let name = provide.name.bare().to_string();
                if !satisfied.contains(&name) {
                    satisfied.push(name);
                }
            }
        }

        ResolveResult {
            packages,
            satisfied,
        }
    }

    fn visit(
        &self,
        candidate: Candidate,
        selection: &Selection,
        visited: &mut HashSet<Candidate>,
        visiting: &mut HashSet<Candidate>,
        order: &mut Vec<Candidate>,
    ) {
        if visited.contains(&candidate) {
            return;
        }
        if !visiting.insert(candidate) {
            return;
        }
        let pkg = self.package(candidate);
        for dep in &pkg.depends {
            if dep.conflict {
                continue;
            }
            if let Some(provider) = selection.find_satisfier(dep, self) {
                self.visit(provider, selection, visited, visiting, order);
            }
        }
        visiting.remove(&candidate);
        if visited.insert(candidate) {
            order.push(candidate);
        }
    }

    fn install_if_extra(
        &self,
        result: &ResolveResult,
        selection: &Selection,
        policy: RepoPolicy,
        arch: &str,
    ) -> Vec<Candidate> {
        let mut best: BTreeMap<String, Candidate> = BTreeMap::new();
        for (ri, repo) in self.repos.iter().enumerate() {
            if !repo_allowed(&repo.tag, policy) {
                continue;
            }
            for (pi, pkg) in repo.packages.iter().enumerate() {
                if selection.names.contains(&pkg.name)
                    || pkg.install_if.is_empty()
                    || !arch_allowed(&pkg.arch, arch)
                {
                    continue;
                }
                let all_hold = pkg
                    .install_if
                    .iter()
                    .all(|rule| rule.is_satisfied_by(|dep| condition_holds(dep, result)));
                if !all_hold {
                    continue;
                }
                let candidate = (ri, pi);
                let replace = match best.get(&pkg.name) {
                    Some(&current) => {
                        self.candidate_order(current, candidate) == core::cmp::Ordering::Less
                    }
                    None => true,
                };
                if replace {
                    best.insert(pkg.name.clone(), candidate);
                }
            }
        }
        best.into_values().collect()
    }
}

#[derive(Clone, Default)]
struct Selection {
    chosen: Vec<Candidate>,
    names: HashSet<String>,
    forbidden: Vec<Dependency>,
}

impl Selection {
    fn satisfies(&self, dep: &Dependency, resolver: &Resolver<'_>) -> bool {
        self.chosen
            .iter()
            .any(|&candidate| satisfies(dep, resolver.package(candidate)))
    }

    /// Positive match against the selected set, ignoring the `conflict` flag.
    /// Used to detect `!pkg` conflicts even though the free `satisfies`
    /// function returns `false` for negated dependencies.
    fn matches_any_selected(&self, dep: &Dependency, resolver: &Resolver<'_>) -> bool {
        self.chosen
            .iter()
            .any(|&candidate| matches_any(dep, resolver.package(candidate)))
    }

    fn find_satisfier(&self, dep: &Dependency, resolver: &Resolver<'_>) -> Option<Candidate> {
        self.chosen
            .iter()
            .copied()
            .find(|&candidate| satisfies(dep, resolver.package(candidate)))
    }
}

/// True when `pkg` satisfies `dep` (conflicts always return `false`).
pub fn satisfies(dep: &Dependency, pkg: &IndexEntry) -> bool {
    if dep.conflict {
        return false;
    }
    matches_any(dep, pkg)
}

/// Positive match ignoring the conflict flag (used for conflict evaluation).
///
/// An OR group matches when any alternative matches; a `><` identity
/// constraint matches only the package whose `C:` checksum is equal.
pub fn matches_any(dep: &Dependency, pkg: &IndexEntry) -> bool {
    dep.alternatives()
        .any(|dependency| matches_single(dependency, pkg))
}

fn matches_single(dep: &Dependency, pkg: &IndexEntry) -> bool {
    if dep.op == Some(DepOp::Checksum) {
        let encoded = pkg.checksum.encode();
        return dep.name == DepName::Package(pkg.name.clone())
            && dep.checksum.as_deref() == Some(encoded.as_str());
    }
    if dep.name == DepName::Package(pkg.name.clone()) {
        return dep.version_satisfied(&pkg.version);
    }
    pkg.provides.iter().any(|provide| provide_matches(dep, provide))
}

fn provide_matches(dep: &Dependency, provide: &Provides) -> bool {
    if provide.name != dep.name {
        return false;
    }
    match &dep.version {
        None => dep.op != Some(DepOp::Checksum),
        Some(_) => match &provide.version {
            Some(version) => dep.version_satisfied(version),
            None => false,
        },
    }
}

fn condition_holds(dep: &Dependency, result: &ResolveResult) -> bool {
    if dep.conflict {
        !result
            .packages
            .iter()
            .any(|package| matches_any(dep, &package.entry))
    } else {
        result
            .packages
            .iter()
            .any(|package| satisfies(dep, &package.entry))
    }
}

#[cfg(test)]
pub fn repo_allowed_for_test(tag: &str, policy: RepoPolicy) -> bool {
    repo_allowed(tag, policy)
}

fn repo_allowed(tag: &str, policy: RepoPolicy) -> bool {
    match policy {
        RepoPolicy::AllowEdge => true,
        RepoPolicy::StableOnly => {
            let lower = tag.to_ascii_lowercase();
            !lower.contains("edge") && !lower.contains("testing")
        }
    }
}

/// True when a package with `pkg_arch` can be installed for `target`.
///
/// `all`/`noarch` packages are architecture-independent (both as candidate
/// and as request target), and an unspecified architecture accepts anything.
pub fn arch_allowed(pkg_arch: &str, target: &str) -> bool {
    let pkg = pkg_arch.trim();
    let target = target.trim();
    if pkg.is_empty() || target.is_empty() {
        return true;
    }
    if is_arch_independent(pkg) || is_arch_independent(target) {
        return true;
    }
    pkg.eq_ignore_ascii_case(target)
}

fn is_arch_independent(arch: &str) -> bool {
    arch.eq_ignore_ascii_case("all")
        || arch.eq_ignore_ascii_case("noarch")
        || arch.eq_ignore_ascii_case("any")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apk::index::Checksum;

    fn pkg(
        name: &str,
        version: &str,
        provides: &[&str],
        depends: &[&str],
        provider_priority: Option<u32>,
    ) -> IndexEntry {
        IndexEntry {
            checksum: Checksum::sha1(&[0u8; 20]).unwrap(),
            name: name.to_string(),
            version: crate::apk::version::AlpineVersion::parse(version),
            arch: "x86_64".into(),
            size: 1,
            installed_size: 1,
            description: String::new(),
            url: String::new(),
            license: String::new(),
            origin: String::new(),
            maintainer: String::new(),
            build_time: 0,
            commit: String::new(),
            provider_priority,
            depends: depends
                .iter()
                .filter_map(|token| Dependency::parse(token))
                .collect(),
            provides: provides
                .iter()
                .filter_map(|token| Provides::parse(token))
                .collect(),
            install_if: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    fn repo(tag: &str, priority: u16, packages: Vec<IndexEntry>) -> RepoIndex {
        RepoIndex {
            tag: tag.into(),
            base_url: format!("https://example.invalid/{tag}"),
            priority,
            packages,
        }
    }

    fn request(world: &[&str]) -> ResolveRequest {
        ResolveRequest {
            world: world
                .iter()
                .filter_map(|token| Dependency::parse(token))
                .collect(),
            arch: "x86_64".into(),
            policy: RepoPolicy::AllowEdge,
        }
    }

    #[test]
    fn resolves_provides_and_orders_dependencies() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("app", "1.0-r0", &[], &["so:libfoo.so.1"], None),
                pkg("libfoo", "1.1-r0", &["so:libfoo.so.1=1.1"], &[], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["app"])).unwrap();
        assert_eq!(result.packages.len(), 2);
        assert_eq!(result.packages[0].entry.name, "libfoo");
        assert_eq!(result.packages[1].entry.name, "app");
        assert_eq!(
            result.packages[1].download_url,
            "https://example.invalid/main/x86_64/app-1.0-r0.apk"
        );
    }

    #[test]
    fn repository_priority_beats_version() {
        let repos = vec![
            repo("main", 10, vec![pkg("foo", "1.0-r0", &[], &[], None)]),
            repo("community", 5, vec![pkg("foo", "2.0-r0", &[], &[], None)]),
        ];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["foo"])).unwrap();
        assert_eq!(result.packages[0].entry.version.as_str(), "1.0-r0");
        assert_eq!(result.packages[0].repo_tag, "main");
    }

    #[test]
    fn provider_priority_is_used_after_repo_priority() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("a", "1.0-r0", &["virtual"], &[], Some(1)),
                pkg("b", "2.0-r0", &["virtual"], &[], Some(5)),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["virtual"])).unwrap();
        assert_eq!(result.packages[0].entry.name, "b");
    }

    #[test]
    fn detects_conflicts() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("app", "1.0-r0", &[], &["!bad"], None),
                pkg("bad", "1.0-r0", &[], &[], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let error = resolver.resolve(&request(&["app", "bad"])).unwrap_err();
        assert!(matches!(error, ResolveError::Conflict(_, _)));
    }

    #[test]
    fn detects_conflicts_regardless_of_order() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("app", "1.0-r0", &[], &["!bad"], None),
                pkg("bad", "1.0-r0", &[], &[], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let error = resolver.resolve(&request(&["bad", "app"])).unwrap_err();
        assert!(matches!(error, ResolveError::Conflict(_, _)));
    }

    #[test]
    fn applies_install_if_fixpoint() {
        let mut docs = pkg("docs", "1.0-r0", &[], &[], None);
        let mut doc_pkg = pkg("foo-doc", "1.0-r0", &[], &[], None);
        doc_pkg.install_if = vec![crate::apk::index::InstallIf::parse("docs").unwrap()];
        docs.install_if.clear();
        let repos = vec![repo("main", 10, vec![docs, doc_pkg])];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["docs"])).unwrap();
        let names: Vec<_> = result.packages.iter().map(|p| p.entry.name.as_str()).collect();
        assert!(names.contains(&"docs"));
        assert!(names.contains(&"foo-doc"));
    }

    #[test]
    fn install_if_requires_all_tokens() {
        let mut pkg_a = pkg("foo-doc", "1.0-r0", &[], &[], None);
        pkg_a.install_if = vec![crate::apk::index::InstallIf::parse("docs abuild=3.0-r0").unwrap()];
        let repos = vec![repo(
            "main",
            10,
            vec![pkg("docs", "1.0-r0", &[], &[], None), pkg_a],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["docs"])).unwrap();
        assert_eq!(result.packages.len(), 1);
        assert_eq!(result.packages[0].entry.name, "docs");
    }

    #[test]
    fn rejects_missing_version() {
        let repos = vec![repo(
            "main",
            10,
            vec![pkg("foo", "1.0-r0", &[], &[], None)],
        )];
        let resolver = Resolver::new(&repos);
        let error = resolver.resolve(&request(&["foo=2.0-r0"])).unwrap_err();
        assert!(matches!(error, ResolveError::VersionMismatch(_)));
    }

    #[test]
    fn stable_policy_filters_edge() {
        let repos = vec![
            repo("main", 10, vec![pkg("foo", "1.0-r0", &[], &[], None)]),
            repo("edge", 20, vec![pkg("foo", "2.0-r0", &[], &[], None)]),
        ];
        let resolver = Resolver::new(&repos);
        let mut req = request(&["foo"]);
        req.policy = RepoPolicy::StableOnly;
        let result = resolver.resolve(&req).unwrap();
        assert_eq!(result.packages[0].entry.version.as_str(), "1.0-r0");
    }

    #[test]
    fn resolves_or_group_using_first_satisfiable_alternative() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("b", "9.0-r0", &[], &[], Some(100)),
                pkg("a", "1.0-r0", &[], &[], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["a,b"])).unwrap();
        assert_eq!(result.packages.len(), 1);
        assert_eq!(result.packages[0].entry.name, "a");
    }

    #[test]
    fn resolves_or_group_falls_back_to_second_alternative() {
        let repos = vec![repo(
            "main",
            10,
            vec![pkg("a", "1.0-r0", &[], &["missing"], None), pkg("b", "1.0-r0", &[], &[], None)],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["a,b"])).unwrap();
        let names: Vec<_> = result.packages.iter().map(|p| p.entry.name.as_str()).collect();
        assert_eq!(names, vec!["b"]);
    }

    #[test]
    fn enforces_version_greater_or_equal() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("foo", "2.5-r0", &[], &[], None),
                pkg("foo", "1.0-r0", &[], &[], None),
                pkg("app", "1.0-r0", &[], &["foo>=2.0"], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["app"])).unwrap();
        let names: Vec<_> = result.packages.iter().map(|p| p.entry.name.as_str()).collect();
        assert_eq!(names, vec!["foo", "app"]);
        assert_eq!(result.packages[0].entry.version.as_str(), "2.5-r0");
    }

    #[test]
    fn enforces_version_ranges_and_exact() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("lib", "1.0-r0", &[], &[], None),
                pkg("lib", "2.0-r0", &[], &[], None),
                pkg("lib", "3.0-r0", &[], &[], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["lib>1.0", "lib<3.0"])).unwrap();
        assert_eq!(result.packages.len(), 1);
        assert_eq!(result.packages[0].entry.version.as_str(), "2.0-r0");
        let result = resolver.resolve(&request(&["lib<=1.0-r0"])).unwrap();
        assert_eq!(result.packages[0].entry.version.as_str(), "1.0-r0");
        let result = resolver.resolve(&request(&["lib=3.0-r0"])).unwrap();
        assert_eq!(result.packages[0].entry.version.as_str(), "3.0-r0");
    }

    #[test]
    fn handles_dependency_cycle_without_looping() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("a", "1.0-r0", &[], &["b"], None),
                pkg("b", "1.0-r0", &[], &["a"], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["a"])).unwrap();
        assert_eq!(result.packages.len(), 2);
        assert_eq!(result.packages[0].entry.name, "b");
        assert_eq!(result.packages[1].entry.name, "a");
    }

    #[test]
    fn backtracks_when_preferred_provider_fails() {
        let repos = vec![repo(
            "main",
            10,
            vec![
                pkg("bad", "1.0-r0", &["virtual"], &["missing"], Some(10)),
                pkg("good", "1.0-r0", &["virtual"], &[], Some(1)),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["virtual"])).unwrap();
        assert_eq!(result.packages.len(), 1);
        assert_eq!(result.packages[0].entry.name, "good");
    }

    #[test]
    fn reports_unsatisfiable_missing_package() {
        let repos = vec![repo("main", 10, vec![pkg("foo", "1.0-r0", &[], &[], None)])];
        let resolver = Resolver::new(&repos);
        let error = resolver.resolve(&request(&["foo", "ghost"])).unwrap_err();
        assert_eq!(error, ResolveError::Unsatisfiable("ghost".into()));
    }

    #[test]
    fn filters_candidates_by_requested_arch() {
        let mut foreign = pkg("foreign", "1.0-r0", &[], &[], None);
        foreign.arch = "aarch64".into();
        let mut noarch = pkg("data", "1.0-r0", &[], &[], None);
        noarch.arch = "noarch".into();
        let mut all = pkg("scripts", "1.0-r0", &[], &[], None);
        all.arch = "all".into();
        let repos = vec![repo(
            "main",
            10,
            vec![
                foreign,
                noarch,
                all,
                pkg("app", "1.0-r0", &[], &["data", "scripts"], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["app"])).unwrap();
        let names: Vec<_> = result.packages.iter().map(|p| p.entry.name.as_str()).collect();
        assert!(names.contains(&"data"));
        assert!(names.contains(&"scripts"));
        assert!(names.contains(&"app"));

        let error = resolver.resolve(&request(&["foreign"])).unwrap_err();
        match error {
            ResolveError::VersionMismatch(message) => {
                assert!(message.contains("foreign"));
                assert!(message.contains("arquitectura x86_64"));
            }
            other => panic!("error inesperado: {other:?}"),
        }

        let mut arm_request = request(&["foreign"]);
        arm_request.arch = "aarch64".into();
        let result = resolver.resolve(&arm_request).unwrap();
        assert_eq!(result.packages[0].entry.name, "foreign");
    }

    #[test]
    fn best_candidate_honours_arch_and_noarch() {
        let mut foreign = pkg("tool", "9.0-r0", &[], &[], None);
        foreign.arch = "aarch64".into();
        let mut native = pkg("tool", "1.0-r0", &[], &[], None);
        native.arch = "x86_64".into();
        let mut data = pkg("data", "1.0-r0", &[], &[], None);
        data.arch = "noarch".into();
        let mut scripts = pkg("scripts", "1.0-r0", &[], &[], None);
        scripts.arch = "all".into();
        let repos = vec![repo("main", 10, vec![foreign, native, data, scripts])];
        let resolver = Resolver::new(&repos);
        let tool = Dependency::parse("tool").unwrap();
        let (repo, index) = resolver
            .best_candidate(&tool, RepoPolicy::AllowEdge, "x86_64")
            .unwrap();
        assert_eq!(resolver.package((repo, index)).version.as_str(), "1.0-r0");
        let (repo, index) = resolver
            .best_candidate(&tool, RepoPolicy::AllowEdge, "aarch64")
            .unwrap();
        assert_eq!(resolver.package((repo, index)).version.as_str(), "9.0-r0");
        assert!(resolver
            .best_candidate(
                &Dependency::parse("data").unwrap(),
                RepoPolicy::AllowEdge,
                "riscv64"
            )
            .is_some());
        assert!(resolver
            .best_candidate(
                &Dependency::parse("scripts").unwrap(),
                RepoPolicy::AllowEdge,
                "riscv64"
            )
            .is_some());
        assert!(resolver
            .best_candidate(&tool, RepoPolicy::AllowEdge, "riscv64")
            .is_none());
    }

    #[test]
    fn excludes_transitive_dependency_of_wrong_arch() {
        let mut foreign = pkg("foreign", "1.0-r0", &[], &[], None);
        foreign.arch = "aarch64".into();
        let repos = vec![repo(
            "main",
            10,
            vec![foreign, pkg("app", "1.0-r0", &[], &["foreign"], None)],
        )];
        let resolver = Resolver::new(&repos);
        let error = resolver.resolve(&request(&["app"])).unwrap_err();
        assert!(matches!(error, ResolveError::VersionMismatch(_)));
    }

    #[test]
    fn version_mismatch_reports_repo_filtered_by_policy() {
        let repos = vec![
            repo("main", 10, vec![pkg("base", "1.0-r0", &[], &[], None)]),
            repo("edge", 20, vec![pkg("foo", "2.0-r0", &[], &[], None)]),
        ];
        let resolver = Resolver::new(&repos);
        let mut req = request(&["foo"]);
        req.policy = RepoPolicy::StableOnly;
        let error = resolver.resolve(&req).unwrap_err();
        match error {
            ResolveError::VersionMismatch(message) => {
                assert!(message.contains("foo"));
                assert!(message.contains("edge"));
                assert!(message.contains("filtrado por política"));
            }
            other => panic!("error inesperado: {other:?}"),
        }
    }

    #[test]
    fn resolves_fuzzy_provides_and_checksum_constraint() {
        let mut old = pkg("busybox", "1.0-r0", &[], &[], None);
        old.checksum = Checksum::sha1(&[0u8; 20]).unwrap();
        let mut new = pkg("busybox", "2.0-r0", &[], &[], None);
        new.checksum = Checksum::sha1(&[1u8; 20]).unwrap();
        let token = format!("busybox><{}", old.checksum.encode());
        let repos = vec![repo(
            "main",
            10,
            vec![
                old,
                new,
                pkg("app", "1.0-r0", &[], &["python3~3.12"], None),
                pkg("python3", "3.12.3-r1", &[], &[], None),
            ],
        )];
        let resolver = Resolver::new(&repos);
        let result = resolver.resolve(&request(&["app", &token])).unwrap();
        let names: Vec<_> = result.packages.iter().map(|p| p.entry.name.as_str()).collect();
        assert!(names.contains(&"python3"));
        let busybox = result
            .packages
            .iter()
            .find(|package| package.entry.name == "busybox")
            .expect("busybox seleccionado por checksum");
        assert_eq!(busybox.entry.version.as_str(), "1.0-r0");
    }
}
