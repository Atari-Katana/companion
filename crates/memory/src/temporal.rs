//! Temporal relation classification for fact deduplication, supersession, and conflict retention.

use std::collections::{HashMap, HashSet};

use companion_core::ConflictKind;

use crate::epistemic::{content_tokens, has_negation};

/// Classification of how a newly extracted fact relates to an existing valid candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemporalRelation {
    /// Distinct or compatible facts.
    Unrelated,
    /// Semantically equivalent duplicate of the existing fact.
    Duplicate {
        /// Explanation of duplicate match.
        reason: String,
    },
    /// Explicit state update superseding the older fact.
    Supersede {
        /// Explanation of temporal update match.
        reason: String,
    },
    /// Mutually exclusive attribute without explicit update framing.
    AmbiguousConflict {
        /// Conflict category.
        kind: ConflictKind,
        /// Explanation of detected conflict.
        reason: String,
    },
}

const UPDATE_MARKERS: &[&str] = &[
    "instead of",
    "now has",
    "now is",
    "now have",
    "now lives",
    "now works",
    "now leads",
    "now uses",
    "was expanded",
    "rebuilt",
    "updated to",
    "update:",
    "changed from",
    "no longer",
    "moved to",
    "switched to",
    "renamed to",
    "actually",
    "correction:",
    "replaced",
    "used to",
];

const SUBJECT_STOPWORDS: &[&str] = &[
    "the",
    "user",
    "town",
    "city",
    "has",
    "have",
    "had",
    "was",
    "were",
    "now",
    "currently",
    "strictly",
    "uses",
    "lives",
    "works",
    "with",
    "and",
    "for",
    "from",
    "that",
    "this",
];

const VALUE_IGNORED_WORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "that",
    "this",
    "from",
    "into",
    "onto",
    "about",
    "there",
    "their",
    "they",
    "have",
    "has",
    "had",
    "was",
    "were",
    "are",
    "been",
    "being",
    "you",
    "your",
    "user",
    "now",
    "currently",
    "instead",
    "actually",
    "update",
    "updated",
    "changed",
    "replaced",
    "rebuilt",
    "expanded",
    "correction",
    "longer",
    "used",
    "strictly",
    "only",
    "also",
    "very",
];

/// Classifies temporal relation between `existing_text` and `new_text` (with optional `user_text`).
#[must_use]
pub fn classify_temporal_relation(
    existing_text: &str,
    new_text: &str,
    user_text: Option<&str>,
    cosine_sim: f32,
) -> TemporalRelation {
    let norm_old = normalize_alnum(existing_text);
    let norm_new = normalize_alnum(new_text);
    if norm_old == norm_new {
        return TemporalRelation::Duplicate {
            reason: "normalized exact match".to_owned(),
        };
    }

    let old_nums = extract_numbers(existing_text);
    let new_nums = extract_numbers(new_text);
    let old_neg = has_negation(&existing_text.to_ascii_lowercase());
    let new_neg = has_negation(&new_text.to_ascii_lowercase());

    let old_tokens = content_tokens(existing_text);
    let new_tokens = content_tokens(new_text);
    let shared_tokens: HashSet<&String> = old_tokens.intersection(&new_tokens).collect();
    let old_slots = slot_families(&old_tokens);
    let new_slots = slot_families(&new_tokens);
    let shared_slots = old_slots.intersection(&new_slots).count();
    let exclusive_slot_conflict =
        shared_slots > 0 && has_mutually_exclusive_slot_value(existing_text, new_text);
    let has_update_cue = UPDATE_MARKERS
        .iter()
        .any(|m| new_text.to_ascii_lowercase().contains(m))
        || user_text.is_some_and(|u| {
            let ul = u.to_ascii_lowercase();
            UPDATE_MARKERS.iter().any(|m| ul.contains(m))
        });
    let replaced_old_value = has_update_cue
        && !shared_tokens.is_empty()
        && has_mutually_exclusive_slot_value(existing_text, new_text)
        && replaced_clause_overlaps_old(user_text, new_text, &old_tokens, &new_tokens);

    if cosine_sim >= 0.975 && old_nums == new_nums && old_neg == new_neg && !exclusive_slot_conflict
    {
        return TemporalRelation::Duplicate {
            reason: format!("high cosine similarity ({cosine_sim:.3}) with matching values"),
        };
    }

    if shared_tokens.is_empty() && shared_slots == 0 {
        return TemporalRelation::Unrelated;
    }

    let subject_overlap = shared_subject_tokens(existing_text, new_text);
    if subject_overlap == 0 && shared_tokens.len() < 2 && shared_slots == 0 && !replaced_old_value {
        return TemporalRelation::Unrelated;
    }

    let same_slot_attrs = shared_tokens
        .iter()
        .any(|t| !SUBJECT_STOPWORDS.contains(&t.as_str()));
    let mutually_exclusive_nums =
        !old_nums.is_empty() && !new_nums.is_empty() && old_nums != new_nums;
    let descriptor_drift = shared_tokens.len() >= 2
        && old_tokens.difference(&new_tokens).count() <= 2
        && new_tokens.difference(&old_tokens).count() <= 2
        && has_mutually_exclusive_slot_value(existing_text, new_text);

    if (same_slot_attrs || shared_slots > 0)
        && !mutually_exclusive_nums
        && !exclusive_slot_conflict
        && !descriptor_drift
        && !replaced_old_value
        && old_neg == new_neg
    {
        let union_len = old_tokens.union(&new_tokens).count().max(1);
        if shared_tokens.len() * 100 >= union_len * 65 && old_nums == new_nums {
            return TemporalRelation::Duplicate {
                reason: "equivalent attribute and value".to_owned(),
            };
        }
        return TemporalRelation::Unrelated;
    }

    if mutually_exclusive_nums
        || exclusive_slot_conflict
        || descriptor_drift
        || replaced_old_value
        || (old_neg != new_neg && subject_overlap > 0)
    {
        if has_update_cue {
            return TemporalRelation::Supersede {
                reason: "shared entity/attribute with explicit update framing".to_owned(),
            };
        }
        let kind = if old_neg != new_neg {
            ConflictKind::DirectContradiction
        } else {
            ConflictKind::ValueDrift
        };
        return TemporalRelation::AmbiguousConflict {
            kind,
            reason: "conflicting attribute values without explicit update framing".to_owned(),
        };
    }

    TemporalRelation::Unrelated
}

fn slot_families(tokens: &HashSet<String>) -> HashSet<&'static str> {
    let mut out = HashSet::new();
    for tok in tokens {
        let fam = match tok.as_str() {
            "lives" | "lived" | "moved" | "located" | "based" | "city" | "home" => {
                Some("residence")
            }
            "works" | "worked" => Some("workplace"),
            "leads" | "lead" | "manager" | "owner" | "role" | "title" => Some("role_lead"),
            "uses" | "used" | "switched" => Some("tool_use"),
            "scale" | "gauge" => Some("scale"),
            "theme" | "color" | "favorite" => Some("preference_attr"),
            "platforms" | "platform" => Some("platforms"),
            "status" => Some("status"),
            "version" => Some("version"),
            "port" => Some("port"),
            "address" => Some("address"),
            "email" => Some("email"),
            "schedule" | "meeting" | "standup" | "weekly" | "daily" | "monday" | "tuesday"
            | "wednesday" | "thursday" | "friday" | "saturday" | "sunday" => Some("schedule"),
            "model" | "type" | "engine" | "spec" | "rating" | "tier" | "plan" | "mode" => {
                Some("specification")
            }
            "channel" | "frequency" | "code" | "passcode" | "identifier" => Some("identifier"),
            "expires" | "deadline" | "date" => Some("date"),
            _ => None,
        };
        if let Some(f) = fam {
            out.insert(f);
        }
    }
    out
}

fn has_mutually_exclusive_slot_value(existing_text: &str, new_text: &str) -> bool {
    let value_tokens = |s: &str| -> HashSet<String> {
        let words: Vec<String> = s
            .split(|c: char| !c.is_alphanumeric())
            .map(|w| w.trim().to_ascii_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        let mut out = HashSet::new();
        for (idx, tok) in words.iter().enumerate() {
            let prev = idx
                .checked_sub(1)
                .and_then(|i| words.get(i))
                .map(String::as_str);
            let prev2 = idx
                .checked_sub(2)
                .and_then(|i| words.get(i))
                .map(String::as_str);
            if prev == Some("of") && prev2 == Some("instead") {
                continue;
            }
            if prev == Some("from") && words.get(idx + 1).map(String::as_str) == Some("to") {
                continue;
            }
            if !VALUE_IGNORED_WORDS.contains(&tok.as_str())
                && !is_slot_value_token(tok.as_str())
                && !slot_families(&HashSet::from([tok.clone()])).is_empty()
            {
                continue;
            }
            if !VALUE_IGNORED_WORDS.contains(&tok.as_str())
                && !matches!(tok.as_str(), "in" | "at" | "on" | "to" | "is" | "of")
            {
                out.insert(tok.clone());
            }
        }
        out
    };
    let old_vals = value_tokens(existing_text);
    let new_vals = value_tokens(new_text);
    old_vals.difference(&new_vals).next().is_some()
        && new_vals.difference(&old_vals).next().is_some()
}

fn is_slot_value_token(tok: &str) -> bool {
    matches!(
        tok,
        "monday"
            | "tuesday"
            | "wednesday"
            | "thursday"
            | "friday"
            | "saturday"
            | "sunday"
            | "single"
            | "twin"
            | "daily"
            | "weekly"
    )
}

fn replaced_clause_overlaps_old(
    user_text: Option<&str>,
    new_text: &str,
    old_tokens: &HashSet<String>,
    new_tokens: &HashSet<String>,
) -> bool {
    let check = |src: &str| -> bool {
        let lower = src.to_ascii_lowercase();
        for marker in [
            "instead of",
            "changed from",
            "no longer",
            "switched from",
            "replaced",
        ] {
            if let Some(idx) = lower.find(marker) {
                let tail = &lower[idx + marker.len()..];
                let end = tail.find(['.', ';', '!', '\n']).unwrap_or(tail.len());
                let tail_tokens = content_tokens(&tail[..end]);
                if tail_tokens
                    .iter()
                    .any(|t| old_tokens.contains(t) && !new_tokens.contains(t))
                {
                    return true;
                }
            }
        }
        false
    };
    user_text.is_some_and(check) || check(new_text)
}

fn normalize_alnum(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_numbers(text: &str) -> Vec<i64> {
    let word_nums: HashMap<&str, i64> = HashMap::from([
        ("zero", 0),
        ("one", 1),
        ("two", 2),
        ("three", 3),
        ("four", 4),
        ("five", 5),
        ("six", 6),
        ("seven", 7),
        ("eight", 8),
        ("nine", 9),
        ("ten", 10),
        ("eleven", 11),
        ("twelve", 12),
        ("thirteen", 13),
        ("fourteen", 14),
        ("fifteen", 15),
        ("sixteen", 16),
        ("seventeen", 17),
        ("eighteen", 18),
        ("nineteen", 19),
        ("twenty", 20),
    ]);
    let tokens: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let mut out = Vec::new();
    for (idx, tok) in tokens.iter().enumerate() {
        let prev = idx
            .checked_sub(1)
            .and_then(|i| tokens.get(i))
            .map(String::as_str);
        let prev2 = idx
            .checked_sub(2)
            .and_then(|i| tokens.get(i))
            .map(String::as_str);
        if prev == Some("of") && prev2 == Some("instead") {
            continue;
        }
        if prev == Some("from") && tokens.get(idx + 1).map(String::as_str) == Some("to") {
            continue;
        }
        if let Ok(n) = tok.parse::<i64>() {
            out.push(n);
        } else if let Some(&n) = word_nums.get(tok.as_str()) {
            out.push(n);
        }
    }
    out
}

fn shared_subject_tokens(a: &str, b: &str) -> usize {
    let subject_words = |s: &str| -> HashSet<String> {
        s.split_whitespace()
            .filter_map(|w| {
                let clean = w.trim_matches(|c: char| !c.is_alphanumeric());
                let starts_upper = clean.chars().next().is_some_and(char::is_uppercase);
                let low = clean.to_ascii_lowercase();
                if starts_upper && !SUBJECT_STOPWORDS.contains(&low.as_str()) && low.len() >= 3 {
                    Some(low)
                } else {
                    None
                }
            })
            .collect()
    };
    subject_words(a).intersection(&subject_words(b)).count()
}
