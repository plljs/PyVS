//! Dense pre-normalized Llama/Qwen decoder block over native CPU kernels.
use crate::{
    memos_hf_cache::{Layer, Tensor},
    memos_hf_kernels as kernels,
};

pub struct DecoderLayer {
    pub input_norm: Vec<f32>,
    pub post_attention_norm: Vec<f32>,
    pub q_proj: Tensor,
    pub k_proj: Tensor,
    pub v_proj: Tensor,
    pub o_proj: Tensor,
    pub q_bias: Option<Vec<f32>>,
    pub k_bias: Option<Vec<f32>>,
    pub v_bias: Option<Vec<f32>>,
    pub o_bias: Option<Vec<f32>>,
    /// Qwen3 normalizes each head before rotary position encoding.
    pub q_norm: Option<Vec<f32>>,
    pub k_norm: Option<Vec<f32>>,
    pub gate_proj: Tensor,
    pub up_proj: Tensor,
    pub down_proj: Tensor,
    pub gate_bias: Option<Vec<f32>>,
    pub up_bias: Option<Vec<f32>>,
    pub down_bias: Option<Vec<f32>>,
    pub query_heads: usize,
    pub kv_heads: usize,
    pub epsilon: f64,
    pub rope_theta: f64,
    pub rope_scaling: kernels::RopeScaling,
    pub sliding_window: Option<usize>,
}
impl DecoderLayer {
    pub fn forward(
        &self,
        hidden: &Tensor,
        past: Option<&Layer>,
    ) -> Result<(Tensor, Layer), String> {
        let normalized = kernels::rms_norm(hidden, &self.input_norm, self.epsilon)?;
        let mut q = kernels::split_heads(
            &kernels::linear(&normalized, &self.q_proj, self.q_bias.as_deref())?,
            self.query_heads,
        )?;
        let mut k = kernels::split_heads(
            &kernels::linear(&normalized, &self.k_proj, self.k_bias.as_deref())?,
            self.kv_heads,
        )?;
        let v = kernels::split_heads(
            &kernels::linear(&normalized, &self.v_proj, self.v_bias.as_deref())?,
            self.kv_heads,
        )?;
        if let Some(weight) = &self.q_norm {
            q = kernels::rms_norm(&q, weight, self.epsilon)?;
        }
        if let Some(weight) = &self.k_norm {
            k = kernels::rms_norm(&k, weight, self.epsilon)?;
        }
        let offset = if let Some(past) = past {
            past.keys.validate()?;
            if past.keys.shape.len() != 4 {
                return Err("decoder past cache must have rank four".into());
            }
            past.keys.shape[2]
        } else {
            0
        };
        let q = kernels::rope_scaled(&q, offset, self.rope_theta, self.rope_scaling)?;
        let k = kernels::rope_scaled(&k, offset, self.rope_theta, self.rope_scaling)?;
        let (attention, cache) =
            crate::memos_hf_attention::forward_windowed(&q, &k, &v, past, self.sliding_window)?;
        let projected = kernels::linear(
            &kernels::merge_heads(&attention)?,
            &self.o_proj,
            self.o_bias.as_deref(),
        )?;
        let hidden = kernels::residual(hidden, &projected)?;
        let normalized = kernels::rms_norm(&hidden, &self.post_attention_norm, self.epsilon)?;
        let mlp = kernels::gated_mlp_with_bias(
            &normalized,
            &self.gate_proj,
            &self.up_proj,
            &self.down_proj,
            self.gate_bias.as_deref(),
            self.up_bias.as_deref(),
            self.down_bias.as_deref(),
        )?;
        Ok((kernels::residual(&hidden, &mlp)?, cache))
    }
}
