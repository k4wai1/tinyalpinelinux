// SPDX-License-Identifier: GPL-3.0-or-later
//! Fuzzy package search used by the `tiny-apk` TUI and the `search` command.
//!
//! The matcher is a case-insensitive subsequence scorer. It prefers, in order:
//! an exact name, a prefix match, consecutive characters, matches at word
//! boundaries (start of name, after `-`/`_`/`.`/`/`), and finally a shorter
//! candidate. It has no allocation-heavy dependency and is fully deterministic.

use crate::apk::index::IndexEntry;

/// One scored search hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit<'a> {
    /// Matched index entry.
    pub entry: &'a IndexEntry,
    /// Higher is better.
    pub score: i32,
}

/// Score `query` against `candidate`, or `None` when `query` is not a
/// subsequence of `candidate`. An empty query matches everything with score 0.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let query: Vec<char> = query.to_lowercase().chars().collect();
    if query.is_empty() {
        return Some(0);
    }
    let candidate_lower = candidate.to_lowercase();
    let chars: Vec<char> = candidate_lower.chars().collect();

    if candidate_lower == query.iter().collect::<String>() {
        return Some(2_000);
    }

    let mut score: i32 = 0;
    if candidate_lower.starts_with(&query.iter().collect::<String>()) {
        score += 500;
    }

    let mut cursor = 0usize;
    let mut previous: Option<usize> = None;
    for wanted in &query {
        let mut found = None;
        while cursor < chars.len() {
            if chars[cursor] == *wanted {
                found = Some(cursor);
                break;
            }
            cursor += 1;
        }
        let position = found?;
        score += 10;
        if let Some(previous) = previous {
            if position == previous + 1 {
                score += 15;
            } else {
                score -= (position - previous - 1) as i32;
            }
        } else if position == 0 {
            score += 25;
        }
        if position == 0
            || matches!(
                chars.get(position.wrapping_sub(1)).copied(),
                Some('-' | '_' | '.' | '/' | ' ')
            )
        {
            score += 20;
        }
        previous = Some(position);
        cursor = position + 1;
    }

    score -= (chars.len() as i32) / 4;
    Some(score)
}

/// Rank `entries` by fuzzy score for `query`, returning at most `limit` hits.
pub fn search<'a>(entries: &'a [IndexEntry], query: &str, limit: usize) -> Vec<SearchHit<'a>> {
    let mut hits: Vec<SearchHit<'a>> = entries
        .iter()
        .filter_map(|entry| {
            fuzzy_score(query, &entry.name).map(|score| SearchHit { entry, score })
        })
        .collect();
    hits.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.entry.name.cmp(&right.entry.name))
            .then_with(|| right.entry.version.cmp_version(&left.entry.version))
    });
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apk::index::{Checksum, IndexEntry};
    use crate::apk::version::AlpineVersion;
    use std::collections::BTreeMap;

    fn entry(name: &str) -> IndexEntry {
        IndexEntry {
            checksum: Checksum::sha1(&[0u8; 20]).unwrap(),
            name: name.into(),
            version: AlpineVersion::parse("1.0-r0"),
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
            provider_priority: None,
            depends: Vec::new(),
            provides: Vec::new(),
            install_if: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn exact_and_prefix_rank_first() {
        let exact = fuzzy_score("zlib", "zlib").unwrap();
        let prefix = fuzzy_score("zlib", "zlib-dev").unwrap();
        let middle = fuzzy_score("zlib", "python-zlib").unwrap();
        assert!(exact > prefix);
        assert!(prefix > middle);
    }

    #[test]
    fn matches_subsequence_only() {
        assert!(fuzzy_score("zlb", "zlib").is_some());
        assert!(fuzzy_score("zzz", "zlib").is_none());
        assert!(fuzzy_score("", "anything").is_some());
    }

    #[test]
    fn consecutive_matches_score_higher() {
        let consecutive = fuzzy_score("busy", "busybox").unwrap();
        let scattered = fuzzy_score("busy", "b-u-s-y").unwrap();
        assert!(consecutive > scattered);
    }

    #[test]
    fn search_sorts_and_limits() {
        let entries = vec![
            entry("zlib"),
            entry("python-zlib"),
            entry("busybox"),
            entry("zlib-dev"),
        ];
        let hits = search(&entries, "zlib", 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].entry.name, "zlib");
        assert_eq!(hits[1].entry.name, "zlib-dev");
        assert!(search(&entries, "zzz", 10).is_empty());
    }
}
