//! `llm` —— OpenAI 兼容的 LLM 网关。
//!
//! 分层：
//!
//! - [`types`]：领域类型，与 OpenAI Chat Completions 规范一一对应。
//! - [`sse`]：字节级 SSE 解码器（正确处理中文跨 chunk 截断）。
//! - [`quirks`]：厂商差异（DeepSeek 的 `reasoning_content` 等）。
//! - [`models`]：模型能力注册表，禁止上层硬编码模型名。
//! - [`provider`]：`ChatProvider` 抽象。
//! - [`openai_compat`]：唯一的具体实现，服务所有兼容后端。
//! - [`error`]：错误分类与 `user_action` 映射。
//! - [`retry`]：可重试错误的指数退避。
//!
//! 设计原则见 `docs/desktop-pet-agent-architecture.md` 第 5 章。

pub mod error;
pub mod mock;
pub mod models;
pub mod openai_compat;
pub mod provider;
pub mod quirks;
pub mod retry;
pub mod secret;
pub mod sse;
pub mod types;

pub use error::{LlmError, LlmErrorKind, UserAction};
pub use models::{lookup_model, spec_or_default, ModelSpec};
pub use openai_compat::{OpenAiCompatConfig, OpenAiCompatProvider};
pub use provider::{ChatProvider, ChatResponse, HealthInfo};
pub use quirks::{AuthStyle, Param, ProviderKind, QuirkProfile};
pub use retry::RetryPolicy;
pub use secret::{EnvSecret, SecretProvider, StaticSecret};
pub use types::{
    ChatDelta, ChatRequest, FinishReason, Message, ResponseFormat, Role, StreamOptions, ToolCall,
    ToolSpec, Usage,
};
