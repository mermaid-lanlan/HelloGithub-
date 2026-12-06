//! 角色卡模型。
//!
//! 字段对齐角色卡社区常见格式，便于导入导出；所有可选字段都有默认值，
//! 因此用户手写一份只含 `id / name / persona.identity` 的卡片也能跑。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::PersonaError;

/// 一份完整的角色卡。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Persona {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagline: Option<String>,
    pub persona: PersonaProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting: Option<String>,
    #[serde(default)]
    pub example_dialogue: Vec<ExampleTurn>,
    #[serde(default)]
    pub emotion_baseline: EmotionBaseline,
    #[serde(default)]
    pub model_overrides: ModelOverrides,
    /// 场景常量（S4）：例如称呼习惯、季节、共同经历。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    /// 心情预设：演示用，一键往 S7 注入一段运行时状态。
    #[serde(default)]
    pub mood_presets: Vec<MoodPreset>,
}

fn default_schema_version() -> u32 {
    1
}

/// 人设主体。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PersonaProfile {
    /// 一句话身份，必填
    pub identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default)]
    pub traits: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech_style: Option<String>,
    #[serde(default)]
    pub values: Vec<String>,
    /// 角色自带红线；与全局红线取交集（全局永远生效）
    #[serde(default)]
    pub boundaries: Vec<String>,
}

/// 示例对话（few-shot，S3）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExampleTurn {
    pub user: String,
    pub assistant: String,
}

/// 心情预设：把「撒娇 / 吃醋 / 闹别扭」这类状态做成可一键注入的片段。
///
/// 注意：它**只影响 S7**（每轮变化的尾部），不会污染 S1~S4 缓存前缀。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MoodPreset {
    pub id: String,
    pub label: String,
    /// 注入到本轮 user 消息尾部的描述
    pub note: String,
}

impl MoodPreset {
    /// 拼进 S7 的文本。
    pub fn injection(&self) -> String {
        format!("{}——{}", self.label, self.note)
    }
}

/// 情绪基线（M3 里程碑给动画用，本期只解析不消费）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct EmotionBaseline {
    pub joy: f32,
    pub energy: f32,
    pub affinity: f32,
}

impl Default for EmotionBaseline {
    fn default() -> Self {
        Self {
            joy: 0.5,
            energy: 0.5,
            affinity: 0.3,
        }
    }
}

/// 角色级模型参数覆盖。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct ModelOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
}

impl Persona {
    pub fn from_json(text: &str) -> Result<Self, PersonaError> {
        let p: Persona = serde_json::from_str(text)?;
        p.validate()?;
        Ok(p)
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, PersonaError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| PersonaError::Io {
            path: path.display().to_string(),
            source: e.to_string(),
        })?;
        Self::from_json(&text)
    }

    /// 结构校验 + 长度约束。
    ///
    /// 角色卡是用户可编辑的，因此必须挡在最前面：过长的角色卡会吃掉
    /// 上下文预算，让回复被截断。
    pub fn validate(&self) -> Result<(), PersonaError> {
        if self.id.trim().is_empty() {
            return Err(PersonaError::Invalid("id 不能为空".into()));
        }
        if self.name.trim().is_empty() {
            return Err(PersonaError::Invalid("name 不能为空".into()));
        }
        if self.name.chars().count() > MAX_NAME_CHARS {
            return Err(PersonaError::TooLong {
                field: "name",
                limit: MAX_NAME_CHARS,
            });
        }
        if self.persona.identity.trim().is_empty() {
            return Err(PersonaError::Invalid(
                "persona.identity 不能为空（至少要说明这个角色是谁）".into(),
            ));
        }
        if self.example_dialogue.len() > MAX_EXAMPLE_TURNS {
            return Err(PersonaError::TooLong {
                field: "example_dialogue",
                limit: MAX_EXAMPLE_TURNS,
            });
        }
        if self.mood_presets.len() > MAX_MOOD_PRESETS {
            return Err(PersonaError::TooLong {
                field: "mood_presets",
                limit: MAX_MOOD_PRESETS,
            });
        }
        for m in &self.mood_presets {
            if m.id.trim().is_empty() || m.label.trim().is_empty() || m.note.trim().is_empty() {
                return Err(PersonaError::Invalid(format!(
                    "mood_presets 里的条目必须填全 id / label / note：{:?}",
                    m.id
                )));
            }
        }
        if self
            .mood_presets
            .iter()
            .map(|m| &m.id)
            .collect::<std::collections::HashSet<_>>()
            .len()
            != self.mood_presets.len()
        {
            return Err(PersonaError::Invalid("mood_presets 里 id 重复".into()));
        }
        let prefix = crate::assembly::static_prefix(self);
        let tokens = crate::estimate::estimate_tokens(&prefix);
        if tokens > MAX_PREFIX_TOKENS {
            return Err(PersonaError::PrefixTooLarge { tokens });
        }
        Ok(())
    }

    pub fn display_name(&self) -> String {
        match &self.tagline {
            Some(t) if !t.is_empty() => format!("{}（{}）", self.name, t),
            _ => self.name.clone(),
        }
    }
}

pub const MAX_NAME_CHARS: usize = 40;
pub const MAX_EXAMPLE_TURNS: usize = 5;
pub const MAX_MOOD_PRESETS: usize = 8;
/// 角色卡静态前缀的 token 上限：超过它会明显挤压对话历史预算。
pub const MAX_PREFIX_TOKENS: u32 = 2400;

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> Persona {
        Persona {
            schema_version: 1,
            id: "t".into(),
            name: "测试".into(),
            avatar: None,
            tagline: None,
            persona: PersonaProfile {
                identity: "一个测试角色".into(),
                ..Default::default()
            },
            greeting: None,
            example_dialogue: vec![],
            emotion_baseline: EmotionBaseline::default(),
            model_overrides: ModelOverrides::default(),
            scenario: None,
            mood_presets: vec![],
        }
    }

    #[test]
    fn minimal_card_passes_validation() {
        assert!(minimal().validate().is_ok());
    }

    #[test]
    fn rejects_blank_identity() {
        let mut p = minimal();
        p.persona.identity = "  ".into();
        assert!(matches!(p.validate(), Err(PersonaError::Invalid(_))));
    }

    #[test]
    fn rejects_too_many_examples() {
        let mut p = minimal();
        p.example_dialogue = (0..6)
            .map(|_| ExampleTurn {
                user: "u".into(),
                assistant: "a".into(),
            })
            .collect();
        assert!(matches!(
            p.validate(),
            Err(PersonaError::TooLong {
                field: "example_dialogue",
                ..
            })
        ));
    }

    #[test]
    fn rejects_oversized_prefix() {
        let mut p = minimal();
        p.persona.identity = "很长的身份".repeat(600);
        assert!(matches!(
            p.validate(),
            Err(PersonaError::PrefixTooLarge { .. })
        ));
    }

    #[test]
    fn parses_minimal_json_with_defaults() {
        let json = r#"{"id":"a","name":"A","persona":{"identity":"x"}}"#;
        let p = Persona::from_json(json).unwrap();
        assert_eq!(p.schema_version, 1);
        assert!(p.example_dialogue.is_empty());
        assert_eq!(p.emotion_baseline.joy, 0.5);
    }

    #[test]
    fn rejects_incomplete_mood_preset() {
        let mut p = minimal();
        p.mood_presets = vec![MoodPreset {
            id: "sweet".into(),
            label: "撒娇".into(),
            note: "   ".into(),
        }];
        assert!(matches!(p.validate(), Err(PersonaError::Invalid(_))));
    }

    #[test]
    fn rejects_duplicate_mood_ids() {
        let mut p = minimal();
        let m = MoodPreset {
            id: "x".into(),
            label: "甲".into(),
            note: "状态甲".into(),
        };
        p.mood_presets = vec![m.clone(), m];
        assert!(matches!(p.validate(), Err(PersonaError::Invalid(_))));
    }

    #[test]
    fn mood_injection_text_carries_label_and_note() {
        let m = MoodPreset {
            id: "jealous".into(),
            label: "吃醋".into(),
            note: "嘴上说不在意".into(),
        };
        let text = m.injection();
        assert!(text.contains("吃醋"));
        assert!(text.contains("嘴上说不在意"));
    }

    #[test]
    fn json_roundtrip_preserves_card() {
        let p = minimal();
        let text = serde_json::to_string(&p).unwrap();
        assert_eq!(Persona::from_json(&text).unwrap(), p);
    }
}
