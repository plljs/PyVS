//! 用户问答工具模块。
//!
//! 提供在Agent执行过程中向用户提问的功能，包括问题构造、选项管理和答案处理。
//!
//! 文件名称：ask_user.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// 用户问题结构体。
///
/// 封装向用户提问的所有信息，包括问题标题、问题内容、选项和预览内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserQuestion {
    /// 问题标题/标签（短文本，最多12字符）。
    pub header: String,
    /// 完整问题文本。
    pub question: String,
    /// 可用选项列表。
    pub options: Vec<QuestionOption>,
    /// 是否允许多选。
    #[serde(default)]
    pub multi_select: bool,
    /// 选项预览内容（可选）。
    #[serde(default)]
    pub previews: HashMap<String, String>,
}

impl UserQuestion {
    /// 创建单选问题。
    ///
    /// # 参数
    /// - `header`: 问题标题
    /// - `question`: 问题内容
    /// - `options`: 选项列表
    ///
    /// # 返回值
    /// 返回单选问题实例
    pub fn single(
        header: impl Into<String>,
        question: impl Into<String>,
        options: Vec<QuestionOption>,
    ) -> Self {
        Self {
            header: header.into(),
            question: question.into(),
            options,
            multi_select: false,
            previews: HashMap::new(),
        }
    }

    /// 创建多选问题。
    ///
    /// # 参数
    /// - `header`: 问题标题
    /// - `question`: 问题内容
    /// - `options`: 选项列表
    ///
    /// # 返回值
    /// 返回多选问题实例
    pub fn multi(
        header: impl Into<String>,
        question: impl Into<String>,
        options: Vec<QuestionOption>,
    ) -> Self {
        Self {
            header: header.into(),
            question: question.into(),
            options,
            multi_select: true,
            previews: HashMap::new(),
        }
    }

    /// 添加选项预览内容。
    ///
    /// # 参数
    /// - `self`: 当前问题对象
    /// - `option_label`: 选项标签
    /// - `content`: 预览内容
    ///
    /// # 返回值
    /// 返回带有预览的问题对象
    pub fn with_preview(
        mut self,
        option_label: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        self.previews.insert(option_label.into(), content.into());
        self
    }
}

/// 问题选项结构体。
///
/// 定义单个选项的标签和描述。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionOption {
    /// 选项标签（显示文本）。
    pub label: String,
    /// 选项描述（可选）。
    #[serde(default)]
    pub description: Option<String>,
}

impl QuestionOption {
    /// 创建新选项。
    ///
    /// # 参数
    /// - `label`: 选项标签
    ///
    /// # 返回值
    /// 返回选项实例
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: None,
        }
    }

    /// 添加描述。
    ///
    /// # 参数
    /// - `self`: 当前选项对象
    /// - `description`: 描述文本
    ///
    /// # 返回值
    /// 返回带有描述的选项对象
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl From<&str> for QuestionOption {
    /// 从字符串创建选项。
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl From<String> for QuestionOption {
    /// 从String创建选项。
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

/// 用户答案结构体。
///
/// 封装用户对问题的回答，包括选中的选项和自定义输入。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserAnswer {
    /// 选中的选项列表。
    pub selected: Vec<String>,
    /// 自定义输入（如果选择了"Other"）。
    #[serde(default)]
    pub custom_input: Option<String>,
    /// 每个问题的注释。
    #[serde(default)]
    pub annotations: HashMap<String, QuestionAnnotation>,
}

impl UserAnswer {
    /// 从单选创建答案。
    pub fn single(selected: impl Into<String>) -> Self {
        Self {
            selected: vec![selected.into()],
            custom_input: None,
            annotations: HashMap::new(),
        }
    }

    /// 从多选创建答案。
    pub fn multi(selected: Vec<String>) -> Self {
        Self {
            selected,
            custom_input: None,
            annotations: HashMap::new(),
        }
    }

    /// 添加自定义输入。
    pub fn with_custom_input(mut self, input: impl Into<String>) -> Self {
        self.custom_input = Some(input.into());
        self
    }

    /// 添加注释。
    pub fn with_annotation(
        mut self,
        question: impl Into<String>,
        annotation: QuestionAnnotation,
    ) -> Self {
        self.annotations.insert(question.into(), annotation);
        self
    }
}

/// 问题注释（用户对其选择的备注）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionAnnotation {
    /// 用户备注。
    #[serde(default)]
    pub notes: Option<String>,
    /// 预览内容（如果适用）。
    #[serde(default)]
    pub preview: Option<String>,
}

impl Default for QuestionAnnotation {
    fn default() -> Self {
        Self {
            notes: None,
            preview: None,
        }
    }
}

/// 问题跟踪元数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionMetadata {
    /// 来源标识符。
    #[serde(default)]
    pub source: Option<String>,
}

impl Default for QuestionMetadata {
    fn default() -> Self {
        Self { source: None }
    }
}

/// UI 问题请求。
pub struct QuestionRequest {
    /// 要问的问题（最多 4 个）。
    pub questions: Vec<UserQuestion>,
    /// 元数据。
    pub metadata: QuestionMetadata,
    /// 响应通道。
    pub response_tx: oneshot::Sender<UserAnswer>,
}

/// 问题管理器。
pub struct QuestionManager {
    /// 问题队列通道。
    question_tx: mpsc::Sender<QuestionRequest>,
    /// 问题接收器（供 UI 使用）。
    question_rx: Option<mpsc::Receiver<QuestionRequest>>,
}

impl QuestionManager {
    /// 创建新的问题管理器。
    pub fn new() -> Self {
        let (question_tx, question_rx) = mpsc::channel(10);
        Self {
            question_tx,
            question_rx: Some(question_rx),
        }
    }

    /// 获取问题接收器（供 UI 绑定）。
    pub fn take_receiver(&mut self) -> Option<mpsc::Receiver<QuestionRequest>> {
        self.question_rx.take()
    }

    /// 提问单个问题。
    pub async fn ask_single(
        &self,
        header: impl Into<String>,
        question: impl Into<String>,
        options: Vec<QuestionOption>,
    ) -> Option<UserAnswer> {
        let (response_tx, response_rx) = oneshot::channel();

        let request = QuestionRequest {
            questions: vec![UserQuestion::single(header, question, options)],
            metadata: QuestionMetadata::default(),
            response_tx,
        };

        if self.question_tx.send(request).await.is_err() {
            return None;
        }

        response_rx.await.ok()
    }

    /// 提问多个问题（最多 4 个）。
    ///
    /// 逐问发送：每个 `UserQuestion` 独立走一个 `QuestionRequest` 通道，
    /// 收集逐问回答返回 `Vec<UserAnswer>`。避免多问题共用一个 oneshot
    /// 导致"单答案包装成 vec"的损坏。
    pub async fn ask_multi(
        &self,
        questions: Vec<UserQuestion>,
        metadata: Option<QuestionMetadata>,
    ) -> Option<Vec<UserAnswer>> {
        if questions.is_empty() || questions.len() > 4 {
            return None;
        }

        let mut answers = Vec::with_capacity(questions.len());
        let meta = metadata.unwrap_or_default();

        for q in questions {
            let (response_tx, response_rx) = oneshot::channel();

            let request = QuestionRequest {
                questions: vec![q],
                metadata: meta.clone(),
                response_tx,
            };

            if self.question_tx.send(request).await.is_err() {
                // 通道断开：UI 不可用，返回已收集的逐问回答
                tracing::warn!(
                    "ask_multi: question channel disconnected after {} answers",
                    answers.len()
                );
                return Some(answers);
            }

            match response_rx.await {
                Ok(answer) => answers.push(answer),
                Err(_) => {
                    tracing::warn!("ask_multi: response channel closed for question");
                    return Some(answers);
                }
            }
        }

        Some(answers)
    }

    /// 提问是/否问题。
    pub async fn ask_yes_no(&self, question: impl Into<String>, default_yes: bool) -> Option<bool> {
        let recommended_label = if default_yes {
            "Yes (Recommended)"
        } else {
            "No (Recommended)"
        };

        let answer = self
            .ask_single(
                "Confirm",
                question,
                vec![
                    QuestionOption::new(recommended_label),
                    QuestionOption::new(if default_yes { "No" } else { "Yes" }),
                ],
            )
            .await?;

        let selected = answer.selected.first()?;
        Some(selected.starts_with("Yes"))
    }

    /// 带预览的提问（用于比较选项）。
    pub async fn ask_with_preview(
        &self,
        header: impl Into<String>,
        question: impl Into<String>,
        options: Vec<(QuestionOption, String)>, // (option, preview_content)
    ) -> Option<UserAnswer> {
        let mut q = UserQuestion::single(
            header,
            question,
            options.iter().map(|(o, _)| o.clone()).collect(),
        );

        for (option, preview) in options {
            q = q.with_preview(&option.label, preview);
        }

        let (response_tx, response_rx) = oneshot::channel();

        let request = QuestionRequest {
            questions: vec![q],
            metadata: QuestionMetadata::default(),
            response_tx,
        };

        if self.question_tx.send(request).await.is_err() {
            return None;
        }

        response_rx.await.ok()
    }
}

impl Default for QuestionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 全局问题管理器实例。
static QUESTION_MANAGER: std::sync::OnceLock<Arc<QuestionManager>> = std::sync::OnceLock::new();

/// 获取或初始化全局问题管理器。
pub fn get_question_manager() -> Arc<QuestionManager> {
    QUESTION_MANAGER
        .get_or_init(|| Arc::new(QuestionManager::new()))
        .clone()
}

/// 提问用户问题（全局函数）。
pub async fn ask_user_question(
    questions: Vec<UserQuestion>,
    metadata: Option<QuestionMetadata>,
) -> Option<Vec<UserAnswer>> {
    get_question_manager().ask_multi(questions, metadata).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_question_creation() {
        let q = UserQuestion::single(
            "Auth method",
            "Which authentication method should we use?",
            vec![
                QuestionOption::new("OAuth (Recommended)"),
                QuestionOption::new("JWT"),
                QuestionOption::new("API Key"),
            ],
        );

        assert_eq!(q.header, "Auth method");
        assert!(!q.multi_select);
        assert_eq!(q.options.len(), 3);
    }

    #[test]
    fn test_multi_select_question() {
        let q = UserQuestion::multi(
            "Features",
            "Which features do you want to enable?",
            vec![
                QuestionOption::new("Streaming"),
                QuestionOption::new("Caching"),
                QuestionOption::new("Logging"),
            ],
        );

        assert!(q.multi_select);
    }

    #[test]
    fn test_user_answer() {
        let a = UserAnswer::single("OAuth");
        assert_eq!(a.selected, vec!["OAuth"]);

        let a = UserAnswer::multi(vec!["Streaming".to_string(), "Caching".to_string()]);
        assert_eq!(a.selected.len(), 2);
    }
}
