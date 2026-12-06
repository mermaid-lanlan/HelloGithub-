//! 角色卡与提示词注入。
//!
//! 职责边界：
//! - 本 crate 只负责「把角色卡变成 messages」，不发请求、不管存储。
//! - 缓存前缀（S1~S4）必须 byte 级稳定，见 [`assembly::assemble`]。

pub mod assembly;
pub mod builtin;
pub mod card;
pub mod error;
pub mod estimate;

pub use assembly::{
    assemble, static_prefix, AssembledPrompt, PromptInput, Segment, SegmentId, S1_GLOBAL_RULES,
};
pub use builtin::{builtin, builtin_ids, builtins, load};
pub use card::{
    EmotionBaseline, ExampleTurn, ModelOverrides, MoodPreset, Persona, PersonaProfile,
    MAX_EXAMPLE_TURNS, MAX_MOOD_PRESETS, MAX_PREFIX_TOKENS,
};
pub use error::PersonaError;
pub use estimate::estimate_tokens;
