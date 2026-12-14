//! Native default TF-IDF duplicate and language-aware short-memory filters.
use std::collections::BTreeMap;
pub struct SimilaritySelection {
    pub indices: Vec<usize>,
    pub failure: Option<String>,
}
fn tokens(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| word.chars().count() >= 2)
        .map(str::to_owned)
        .collect()
}
pub fn similar_indices(texts: &[String], threshold: f64) -> SimilaritySelection {
    let result = (|| {
        if !threshold.is_finite() || !(0.0..=1.0).contains(&threshold) {
            return Err("invalid similarity threshold".to_string());
        }
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let mut documents = Vec::new();
        let mut frequencies = BTreeMap::<String, usize>::new();
        for text in texts {
            let mut counts = BTreeMap::<String, f64>::new();
            for token in tokens(text) {
                *counts.entry(token).or_default() += 1.0;
            }
            for token in counts.keys() {
                *frequencies.entry(token.clone()).or_default() += 1;
            }
            documents.push(counts);
        }
        if frequencies.is_empty() {
            return Err("empty TF-IDF vocabulary; original memories retained".into());
        }
        for counts in &mut documents {
            let mut norm = 0.0;
            for (token, value) in counts.iter_mut() {
                // sklearn defaults: raw term frequency, smooth_idf, L2 normalization.
                *value *=
                    ((1.0 + texts.len() as f64) / (1.0 + frequencies[token] as f64)).ln() + 1.0;
                norm += *value * *value;
            }
            let norm = norm.sqrt();
            if norm > 0.0 {
                for value in counts.values_mut() {
                    *value /= norm;
                }
            }
        }
        let mut keep = vec![true; texts.len()];
        for i in 0..documents.len() {
            if !keep[i] {
                continue;
            }
            for j in i + 1..documents.len() {
                if keep[j] {
                    let score = documents[i]
                        .iter()
                        .map(|(token, value)| value * documents[j].get(token).unwrap_or(&0.0))
                        .sum::<f64>();
                    if score >= threshold {
                        keep[j] = false;
                    }
                }
            }
        }
        Ok(keep
            .into_iter()
            .enumerate()
            .filter_map(|(index, keep)| keep.then_some(index))
            .collect())
    })();
    match result {
        Ok(indices) => SimilaritySelection {
            indices,
            failure: None,
        },
        Err(failure) => SimilaritySelection {
            indices: (0..texts.len()).collect(),
            failure: Some(failure),
        },
    }
}
pub fn meets_minimum_length(text: &str, minimum: usize) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    let length = if text.chars().all(|c| c.is_ascii() || c.is_whitespace()) {
        text.split_whitespace().count()
    } else {
        text.chars().count()
    };
    length >= minimum
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tfidf_preserves_first_duplicate_and_handles_empty_vocabulary() {
        let texts = vec![
            "Tea coffee".into(),
            "tea COFFEE".into(),
            "rust compiler".into(),
        ];
        let selection = similar_indices(&texts, 0.75);
        assert!(selection.failure.is_none());
        assert_eq!(selection.indices, vec![0, 2]);
        let selection = similar_indices(&["a!".into(), "b?".into()], 0.75);
        assert!(selection.failure.is_some());
        assert_eq!(selection.indices, vec![0, 1]);
        assert_eq!(similar_indices(&texts, 0.0).indices, vec![0]);
        assert!(similar_indices(&texts, f64::NAN).failure.is_some());
        assert!(meets_minimum_length("one two three", 3));
        assert!(!meets_minimum_length("one two", 3));
        assert!(meets_minimum_length("中文测试", 4));
        assert!(meets_minimum_length("tea中文", 5));
        assert!(!meets_minimum_length(" ", 0));
    }
}
