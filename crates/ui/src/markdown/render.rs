//! GPUI element rendering for parsed [`MarkdownBlock`]s (tables, lists, code-block Copy).
//!
//! 1. Responsibility: Renders structured Markdown blocks into GPUI elements with copy feedback.
//! 2. Why it exists: Keeps `crates/ui/src/markdown/mod.rs` well under the 500-line ceiling.
//! 3. Architectural boundaries: Submodule of `crate::markdown`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{theme,typography}`.
//! 5. Relationships: Re-exported by `crates/ui/src/markdown/mod.rs`.

use companion_core::FontRole;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, FontWeight, SharedString, div, prelude::*, px,
};

use super::{MarkdownBlock, parse_markdown_blocks};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Renders Markdown string into a GPUI container with copyable code blocks.
pub fn render_markdown(
    id_prefix: &str,
    markdown: &str,
    fonts: &FontManager,
    theme: &ThemeColors,
) -> Div {
    let mut container = div().flex().flex_col().gap_2();
    for (idx, block) in parse_markdown_blocks(markdown).into_iter().enumerate() {
        let el = match block {
            MarkdownBlock::CodeBlock { language, code } => render_code_block(
                id_prefix,
                idx,
                language,
                code,
                false,
                fonts,
                theme,
                None::<fn(&gpui::ClickEvent, &mut gpui::Window, &mut App)>,
            ),
            other => render_non_code_block(other, fonts, theme),
        };
        container = container.child(el);
    }
    container
}

/// Renders Markdown with stateful `"Copied"` visual feedback for code blocks inside view contexts.
pub fn render_markdown_with_copy<V: 'static>(
    id_prefix: &str,
    markdown: &str,
    copied_block_id: Option<&str>,
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_copied: impl Fn(&mut V, String) + Clone + 'static,
) -> Div {
    let mut container = div().flex().flex_col().gap_2();
    for (idx, block) in parse_markdown_blocks(markdown).into_iter().enumerate() {
        let cb = on_copied.clone();
        let copy_id_str = format!("{id_prefix}-copy-{idx}");
        let is_copied = copied_block_id == Some(copy_id_str.as_str());
        let el = match block {
            MarkdownBlock::CodeBlock { language, code } => render_code_block(
                id_prefix,
                idx,
                language,
                code,
                is_copied,
                fonts,
                theme,
                Some(cx.listener(move |this, _, _, cx| {
                    cb(this, copy_id_str.clone());
                    cx.notify();
                })),
            ),
            other => render_non_code_block(other, fonts, theme),
        };
        container = container.child(el);
    }
    container
}

fn render_non_code_block(
    block: MarkdownBlock,
    fonts: &FontManager,
    theme: &ThemeColors,
) -> AnyElement {
    match block {
        MarkdownBlock::Heading { level, text } => {
            let scale = match level {
                1 => 1.25,
                2 => 1.12,
                _ => 1.0,
            };
            let base = fonts.resolved(FontRole::Headings).size_px;
            apply_font_role(div(), fonts, FontRole::Headings)
                .text_size(px(base * scale))
                .text_color(theme.text_primary)
                .child(text)
                .into_any_element()
        }
        MarkdownBlock::Paragraph(text) => apply_font_role(div(), fonts, FontRole::ChatBody)
            .text_color(theme.text_primary)
            .child(text)
            .into_any_element(),
        MarkdownBlock::ListItem(text) => apply_font_role(div(), fonts, FontRole::ChatBody)
            .pl_3()
            .text_color(theme.text_primary)
            .child(format!("• {text}"))
            .into_any_element(),
        MarkdownBlock::NestedListItem { depth, text } => {
            apply_font_role(div(), fonts, FontRole::ChatBody)
                .pl(px((depth as f32 + 1.0) * 12.0))
                .text_color(theme.text_primary)
                .child(format!("◦ {text}"))
                .into_any_element()
        }
        MarkdownBlock::OrderedListItem { index, depth, text } => {
            apply_font_role(div(), fonts, FontRole::ChatBody)
                .pl(px((depth as f32 + 1.0) * 12.0))
                .text_color(theme.text_primary)
                .child(format!("{index}. {text}"))
                .into_any_element()
        }
        MarkdownBlock::BlockQuote(text) => apply_font_role(div(), fonts, FontRole::ChatBody)
            .pl_3()
            .border_l_2()
            .border_color(theme.accent)
            .text_color(theme.text_muted)
            .child(text)
            .into_any_element(),
        MarkdownBlock::Table { headers, rows } => render_table(&headers, &rows, fonts, theme),
        MarkdownBlock::CodeBlock { .. } => div().into_any_element(),
    }
}

fn render_table(
    headers: &[String],
    rows: &[Vec<String>],
    fonts: &FontManager,
    theme: &ThemeColors,
) -> AnyElement {
    let cell = |text: String, role: FontRole, bold: bool| {
        let el = apply_font_role(div(), fonts, role)
            .flex_1()
            .min_w_0()
            .px_2()
            .py_1()
            .text_color(theme.text_primary);
        if bold {
            el.font_weight(FontWeight::SEMIBOLD)
        } else {
            el
        }
        .child(text)
    };
    let mut tbl = div()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg_card)
        .overflow_hidden();
    if !headers.is_empty() {
        tbl = tbl.child(
            div()
                .flex()
                .bg(theme.bg_sheet)
                .border_b_1()
                .border_color(theme.border_strong)
                .children(
                    headers
                        .iter()
                        .map(|h| cell(h.clone(), FontRole::GeneralUi, true)),
                ),
        );
    }
    for row in rows {
        tbl = tbl.child(
            div()
                .flex()
                .border_t_1()
                .border_color(theme.border)
                .children(
                    row.iter()
                        .map(|c| cell(c.clone(), FontRole::ChatBody, false)),
                ),
        );
    }
    tbl.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_code_block(
    id_prefix: &str,
    idx: usize,
    language: Option<String>,
    code: String,
    is_copied: bool,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_extra_click: Option<impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static>,
) -> AnyElement {
    let copy_code = code.clone();
    let lang = language.unwrap_or_else(|| "code".to_owned());
    let copy_id = SharedString::from(format!("{id_prefix}-copy-{idx}"));
    let body_id = SharedString::from(format!("{id_prefix}-code-{idx}"));
    let (bg, fg, border, label) = if is_copied {
        (theme.success, theme.text_on_accent, theme.success, "Copied")
    } else {
        (theme.bg_card, theme.text_primary, theme.border, "Copy")
    };

    div()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.bg_code)
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.bg_sheet)
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(theme.text_muted)
                        .child(lang),
                )
                .child(
                    div()
                        .id(copy_id)
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(border)
                        .bg(bg)
                        .text_xs()
                        .text_color(fg)
                        .hover(|s| {
                            s.bg(theme.accent_secondary)
                                .border_color(theme.accent_secondary)
                                .text_color(theme.text_on_accent)
                        })
                        .cursor_pointer()
                        .on_click(move |ev, win, cx: &mut App| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_code.clone()));
                            if let Some(ref extra) = on_extra_click {
                                extra(ev, win, cx);
                            }
                        })
                        .child(label),
                ),
        )
        .child(
            div()
                .id(body_id)
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .child(
                    apply_font_role(div(), fonts, FontRole::CodeBlocks)
                        .p_3()
                        .text_color(theme.text_on_code)
                        .child(code),
                ),
        )
        .into_any_element()
}
