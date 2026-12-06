//! 内置角色卡 + 加载逻辑。

use std::sync::OnceLock;

use crate::card::Persona;
use crate::error::PersonaError;

/// 内置角色卡（编译期嵌入，改 JSON 即可改角色）。
const BUILTIN_CARDS: &[(&str, &str)] = &[
    // 核心角色：噜妹（水豚噜噜的女朋友，网友二创角色）
    ("lumei", include_str!("../personas/lumei.json")),
];

fn parsed() -> &'static Vec<Persona> {
    static CACHE: OnceLock<Vec<Persona>> = OnceLock::new();
    CACHE.get_or_init(|| {
        BUILTIN_CARDS
            .iter()
            .map(|(_, json)| {
                Persona::from_json(json).unwrap_or_else(|e| panic!("内置角色卡解析失败: {e}"))
            })
            .collect()
    })
}

/// 全部内置角色卡。
pub fn builtins() -> &'static [Persona] {
    parsed().as_slice()
}

/// 内置角色卡 id 列表（顺序与 [`builtins`] 一致）。
pub fn builtin_ids() -> Vec<&'static str> {
    BUILTIN_CARDS.iter().map(|(id, _)| *id).collect()
}

/// 按 id 查内置卡片。
pub fn builtin(id: &str) -> Option<&'static Persona> {
    builtins().iter().find(|p| p.id == id)
}

/// 按「id 或文件路径」加载角色卡。
///
/// 优先匹配内置 id；否则当作文件路径读取（支持用户自带角色卡）。
pub fn load(spec: &str) -> Result<Persona, PersonaError> {
    if let Some(p) = builtin(spec) {
        return Ok(p.clone());
    }
    let path = std::path::Path::new(spec);
    if path.exists() {
        return Persona::from_file(path);
    }
    Err(PersonaError::Invalid(format!(
        "未知角色 `{spec}`，可选内置角色：{}",
        builtin_ids().join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_cards_are_valid() {
        for p in builtins() {
            p.validate()
                .unwrap_or_else(|e| panic!("{} 校验失败: {e}", p.id));
        }
    }

    #[test]
    fn builtin_ids_are_unique_and_resolvable() {
        let ids = builtin_ids();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "内置角色 id 重复");
        for id in ids {
            assert!(builtin(id).is_some(), "缺少 {id}");
        }
    }

    #[test]
    fn builtin_prefix_is_reasonably_small() {
        for p in builtins() {
            let tokens = crate::estimate::estimate_tokens(&crate::assembly::static_prefix(p));
            assert!(
                tokens < 1200,
                "{} 的前缀 {} token 偏大，会挤压对话预算",
                p.id,
                tokens
            );
        }
    }

    #[test]
    fn unknown_spec_is_an_error_with_hint() {
        let err = load("does-not-exist-xyz").unwrap_err();
        assert!(err.to_string().contains("lumei"));
    }

    #[test]
    fn lumei_is_featured_and_has_mood_presets() {
        assert_eq!(builtins()[0].id, "lumei", "演示主角色应排在第一位");
        let lumei = builtin("lumei").unwrap();
        assert!(lumei.mood_presets.len() >= 3);
        assert_eq!(lumei.mood_presets[0].id, "sweet");
        assert!(lumei.persona.speech_style.is_some());
    }

    #[test]
    fn load_prefers_builtin_id() {
        assert_eq!(load("lumei").unwrap().id, "lumei");
    }

    #[test]
    fn only_one_builtin_character() {
        assert_eq!(builtin_ids(), vec!["lumei"]);
    }
}
