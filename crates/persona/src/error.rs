//! 角色卡相关错误。

use std::fmt;

#[derive(Debug)]
pub enum PersonaError {
    Json(serde_json::Error),
    Io { path: String, source: String },
    Invalid(String),
    TooLong { field: &'static str, limit: usize },
    PrefixTooLarge { tokens: u32 },
}

impl fmt::Display for PersonaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersonaError::Json(e) => write!(f, "角色卡 JSON 解析失败: {e}"),
            PersonaError::Io { path, source } => write!(f, "读取角色卡失败 {path}: {source}"),
            PersonaError::Invalid(msg) => write!(f, "角色卡不合法: {msg}"),
            PersonaError::TooLong { field, limit } => {
                write!(f, "角色卡字段 `{field}` 超过上限 {limit}")
            }
            PersonaError::PrefixTooLarge { tokens } => write!(
                f,
                "角色卡静态前缀约 {tokens} token，超过上限 {MAX}；请精简 identity / 示例对话",
                MAX = crate::card::MAX_PREFIX_TOKENS
            ),
        }
    }
}

impl std::error::Error for PersonaError {}

impl From<serde_json::Error> for PersonaError {
    fn from(e: serde_json::Error) -> Self {
        PersonaError::Json(e)
    }
}
