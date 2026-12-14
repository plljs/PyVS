//! Native BERT post-normalized bidirectional encoder block (inference only).
use crate::{memos_hf_cache::Tensor, memos_hf_kernels as kernels, memos_hf_weights::Weights};

pub struct BertLayer {
    query: Tensor,
    key: Tensor,
    value: Tensor,
    query_bias: Vec<f32>,
    key_bias: Vec<f32>,
    value_bias: Vec<f32>,
    attention_output: Tensor,
    attention_bias: Vec<f32>,
    attention_norm: Vec<f32>,
    attention_norm_bias: Vec<f32>,
    intermediate: Tensor,
    intermediate_bias: Vec<f32>,
    output: Tensor,
    output_bias: Vec<f32>,
    output_norm: Vec<f32>,
    output_norm_bias: Vec<f32>,
    heads: usize,
    epsilon: f64,
    activation: String,
}
impl BertLayer {
    pub fn load(
        weights: &Weights,
        prefix: &str,
        hidden: usize,
        intermediate: usize,
        heads: usize,
        epsilon: f64,
        activation: &str,
    ) -> Result<Self, String> {
        if hidden == 0
            || heads == 0
            || hidden % heads != 0
            || intermediate == 0
            || !epsilon.is_finite()
            || epsilon <= 0.0
        {
            return Err("invalid BERT layer dimensions or epsilon".into());
        }
        if !matches!(activation, "gelu" | "gelu_new" | "relu" | "silu") {
            return Err(format!("unsupported BERT activation {activation}"));
        }
        let matrix = |suffix: &str, rows: usize, columns: usize| -> Result<Tensor, String> {
            let name = format!("{prefix}.{suffix}");
            let tensor = weights.tensor(&name)?;
            if tensor.shape != [rows, columns] {
                return Err(format!("BERT weight {name} shape mismatch"));
            }
            Ok(tensor)
        };
        let vector = |suffix: &str, width: usize| -> Result<Vec<f32>, String> {
            let name = format!("{prefix}.{suffix}");
            let values = weights.vector(&name)?;
            if values.len() != width {
                return Err(format!("BERT vector {name} shape mismatch"));
            }
            Ok(values)
        };
        Ok(Self {
            query: matrix("attention.self.query.weight", hidden, hidden)?,
            key: matrix("attention.self.key.weight", hidden, hidden)?,
            value: matrix("attention.self.value.weight", hidden, hidden)?,
            query_bias: vector("attention.self.query.bias", hidden)?,
            key_bias: vector("attention.self.key.bias", hidden)?,
            value_bias: vector("attention.self.value.bias", hidden)?,
            attention_output: matrix("attention.output.dense.weight", hidden, hidden)?,
            attention_bias: vector("attention.output.dense.bias", hidden)?,
            attention_norm: vector("attention.output.LayerNorm.weight", hidden)?,
            attention_norm_bias: vector("attention.output.LayerNorm.bias", hidden)?,
            intermediate: matrix("intermediate.dense.weight", intermediate, hidden)?,
            intermediate_bias: vector("intermediate.dense.bias", intermediate)?,
            output: matrix("output.dense.weight", hidden, intermediate)?,
            output_bias: vector("output.dense.bias", hidden)?,
            output_norm: vector("output.LayerNorm.weight", hidden)?,
            output_norm_bias: vector("output.LayerNorm.bias", hidden)?,
            heads,
            epsilon,
            activation: activation.into(),
        })
    }
    pub fn forward(&self, hidden: &Tensor, mask: &[bool]) -> Result<Tensor, String> {
        let project = |weight: &Tensor, bias: &[f32]| {
            kernels::split_heads(&kernels::linear(hidden, weight, Some(bias))?, self.heads)
        };
        let attention = crate::memos_hf_attention::forward_encoder(
            &project(&self.query, &self.query_bias)?,
            &project(&self.key, &self.key_bias)?,
            &project(&self.value, &self.value_bias)?,
            mask,
        )?;
        let attention = kernels::linear(
            &kernels::merge_heads(&attention)?,
            &self.attention_output,
            Some(&self.attention_bias),
        )?;
        let attention = kernels::layer_norm(
            &kernels::residual(hidden, &attention)?,
            &self.attention_norm,
            &self.attention_norm_bias,
            self.epsilon,
        )?;
        let intermediate = kernels::linear(
            &attention,
            &self.intermediate,
            Some(&self.intermediate_bias),
        )?;
        let values: Vec<f32> = intermediate
            .to_f32()?
            .into_iter()
            .map(|value| {
                let x = f64::from(value);
                match self.activation.as_str() {
                    "relu" => value.max(0.0),
                    "silu" => (x / (1.0 + (-x).exp())) as f32,
                    "gelu_new" => {
                        (0.5 * x
                            * (1.0
                                + (std::f64::consts::FRAC_2_PI.sqrt()
                                    * (x + 0.044715 * x.powi(3)))
                                .tanh())) as f32
                    }
                    _ => (0.5 * x * (1.0 + libm::erf(x / std::f64::consts::SQRT_2))) as f32,
                }
            })
            .collect();
        let output = kernels::linear(
            &Tensor::from_f32(intermediate.shape, &values)?,
            &self.output,
            Some(&self.output_bias),
        )?;
        kernels::layer_norm(
            &kernels::residual(&attention, &output)?,
            &self.output_norm,
            &self.output_norm_bias,
            self.epsilon,
        )
    }
}
