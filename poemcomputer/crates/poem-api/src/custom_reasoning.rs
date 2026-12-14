//! Explicit opt-in reasoning control. None preserves every legacy request path.
use crate::ApiError;
pub const LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
pub fn validate_level(level: &str) -> Result<(), ApiError> {
    if LEVELS.contains(&level) {
        Ok(())
    } else {
        Err(ApiError::InvalidRequest {
            reason: format!("Unsupported custom reasoning effort: {level}"),
        })
    }
}
/// Known restrictions are conservative; compatible gateways validate unknown IDs.
pub fn supported_levels(model: &str) -> &'static [&'static str] {
    let model = model.to_ascii_lowercase();
    if model.contains("fable")
        || model.starts_with("gpt-4")
        || model.contains("o1-mini")
        || model.contains("haiku")
    {
        return &[];
    }
    if model.contains("claude") {
        if model.contains("-5") {
            return LEVELS;
        }
        if model.contains("opus-4-6") || model.contains("opus-4.6") {
            return &["low", "medium", "high", "max"];
        }
        if model.contains("opus-4-5")
            || model.contains("sonnet-4-6")
            || model.contains("sonnet-4.6")
        {
            return &["low", "medium", "high"];
        }
        return &[];
    }
    if model.starts_with("gpt-6") || model.starts_with("gpt-5.6") {
        return LEVELS;
    }
    if model.starts_with("gpt-5.2")
        || model.starts_with("gpt-5.3")
        || model.starts_with("gpt-5.4")
        || model.starts_with("gpt-5.5")
    {
        return &["low", "medium", "high", "xhigh"];
    }
    if model.starts_with("gpt-5")
        || model.starts_with("o1")
        || model.starts_with("o3")
        || model.starts_with("o4")
    {
        return &["low", "medium", "high"];
    }
    LEVELS
}
pub fn validate_model_level(model: &str, level: &str) -> Result<(), ApiError> {
    validate_level(level)?;
    if supported_levels(model).contains(&level) {
        Ok(())
    } else {
        Err(ApiError::InvalidRequest {
            reason: format!(
                "Model {model} does not support custom reasoning effort {level}; choose default or a supported level"
            ),
        })
    }
}
