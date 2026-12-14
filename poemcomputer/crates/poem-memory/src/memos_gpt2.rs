//! GPT-2 byte-level BPE token counting, with bundled OpenAI merge ranks.
use std::{collections::HashMap, sync::LazyLock};
static PATTERN: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::Regex::new(
        r"'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+(?!\S)|\s+",
    )
    .unwrap()
});
static RANKS: LazyLock<HashMap<(String, String), usize>> = LazyLock::new(|| {
    poem_runtime_data::read_data_string("gpt2/vocab.bpe")
        .unwrap_or_else(|error| panic!("{error}"))
        .lines()
        .skip(1)
        .enumerate()
        .filter_map(|(rank, line)| {
            let mut parts = line.split_whitespace();
            Some(((parts.next()?.into(), parts.next()?.into()), rank))
        })
        .collect()
});
static BYTES: LazyLock<[char; 256]> = LazyLock::new(|| {
    let mut result = ['\0'; 256];
    let mut extra = 256;
    for byte in 0..256 {
        let visible = (33..=126).contains(&byte)
            || (161..=172).contains(&byte)
            || (174..=255).contains(&byte);
        result[byte] = char::from_u32(if visible {
            byte as u32
        } else {
            let value = extra;
            extra += 1;
            value
        })
        .unwrap();
    }
    result
});
static VOCAB: LazyLock<HashMap<String, u32>> = LazyLock::new(|| {
    serde_json::from_str(
        &poem_runtime_data::read_data_string("gpt2/encoder.json")
            .unwrap_or_else(|error| panic!("{error}")),
    )
    .expect("bundled GPT-2 vocabulary")
});
static DECODER: LazyLock<HashMap<u32, String>> =
    LazyLock::new(|| VOCAB.iter().map(|(word, id)| (*id, word.clone())).collect());
static BYTE_DECODER: LazyLock<HashMap<char, u8>> = LazyLock::new(|| {
    BYTES
        .iter()
        .enumerate()
        .map(|(byte, ch)| (*ch, byte as u8))
        .collect()
});
/// Encode with the GPT-2 vocabulary, retaining explicit end-of-text tokens.
pub fn encode(text: &str) -> Result<Vec<u32>, String> {
    let mut ids = Vec::new();
    for (index, part) in text.split("<|endoftext|>").enumerate() {
        if index > 0 {
            ids.push(50256);
        }
        visit_ordinary(part, |word| {
            for piece in word {
                ids.push(*VOCAB.get(piece).ok_or("GPT-2 vocabulary piece missing")?);
            }
            Ok(())
        })?;
    }
    Ok(ids)
}
/// Decode byte-level tokens; incomplete UTF-8 sequences use replacement characters.
pub fn decode(ids: &[u32]) -> Result<String, String> {
    let mut bytes = Vec::new();
    for id in ids {
        let word = DECODER
            .get(id)
            .ok_or_else(|| format!("Unknown GPT-2 token ID: {id}"))?;
        for ch in word.chars() {
            bytes.push(*BYTE_DECODER.get(&ch).ok_or("GPT-2 byte mapping missing")?);
        }
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
pub fn count(text: &str) -> Result<usize, String> {
    let mut total = 0usize;
    for (index, part) in text.split("<|endoftext|>").enumerate() {
        if index > 0 {
            total = total.checked_add(1).ok_or("GPT-2 token count overflow")?;
        }
        total = total
            .checked_add(count_ordinary(part)?)
            .ok_or("GPT-2 token count overflow")?;
    }
    Ok(total)
}
fn count_ordinary(text: &str) -> Result<usize, String> {
    let mut total = 0usize;
    visit_ordinary(text, |word| {
        total = total
            .checked_add(word.len())
            .ok_or("GPT-2 token count overflow")?;
        Ok(())
    })?;
    Ok(total)
}
fn visit_ordinary(
    text: &str,
    mut visit: impl FnMut(&[String]) -> Result<(), String>,
) -> Result<(), String> {
    for matched in PATTERN.find_iter(text) {
        let token = matched
            .map_err(|_| "GPT-2 regex tokenization failed")?
            .as_str();
        let mut word = token
            .bytes()
            .map(|byte| BYTES[byte as usize].to_string())
            .collect::<Vec<_>>();
        loop {
            let pair = word
                .windows(2)
                .filter_map(|pair| {
                    RANKS
                        .get(&(pair[0].clone(), pair[1].clone()))
                        .map(|rank| (*rank, (pair[0].clone(), pair[1].clone())))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, pair)| pair);
            let Some((first, second)) = pair else {
                break;
            };
            let mut next = Vec::new();
            let mut pos = 0;
            while pos < word.len() {
                if pos + 1 < word.len() && word[pos] == first && word[pos + 1] == second {
                    next.push(format!("{first}{second}"));
                    pos += 2;
                } else {
                    next.push(word[pos].clone());
                    pos += 1;
                }
            }
            word = next;
        }
        visit(&word)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_reference_counts() {
        for (text, expected) in [
            ("", 0),
            ("hello", 1),
            ("Hello world!", 3),
            ("I'm a student.", 5),
            ("😀", 2),
        ] {
            assert_eq!(count(text).unwrap(), expected, "{text}");
        }
        assert_eq!(RANKS.len(), 50000);
    }
    #[test]
    fn independent_huggingface_reference_counts() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../third_party/gpt2/count-fixtures.json")).unwrap();
        for fixture in fixtures.as_array().unwrap() {
            assert_eq!(
                count(fixture["text"].as_str().unwrap()).unwrap(),
                fixture["count"].as_u64().unwrap() as usize,
                "{}",
                fixture["text"]
            );
        }
    }
}
#[cfg(test)]
mod codec_tests {
    use super::*;
    #[test]
    fn independent_reference_ids_and_roundtrip() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../third_party/gpt2/count-fixtures.json")).unwrap();
        assert_eq!(VOCAB.len(), 50257);
        assert_eq!(DECODER.len(), VOCAB.len());
        for fixture in fixtures.as_array().unwrap() {
            let text = fixture["text"].as_str().unwrap();
            let ids = encode(text).unwrap();
            let expected: Vec<u32> = serde_json::from_value(fixture["ids"].clone()).unwrap();
            assert_eq!(ids, expected, "{text}");
            assert_eq!(ids.len(), count(text).unwrap());
            assert_eq!(decode(&ids).unwrap(), fixture["decoded"].as_str().unwrap());
            assert_eq!(decode(&ids).unwrap(), text);
        }
    }
    #[test]
    fn invalid_id_and_partial_utf8() {
        assert!(decode(&[50257]).unwrap_err().contains("50257"));
        let ids = encode("😀").unwrap();
        assert_eq!(decode(&ids[..1]).unwrap(), "�");
        assert_eq!(decode(&[]).unwrap(), "");
    }
}
