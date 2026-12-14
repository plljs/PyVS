//! Native message splitting from MemOS preference Splitter.
//! File parsing and tokenizer chunking are separate, unfinished components.
use serde_json::Value;

pub fn build_qa_pairs(messages: &[Value]) -> Result<Vec<Vec<Value>>, String> {
    let mut pairs = Vec::new();
    let mut current = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .ok_or("preference message requires a string role")?;
        match role {
            "user" => current.push(message.clone()),
            "assistant" if !current.is_empty() => {
                current.push(message.clone());
                pairs.push(std::mem::take(&mut current));
            }
            _ => {}
        }
    }
    Ok(pairs)
}
pub fn split_lookback(
    messages: &[Value],
    lookback_turns: usize,
) -> Result<Vec<Vec<Value>>, String> {
    let pairs = build_qa_pairs(messages)?;
    Ok((0..pairs.len())
        .map(|index| {
            let start = (index + 1).saturating_sub(lookback_turns);
            pairs[start..index + 1].iter().flatten().cloned().collect()
        })
        .collect())
}
pub fn split_overlap(messages: &[Value]) -> Vec<Vec<Value>> {
    let mut chunks = Vec::new();
    let mut current = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        current.push(message.clone());
        if current.len() >= 10 {
            let context = if index + 1 < messages.len() {
                current[current.len() - 2..].to_vec()
            } else {
                Vec::new()
            };
            chunks.push(std::mem::replace(&mut current, context));
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}
pub enum MessageSplitMode {
    Lookback { turns: usize },
    Overlap,
}
pub fn split_messages(
    messages: &[Value],
    mode: MessageSplitMode,
) -> Result<Vec<Vec<Value>>, String> {
    match mode {
        MessageSplitMode::Lookback { turns } => split_lookback(messages, turns),
        MessageSplitMode::Overlap => Ok(split_overlap(messages)),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn memos_preference_qa_lookback_and_overlap() {
        let messages = vec![
            json!({"role":"assistant","content":"orphan"}),
            json!({"role":"system","content":"system"}),
            json!({"role":"user","content":"one"}),
            json!({"role":"user","content":"two"}),
            json!({"role":"tool","content":"tool"}),
            json!({"role":"assistant","content":"answer"}),
            json!({"role":"user","content":"three"}),
            json!({"role":"assistant","content":"reply"}),
            json!({"role":"user","content":"unfinished"}),
        ];
        let pairs = build_qa_pairs(&messages).unwrap();
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].len(), 3);
        assert_eq!(pairs[0][0]["content"], "one");
        assert_eq!(split_lookback(&messages, 1).unwrap(), pairs);
        let lookback = split_lookback(&messages, 2).unwrap();
        assert_eq!(lookback[1].len(), 5);
        assert_eq!(
            split_lookback(&messages, 0).unwrap(),
            vec![Vec::<Value>::new(), Vec::new()]
        );
        assert!(build_qa_pairs(&[json!({"content":"missing"})]).is_err());
        for length in [0, 1, 9, 10, 11, 18, 19, 26] {
            let data: Vec<Value> = (0..length)
                .map(|i| json!({"role":"user","content":i}))
                .collect();
            let chunks = split_overlap(&data);
            assert!(chunks.iter().all(|chunk| chunk.len() <= 10));
            if length > 0 {
                assert_eq!(chunks.last().unwrap().last().unwrap(), data.last().unwrap());
            }
            for adjacent in chunks.windows(2) {
                assert_eq!(&adjacent[0][adjacent[0].len() - 2..], &adjacent[1][..2]);
            }
        }
    }
}
