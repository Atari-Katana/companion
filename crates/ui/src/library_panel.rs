//! Personal Knowledge Library prompt banner and management panel.
//!
//! 1. Responsibility: Renders new-file ingestion prompts and full library file status controls.
//! 2. Why it exists: Gives users Ingest Now / Defer / Decline controls and clear provenance visibility.
//! 3. Architectural boundaries: Stateless GPUI view builder emitting `UiCommand`s.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Mounted in `ChatWorkspaceView` when `new_files` exist or `show_library` is toggled.

use companion_core::{FontRole, LibraryFileId, LibraryFileRecord, LibraryFileStatus};
use gpui::{Context, Div, SharedString, div, prelude::*};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Actions emitted by library cards and banners.
pub struct LibraryCallbacks<FIngest, FDefer, FDecline, FScan> {
    /// Approve ingestion (`allow_declined` true only when user explicitly overrides a declined item).
    pub on_ingest: FIngest,
    /// Defer prompting for 24h.
    pub on_defer: FDefer,
    /// Permanently decline auto-prompting and auto-ingestion.
    pub on_decline: FDecline,
    /// Trigger an immediate metadata scan.
    pub on_scan: FScan,
}

/// Renders a high-visibility non-blocking prompt banner for newly stabilized `~/library` files.
pub fn render_new_files_banner<V: 'static>(
    new_files: &[&LibraryFileRecord],
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_ingest: impl Fn(&mut V, LibraryFileId) + Clone + 'static,
    on_defer: impl Fn(&mut V, LibraryFileId) + Clone + 'static,
    on_decline: impl Fn(&mut V, LibraryFileId) + Clone + 'static,
) -> Div {
    let mut rows = div().flex().flex_col().gap_1();
    for file in new_files.iter().take(4) {
        let fid = file.id;
        let ing = on_ingest.clone();
        let def = on_defer.clone();
        let dec = on_decline.clone();
        rows = rows.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .min_w_0()
                        .text_color(theme.text_primary)
                        .child(format!(
                            "{} ({} bytes, .{})",
                            file.rel_path, file.size_bytes, file.extension
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(action_btn(
                            SharedString::from(format!("lib-banner-ingest-{fid}")),
                            "Ingest Now",
                            theme.accent,
                            theme.text_on_accent,
                            fonts,
                            cx.listener(move |this, _, _, _| ing(this, fid)),
                        ))
                        .child(action_btn(
                            SharedString::from(format!("lib-banner-defer-{fid}")),
                            "Defer",
                            theme.bg_card,
                            theme.text_primary,
                            fonts,
                            cx.listener(move |this, _, _, _| def(this, fid)),
                        ))
                        .child(action_btn(
                            SharedString::from(format!("lib-banner-decline-{fid}")),
                            "Decline",
                            theme.danger,
                            theme.text_on_accent,
                            fonts,
                            cx.listener(move |this, _, _, _| dec(this, fid)),
                        )),
                ),
        );
    }

    if new_files.len() > 4 {
        rows = rows.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_xs()
                .text_color(theme.text_muted)
                .child(format!(
                    "+{} more new files (open Library)",
                    new_files.len() - 4
                )),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(theme.accent)
        .bg(theme.bg_card)
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .text_color(theme.accent)
                .child(format!(
                    "New Knowledge Library Files Ready ({})",
                    new_files.len()
                )),
        )
        .child(rows)
}

/// Renders the full Personal Library drawer panel listing all tracked files and their statuses.
pub fn render_library_panel<V: 'static>(
    files: &[LibraryFileRecord],
    fonts: &FontManager,
    theme: &ThemeColors,
    callbacks: LibraryCallbacks<
        impl Fn(&mut V, LibraryFileId, bool) + Clone + 'static,
        impl Fn(&mut V, LibraryFileId) + Clone + 'static,
        impl Fn(&mut V, LibraryFileId) + Clone + 'static,
        impl Fn(&mut V) + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let on_scan = callbacks.on_scan;
    let mut list = div().id("library-files-list").flex().flex_col().gap_1p5();

    if files.is_empty() {
        list = list.child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .text_color(theme.text_muted)
                .child("No .txt, .md, or .pdf files discovered in ~/library yet."),
        );
    }

    for f in files {
        let fid = f.id;
        let status_label = match f.status {
            LibraryFileStatus::New => "New".to_owned(),
            LibraryFileStatus::Deferred => "Deferred".to_owned(),
            LibraryFileStatus::Declined => "Declined (locked)".to_owned(),
            LibraryFileStatus::Ingested => format!("Ingested ({} chunks)", f.chunk_count),
            LibraryFileStatus::Failed => {
                format!("Failed: {}", f.last_error.as_deref().unwrap_or("error"))
            }
        };
        let status_color = match f.status {
            LibraryFileStatus::Ingested => theme.success,
            LibraryFileStatus::New => theme.accent,
            LibraryFileStatus::Deferred => theme.warning,
            LibraryFileStatus::Declined | LibraryFileStatus::Failed => theme.danger,
        };
        let is_declined = f.status == LibraryFileStatus::Declined;
        let ing_cb = callbacks.on_ingest.clone();
        let def_cb = callbacks.on_defer.clone();
        let dec_cb = callbacks.on_decline.clone();

        let mut btns = div().flex().flex_wrap().items_center().gap_1();
        if f.status != LibraryFileStatus::Ingested {
            btns = btns.child(action_btn(
                SharedString::from(format!("lib-ingest-{fid}")),
                if is_declined {
                    "Override & Ingest"
                } else {
                    "Ingest"
                },
                theme.accent,
                theme.text_on_accent,
                fonts,
                cx.listener(move |this, _, _, _| ing_cb(this, fid, is_declined)),
            ));
        }
        if matches!(f.status, LibraryFileStatus::New | LibraryFileStatus::Failed) {
            btns = btns
                .child(action_btn(
                    SharedString::from(format!("lib-defer-{fid}")),
                    "Defer",
                    theme.bg_panel,
                    theme.text_primary,
                    fonts,
                    cx.listener(move |this, _, _, _| def_cb(this, fid)),
                ))
                .child(action_btn(
                    SharedString::from(format!("lib-decline-{fid}")),
                    "Decline",
                    theme.danger,
                    theme.text_on_accent,
                    fonts,
                    cx.listener(move |this, _, _, _| dec_cb(this, fid)),
                ));
        }

        list = list.child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .p_2()
                .rounded_md()
                .bg(theme.bg_card)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi)
                                .min_w_0()
                                .text_color(theme.text_primary)
                                .child(f.rel_path.clone()),
                        )
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .min_w_0()
                                .text_color(status_color)
                                .child(status_label),
                        ),
                )
                .child(btns),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .min_w_0()
                        .text_color(theme.text_primary)
                        .child("Personal Library (~/library)"),
                )
                .child(action_btn(
                    SharedString::from("lib-scan-now-btn"),
                    "Scan Now",
                    theme.bg_card,
                    theme.text_primary,
                    fonts,
                    cx.listener(move |this, _, _, _| on_scan(this)),
                )),
        )
        .child(list)
}

fn action_btn(
    id: SharedString,
    label: &str,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    fonts: &FontManager,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded_sm()
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(label.to_owned()))
}
