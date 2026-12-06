//! `ChatProvider` 抽象与配套类型。

use std::pin::Pin;

use async_trait::async_trait;
use futures_core::Stream;
use tokio_util::sync::CancellationToken;

use crate::error::LlmError;
use crate::types::{ChatDelta, ChatRequest, FinishReason, Message, Usage};

/// 一次性（非流式）响应。
#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub message: Message,
    pub finish_reason: FinishReason,
    pub usage: Usage,
    pub model: String,
}

/// 连通性 / 鉴权自检结果。
#[derive(Debug, Clone)]
pub struct HealthInfo {
    pub ok: bool,
    pub provider: String,
    pub detail: String,
    /// `/models` 返回的模型 id 列表（若可用）
    pub models: Vec<String>,
}

/// 所有后端共用的接口。
///
/// 实现必须是 `Send + Sync`，且 `stream` 返回的流持有全部所需数据
/// （通常是内部 `tokio::spawn` + channel）。
#[async_trait]
pub trait ChatProvider: Send + Sync {
    fn id(&self) -> &str;

    /// 一次性返回：标题生成、摘要、意图分类等短请求。
    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse, LlmError>;

    /// 流式返回：主对话。
    fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Stream<Item = Result<ChatDelta, LlmError>> + Send>>;

    /// 连通性与鉴权自检。
    async fn health(&self) -> Result<HealthInfo, LlmError>;
}
