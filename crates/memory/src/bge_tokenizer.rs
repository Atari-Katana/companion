//! Pure-Rust BERT WordPiece tokenizer for `BAAI/bge-small-en-v1.5`.
//!
//! 1. Responsibility: Loads HuggingFace `vocab.txt` and encodes UTF-8 text into token IDs.
//! 2. Why it exists: Enables zero-C++/zero-Python CPU-only tokenization for local BGE inference.
//! 3. Architectural boundaries: Pure std tokenization; no network or model weights.
//! 4. Dependencies: `jamjet-engram`.
//! 5. Relationships: Consumed by `crate::bge_embedder::BgeSmallEmbedder`.

use std::collections::HashMap;
use std::path::Path;

use engram::MemoryError;

const DEFAULT_MAX_CHARS_PER_WORD: usize = 100;

/// Pure-Rust BERT WordPiece tokenizer backed by a `vocab.txt` table.
#[derive(Debug, Clone)]
pub struct BgeWordPieceTokenizer {
    vocab: HashMap<String, u32>,
    cls_id: u32,
    sep_id: u32,
    unk_id: u32,
    max_input_chars_per_word: usize,
}

impl BgeWordPieceTokenizer {
    /// Loads a WordPiece vocabulary from a `vocab.txt` file on disk.
    pub fn from_vocab_file(path: &Path) -> Result<Self, MemoryError> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            MemoryError::Embedding(format!(
                "failed to read vocabulary file {}: {e}",
                path.display()
            ))
        })?;
        Ok(Self::from_vocab_str(&content))
    }

    /// Parses a WordPiece vocabulary from the text contents of `vocab.txt`.
    #[must_use]
    pub fn from_vocab_str(content: &str) -> Self {
        let mut vocab = HashMap::new();
        for (idx, line) in content.lines().enumerate() {
            let token = line.trim_end_matches('\r');
            if !token.is_empty() {
                vocab.insert(token.to_string(), idx as u32);
            }
        }
        let cls_id = vocab.get("[CLS]").copied().unwrap_or(101);
        let sep_id = vocab.get("[SEP]").copied().unwrap_or(102);
        let unk_id = vocab.get("[UNK]").copied().unwrap_or(100);
        Self {
            vocab,
            cls_id,
            sep_id,
            unk_id,
            max_input_chars_per_word: DEFAULT_MAX_CHARS_PER_WORD,
        }
    }

    /// Returns the total number of entries in the vocabulary.
    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    /// Returns the `[CLS]` token ID.
    #[must_use]
    pub fn cls_id(&self) -> u32 {
        self.cls_id
    }

    /// Returns the `[SEP]` token ID.
    #[must_use]
    pub fn sep_id(&self) -> u32 {
        self.sep_id
    }

    /// Returns the `[UNK]` token ID.
    #[must_use]
    pub fn unk_id(&self) -> u32 {
        self.unk_id
    }

    /// Tokenizes `text`, truncating to `max_len.saturating_sub(2)` subwords,
    /// and wraps with `[CLS]` and `[SEP]`.
    #[must_use]
    pub fn encode(&self, text: &str, max_len: usize) -> Vec<u32> {
        if max_len == 0 {
            return Vec::new();
        }
        if max_len == 1 {
            return vec![self.cls_id];
        }

        let body_limit = max_len.saturating_sub(2);
        let mut ids = Vec::with_capacity(max_len.min(64));
        ids.push(self.cls_id);

        let basic_tokens = basic_tokenize(text);
        'outer: for token in basic_tokens {
            for sub_id in self.wordpiece_tokenize(&token) {
                if ids.len() > body_limit {
                    break 'outer;
                }
                ids.push(sub_id);
            }
        }

        ids.push(self.sep_id);
        ids
    }

    fn wordpiece_tokenize(&self, token: &str) -> Vec<u32> {
        let char_count = token.chars().count();
        if char_count == 0 {
            return Vec::new();
        }
        if char_count > self.max_input_chars_per_word {
            return vec![self.unk_id];
        }

        let mut boundaries: Vec<usize> = token.char_indices().map(|(i, _)| i).collect();
        boundaries.push(token.len());

        let mut sub_ids = Vec::new();
        let mut start_idx = 0;
        let mut scratch = String::with_capacity(token.len() + 2);

        while start_idx < boundaries.len() - 1 {
            let mut matched = None;
            let mut end_idx = boundaries.len() - 1;
            while end_idx > start_idx {
                let piece = &token[boundaries[start_idx]..boundaries[end_idx]];
                let key: &str = if start_idx == 0 {
                    piece
                } else {
                    scratch.clear();
                    scratch.push_str("##");
                    scratch.push_str(piece);
                    &scratch
                };
                if let Some(&id) = self.vocab.get(key) {
                    matched = Some((id, end_idx));
                    break;
                }
                end_idx -= 1;
            }

            match matched {
                Some((id, next_idx)) => {
                    sub_ids.push(id);
                    start_idx = next_idx;
                }
                None => return vec![self.unk_id],
            }
        }

        sub_ids
    }
}

fn basic_tokenize(text: &str) -> Vec<String> {
    let cleaned = clean_and_pad_cjk(text);
    let mut out = Vec::new();
    for raw_word in cleaned.split_whitespace() {
        let lowered = normalize_lower_and_accents(raw_word);
        split_punctuation(&lowered, &mut out);
    }
    out
}

fn clean_and_pad_cjk(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\0' || ch == '\u{FFFD}' || is_bert_control(ch) {
            continue;
        }
        if is_bert_whitespace(ch) {
            out.push(' ');
        } else if is_cjk_char(ch) {
            out.push(' ');
            out.push(ch);
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn normalize_lower_and_accents(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for ch in word.chars().flat_map(char::to_lowercase) {
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        out.push(fold_latin_accent(ch));
    }
    out
}

fn split_punctuation(token: &str, out: &mut Vec<String>) {
    let mut current = String::new();
    for ch in token.chars() {
        if is_bert_punctuation(ch) {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            out.push(ch.to_string());
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
}

fn is_bert_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r') || ch.is_whitespace()
}

fn is_bert_control(ch: char) -> bool {
    if matches!(ch, '\t' | '\n' | '\r') {
        return false;
    }
    ch.is_control()
}

fn is_bert_punctuation(ch: char) -> bool {
    if ch.is_ascii_punctuation() {
        return true;
    }
    let cp = ch as u32;
    matches!(
        cp,
        0x00A1..=0x00BF
            | 0x2000..=0x206F
            | 0x2E00..=0x2E7F
            | 0x3000..=0x303F
            | 0xFE30..=0xFE4F
            | 0xFF01..=0xFF0F
            | 0xFF1A..=0xFF20
            | 0xFF3B..=0xFF40
            | 0xFF5B..=0xFF65
    )
}

fn is_cjk_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0xF900..=0xFAFF
            | 0x2F800..=0x2FA1F
    )
}

fn fold_latin_accent(ch: char) -> char {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_vocab() -> BgeWordPieceTokenizer {
        let mut lines = vec!["[PAD]"; 100];
        lines.push("[UNK]");
        lines.push("[CLS]");
        lines.push("[SEP]");
        lines.push("hello");
        lines.push(",");
        lines.push("world");
        lines.push("play");
        lines.push("##ing");
        lines.push("auto");
        lines.push("##mobile");
        BgeWordPieceTokenizer::from_vocab_str(&lines.join("\n"))
    }

    #[test]
    fn encodes_punctuation_and_subwords() {
        let tok = sample_vocab();
        let ids = tok.encode("Hello, Playing!", 16);
        assert_eq!(ids, vec![101, 103, 104, 106, 107, 100, 102]);
    }

    #[test]
    fn truncates_to_max_len_with_cls_and_sep() {
        let tok = sample_vocab();
        let ids = tok.encode("hello world playing automobile", 5);
        assert_eq!(ids.len(), 5);
        assert_eq!(ids.first(), Some(&101));
        assert_eq!(ids.last(), Some(&102));
    }

    #[test]
    fn maps_overlong_word_to_unk() {
        let tok = sample_vocab();
        let long_word = "a".repeat(101);
        let ids = tok.encode(&long_word, 16);
        assert_eq!(ids, vec![101, 100, 102]);
    }
}
