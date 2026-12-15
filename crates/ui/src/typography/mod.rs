//! Five-role TOML typography manager with live font reload and missing-font warnings.
//!
//! 1. Responsibility: Resolves `GeneralUi`, `ChatBody`, `Headings`, `Monospace`, and `CodeBlocks` styles.
//! 2. Why it exists: Keeps typography independent per role with graceful fallback and visible warnings.
//! 3. Architectural boundaries: UI typography state; delegates disk scan/validation to `loader.rs`.
//! 4. Dependencies: `gpui::App`, `companion-core`, `crate::typography::loader`.
//! 5. Relationships: Owned by `ChatWorkspaceView` and inspected in `diagnostics.rs`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use companion_core::{FontRole, TypographyConfig};
use gpui::{App, Global};

pub mod loader;

#[derive(Default)]
struct RegisteredUserFonts(HashSet<(u64, usize)>);

impl Global for RegisteredUserFonts {}

/// Effective resolved font settings for a single [`FontRole`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFontStyle {
    /// Selected family name (`None` lets GPUI choose its built-in default).
    pub effective_family: Option<String>,
    /// Logical pixel size.
    pub size_px: f32,
    /// Font weight.
    pub weight: f32,
    /// Line-height multiplier.
    pub line_height: f32,
}

/// Manages 5-role typography resolution, custom font loading, and UI warnings.
#[derive(Debug, Clone)]
pub struct FontManager {
    config: TypographyConfig,
    resolved: HashMap<FontRole, ResolvedFontStyle>,
    warnings: Vec<String>,
    loaded_user_files: usize,
}

impl FontManager {
    /// Creates a `FontManager` from [`TypographyConfig`] without GPUI registration yet.
    #[must_use]
    pub fn from_config(config: TypographyConfig) -> Self {
        let mut mgr = Self {
            config,
            resolved: HashMap::new(),
            warnings: Vec::new(),
            loaded_user_files: 0,
        };
        mgr.recompute_resolved(&HashSet::new());
        mgr
    }

    /// Scans `fonts_dir`, deduplicates against `RegisteredUserFonts`, loads new fonts into GPUI, and refreshes warnings.
    pub fn reload_in_gpui(&mut self, cx: &mut App) {
        let scan = loader::scan_and_validate_fonts(&self.config.fonts_dir);
        self.register_dedup_fonts(scan.valid_fonts, scan.loaded_files, scan.warnings, cx);
    }

    /// Applies pre-loaded [`TypographyConfig`] and validated font blobs from Tokio with zero disk I/O.
    pub fn apply_preloaded(
        &mut self,
        config: TypographyConfig,
        font_blobs: Vec<Vec<u8>>,
        warnings: Vec<String>,
        cx: &mut App,
    ) {
        self.config = config;
        let loaded_files = font_blobs.len();
        let cows = font_blobs.into_iter().map(Cow::Owned).collect();
        self.register_dedup_fonts(cows, loaded_files, warnings, cx);
    }

    /// Resolves font roles against currently registered GPUI system fonts without disk I/O or buffer re-registration.
    pub fn refresh_resolved_from_system(&mut self, cx: &App) {
        let available: HashSet<String> = cx.text_system().all_font_names().into_iter().collect();
        self.warnings.clear();
        self.recompute_resolved(&available);
    }

    fn register_dedup_fonts(
        &mut self,
        fonts: Vec<Cow<'static, [u8]>>,
        loaded_files: usize,
        mut warnings: Vec<String>,
        cx: &mut App,
    ) {
        type FontEntry = (Cow<'static, [u8]>, (u64, usize));
        self.loaded_user_files = loaded_files;
        let newly_loaded: Vec<FontEntry> = {
            let reg = cx.default_global::<RegisteredUserFonts>();
            fonts
                .into_iter()
                .filter_map(|blob| {
                    let key = loader::font_blob_key(&blob);
                    (!reg.0.contains(&key)).then_some((blob, key))
                })
                .collect()
        };

        if !newly_loaded.is_empty() {
            let (blobs, keys): (Vec<_>, Vec<_>) = newly_loaded.into_iter().unzip();
            match cx.text_system().add_fonts(blobs) {
                Ok(()) => {
                    let reg = cx.default_global::<RegisteredUserFonts>();
                    reg.0.extend(keys);
                }
                Err(err) => warnings.push(format!("GPUI font registration warning: {err}")),
            }
        }

        let available: HashSet<String> = cx.text_system().all_font_names().into_iter().collect();
        self.warnings = warnings;
        self.recompute_resolved(&available);
    }

    fn recompute_resolved(&mut self, available: &HashSet<String>) {
        self.resolved.clear();
        for role in [
            FontRole::GeneralUi,
            FontRole::ChatBody,
            FontRole::Headings,
            FontRole::Monospace,
            FontRole::CodeBlocks,
        ] {
            let cfg = self.config.role(role);
            let (effective_family, warn) =
                loader::resolve_family_with_fallbacks(&cfg.family, &cfg.fallbacks, available);
            if let Some(w) = warn {
                self.warnings.push(format!("[{role:?}] {w}"));
            }
            self.resolved.insert(
                role,
                ResolvedFontStyle {
                    effective_family,
                    size_px: cfg.size_px,
                    weight: cfg.weight,
                    line_height: cfg.line_height,
                },
            );
        }
    }

    /// Returns the resolved font style for `role`.
    #[must_use]
    pub fn resolved(&self, role: FontRole) -> ResolvedFontStyle {
        self.resolved
            .get(&role)
            .cloned()
            .unwrap_or(ResolvedFontStyle {
                effective_family: None,
                size_px: 14.0,
                weight: 400.0,
                line_height: 1.45,
            })
    }

    /// Returns all active font warnings (corrupt files or missing families).
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Returns the count of valid user font files loaded from `fonts_dir`.
    #[must_use]
    pub const fn loaded_user_files(&self) -> usize {
        self.loaded_user_files
    }

    /// Returns a reference to the underlying [`TypographyConfig`].
    #[must_use]
    pub const fn config(&self) -> &TypographyConfig {
        &self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_font_file_produces_warning_without_crashing() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("broken.ttf"), b"not-a-valid-ttf").expect("write");

        let scan = loader::scan_and_validate_fonts(dir.path());
        assert_eq!(scan.loaded_files, 0);
        assert_eq!(scan.warnings.len(), 1);
        assert!(scan.warnings[0].contains("broken.ttf"));
    }

    #[test]
    fn missing_primary_family_falls_back_with_warning() {
        let available: HashSet<String> = ["DejaVu Sans".to_owned()].into_iter().collect();
        let (chosen, warn) = loader::resolve_family_with_fallbacks(
            "MissingFont",
            &["DejaVu Sans".to_owned()],
            &available,
        );
        assert_eq!(chosen.as_deref(), Some("DejaVu Sans"));
        assert!(warn.is_some());
    }
}
