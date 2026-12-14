//! 条目文本的多段补丁。
//!
//! 一条大消息每次保存通常只在几处变化（尾部追加工具结果、时间戳、状态）。
//! 这里把「旧文本 -> 新文本」表示为若干个替换区间，写盘量与变化量成正比，
//! 而不是与整条消息的大小成正比。
//!
//! 正确性不依赖 diff 的质量：调用方必须用 [`apply`] 校验 `apply(old, diff(old, new)) == new`，
//! 校验不通过就退回完整快照。

use serde::{Deserialize, Serialize};

/// 把旧文本的字节区间 `start..end` 替换为 `text`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hunk {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// 重新同步时用于定位的锚点长度（字节）。
const ANCHOR_LEN: usize = 32;
/// 单个条目最多记录的区间数；超过后把剩余部分合并为最后一个区间。
const MAX_HUNKS: usize = 64;
/// 在变化区域之后依次尝试的偏移，用来越过「旧文本被改写」的区域。
const STEPS: [usize; 8] = [0, 16, 64, 256, 1024, 4096, 16384, 65536];

fn floor_boundary(s: &str, index: usize) -> usize {
    let mut index = index.min(s.len());
    while !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_boundary(s: &str, index: usize) -> usize {
    let mut index = index.min(s.len());
    while !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

/// 严格大于 `index` 的下一个字符边界（到末尾时返回长度）。
fn next_boundary(s: &str, index: usize) -> usize {
    ceil_boundary(s, (index + 1).min(s.len()))
}

/// 在 `(i, j)` 处两文本已经不一致。寻找下一个能重新对齐的位置 `(i2, j2)`，
/// 使得 `old[i..i2]` 被 `new[j..j2]` 替换后，后面的内容可以继续逐字节对齐。
fn resync(old: &str, new: &str, i: usize, j: usize) -> Option<(usize, usize)> {
    for &step in &STEPS {
        // (a) 取旧文本里的锚点，到新文本中查找：新文本在此处插入或改写了内容。
        let a = ceil_boundary(old, i + step);
        if a < old.len() {
            let end = floor_boundary(old, (a + ANCHOR_LEN).min(old.len()));
            if end > a {
                let from = if step == 0 { next_boundary(new, j) } else { j };
                if from <= new.len() {
                    if let Some(pos) = new[from..].find(&old[a..end]) {
                        return Some((a, from + pos));
                    }
                }
            }
        }
        // (b) 取新文本里的锚点，到旧文本中查找：新文本在此处删除了内容。
        let b = ceil_boundary(new, j + step);
        if b < new.len() {
            let end = floor_boundary(new, (b + ANCHOR_LEN).min(new.len()));
            if end > b {
                let from = if step == 0 { next_boundary(old, i) } else { i };
                if from <= old.len() {
                    if let Some(pos) = old[from..].find(&new[b..end]) {
                        return Some((from + pos, b));
                    }
                }
            }
        }
    }
    None
}

/// 计算把 `old` 变成 `new` 的区间列表（按 `old` 中的位置升序、互不重叠）。
pub(crate) fn diff(old: &str, new: &str) -> Vec<Hunk> {
    let (ob, nb) = (old.as_bytes(), new.as_bytes());
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        while i < ob.len() && j < nb.len() && ob[i] == nb[j] {
            i += 1;
            j += 1;
        }
        // 相同的字节可能停在多字节字符中间；两边前缀字节相同，因此一起回退到边界。
        while i > 0 && !old.is_char_boundary(i) {
            i -= 1;
            j -= 1;
        }
        if i == ob.len() && j == nb.len() {
            break;
        }
        if i == ob.len() {
            hunks.push(Hunk {
                start: i,
                end: i,
                text: new[j..].to_string(),
            });
            break;
        }
        if j == nb.len() {
            hunks.push(Hunk {
                start: i,
                end: ob.len(),
                text: String::new(),
            });
            break;
        }
        if hunks.len() + 1 >= MAX_HUNKS {
            hunks.push(Hunk {
                start: i,
                end: ob.len(),
                text: new[j..].to_string(),
            });
            break;
        }
        match resync(old, new, i, j) {
            Some((i2, j2)) => {
                hunks.push(Hunk {
                    start: i,
                    end: i2,
                    text: new[j..j2].to_string(),
                });
                i = i2;
                j = j2;
            }
            None => {
                hunks.push(Hunk {
                    start: i,
                    end: ob.len(),
                    text: new[j..].to_string(),
                });
                break;
            }
        }
    }
    hunks
}

/// 把区间列表应用到 `old` 上。区间必须升序、互不重叠、落在字符边界内，否则报错。
pub(crate) fn apply(old: &str, hunks: &[Hunk]) -> Result<String, String> {
    let mut out = String::with_capacity(old.len());
    let mut pos = 0usize;
    for hunk in hunks {
        if hunk.start < pos
            || hunk.end < hunk.start
            || hunk.end > old.len()
            || !old.is_char_boundary(hunk.start)
            || !old.is_char_boundary(hunk.end)
        {
            return Err("invalid patch hunk".to_string());
        }
        out.push_str(&old[pos..hunk.start]);
        out.push_str(&hunk.text);
        pos = hunk.end;
    }
    out.push_str(&old[pos..]);
    Ok(out)
}

/// 区间列表序列化后的近似字节数，用来和完整重写比较。
pub(crate) fn encoded_size(hunks: &[Hunk]) -> usize {
    hunks.iter().map(|hunk| hunk.text.len() + 32).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(old: &str, new: &str) -> Vec<Hunk> {
        let hunks = diff(old, new);
        assert_eq!(apply(old, &hunks).unwrap(), new, "old={old:?} new={new:?}");
        hunks
    }

    #[test]
    fn identical_texts_need_no_hunks() {
        assert!(roundtrip("same", "same").is_empty());
        assert!(roundtrip("", "").is_empty());
    }

    #[test]
    fn handles_insert_delete_replace_and_empty_sides() {
        roundtrip("", "new");
        roundtrip("old", "");
        roundtrip("abc", "abXc");
        roundtrip("abXc", "abc");
        roundtrip("abcdef", "abZZZef");
        roundtrip("abc", "xyz");
        roundtrip("prefix", "prefix and more");
        roundtrip("prefix and more", "prefix");
    }

    #[test]
    fn handles_multibyte_text_without_splitting_characters() {
        roundtrip("你好世界，今天很好", "你好世界，今天不错");
        roundtrip("你好", "你们");
        roundtrip("a你b", "a我b");
        roundtrip("😀😀😀", "😀😃😀");
        roundtrip("拒绝访问。", "拒绝访问！！");
    }

    #[test]
    fn scattered_edits_produce_small_patches() {
        let mut old = String::new();
        for i in 0..4000 {
            old.push_str(&format!(
                "line {i}: some stable body text for the message\n"
            ));
        }
        let mut new = old.clone();
        new.insert_str(1000, "<<inserted at one place>>");
        let mid = new.len() / 2;
        new.replace_range(mid..mid + 5, "REPLACED-DIFFERENT-LENGTH");
        new.push_str("\nappended tail");
        let hunks = roundtrip(&old, &new);
        assert!(hunks.len() <= 4, "got {} hunks", hunks.len());
        assert!(encoded_size(&hunks) < old.len() / 50);
    }

    #[test]
    fn pseudo_random_mutations_always_roundtrip() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let alphabet: Vec<char> = "ab你好 \n\"{}:,😀".chars().collect();
        for _ in 0..300 {
            let len = (next() % 400) as usize;
            let old: String = (0..len)
                .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                .collect();
            let mut chars: Vec<char> = old.chars().collect();
            for _ in 0..(next() % 6) {
                if chars.is_empty() {
                    chars.push('x');
                    continue;
                }
                let at = (next() % chars.len() as u64) as usize;
                match next() % 3 {
                    0 => chars.insert(at, alphabet[(next() % alphabet.len() as u64) as usize]),
                    1 => {
                        chars.remove(at);
                    }
                    _ => chars[at] = alphabet[(next() % alphabet.len() as u64) as usize],
                }
            }
            let new: String = chars.into_iter().collect();
            roundtrip(&old, &new);
        }
    }

    #[test]
    fn apply_rejects_invalid_hunks() {
        let bad = |hunks: Vec<Hunk>| apply("hello", &hunks).is_err();
        assert!(bad(vec![Hunk {
            start: 3,
            end: 9,
            text: String::new()
        }]));
        assert!(bad(vec![Hunk {
            start: 3,
            end: 2,
            text: String::new()
        }]));
        assert!(bad(vec![
            Hunk {
                start: 2,
                end: 4,
                text: String::new()
            },
            Hunk {
                start: 1,
                end: 3,
                text: String::new()
            },
        ]));
        assert!(
            apply(
                "你",
                &[Hunk {
                    start: 1,
                    end: 3,
                    text: String::new()
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn many_changes_collapse_into_a_bounded_number_of_hunks() {
        let old: String = (0..500).map(|i| format!("a{i};")).collect();
        let new: String = (0..500).map(|i| format!("b{i};")).collect();
        let hunks = roundtrip(&old, &new);
        assert!(hunks.len() <= MAX_HUNKS);
    }
}
