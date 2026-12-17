//! Incremental finite-state parser separating reasoning tokens from final assistant content.
//!
//! 1. Responsibility: Separates structured `reasoning_content` and inline `<think>...</think>` blocks across SSE chunks.
//! 2. Why it exists: Guarantees internal model reasoning never leaks into final user-facing responses.
//! 3. Architectural boundaries: Pure stateful string parser; zero async or network dependencies.
//! 4. Dependencies: `std`.
//! 5. Relationships: Used inside `DreadnoughtClient::chat_stream` and `chat_complete`.

const OPEN_TAG: &str = "<think>";
const CLOSE_TAG: &str = "</think>";

/// Output segment produced by [`ReasoningStreamParser`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSegment {
    /// Visible final assistant response chunk.
    Content(String),
    /// Internal reasoning/thinking trace chunk.
    Reasoning(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserMode {
    Content,
    Thinking,
}

/// Stateful incremental parser handling arbitrary chunk boundaries around `<think>` tags.
#[derive(Debug, Clone)]
pub struct ReasoningStreamParser {
    mode: ParserMode,
    seen_tag_transition: bool,
    pending: String,
}

impl Default for ReasoningStreamParser {
    fn default() -> Self {
        Self::new()
    }
}

impl ReasoningStreamParser {
    /// Creates a new parser starting in visible content mode.
    #[must_use]
    pub fn new() -> Self {
        Self {
            mode: ParserMode::Content,
            seen_tag_transition: false,
            pending: String::new(),
        }
    }

    /// Creates a new parser starting in thinking mode (for templates prefilling `<think>`).
    #[must_use]
    pub fn new_thinking() -> Self {
        Self {
            mode: ParserMode::Thinking,
            seen_tag_transition: true,
            pending: String::new(),
        }
    }

    /// Feeds a structured reasoning delta (e.g. `delta.reasoning_content`) directly.
    #[must_use]
    pub fn push_reasoning_field(&self, reasoning: &str) -> Option<ParsedSegment> {
        if reasoning.is_empty() {
            None
        } else {
            Some(ParsedSegment::Reasoning(reasoning.to_owned()))
        }
    }

    /// Feeds a `delta.content` chunk and returns ordered separated [`ParsedSegment`]s.
    pub fn push_content(&mut self, chunk: &str) -> Vec<ParsedSegment> {
        if chunk.is_empty() {
            return Vec::new();
        }
        if self.pending.is_empty() && !chunk.as_bytes().contains(&b'<') {
            return vec![match self.mode {
                ParserMode::Content => ParsedSegment::Content(chunk.to_owned()),
                ParserMode::Thinking => ParsedSegment::Reasoning(chunk.to_owned()),
            }];
        }
        self.pending.push_str(chunk);
        let mut out = Vec::new();

        loop {
            match self.mode {
                ParserMode::Content => {
                    let open_pos = self.pending.find(OPEN_TAG);
                    let close_pos = if !self.seen_tag_transition {
                        self.pending.find(CLOSE_TAG)
                    } else {
                        None
                    };
                    match (open_pos, close_pos) {
                        (Some(o), Some(c)) if c < o => {
                            let prefix = self.pending[..c].to_owned();
                            push_segment(&mut out, ParserMode::Thinking, prefix);
                            self.pending.drain(..c + CLOSE_TAG.len());
                            self.seen_tag_transition = true;
                            continue;
                        }
                        (None, Some(c)) => {
                            let prefix = self.pending[..c].to_owned();
                            push_segment(&mut out, ParserMode::Thinking, prefix);
                            self.pending.drain(..c + CLOSE_TAG.len());
                            self.seen_tag_transition = true;
                            continue;
                        }
                        (Some(o), _) => {
                            let prefix = self.pending[..o].to_owned();
                            push_segment(&mut out, ParserMode::Content, prefix);
                            self.pending.drain(..o + OPEN_TAG.len());
                            self.mode = ParserMode::Thinking;
                            self.seen_tag_transition = true;
                            continue;
                        }
                        (None, None) => {
                            let hold_open = trailing_tag_prefix_len(&self.pending, OPEN_TAG);
                            let hold_close = if !self.seen_tag_transition {
                                trailing_tag_prefix_len(&self.pending, CLOSE_TAG)
                            } else {
                                0
                            };
                            let hold = hold_open.max(hold_close);
                            let emit_len = self.pending.len().saturating_sub(hold);
                            if emit_len > 0 {
                                let emit = self.pending[..emit_len].to_owned();
                                self.pending.drain(..emit_len);
                                push_segment(&mut out, ParserMode::Content, emit);
                            }
                            break;
                        }
                    }
                }
                ParserMode::Thinking => {
                    if let Some(pos) = self.pending.find(CLOSE_TAG) {
                        let prefix = self.pending[..pos].to_owned();
                        push_segment(&mut out, ParserMode::Thinking, prefix);
                        self.pending.drain(..pos + CLOSE_TAG.len());
                        self.mode = ParserMode::Content;
                        self.seen_tag_transition = true;
                        continue;
                    }
                    let hold = trailing_tag_prefix_len(&self.pending, CLOSE_TAG);
                    let emit_len = self.pending.len().saturating_sub(hold);
                    if emit_len > 0 {
                        let emit = self.pending[..emit_len].to_owned();
                        self.pending.drain(..emit_len);
                        push_segment(&mut out, ParserMode::Thinking, emit);
                    }
                    break;
                }
            }
        }
        out
    }

    /// Flushes any held partial tag prefix at stream completion or cancellation.
    pub fn finish(&mut self) -> Vec<ParsedSegment> {
        let mut out = Vec::new();
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            push_segment(&mut out, self.mode, rest);
        }
        out
    }
}

fn push_segment(out: &mut Vec<ParsedSegment>, mode: ParserMode, text: String) {
    if text.is_empty() {
        return;
    }
    let seg = match mode {
        ParserMode::Content => ParsedSegment::Content(text),
        ParserMode::Thinking => ParsedSegment::Reasoning(text),
    };
    if let Some(last) = out.last_mut() {
        match (last, &seg) {
            (ParsedSegment::Content(prev), ParsedSegment::Content(next)) => {
                prev.push_str(next);
                return;
            }
            (ParsedSegment::Reasoning(prev), ParsedSegment::Reasoning(next)) => {
                prev.push_str(next);
                return;
            }
            _ => {}
        }
    }
    out.push(seg);
}

fn trailing_tag_prefix_len(buf: &str, tag: &str) -> usize {
    let max_check = buf.len().min(tag.len().saturating_sub(1));
    for len in (1..=max_check).rev() {
        let start = buf.len() - len;
        if buf.is_char_boundary(start) && tag.starts_with(&buf[start..]) {
            return len;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_split_think_tags_across_arbitrary_chunks() {
        let mut parser = ReasoningStreamParser::new();
        let chunks = [
            "Hello ",
            "<th",
            "ink>step 1 ",
            "step 2</t",
            "hink>Final answer!",
        ];
        let mut content = String::new();
        let mut reasoning = String::new();
        for c in chunks {
            for seg in parser.push_content(c) {
                match seg {
                    ParsedSegment::Content(s) => content.push_str(&s),
                    ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
                }
            }
        }
        for seg in parser.finish() {
            match seg {
                ParsedSegment::Content(s) => content.push_str(&s),
                ParsedSegment::Reasoning(s) => reasoning.push_str(&s),
            }
        }
        assert_eq!(reasoning, "step 1 step 2");
        assert_eq!(content, "Hello Final answer!");
    }

    #[test]
    fn handles_incomplete_lt_prefix_as_content_on_finish() {
        let mut parser = ReasoningStreamParser::new();
        assert_eq!(
            parser.push_content("x <th"),
            vec![ParsedSegment::Content("x ".to_owned())]
        );
        let flushed = parser.finish();
        assert_eq!(flushed, vec![ParsedSegment::Content("<th".to_owned())]);
    }
}
