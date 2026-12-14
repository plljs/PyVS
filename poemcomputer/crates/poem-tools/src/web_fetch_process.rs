//! WebFetch prompt 加工（对齐 TS：快速模型按 `prompt` 提炼抓取内容）。

use poem_api::{ModelRequest, provider::RealModelProvider};
use poem_i18n::t;
use poem_protocol::{Message, MessageRole, SessionId};

/// WebFetch prompt 子查询所需的 provider 工厂。
pub trait WebFetchPromptRuntime: Send + Sync {
    /// 创建用于 WebFetch 提炼的 Anthropic Messages provider。
    fn create_provider(&self, model: &str) -> Result<RealModelProvider, String>;

    /// 生成提炼文本；默认走模型子查询。
    fn process_prompt(
        &self,
        session_id: &SessionId,
        model: &str,
        user_prompt: &str,
        page_markdown: &str,
        source_url: &str,
    ) -> Result<String, String>;
}

/// 基于工厂函数的默认 runtime。
#[derive(Clone)]
pub struct ConfiguredWebFetchPromptRuntime {
    factory: std::sync::Arc<dyn Fn(&str) -> Result<RealModelProvider, String> + Send + Sync>,
}

impl ConfiguredWebFetchPromptRuntime {
    /// 使用 provider 工厂创建 runtime。
    pub fn new(
        factory: impl Fn(&str) -> Result<RealModelProvider, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            factory: std::sync::Arc::new(factory),
        }
    }
}

impl WebFetchPromptRuntime for ConfiguredWebFetchPromptRuntime {
    fn create_provider(&self, model: &str) -> Result<RealModelProvider, String> {
        (self.factory)(model)
    }

    fn process_prompt(
        &self,
        session_id: &SessionId,
        model: &str,
        user_prompt: &str,
        page_markdown: &str,
        source_url: &str,
    ) -> Result<String, String> {
        default_process_prompt(
            self,
            session_id,
            model,
            user_prompt,
            page_markdown,
            source_url,
        )
    }
}

/// 测试用固定提炼结果，不调用模型 API。
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct FixedWebFetchPromptRuntime {
    /// 返回的提炼正文。
    pub text: String,
}

#[cfg(test)]
impl WebFetchPromptRuntime for FixedWebFetchPromptRuntime {
    fn create_provider(&self, _model: &str) -> Result<RealModelProvider, String> {
        Err("FixedWebFetchPromptRuntime does not use HTTP".to_string())
    }

    fn process_prompt(
        &self,
        _session_id: &SessionId,
        _model: &str,
        _user_prompt: &str,
        _page_markdown: &str,
        _source_url: &str,
    ) -> Result<String, String> {
        Ok(self.text.clone())
    }
}

/// 默认 WebFetch 提炼模型（对齐 TS 快速 Haiku 路径）。
pub fn default_web_fetch_processing_model() -> &'static str {
    "poem-default"
}

fn build_web_fetch_user_message(
    user_prompt: &str,
    page_markdown: &str,
    source_url: &str,
) -> String {
    const MAX_PAGE_BYTES: usize = 120_000;
    let page = if page_markdown.len() > MAX_PAGE_BYTES {
        let mut end = MAX_PAGE_BYTES;
        while !page_markdown.is_char_boundary(end) {
            end -= 1;
        }
        format!(
            "{}\n\n[... truncated {} bytes ...]",
            &page_markdown[..end],
            page_markdown.len() - end
        )
    } else {
        page_markdown.to_string()
    };
    format!(
        "Source URL: {source_url}\n\n\
         User instruction:\n{user_prompt}\n\n\
         Page content (markdown):\n---\n{page}\n---"
    )
}

/// 调用模型按 `prompt` 提炼页面 markdown。
pub fn request_web_fetch_processed_text(
    runtime: &dyn WebFetchPromptRuntime,
    session_id: &SessionId,
    model: &str,
    user_prompt: &str,
    page_markdown: &str,
    source_url: &str,
) -> Result<String, String> {
    runtime.process_prompt(session_id, model, user_prompt, page_markdown, source_url)
}

fn default_process_prompt(
    runtime: &dyn WebFetchPromptRuntime,
    session_id: &SessionId,
    model: &str,
    user_prompt: &str,
    page_markdown: &str,
    source_url: &str,
) -> Result<String, String> {
    if user_prompt.trim().is_empty() {
        return Err(t("webfetch.error.promptEmpty"));
    }
    if page_markdown.trim().is_empty() {
        return Err(t("webfetch.error.pageContentEmpty"));
    }
    let provider = runtime.create_provider(model)?;
    let effective_model = provider.model().to_string();
    let user_message = Message::text(
        MessageRole::User,
        build_web_fetch_user_message(user_prompt, page_markdown, source_url),
    );
    let system_prompt = crate::web_fetch_apply::web_extraction_system_prompt(&effective_model);
    let request = ModelRequest::new(session_id.clone(), effective_model, vec![user_message])
        .map_err(|e| e.to_string())?
        .with_system_prompt(system_prompt)
        .with_tools(Vec::new())
        .with_query_source("web_fetch_process")
        .with_non_interactive_session(true);
    crate::web_fetch_apply::complete_web_text(&provider, request)
        .map(|text| text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_web_process_preserves_utf8_and_reports_byte_truncation() {
        let page = format!("x{}", "\u{754c}".repeat(40_001));
        let prompt = build_web_fetch_user_message("extract", &page, "https://example.invalid");
        assert!(prompt.contains("truncated 6 bytes"));
        assert!(!prompt.contains("truncated 4 chars"));
    }

    #[test]
    fn fixed_runtime_returns_configured_text() {
        let runtime = FixedWebFetchPromptRuntime {
            text: "extracted answer".to_string(),
        };
        let session = SessionId::new("sess-1").unwrap();
        let out = request_web_fetch_processed_text(
            &runtime,
            &session,
            "poem-default",
            "What is the title?",
            "# Hello\n\nWorld",
            "https://example.com",
        )
        .unwrap();
        assert_eq!(out, "extracted answer");
    }
}
