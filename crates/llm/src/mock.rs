//! 离线回放 provider（feature = "mock"）。
//!
//! 它把一段**编好的 SSE 字节流**（包括故意切断中文与 JSON 的碎片）
//! 灌进与真实链路完全相同的 [`crate::openai_compat::pump_sse`]，
//! 因此可以在没有 API Key、没有网络的情况下验证整条解析链路。

use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use crate::error::{from_http, LlmError};
use crate::openai_compat::pump_sse;
use crate::provider::{ChatProvider, ChatResponse, HealthInfo};
use crate::quirks::QuirkProfile;
use crate::types::{ChatDelta, ChatRequest, FinishReason, Message, Role, Usage};

/// 回放式 provider。
pub struct MockProvider {
    reply: String,
    reasoning: Option<String>,
    /// 每次向 pump 喂多少字节（刻意取小值以制造分片）
    chunk_bytes: usize,
    /// 每片之间的模拟延迟
    delay: Duration,
    /// 若设置，则以该 HTTP 状态码失败（用于错误映射联调）
    fail_with: Option<(u16, String)>,
}

impl MockProvider {
    pub fn new(reply: impl Into<String>) -> Self {
        Self {
            reply: reply.into(),
            reasoning: None,
            chunk_bytes: 7,
            delay: Duration::from_millis(4),
            fail_with: None,
        }
    }

    /// 模拟推理模型的思维链。
    pub fn with_reasoning(mut self, reasoning: impl Into<String>) -> Self {
        self.reasoning = Some(reasoning.into());
        self
    }

    /// 模拟上游错误（例如 401 / 402 / 429）。
    pub fn failing(mut self, status: u16, body: impl Into<String>) -> Self {
        self.fail_with = Some((status, body.into()));
        self
    }

    fn render_sse(&self) -> String {
        let mut s = String::new();
        // 两字一组模拟逐字输出
        let chars: Vec<char> = self.reply.chars().collect();
        for group in chars.chunks(2) {
            let piece: String = group.iter().collect();
            s.push_str(&format!(
                "data: {}\n\n",
                json!({"id":"mock-1","model":"mock","choices":[{"index":0,"delta":{"content":piece}}]})
            ));
        }
        if let Some(r) = &self.reasoning {
            for group in r.chars().collect::<Vec<_>>().chunks(3) {
                let piece: String = group.iter().collect();
                s.push_str(&format!(
                    "data: {}\n\n",
                    json!({"choices":[{"index":0,"delta":{"reasoning_content":piece}}]})
                ));
            }
        }
        s.push_str(&format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
        ));
        s.push_str(&format!(
            "data: {}\n\n",
            json!({"choices":[],"usage":{"prompt_tokens":128,"completion_tokens":24,
                "prompt_cache_hit_tokens":96}})
        ));
        s.push_str("data: [DONE]\n\n");
        s
    }
}

#[async_trait]
impl ChatProvider for MockProvider {
    fn id(&self) -> &str {
        "mock"
    }

    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        if let Some((status, body)) = &self.fail_with {
            return Err(from_http(*status, body, &req.model));
        }
        Ok(ChatResponse {
            message: Message {
                role: Role::Assistant,
                content: Some(self.reply.clone()),
                ..Default::default()
            },
            finish_reason: FinishReason::Stop,
            usage: Usage {
                prompt_tokens: 128,
                completion_tokens: 24,
                cached_tokens: 96,
            },
            model: req.model,
        })
    }

    fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Stream<Item = Result<ChatDelta, LlmError>> + Send>> {
        let (tx, rx) = mpsc::channel(64);
        let sse = self.render_sse().into_bytes();
        let chunk_bytes = self.chunk_bytes.max(1);
        let delay = self.delay;
        let fail_with = self.fail_with.clone();
        let model = req.model.clone();

        tokio::spawn(async move {
            let profile = QuirkProfile {
                supports_stream_usage: true,
                ..Default::default()
            };

            if let Some((status, body)) = fail_with {
                let err = from_http(status, &body, &model);
                let _ = tx.send(Err(err)).await;
                return;
            }

            if tx
                .send(Ok(ChatDelta::Start {
                    stream_id: "mock-stream".into(),
                    model: model.clone(),
                }))
                .await
                .is_err()
            {
                return;
            }

            // 生产端：把字节切成小片，制造「半个中文 / 半个 JSON」的分片
            let (btx, brx) = mpsc::channel::<Result<Bytes, LlmError>>(8);
            tokio::spawn(async move {
                for chunk in sse.chunks(chunk_bytes) {
                    if delay > Duration::ZERO {
                        tokio::time::sleep(delay).await;
                    }
                    if btx.send(Ok(Bytes::copy_from_slice(chunk))).await.is_err() {
                        return;
                    }
                }
            });

            let _ = pump_sse(
                ReceiverStream::new(brx),
                &profile,
                &tx,
                &cancel,
                Duration::from_secs(5),
            )
            .await;
        });

        Box::pin(ReceiverStream::new(rx))
    }

    async fn health(&self) -> Result<HealthInfo, LlmError> {
        if let Some((status, body)) = &self.fail_with {
            return Err(from_http(*status, body, "mock"));
        }
        Ok(HealthInfo {
            ok: true,
            provider: "mock".into(),
            detail: "offline replay".into(),
            models: vec!["mock".into()],
        })
    }
}
