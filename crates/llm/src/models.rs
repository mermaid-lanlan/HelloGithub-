//! 模型能力注册表。
//!
//! **能力值只有两个来源**：官方文档快照、远端 `/models` 探测。冲突时以本地
//! 声明为准并告警。上层逻辑只能查询 [`ModelSpec`]，不得硬编码模型名。

/// 单个模型的能力声明。
#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    /// 上下文窗口（输入 + 输出总预算）
    pub context_window: u32,
    /// 单次输出上限
    pub max_output_tokens: u32,
    /// 未显式指定时使用的输出上限
    pub default_max_output: u32,
    pub supports_tools: bool,
    pub supports_json_mode: bool,
    /// 是否接受 temperature / top_p 等采样参数
    pub supports_temperature: bool,
    /// 是否支持 `stream_options.include_usage`
    pub supports_stream_usage: bool,
    /// 是否返回思维链（`reasoning_content`）
    pub returns_reasoning: bool,
    /// 价格：美元 / 百万 token
    pub price_in_per_million: f64,
    pub price_out_per_million: f64,
    /// 命中上下文缓存的输入单价
    pub cache_hit_price_per_million: f64,
}

/// 已知模型表。
///
/// 快照日期：2026-12。**价格与上限会变**，落地时以官方文档为准，
/// 并允许设置页覆盖（发布前重新核对）。
pub const MODEL_SPECS: &[ModelSpec] = &[
    ModelSpec {
        id: "deepseek-chat",
        display_name: "DeepSeek Chat",
        context_window: 65_536,
        max_output_tokens: 8_192,
        default_max_output: 4_096,
        supports_tools: true,
        supports_json_mode: true,
        supports_temperature: true,
        supports_stream_usage: true,
        returns_reasoning: false,
        price_in_per_million: 0.27,
        price_out_per_million: 1.10,
        cache_hit_price_per_million: 0.07,
    },
    ModelSpec {
        id: "deepseek-reasoner",
        display_name: "DeepSeek Reasoner",
        context_window: 65_536,
        max_output_tokens: 65_536,
        default_max_output: 8_192,
        // 推理模型不支持工具调用与采样参数
        supports_tools: false,
        supports_json_mode: false,
        supports_temperature: false,
        supports_stream_usage: true,
        returns_reasoning: true,
        price_in_per_million: 0.55,
        price_out_per_million: 2.19,
        cache_hit_price_per_million: 0.14,
    },
    ModelSpec {
        id: "gpt-4o",
        display_name: "GPT-4o",
        context_window: 128_000,
        max_output_tokens: 16_384,
        default_max_output: 4_096,
        supports_tools: true,
        supports_json_mode: true,
        supports_temperature: true,
        supports_stream_usage: true,
        returns_reasoning: false,
        price_in_per_million: 2.50,
        price_out_per_million: 10.00,
        cache_hit_price_per_million: 1.25,
    },
];

/// 按模型 id 查询。找不到返回 `None`。
pub fn lookup_model(model: &str) -> Option<&'static ModelSpec> {
    MODEL_SPECS.iter().find(|m| m.id == model)
}

/// 保守默认值：未知模型按「最小能力假设」处理，宁可不传参数也不要 400。
pub fn unknown_model_spec() -> ModelSpec {
    ModelSpec {
        id: "unknown",
        display_name: "Unknown Model",
        context_window: 32_768,
        max_output_tokens: 4_096,
        default_max_output: 2_048,
        supports_tools: false,
        supports_json_mode: false,
        supports_temperature: true,
        supports_stream_usage: false,
        returns_reasoning: false,
        price_in_per_million: 0.0,
        price_out_per_million: 0.0,
        cache_hit_price_per_million: 0.0,
    }
}

impl ModelSpec {
    /// 估算一次请求成本（美元）。`cached_tokens` 按缓存单价计。
    pub fn estimate_cost(
        &self,
        prompt_tokens: u32,
        cached_tokens: u32,
        completion_tokens: u32,
    ) -> f64 {
        let uncached = prompt_tokens.saturating_sub(cached_tokens) as f64;
        let cached = cached_tokens as f64;
        (uncached * self.price_in_per_million
            + cached * self.cache_hit_price_per_million
            + completion_tokens as f64 * self.price_out_per_million)
            / 1_000_000.0
    }
}

/// 查询模型；未知模型返回保守默认值。
pub fn spec_or_default(model: &str) -> ModelSpec {
    lookup_model(model)
        .copied()
        .unwrap_or_else(unknown_model_spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_known_models() {
        assert_eq!(lookup_model("deepseek-chat").unwrap().id, "deepseek-chat");
        assert!(lookup_model("deepseek-reasoner").unwrap().returns_reasoning);
        assert!(lookup_model("nope").is_none());
    }

    #[test]
    fn unknown_model_is_conservative() {
        let s = spec_or_default("some-new-model");
        assert!(!s.supports_tools);
        assert!(!s.supports_stream_usage);
        assert_eq!(s.id, "unknown");
    }

    #[test]
    fn cost_estimate_accounts_for_cache() {
        let s = lookup_model("deepseek-chat").unwrap();
        let all_cached = s.estimate_cost(1_000_000, 1_000_000, 0);
        let none_cached = s.estimate_cost(1_000_000, 0, 0);
        assert!(all_cached < none_cached);
        assert!((none_cached - 0.27).abs() < 1e-9);
    }

    #[test]
    fn reasoner_declares_no_temperature_support() {
        let s = lookup_model("deepseek-reasoner").unwrap();
        assert!(!s.supports_temperature);
        assert!(!s.supports_tools);
    }
}
