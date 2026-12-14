//! Searcher query decomposition with the upstream bilingual prompt templates.
use serde_json::Value;
pub fn expand(
    query: &str,
    mode: &str,
    context: &str,
    split_num: usize,
    generate: impl FnOnce(&str) -> Result<String, String>,
) -> Vec<String> {
    let prompts: Value = serde_json::from_str(include_str!("data/memos-cot-prompts.json"))
        .expect("embedded COT templates");
    let lang = crate::memos_scene::detect_lang(query);
    let fine = mode == "fine" && !context.is_empty();
    let key = match (fine, lang) {
        (true, "zh") => "COT_PROMPT_ZH",
        (true, _) => "COT_PROMPT",
        (false, "zh") => "SIMPLE_COT_PROMPT_ZH",
        _ => "SIMPLE_COT_PROMPT",
    };
    // Preserve the original sequential template replacement behavior.
    let mut prompt = prompts[key]
        .as_str()
        .unwrap()
        .replace("${original_query}", query)
        .replace("${split_num_threshold}", &split_num.to_string());
    if fine {
        // Upstream passes ParsedTaskGoal.context (a string) to '\n'.join(context).
        let joined = context
            .chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        prompt = prompt.replace("${context}", &joined);
    }
    let parsed = (|| -> Result<Vec<String>, String> {
        let response = generate(&prompt)?;
        let start = response.find('{').ok_or("COT response has no object")?;
        let mut text = response[start..].replace("```", "").trim().to_owned();
        if !text.ends_with('}') {
            text.push('}');
        }
        let value: Value = serde_json::from_str(&text).map_err(|_| "invalid COT JSON")?;
        let complex = value.get("is_complex").ok_or("COT is_complex missing")?;
        let truthy = match complex {
            Value::Null => false,
            Value::Bool(v) => *v,
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
        };
        if !truthy {
            return Ok(vec![query.into()]);
        }
        let questions = value
            .get("sub_questions")
            .and_then(Value::as_array)
            .ok_or("COT questions must be a list")?;
        questions
            .iter()
            .take(split_num)
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "COT question must be text".into())
            })
            .collect()
    })();
    parsed.unwrap_or_else(|_| vec![query.into()])
}
