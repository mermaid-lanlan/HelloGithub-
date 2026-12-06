//! 错误分类与 `user_action` 映射。
//!
//! 上游错误体为 `{"error": {"message", "type", "code", "param"}}`。
//! 前端**只按 [`UserAction`] 决定按钮**，不解析错误文案。

use crate::types::FinishReason;

/// 错误类别。覆盖 OpenAI 规范 + DeepSeek 特有状态码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmErrorKind {
    /// 401 / 403
    Auth,
    /// 429，可选携带上游建议的重试间隔
    RateLimited { retry_after_ms: Option<u64> },
    /// 402，DeepSeek 余额不足
    InsufficientBalance,
    /// 400，请求非法
    InvalidRequest { param: Option<String> },
    /// 上下文超限（400 的一个子类，需要裁剪后重试）
    ContextOverflow,
    /// 404
    ModelNotFound { model: String },
    /// 5xx
    Upstream { status: u16 },
    /// 连接失败 / 超时 / DNS
    Network,
    /// 用户主动取消
    Cancelled,
    /// 流式响应解析失败（SSE 帧或 JSON 不合法）
    Decode,
    /// 兼容层自身问题
    Quirk,
}

/// 前端应执行的下一步动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAction {
    /// 可以原样重试（网络抖动、限流、5xx）
    Retry,
    /// 需要用户去改配置（换 Key、改模型、充值）
    Reconfigure,
    /// 稍后再试（限流且带 retry-after）
    Wait,
    /// 直接终止，重试无意义（内容过滤、非法请求）
    Abort,
}

/// 统一错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmError {
    pub kind: LlmErrorKind,
    pub message: String,
    /// 上游返回的 HTTP 状态码（如有）
    pub status: Option<u16>,
}

impl LlmError {
    pub fn new(kind: LlmErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new(LlmErrorKind::Auth, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(LlmErrorKind::Network, message)
    }

    pub fn cancelled() -> Self {
        Self::new(LlmErrorKind::Cancelled, "cancelled by user")
    }

    pub fn decode(message: impl Into<String>) -> Self {
        Self::new(LlmErrorKind::Decode, message)
    }

    pub fn quirk(message: impl Into<String>) -> Self {
        Self::new(LlmErrorKind::Quirk, message)
    }

    /// 前端按钮依据。
    pub fn user_action(&self) -> UserAction {
        match &self.kind {
            LlmErrorKind::Auth | LlmErrorKind::InsufficientBalance => UserAction::Reconfigure,
            LlmErrorKind::RateLimited { retry_after_ms } => {
                if retry_after_ms.is_some() {
                    UserAction::Wait
                } else {
                    UserAction::Retry
                }
            }
            LlmErrorKind::Upstream { .. } | LlmErrorKind::Network => UserAction::Retry,
            LlmErrorKind::ContextOverflow => UserAction::Retry,
            LlmErrorKind::InvalidRequest { .. }
            | LlmErrorKind::ModelNotFound { .. }
            | LlmErrorKind::Decode
            | LlmErrorKind::Quirk => UserAction::Abort,
            LlmErrorKind::Cancelled => UserAction::Abort,
        }
    }

    /// 是否值得自动重试（仅在尚未产生内容时使用）。
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            LlmErrorKind::RateLimited { .. }
                | LlmErrorKind::Upstream { .. }
                | LlmErrorKind::Network
        )
    }

    pub fn finish_reason(&self) -> FinishReason {
        FinishReason::Unknown
    }
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for LlmError {}

/// 从 HTTP 状态码 + 响应体构造错误。
pub fn from_http(status: u16, body: &str, model: &str) -> LlmError {
    let parsed: Option<serde_json::Value> = serde_json::from_str(body).ok();
    let err = parsed.as_ref().and_then(|v| v.get("error"));
    let message = err
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or(body)
        .to_string();
    let param = err
        .and_then(|e| e.get("param"))
        .and_then(|p| p.as_str())
        .map(str::to_string);

    let kind = match status {
        401 | 403 => LlmErrorKind::Auth,
        402 => LlmErrorKind::InsufficientBalance,
        429 => LlmErrorKind::RateLimited {
            retry_after_ms: None,
        },
        404 => LlmErrorKind::ModelNotFound {
            model: model.to_string(),
        },
        400 if looks_like_context_overflow(&message) => LlmErrorKind::ContextOverflow,
        400 => LlmErrorKind::InvalidRequest { param },
        500..=599 => LlmErrorKind::Upstream { status },
        _ => LlmErrorKind::Upstream { status },
    };

    LlmError {
        kind,
        message,
        status: Some(status),
    }
}

fn looks_like_context_overflow(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("context length")
        || m.contains("context_length")
        || m.contains("maximum context")
        || m.contains("too many tokens")
        || m.contains("reduce the length")
        || m.contains("prompt is too long")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_401_to_auth_and_reconfigure() {
        let e = from_http(401, r#"{"error":{"message":"invalid api key"}}"#, "m");
        assert_eq!(e.kind, LlmErrorKind::Auth);
        assert_eq!(e.user_action(), UserAction::Reconfigure);
        assert_eq!(e.message, "invalid api key");
    }

    #[test]
    fn maps_402_to_balance() {
        let e = from_http(402, r#"{"error":{"message":"Insufficient Balance"}}"#, "m");
        assert_eq!(e.kind, LlmErrorKind::InsufficientBalance);
        assert_eq!(e.user_action(), UserAction::Reconfigure);
    }

    #[test]
    fn maps_429_to_rate_limited() {
        let e = from_http(429, "{}", "m");
        assert!(matches!(e.kind, LlmErrorKind::RateLimited { .. }));
        assert_eq!(e.user_action(), UserAction::Retry);
        assert!(e.is_retryable());
    }

    #[test]
    fn maps_400_context_overflow() {
        let body = r#"{"error":{"message":"This model's maximum context length is 65536 tokens"}}"#;
        let e = from_http(400, body, "m");
        assert_eq!(e.kind, LlmErrorKind::ContextOverflow);
    }

    #[test]
    fn maps_400_invalid_request_with_param() {
        let body = r#"{"error":{"message":"bad param","param":"temperature"}}"#;
        let e = from_http(400, body, "m");
        assert_eq!(
            e.kind,
            LlmErrorKind::InvalidRequest {
                param: Some("temperature".into())
            }
        );
        assert_eq!(e.user_action(), UserAction::Abort);
    }

    #[test]
    fn maps_404_to_model_not_found() {
        let e = from_http(
            404,
            r#"{"error":{"message":"model not exist"}}"#,
            "deepseek-x",
        );
        assert_eq!(
            e.kind,
            LlmErrorKind::ModelNotFound {
                model: "deepseek-x".into()
            }
        );
    }

    #[test]
    fn maps_5xx_to_retryable_upstream() {
        let e = from_http(503, "service unavailable", "m");
        assert_eq!(e.kind, LlmErrorKind::Upstream { status: 503 });
        assert!(e.is_retryable());
        assert_eq!(e.user_action(), UserAction::Retry);
    }

    #[test]
    fn non_json_body_falls_back_to_raw_text() {
        let e = from_http(500, "oops", "m");
        assert_eq!(e.message, "oops");
    }
}
