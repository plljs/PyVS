//! CPU building blocks for dense Llama/Qwen-style decoder layers.
use crate::memos_hf_cache::Tensor;

#[derive(Clone, Copy)]
pub enum RopeScaling {
    Default,
    Linear {
        factor: f64,
    },
    Llama3 {
        factor: f64,
        low_freq_factor: f64,
        high_freq_factor: f64,
        original_context: f64,
    },
}
impl RopeScaling {
    pub fn from_config(value: Option<&serde_json::Value>) -> Result<Self, String> {
        let Some(value) = value.filter(|value| !value.is_null()) else {
            return Ok(Self::Default);
        };
        let object = value
            .as_object()
            .ok_or("HF rope_scaling must be an object")?;
        let kind = object
            .get("rope_type")
            .or_else(|| object.get("type"))
            .and_then(serde_json::Value::as_str)
            .ok_or("HF rope_scaling requires rope_type")?;
        let positive = |name: &str| {
            object
                .get(name)
                .and_then(serde_json::Value::as_f64)
                .filter(|value| value.is_finite() && *value > 0.0)
                .ok_or_else(|| format!("HF rotary {name} must be finite and positive"))
        };
        match kind {
            "default" => Ok(Self::Default),
            "linear" => Ok(Self::Linear {
                factor: positive("factor")?,
            }),
            "llama3" => {
                let low_freq_factor = positive("low_freq_factor")?;
                let high_freq_factor = positive("high_freq_factor")?;
                if high_freq_factor <= low_freq_factor {
                    return Err(
                        "HF rotary high frequency factor must exceed low frequency factor".into(),
                    );
                }
                Ok(Self::Llama3 {
                    factor: positive("factor")?,
                    low_freq_factor,
                    high_freq_factor,
                    original_context: positive("original_max_position_embeddings")?,
                })
            }
            _ => Err(format!("HF rotary scaling {kind} is not yet supported")),
        }
    }
    fn frequency(self, base: f64) -> f64 {
        match self {
            Self::Default => base,
            Self::Linear { factor } => base / factor,
            Self::Llama3 {
                factor,
                low_freq_factor,
                high_freq_factor,
                original_context,
            } => {
                let wavelength = std::f64::consts::TAU / base;
                if wavelength > original_context / low_freq_factor {
                    base / factor
                } else if wavelength < original_context / high_freq_factor {
                    base
                } else {
                    let smooth = (original_context / wavelength - low_freq_factor)
                        / (high_freq_factor - low_freq_factor);
                    (1.0 - smooth) * base / factor + smooth * base
                }
            }
        }
    }
}

/// HF linear weights have layout [output_features, input_features].
pub fn linear(input: &Tensor, weight: &Tensor, bias: Option<&[f32]>) -> Result<Tensor, String> {
    input.validate()?;
    weight.validate()?;
    let width = *input.shape.last().unwrap();
    if weight.shape.len() != 2 || weight.shape[1] != width {
        return Err("linear input/weight dimensions differ".into());
    }
    let out_width = weight.shape[0];
    if bias.is_some_and(|bias| bias.len() != out_width) {
        return Err("linear bias dimension mismatch".into());
    }
    let x = input.to_f32()?;
    let w = weight.to_f32()?;
    let rows = x.len() / width;
    let length = rows
        .checked_mul(out_width)
        .ok_or("linear output size overflow")?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(length)
        .map_err(|_| "linear allocation failed")?;
    for row in x.chunks_exact(width) {
        for channel in 0..out_width {
            let sum: f64 = row
                .iter()
                .zip(&w[channel * width..(channel + 1) * width])
                .map(|(&x, &w)| f64::from(x) * f64::from(w))
                .sum();
            output.push((sum + f64::from(bias.map_or(0.0, |bias| bias[channel]))) as f32);
        }
    }
    let mut shape = input.shape.clone();
    *shape.last_mut().unwrap() = out_width;
    Tensor::from_f32(shape, &output)
}

pub fn rms_norm(input: &Tensor, weight: &[f32], epsilon: f64) -> Result<Tensor, String> {
    input.validate()?;
    let width = *input.shape.last().unwrap();
    if weight.len() != width || !epsilon.is_finite() || epsilon <= 0.0 {
        return Err("RMSNorm weight dimension or epsilon invalid".into());
    }
    let mut output = input.to_f32()?;
    for row in output.chunks_exact_mut(width) {
        let mean = row.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / width as f64;
        let scale = (mean + epsilon).sqrt().recip();
        for (x, &weight) in row.iter_mut().zip(weight) {
            *x = (f64::from(*x) * scale * f64::from(weight)) as f32;
        }
    }
    Tensor::from_f32(input.shape.clone(), &output)
}

/// BERT-style LayerNorm centers each token, unlike decoder RMSNorm.
pub fn layer_norm(
    input: &Tensor,
    weight: &[f32],
    bias: &[f32],
    epsilon: f64,
) -> Result<Tensor, String> {
    input.validate()?;
    let width = *input.shape.last().unwrap();
    if weight.len() != width || bias.len() != width || !epsilon.is_finite() || epsilon <= 0.0 {
        return Err("LayerNorm parameter dimensions or epsilon invalid".into());
    }
    let mut output = input.to_f32()?;
    for row in output.chunks_exact_mut(width) {
        let mean = row.iter().map(|value| f64::from(*value)).sum::<f64>() / width as f64;
        let variance = row
            .iter()
            .map(|value| (f64::from(*value) - mean).powi(2))
            .sum::<f64>()
            / width as f64;
        let scale = (variance + epsilon).sqrt().recip();
        for ((value, weight), bias) in row.iter_mut().zip(weight).zip(bias) {
            *value =
                ((f64::from(*value) - mean) * scale * f64::from(*weight) + f64::from(*bias)) as f32;
        }
    }
    Tensor::from_f32(input.shape.clone(), &output)
}

/// Convert [batch, sequence, heads * head_dim] to attention layout.
pub fn split_heads(input: &Tensor, heads: usize) -> Result<Tensor, String> {
    input.validate()?;
    if input.shape.len() != 3 || heads == 0 || input.shape[2] % heads != 0 {
        return Err("invalid split-heads dimensions".into());
    }
    let (batch, sequence, dimension) = (input.shape[0], input.shape[1], input.shape[2] / heads);
    let values = input.to_f32()?;
    let mut output = vec![0.0; values.len()];
    for b in 0..batch {
        for s in 0..sequence {
            for h in 0..heads {
                for d in 0..dimension {
                    output[((b * heads + h) * sequence + s) * dimension + d] =
                        values[((b * sequence + s) * heads + h) * dimension + d];
                }
            }
        }
    }
    Tensor::from_f32(vec![batch, heads, sequence, dimension], &output)
}

pub fn merge_heads(input: &Tensor) -> Result<Tensor, String> {
    input.validate()?;
    if input.shape.len() != 4 {
        return Err("merge-heads needs rank four".into());
    }
    let (batch, heads, sequence, dimension) = (
        input.shape[0],
        input.shape[1],
        input.shape[2],
        input.shape[3],
    );
    let values = input.to_f32()?;
    let mut output = vec![0.0; values.len()];
    for b in 0..batch {
        for s in 0..sequence {
            for h in 0..heads {
                for d in 0..dimension {
                    output[((b * sequence + s) * heads + h) * dimension + d] =
                        values[((b * heads + h) * sequence + s) * dimension + d];
                }
            }
        }
    }
    Tensor::from_f32(vec![batch, sequence, heads * dimension], &output)
}

/// Default HF rotate_half RoPE (non-interleaved halves).
pub fn rope(input: &Tensor, offset: usize, theta: f64) -> Result<Tensor, String> {
    rope_scaled(input, offset, theta, RopeScaling::Default)
}

pub fn rope_scaled(
    input: &Tensor,
    offset: usize,
    theta: f64,
    scaling: RopeScaling,
) -> Result<Tensor, String> {
    input.validate()?;
    if input.shape.len() != 4 || input.shape[3] % 2 != 0 || !theta.is_finite() || theta <= 0.0 {
        return Err("invalid RoPE dimensions or theta".into());
    }
    let (sequence, dimension) = (input.shape[2], input.shape[3]);
    offset
        .checked_add(sequence)
        .ok_or("RoPE position overflow")?;
    let mut values = input.to_f32()?;
    for head in values.chunks_exact_mut(sequence * dimension) {
        for (position, row) in head.chunks_exact_mut(dimension).enumerate() {
            for d in 0..dimension / 2 {
                let frequency = scaling.frequency(theta.powf(-((2 * d) as f64) / dimension as f64));
                let angle = (offset + position) as f64 * frequency;
                let (sin, cos) = angle.sin_cos();
                let (a, b) = (f64::from(row[d]), f64::from(row[d + dimension / 2]));
                row[d] = (a * cos - b * sin) as f32;
                row[d + dimension / 2] = (b * cos + a * sin) as f32;
            }
        }
    }
    Tensor::from_f32(input.shape.clone(), &values)
}

pub fn residual(a: &Tensor, b: &Tensor) -> Result<Tensor, String> {
    if a.shape != b.shape {
        return Err("residual shape mismatch".into());
    }
    let values: Vec<f32> = a
        .to_f32()?
        .into_iter()
        .zip(b.to_f32()?)
        .map(|(a, b)| a + b)
        .collect();
    Tensor::from_f32(a.shape.clone(), &values)
}

pub fn gated_mlp(
    input: &Tensor,
    gate: &Tensor,
    up: &Tensor,
    down: &Tensor,
) -> Result<Tensor, String> {
    gated_mlp_with_bias(input, gate, up, down, None, None, None)
}

pub fn gated_mlp_with_bias(
    input: &Tensor,
    gate: &Tensor,
    up: &Tensor,
    down: &Tensor,
    gate_bias: Option<&[f32]>,
    up_bias: Option<&[f32]>,
    down_bias: Option<&[f32]>,
) -> Result<Tensor, String> {
    let gate = linear(input, gate, gate_bias)?;
    let up = linear(input, up, up_bias)?;
    if gate.shape != up.shape {
        return Err("gated MLP projection shape mismatch".into());
    }
    let activated: Vec<f32> = gate
        .to_f32()?
        .into_iter()
        .zip(up.to_f32()?)
        .map(|(gate, up)| {
            // Stable SiLU avoids overflow in exp for large negative values.
            let sigmoid = if gate >= 0.0 {
                1.0 / (1.0 + (-gate).exp())
            } else {
                let e = gate.exp();
                e / (1.0 + e)
            };
            gate * sigmoid * up
        })
        .collect();
    linear(&Tensor::from_f32(gate.shape, &activated)?, down, down_bias)
}
