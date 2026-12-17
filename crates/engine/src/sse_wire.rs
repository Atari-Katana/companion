//! Zero-copy Serde wire structs for Dreadnought OpenAI-compatible SSE chunks.
//!
//! 1. Responsibility: Deserializes `SseChunk` borrowing unescaped JSON strings directly from the line buffer.
//! 2. Why it exists: Keeps `sse.rs` concise (<= 500 lines) while avoiding heap allocations per chunk.
//! 3. Architectural boundaries: Private transport helper inside `companion-engine`.
//! 4. Dependencies: `serde`, `serde_json`.
//! 5. Relationships: Imported solely by `crates/engine/src/sse.rs`.

use std::borrow::Cow;

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct SseChunk<'a> {
    #[serde(default)]
    pub error: Option<Value>,
    #[serde(default)]
    pub usage: Option<SseUsage>,
    #[serde(borrow, default, deserialize_with = "deserialize_first_choice")]
    pub choices: Option<SseChoice<'a>>,
}

#[derive(Deserialize)]
pub(crate) struct SseUsage {
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub completion_tokens: Option<u64>,
}

#[derive(Deserialize)]
pub(crate) struct SseChoice<'a> {
    #[serde(borrow, default)]
    pub finish_reason: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub delta: Option<SseDelta<'a>>,
}

#[derive(Deserialize)]
pub(crate) struct SseDelta<'a> {
    #[serde(borrow, default)]
    pub content: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub reasoning_content: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub thinking: Option<Cow<'a, str>>,
}

fn deserialize_first_choice<'de, D>(deserializer: D) -> Result<Option<SseChoice<'de>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct FirstChoiceVisitor;

    impl<'de> serde::de::Visitor<'de> for FirstChoiceVisitor {
        type Value = Option<SseChoice<'de>>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("null or an array of SSE choices")
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let first = seq.next_element::<SseChoice<'de>>()?;
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(first)
        }
    }

    deserializer.deserialize_any(FirstChoiceVisitor)
}
