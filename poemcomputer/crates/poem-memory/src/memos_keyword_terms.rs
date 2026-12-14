//! Searcher weighted bilingual keyword extraction.
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

/// Python Jieba TF-IDF semantics: HMM on, upper median fallback, stable ties.
fn chinese_terms(query: &str, limit: usize) -> Vec<String> {
    static JIEBA: OnceLock<jieba_rs::Jieba> = OnceLock::new();
    static IDF: OnceLock<(HashMap<&'static str, f64>, f64)> = OnceLock::new();
    let (idf, median) = IDF.get_or_init(|| {
        let values = poem_runtime_data::read_data_static("memory/memos-keyword-idf.txt")
            .unwrap_or_else(|error| panic!("{error}"))
            .lines()
            .filter_map(|line| {
                let (word, value) = line.rsplit_once(' ')?;
                Some((word, value.parse::<f64>().ok()?))
            })
            .collect::<HashMap<_, _>>();
        let mut sorted = values.values().copied().collect::<Vec<_>>();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[sorted.len() / 2];
        (values, median)
    });
    // Jieba analyse's own English stopwords, before Searcher's larger filter.
    const STOP: &[&str] = &[
        "the", "of", "is", "and", "to", "in", "that", "we", "for", "an", "are", "by", "be", "as",
        "on", "with", "can", "if", "from", "which", "you", "it", "this", "then", "at", "have",
        "all", "not", "one", "has", "or",
    ];
    const POS: &[&str] = &[
        "n", "nr", "nrt", "ns", "nt", "nz", "vn", "v", "t", "eng", "m",
    ];
    let mut positions = HashMap::<&str, usize>::new();
    let mut terms = Vec::<(&str, usize, f64)>::new();
    let mut total = 0.0;
    for tag in JIEBA.get_or_init(jieba_rs::Jieba::new).tag(query, true) {
        if !POS.contains(&tag.tag)
            || tag.word.trim().chars().count() < 2
            || STOP.contains(&tag.word.to_lowercase().as_str())
        {
            continue;
        }
        let next = terms.len();
        let index = *positions.entry(tag.word).or_insert(next);
        if index == terms.len() {
            terms.push((tag.word, index, 0.0));
        }
        terms[index].2 += 1.0;
        total += 1.0;
    }
    if total == 0.0 {
        return Vec::new();
    }
    for (word, _, score) in &mut terms {
        *score = *score * idf.get(*word).copied().unwrap_or(*median) / total;
    }
    terms.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.1.cmp(&b.1)));
    terms
        .into_iter()
        .take(limit)
        .map(|(word, _, _)| word.to_owned())
        .collect()
}

fn is_stopword(term: &str) -> bool {
    static EXTRA: OnceLock<HashSet<String>> = OnceLock::new();
    let extra = EXTRA.get_or_init(|| {
        serde_json::from_str(
            include_str!("data/memos-search-stopwords.json").trim_start_matches('\u{feff}'),
        )
        .expect("upstream search stopwords")
    });
    let lower = term.to_lowercase();
    term.trim().is_empty()
        || crate::memos_fast_tokenizer::stopwords().contains(term)
        || crate::memos_fast_tokenizer::stopwords().contains(&lower)
        || extra.contains(term)
        || extra.contains(&lower)
}
fn normalize(term: &str) -> String {
    static ASCII: OnceLock<regex::Regex> = OnceLock::new();
    let term = term.trim();
    if ASCII
        .get_or_init(|| {
            regex::Regex::new(r"^[A-Za-z][A-Za-z0-9]*(?:[._+\-/][A-Za-z0-9]+)*$").unwrap()
        })
        .is_match(term)
    {
        term.to_lowercase()
    } else {
        term.to_owned()
    }
}
pub fn extract(query: &str) -> Vec<String> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let chinese = crate::memos_scene::detect_lang(query) == "zh";
    let limit = if query.chars().count() <= 12 {
        1
    } else if chinese {
        if query.chars().count() <= 120 { 2 } else { 3 }
    } else {
        static TOKENS: OnceLock<regex::Regex> = OnceLock::new();
        if TOKENS
            .get_or_init(|| regex::Regex::new(r"\b[a-zA-Z0-9]+\b").unwrap())
            .find_iter(query)
            .count()
            <= 8
        {
            2
        } else {
            3
        }
    };
    let ranked = if chinese {
        chinese_terms(query, limit)
    } else {
        let mut stats = HashMap::<String, (String, usize, usize)>::new();
        for (index, term) in crate::memos_fast_tokenizer::FastTokenizer::default()
            .tokenize_english(query)
            .into_iter()
            .enumerate()
        {
            let term = normalize(&term);
            if is_stopword(&term) {
                continue;
            }
            stats
                .entry(term.to_lowercase())
                .or_insert((term, index, 0))
                .2 += 1;
        }
        let score = |term: &str, count: usize| {
            count as f64 * 3.0
                + (term.chars().count().min(16) as f64) * 0.1
                + if term.chars().any(|ch| ch.is_ascii_digit()) {
                    1.0
                } else {
                    0.0
                }
                - if term.chars().count() <= 2 { 0.5 } else { 0.0 }
        };
        let mut terms = stats.into_values().collect::<Vec<_>>();
        terms.sort_by(|a, b| {
            score(&b.0, b.2)
                .total_cmp(&score(&a.0, a.2))
                .then(a.1.cmp(&b.1))
        });
        terms.into_iter().map(|(term, _, _)| term).collect()
    };
    let mut seen = HashSet::new();
    ranked
        .into_iter()
        .map(|term| normalize(&term))
        .filter(|term| !is_stopword(term) && seen.insert(term.to_lowercase()))
        .take(limit)
        .collect()
}
