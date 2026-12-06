//! 密钥来源抽象。
//!
//! `llm` 只依赖 trait，不直接依赖系统钥匙串：这样 `llm` 可以在无 OS 依赖的
//! 环境中编译与测试。桌面端实现（macOS Keychain / Windows Credential
//! Manager / Secret Service）放在 `crates/llm-keyring` 或 Tauri 插件层。

use async_trait::async_trait;
use std::sync::Arc;

use crate::error::LlmError;

/// 提供 API Key 的来源。
#[async_trait]
pub trait SecretProvider: Send + Sync {
    async fn get(&self) -> Result<String, LlmError>;
}

/// 固定值（测试用）。
#[derive(Debug, Clone)]
pub struct StaticSecret(pub String);

#[async_trait]
impl SecretProvider for StaticSecret {
    async fn get(&self) -> Result<String, LlmError> {
        if self.0.trim().is_empty() {
            return Err(LlmError::auth("empty api key"));
        }
        Ok(self.0.clone())
    }
}

/// 从环境变量读取（CLI 用）。读取时机是每次请求，便于测试中替换。
#[derive(Debug, Clone)]
pub struct EnvSecret {
    pub var: String,
}

impl EnvSecret {
    pub fn new(var: impl Into<String>) -> Self {
        Self { var: var.into() }
    }
}

#[async_trait]
impl SecretProvider for EnvSecret {
    async fn get(&self) -> Result<String, LlmError> {
        match std::env::var(&self.var) {
            Ok(v) if !v.trim().is_empty() => Ok(v),
            Ok(_) => Err(LlmError::auth(format!("环境变量 {} 为空", self.var))),
            Err(_) => Err(LlmError::auth(format!(
                "缺少环境变量 {}，请先设置 API Key",
                self.var
            ))),
        }
    }
}

/// 组合：先尝试主来源，失败再退回备选（例如 Keychain 失败时读环境变量）。
pub struct FallbackSecret {
    pub primary: Arc<dyn SecretProvider>,
    pub fallback: Arc<dyn SecretProvider>,
}

#[async_trait]
impl SecretProvider for FallbackSecret {
    async fn get(&self) -> Result<String, LlmError> {
        match self.primary.get().await {
            Ok(v) => Ok(v),
            Err(primary_err) => self.fallback.get().await.map_err(|_| primary_err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn static_secret_rejects_empty() {
        assert!(StaticSecret(String::new()).get().await.is_err());
        assert_eq!(StaticSecret("sk-x".into()).get().await.unwrap(), "sk-x");
    }

    #[tokio::test]
    async fn env_secret_reports_missing_var() {
        let s = EnvSecret::new("LLM_TEST_DEFINITELY_MISSING_VAR");
        let err = s.get().await.unwrap_err();
        assert!(err.message.contains("LLM_TEST_DEFINITELY_MISSING_VAR"));
    }

    #[tokio::test]
    async fn fallback_uses_secondary_when_primary_fails() {
        let s = FallbackSecret {
            primary: Arc::new(StaticSecret(String::new())),
            fallback: Arc::new(StaticSecret("sk-fallback".into())),
        };
        assert_eq!(s.get().await.unwrap(), "sk-fallback");
    }
}
