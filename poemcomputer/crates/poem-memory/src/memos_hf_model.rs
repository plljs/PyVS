//! Native dense Llama/Mistral/Qwen2/Qwen3 CPU model assembly and token forward.
use crate::{
    memos_hf_cache::{Cache, Tensor},
    memos_hf_decoder_layer::DecoderLayer,
    memos_hf_kernels as kernels,
    memos_hf_weights::Weights,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub struct Config {
    pub model_type: String,
    pub hidden_size: usize,
    pub intermediate_size: usize,
    pub num_hidden_layers: usize,
    pub num_attention_heads: usize,
    pub num_key_value_heads: Option<usize>,
    pub head_dim: Option<usize>,
    pub vocab_size: usize,
    pub rms_norm_eps: f64,
    pub rope_theta: f64,
    #[serde(default)]
    pub tie_word_embeddings: bool,
    pub hidden_act: Option<String>,
    pub rope_scaling: Option<Value>,
    #[serde(default)]
    pub use_sliding_window: bool,
    pub sliding_window: Option<usize>,
    pub max_window_layers: Option<usize>,
    pub layer_types: Option<Vec<String>>,
    pub partial_rotary_factor: Option<f64>,
    pub quantization_config: Option<Value>,
}
impl Config {
    /// HF configuration classes supply architecture defaults even when compact
    /// config.json files omit these fields. Explicit null/invalid values must
    /// still fail deserialization or the numerical validation below.
    fn from_value(mut value: Value) -> Result<Self, String> {
        let object = value
            .as_object_mut()
            .ok_or("HF model configuration must be an object")?;
        let theta = match object.get("model_type").and_then(Value::as_str) {
            Some("llama" | "mistral") => 10_000.0,
            Some("qwen2" | "qwen3") => 1_000_000.0,
            _ => return Err("unsupported HF model type".into()),
        };
        object
            .entry("rope_theta")
            .or_insert_with(|| serde_json::json!(theta));
        object
            .entry("rms_norm_eps")
            .or_insert_with(|| serde_json::json!(1e-6));
        if object.get("model_type").and_then(Value::as_str) == Some("mistral") {
            object
                .entry("num_key_value_heads")
                .or_insert_with(|| serde_json::json!(8));
            object
                .entry("sliding_window")
                .or_insert_with(|| serde_json::json!(4096));
        }
        serde_json::from_value(value).map_err(|error| error.to_string())
    }
}
pub struct Model {
    pub config: Config,
    identity: String,
    embeddings: Tensor,
    layers: Vec<DecoderLayer>,
    norm: Vec<f32>,
    head: Option<Tensor>,
}
fn matrix(weights: &Weights, name: &str, rows: usize, columns: usize) -> Result<Tensor, String> {
    let tensor = weights.tensor(name)?;
    if tensor.shape != [rows, columns] {
        return Err(format!("HF weight {name} shape mismatch"));
    }
    Ok(tensor)
}
fn vector(weights: &Weights, name: &str, width: usize) -> Result<Vec<f32>, String> {
    let values = weights.vector(name)?;
    if values.len() != width {
        return Err(format!("HF vector {name} dimension mismatch"));
    }
    Ok(values)
}
fn optional_vector(
    weights: &Weights,
    name: &str,
    width: usize,
) -> Result<Option<Vec<f32>>, String> {
    if weights.contains(name) {
        vector(weights, name, width).map(Some)
    } else {
        Ok(None)
    }
}
impl Model {
    /// The caller provides the immutable weight/revision identity and authorizes
    /// filesystem access. Unsupported architecture variants fail explicitly.
    pub fn load(directory: &std::path::Path, identity: String) -> Result<Self, String> {
        let file = std::fs::File::open(directory.join("config.json"))
            .map_err(|error| error.to_string())?;
        let value: Value = serde_json::from_reader(file).map_err(|error| error.to_string())?;
        let config = Config::from_value(value)?;
        if !matches!(
            config.model_type.as_str(),
            "llama" | "mistral" | "qwen2" | "qwen3"
        ) || config
            .hidden_act
            .as_deref()
            .is_some_and(|act| act != "silu")
            || config.layer_types.as_ref().is_some_and(|types| {
                types
                    .iter()
                    .any(|kind| kind != "full_attention" && kind != "sliding_attention")
            })
            || config
                .partial_rotary_factor
                .is_some_and(|factor| factor != 1.0)
            || config.quantization_config.is_some()
        {
            return Err(
                "unsupported HF architecture, activation, attention type or quantization".into(),
            );
        }
        let c = &config;
        let rope_scaling = kernels::RopeScaling::from_config(c.rope_scaling.as_ref())?;
        if c.layer_types
            .as_ref()
            .is_some_and(|types| types.len() != c.num_hidden_layers)
        {
            return Err("HF layer_types length must match num_hidden_layers".into());
        }
        if identity.is_empty()
            || c.hidden_size == 0
            || c.intermediate_size == 0
            || c.num_hidden_layers == 0
            || c.num_attention_heads == 0
            || c.vocab_size == 0
            || c.rms_norm_eps <= 0.0
            || !c.rms_norm_eps.is_finite()
            || !c.rope_theta.is_finite()
            || c.rope_theta <= 0.0
        {
            return Err("invalid HF model dimensions or normalization parameters".into());
        }
        let dimension = match c.head_dim {
            Some(dimension) => dimension,
            None if c.hidden_size % c.num_attention_heads == 0 => {
                c.hidden_size / c.num_attention_heads
            }
            None => return Err("HF hidden size not divisible by attention heads".into()),
        };
        let kv_heads = c.num_key_value_heads.unwrap_or(c.num_attention_heads);
        if dimension == 0
            || dimension % 2 != 0
            || kv_heads == 0
            || c.num_attention_heads % kv_heads != 0
        {
            return Err("invalid HF rotary or grouped-query dimensions".into());
        }
        let q_width = c
            .num_attention_heads
            .checked_mul(dimension)
            .ok_or("HF query width overflow")?;
        let kv_width = kv_heads
            .checked_mul(dimension)
            .ok_or("HF KV width overflow")?;
        let weights = Weights::open(directory)?;
        let embeddings = matrix(
            &weights,
            "model.embed_tokens.weight",
            c.vocab_size,
            c.hidden_size,
        )?;
        let mut layers = Vec::new();
        for index in 0..c.num_hidden_layers {
            let sliding = match c.layer_types.as_ref() {
                Some(types) => types[index] == "sliding_attention",
                None if c.model_type == "mistral" => c.sliding_window.is_some(),
                None => c.use_sliding_window && index < c.max_window_layers.unwrap_or(28),
            };
            let sliding_window = if sliding {
                Some(
                    c.sliding_window
                        .filter(|window| *window > 0)
                        .ok_or("HF sliding attention requires a positive sliding_window")?,
                )
            } else {
                None
            };
            let prefix = format!("model.layers.{index}");
            let name = |suffix: &str| format!("{prefix}.{suffix}");
            let q_norm = if c.model_type == "qwen3" {
                Some(vector(
                    &weights,
                    &name("self_attn.q_norm.weight"),
                    dimension,
                )?)
            } else {
                None
            };
            let k_norm = if c.model_type == "qwen3" {
                Some(vector(
                    &weights,
                    &name("self_attn.k_norm.weight"),
                    dimension,
                )?)
            } else {
                None
            };
            layers.push(DecoderLayer {
                input_norm: vector(&weights, &name("input_layernorm.weight"), c.hidden_size)?,
                post_attention_norm: vector(
                    &weights,
                    &name("post_attention_layernorm.weight"),
                    c.hidden_size,
                )?,
                q_proj: matrix(
                    &weights,
                    &name("self_attn.q_proj.weight"),
                    q_width,
                    c.hidden_size,
                )?,
                k_proj: matrix(
                    &weights,
                    &name("self_attn.k_proj.weight"),
                    kv_width,
                    c.hidden_size,
                )?,
                v_proj: matrix(
                    &weights,
                    &name("self_attn.v_proj.weight"),
                    kv_width,
                    c.hidden_size,
                )?,
                o_proj: matrix(
                    &weights,
                    &name("self_attn.o_proj.weight"),
                    c.hidden_size,
                    q_width,
                )?,
                q_bias: optional_vector(&weights, &name("self_attn.q_proj.bias"), q_width)?,
                k_bias: optional_vector(&weights, &name("self_attn.k_proj.bias"), kv_width)?,
                v_bias: optional_vector(&weights, &name("self_attn.v_proj.bias"), kv_width)?,
                o_bias: optional_vector(&weights, &name("self_attn.o_proj.bias"), c.hidden_size)?,
                q_norm,
                k_norm,
                gate_proj: matrix(
                    &weights,
                    &name("mlp.gate_proj.weight"),
                    c.intermediate_size,
                    c.hidden_size,
                )?,
                up_proj: matrix(
                    &weights,
                    &name("mlp.up_proj.weight"),
                    c.intermediate_size,
                    c.hidden_size,
                )?,
                down_proj: matrix(
                    &weights,
                    &name("mlp.down_proj.weight"),
                    c.hidden_size,
                    c.intermediate_size,
                )?,
                gate_bias: optional_vector(
                    &weights,
                    &name("mlp.gate_proj.bias"),
                    c.intermediate_size,
                )?,
                up_bias: optional_vector(&weights, &name("mlp.up_proj.bias"), c.intermediate_size)?,
                down_bias: optional_vector(&weights, &name("mlp.down_proj.bias"), c.hidden_size)?,
                query_heads: c.num_attention_heads,
                kv_heads,
                epsilon: c.rms_norm_eps,
                rope_theta: c.rope_theta,
                rope_scaling,
                sliding_window,
            });
        }
        let norm = vector(&weights, "model.norm.weight", c.hidden_size)?;
        let head = if c.tie_word_embeddings {
            None
        } else {
            Some(matrix(
                &weights,
                "lm_head.weight",
                c.vocab_size,
                c.hidden_size,
            )?)
        };
        Ok(Self {
            config,
            identity,
            embeddings,
            layers,
            norm,
            head,
        })
    }
    pub fn forward(
        &self,
        tokens: &[u32],
        past: Option<&Cache>,
    ) -> Result<(Vec<f64>, Cache), String> {
        if tokens.is_empty() {
            return Err("HF forward requires input tokens".into());
        }
        if let Some(past) = past {
            past.validate()?;
            if past.model_identity != self.identity || past.layers.len() != self.layers.len() {
                return Err("HF past cache belongs to another model or layer layout".into());
            }
            let sequence = past.layers[0]
                .keys
                .shape
                .get(2)
                .ok_or("HF cache must be rank four")?;
            if past
                .layers
                .iter()
                .any(|layer| layer.keys.shape.len() != 4 || layer.keys.shape[2] != *sequence)
            {
                return Err("HF cache layers have inconsistent positions".into());
            }
            for (layer, cached) in self.layers.iter().zip(&past.layers) {
                let dimension = layer.q_proj.shape[0] / layer.query_heads;
                if cached.keys.shape != [1, layer.kv_heads, *sequence, dimension]
                    || cached.values.shape != cached.keys.shape
                {
                    return Err("HF cache batch/head dimensions differ from model".into());
                }
            }
        }
        let width = self.config.hidden_size;
        let byte_width = self.embeddings.data.len() / self.config.vocab_size;
        let length = tokens
            .len()
            .checked_mul(byte_width)
            .ok_or("HF embedding size overflow")?;
        let mut data = Vec::new();
        data.try_reserve_exact(length)
            .map_err(|_| "HF embedding allocation failed")?;
        for &token in tokens {
            let token = usize::try_from(token).map_err(|_| "HF token exceeds address space")?;
            if token >= self.config.vocab_size {
                return Err("HF token exceeds vocabulary".into());
            }
            data.extend_from_slice(
                &self.embeddings.data[token * byte_width..(token + 1) * byte_width],
            );
        }
        let mut hidden = Tensor {
            dtype: self.embeddings.dtype,
            shape: vec![1, tokens.len(), width],
            data,
        };
        let mut caches = Vec::new();
        for (index, layer) in self.layers.iter().enumerate() {
            let (next, cache) = layer.forward(&hidden, past.map(|past| &past.layers[index]))?;
            hidden = next;
            caches.push(cache);
        }
        let values = hidden.to_f32()?;
        let last = Tensor::from_f32(vec![1, 1, width], &values[values.len() - width..])?;
        let normalized = kernels::rms_norm(&last, &self.norm, self.config.rms_norm_eps)?;
        let logits = kernels::linear(
            &normalized,
            self.head.as_ref().unwrap_or(&self.embeddings),
            None,
        )?;
        Ok((
            logits.to_f32()?.into_iter().map(f64::from).collect(),
            Cache {
                version: 1,
                model_identity: self.identity.clone(),
                layers: caches,
            },
        ))
    }
}
