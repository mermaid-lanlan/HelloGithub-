//! 轻量 token 估算。
//!
//! 精确计数需要模型自带 tokenizer（DeepSeek 未公开），这里用经验系数：
//! 中文 ≈ 1 token/字，英文/符号 ≈ 0.25 token/字符。误差约 ±15%，
//! 裁剪时另留 safety margin。

/// 是否为 CJK 字符（含中文标点与全角符号）。
pub fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3000..=0x303F   // 中文标点
        | 0x3400..=0x4DBF // 扩展 A
        | 0x4E00..=0x9FFF // 基本区
        | 0xF900..=0xFAFF // 兼容区
        | 0xFF00..=0xFFEF // 全角符号
    )
}

/// 估算文本 token 数（向上取整）。
pub fn estimate_tokens(text: &str) -> u32 {
    let mut acc = 0f32;
    for ch in text.chars() {
        acc += if is_cjk(ch) { 1.0 } else { 0.25 };
    }
    acc.ceil() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_cjk() {
        assert!(is_cjk('你'));
        assert!(is_cjk('，'));
        assert!(!is_cjk('a'));
        assert!(!is_cjk(' '));
    }

    #[test]
    fn estimates_chinese_near_one_per_char() {
        assert_eq!(estimate_tokens("你好世界"), 4);
    }

    #[test]
    fn estimates_ascii_at_quarter_per_char() {
        assert_eq!(estimate_tokens("abcdefgh"), 2);
    }

    #[test]
    fn empty_is_zero() {
        assert_eq!(estimate_tokens(""), 0);
    }
}
