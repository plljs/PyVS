//! Native CPU scaled dot-product attention with grouped-query KV reuse.
use crate::memos_hf_cache::{Layer, Tensor};

/// Input layout is [batch, heads, sequence, head_dim]. New K/V must already
/// include rotary positional encoding. Past and new tensors concatenate at -2.
pub fn forward(
    query: &Tensor,
    keys: &Tensor,
    values: &Tensor,
    past: Option<&Layer>,
) -> Result<(Tensor, Layer), String> {
    forward_windowed(query, keys, values, past, None)
}

/// Retain full KV history so rotary positions remain absolute. The window
/// limits visible keys, independently for each query in a prefill batch.
pub fn forward_windowed(
    query: &Tensor,
    keys: &Tensor,
    values: &Tensor,
    past: Option<&Layer>,
    window: Option<usize>,
) -> Result<(Tensor, Layer), String> {
    attention(query, keys, values, past, window, None, false)
}

/// Encoder self-attention is bidirectional, with a per-batch key padding mask.
/// The mask is row-major [batch, sequence]; padded query positions may still
/// produce outputs, matching BERT, and are excluded later during pooling.
pub fn forward_encoder(
    query: &Tensor,
    keys: &Tensor,
    values: &Tensor,
    mask: &[bool],
) -> Result<Tensor, String> {
    attention(query, keys, values, None, None, Some(mask), true).map(|result| result.0)
}

fn attention(
    query: &Tensor,
    keys: &Tensor,
    values: &Tensor,
    past: Option<&Layer>,
    window: Option<usize>,
    mask: Option<&[bool]>,
    bidirectional: bool,
) -> Result<(Tensor, Layer), String> {
    if window == Some(0) {
        return Err("attention sliding window must be positive".into());
    }
    for tensor in [query, keys, values] {
        tensor.validate()?;
        if tensor.shape.len() != 4 {
            return Err("attention expects rank-four Q/K/V".into());
        }
    }
    if keys.shape != values.shape || keys.dtype != values.dtype {
        return Err("attention K/V layout mismatch".into());
    }
    let [batch, heads, sequence, dimension]: [usize; 4] = query.shape.clone().try_into().unwrap();
    let kv_heads = keys.shape[1];
    if keys.shape[0] != batch
        || keys.shape[2] != sequence
        || keys.shape[3] != dimension
        || heads % kv_heads != 0
    {
        return Err("attention query and KV dimensions are incompatible".into());
    }
    if let Some(mask) = mask {
        if batch.checked_mul(sequence) != Some(mask.len()) {
            return Err("encoder attention mask dimensions mismatch".into());
        }
        if mask
            .chunks_exact(sequence)
            .any(|row| !row.iter().any(|enabled| *enabled))
        {
            return Err("encoder attention requires a visible token in each sentence".into());
        }
    }
    let cache = match past {
        Some(past) => Layer {
            keys: Tensor::concat_sequence(&[&past.keys, keys])?,
            values: Tensor::concat_sequence(&[&past.values, values])?,
        },
        None => Layer {
            keys: keys.clone(),
            values: values.clone(),
        },
    };
    if cache.keys.shape != cache.values.shape {
        return Err("attention past K/V layout mismatch".into());
    }
    let total_sequence = cache.keys.shape[2];
    let offset = total_sequence - sequence;
    let q = query.to_f32()?;
    let k = cache.keys.to_f32()?;
    let v = cache.values.to_f32()?;
    if q.iter().chain(&k).chain(&v).any(|value| !value.is_finite()) {
        return Err("attention Q/K/V contains non-finite values".into());
    }
    let mut output = vec![0.0f32; q.len()];
    let scale = 1.0 / (dimension as f64).sqrt();
    let groups = heads / kv_heads;
    for b in 0..batch {
        for head in 0..heads {
            let kv_head = head / groups;
            for position in 0..sequence {
                let q_start = ((b * heads + head) * sequence + position) * dimension;
                let visible = if bidirectional {
                    total_sequence
                } else {
                    offset + position + 1
                };
                let first = window.map_or(0, |window| visible.saturating_sub(window));
                let mut scores = Vec::with_capacity(visible - first);
                for key_position in first..visible {
                    if mask.is_some_and(|mask| !mask[b * sequence + key_position]) {
                        scores.push(f64::NEG_INFINITY);
                        continue;
                    }
                    let k_start =
                        ((b * kv_heads + kv_head) * total_sequence + key_position) * dimension;
                    let dot: f64 = (0..dimension)
                        .map(|d| f64::from(q[q_start + d]) * f64::from(k[k_start + d]))
                        .sum();
                    scores.push(dot * scale);
                }
                let maximum = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                for score in &mut scores {
                    *score = (*score - maximum).exp();
                }
                let normalizer: f64 = scores.iter().sum();
                if !normalizer.is_finite() || normalizer <= 0.0 {
                    return Err("attention softmax failed".into());
                }
                for d in 0..dimension {
                    let value: f64 = scores
                        .iter()
                        .enumerate()
                        .map(|(key_position, score)| {
                            let key_position = first + key_position;
                            let index = ((b * kv_heads + kv_head) * total_sequence + key_position)
                                * dimension
                                + d;
                            score / normalizer * f64::from(v[index])
                        })
                        .sum();
                    output[q_start + d] = value as f32;
                }
            }
        }
    }
    Ok((Tensor::from_f32(query.shape.clone(), &output)?, cache))
}
