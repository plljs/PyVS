//! 伙伴 prompt 注入所需的纯数据逻辑。

use crate::companion::Companion;

/// 注入给对话上下文的 companion intro attachment。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionIntroAttachment {
    pub name: String,
    pub species: String,
}

impl CompanionIntroAttachment {
    pub fn new(name: impl Into<String>, species: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            species: species.into(),
        }
    }
}

/// 构造 companion intro 文本。调用方负责本地化标题文案。
pub fn companion_intro_text(title: &str, intro: &str, addressing: &str) -> String {
    format!("# {title}\n\n{intro}\n\n{addressing}")
}

/// 生成 intro attachment；已静音、没有 companion、或同名 companion 已声明时返回空。
pub fn companion_intro_attachment(
    companion: Option<&Companion>,
    muted: bool,
    existing: &[CompanionIntroAttachment],
) -> Vec<CompanionIntroAttachment> {
    if muted {
        return Vec::new();
    }
    let Some(companion) = companion else {
        return Vec::new();
    };
    if existing
        .iter()
        .any(|attachment| attachment.name == companion.soul.name)
    {
        return Vec::new();
    }
    vec![CompanionIntroAttachment::new(
        companion.soul.name.clone(),
        companion.bones.species.name(),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::get_companion;

    #[test]
    fn companion_intro_text_matches_markdown_shape() {
        let text = companion_intro_text(
            "Companion",
            "Mochi the duck is here.",
            "Address Mochi naturally.",
        );
        assert_eq!(
            text,
            "# Companion\n\nMochi the duck is here.\n\nAddress Mochi naturally."
        );
    }

    #[test]
    fn intro_attachment_generated_once() {
        let companion = get_companion("user-1", "Mochi", "curious");
        let first = companion_intro_attachment(Some(&companion), false, &[]);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].name, "Mochi");
        assert_eq!(first[0].species, companion.bones.species.name());

        let second = companion_intro_attachment(Some(&companion), false, &first);
        assert!(second.is_empty());
    }

    #[test]
    fn intro_attachment_respects_muted_or_missing_companion() {
        let companion = get_companion("user-1", "Mochi", "curious");
        assert!(companion_intro_attachment(Some(&companion), true, &[]).is_empty());
        assert!(companion_intro_attachment(None, false, &[]).is_empty());
    }
}
