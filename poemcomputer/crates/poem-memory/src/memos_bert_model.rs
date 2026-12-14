//! Local safetensors BERT encoder for SentenceTransformer token embeddings.
use crate::{
    memos_bert_layer::BertLayer, memos_hf_cache::Tensor, memos_hf_kernels as kernels,
    memos_hf_weights::Weights,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Config {
    pub model_type: String,
    pub hidden_size: usize,
    pub intermediate_size: usize,
    pub num_hidden_layers: usize,
    pub num_attention_heads: usize,
    pub vocab_size: usize,
    pub max_position_embeddings: usize,
    pub type_vocab_size: usize,
    #[serde(default = "default_epsilon")]
    pub layer_norm_eps: f64,
    #[serde(default = "default_activation")]
    pub hidden_act: String,
    #[serde(default = "default_position_type")]
    pub position_embedding_type: String,
    #[serde(default)]
    pub is_decoder: bool,
    #[serde(default)]
    pub add_cross_attention: bool,
}
fn default_epsilon() -> f64 {
    1e-12
}
fn default_activation() -> String {
    "gelu".into()
}
fn default_position_type() -> String {
    "absolute".into()
}

pub struct BertModel {
    pub config: Config,
    words: Vec<f32>,
    positions: Vec<f32>,
    types: Vec<f32>,
    norm: Vec<f32>,
    norm_bias: Vec<f32>,
    layers: Vec<BertLayer>,
}
impl BertModel {
    pub fn load(directory: &std::path::Path) -> Result<Self, String> {
        let config: Config = serde_json::from_reader(
            std::fs::File::open(directory.join("config.json"))
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        if config.model_type != "bert"
            || config.position_embedding_type != "absolute"
            || config.is_decoder
            || config.add_cross_attention
        {
            return Err("native BERT requires an absolute-position bidirectional encoder".into());
        }
        if config.hidden_size == 0
            || config.intermediate_size == 0
            || config.num_hidden_layers == 0
            || config.vocab_size == 0
            || config.max_position_embeddings == 0
            || config.type_vocab_size == 0
            || config.num_attention_heads == 0
            || config.hidden_size % config.num_attention_heads != 0
            || !config.layer_norm_eps.is_finite()
            || config.layer_norm_eps <= 0.0
        {
            return Err("invalid BERT configuration dimensions or epsilon".into());
        }
        let weights = Weights::open(directory)?;
        let prefix = if weights.contains("embeddings.word_embeddings.weight") {
            ""
        } else if weights.contains("bert.embeddings.word_embeddings.weight") {
            "bert."
        } else {
            return Err("BERT word embedding weights missing".into());
        };
        let matrix = |suffix: &str, rows: usize| -> Result<Vec<f32>, String> {
            let name = format!("{prefix}embeddings.{suffix}.weight");
            let tensor = weights.tensor(&name)?;
            if tensor.shape != [rows, config.hidden_size] {
                return Err(format!("BERT embedding {name} shape mismatch"));
            }
            tensor.to_f32()
        };
        let vector = |suffix: &str| -> Result<Vec<f32>, String> {
            let values = weights.vector(&format!("{prefix}embeddings.LayerNorm.{suffix}"))?;
            if values.len() != config.hidden_size {
                return Err("BERT embedding normalization shape mismatch".into());
            }
            Ok(values)
        };
        let words = matrix("word_embeddings", config.vocab_size)?;
        let positions = matrix("position_embeddings", config.max_position_embeddings)?;
        let types = matrix("token_type_embeddings", config.type_vocab_size)?;
        let norm = vector("weight")?;
        let norm_bias = vector("bias")?;
        let layers = (0..config.num_hidden_layers)
            .map(|index| {
                BertLayer::load(
                    &weights,
                    &format!("{prefix}encoder.layer.{index}"),
                    config.hidden_size,
                    config.intermediate_size,
                    config.num_attention_heads,
                    config.layer_norm_eps,
                    &config.hidden_act,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            config,
            words,
            positions,
            types,
            norm,
            norm_bias,
            layers,
        })
    }
    /// Encode one sentence. Tokenizer masks/types are retained, including pads.
    pub fn forward(
        &self,
        ids: &[u32],
        token_types: &[u32],
        mask: &[bool],
    ) -> Result<Tensor, String> {
        if ids.is_empty()
            || ids.len() != token_types.len()
            || ids.len() != mask.len()
            || ids.len() > self.config.max_position_embeddings
        {
            return Err("BERT token lengths are invalid or exceed position capacity".into());
        }
        let width = self.config.hidden_size;
        let size = ids
            .len()
            .checked_mul(width)
            .ok_or("BERT embedding allocation overflow")?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(size)
            .map_err(|_| "BERT embedding allocation failed")?;
        for (position, (&id, &kind)) in ids.iter().zip(token_types).enumerate() {
            let id = usize::try_from(id).map_err(|_| "BERT token exceeds address space")?;
            let kind =
                usize::try_from(kind).map_err(|_| "BERT token type exceeds address space")?;
            if id >= self.config.vocab_size || kind >= self.config.type_vocab_size {
                return Err("BERT token or token type exceeds vocabulary".into());
            }
            for channel in 0..width {
                values.push(
                    self.words[id * width + channel]
                        + self.types[kind * width + channel]
                        + self.positions[position * width + channel],
                );
            }
        }
        let mut hidden = kernels::layer_norm(
            &Tensor::from_f32(vec![1, ids.len(), width], &values)?,
            &self.norm,
            &self.norm_bias,
            self.config.layer_norm_eps,
        )?;
        for layer in &self.layers {
            hidden = layer.forward(&hidden, mask)?;
        }
        Ok(hidden)
    }
}
