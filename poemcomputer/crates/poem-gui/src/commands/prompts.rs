//! 提示词模板管理命令 - Phase 新增
//!
//! 提供提示词模板的 CRUD 和使用功能，支持快速插入预设提示词。

use crate::commands::config::{mutate_gui_items, read_gui_items};
use crate::error::GuiError;
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};

fn prompt_error(
    code: &'static str,
    message_key: &'static str,
    detail: impl Into<String>,
) -> GuiError {
    GuiError::coded(code, message_key, detail)
}

/// 提示词模板
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    pub category: String,
    pub content: String,
    pub description: String,
}

impl PromptTemplate {
    pub fn defaults() -> Vec<PromptTemplate> {
        vec![
            PromptTemplate {
                id: "code-review".to_string(),
                name: t_with_params("gui.promptTemplateNameCodeReview", &[]),
                category: t_with_params("gui.promptTemplateCategoryProgramming", &[]),
                content: t_with_params("gui.promptTemplateContentCodeReview", &[]),
                description: t_with_params("gui.promptTemplateDescCodeReview", &[]),
            },
            PromptTemplate {
                id: "explain-code".to_string(),
                name: t_with_params("gui.promptTemplateNameExplainCode", &[]),
                category: t_with_params("gui.promptTemplateCategoryProgramming", &[]),
                content: t_with_params("gui.promptTemplateContentExplainCode", &[]),
                description: t_with_params("gui.promptTemplateDescExplainCode", &[]),
            },
            PromptTemplate {
                id: "write-test".to_string(),
                name: t_with_params("gui.promptTemplateNameWriteTest", &[]),
                category: t_with_params("gui.promptTemplateCategoryProgramming", &[]),
                content: t_with_params("gui.promptTemplateContentWriteTest", &[]),
                description: t_with_params("gui.promptTemplateDescWriteTest", &[]),
            },
            PromptTemplate {
                id: "summarize".to_string(),
                name: t_with_params("gui.promptTemplateNameSummarize", &[]),
                category: t_with_params("gui.promptTemplateCategoryWriting", &[]),
                content: t_with_params("gui.promptTemplateContentSummarize", &[]),
                description: t_with_params("gui.promptTemplateDescSummarize", &[]),
            },
            PromptTemplate {
                id: "translate".to_string(),
                name: t_with_params("gui.promptTemplateNameTranslate", &[]),
                category: t_with_params("gui.promptTemplateCategoryWriting", &[]),
                content: t_with_params("gui.promptTemplateContentTranslate", &[]),
                description: t_with_params("gui.promptTemplateDescTranslate", &[]),
            },
            PromptTemplate {
                id: "brainstorm".to_string(),
                name: t_with_params("gui.promptTemplateNameBrainstorm", &[]),
                category: t_with_params("gui.promptTemplateCategoryCreative", &[]),
                content: t_with_params("gui.promptTemplateContentBrainstorm", &[]),
                description: t_with_params("gui.promptTemplateDescBrainstorm", &[]),
            },
        ]
    }
}

/// 获取提示词模板列表（从配置加载，无则返回默认）
#[tauri::command]
pub fn list_prompt_templates() -> Result<Vec<PromptTemplate>, GuiError> {
    read_gui_items("prompt_templates")
        .map_err(|error| prompt_error("gui.prompt.load_failed", "gui.prompt.loadFailed", error))
}

/// 保存提示词模板（新增或更新）
#[tauri::command]
pub fn save_prompt_template(template: PromptTemplate) -> Result<(), GuiError> {
    mutate_gui_items("prompt_templates", |items: &mut Vec<PromptTemplate>| {
        if let Some(existing) = items.iter_mut().find(|item| item.id == template.id) {
            *existing = template;
        } else {
            items.push(template);
        }
    })
    .map_err(|error| prompt_error("gui.prompt.save_failed", "gui.prompt.saveFailed", error))
}

/// 删除提示词模板
#[tauri::command]
pub fn delete_prompt_template(template_id: String) -> Result<(), GuiError> {
    mutate_gui_items("prompt_templates", |items: &mut Vec<PromptTemplate>| {
        items.retain(|item| item.id != template_id);
    })
    .map_err(|error| prompt_error("gui.prompt.delete_failed", "gui.prompt.deleteFailed", error))
}

/// 导出提示词模板为 JSON 文件
#[tauri::command]
pub fn export_prompt_templates() -> Result<String, GuiError> {
    let templates = list_prompt_templates()?;
    serde_json::to_string_pretty(&templates).map_err(|error| {
        prompt_error(
            "gui.prompt.export_failed",
            "gui.prompt.exportFailed",
            error.to_string(),
        )
    })
}

/// 导入提示词模板
#[tauri::command]
pub fn import_prompt_templates(templates_json: String) -> Result<usize, GuiError> {
    let templates: Vec<PromptTemplate> =
        serde_json::from_str(&templates_json).map_err(|error| {
            prompt_error(
                "gui.prompt.invalid_json",
                "gui.prompt.invalidJson",
                error.to_string(),
            )
        })?;

    mutate_gui_items("prompt_templates", |items: &mut Vec<PromptTemplate>| {
        let mut imported = 0;
        for template in templates {
            if !items.iter().any(|item| item.id == template.id) {
                items.push(template);
                imported += 1;
            }
        }
        imported
    })
    .map_err(|error| prompt_error("gui.prompt.import_failed", "gui.prompt.importFailed", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_prompt_templates_rejects_invalid_json() {
        let error = import_prompt_templates("{not valid json}".to_string())
            .expect_err("invalid prompt template JSON should be rejected");

        assert_eq!(error.code, "gui.prompt.invalid_json");
        assert_eq!(error.message_key, "gui.prompt.invalidJson");
        assert!(!error.detail.is_empty());
        assert!(error.params.is_empty());
    }
}
