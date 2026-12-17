// SPDX-License-Identifier: GPL-3.0-or-later
//! Alpine version comparison (`AlpineVersion`).
//!
//! This is a faithful port of the tokenizer and comparison logic from
//! `apk-tools/src/version.c` (GPL-3.0-or-later, upstream Alpine). The upstream
//! grammar is:
//!
//! ```text
//! Alpine version: digit{.digit}...{letter}{_suf{#}}...{~hash}{-r#}
//! ```
//!
//! `TinyAlpine` additionally accepts an APK v3 / ADB style `epoch:` prefix
//! (`N:version`): the epoch is compared first, then the upstream token stream.
//! Upstream apk 2.x does not emit epochs, so this extension is inert for the
//! v3.25 repositories audited in REPORT-002.
//!
//! ## Token ordering (upstream)
//!
//! ```text
//! INITIAL_DIGIT < DIGIT < LETTER < SUFFIX < SUFFIX_NO
//!               < COMMIT_HASH < REVISION_NO < END < INVALID
//! ```
//!
//! Suffix weights (lower is older):
//! `alpha < beta < pre < rc < (release) < cvs < svn < git < hg < p`.
//!
//! The algorithm mirrors upstream exactly:
//!
//! * tokens are compared pairwise while their *kind* matches;
//! * if one stream ends first, the shorter one is older, except that a
//!   pre-release suffix (`_alpha`, `_beta`, `_pre`, `_rc`) sorts before the
//!   release and post-release suffixes (`_cvs` … `_p`) sort after it;
//! * leading-zero numeric components (`1.01`) fall back to byte-wise string
//!   comparison, as in the Gentoo/Alpine specification;
//! * `~` introduces a commit hash compared as a raw hexadecimal blob;
//! * fuzzy (`~` operator) matching treats an exhausted *requirement* as a
//!   successful prefix match.
//!
//! The comparison has no `unsafe` and no external dependency.

use core::cmp::Ordering;

/// Release suffix of an Alpine version, ordered by upstream weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suffix {
    /// `_alpha`
    Alpha,
    /// `_beta`
    Beta,
    /// `_pre`
    Pre,
    /// `_rc`
    Rc,
    /// No suffix (final release).
    Release,
    /// `_cvs`
    Cvs,
    /// `_svn`
    Svn,
    /// `_git`
    Git,
    /// `_hg`
    Hg,
    /// `_p` (post-release / patch).
    P,
}

impl Suffix {
    /// Upstream numeric weight (`SUFFIX_*` enum). Lower means older.
    pub fn rank(self) -> i32 {
        match self {
            Suffix::Alpha => 0,
            Suffix::Beta => 1,
            Suffix::Pre => 2,
            Suffix::Rc => 3,
            Suffix::Release => 4,
            Suffix::Cvs => 5,
            Suffix::Svn => 6,
            Suffix::Git => 7,
            Suffix::Hg => 8,
            Suffix::P => 9,
        }
    }

    /// Parse the literal following `_`.
    fn from_literal(lit: &[u8]) -> Option<Self> {
        let suffix = if lit == b"alpha" {
            Suffix::Alpha
        } else if lit == b"beta" {
            Suffix::Beta
        } else if lit == b"pre" {
            Suffix::Pre
        } else if lit == b"rc" {
            Suffix::Rc
        } else if lit == b"cvs" {
            Suffix::Cvs
        } else if lit == b"svn" {
            Suffix::Svn
        } else if lit == b"git" {
            Suffix::Git
        } else if lit == b"hg" {
            Suffix::Hg
        } else if lit == b"p" {
            Suffix::P
        } else {
            return None;
        };
        Some(suffix)
    }
}

/// A parsed Alpine package version.
///
/// Equality and ordering are semantic (epoch + token stream). As in apk,
/// `1.0` sorts **before** `1.0-r0` because `END` ranks after `REVISION_NO`;
/// a package revision is a newer rebuild. `raw` keeps the original spelling
/// for display and for writing index entries back out.
#[derive(Debug, Clone)]
pub struct AlpineVersion {
    raw: String,
    epoch: u64,
    body: String,
}

impl AlpineVersion {
    /// Parse a version string. Parsing is infallible: malformed input is kept
    /// verbatim and will compare as an `INVALID` token stream.
    pub fn parse(input: &str) -> Self {
        let raw = input.trim().to_string();
        let (epoch, body) = split_epoch(&raw);
        let body = body.to_string();
        Self { raw, epoch, body }
    }

    /// Original spelling as given to [`AlpineVersion::parse`].
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Version body without the optional `epoch:` prefix.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Epoch (`0` when absent).
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// True when the body is empty (invalid/blank input).
    pub fn is_empty(&self) -> bool {
        self.body.is_empty()
    }

    /// Compare two versions with upstream apk semantics.
    pub fn cmp_version(&self, other: &Self) -> Ordering {
        self.epoch
            .cmp(&other.epoch)
            .then_with(|| compare_body(&self.body, &other.body, false))
    }
}

impl PartialEq for AlpineVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp_version(other) == Ordering::Equal
    }
}

impl Eq for AlpineVersion {}

impl PartialOrd for AlpineVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp_version(other))
    }
}

impl Ord for AlpineVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cmp_version(other)
    }
}

impl core::fmt::Display for AlpineVersion {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.raw)
    }
}

/// Compare two version strings (see [`AlpineVersion`]).
pub fn compare(a: &str, b: &str) -> Ordering {
    let (ea, ba) = split_epoch(a.trim());
    let (eb, bb) = split_epoch(b.trim());
    ea.cmp(&eb).then_with(|| compare_body(ba, bb, false))
}

/// Fuzzy prefix match used by the `~` dependency operator.
///
/// `fuzzy_matches("1.2.3", "1.2") == true`: the requirement may be a prefix.
pub fn fuzzy_matches(have: &str, want: &str) -> bool {
    let (eh, bh) = split_epoch(have.trim());
    let (ew, bw) = split_epoch(want.trim());
    if eh != ew {
        return false;
    }
    compare_body(bh, bw, true) == Ordering::Equal
}

fn split_epoch(s: &str) -> (u64, &str) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && bytes[i] == b':' {
        let epoch = s[..i].parse::<u64>().unwrap_or(u64::MAX);
        (epoch, &s[i + 1..])
    } else {
        (0, s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TokenKind {
    InitialDigit,
    Digit,
    Letter,
    Suffix,
    SuffixNo,
    CommitHash,
    RevisionNo,
    End,
    Invalid,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: TokenKind,
    number: u64,
    blob: &'a [u8],
    suffix: i32,
}

impl<'a> Token<'a> {
    fn invalid() -> Self {
        Self {
            kind: TokenKind::Invalid,
            number: 0,
            blob: &[],
            suffix: -1,
        }
    }

    fn end() -> Self {
        Self {
            kind: TokenKind::End,
            number: 0,
            blob: &[],
            suffix: -1,
        }
    }
}

struct Tokenizer<'a> {
    src: &'a [u8],
    pos: usize,
    prev: TokenKind,
}

impl<'a> Tokenizer<'a> {
    fn new(src: &'a [u8]) -> Self {
        Self {
            src,
            pos: 0,
            prev: TokenKind::InitialDigit,
        }
    }

    fn first(&mut self) -> Token<'a> {
        self.prev = TokenKind::InitialDigit;
        self.parse_digits(TokenKind::InitialDigit)
    }

    fn parse_digits(&mut self, kind: TokenKind) -> Token<'a> {
        let src = self.src;
        let start = self.pos;
        let mut number: u64 = 0;
        while self.pos < src.len() && src[self.pos].is_ascii_digit() {
            number = number
                .saturating_mul(10)
                .saturating_add(u64::from(src[self.pos] - b'0'));
            self.pos += 1;
        }
        let blob = &src[start..self.pos];
        if blob.is_empty() {
            self.prev = TokenKind::Invalid;
            return Token::invalid();
        }
        self.prev = kind;
        Token {
            kind,
            number,
            blob,
            suffix: -1,
        }
    }

    fn next_token(&mut self) -> Token<'a> {
        let src = self.src;
        if self.pos >= src.len() {
            self.prev = TokenKind::End;
            return Token::end();
        }
        let c = src[self.pos];
        match c {
            b'a'..=b'z' => {
                if self.prev > TokenKind::Digit {
                    return self.invalidate();
                }
                let blob = &src[self.pos..self.pos + 1];
                self.pos += 1;
                self.prev = TokenKind::Letter;
                Token {
                    kind: TokenKind::Letter,
                    number: u64::from(blob[0]),
                    blob,
                    suffix: -1,
                }
            }
            b'.' => {
                if self.prev > TokenKind::Digit {
                    return self.invalidate();
                }
                self.pos += 1;
                match self.prev {
                    TokenKind::InitialDigit | TokenKind::Digit => {
                        self.parse_digits(TokenKind::Digit)
                    }
                    _ => self.invalidate(),
                }
            }
            b'0'..=b'9' => match self.prev {
                TokenKind::InitialDigit | TokenKind::Digit => {
                    self.parse_digits(TokenKind::Digit)
                }
                TokenKind::Suffix => self.parse_digits(TokenKind::SuffixNo),
                _ => self.invalidate(),
            },
            b'_' => {
                if self.prev > TokenKind::SuffixNo {
                    return self.invalidate();
                }
                self.pos += 1;
                let start = self.pos;
                while self.pos < src.len() && src[self.pos].is_ascii_lowercase() {
                    self.pos += 1;
                }
                let lit = &src[start..self.pos];
                let Some(suffix) = Suffix::from_literal(lit) else {
                    return self.invalidate();
                };
                self.prev = TokenKind::Suffix;
                Token {
                    kind: TokenKind::Suffix,
                    number: 0,
                    blob: lit,
                    suffix: suffix.rank(),
                }
            }
            b'~' => {
                if self.prev >= TokenKind::CommitHash {
                    return self.invalidate();
                }
                self.pos += 1;
                let start = self.pos;
                while self.pos < src.len() && src[self.pos].is_ascii_hexdigit() {
                    self.pos += 1;
                }
                if self.pos == start {
                    return self.invalidate();
                }
                self.prev = TokenKind::CommitHash;
                Token {
                    kind: TokenKind::CommitHash,
                    number: 0,
                    blob: &src[start..self.pos],
                    suffix: -1,
                }
            }
            b'-' => {
                if self.prev >= TokenKind::RevisionNo {
                    return self.invalidate();
                }
                if self.pos + 2 > src.len() || src[self.pos + 1] != b'r' {
                    return self.invalidate();
                }
                self.pos += 2;
                self.parse_digits(TokenKind::RevisionNo)
            }
            _ => self.invalidate(),
        }
    }

    fn invalidate(&mut self) -> Token<'a> {
        self.prev = TokenKind::Invalid;
        Token::invalid()
    }
}

fn compare_body(a: &str, b: &str, fuzzy: bool) -> Ordering {
    let mut ta = Tokenizer::new(a.as_bytes());
    let mut tb = Tokenizer::new(b.as_bytes());
    let mut ca = ta.first();
    let mut cb = tb.first();

    while ca.kind == cb.kind && ca.kind < TokenKind::End {
        let ord = token_cmp(&ca, &cb);
        if ord != Ordering::Equal {
            return ord;
        }
        ca = ta.next_token();
        cb = tb.next_token();
    }

    if ca.kind == cb.kind {
        return Ordering::Equal;
    }
    if cb.kind == TokenKind::End && fuzzy {
        return Ordering::Equal;
    }
    if ca.kind == TokenKind::Suffix && ca.suffix < Suffix::Release.rank() {
        return Ordering::Less;
    }
    if cb.kind == TokenKind::Suffix && cb.suffix < Suffix::Release.rank() {
        return Ordering::Greater;
    }
    if ca.kind > cb.kind {
        return Ordering::Less;
    }
    if cb.kind > ca.kind {
        return Ordering::Greater;
    }
    Ordering::Equal
}

fn token_cmp(a: &Token<'_>, b: &Token<'_>) -> Ordering {
    match a.kind {
        TokenKind::Digit => {
            if a.blob.first() == Some(&b'0') || b.blob.first() == Some(&b'0') {
                return blob_sort(a.blob, b.blob);
            }
            a.number.cmp(&b.number)
        }
        TokenKind::InitialDigit | TokenKind::SuffixNo | TokenKind::RevisionNo => {
            a.number.cmp(&b.number)
        }
        TokenKind::Letter => a.blob[0].cmp(&b.blob[0]),
        TokenKind::Suffix => a.suffix.cmp(&b.suffix),
        _ => blob_sort(a.blob, b.blob),
    }
}

fn blob_sort(a: &[u8], b: &[u8]) -> Ordering {
    let n = a.len().min(b.len());
    match a[..n].cmp(&b[..n]) {
        Ordering::Equal => a.len().cmp(&b.len()),
        ord => ord,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> AlpineVersion {
        AlpineVersion::parse(s)
    }

    #[test]
    fn numeric_components() {
        assert!(v("1.10.0") > v("1.9.9"));
        assert!(v("26.06-r0") > v("26.05-r0"));
        assert!(v("1") < v("1.0"));
        assert!(v("1.0") < v("1.0.0"));
    }

    #[test]
    fn package_revision() {
        assert!(v("1.0.0-r2") > v("1.0.0-r1"));
        assert!(v("1.0.0-r10") > v("1.0.0-r9"));
        assert!(v("1.0.0") < v("1.0.0-r0"));
    }

    #[test]
    fn letters_after_numbers() {
        assert!(v("1.0a") > v("1.0"));
        assert!(v("1.0a") < v("1.0b"));
        assert!(v("1.0b") < v("1.0.1"));
    }

    #[test]
    fn suffixes_follow_upstream_weights() {
        assert!(v("1.0_alpha1") < v("1.0_beta1"));
        assert!(v("1.0_beta1") < v("1.0_pre1"));
        assert!(v("1.0_pre1") < v("1.0_rc1"));
        assert!(v("1.0_rc1") < v("1.0"));
        assert!(v("1.0") < v("1.0_cvs1"));
        assert!(v("1.0_cvs1") < v("1.0_svn1"));
        assert!(v("1.0_svn1") < v("1.0_git1"));
        assert!(v("1.0_git1") < v("1.0_hg1"));
        assert!(v("1.0_hg1") < v("1.0_p1"));
    }

    #[test]
    fn suffix_numbers_are_numeric() {
        assert!(v("1.0_rc2") > v("1.0_rc1"));
        assert!(v("1.0_rc10") > v("1.0_rc9"));
    }

    #[test]
    fn leading_zero_uses_string_sort() {
        assert!(v("1.01") < v("1.1"));
        assert!(v("1.001") < v("1.01"));
    }

    #[test]
    fn commit_hash_token() {
        assert!(v("1.0~deadbeef") > v("1.0"));
        assert!(v("1.0~deadbeef") > v("1.0~deadbeee"));
        assert!(v("0_git20240101-r0") > v("0_git20231231-r0"));
    }

    #[test]
    fn epoch_is_compared_first() {
        assert!(v("1:0") > v("0:9"));
        assert!(v("2:1.0") > v("1:99.0"));
        assert!(v("1:1.0") > v("1.0"));
        assert_eq!(v("0:1.2-r3"), v("1.2-r3"));
    }

    #[test]
    fn fuzzy_prefix_matching() {
        assert!(fuzzy_matches("1.2.3", "1.2"));
        assert!(fuzzy_matches("1.2", "1.2"));
        assert!(!fuzzy_matches("1.3", "1.2"));
        assert!(!fuzzy_matches("1.2.3", "1.2.4"));
    }

    #[test]
    fn fuzzy_prefix_stops_at_component_boundary() {
        assert!(fuzzy_matches("3.12.3-r1", "3.12"));
        assert!(fuzzy_matches("3.12.3_p1", "3.12"));
        assert!(fuzzy_matches("3.12_rc1", "3.12"));
        assert!(!fuzzy_matches("3.120", "3.12"));
        assert!(!fuzzy_matches("3.13", "3.12"));
        assert!(fuzzy_matches("3.12-r0", "3.12-r0"));
        assert!(!fuzzy_matches("3.12-r1", "3.12-r0"));
        assert!(!fuzzy_matches("3.12.3-r0", "3.12-r0"));
    }

    #[test]
    fn compare_version_ordering_semantics() {
        assert_eq!(v("1.2-r0").cmp_version(&v("1.2-r0")), Ordering::Equal);
        assert_eq!(v("1.2-r1").cmp_version(&v("1.2-r0")), Ordering::Greater);
        assert_eq!(v("1.2").cmp_version(&v("1.2.0")), Ordering::Less);
        assert_eq!(v("1.2.3-r9").cmp_version(&v("1.2.3-r10")), Ordering::Less);
        assert_eq!(v("1.2_p1").cmp_version(&v("1.2")), Ordering::Greater);
        assert_eq!(v("1.2_rc1").cmp_version(&v("1.2")), Ordering::Less);
    }

    #[test]
    fn invalid_nothing_panics() {
        assert_eq!(compare("", ""), Ordering::Equal);
        assert_eq!(compare("1.0", "1.0"), Ordering::Equal);
        assert_ne!(compare("1.0", "1.0.0"), Ordering::Equal);
    }
}
