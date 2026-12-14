//! End-to-end local SentenceTransformer-style BERT encoder.
use crate::{memos_bert_model::BertModel, memos_sentence_pooling::Pooling};
use serde_json::Value;

enum Processor {
    Dense {
        weight: crate::memos_hf_cache::Tensor,
        bias: Option<Vec<f32>>,
        activation: DenseActivation,
    },
    Normalize,
}
#[derive(Clone, Copy)]
enum DenseActivation {
    Identity,
    Tanh,
    Relu,
    Sigmoid,
    Gelu,
}
impl Processor {
    fn apply(&self, values: Vec<f32>) -> Result<Vec<f32>, String> {
        match self {
            Self::Normalize => {
                let mut values = values;
                crate::memos_sentence_pooling::normalize(&mut values)?;
                Ok(values)
            }
            Self::Dense {
                weight,
                bias,
                activation,
            } => {
                let input =
                    crate::memos_hf_cache::Tensor::from_f32(vec![1, values.len()], &values)?;
                let output =
                    crate::memos_hf_kernels::linear(&input, weight, bias.as_deref())?.to_f32()?;
                Ok(output
                    .into_iter()
                    .map(|value| match activation {
                        DenseActivation::Identity => value,
                        DenseActivation::Tanh => value.tanh(),
                        DenseActivation::Relu => value.max(0.0),
                        DenseActivation::Sigmoid => 1.0 / (1.0 + (-value).exp()),
                        DenseActivation::Gelu => {
                            (0.5 * f64::from(value)
                                * (1.0 + libm::erf(f64::from(value) / std::f64::consts::SQRT_2)))
                                as f32
                        }
                    })
                    .collect())
            }
        }
    }
}

pub struct SentenceEncoder {
    tokenizer: tokenizers::Tokenizer,
    model: BertModel,
    pooling: Pooling,
    processors: Vec<Processor>,
    max_length: Option<usize>,
    output_dimension: usize,
}
impl SentenceEncoder {
    pub fn load(directory: &std::path::Path) -> Result<Self, String> {
        Self::load_with_max_tokens(directory, None)
    }
    pub fn load_with_max_tokens(
        directory: &std::path::Path,
        max_tokens: Option<usize>,
    ) -> Result<Self, String> {
        let modules_path = directory.join("modules.json");
        let modules_value = match std::fs::File::open(&modules_path) {
            Ok(file) => {
                Some(serde_json::from_reader::<_, Value>(file).map_err(|error| error.to_string())?)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string()),
        };
        let transformer_directory = modules_value
            .as_ref()
            .and_then(Value::as_array)
            .and_then(|modules| {
                modules
                    .iter()
                    .find(|module| {
                        module["type"]
                            .as_str()
                            .is_some_and(|kind| kind.ends_with("Transformer"))
                    })
                    .and_then(|module| module["path"].as_str())
                    .map(|path| safe_module_path(directory, path))
            })
            .transpose()?
            .filter(|path| path.join("config.json").is_file())
            .unwrap_or_else(|| directory.to_path_buf());
        let tokenizer_path = if directory.join("tokenizer.json").is_file() {
            directory.join("tokenizer.json")
        } else {
            transformer_directory.join("tokenizer.json")
        };
        let tokenizer =
            tokenizers::Tokenizer::from_file(tokenizer_path).map_err(|error| error.to_string())?;
        let model = BertModel::load(&transformer_directory)?;
        let (pooling, processors) = match modules_value {
            Some(modules) => {
                let modules = modules
                    .as_array()
                    .ok_or("SentenceTransformer modules.json must be a list")?;
                let mut pooling = None;
                let mut processors = Vec::new();
                let mut pooling_seen = false;
                for module in modules {
                    let kind = module["type"]
                        .as_str()
                        .ok_or("SentenceTransformer module type missing")?;
                    let path = module["path"]
                        .as_str()
                        .ok_or("SentenceTransformer module path missing")?;
                    if kind.ends_with("Pooling") {
                        if !processors.is_empty() {
                            return Err("SentenceTransformer modules place Pooling after a post-pooling processor".into());
                        }
                        let config_path = safe_module_path(directory, path)?.join("config.json");
                        let config: Value = serde_json::from_reader(
                            std::fs::File::open(config_path).map_err(|error| error.to_string())?,
                        )
                        .map_err(|error| error.to_string())?;
                        if pooling.is_some() {
                            return Err(
                                "multiple SentenceTransformer pooling modules are unsupported"
                                    .into(),
                            );
                        }
                        pooling = Some(Pooling::from_config(&config)?);
                        pooling_seen = true;
                    } else if kind.ends_with("Normalize") {
                        processors.push(Processor::Normalize);
                    } else if kind.ends_with("Dense") {
                        if !pooling_seen {
                            return Err(
                                "SentenceTransformer Dense before Pooling is unsupported".into()
                            );
                        }
                        processors.push(load_dense(&safe_module_path(directory, path)?)?);
                    } else if !(kind.ends_with("Transformer") || kind.ends_with("Module")) {
                        return Err(format!(
                            "SentenceTransformer module {kind} is not supported"
                        ));
                    }
                }
                (
                    pooling.unwrap_or(Pooling::from_config(&serde_json::json!({}))?),
                    processors,
                )
            }
            None => (
                Pooling::from_config(&serde_json::json!({}))?,
                vec![Processor::Normalize],
            ),
        };
        let mut max_length = read_max_length(
            &transformer_directory,
            directory,
            model.config.max_position_embeddings,
        )?;
        if let Some(limit) = max_tokens.filter(|limit| *limit > 0) {
            max_length = Some(max_length.unwrap_or(limit).min(limit));
        }
        let mut output_dimension = pooling.output_dimension(model.config.hidden_size)?;
        for processor in &processors {
            if let Processor::Dense { weight, .. } = processor {
                output_dimension = weight.shape[0];
            }
        }
        Ok(Self {
            tokenizer,
            model,
            pooling,
            processors,
            max_length,
            output_dimension,
        })
    }
    pub fn output_dimension(&self) -> usize {
        self.output_dimension
    }
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        texts.iter().map(|text| self.embed_one(text)).collect()
    }
    fn embed_one(&self, text: &str) -> Result<Vec<f32>, String> {
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|error| error.to_string())?;
        let mut ids = encoding.get_ids().to_vec();
        let mut mask = encoding
            .get_attention_mask()
            .iter()
            .map(|value| *value != 0)
            .collect::<Vec<_>>();
        let mut types = encoding.get_type_ids().to_vec();
        if let Some(limit) = self.max_length.filter(|limit| *limit > 0) {
            ids.truncate(limit);
            mask.truncate(limit);
            types.truncate(limit);
        }
        if ids.is_empty() {
            return Err("sentence tokenizer produced no tokens".into());
        }
        let hidden = self.model.forward(&ids, &types, &mask)?;
        let values = hidden.to_f32()?;
        let width = self.model.config.hidden_size;
        let mut result = self.pooling.forward(&values, width, &mask, 0)?;
        for processor in &self.processors {
            result = processor.apply(result)?;
        }
        Ok(result)
    }
}

fn load_dense(directory: &std::path::Path) -> Result<Processor, String> {
    let config: Value = serde_json::from_reader(
        std::fs::File::open(directory.join("config.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let input = config
        .get("in_features")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or("SentenceTransformer Dense in_features missing")?;
    let output = config
        .get("out_features")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or("SentenceTransformer Dense out_features missing")?;
    let activation_name = config
        .get("activation_function")
        .and_then(Value::as_str)
        .unwrap_or("Identity");
    let activation = if activation_name.ends_with("Identity") {
        DenseActivation::Identity
    } else if activation_name.ends_with("Tanh") {
        DenseActivation::Tanh
    } else if activation_name.ends_with("ReLU") || activation_name.ends_with("Relu") {
        DenseActivation::Relu
    } else if activation_name.ends_with("Sigmoid") {
        DenseActivation::Sigmoid
    } else if activation_name.ends_with("GELU") || activation_name.ends_with("Gelu") {
        DenseActivation::Gelu
    } else {
        return Err(format!(
            "SentenceTransformer Dense activation {activation_name} is unsupported"
        ));
    };
    let weights = crate::memos_hf_weights::Weights::open(directory)?;
    let weight = weights.tensor("linear.weight")?;
    if weight.shape != [output, input] {
        return Err("SentenceTransformer Dense weight shape mismatch".into());
    }
    let bias = if weights.contains("linear.bias") {
        let bias = weights.vector("linear.bias")?;
        if bias.len() != output {
            return Err("SentenceTransformer Dense bias shape mismatch".into());
        }
        Some(bias)
    } else {
        None
    };
    Ok(Processor::Dense {
        weight,
        bias,
        activation,
    })
}

fn safe_module_path(root: &std::path::Path, relative: &str) -> Result<std::path::PathBuf, String> {
    let path = std::path::Path::new(relative);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("SentenceTransformer module path must stay inside model directory".into());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let resolved = root
        .join(path)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !resolved.starts_with(&root) {
        return Err("SentenceTransformer module path escapes model directory".into());
    }
    Ok(resolved)
}

fn read_max_length(
    transformer: &std::path::Path,
    root: &std::path::Path,
    model_limit: usize,
) -> Result<Option<usize>, String> {
    let mut limit = model_limit;
    for path in [
        transformer.join("sentence_bert_config.json"),
        transformer.join("config.json"),
        root.join("tokenizer_config.json"),
    ] {
        let value: Value = match std::fs::File::open(path) {
            Ok(file) => serde_json::from_reader(file).map_err(|error| error.to_string())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let configured = value
            .get("max_seq_length")
            .or_else(|| value.get("model_max_length"))
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value > 0 && *value < 1_000_000);
        if let Some(configured) = configured {
            limit = limit.min(configured);
        }
    }
    Ok(Some(limit))
}
