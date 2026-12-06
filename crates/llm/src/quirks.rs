//! 厂商差异（Quirk）声明。
//!
//! 业务层禁止出现 `if model == "deepseek-reasoner"`；差异只在这里声明，
//! 由 [`crate::openai_compat`] 统一消费。

/// 服务商类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderKind {
    #[default]
    DeepSeek,
    OpenAI,
    Ollama,
    Custom,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::DeepSeek => "deepseek",
            ProviderKind::OpenAI => "openai",
            ProviderKind::Ollama => "ollama",
            ProviderKind::Custom => "custom",
        }
    }

    /// 从字符串解析，未知值视为 `Custom`。
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "deepseek" => ProviderKind::DeepSeek,
            "openai" => ProviderKind::OpenAI,
            "ollama" => ProviderKind::Ollama,
            _ => ProviderKind::Custom,
        }
    }
}

/// 鉴权方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuthStyle {
    /// `Authorization: Bearer <key>`
    #[default]
    Bearer,
    /// 不带鉴权头（本地 Ollama 等）
    None,
}

/// 可被 Quirk 剔除的请求参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    Temperature,
    TopP,
    PresencePenalty,
    FrequencyPenalty,
    MaxTokens,
}

/// 厂商差异档案。
#[derive(Debug, Clone)]
pub struct QuirkProfile {
    /// 是否支持 `stream_options.include_usage`
    pub supports_stream_usage: bool,
    /// 需要从不支持它的模型上剔除的参数
    pub strip_params: Vec<Param>,
    /// 增量里承载思维链的字段名（DeepSeek 为 `reasoning_content`）
    pub reasoning_field: Option<&'static str>,
    /// 是否允许把 `reasoning_content` 回传给下一轮（DeepSeek 必须为 false）
    pub echo_reasoning: bool,
    pub auth_style: AuthStyle,
    /// `base_url` 之后的路径前缀
    pub path_prefix: &'static str,
}

impl QuirkProfile {
    pub fn strips(&self, p: Param) -> bool {
        self.strip_params.contains(&p)
    }
}

impl Default for QuirkProfile {
    fn default() -> Self {
        Self {
            supports_stream_usage: false,
            strip_params: Vec::new(),
            reasoning_field: None,
            echo_reasoning: false,
            auth_style: AuthStyle::None,
            path_prefix: "/chat/completions",
        }
    }
}

/// 按服务商 + 模型返回差异档案。
///
/// 未知模型一律给保守默认值：不 echo 推理内容、不假设支持 stream usage。
pub fn profile_for(kind: ProviderKind, model: &str) -> QuirkProfile {
    match kind {
        ProviderKind::DeepSeek => deepseek_profile(model),
        ProviderKind::OpenAI => openai_profile(model),
        ProviderKind::Ollama => ollama_profile(),
        ProviderKind::Custom => custom_profile(),
    }
}

fn deepseek_profile(model: &str) -> QuirkProfile {
    match model {
        // 推理模型：不支持采样参数，返回 reasoning_content 且不可回传
        "deepseek-reasoner" => QuirkProfile {
            supports_stream_usage: true,
            strip_params: vec![
                Param::Temperature,
                Param::TopP,
                Param::PresencePenalty,
                Param::FrequencyPenalty,
            ],
            reasoning_field: Some("reasoning_content"),
            echo_reasoning: false,
            auth_style: AuthStyle::Bearer,
            path_prefix: "/chat/completions",
        },
        _ => QuirkProfile {
            supports_stream_usage: true,
            strip_params: Vec::new(),
            reasoning_field: None,
            echo_reasoning: false,
            auth_style: AuthStyle::Bearer,
            path_prefix: "/chat/completions",
        },
    }
}

fn openai_profile(model: &str) -> QuirkProfile {
    // o 系列（o1/o3/o4 等）不带采样参数，也不回显思维链
    let is_reasoning_family =
        model.starts_with("o1") || model.starts_with("o3") || model.starts_with("o4");
    QuirkProfile {
        supports_stream_usage: true,
        strip_params: if is_reasoning_family {
            vec![
                Param::Temperature,
                Param::TopP,
                Param::PresencePenalty,
                Param::FrequencyPenalty,
            ]
        } else {
            Vec::new()
        },
        reasoning_field: None,
        echo_reasoning: false,
        auth_style: AuthStyle::Bearer,
        path_prefix: "/chat/completions",
    }
}

fn ollama_profile() -> QuirkProfile {
    QuirkProfile {
        supports_stream_usage: false,
        strip_params: Vec::new(),
        reasoning_field: None,
        echo_reasoning: false,
        auth_style: AuthStyle::None,
        path_prefix: "/chat/completions",
    }
}

fn custom_profile() -> QuirkProfile {
    QuirkProfile {
        supports_stream_usage: true,
        strip_params: Vec::new(),
        reasoning_field: None,
        echo_reasoning: false,
        auth_style: AuthStyle::Bearer,
        path_prefix: "/chat/completions",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoner_strips_sampling_params() {
        let p = profile_for(ProviderKind::DeepSeek, "deepseek-reasoner");
        assert!(p.strips(Param::Temperature));
        assert!(p.strips(Param::TopP));
        assert!(p.strips(Param::PresencePenalty));
        assert!(p.strips(Param::FrequencyPenalty));
        assert_eq!(p.reasoning_field, Some("reasoning_content"));
        assert!(!p.echo_reasoning);
    }

    #[test]
    fn chat_model_keeps_sampling_params() {
        let p = profile_for(ProviderKind::DeepSeek, "deepseek-chat");
        assert!(!p.strips(Param::Temperature));
        assert!(p.reasoning_field.is_none());
    }

    #[test]
    fn ollama_has_no_auth_and_no_stream_usage() {
        let p = profile_for(ProviderKind::Ollama, "llama3.1");
        assert_eq!(p.auth_style, AuthStyle::None);
        assert!(!p.supports_stream_usage);
    }

    #[test]
    fn unknown_provider_kind_is_conservative() {
        let p = profile_for(ProviderKind::Custom, "whatever");
        assert!(!p.echo_reasoning);
    }
}
