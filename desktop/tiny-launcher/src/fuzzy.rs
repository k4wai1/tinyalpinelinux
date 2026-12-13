// SPDX-License-Identifier: GPL-3.0-or-later
//! Small dependency-free fuzzy matcher.
//!
//! A query char sequence must appear as a subsequence of the candidate.
//! Matches at word boundaries and consecutive matches score higher; skipped
//! characters cost a little. This is deliberately simpler (and smaller) than
//! a full fzf-style algorithm.

use crate::desktop::DesktopEntry;

#[derive(Debug, Clone, Copy)]
pub struct Hit {
    pub index: usize,
    pub score: i32,
}

pub fn score(query: &str, candidate: &str) -> Option<i32> {
    let query: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if query.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut cursor = 0usize;
    let mut total = 0i32;
    let mut previous: Option<usize> = None;

    for wanted in &query {
        let mut found = None;
        while cursor < hay.len() {
            if hay[cursor] == *wanted {
                found = Some(cursor);
                break;
            }
            cursor += 1;
        }
        let index = found?;
        total += 10;
        if index == 0 || is_boundary(hay.get(index.wrapping_sub(1)).copied()) {
            total += 25;
        }
        if let Some(prev) = previous {
            if index == prev + 1 {
                total += 15;
            } else {
                total -= (index - prev - 1).min(10) as i32;
            }
        }
        previous = Some(index);
        cursor = index + 1;
    }
    if hay.starts_with(&query) {
        total += 40;
    }
    total -= (hay.len() / 8) as i32;
    Some(total)
}

fn is_boundary(ch: Option<char>) -> bool {
    match ch {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, '-' | '_' | '.' | '/' | ':' | '(' | '['),
    }
}

pub fn filter<'a>(entries: &'a [DesktopEntry], query: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if query.is_empty() {
            hits.push(Hit { index, score: 0 });
            continue;
        }
        let name = score(query, &entry.name);
        let other = score(query, &entry.search_text());
        if let Some(best) = name.max(other) {
            hits.push(Hit { index, score: best });
        }
    }
    if !query.is_empty() {
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| entries[a.index].name.cmp(&entries[b.index].name))
        });
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_matches() {
        assert!(score("fir", "firefox").is_some());
        assert!(score("ffx", "firefox").is_some());
        assert!(score("zzz", "firefox").is_none());
    }

    #[test]
    fn prefix_beats_scattered() {
        let prefix = score("fire", "firefox").unwrap();
        let scattered = score("fire", "f-i-r-e-fox").unwrap();
        assert!(prefix > scattered);
    }
}
