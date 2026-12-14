//! API Key 的共同校验规则(电脑端与 Android 端共用同一条 KEY_RULE)。
//!
//! 合法 key:去掉首尾空白后非空、长度 ≤ 512、且每个字符都是 ASCII 可见字符(0x21..=0x7E)。
//! 不允许空格、控制符、中文、全角字符等任何非 ASCII 字符。不满足即不是合法 key。

/// 最大长度(去掉首尾空白之后,按字节计;合法 key 全是 ASCII,字节数即字符数)。
pub const MAX_API_KEY_LEN: usize = 512;

/// 判断 API Key 是否合法(见模块说明)。
pub fn is_valid_api_key(key: &str) -> bool {
    let trimmed = key.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_API_KEY_LEN
        && trimmed.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_sk_keys_are_valid() {
        assert!(is_valid_api_key("sk-proj-abcdefABCDEF0123456789_-"));
        assert!(is_valid_api_key("sk-abc"));
        assert!(is_valid_api_key("  sk-abc  ")); // 首尾空白被去掉后合法
    }

    #[test]
    fn chinese_characters_are_rejected() {
        assert!(!is_valid_api_key("中文密钥"));
        assert!(!is_valid_api_key("sk-abcdef到"));
    }

    #[test]
    fn inner_whitespace_and_controls_are_rejected() {
        assert!(!is_valid_api_key("sk-abc def"));
        assert!(!is_valid_api_key("sk-abc\tdef"));
        assert!(!is_valid_api_key("sk-abc\ndef"));
        assert!(!is_valid_api_key("sk-abc\u{7f}"));
    }

    #[test]
    fn length_limit_is_512() {
        assert!(is_valid_api_key(&"a".repeat(512)));
        assert!(!is_valid_api_key(&"a".repeat(513)));
        // 首尾空白不计入长度
        assert!(is_valid_api_key(&format!("  {}  ", "a".repeat(512))));
    }

    #[test]
    fn empty_and_whitespace_only_are_rejected() {
        assert!(!is_valid_api_key(""));
        assert!(!is_valid_api_key("   "));
        assert!(!is_valid_api_key("\t\n"));
    }

    #[test]
    fn fullwidth_characters_are_rejected() {
        // 全角字母/数字/符号都不是 ASCII
        assert!(!is_valid_api_key("ｓｋ-abc"));
        assert!(!is_valid_api_key("sk－abc"));
        assert!(!is_valid_api_key("sk-abc！"));
    }
}
