//! OpenAI Chat Completions 兼容实现。
//!
//! 所有「兼容 OpenAI 协议」的后端（DeepSeek / OpenAI / Ollama / vLLM /
//! OpenRouter / 自建反代）都由这一个实现服务，差异交给 [`QuirkProfile`]。

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use futures_util::{StreamExt, TryStreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use crate::error::{from_http, LlmError};
use crate::models::{spec_or_default, ModelSpec};
use crate::provider::{ChatProvider, ChatResponse, HealthInfo};
use crate::quirks::{profile_for, AuthStyle, Param, ProviderKind, QuirkProfile};
use crate::secret::SecretProvider;
use crate::sse::{SseDecoder, SseEvent};
use crate::types::{ChatDelta, ChatRequest, FinishReason, Message, Role, ToolCall, Usage};

/// 构造配置。
pub struct OpenAiCompatConfig {
    pub provider_id: String,
    pub kind: ProviderKind,
    /// 例如 `https://api.deepseek.com/v1`（不含 `/chat/completions`）
    pub base_url: String,
    pub secret: Arc<dyn SecretProvider>,
    pub extra_headers: Vec<(String, String)>,
    /// 首包超时：推理模型可能几十秒才吐第一个 token
    pub first_token_timeout: Duration,
    /// 非流式请求的总超时
    pub request_timeout: Duration,
}

impl OpenAiCompatConfig {
    pub fn new(
        provider_id: impl Into<String>,
        kind: ProviderKind,
        base_url: impl Into<String>,
        secret: Arc<dyn SecretProvider>,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            kind,
            base_url: base_url.into(),
            secret,
            extra_headers: Vec::new(),
            first_token_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(120),
        }
    }
}

/// 兼容后端实现。
pub struct OpenAiCompatProvider {
    cfg: OpenAiCompatConfig,
    client: reqwest::Client,
}

impl OpenAiCompatProvider {
    pub fn new(cfg: OpenAiCompatConfig) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("llm/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest client");
        Self { cfg, client }
    }

    fn profile(&self, model: &str) -> QuirkProfile {
        profile_for(self.cfg.kind, model)
    }

    fn endpoint(&self, suffix: &str) -> String {
        format!("{}{}", self.cfg.base_url.trim_end_matches('/'), suffix)
    }

    async fn apply_auth(
        &self,
        mut builder: reqwest::RequestBuilder,
        profile: &QuirkProfile,
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        if profile.auth_style == AuthStyle::Bearer {
            let key = self.cfg.secret.get().await?;
            builder = builder.bearer_auth(key);
        }
        for (k, v) in &self.cfg.extra_headers {
            builder = builder.header(k, v);
        }
        Ok(builder)
    }

    /// 构造请求体，并在这里做全部「能力协商」：
    /// 剔除不支持的参数、裁剪 max_tokens、剥离 reasoning_content。
    pub fn build_body(&self, req: &ChatRequest) -> Result<serde_json::Value, LlmError> {
        let profile = self.profile(&req.model);
        let spec = spec_or_default(&req.model);

        let mut v = serde_json::to_value(req)
            .map_err(|e| LlmError::quirk(format!("序列化请求失败: {e}")))?;
        let obj = v
            .as_object_mut()
            .ok_or_else(|| LlmError::quirk("请求体不是 JSON object"))?;

        // 1) 厂商差异：剔除参数
        for p in &profile.strip_params {
            remove_param(obj, *p);
        }
        // 2) 模型能力：不支持的一律不传（宁可不传，也不要 400）
        if !spec.supports_temperature {
            remove_param(obj, Param::Temperature);
            remove_param(obj, Param::TopP);
        }
        if !spec.supports_tools {
            obj.remove("tools");
            obj.remove("tool_choice");
        }
        if !spec.supports_json_mode {
            obj.remove("response_format");
        }

        // 3) 输出上限：钳制到模型上限，缺省时补默认值
        clamp_max_tokens(obj, &spec);

        // 4) 流式用量统计
        if req.stream && profile.supports_stream_usage && spec.supports_stream_usage {
            obj.insert("stream_options".into(), json!({ "include_usage": true }));
        } else {
            obj.remove("stream_options");
        }

        // 5) 关键：reasoning_content 不得回传（DeepSeek 会 400）
        if !profile.echo_reasoning {
            if let Some(msgs) = obj.get_mut("messages").and_then(|m| m.as_array_mut()) {
                for m in msgs {
                    if let Some(o) = m.as_object_mut() {
                        o.remove("reasoning_content");
                    }
                }
            }
        }

        Ok(v)
    }

    async fn run_stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
        tx: mpsc::Sender<Result<ChatDelta, LlmError>>,
    ) {
        let body = match self.build_body(&req) {
            Ok(b) => b,
            Err(e) => {
                let _ = tx.send(Err(e)).await;
                return;
            }
        };
        let profile = self.profile(&req.model);
        let url = self.endpoint(profile.path_prefix);

        let builder = self.client.post(&url).json(&body);
        let builder = match self.apply_auth(builder, &profile).await {
            Ok(b) => b,
            Err(e) => {
                let _ = tx.send(Err(e)).await;
                return;
            }
        };

        let resp = match tokio::select! {
            _ = cancel.cancelled() => {
                let _ = tx.send(Err(LlmError::cancelled())).await;
                return;
            }
            r = builder.send() => r,
        } {
            Ok(r) => r,
            Err(e) => {
                let _ = tx
                    .send(Err(LlmError::network(format!("请求失败: {e}"))))
                    .await;
                return;
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let err = from_http(status.as_u16(), &body, &req.model);
            let _ = tx.send(Err(err)).await;
            return;
        }

        let model = req.model.clone();
        let stream_id = new_stream_id();
        if tx
            .send(Ok(ChatDelta::Start {
                stream_id,
                model: model.clone(),
            }))
            .await
            .is_err()
        {
            return;
        }

        let byte_stream = resp
            .bytes_stream()
            .map_err(|e| LlmError::network(format!("流式读取失败: {e}")))
            .boxed();

        let _ = pump_sse(
            byte_stream,
            &profile,
            &tx,
            &cancel,
            self.cfg.first_token_timeout,
        )
        .await;
    }

    async fn run_complete(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let body = self.build_body(&req)?;
        let profile = self.profile(&req.model);
        let url = self.endpoint(profile.path_prefix);
        let builder = self
            .apply_auth(self.client.post(&url).json(&body), &profile)
            .await?;

        let resp = tokio::time::timeout(self.cfg.request_timeout, builder.send())
            .await
            .map_err(|_| LlmError::network("非流式请求超时"))?
            .map_err(|e| LlmError::network(format!("请求失败: {e}")))?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(from_http(status.as_u16(), &text, &req.model));
        }

        let parsed: WireCompletion = serde_json::from_str(&text)
            .map_err(|e| LlmError::decode(format!("响应 JSON 解析失败: {e}")))?;
        parsed.into_response(&req.model)
    }
}

#[async_trait]
impl ChatProvider for OpenAiCompatProvider {
    fn id(&self) -> &str {
        &self.cfg.provider_id
    }

    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let mut req = req;
        req.stream = false;
        self.run_complete(req).await
    }

    fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Stream<Item = Result<ChatDelta, LlmError>> + Send>> {
        let (tx, rx) = mpsc::channel(64);
        let this = self.clone_shared();
        tokio::spawn(async move {
            this.run_stream(req, cancel, tx).await;
        });
        Box::pin(ReceiverStream::new(rx))
    }

    async fn health(&self) -> Result<HealthInfo, LlmError> {
        let profile = self.profile("");
        let url = self.endpoint("/models");
        let builder = self.apply_auth(self.client.get(&url), &profile).await?;
        let resp = tokio::time::timeout(Duration::from_secs(20), builder.send())
            .await
            .map_err(|_| LlmError::network("健康检查超时"))?
            .map_err(|e| LlmError::network(format!("健康检查失败: {e}")))?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(from_http(status.as_u16(), &text, ""));
        }
        let models = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        Ok(HealthInfo {
            ok: true,
            provider: self.cfg.provider_id.clone(),
            detail: format!("HTTP {}", status.as_u16()),
            models,
        })
    }
}

impl OpenAiCompatProvider {
    /// 允许 `stream()` 在 spawn 前复制一份（`Arc<dyn SecretProvider>` 已可 Clone）。
    fn clone_shared(&self) -> Self {
        Self {
            cfg: OpenAiCompatConfig {
                provider_id: self.cfg.provider_id.clone(),
                kind: self.cfg.kind,
                base_url: self.cfg.base_url.clone(),
                secret: self.cfg.secret.clone(),
                extra_headers: self.cfg.extra_headers.clone(),
                first_token_timeout: self.cfg.first_token_timeout,
                request_timeout: self.cfg.request_timeout,
            },
            client: self.client.clone(),
        }
    }
}

/// 统一的分片泵：真实链路与离线回放共用，保证行为一致。
///
/// 负责发送 `Text` / `Reasoning` / `ToolCall` / `Usage` / `Done`，
/// 取消时以 `Done { Cancelled }` 收尾（不抛错，UI 自行区分）。
pub(crate) async fn pump_sse<S>(
    mut byte_stream: S,
    _profile: &QuirkProfile,
    tx: &mpsc::Sender<Result<ChatDelta, LlmError>>,
    cancel: &CancellationToken,
    first_token_timeout: Duration,
) -> Result<(), LlmError>
where
    S: Stream<Item = Result<Bytes, LlmError>> + Unpin,
{
    let mut decoder = SseDecoder::new();
    let mut finish = FinishReason::Unknown;
    let mut first = true;

    loop {
        let next = if first {
            first = false;
            match tokio::select! {
                _ = cancel.cancelled() => {
                    send_done(tx, FinishReason::Cancelled).await;
                    return Ok(());
                }
                r = tokio::time::timeout(first_token_timeout, byte_stream.next()) => r,
            } {
                Ok(v) => v,
                Err(_) => {
                    let e = LlmError::network("等待首个响应包超时");
                    let _ = tx.send(Err(e.clone())).await;
                    return Err(e);
                }
            }
        } else {
            tokio::select! {
                _ = cancel.cancelled() => {
                    send_done(tx, FinishReason::Cancelled).await;
                    return Ok(());
                }
                v = byte_stream.next() => v,
            }
        };

        let Some(chunk) = next else { break };
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(e.clone())).await;
                return Err(e);
            }
        };

        for ev in decoder.push(&chunk) {
            if ev.is_done() {
                send_done(tx, finish).await;
                return Ok(());
            }
            match parse_event(&ev) {
                Ok(outcome) => {
                    if let Some(u) = outcome.usage {
                        if tx
                            .send(Ok(ChatDelta::Usage {
                                prompt_tokens: u.prompt_tokens,
                                completion_tokens: u.completion_tokens,
                                cached_tokens: u.cached_tokens,
                            }))
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                    if let Some(f) = outcome.finish_reason {
                        finish = f;
                    }
                    for d in outcome.deltas {
                        if tx.send(Ok(d)).await.is_err() {
                            return Ok(());
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return Ok(());
                }
            }
        }
    }

    // 流自然结束但没有 [DONE]
    if let Some(ev) = decoder.finish() {
        if let Ok(outcome) = parse_event(&ev) {
            if let Some(f) = outcome.finish_reason {
                finish = f;
            }
        }
    }
    send_done(tx, finish).await;
    Ok(())
}

async fn send_done(tx: &mpsc::Sender<Result<ChatDelta, LlmError>>, finish: FinishReason) {
    let _ = tx
        .send(Ok(ChatDelta::Done {
            finish_reason: finish,
        }))
        .await;
}

/// 单个 SSE 事件 → 增量集合。
pub(crate) fn parse_event(ev: &SseEvent) -> Result<ChunkOutcome, LlmError> {
    let chunk: WireChunk = serde_json::from_str(&ev.data).map_err(|e| {
        LlmError::decode(format!(
            "SSE JSON 解析失败: {e}: {}",
            truncate(&ev.data, 200)
        ))
    })?;
    Ok(chunk.into_outcome())
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

fn remove_param(obj: &mut serde_json::Map<String, serde_json::Value>, p: Param) {
    match p {
        Param::Temperature => {
            obj.remove("temperature");
        }
        Param::TopP => {
            obj.remove("top_p");
        }
        Param::PresencePenalty => {
            obj.remove("presence_penalty");
        }
        Param::FrequencyPenalty => {
            obj.remove("frequency_penalty");
        }
        Param::MaxTokens => {
            obj.remove("max_tokens");
        }
    }
}

fn clamp_max_tokens(obj: &mut serde_json::Map<String, serde_json::Value>, spec: &ModelSpec) {
    let current = obj.get("max_tokens").and_then(|v| v.as_u64());
    match current {
        Some(n) if n > spec.max_output_tokens as u64 => {
            obj.insert("max_tokens".into(), json!(spec.max_output_tokens));
        }
        Some(_) => {}
        None => {
            if spec.default_max_output > 0 {
                obj.insert("max_tokens".into(), json!(spec.default_max_output));
            }
        }
    }
}

fn new_stream_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("s_{ts}_{n}")
}

/// 一个 SSE chunk 解析后的产物。
#[derive(Debug, Default)]
pub(crate) struct ChunkOutcome {
    pub deltas: Vec<ChatDelta>,
    pub finish_reason: Option<FinishReason>,
    pub usage: Option<Usage>,
}

// ---------------------------------------------------------------------------
// 线上（wire）结构：只在这里出现厂商字段名
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[allow(dead_code)] // 保留完整协议字段，便于排障与后续扩展
pub(crate) struct WireChunk {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub choices: Vec<WireChoice>,
    #[serde(default)]
    pub usage: Option<WireUsage>,
}

#[derive(Debug, Default, Deserialize)]
#[allow(dead_code)] // 保留完整协议字段，便于排障与后续扩展
pub(crate) struct WireChoice {
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub delta: WireDelta,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[allow(dead_code)] // 保留完整协议字段，便于排障与后续扩展
pub(crate) struct WireDelta {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub reasoning_content: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<WireToolCall>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct WireToolCall {
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub function: Option<WireFunction>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct WireFunction {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arguments: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[allow(dead_code)] // 保留完整协议字段，便于排障与后续扩展
pub(crate) struct WireUsage {
    #[serde(default)]
    pub prompt_tokens: u32,
    #[serde(default)]
    pub completion_tokens: u32,
    #[serde(default)]
    pub total_tokens: u32,
    /// DeepSeek 风格
    #[serde(default)]
    pub prompt_cache_hit_tokens: Option<u32>,
    /// OpenAI 风格
    #[serde(default)]
    pub prompt_tokens_details: Option<PromptTokensDetails>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct PromptTokensDetails {
    #[serde(default)]
    pub cached_tokens: Option<u32>,
}

impl WireUsage {
    fn cached_tokens(&self) -> u32 {
        self.prompt_cache_hit_tokens
            .or_else(|| {
                self.prompt_tokens_details
                    .as_ref()
                    .and_then(|d| d.cached_tokens)
            })
            .unwrap_or(0)
    }

    fn to_usage(&self) -> Usage {
        Usage {
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            cached_tokens: self.cached_tokens(),
        }
    }
}

impl WireChunk {
    fn into_outcome(self) -> ChunkOutcome {
        let mut out = ChunkOutcome::default();
        for choice in self.choices {
            if let Some(content) = choice.delta.content {
                if !content.is_empty() {
                    out.deltas.push(ChatDelta::Text { text: content });
                }
            }
            if let Some(reasoning) = choice.delta.reasoning_content {
                if !reasoning.is_empty() {
                    out.deltas.push(ChatDelta::Reasoning { text: reasoning });
                }
            }
            for tc in choice.delta.tool_calls {
                let (name, args) = match tc.function {
                    Some(f) => (f.name, f.arguments.unwrap_or_default()),
                    None => (None, String::new()),
                };
                out.deltas.push(ChatDelta::ToolCall {
                    index: tc.index.unwrap_or(0),
                    id: tc.id,
                    name,
                    args_delta: args,
                });
            }
            if let Some(raw) = choice.finish_reason {
                out.finish_reason = Some(FinishReason::from_wire(Some(&raw)));
            }
        }
        out.usage = self.usage.as_ref().map(WireUsage::to_usage);
        out
    }
}

#[derive(Debug, Default, Deserialize)]
struct WireCompletion {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<WireCompletionChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Default, Deserialize)]
struct WireCompletionChoice {
    #[serde(default)]
    message: WireCompletionMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireCompletionMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<WireToolCall>,
}

impl WireCompletion {
    fn into_response(self, fallback_model: &str) -> Result<ChatResponse, LlmError> {
        let choice = self
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| LlmError::decode("响应中没有 choices"))?;
        let tool_calls: Vec<ToolCall> = choice
            .message
            .tool_calls
            .into_iter()
            .map(|tc| ToolCall {
                id: tc.id.unwrap_or_default(),
                kind: "function".into(),
                function: crate::types::FunctionCall {
                    name: tc
                        .function
                        .as_ref()
                        .and_then(|f| f.name.clone())
                        .unwrap_or_default(),
                    arguments: tc.function.and_then(|f| f.arguments).unwrap_or_default(),
                },
            })
            .collect();

        Ok(ChatResponse {
            message: Message {
                role: Role::Assistant,
                content: choice.message.content,
                reasoning_content: choice.message.reasoning_content,
                tool_calls: if tool_calls.is_empty() {
                    None
                } else {
                    Some(tool_calls)
                },
                tool_call_id: None,
                name: None,
            },
            finish_reason: FinishReason::from_wire(choice.finish_reason.as_deref()),
            usage: self
                .usage
                .as_ref()
                .map(WireUsage::to_usage)
                .unwrap_or_default(),
            model: self.model.unwrap_or_else(|| fallback_model.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::LlmErrorKind;
    use crate::secret::StaticSecret;

    fn provider(kind: ProviderKind) -> OpenAiCompatProvider {
        OpenAiCompatProvider::new(OpenAiCompatConfig::new(
            "test",
            kind,
            "https://api.deepseek.com/v1",
            Arc::new(StaticSecret("sk-test".into())),
        ))
    }

    fn base_req(model: &str) -> ChatRequest {
        ChatRequest::new(model, vec![Message::user("hi")]).streaming()
    }

    #[test]
    fn request_uses_v1_prefix_and_completions_path() {
        let p = provider(ProviderKind::DeepSeek);
        assert_eq!(
            p.endpoint(p.profile("deepseek-chat").path_prefix),
            "https://api.deepseek.com/v1/chat/completions"
        );
    }

    #[test]
    fn builds_stream_body_with_usage() {
        let p = provider(ProviderKind::DeepSeek);
        let body = p.build_body(&base_req("deepseek-chat")).unwrap();
        assert_eq!(body["model"], "deepseek-chat");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["max_tokens"], 4096);
    }

    #[test]
    fn reasoner_body_strips_sampling_and_sets_reasoning_safe() {
        let p = provider(ProviderKind::DeepSeek);
        let mut req = base_req("deepseek-reasoner");
        req.temperature = Some(0.9);
        req.top_p = Some(0.95);
        req.presence_penalty = Some(0.1);
        req.frequency_penalty = Some(0.1);
        let body = p.build_body(&req).unwrap();
        assert!(body.get("temperature").is_none());
        assert!(body.get("top_p").is_none());
        assert!(body.get("presence_penalty").is_none());
        assert!(body.get("frequency_penalty").is_none());
        assert_eq!(body["max_tokens"], 8192);
    }

    #[test]
    fn strips_reasoning_content_from_history_but_keeps_content() {
        let p = provider(ProviderKind::DeepSeek);
        let mut assistant = Message::assistant("可见回复");
        assistant.reasoning_content = Some("内部推理".into());
        let req = ChatRequest::new(
            "deepseek-reasoner",
            vec![Message::user("q"), assistant, Message::user("q2")],
        )
        .streaming();
        let body = p.build_body(&req).unwrap();
        let msgs = body["messages"].as_array().unwrap();
        assert!(msgs[1].get("reasoning_content").is_none());
        assert_eq!(msgs[1]["content"], "可见回复");
    }

    #[test]
    fn unknown_model_drops_tools_and_stream_usage() {
        let p = provider(ProviderKind::Custom);
        let mut req = base_req("some-new-model");
        req.tools = Some(vec![crate::types::ToolSpec {
            kind: "function".into(),
            function: json!({"name": "f"}),
        }]);
        let body = p.build_body(&req).unwrap();
        assert!(body.get("tools").is_none());
        assert!(body.get("stream_options").is_none());
    }

    #[test]
    fn clamps_max_tokens_to_model_limit() {
        let p = provider(ProviderKind::DeepSeek);
        let mut req = base_req("deepseek-chat");
        req.max_tokens = Some(999_999);
        let body = p.build_body(&req).unwrap();
        assert_eq!(body["max_tokens"], 8192);
    }

    #[test]
    fn parses_text_and_reasoning_delta() {
        let ev = crate::sse::SseEvent {
            event: None,
            data: json!({
                "id": "1",
                "model": "deepseek-reasoner",
                "choices": [{
                    "index": 0,
                    "delta": {"content": "你", "reasoning_content": "想"},
                    "finish_reason": serde_json::Value::Null
                }]
            })
            .to_string(),
        };
        let out = parse_event(&ev).unwrap();
        assert!(out.deltas.contains(&ChatDelta::Text { text: "你".into() }));
        assert!(out
            .deltas
            .contains(&ChatDelta::Reasoning { text: "想".into() }));
        assert!(out.finish_reason.is_none());
    }

    #[test]
    fn parses_usage_with_deepseek_cache_fields() {
        let ev = crate::sse::SseEvent {
            event: None,
            data: json!({
                "choices": [],
                "usage": {
                    "prompt_tokens": 100,
                    "completion_tokens": 20,
                    "total_tokens": 120,
                    "prompt_cache_hit_tokens": 64,
                    "prompt_cache_miss_tokens": 36
                }
            })
            .to_string(),
        };
        let out = parse_event(&ev).unwrap();
        let u = out.usage.unwrap();
        assert_eq!(u.prompt_tokens, 100);
        assert_eq!(u.cached_tokens, 64);
    }

    #[test]
    fn parses_usage_with_openai_cached_tokens() {
        let ev = crate::sse::SseEvent {
            event: None,
            data: json!({
                "choices": [],
                "usage": {
                    "prompt_tokens": 100,
                    "completion_tokens": 20,
                    "prompt_tokens_details": {"cached_tokens": 40}
                }
            })
            .to_string(),
        };
        assert_eq!(parse_event(&ev).unwrap().usage.unwrap().cached_tokens, 40);
    }

    #[test]
    fn captures_finish_reason() {
        let ev = crate::sse::SseEvent {
            event: None,
            data: json!({"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}).to_string(),
        };
        assert_eq!(
            parse_event(&ev).unwrap().finish_reason,
            Some(FinishReason::Length)
        );
    }

    #[test]
    fn malformed_json_becomes_decode_error() {
        let ev = crate::sse::SseEvent {
            event: None,
            data: "{not json".into(),
        };
        let err = parse_event(&ev).unwrap_err();
        assert_eq!(err.kind, LlmErrorKind::Decode);
    }

    #[test]
    fn non_stream_completion_is_parsed() {
        let json_body = json!({
            "model": "deepseek-chat",
            "choices": [{
                "message": {"role": "assistant", "content": "你好"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2}
        });
        let parsed: WireCompletion = serde_json::from_value(json_body).unwrap();
        let resp = parsed.into_response("fallback").unwrap();
        assert_eq!(resp.message.content.as_deref(), Some("你好"));
        assert_eq!(resp.finish_reason, FinishReason::Stop);
        assert_eq!(resp.usage.prompt_tokens, 5);
        assert_eq!(resp.model, "deepseek-chat");
    }
}
