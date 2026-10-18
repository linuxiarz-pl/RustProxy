//! Bounded global/per-vhost User-Agent blocking.
//!
//! Plain patterns match case-insensitive substrings. `*` acts as a wildcard;
//! patterns without `*` remain intentionally simple for operator blocklists.
use anyhow::{ensure, Result};
use http::{header::USER_AGENT, HeaderMap};
use serde::{Deserialize, Serialize};

const MAX_PATTERNS: usize = 128;
const MAX_PATTERN_BYTES: usize = 256;
const MAX_TOTAL_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub enabled: bool,
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CompiledPolicy {
    enabled: bool,
    patterns: Vec<String>,
}

impl Policy {
    pub fn compile(&self) -> Result<CompiledPolicy> {
        ensure!(
            self.patterns.len() <= MAX_PATTERNS,
            "User-Agent blocklist supports at most {MAX_PATTERNS} patterns"
        );
        let mut patterns = Vec::with_capacity(self.patterns.len());
        let mut total = 0usize;
        for raw in &self.patterns {
            let pattern = raw.trim();
            ensure!(
                !pattern.is_empty()
                    && pattern.len() <= MAX_PATTERN_BYTES
                    && !pattern.chars().any(char::is_control),
                "User-Agent block patterns must be 1..{MAX_PATTERN_BYTES} bytes without controls"
            );
            total = total.saturating_add(pattern.len());
            ensure!(
                total <= MAX_TOTAL_BYTES,
                "User-Agent blocklist is too large"
            );
            let normalized = pattern.to_ascii_lowercase();
            if !patterns.contains(&normalized) {
                patterns.push(normalized);
            }
        }
        Ok(CompiledPolicy {
            enabled: self.enabled,
            patterns,
        })
    }
}

// Shared matching semantics for both blocklists and per-vhost UA throttling.
pub(crate) fn validate_pattern(raw: &str) -> Result<String> {
    let value = raw.trim();
    ensure!(
        !value.is_empty() && value.len() <= MAX_PATTERN_BYTES
            && !value.chars().any(char::is_control),
        "User-Agent patterns must be 1..{MAX_PATTERN_BYTES} bytes without controls"
    );
    Ok(value.to_ascii_lowercase())
}

pub(crate) fn wildcard_match(candidate: &str, pattern: &str) -> bool {
    if !pattern.contains('*') {
        return candidate.contains(pattern);
    }
    if pattern == "*" {
        return true;
    }
    let starts_wild = pattern.starts_with('*');
    let ends_wild = pattern.ends_with('*');
    let mut cursor = 0usize;
    let mut found_any = false;
    for part in pattern.split('*').filter(|part| !part.is_empty()) {
        let Some(found) = candidate[cursor..].find(part) else {
            return false;
        };
        if !found_any && !starts_wild && found != 0 {
            return false;
        }
        found_any = true;
        cursor += found + part.len();
    }
    !found_any || ends_wild || cursor == candidate.len()
}

/// Match normalized policy patterns against ASCII agents without allocating
/// a lowercased request value. Non-ASCII inputs retain the original matcher.
pub(crate) fn wildcard_match_case_insensitive(candidate: &str, pattern: &str) -> bool {
    if !candidate.is_ascii() || !pattern.is_ascii() {
        return wildcard_match(&candidate.to_ascii_lowercase(), pattern);
    }
    let text = candidate.as_bytes();
    let pattern_bytes = pattern.as_bytes();
    if pattern_bytes.is_empty() { return true; }
    let find_part = |from: usize, part: &[u8]| -> Option<usize> {
        text[from..].windows(part.len()).position(|window| window.eq_ignore_ascii_case(part))
    };
    if !pattern_bytes.contains(&b'*') {
        return find_part(0, pattern_bytes).is_some();
    }
    let starts_wild = pattern_bytes.first() == Some(&b'*');
    let ends_wild = pattern_bytes.last() == Some(&b'*');
    let mut cursor = 0usize;
    let mut found_any = false;
    for part in pattern_bytes.split(|byte| *byte == b'*').filter(|part| !part.is_empty()) {
        let Some(found) = find_part(cursor, part) else { return false; };
        if !found_any && !starts_wild && found != 0 { return false; }
        found_any = true;
        cursor += found + part.len();
    }
    !found_any || ends_wild || cursor == text.len()
}

impl CompiledPolicy {
    pub fn blocks(&self, headers: &HeaderMap) -> bool {
        if !self.enabled || self.patterns.is_empty() {
            return false;
        }
        let Some(value) = headers.get(USER_AGENT) else {
            return false;
        };
        let candidate = String::from_utf8_lossy(value.as_bytes());
        self.patterns
            .iter()
            .any(|pattern| wildcard_match_case_insensitive(&candidate, pattern))
    }
}

#[cfg(test)]
mod tests;
