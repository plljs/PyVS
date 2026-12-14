//! Upstream naive preference component configuration contracts.
use serde_json::{Value, json};
#[derive(Clone)]
pub struct NaivePreferenceComponentConfig;
pub type AdderConfigFactory = NaivePreferenceComponentConfig;
pub type ExtractorConfigFactory = NaivePreferenceComponentConfig;
pub type RetrieverConfigFactory = NaivePreferenceComponentConfig;
fn fields(value: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut fields = value
        .as_object()
        .cloned()
        .ok_or("preference config must be an object")?;
    if fields
        .remove("model_schema")
        .is_some_and(|v| !v.is_string())
    {
        return Err("preference model_schema must be a string".into());
    }
    Ok(fields)
}
impl NaivePreferenceComponentConfig {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let mut root = fields(value)?;
        if root
            .remove("backend")
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
            != Some("naive")
        {
            return Err("invalid preference component backend".into());
        }
        let config = root
            .remove("config")
            .ok_or("missing preference component config")?;
        if !root.is_empty() || !fields(&config)?.is_empty() {
            return Err("unknown preference component field".into());
        }
        Ok(Self)
    }
    pub fn to_value(&self) -> Value {
        json!({"backend":"naive","config":{}})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_preference_components_empty_config_validation() {
        let value = json!({"backend":"naive","config":{}});
        assert_eq!(AdderConfigFactory::parse(&value).unwrap().to_value(), value);
        assert!(
            ExtractorConfigFactory::parse(&json!({"backend":"naive","config":{"extra":"secret"}}))
                .is_err()
        );
        assert!(RetrieverConfigFactory::parse(&json!({"backend":"other","config":{}})).is_err());
        assert!(AdderConfigFactory::parse(&json!({"backend":"naive"})).is_err());
    }
}
