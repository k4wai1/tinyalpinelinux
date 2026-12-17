// SPDX-License-Identifier: GPL-3.0-or-later
//! `APKINDEX` parser and shared package metadata types.
//!
//! `APKINDEX` is a plain-text sequence of records separated by one blank line.
//! Every field is `X:value`; the first character is the field code. The codes
//! emitted by Alpine v3.25 `main`/`x86_64` are:
//!
//! | Code | Field                | Type                       |
//! |------|----------------------|----------------------------|
//! | `C`  | package checksum     | [`Checksum`]               |
//! | `P`  | package name         | `String`                   |
//! | `V`  | version              | [`AlpineVersion`]          |
//! | `A`  | architecture         | `String`                   |
//! | `S`  | `.apk` size (bytes)  | `u64`                      |
//! | `I`  | installed size       | `u64`                      |
//! | `T`  | description          | `String`                   |
//! | `U`  | URL                  | `String`                   |
//! | `L`  | license              | `String`                   |
//! | `o`  | origin (source pkg)  | `String`                   |
//! | `m`  | maintainer           | `String`                   |
//! | `t`  | build time (unix)    | `i64`                      |
//! | `c`  | aports commit        | `String`                   |
//! | `k`  | provider priority    | `Option<u32>`              |
//! | `D`  | dependencies         | `Vec<Dependency>`          |
//! | `p`  | provides             | `Vec<Provides>`            |
//! | `i`  | install-if           | `Vec<InstallIf>`           |
//!
//! Unknown lowercase codes (forward-compatible additions) are preserved in
//! [`IndexEntry::extra`] instead of silently dropped.
//!
//! Checksum encoding follows apk `blob.c`: the first character is the encoding
//! (`Q` = base64, `X` = hex) and the second is the digest length marker
//! (`1` = SHA-1/20 bytes, `2` = SHA-256/32 bytes). The marker is validated;
//! this was one of the reviewer NITs against the original stub.
//!
//! `install_if` semantics: in apk the whole `i:` field is a dependency list
//! (`apk_dependency_array`), *not* a trigger plus conditions. The package is
//! eligible when **every** token is satisfied by the selected set. See
//! [`InstallIf::is_satisfied_by`].

use crate::apk::version::AlpineVersion;
use std::collections::BTreeMap;

/// Digest algorithm used by an apk checksum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksumAlgo {
    /// SHA-1 (`Q1` base64 or `X1` hex).
    Sha1,
    /// SHA-256 (`Q2` base64 or `X2` hex).
    Sha256,
}

impl ChecksumAlgo {
    /// Raw digest length in bytes.
    pub fn digest_len(self) -> usize {
        match self {
            ChecksumAlgo::Sha1 => 20,
            ChecksumAlgo::Sha256 => 32,
        }
    }
}

/// An Alpine checksum with its encoding algorithm and raw digest bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checksum {
    /// Digest algorithm.
    pub algo: ChecksumAlgo,
    /// Raw digest (`20` or `32` bytes).
    pub digest: Vec<u8>,
}

impl Checksum {
    /// Build a SHA-1 checksum from raw digest bytes.
    pub fn sha1(digest: &[u8]) -> Option<Self> {
        if digest.len() != 20 {
            return None;
        }
        Some(Self {
            algo: ChecksumAlgo::Sha1,
            digest: digest.to_vec(),
        })
    }

    /// Build a SHA-256 checksum from raw digest bytes.
    pub fn sha256(digest: &[u8]) -> Option<Self> {
        if digest.len() != 32 {
            return None;
        }
        Some(Self {
            algo: ChecksumAlgo::Sha256,
            digest: digest.to_vec(),
        })
    }

    /// Parse `Q1…`, `X1…`, `Q2…` or `X2…`.
    ///
    /// The length marker (`1`/`2`) is mandatory and must agree with the number
    /// of decoded bytes. A mismatch is a hard failure.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() < 3 {
            return None;
        }
        let algo = match bytes[1] {
            b'1' => ChecksumAlgo::Sha1,
            b'2' => ChecksumAlgo::Sha256,
            _ => return None,
        };
        let expected = algo.digest_len();
        let digest = match bytes[0] {
            b'Q' => base64_decode(&text[2..])?,
            b'X' => hex_decode(&text[2..])?,
            _ => return None,
        };
        if digest.len() != expected {
            return None;
        }
        Some(Self { algo, digest })
    }

    /// Encode as the `Q1`/`Q2` base64 form used by `APKINDEX`/`installed`.
    pub fn encode(&self) -> String {
        let marker = match self.algo {
            ChecksumAlgo::Sha1 => '1',
            ChecksumAlgo::Sha256 => '2',
        };
        format!("Q{marker}{}", base64_encode(&self.digest))
    }

    /// Lowercase hexadecimal digest.
    pub fn hex(&self) -> String {
        let mut out = String::with_capacity(self.digest.len() * 2);
        for byte in &self.digest {
            out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
        }
        out
    }

    /// Compare against a computed digest of the same algorithm.
    pub fn matches(&self, algo: ChecksumAlgo, digest: &[u8]) -> bool {
        self.algo == algo && self.digest.as_slice() == digest
    }
}

/// Name of a dependency or provide, including its virtual namespace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DepName {
    /// Regular package name (`musl`, `busybox`).
    Package(String),
    /// Shared object SONAME (`so:libc.musl-x86_64.so.1`).
    Soname(String),
    /// Executable (`cmd:busybox`).
    Command(String),
    /// pkg-config module (`pc:openssl`).
    PkgConfig(String),
    /// Absolute installed file (`/bin/sh`).
    Path(String),
}

impl DepName {
    /// Parse a dependency/provide token (without any version operator).
    pub fn parse(token: &str) -> Self {
        if let Some(rest) = token.strip_prefix("so:") {
            DepName::Soname(rest.to_string())
        } else if let Some(rest) = token.strip_prefix("cmd:") {
            DepName::Command(rest.to_string())
        } else if let Some(rest) = token.strip_prefix("pc:") {
            DepName::PkgConfig(rest.to_string())
        } else if token.starts_with('/') {
            DepName::Path(token.to_string())
        } else {
            DepName::Package(token.to_string())
        }
    }

    /// Namespace tag (`package`, `so`, `cmd`, `pc`, `path`).
    pub fn namespace(&self) -> &'static str {
        match self {
            DepName::Package(_) => "package",
            DepName::Soname(_) => "so",
            DepName::Command(_) => "cmd",
            DepName::PkgConfig(_) => "pc",
            DepName::Path(_) => "path",
        }
    }

    /// Bare name without the namespace prefix.
    pub fn bare(&self) -> &str {
        match self {
            DepName::Package(s)
            | DepName::Soname(s)
            | DepName::Command(s)
            | DepName::PkgConfig(s)
            | DepName::Path(s) => s,
        }
    }
}

/// Version comparison operator in a dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepOp {
    /// `=`
    Eq,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `~` (prefix / "compatible with")
    Fuzzy,
    /// `><` identity/checksum constraint (`name><Q1...`).
    Checksum,
}

impl DepOp {
    fn parse(ops: &str) -> Option<Self> {
        match ops {
            "=" | "==" => Some(DepOp::Eq),
            ">" => Some(DepOp::Gt),
            "<" => Some(DepOp::Lt),
            ">=" | "=>" => Some(DepOp::Ge),
            "<=" | "=<" => Some(DepOp::Le),
            "~" => Some(DepOp::Fuzzy),
            "><" => Some(DepOp::Checksum),
            _ => None,
        }
    }

    /// Evaluate the operator for `have` against `want`.
    pub fn matches(self, have: &AlpineVersion, want: &AlpineVersion) -> bool {
        use core::cmp::Ordering;
        match self {
            DepOp::Eq => have.cmp_version(want) == Ordering::Equal,
            DepOp::Gt => have.cmp_version(want) == Ordering::Greater,
            DepOp::Ge => have.cmp_version(want) != Ordering::Less,
            DepOp::Lt => have.cmp_version(want) == Ordering::Less,
            DepOp::Le => have.cmp_version(want) != Ordering::Greater,
            DepOp::Fuzzy => crate::apk::version::fuzzy_matches(have.as_str(), want.as_str()),
            // A checksum constraint can only be evaluated against a package's
            // identity hash, not against an Alpine version.
            DepOp::Checksum => false,
        }
    }
}

impl core::fmt::Display for DepOp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let s = match self {
            DepOp::Eq => "=",
            DepOp::Gt => ">",
            DepOp::Ge => ">=",
            DepOp::Lt => "<",
            DepOp::Le => "<=",
            DepOp::Fuzzy => "~",
            DepOp::Checksum => "><",
        };
        f.write_str(s)
    }
}

/// A single dependency (`pkg`, `pkg>=1.2`, `so:libz.so.1`, `!pkg`).
///
/// `a,b` is an OR group: any alternative satisfies the dependency. `name><Q1…`
/// is an apk identity/checksum constraint. Both are preserved instead of being
/// silently mis-parsed as one bogus package name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// Name (with namespace).
    pub name: DepName,
    /// Version operator, if any.
    pub op: Option<DepOp>,
    /// Required version, if any.
    pub version: Option<AlpineVersion>,
    /// Identity hash for a `><` constraint, if any.
    pub checksum: Option<String>,
    /// `!name` → the named package must **not** be installed.
    pub conflict: bool,
    /// OR alternatives (`a,b` → primary `a`, alternatives `[b]`).
    pub or: Vec<Dependency>,
}

impl Dependency {
    /// Parse a dependency token, including OR groups separated by `,`.
    pub fn parse(token: &str) -> Option<Self> {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        let mut parts = token.split(',');
        let first = parts.next()?;
        let mut dependency = Self::parse_single(first)?;
        for alternative in parts {
            let alternative = alternative.trim();
            if alternative.is_empty() {
                return None;
            }
            let mut alt = Self::parse_single(alternative)?;
            alt.conflict = dependency.conflict;
            alt.or.clear();
            dependency.or.push(alt);
        }
        Some(dependency)
    }

    fn parse_single(token: &str) -> Option<Self> {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        let (conflict, rest) = match token.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, token),
        };
        if rest.is_empty() {
            return None;
        }
        if let Some(open) = rest.find(|c: char| matches!(c, '=' | '<' | '>' | '~')) {
            let name = &rest[..open];
            let ops_len = rest[open..]
                .find(|c: char| !matches!(c, '=' | '<' | '>' | '~'))
                .unwrap_or(rest.len() - open);
            let ops = &rest[open..open + ops_len];
            let value = &rest[open + ops_len..];
            if name.is_empty() || value.is_empty() {
                return None;
            }
            let op = DepOp::parse(ops)?;
            if op == DepOp::Checksum {
                return Some(Self {
                    name: DepName::parse(name),
                    op: Some(op),
                    version: None,
                    checksum: Some(value.to_string()),
                    conflict,
                    or: Vec::new(),
                });
            }
            Some(Self {
                name: DepName::parse(name),
                op: Some(op),
                version: Some(AlpineVersion::parse(value)),
                checksum: None,
                conflict,
                or: Vec::new(),
            })
        } else {
            Some(Self {
                name: DepName::parse(rest),
                op: None,
                version: None,
                checksum: None,
                conflict,
                or: Vec::new(),
            })
        }
    }

    /// Primary dependency plus any OR alternatives.
    pub fn alternatives(&self) -> impl Iterator<Item = &Dependency> {
        core::iter::once(self).chain(self.or.iter())
    }

    /// True if `version` satisfies this dependency (regardless of namespace).
    pub fn version_satisfied(&self, version: &AlpineVersion) -> bool {
        if self.op == Some(DepOp::Checksum) {
            return false;
        }
        match (&self.op, &self.version) {
            (Some(op), Some(want)) => op.matches(version, want),
            _ => true,
        }
    }
}

/// A virtual provide (`so:libz.so.1=1.4`, `cmd:busybox=1.38.0-r9`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provides {
    /// Provided name (with namespace).
    pub name: DepName,
    /// Offered version, if any.
    pub version: Option<AlpineVersion>,
}

impl Provides {
    /// Parse a token from the `p:` field.
    pub fn parse(token: &str) -> Option<Self> {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        match token.split_once('=') {
            Some((name, version)) if !name.is_empty() && !version.is_empty() => Some(Self {
                name: DepName::parse(name),
                version: Some(AlpineVersion::parse(version)),
            }),
            Some(_) => None,
            None => Some(Self {
                name: DepName::parse(token),
                version: None,
            }),
        }
    }
}

/// One `install_if` rule: all conditions must hold for the package to be
/// automatically installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallIf {
    /// Every token of the `i:` field, including the first (often `docs` or a
    /// virtual group name). There is no separate "trigger" token.
    pub conditions: Vec<Dependency>,
}

impl InstallIf {
    /// Parse a full `i:` field.
    pub fn parse(value: &str) -> Option<Self> {
        let conditions: Vec<Dependency> = value
            .split_whitespace()
            .filter_map(Dependency::parse)
            .collect();
        if conditions.is_empty() {
            None
        } else {
            Some(Self { conditions })
        }
    }

    /// Conjunction: true only when every condition is satisfied.
    pub fn is_satisfied_by<F>(&self, mut satisfied: F) -> bool
    where
        F: FnMut(&Dependency) -> bool,
    {
        self.conditions.iter().all(|dep| satisfied(dep))
    }
}

/// One `APKINDEX` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// `C:`
    pub checksum: Checksum,
    /// `P:`
    pub name: String,
    /// `V:`
    pub version: AlpineVersion,
    /// `A:`
    pub arch: String,
    /// `S:` compressed `.apk` size.
    pub size: u64,
    /// `I:` installed size.
    pub installed_size: u64,
    /// `T:`
    pub description: String,
    /// `U:`
    pub url: String,
    /// `L:`
    pub license: String,
    /// `o:`
    pub origin: String,
    /// `m:`
    pub maintainer: String,
    /// `t:`
    pub build_time: i64,
    /// `c:`
    pub commit: String,
    /// `k:`
    pub provider_priority: Option<u32>,
    /// `D:`
    pub depends: Vec<Dependency>,
    /// `p:`
    pub provides: Vec<Provides>,
    /// `i:`
    pub install_if: Vec<InstallIf>,
    /// Unknown forward-compatible fields, preserved verbatim.
    pub extra: BTreeMap<char, String>,
}

impl IndexEntry {
    /// Parse one record (no surrounding blank lines).
    ///
    /// Returns `None` when a mandatory field (`C`, `P`, `V`) is absent or
    /// malformed. Unknown fields are retained in [`IndexEntry::extra`].
    pub fn parse_record(record: &str) -> Option<Self> {
        let mut checksum = None;
        let mut name = None;
        let mut version = None;
        let mut arch = String::new();
        let mut size = 0u64;
        let mut installed_size = 0u64;
        let mut description = String::new();
        let mut url = String::new();
        let mut license = String::new();
        let mut origin = String::new();
        let mut maintainer = String::new();
        let mut build_time = 0i64;
        let mut commit = String::new();
        let mut provider_priority = None;
        let mut depends = Vec::new();
        let mut provides = Vec::new();
        let mut install_if = Vec::new();
        let mut extra = BTreeMap::new();

        for raw_line in record.lines() {
            let line = raw_line.trim_end_matches('\r');
            let Some((code, value)) = split_field(line) else {
                continue;
            };
            match code {
                'C' => checksum = Checksum::parse(value),
                'P' => name = Some(value.to_string()),
                'V' => version = Some(AlpineVersion::parse(value)),
                'A' => arch = value.to_string(),
                'S' => size = value.parse().unwrap_or(0),
                'I' => installed_size = value.parse().unwrap_or(0),
                'T' => description = value.to_string(),
                'U' => url = value.to_string(),
                'L' => license = value.to_string(),
                'o' => origin = value.to_string(),
                'm' => maintainer = value.to_string(),
                't' => build_time = value.parse().unwrap_or(0),
                'c' => commit = value.to_string(),
                'k' => provider_priority = value.parse().ok(),
                'D' => depends = parse_deps(value),
                'p' => provides = parse_provides(value),
                'i' => {
                    if let Some(rule) = InstallIf::parse(value) {
                        install_if.push(rule);
                    }
                }
                other => {
                    extra.insert(other, value.to_string());
                }
            }
        }

        Some(Self {
            checksum: checksum?,
            name: name?,
            version: version?,
            arch,
            size,
            installed_size,
            description,
            url,
            license,
            origin,
            maintainer,
            build_time,
            commit,
            provider_priority,
            depends,
            provides,
            install_if,
            extra,
        })
    }

    /// Build the canonical download URL for this package.
    pub fn download_url(&self, base_url: &str, arch: &str) -> String {
        format!(
            "{}/{}/{}-{}.apk",
            base_url.trim_end_matches('/'),
            arch,
            self.name,
            self.version.as_str()
        )
    }
}

fn split_field(line: &str) -> Option<(char, &str)> {
    let mut chars = line.chars();
    let code = chars.next()?;
    if chars.next()? != ':' {
        return None;
    }
    Some((code, chars.as_str()))
}

/// Parse a full `APKINDEX` document.
pub fn parse_apkindex(text: &str) -> Vec<IndexEntry> {
    let mut out = Vec::new();
    let mut current = String::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            flush_record(&mut current, &mut out);
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    flush_record(&mut current, &mut out);
    out
}

fn flush_record(current: &mut String, out: &mut Vec<IndexEntry>) {
    if current.trim().is_empty() {
        current.clear();
        return;
    }
    if let Some(entry) = IndexEntry::parse_record(current) {
        out.push(entry);
    }
    current.clear();
}

fn parse_deps(value: &str) -> Vec<Dependency> {
    value.split_whitespace().filter_map(Dependency::parse).collect()
}

fn parse_provides(value: &str) -> Vec<Provides> {
    value.split_whitespace().filter_map(Provides::parse).collect()
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = 0usize;
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'=' {
            padding += 1;
            if !bytes[i..].iter().all(|&b| b == b'=') {
                return None;
            }
            continue;
        }
        if padding > 0 {
            return None;
        }
        let value = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    if bits > 0 && (acc & ((1 << bits) - 1)) != 0 {
        return None;
    }
    if padding > 2 {
        return None;
    }
    Some(out)
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZLIB_RECORD: &str = "\
C:Q1qDG2JUDatFRrLWszVx3sU+o38Qo=
P:zlib
V:1.4-r0
A:x86_64
S:56759
I:108376
T:A compression/decompression Library
U:https://zlib.net/
L:Zlib
o:zlib
m:Natanael Copa <ncopa@alpinelinux.org>
t:1793920514
c:b2950bb0ed4be3c96c018350a4d1848316bf211c
D:so:libc.musl-x86_64.so.1
p:so:libz.so.1=1.4";

    #[test]
    fn parses_real_record() {
        let entry = IndexEntry::parse_record(ZLIB_RECORD).expect("record");
        assert_eq!(entry.name, "zlib");
        assert_eq!(entry.version.as_str(), "1.4-r0");
        assert_eq!(entry.size, 56759);
        assert_eq!(entry.installed_size, 108376);
        assert_eq!(entry.depends.len(), 1);
        assert_eq!(
            entry.depends[0].name,
            DepName::Soname("libc.musl-x86_64.so.1".into())
        );
        assert_eq!(entry.provides.len(), 1);
        assert_eq!(entry.provides[0].version.as_ref().unwrap().as_str(), "1.4");
        assert_eq!(entry.checksum.hex().len(), 40);
    }

    #[test]
    fn checksum_parser_validates_length_marker() {
        let good = "Q1qDG2JUDatFRrLWszVx3sU+o38Qo=";
        assert!(Checksum::parse(good).is_some());
        assert!(Checksum::parse("Q2qDG2JUDatFRrLWszVx3sU+o38Qo=").is_none());
        assert!(Checksum::parse("Q3qDG2JUDatFRrLWszVx3sU+o38Qo=").is_none());
        let encoded = Checksum::parse(good).unwrap().encode();
        assert_eq!(encoded, good);
    }

    #[test]
    fn checksum_supports_hex_encoding() {
        let c = Checksum::parse("X1a9993e364706816aba3e25717850c26c9cd0d89d").unwrap();
        assert_eq!(c.algo, ChecksumAlgo::Sha1);
        assert_eq!(c.hex(), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn dependency_namespaces() {
        assert_eq!(Dependency::parse("so:libz.so.1").unwrap().name.namespace(), "so");
        assert_eq!(Dependency::parse("cmd:busybox").unwrap().name.namespace(), "cmd");
        assert_eq!(Dependency::parse("pc:openssl").unwrap().name.namespace(), "pc");
        assert_eq!(Dependency::parse("/bin/sh").unwrap().name.namespace(), "path");
        assert!(Dependency::parse("!bluez-dev").unwrap().conflict);
    }

    #[test]
    fn dependency_version_ops() {
        let dep = Dependency::parse("musl>=1.2.4-r0").unwrap();
        assert_eq!(dep.op, Some(DepOp::Ge));
        assert_eq!(dep.version.as_ref().unwrap().as_str(), "1.2.4-r0");
        assert!(dep.version_satisfied(&AlpineVersion::parse("1.2.5-r0")));
        assert!(!dep.version_satisfied(&AlpineVersion::parse("1.2.3-r9")));
        let fuzzy = Dependency::parse("foo~1.2").unwrap();
        assert_eq!(fuzzy.op, Some(DepOp::Fuzzy));
        assert!(fuzzy.version_satisfied(&AlpineVersion::parse("1.2.9")));
    }

    #[test]
    fn fuzzy_operator_requires_component_prefix_boundary() {
        let dep = Dependency::parse("python3~3.12").unwrap();
        assert_eq!(dep.op, Some(DepOp::Fuzzy));
        // Prefix match: any 3.12.x, including suffixes/revisions of 3.12.
        for have in ["3.12", "3.12.0", "3.12.3-r1", "3.12.3_p1", "3.12_rc1"] {
            assert!(
                dep.version_satisfied(&AlpineVersion::parse(have)),
                "python3~3.12 debe aceptar {have}"
            );
        }
        // Not a raw string prefix: 3.1, 3.13 and 3.120 are different versions.
        for have in ["3.1", "3.13", "3.120"] {
            assert!(
                !dep.version_satisfied(&AlpineVersion::parse(have)),
                "python3~3.12 no debe aceptar {have}"
            );
        }
    }

    #[test]
    fn fuzzy_operator_with_revision_stops_at_revision() {
        let pinned = Dependency::parse("foo~1.2-r0").unwrap();
        assert!(pinned.version_satisfied(&AlpineVersion::parse("1.2-r0")));
        assert!(!pinned.version_satisfied(&AlpineVersion::parse("1.2-r1")));
        assert!(!pinned.version_satisfied(&AlpineVersion::parse("1.2.3-r0")));
        assert!(!pinned.version_satisfied(&AlpineVersion::parse("1.3-r0")));
    }

    #[test]
    fn checksum_operator_is_identity_not_version_range() {
        let tag = Checksum::sha1(&[0u8; 20]).unwrap();
        let token = format!("busybox><{}", tag.encode());
        let dep = Dependency::parse(&token).unwrap();
        assert_eq!(dep.op, Some(DepOp::Checksum));
        // `><` has apk's LESS|GREATER mask, reused by dependencies as an
        // identity (checksum) constraint: it can never match a version alone.
        for version in ["1.0", "1.0-r0", "2.0-r0"] {
            assert!(!dep.version_satisfied(&AlpineVersion::parse(version)));
        }
        assert!(!DepOp::Checksum.matches(
            &AlpineVersion::parse("1.0"),
            &AlpineVersion::parse("1.0")
        ));
        let mut entry = IndexEntry::parse_record(ZLIB_RECORD).unwrap();
        entry.name = "busybox".into();
        entry.checksum = Checksum::sha1(&[0u8; 20]).unwrap();
        assert!(crate::apk::resolver::matches_any(&dep, &entry));
        entry.checksum = Checksum::sha1(&[1u8; 20]).unwrap();
        assert!(!crate::apk::resolver::matches_any(&dep, &entry));
        entry.checksum = Checksum::sha256(&[0u8; 32]).unwrap();
        assert!(!crate::apk::resolver::matches_any(&dep, &entry));
    }

    #[test]
    fn dependency_or_groups_are_parsed() {
        let dep = Dependency::parse("busybox,cmd:sh>=1.0").unwrap();
        assert_eq!(dep.name, DepName::Package("busybox".into()));
        assert_eq!(dep.or.len(), 1);
        assert_eq!(dep.or[0].name, DepName::Command("sh".into()));
        assert_eq!(dep.alternatives().count(), 2);
        assert!(Dependency::parse("a,,b").is_none());
    }

    #[test]
    fn dependency_checksum_operator_is_parsed() {
        let dep = Dependency::parse("busybox><Q1qDG2JUDatFRrLWszVx3sU+o38Qo=").unwrap();
        assert_eq!(dep.op, Some(DepOp::Checksum));
        assert_eq!(
            dep.checksum.as_deref(),
            Some("Q1qDG2JUDatFRrLWszVx3sU+o38Qo=")
        );
        assert!(dep.version.is_none());
        assert!(!dep.version_satisfied(&AlpineVersion::parse("1.0")));
    }

    #[test]
    fn install_if_all_tokens_are_conditions() {
        let rule = InstallIf::parse("docs abuild=3.18.0-r0").unwrap();
        assert_eq!(rule.conditions.len(), 2);
        assert_eq!(rule.conditions[0].name, DepName::Package("docs".into()));
        // Conjunction: `abuild=3.18.0-r0` is still pending, so matching only
        // `docs` is not enough.
        assert!(!rule.is_satisfied_by(|dep| dep.name == DepName::Package("docs".into())));
        assert!(rule.is_satisfied_by(|_| true));
        assert!(!rule.is_satisfied_by(|_| false));
    }

    #[test]
    fn parse_multiple_records() {
        let doc = format!("{ZLIB_RECORD}\n\n{}", ZLIB_RECORD.replace("zlib", "zlib-dev"));
        let entries = parse_apkindex(&doc);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "zlib");
        assert_eq!(entries[1].name, "zlib-dev");
    }

    #[test]
    fn unknown_fields_are_preserved() {
        let record = format!("{ZLIB_RECORD}\nw:future-field");
        let entry = IndexEntry::parse_record(&record).unwrap();
        assert_eq!(entry.extra.get(&'w').map(String::as_str), Some("future-field"));
    }
}
