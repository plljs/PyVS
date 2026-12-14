//! SentenceTransformer Pooling and Normalize modules over token embeddings.
use serde_json::Value;

pub struct Pooling {
    cls: bool,
    max: bool,
    mean: bool,
    mean_sqrt: bool,
    weighted: bool,
    last: bool,
    include_prompt: bool,
}
impl Pooling {
    pub fn from_config(config: &Value) -> Result<Self, String> {
        let flag = |name: &str, default: bool| -> Result<bool, String> {
            config.get(name).map_or(Ok(default), |value| {
                value
                    .as_bool()
                    .ok_or_else(|| format!("sentence pooling {name} must be boolean"))
            })
        };
        let pooling = Self {
            cls: flag("pooling_mode_cls_token", false)?,
            max: flag("pooling_mode_max_tokens", false)?,
            mean: flag("pooling_mode_mean_tokens", true)?,
            mean_sqrt: flag("pooling_mode_mean_sqrt_len_tokens", false)?,
            weighted: flag("pooling_mode_weightedmean_tokens", false)?,
            last: flag("pooling_mode_lasttoken", false)?,
            include_prompt: flag("include_prompt", true)?,
        };
        if pooling.modes() == 0 {
            return Err("sentence pooling requires at least one mode".into());
        }
        Ok(pooling)
    }
    fn modes(&self) -> usize {
        [
            self.cls,
            self.max,
            self.mean,
            self.mean_sqrt,
            self.weighted,
            self.last,
        ]
        .into_iter()
        .filter(|enabled| *enabled)
        .count()
    }
    pub fn output_dimension(&self, hidden: usize) -> Result<usize, String> {
        hidden
            .checked_mul(self.modes())
            .ok_or_else(|| "sentence pooling dimension overflow".into())
    }
    /// One unpadded or padded sentence, row-major [sequence, hidden]. Attention
    /// mask is explicit; prompt exclusion affects pooling, not model attention.
    pub fn forward(
        &self,
        embeddings: &[f32],
        hidden: usize,
        mask: &[bool],
        prompt_length: usize,
    ) -> Result<Vec<f32>, String> {
        if hidden == 0
            || mask.is_empty()
            || mask.len().checked_mul(hidden) != Some(embeddings.len())
        {
            return Err("sentence pooling token dimensions mismatch".into());
        }
        if embeddings.iter().any(|value| !value.is_finite()) {
            return Err("sentence embeddings contain nonfinite values".into());
        }
        let active: Vec<usize> = mask
            .iter()
            .enumerate()
            .filter_map(|(index, enabled)| {
                (*enabled && (self.include_prompt || index >= prompt_length)).then_some(index)
            })
            .collect();
        let width = self.output_dimension(hidden)?;
        let mut output = Vec::with_capacity(width);
        // Concatenation order is the SentenceTransformer Pooling module order.
        if self.cls {
            output.extend_from_slice(&embeddings[..hidden]);
        }
        if self.max {
            for channel in 0..hidden {
                output.push(if active.is_empty() {
                    -1e9f32
                } else {
                    active
                        .iter()
                        .map(|index| embeddings[index * hidden + channel])
                        .fold(f32::NEG_INFINITY, f32::max)
                });
            }
        }
        for (enabled, sqrt, weighted) in [
            (self.mean, false, false),
            (self.mean_sqrt, true, false),
            (self.weighted, false, true),
        ] {
            if !enabled {
                continue;
            }
            let count: f64 = active
                .iter()
                .map(|index| if weighted { (index + 1) as f64 } else { 1.0 })
                .sum();
            let denominator = count.max(1e-9);
            let denominator = if sqrt {
                denominator.sqrt()
            } else {
                denominator
            };
            for channel in 0..hidden {
                let sum: f64 = active
                    .iter()
                    .map(|index| {
                        f64::from(embeddings[index * hidden + channel])
                            * if weighted { (index + 1) as f64 } else { 1.0 }
                    })
                    .sum();
                output.push((sum / denominator) as f32);
            }
        }
        if self.last {
            if let Some(index) = active.last() {
                output.extend_from_slice(&embeddings[index * hidden..(index + 1) * hidden]);
            } else {
                output.extend(std::iter::repeat_n(0.0, hidden));
            }
        }
        Ok(output)
    }
}

/// SentenceTransformer Normalize uses L2 normalization with epsilon=1e-12.
pub fn normalize(embedding: &mut [f32]) -> Result<(), String> {
    if embedding.iter().any(|value| !value.is_finite()) {
        return Err("sentence normalization requires finite values".into());
    }
    let norm = embedding
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>()
        .sqrt()
        .max(1e-12);
    for value in embedding {
        *value = (f64::from(*value) / norm) as f32;
    }
    Ok(())
}
