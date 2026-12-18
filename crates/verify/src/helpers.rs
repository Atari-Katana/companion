//! JSON extraction, null-safe deserialization, blind evidence reservation, and Step 6 prompt helpers.
//!
//! 1. Responsibility: Parses structured CoV outputs safely and builds starvation-free evidence/revision prompts.
//! 2. Why it exists: Prevents silent verification collapse on fenced/prose LLM output and keeps `pipeline.rs <= 500` lines.
//! 3. Architectural boundaries: Pure helper module within `companion-verify`.
//! 4. Dependencies: `companion-{core,engine}`, `jamjet-engram`, `serde`, `serde_json`.
//! 5. Relationships: Called by `crates/verify/src/pipeline.rs`.

use companion_core::{
    DiscrepancySeverity, MessageRecord, MessageStatus, VerificationDiscrepancy, VerificationQa,
};
use companion_engine::ChatPromptMessage;
use serde::{Deserialize, Deserializer};

#[derive(Debug, Deserialize)]
pub(crate) struct QuestionsPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub questions: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CrossCheckItem {
    pub claim: String,
    pub expected_from_evidence: String,
    #[serde(
        default = "default_severity",
        deserialize_with = "deserialize_null_severity"
    )]
    pub severity: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CrossCheckPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub discrepancies: Vec<CrossCheckItem>,
}

fn default_severity() -> String {
    "unsupported".to_owned()
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_null_severity<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_else(default_severity))
}

/// Extracts the first balanced JSON object `{...}` outside markdown fences while respecting string literals.
pub(crate) fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = strip_code_fences(raw.trim());
    let mut start_idx: Option<usize> = None;
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;

    for (idx, ch) in trimmed.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' if start_idx.is_some() => in_string = true,
            '{' => {
                if start_idx.is_none() {
                    start_idx = Some(idx);
                }
                depth += 1;
            }
            '}' if start_idx.is_some() => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let start = start_idx?;
                    return Some(&trimmed[start..=idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_code_fences(s: &str) -> &str {
    let mut cur = s.trim();
    if let Some(after_ticks) = cur.strip_prefix("```") {
        if let Some(nl) = after_ticks.find('\n') {
            let lang = after_ticks[..nl].trim();
            if lang.is_empty() || lang.eq_ignore_ascii_case("json") {
                cur = &after_ticks[nl + 1..];
            }
        }
        if let Some(before_end) = cur.trim_end().strip_suffix("```") {
            cur = before_end.trim();
        }
    }
    cur
}

pub(crate) fn parse_questions_json(raw: &str, max_q: usize) -> Result<Vec<String>, String> {
    let json_slice = extract_json_object(raw)
        .ok_or_else(|| format!("step2 output lacked JSON object: {raw}"))?;
    let parsed: QuestionsPayload = serde_json::from_str(json_slice)
        .map_err(|e| format!("step2 JSON parse failed ({e}): {json_slice}"))?;
    Ok(parsed
        .questions
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .take(max_q)
        .collect())
}

pub(crate) fn parse_cross_check_json(raw: &str) -> Result<Vec<VerificationDiscrepancy>, String> {
    let json_slice = extract_json_object(raw)
        .ok_or_else(|| format!("step4 cross-check output lacked JSON object: {raw}"))?;
    let parsed: CrossCheckPayload = serde_json::from_str(json_slice)
        .map_err(|e| format!("step4 JSON parse failed ({e}): {json_slice}"))?;
    Ok(parsed
        .discrepancies
        .into_iter()
        .map(|d| VerificationDiscrepancy {
            claim: d.claim,
            expected_from_evidence: d.expected_from_evidence,
            severity: match d.severity.trim().to_ascii_lowercase().as_str() {
                "contradiction" => DiscrepancySeverity::Contradiction,
                "minor" => DiscrepancySeverity::Minor,
                _ => DiscrepancySeverity::Unsupported,
            },
            evidence_refs: d.evidence_refs,
        })
        .collect())
}

pub(crate) fn build_blind_evidence(
    cap: usize,
    facts: Vec<(String, Option<String>)>,
    app_data_evidence: &str,
    recent_history: &[MessageRecord],
    current_user_text: &str,
) -> (Vec<String>, Vec<String>) {
    let cap = cap.clamp(1, 10);
    let mut snippets = Vec::with_capacity(cap);
    let mut sources = Vec::with_capacity(cap);

    let app_trimmed = app_data_evidence.trim();
    if !app_trimmed.is_empty() {
        sources.push("app:operational_state".to_owned());
        snippets.push(app_trimmed.to_owned());
    }

    let cur_trimmed = current_user_text.trim();
    let completed_hist: Vec<&MessageRecord> = recent_history
        .iter()
        .rev()
        .filter(|m| {
            m.status == MessageStatus::Completed
                && m.role == companion_core::MessageRole::User
                && !m.content.trim().is_empty()
                && (cur_trimmed.is_empty() || m.content.trim() != cur_trimmed)
        })
        .take(2)
        .collect();
    let reserve_hist = usize::from(cap >= 3 && !completed_hist.is_empty());

    let mut fact_iter = facts.into_iter();
    let initial_engram_limit = cap
        .saturating_sub(snippets.len())
        .saturating_sub(reserve_hist);
    for (text, src) in fact_iter.by_ref().take(initial_engram_limit) {
        sources.push(src.unwrap_or_else(|| "engram:memory".to_owned()));
        snippets.push(text);
    }

    for msg in completed_hist {
        if snippets.len() >= cap {
            break;
        }
        sources.push(format!("conversation:{}", msg.role.as_str()));
        snippets.push(msg.content.clone());
    }

    for (text, src) in fact_iter {
        if snippets.len() >= cap {
            break;
        }
        sources.push(src.unwrap_or_else(|| "engram:memory".to_owned()));
        snippets.push(text);
    }

    (snippets, sources)
}

pub(crate) fn build_revise_messages(
    prompt_messages: &[ChatPromptMessage],
    draft: &str,
    qa_items: &[VerificationQa],
    discrepancies: &[VerificationDiscrepancy],
) -> Vec<ChatPromptMessage> {
    let persona_sys = prompt_messages
        .iter()
        .filter(|m| m.role == "system" && !m.content.trim().is_empty())
        .map(|m| m.content.trim())
        .collect::<Vec<_>>()
        .join("\n\n");
    let user_prompt = prompt_messages
        .iter()
        .rfind(|m| m.role == "user" && !m.content.trim().is_empty())
        .map(|m| m.content.trim())
        .unwrap_or("");

    let sys_content = if persona_sys.is_empty() {
        "Revise the draft so every claim aligns strictly with verified evidence and discrepancies are corrected or clearly qualified. Emit only the final user-facing answer.".to_owned()
    } else {
        format!(
            "Revise the draft so every claim aligns strictly with verified evidence and discrepancies are corrected or clearly qualified. Preserve the persona voice and constraints below, and emit only the final user-facing answer.\n\nPersona Context:\n{persona_sys}"
        )
    };

    let disc_text = discrepancies
        .iter()
        .map(|d| {
            format!(
                "- [{:?}] Claim: '{}' | Verified Evidence: '{}' (Sources: {})",
                d.severity,
                d.claim,
                d.expected_from_evidence,
                d.evidence_refs.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let answers_text = qa_items
        .iter()
        .map(|q| format!("Q: {} -> {}", q.question, q.independent_answer))
        .collect::<Vec<_>>()
        .join("\n");

    let user_section = if user_prompt.is_empty() {
        String::new()
    } else {
        format!("Original User Question:\n{user_prompt}\n\n")
    };

    vec![
        ChatPromptMessage {
            role: "system".to_owned(),
            content: sys_content,
        },
        ChatPromptMessage {
            role: "user".to_owned(),
            content: format!(
                "{user_section}Original Draft:\n{draft}\n\nFlagged Discrepancies:\n{disc_text}\n\nVerified Findings:\n{answers_text}"
            ),
        },
    ]
}
