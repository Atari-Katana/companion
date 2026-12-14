//! CommonMark/GFM Markdown parser and GPUI renderer with code-block Copy buttons.
//!
//! 1. Responsibility: Parses assistant Markdown into structured blocks and renders them in GPUI.
//! 2. Why it exists: Provides clean readable prose, headings, lists, and copyable code blocks.
//! 3. Architectural boundaries: UI rendering helper; depends on `pulldown-cmark`, `gpui`, `crate::theme`.
//! 4. Dependencies: `pulldown-cmark`, `gpui`, `companion-core`.
//! 5. Relationships: Used by `chat/message_view.rs` for finalized and streaming assistant bodies.

use companion_core::FontRole;
use gpui::{AnyElement, App, ClipboardItem, Div, SharedString, div, prelude::*, px};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Parsed block element extracted from Markdown text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownBlock {
    /// Markdown heading (`#`..`######`).
    Heading {
        /// Heading level 1..=6.
        level: u8,
        /// Plain heading text.
        text: String,
    },
    /// Standard text paragraph (preserving inline code backticks cleanly).
    Paragraph(String),
    /// Bulleted or numbered list item.
    ListItem(String),
    /// Blockquote text.
    BlockQuote(String),
    /// Fenced or indented code block with copyable content.
    CodeBlock {
        /// Optional language tag.
        language: Option<String>,
        /// Raw code body.
        code: String,
    },
}

/// Parses Markdown into ordered [`MarkdownBlock`]s.
#[must_use]
pub fn parse_markdown_blocks(input: &str) -> Vec<MarkdownBlock> {
    let parser = Parser::new_ext(
        input,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    );
    let mut blocks = Vec::new();
    let mut current_text = String::new();
    let mut in_heading: Option<u8> = None;
    let mut in_list_item = false;
    let mut in_blockquote = false;
    let mut in_code_block: Option<Option<String>> = None;

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                flush_paragraph(&mut blocks, &mut current_text);
                in_heading = Some(heading_to_u8(level));
            }
            Event::End(TagEnd::Heading(_)) => {
                let text = std::mem::take(&mut current_text).trim().to_owned();
                if !text.is_empty() {
                    blocks.push(MarkdownBlock::Heading {
                        level: in_heading.unwrap_or(2),
                        text,
                    });
                }
                in_heading = None;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush_paragraph(&mut blocks, &mut current_text);
                let lang = match kind {
                    CodeBlockKind::Fenced(l) if !l.trim().is_empty() => Some(l.trim().to_owned()),
                    _ => None,
                };
                in_code_block = Some(lang);
            }
            Event::End(TagEnd::CodeBlock) => {
                let code = std::mem::take(&mut current_text);
                let lang = in_code_block.take().flatten();
                blocks.push(MarkdownBlock::CodeBlock {
                    language: lang,
                    code: code.trim_end_matches('\n').to_owned(),
                });
            }
            Event::Start(Tag::Item) => {
                flush_paragraph(&mut blocks, &mut current_text);
                in_list_item = true;
            }
            Event::End(TagEnd::Item) => {
                let item = std::mem::take(&mut current_text).trim().to_owned();
                if !item.is_empty() {
                    blocks.push(MarkdownBlock::ListItem(item));
                }
                in_list_item = false;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush_paragraph(&mut blocks, &mut current_text);
                in_blockquote = true;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                let quote = std::mem::take(&mut current_text).trim().to_owned();
                if !quote.is_empty() {
                    blocks.push(MarkdownBlock::BlockQuote(quote));
                }
                in_blockquote = false;
            }
            Event::End(TagEnd::Paragraph) if !in_list_item && !in_blockquote => {
                flush_paragraph(&mut blocks, &mut current_text);
            }
            Event::Text(t) => current_text.push_str(&t),
            Event::Code(c) => {
                current_text.push('`');
                current_text.push_str(&c);
                current_text.push('`');
            }
            Event::SoftBreak | Event::HardBreak => current_text.push('\n'),
            _ => {}
        }
    }

    if let Some(lang) = in_code_block {
        blocks.push(MarkdownBlock::CodeBlock {
            language: lang,
            code: current_text.trim_end_matches('\n').to_owned(),
        });
    } else if in_list_item {
        let item = current_text.trim().to_owned();
        if !item.is_empty() {
            blocks.push(MarkdownBlock::ListItem(item));
        }
    } else {
        flush_paragraph(&mut blocks, &mut current_text);
    }

    blocks
}

fn flush_paragraph(blocks: &mut Vec<MarkdownBlock>, buf: &mut String) {
    let trimmed = std::mem::take(buf).trim().to_owned();
    if !trimmed.is_empty() {
        blocks.push(MarkdownBlock::Paragraph(trimmed));
    }
}

const fn heading_to_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Renders Markdown string into a GPUI container with copyable code blocks.
pub fn render_markdown(
    id_prefix: &str,
    markdown: &str,
    fonts: &FontManager,
    theme: &ThemeColors,
) -> Div {
    let blocks = parse_markdown_blocks(markdown);
    let mut container = div().flex().flex_col().gap_2();
    for (idx, block) in blocks.into_iter().enumerate() {
        container = container.child(render_block(id_prefix, idx, block, fonts, theme));
    }
    container
}

fn render_block(
    id_prefix: &str,
    idx: usize,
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
        MarkdownBlock::BlockQuote(text) => apply_font_role(div(), fonts, FontRole::ChatBody)
            .pl_3()
            .border_l_2()
            .border_color(theme.accent)
            .text_color(theme.text_muted)
            .child(text)
            .into_any_element(),
        MarkdownBlock::CodeBlock { language, code } => {
            let copy_code = code.clone();
            let lang_label = language.unwrap_or_else(|| "code".to_owned());
            let copy_id = SharedString::from(format!("{id_prefix}-copy-{idx}"));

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
                                .child(lang_label),
                        )
                        .child(
                            div()
                                .id(copy_id)
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_card)
                                .text_xs()
                                .text_color(theme.text_primary)
                                .hover(|s| {
                                    s.bg(theme.accent_secondary)
                                        .border_color(theme.accent_secondary)
                                        .text_color(theme.text_on_accent)
                                })
                                .cursor_pointer()
                                .on_click(move |_, _, cx: &mut App| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_code.clone(),
                                    ));
                                })
                                .child("Copy"),
                        ),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::CodeBlocks)
                        .p_3()
                        .text_color(theme.text_on_code)
                        .child(code),
                )
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_lists_and_fenced_code_blocks() {
        let md = "# Title\n\nHello `world`.\n\n- first\n- second\n\n```rust\nfn main() {}\n```";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(blocks.len(), 5);
        assert_eq!(
            blocks[0],
            MarkdownBlock::Heading {
                level: 1,
                text: "Title".to_owned()
            }
        );
        assert_eq!(
            blocks[1],
            MarkdownBlock::Paragraph("Hello `world`.".to_owned())
        );
        assert_eq!(blocks[2], MarkdownBlock::ListItem("first".to_owned()));
        assert_eq!(blocks[3], MarkdownBlock::ListItem("second".to_owned()));
        assert_eq!(
            blocks[4],
            MarkdownBlock::CodeBlock {
                language: Some("rust".to_owned()),
                code: "fn main() {}".to_owned(),
            }
        );
    }
}
