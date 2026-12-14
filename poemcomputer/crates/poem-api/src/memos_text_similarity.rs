//! Character similarity algorithms used by the upstream SearchHandler MMR filter.
use std::collections::{HashMap, HashSet};
pub fn dice(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let a: HashSet<_> = a.chars().collect();
    let b: HashSet<_> = b.chars().collect();
    2.0 * a.intersection(&b).count() as f64 / (a.len() + b.len()) as f64
}
pub fn bigram(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let pairs = |s: &str| {
        s.chars()
            .collect::<Vec<_>>()
            .windows(2)
            .map(|p| (p[0], p[1]))
            .collect::<HashSet<_>>()
    };
    let a = pairs(a);
    let b = pairs(b);
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / union as f64
}
pub fn tfidf(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let counts = |s: &str| {
        let mut result = HashMap::<char, f64>::new();
        for c in s.chars() {
            *result.entry(c).or_default() += 1.0;
        }
        result
    };
    let a = counts(a);
    let b = counts(b);
    let vocab: HashSet<_> = a.keys().chain(b.keys()).copied().collect();
    let (mut dot, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for c in vocab {
        let weight = if a.contains_key(&c) && b.contains_key(&c) {
            1.0
        } else {
            1.5
        };
        let x = a.get(&c).copied().unwrap_or(0.0) * weight;
        let y = b.get(&c).copied().unwrap_or(0.0) * weight;
        dot += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa == 0.0 || bb == 0.0 {
        0.0
    } else {
        dot / (aa.sqrt() * bb.sqrt())
    }
}
pub fn combined(a: &str, b: &str) -> f64 {
    0.40 * dice(a, b) + 0.35 * tfidf(a, b) + 0.25 * bigram(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_python_text_reference() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-reranker-reference.json"
        ))
        .unwrap();
        for case in fixture["text_similarity"].as_array().unwrap() {
            let a = case["a"].as_str().unwrap();
            let b = case["b"].as_str().unwrap();
            for (name, value) in [
                ("dice", dice(a, b)),
                ("bigram", bigram(a, b)),
                ("tfidf", tfidf(a, b)),
            ] {
                assert!(
                    (value - case[name].as_f64().unwrap()).abs() < 1e-12,
                    "{name}: {case}"
                );
            }
        }
    }
}
