//! Native LLM keyword and retrieval-intent monitor operations.
use crate::{SideQueryError, SideQueryProvider, memos_memory_update::RetrievalIntent};
use serde_json::Value;
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
fn prompt(name: &str) -> String {
    let templates: Value =
        serde_json::from_str(include_str!("../third_party/memos/monitor-prompts.json"))
            .expect("bundled monitor prompts");
    templates[name].as_str().expect("monitor prompt key").into()
}
fn parse(text: &str) -> Result<Value, SideQueryError> {
    let text = text.trim();
    let text = if let Some(body) = text.strip_prefix("```") {
        body.split_once('\n')
            .and_then(|(_, body)| body.strip_suffix("```"))
            .ok_or_else(|| invalid("invalid monitor response fence"))?
            .trim()
    } else {
        text
    };
    serde_json::from_str(text).map_err(|_| invalid("invalid monitor JSON response"))
}
pub fn extract_query_keywords(
    provider: &dyn SideQueryProvider,
    query: &str,
    limit: usize,
) -> Result<Vec<String>, SideQueryError> {
    if query.is_empty() || limit == 0 {
        return Err(invalid(
            "keyword extraction requires query and positive limit",
        ));
    }
    let response = provider.query(
        "",
        &prompt("QUERY_KEYWORDS_EXTRACTION_PROMPT").replace("{query}", query),
    )?;
    let value = parse(&response)?;
    let mut keywords = value
        .as_array()
        .ok_or_else(|| invalid("monitor keywords must be a list"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("monitor keyword must be string"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    keywords.truncate(limit);
    Ok(keywords)
}
pub fn detect_intent(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    working: &[String],
) -> Result<RetrievalIntent, SideQueryError> {
    // JSON lists keep data unambiguous; escaped template braces become literals.
    let template = prompt("INTENT_RECOGNIZING_PROMPT");
    let queries =
        serde_json::to_string(queries).map_err(|_| invalid("query serialization failed"))?;
    let working = serde_json::to_string(working)
        .map_err(|_| invalid("working memory serialization failed"))?;
    let template = template.replace("{{", "{").replace("}}", "}");
    let prompt = template
        .split("{q_list}")
        .map(|part| {
            part.split("{working_memory_list}")
                .collect::<Vec<_>>()
                .join(&working)
        })
        .collect::<Vec<_>>()
        .join(&queries);
    let value = parse(&provider.query("", &prompt)?)?;
    let trigger = value["trigger_retrieval"]
        .as_bool()
        .ok_or_else(|| invalid("retrieval trigger must be boolean"))?;
    let evidence = value["missing_evidences"]
        .as_array()
        .ok_or_else(|| invalid("missing evidences must be a list"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("evidence must be a string"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RetrievalIntent {
        trigger_retrieval: trigger,
        missing_evidences: evidence,
    })
}
pub fn timed_trigger(
    last: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
    interval_seconds: f64,
) -> Result<bool, String> {
    if !interval_seconds.is_finite() || interval_seconds < 0.0 {
        return Err("invalid monitor trigger interval".into());
    }
    Ok((now - last).num_milliseconds() as f64 / 1000.0 >= interval_seconds)
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Provider(&'static str);
    impl SideQueryProvider for Provider {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(!prompt.contains("{query}"));
            assert!(!prompt.contains("{q_list}"));
            Ok(self.0.into())
        }
    }
    #[test]
    fn model_monitor_parses_typed_results_and_rejects_silent_fallbacks() {
        assert_eq!(
            extract_query_keywords(&Provider("```json\n[\"tea\",\"coffee\"]\n```"), "tea?", 1)
                .unwrap(),
            vec!["tea"]
        );
        assert!(extract_query_keywords(&Provider("[42]"), "tea?", 1).is_err());
        let intent = detect_intent(
            &Provider(r#"{"trigger_retrieval":true,"missing_evidences":["tea preference"]}"#),
            &["tea?".into()],
            &[],
        )
        .unwrap();
        assert!(intent.trigger_retrieval);
        assert!(
            detect_intent(
                &Provider(r#"{"trigger_retrieval":"false","missing_evidences":[]}"#),
                &[],
                &[]
            )
            .is_err()
        );
        let last = chrono::DateTime::from_timestamp(100, 0).unwrap();
        assert!(timed_trigger(last, last + chrono::Duration::seconds(10), 10.0).unwrap());
        assert!(!timed_trigger(last, last - chrono::Duration::seconds(1), 10.0).unwrap());
        assert!(timed_trigger(last, last, f64::NAN).is_err());
    }
}
