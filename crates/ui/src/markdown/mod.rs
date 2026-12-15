//! CommonMark/GFM Markdown parser and GPUI renderer with structured tables and Copy feedback.
//!
//! 1. Responsibility: Parses assistant Markdown into structured blocks and re-exports GPUI renderers.
//! 2. Why it exists: Provides readable prose, structured tables, nested lists, and copyable code blocks.
//! 3. Architectural boundaries: UI rendering helper; depends on `pulldown-cmark`, `gpui`, `crate::theme`.
//! 4. Dependencies: `pulldown-cmark`, `gpui`, `companion-core`.
//! 5. Relationships: Used by `chat/message_view.rs` for finalized and streaming assistant bodies.

mod render;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

pub use render::{render_markdown, render_markdown_with_copy};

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
    /// Standard text paragraph (preserving inline code backticks and link URLs).
    Paragraph(String),
    /// Top-level unordered bullet list item.
    ListItem(String),
    /// Nested unordered list item (`depth >= 1`).
    NestedListItem {
        /// Zero-based nesting depth.
        depth: usize,
        /// Item text.
        text: String,
    },
    /// Ordered list item preserving numeric index and nesting depth.
    OrderedListItem {
        /// 1-based list number.
        index: u64,
        /// Zero-based nesting depth.
        depth: usize,
        /// Item text.
        text: String,
    },
    /// Blockquote text (preserving multi-paragraph breaks).
    BlockQuote(String),
    /// Structured GFM Markdown table.
    Table {
        /// Header cell labels.
        headers: Vec<String>,
        /// Data rows.
        rows: Vec<Vec<String>>,
    },
    /// Fenced or indented code block with copyable content.
    CodeBlock {
        /// Optional language tag.
        language: Option<String>,
        /// Raw code body.
        code: String,
    },
}

struct ActiveList {
    ordered: bool,
    next_index: u64,
    depth: usize,
}

struct ActiveItem {
    depth: usize,
    ordered_index: Option<u64>,
    text: String,
    had_para: bool,
}

#[derive(Default)]
struct TableBuf {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    row: Vec<String>,
    cell: String,
    in_cell: bool,
}

#[derive(Default)]
struct ParseState {
    blocks: Vec<MarkdownBlock>,
    para: String,
    quote: String,
    code: String,
    heading: Option<u8>,
    quote_depth: usize,
    in_code: Option<Option<String>>,
    lists: Vec<ActiveList>,
    items: Vec<ActiveItem>,
    table: Option<TableBuf>,
    links: Vec<(String, usize)>,
}

impl ParseState {
    fn buf(&mut self) -> &mut String {
        if self.in_code.is_some() {
            &mut self.code
        } else if let Some(tb) = self.table.as_mut().filter(|t| t.in_cell) {
            &mut tb.cell
        } else if let Some(item) = self.items.last_mut() {
            &mut item.text
        } else if self.quote_depth > 0 {
            &mut self.quote
        } else {
            &mut self.para
        }
    }

    fn flush_active_item(&mut self) {
        if let Some(item) = self.items.last_mut() {
            let text = std::mem::take(&mut item.text).trim().to_owned();
            push_item(&mut self.blocks, item.depth, item.ordered_index, text);
        }
    }

    fn flush_quote(&mut self) {
        let text = std::mem::take(&mut self.quote).trim().to_owned();
        if !text.is_empty() {
            self.blocks.push(MarkdownBlock::BlockQuote(text));
        }
    }

    fn flush_para(&mut self) {
        let text = std::mem::take(&mut self.para).trim().to_owned();
        if !text.is_empty() {
            self.blocks.push(MarkdownBlock::Paragraph(text));
        }
    }

    fn flush_non_code(&mut self) {
        self.flush_active_item();
        self.flush_quote();
        self.flush_para();
    }
}

/// Parses Markdown into ordered [`MarkdownBlock`]s.
#[must_use]
pub fn parse_markdown_blocks(input: &str) -> Vec<MarkdownBlock> {
    let mut st = ParseState::default();
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for event in Parser::new_ext(input, opts) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                st.flush_non_code();
                st.heading = Some(heading_to_u8(level));
            }
            Event::End(TagEnd::Heading(_)) => {
                let text = std::mem::take(&mut st.para).trim().to_owned();
                if !text.is_empty() {
                    let level = st.heading.unwrap_or(2);
                    st.blocks.push(MarkdownBlock::Heading { level, text });
                }
                st.heading = None;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                st.flush_active_item();
                if st.quote_depth == 0 {
                    st.flush_para();
                } else {
                    st.flush_quote();
                }
                let lang = match kind {
                    CodeBlockKind::Fenced(l) if !l.trim().is_empty() => Some(l.trim().to_owned()),
                    _ => None,
                };
                st.code.clear();
                st.in_code = Some(lang);
            }
            Event::End(TagEnd::CodeBlock) => {
                let code = std::mem::take(&mut st.code)
                    .trim_end_matches('\n')
                    .to_owned();
                let language = st.in_code.take().flatten();
                st.blocks.push(MarkdownBlock::CodeBlock { language, code });
            }
            Event::Start(Tag::List(start_num)) => {
                st.flush_active_item();
                if st.lists.is_empty() && st.quote_depth == 0 {
                    st.flush_para();
                }
                let depth = st.lists.len();
                st.lists.push(ActiveList {
                    ordered: start_num.is_some(),
                    next_index: start_num.unwrap_or(1),
                    depth,
                });
            }
            Event::End(TagEnd::List(_)) => {
                st.lists.pop();
            }
            Event::Start(Tag::Item) => {
                st.flush_active_item();
                let (depth, ordered_index) = match st.lists.last_mut() {
                    Some(l) if l.ordered => {
                        let idx = l.next_index;
                        l.next_index += 1;
                        (l.depth, Some(idx))
                    }
                    Some(l) => (l.depth, None),
                    None => (0, None),
                };
                st.items.push(ActiveItem {
                    depth,
                    ordered_index,
                    text: String::new(),
                    had_para: false,
                });
            }
            Event::End(TagEnd::Item) => {
                if let Some(it) = st.items.pop() {
                    push_item(&mut st.blocks, it.depth, it.ordered_index, it.text);
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                st.flush_active_item();
                if st.quote_depth == 0 {
                    st.flush_para();
                }
                st.quote_depth += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                st.quote_depth = st.quote_depth.saturating_sub(1);
                if st.quote_depth == 0 {
                    st.flush_quote();
                }
            }
            Event::Start(Tag::Table(_)) => {
                st.flush_non_code();
                st.table = Some(TableBuf::default());
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                if let Some(tb) = st.table.as_mut() {
                    tb.row.clear();
                }
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(tb) = st.table.as_mut() {
                    tb.headers = std::mem::take(&mut tb.row);
                }
            }
            Event::End(TagEnd::TableRow) => {
                if let Some(tb) = st.table.as_mut() {
                    let row = std::mem::take(&mut tb.row);
                    if !row.is_empty() {
                        tb.rows.push(row);
                    }
                }
            }
            Event::Start(Tag::TableCell) => {
                if let Some(tb) = st.table.as_mut() {
                    tb.cell.clear();
                    tb.in_cell = true;
                }
            }
            Event::End(TagEnd::TableCell) => {
                if let Some(tb) = st.table.as_mut() {
                    let c = std::mem::take(&mut tb.cell).trim().to_owned();
                    tb.row.push(c);
                    tb.in_cell = false;
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(tb) = st.table.take()
                    && (!tb.headers.is_empty() || !tb.rows.is_empty())
                {
                    st.blocks.push(MarkdownBlock::Table {
                        headers: tb.headers,
                        rows: tb.rows,
                    });
                }
            }
            Event::Start(Tag::Paragraph) => {
                if let Some(it) = st.items.last_mut() {
                    if it.had_para && !it.text.is_empty() {
                        it.text.push_str("\n\n");
                    }
                } else if st.quote_depth > 0 && !st.quote.is_empty() {
                    st.quote.push_str("\n\n");
                }
            }
            Event::End(TagEnd::Paragraph) => {
                if let Some(it) = st.items.last_mut() {
                    it.had_para = true;
                } else if st.quote_depth == 0 && st.heading.is_none() && st.table.is_none() {
                    st.flush_para();
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let start = st.buf().len();
                st.links.push((dest_url.into_string(), start));
            }
            Event::End(TagEnd::Link) => {
                if let Some((url, start)) = st.links.pop()
                    && !url.is_empty()
                {
                    let buf = st.buf();
                    if buf.get(start..).unwrap_or("").trim() != url {
                        buf.push_str(&format!(" ({url})"));
                    }
                }
            }
            Event::Text(t) => st.buf().push_str(&t),
            Event::Code(c) => st.buf().push_str(&format!("`{c}`")),
            Event::SoftBreak | Event::HardBreak => st.buf().push('\n'),
            _ => {}
        }
    }
    if let Some(language) = st.in_code.take() {
        let code = std::mem::take(&mut st.code)
            .trim_end_matches('\n')
            .to_owned();
        st.blocks.push(MarkdownBlock::CodeBlock { language, code });
    }
    while let Some(it) = st.items.pop() {
        push_item(&mut st.blocks, it.depth, it.ordered_index, it.text);
    }
    st.flush_quote();
    st.flush_para();
    st.blocks
}

fn push_item(blocks: &mut Vec<MarkdownBlock>, depth: usize, ordered: Option<u64>, raw: String) {
    let text = raw.trim().to_owned();
    if text.is_empty() {
        return;
    }
    if let Some(index) = ordered {
        blocks.push(MarkdownBlock::OrderedListItem { index, depth, text });
    } else if depth == 0 {
        blocks.push(MarkdownBlock::ListItem(text));
    } else {
        blocks.push(MarkdownBlock::NestedListItem { depth, text });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_lists_and_fenced_code_blocks() {
        let blocks = parse_markdown_blocks(
            "# Title\n\nHello `world`.\n\n- first\n- second\n\n```rust\nfn main() {}\n```",
        );
        assert_eq!(blocks.len(), 5);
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
