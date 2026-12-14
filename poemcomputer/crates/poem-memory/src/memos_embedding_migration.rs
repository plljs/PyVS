//! Small, explicit re-embedding primitive used by local storage adapters.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingVersion {
    pub model: String,
    pub version: String,
    pub dimension: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReembeddedItem<T> {
    pub item: T,
    pub vector: Vec<f64>,
    pub embedding: EmbeddingVersion,
}

pub fn reembed<T: Clone>(
    items: &[T],
    texts: &[String],
    embedding: EmbeddingVersion,
    embed: impl Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<ReembeddedItem<T>>, String> {
    if items.len() != texts.len() {
        return Err("embedding migration item/text count mismatch".into());
    }
    if embedding.model.trim().is_empty()
        || embedding.version.trim().is_empty()
        || embedding.dimension == 0
    {
        return Err("embedding migration metadata is invalid".into());
    }
    let vectors = embed(texts)?;
    if vectors.len() != items.len() {
        return Err("embedding provider returned an unexpected item count".into());
    }
    if vectors
        .iter()
        .any(|vector| vector.len() != embedding.dimension)
    {
        return Err("embedding provider returned an unexpected dimension".into());
    }
    Ok(items
        .iter()
        .cloned()
        .zip(vectors)
        .map(|(item, vector)| ReembeddedItem {
            item,
            vector,
            embedding: embedding.clone(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reembed_preserves_order_and_metadata() {
        let result = reembed(
            &["a", "b"],
            &["one".into(), "two".into()],
            EmbeddingVersion {
                model: "bge-small-zh".into(),
                version: "1".into(),
                dimension: 2,
            },
            |_| Ok(vec![vec![1.0, 0.0], vec![0.0, 1.0]]),
        )
        .unwrap();
        assert_eq!(result[0].item, "a");
        assert_eq!(result[1].embedding.dimension, 2);
    }
}
