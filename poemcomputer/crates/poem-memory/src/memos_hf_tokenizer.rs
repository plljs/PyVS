//! HF tokenizer.json execution and model-provided Jinja chat templates.
use serde_json::{Map, Value};
use std::path::Path;

pub struct ChatTokenizer {
    tokenizer: tokenizers::Tokenizer,
    template: String,
    context: Map<String, Value>,
    eos: Option<u32>,
    generation_eos: Vec<u32>,
    generation_config: Value,
    clean_up_tokenization_spaces: bool,
}
fn token_text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value.get("content").and_then(Value::as_str))
}
impl ChatTokenizer {
    /// Read only local model assets; directory authorization belongs to caller.
    pub fn load(directory: &Path) -> Result<Self, String> {
        let mut tokenizer = tokenizers::Tokenizer::from_file(directory.join("tokenizer.json"))
            .map_err(|error| error.to_string())?;
        tokenizer.with_padding(None);
        tokenizer
            .with_truncation(None)
            .map_err(|error| error.to_string())?;
        let configuration: Value = serde_json::from_reader(
            std::fs::File::open(directory.join("tokenizer_config.json"))
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let template_file = directory.join("chat_template.jinja");
        let template = if template_file.is_file() {
            std::fs::read_to_string(template_file).map_err(|error| error.to_string())?
        } else {
            let value = &configuration["chat_template"];
            value
                .as_str()
                .or_else(|| {
                    value.as_array().and_then(|templates| {
                        templates
                            .iter()
                            .find(|template| template["name"] == "default")
                            .or_else(|| (templates.len() == 1).then(|| &templates[0]))
                            .and_then(|template| template["template"].as_str())
                    })
                })
                .or_else(|| value.get("default").and_then(Value::as_str))
                .or_else(|| {
                    value
                        .as_object()
                        .filter(|templates| templates.len() == 1)
                        .and_then(|templates| templates.values().next())
                        .and_then(Value::as_str)
                })
                .ok_or("HF model has no default chat template")?
                .to_owned()
        };
        let mut context = Map::new();
        for name in [
            "bos_token",
            "eos_token",
            "unk_token",
            "sep_token",
            "pad_token",
            "cls_token",
            "mask_token",
        ] {
            if let Some(text) = token_text(&configuration[name]) {
                context.insert(name.into(), Value::String(text.into()));
            }
        }
        // Transformers supplies the complete special_tokens_map to Jinja.
        // Some model templates inspect or render the extra marker list.
        if let Some(tokens) = configuration["additional_special_tokens"].as_array() {
            let tokens = tokens
                .iter()
                .map(|token| {
                    token_text(token)
                        .map(|text| Value::String(text.to_owned()))
                        .ok_or("HF additional special token requires text content")
                })
                .collect::<Result<Vec<_>, _>>()?;
            context.insert("additional_special_tokens".into(), Value::Array(tokens));
        }
        let clean_up_tokenization_spaces = configuration
            .get("clean_up_tokenization_spaces")
            .filter(|value| !value.is_null())
            .map(|value| value.as_bool().ok_or("HF cleanup setting must be boolean"))
            .transpose()?
            .unwrap_or(false);
        let eos =
            token_text(&configuration["eos_token"]).and_then(|text| tokenizer.token_to_id(text));
        let model_config = read_optional_config(directory, "config.json")?;
        let mut generation_config = read_optional_config(directory, "generation_config.json")?
            .unwrap_or_else(|| model_config.clone().unwrap_or_default());
        // GenerationConfig is authoritative for ordinary settings. Transformers
        // fills only missing special-token IDs from the model configuration.
        if let Some(model) = model_config.as_ref() {
            for name in [
                "bos_token_id",
                "eos_token_id",
                "pad_token_id",
                "decoder_start_token_id",
            ] {
                if generation_config.get(name).is_none_or(Value::is_null) {
                    if let Some(id) = model.get(name).filter(|id| !id.is_null()) {
                        generation_config.insert(name.into(), id.clone());
                    }
                }
            }
        }
        let generation_eos = generation_config
            .get("eos_token_id")
            .filter(|id| !id.is_null())
            .map(parse_eos_ids)
            .transpose()?
            .unwrap_or_else(|| eos.into_iter().collect());
        let generation_config = Value::Object(generation_config);
        Ok(Self {
            tokenizer,
            template,
            context,
            eos,
            generation_eos,
            generation_config,
            clean_up_tokenization_spaces,
        })
    }
    pub fn encode_chat(
        &self,
        messages: &Value,
        generation_prompt: bool,
        special_tokens: bool,
    ) -> Result<Vec<u32>, String> {
        if !messages.is_array() {
            return Err("HF chat messages must be a list".into());
        }
        let mut environment = minijinja::Environment::new();
        environment.set_trim_blocks(true);
        environment.set_lstrip_blocks(true);
        environment
            .set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
        environment.add_function(
            "raise_exception",
            |message: String| -> Result<String, minijinja::Error> {
                Err(minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    message,
                ))
            },
        );
        environment
            .add_template("chat", &self.template)
            .map_err(|error| error.to_string())?;
        let mut context = self.context.clone();
        context.insert("messages".into(), messages.clone());
        context.insert(
            "add_generation_prompt".into(),
            Value::Bool(generation_prompt),
        );
        let prompt = environment
            .get_template("chat")
            .map_err(|error| error.to_string())?
            .render(context)
            .map_err(|error| error.to_string())?;
        let encoding = self
            .tokenizer
            .encode(prompt, special_tokens)
            .map_err(|error| error.to_string())?;
        Ok(encoding.get_ids().to_vec())
    }
    pub fn decode(&self, tokens: &[u32]) -> Result<String, String> {
        let text = self
            .tokenizer
            .decode(tokens, true)
            .map_err(|error| error.to_string())?;
        Ok(if self.clean_up_tokenization_spaces {
            clean_up_tokenization(&text)
        } else {
            text
        })
    }
    pub fn eos_token(&self) -> Option<u32> {
        self.eos
    }
    pub fn cleans_tokenization_spaces(&self) -> bool {
        self.clean_up_tokenization_spaces
    }
    pub fn generation_config(&self) -> Value {
        self.generation_config.clone()
    }
    pub fn is_generation_eos(&self, token: u32) -> bool {
        self.generation_eos.contains(&token)
    }
}

/// PreTrainedTokenizerBase.clean_up_tokenization's English punctuation and
/// contraction replacements, in the same order. This is deliberately not a
/// whitespace trim: templates and tokenizers may preserve meaningful spaces.
fn clean_up_tokenization(text: &str) -> String {
    let mut text = text.to_owned();
    for (from, to) in [
        (" .", "."),
        (" ?", "?"),
        (" !", "!"),
        (" ,", ","),
        (" ' ", "'"),
        (" n't", "n't"),
        (" 'm", "'m"),
        (" 's", "'s"),
        (" 've", "'ve"),
        (" 're", "'re"),
    ] {
        text = text.replace(from, to);
    }
    text
}

#[cfg(test)]
mod cleanup_tests {
    #[test]
    fn cleanup_matches_punctuation_and_contractions_without_trimming() {
        assert_eq!(
            super::clean_up_tokenization(" I 'm sure we 're ready , do n't wait . "),
            " I'm sure we're ready, don't wait. ",
        );
    }
}

fn read_optional_config(
    directory: &Path,
    filename: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let file = match std::fs::File::open(directory.join(filename)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("HF {filename}: {error}")),
    };
    let value: Value =
        serde_json::from_reader(file).map_err(|error| format!("HF {filename}: {error}"))?;
    value
        .as_object()
        .cloned()
        .map(Some)
        .ok_or_else(|| format!("HF {filename} must contain an object"))
}

fn parse_eos_ids(value: &Value) -> Result<Vec<u32>, String> {
    fn id(value: &Value) -> Result<u32, String> {
        value
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| "HF EOS ID must be a nonnegative u32".into())
    }
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(values) => values.iter().map(id).collect(),
        value => Ok(vec![id(value)?]),
    }
}
