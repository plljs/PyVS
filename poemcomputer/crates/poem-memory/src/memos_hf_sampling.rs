//! Native single-sequence HF logits selection. Tensor execution is separate.
use rand::Rng;

/// Matches the processor order used by upstream HFLLM: temperature, top-k,
/// then nucleus filtering. Greedy decoding does not apply sampling processors.
pub fn select_token(
    logits: &[f64],
    config: &poem_config::memos_llm::BaseLlmConfig,
    do_sample: bool,
    rng: &mut impl Rng,
) -> Result<usize, String> {
    select_token_with_generation_config(logits, config, do_sample, &serde_json::Value::Null, rng)
}

/// Full model.generate additionally inherits model-local sampling warpers.
pub fn select_token_with_generation_config(
    logits: &[f64],
    config: &poem_config::memos_llm::BaseLlmConfig,
    do_sample: bool,
    generation: &serde_json::Value,
    rng: &mut impl Rng,
) -> Result<usize, String> {
    if logits.is_empty()
        || logits
            .iter()
            .any(|value| value.is_nan() || *value == f64::INFINITY)
    {
        return Err("HF logits must be nonempty and contain no NaN or positive infinity".into());
    }
    let best = logits
        .iter()
        .enumerate()
        .fold(
            None,
            |best: Option<(usize, f64)>, (index, &value)| match best {
                Some((_, current)) if current >= value => best,
                _ => Some((index, value)),
            },
        )
        .unwrap();
    if !best.1.is_finite() {
        return Err("HF logits have no finite candidate".into());
    }
    if !do_sample {
        return Ok(best.0);
    }
    if !config.temperature.is_finite() || config.temperature <= 0.0 {
        return Err("HF sampling temperature must be finite and positive".into());
    }
    if !config.top_p.is_finite() {
        return Err("HF top_p must be finite".into());
    }
    let mut filtered: Vec<f64> = logits
        .iter()
        .map(|value| value / config.temperature)
        .collect();
    if filtered.iter().any(|value| *value == f64::INFINITY) {
        return Err("HF temperature scaling overflowed".into());
    }
    if config.top_k > 0 {
        let k = usize::try_from(config.top_k)
            .unwrap_or(usize::MAX)
            .min(filtered.len());
        let mut ordered = filtered.clone();
        ordered.sort_by(|a, b| b.total_cmp(a));
        let threshold = ordered[k - 1];
        // Transformers masks values below the kth logit, retaining ties.
        for value in &mut filtered {
            if *value < threshold {
                *value = f64::NEG_INFINITY;
            }
        }
    }
    // Upstream only constructs TopPLogitsWarper for 0 < p < 1.
    if config.top_p > 0.0 && config.top_p < 1.0 {
        let probabilities = softmax(&filtered)?;
        let mut indices: Vec<usize> = (0..filtered.len()).collect();
        indices.sort_by(|&a, &b| filtered[a].total_cmp(&filtered[b]));
        let mut cumulative = 0.0;
        for &index in indices.iter().take(indices.len() - 1) {
            cumulative += probabilities[index];
            if cumulative <= 1.0 - config.top_p {
                filtered[index] = f64::NEG_INFINITY;
            }
        }
    }
    apply_inherited_warpers(&mut filtered, generation)?;
    let probabilities = softmax(&filtered)?;
    let draw = rng.r#gen::<f64>();
    let mut cumulative = 0.0;
    let mut last = None;
    for (index, probability) in probabilities.into_iter().enumerate() {
        if probability == 0.0 {
            continue;
        }
        last = Some(index);
        cumulative += probability;
        if draw < cumulative {
            return Ok(index);
        }
    }
    // Floating-point summation can finish just below one.
    last.ok_or_else(|| "HF sampling has no candidate".into())
}

fn apply_inherited_warpers(logits: &mut [f64], config: &serde_json::Value) -> Result<(), String> {
    let parameter = |name: &str, default: f64| -> Result<f64, String> {
        config
            .get(name)
            .filter(|value| !value.is_null())
            .map_or(Ok(default), |value| {
                value
                    .as_f64()
                    .filter(|value| value.is_finite() && *value >= 0.0 && *value <= 1.0)
                    .ok_or_else(|| format!("HF {name} must be between zero and one"))
            })
    };
    let min_p = parameter("min_p", 0.0)?;
    if min_p > 0.0 {
        let probabilities = softmax(logits)?;
        let threshold = probabilities.iter().copied().fold(0.0, f64::max) * min_p;
        for (score, probability) in logits.iter_mut().zip(probabilities) {
            if probability < threshold {
                *score = f64::NEG_INFINITY;
            }
        }
    }
    let typical = parameter("typical_p", 1.0)?;
    if typical < 1.0 {
        if typical <= 0.0 {
            return Err("HF typical_p must be positive".into());
        }
        let probabilities = softmax(logits)?;
        let entropy: f64 = probabilities
            .iter()
            .filter(|p| **p > 0.0)
            .map(|p| -p * p.ln())
            .sum();
        let distances: Vec<f64> = probabilities
            .iter()
            .map(|p| {
                if *p > 0.0 {
                    (-p.ln() - entropy).abs()
                } else {
                    f64::INFINITY
                }
            })
            .collect();
        let mut indices: Vec<usize> = (0..logits.len()).collect();
        indices.sort_by(|a, b| distances[*a].total_cmp(&distances[*b]));
        let mut cumulative = 0.0;
        let mut threshold = distances[indices[0]];
        for index in indices {
            threshold = distances[index];
            cumulative += probabilities[index];
            if cumulative >= typical {
                break;
            }
        }
        for (score, distance) in logits.iter_mut().zip(distances) {
            if distance > threshold {
                *score = f64::NEG_INFINITY;
            }
        }
    }
    for name in ["epsilon_cutoff", "eta_cutoff"] {
        let cutoff = parameter(name, 0.0)?;
        if cutoff == 0.0 {
            continue;
        }
        if cutoff >= 1.0 {
            return Err(format!("HF {name} must be less than one"));
        }
        let probabilities = softmax(logits)?;
        let entropy: f64 = probabilities
            .iter()
            .filter(|p| **p > 0.0)
            .map(|p| -p * p.ln())
            .sum();
        let threshold = if name == "eta_cutoff" {
            cutoff.min(cutoff.sqrt() * (-entropy).exp())
        } else {
            cutoff
        };
        let maximum = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        // Keep at least the highest-scoring token (including tied maxima).
        for (score, probability) in logits.iter_mut().zip(probabilities) {
            if probability < threshold && *score < maximum {
                *score = f64::NEG_INFINITY;
            }
        }
    }
    Ok(())
}

fn softmax(logits: &[f64]) -> Result<Vec<f64>, String> {
    let maximum = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !maximum.is_finite() {
        return Err("HF sampling has no finite candidate".into());
    }
    let mut values: Vec<f64> = logits.iter().map(|value| (value - maximum).exp()).collect();
    let sum: f64 = values.iter().sum();
    if !sum.is_finite() || sum <= 0.0 {
        return Err("HF sampling normalization failed".into());
    }
    for value in &mut values {
        *value /= sum;
    }
    Ok(values)
}
