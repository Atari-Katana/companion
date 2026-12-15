//! User-supplied font scanner, validation (`ttf-parser`), and GPUI registration.
//!
//! 1. Responsibility: Scans `fonts_dir`, validates font binaries safely, and loads valid fonts into GPUI.
//! 2. Why it exists: Prevents malformed user `.ttf`/`.otf`/`.ttc` files from crashing GPUI at startup or reload.
//! 3. Architectural boundaries: UI typography loader; pure filesystem + `ttf-parser` + GPUI `TextSystem`.
//! 4. Dependencies: `ttf-parser`, `gpui`, `tracing`, `std::fs`.
//! 5. Relationships: Called by `FontManager` in `crates/ui/src/typography/mod.rs`.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Result of scanning and validating a user font directory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FontScanOutcome {
    /// Raw bytes of validated font files ready for GPUI `add_fonts`.
    pub valid_fonts: Vec<Cow<'static, [u8]>>,
    /// Number of valid font files discovered.
    pub loaded_files: usize,
    /// Non-fatal warnings for unreadable or corrupted font files.
    pub warnings: Vec<String>,
}

/// Scans `fonts_dir` (creating it if absent) and validates each font file with `ttf-parser`.
pub fn scan_and_validate_fonts(fonts_dir: &Path) -> FontScanOutcome {
    let mut outcome = FontScanOutcome::default();

    if !fonts_dir.exists() {
        if let Err(err) = std::fs::create_dir_all(fonts_dir) {
            outcome.warnings.push(format!(
                "Could not create fonts directory {}: {err}",
                fonts_dir.display()
            ));
        }
        return outcome;
    }

    let entries = match std::fs::read_dir(fonts_dir) {
        Ok(rd) => rd,
        Err(err) => {
            outcome.warnings.push(format!(
                "Could not read fonts directory {}: {err}",
                fonts_dir.display()
            ));
            return outcome;
        }
    };

    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_supported_font_ext(p))
        .collect();
    paths.sort();

    for path in paths {
        match std::fs::read(&path) {
            Ok(bytes) => match validate_font_bytes(&bytes) {
                Ok(()) => {
                    outcome.loaded_files += 1;
                    outcome.valid_fonts.push(Cow::Owned(bytes));
                }
                Err(reason) => {
                    tracing::warn!(path = %path.display(), reason = %reason, "Skipping malformed user font");
                    outcome.warnings.push(format!(
                        "Malformed font '{}' skipped: {reason}",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string())
                    ));
                }
            },
            Err(err) => {
                outcome
                    .warnings
                    .push(format!("Unreadable font '{}': {err}", path.display()));
            }
        }
    }
    outcome
}

/// Computes a deterministic `(fnv1a_64, len)` deduplication key for a font byte buffer.
#[must_use]
pub fn font_blob_key(bytes: &[u8]) -> (u64, usize) {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash, bytes.len())
}

/// Validates that `bytes` parses cleanly across all faces in a font or `.ttc` collection without panicking.
pub fn validate_font_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("file is empty".to_owned());
    }
    let res = std::panic::catch_unwind(|| {
        let face_count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
        if face_count == 0 {
            return Err("font collection contains zero faces".to_owned());
        }
        for idx in 0..face_count {
            ttf_parser::Face::parse(bytes, idx)
                .map(|_| ())
                .map_err(|err| format!("face {idx}: {err:?}"))?;
        }
        Ok(())
    });
    match res {
        Ok(inner) => inner,
        Err(_) => Err("font parser panicked on malformed binary".to_owned()),
    }
}

/// Resolves a configured font family + ordered fallbacks against available system font names (case-insensitively).
#[must_use]
pub fn resolve_family_with_fallbacks(
    primary: &str,
    fallbacks: &[String],
    available: &HashSet<String>,
) -> (Option<String>, Option<String>) {
    if available.is_empty() {
        return (Some(primary.to_owned()), None);
    }
    if let Some(matched) = find_family_ci(primary, available) {
        return (Some(matched), None);
    }
    for fb in fallbacks {
        if let Some(matched) = find_family_ci(fb, available) {
            return (
                Some(matched.clone()),
                Some(format!(
                    "Configured font '{primary}' not found; falling back to '{matched}'."
                )),
            );
        }
    }
    (
        None,
        Some(format!(
            "Configured font '{primary}' and fallbacks ({}) were not found; using GPUI default.",
            fallbacks.join(", ")
        )),
    )
}

fn find_family_ci(target: &str, available: &HashSet<String>) -> Option<String> {
    if available.contains(target) {
        return Some(target.to_owned());
    }
    available
        .iter()
        .find(|cand| cand.eq_ignore_ascii_case(target))
        .cloned()
}

fn is_supported_font_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
}
