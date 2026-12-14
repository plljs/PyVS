//! Metadata extraction used by the original Google internet retriever.
pub fn google_entities(title: &str, snippet: &str) -> Vec<String> {
    use std::sync::OnceLock;
    let combined = format!("{title} {snippet}");
    let words = combined.split_whitespace().collect::<Vec<_>>();
    let mut entities = Vec::new();
    for (i, word) in words.iter().enumerate() {
        if i > 0
            && [
                "Inc",
                "Corp",
                "LLC",
                "Ltd",
                "Company",
                "University",
                "Institute",
            ]
            .contains(word)
        {
            entities.push(format!("{} {word}", words[i - 1]));
        }
    }
    static DATES: OnceLock<regex::Regex> = OnceLock::new();
    let dates = DATES.get_or_init(|| {
        regex::Regex::new(r"\d{4}-\d{2}-\d{2}|\d{1,2}/\d{1,2}/\d{4}|\w+ \d{1,2}, \d{4}").unwrap()
    });
    entities.extend(dates.find_iter(&combined).map(|m| m.as_str().to_owned()));
    entities.truncate(5);
    entities
}
pub fn google_tags(title: &str, snippet: &str) -> Vec<String> {
    let text = format!("{title} {snippet}").to_lowercase();
    [
        "news",
        "report",
        "article",
        "study",
        "research",
        "analysis",
        "update",
        "announcement",
        "policy",
        "memo",
        "document",
    ]
    .into_iter()
    .filter(|word| text.contains(word))
    .take(10)
    .map(str::to_owned)
    .collect()
}
pub fn chinese_textrank(text: &str, top_k: usize) -> Vec<String> {
    use std::{collections::BTreeMap, sync::OnceLock};
    static JIEBA: OnceLock<jieba_rs::Jieba> = OnceLock::new();
    let tokens = JIEBA.get_or_init(jieba_rs::Jieba::new).tag(text, true);
    let valid = |i: usize| {
        matches!(tokens[i].tag, "ns" | "n" | "vn" | "v")
            && tokens[i].word.trim().chars().count() >= 2
    };
    let mut pairs = BTreeMap::<(String, String), f64>::new();
    for i in 0..tokens.len() {
        if valid(i) {
            for j in i + 1..(i + 5).min(tokens.len()) {
                if valid(j) {
                    *pairs
                        .entry((tokens[i].word.into(), tokens[j].word.into()))
                        .or_default() += 1.0;
                }
            }
        }
    }
    let mut graph = BTreeMap::<String, Vec<(String, f64)>>::new();
    for ((a, b), weight) in pairs {
        graph
            .entry(a.clone())
            .or_default()
            .push((b.clone(), weight));
        graph.entry(b).or_default().push((a, weight));
    }
    let mut scores = graph
        .keys()
        .map(|key| (key.clone(), 1.0 / graph.len().max(1) as f64))
        .collect::<BTreeMap<_, _>>();
    let totals = graph
        .iter()
        .map(|(key, edges)| (key.clone(), edges.iter().map(|(_, w)| w).sum::<f64>()))
        .collect::<BTreeMap<_, _>>();
    for _ in 0..10 {
        for (key, edges) in &graph {
            let sum = edges
                .iter()
                .map(|(target, weight)| weight / totals[target] * scores[target])
                .sum::<f64>();
            scores.insert(key.clone(), 0.15 + 0.85 * sum);
        }
    }
    let mut scores = scores.into_iter().collect::<Vec<_>>();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    scores
        .into_iter()
        .take(top_k)
        .map(|(word, _)| word)
        .collect()
}
pub fn tavily_tags(title: &str, content: &str, summary: &str) -> Vec<String> {
    if crate::memos_scene::detect_lang(summary) == "zh" {
        return chinese_textrank(summary, 3);
    }
    news_tags(title, content, summary, "tavily_search", 3)
}
pub fn news_tags(
    title: &str,
    content: &str,
    summary: &str,
    source: &str,
    limit: usize,
) -> Vec<String> {
    let text = format!("{title} {content} {summary}").to_lowercase();
    let mut tags = vec![source.into(), "news".into()];
    for (category, words) in [
        (
            "economy",
            &[
                "economy",
                "GDP",
                "growth",
                "production",
                "industry",
                "investment",
                "consumption",
                "market",
                "trade",
                "finance",
            ][..],
        ),
        (
            "politics",
            &[
                "politics",
                "government",
                "policy",
                "meeting",
                "leader",
                "election",
                "parliament",
                "ministry",
            ][..],
        ),
        (
            "technology",
            &[
                "technology",
                "tech",
                "innovation",
                "digital",
                "internet",
                "AI",
                "artificial intelligence",
                "software",
                "hardware",
            ][..],
        ),
        (
            "sports",
            &[
                "sports",
                "game",
                "athlete",
                "olympic",
                "championship",
                "tournament",
                "team",
                "player",
            ][..],
        ),
        (
            "culture",
            &[
                "culture",
                "education",
                "art",
                "history",
                "literature",
                "music",
                "film",
                "museum",
            ][..],
        ),
        (
            "health",
            &[
                "health",
                "medical",
                "pandemic",
                "hospital",
                "doctor",
                "medicine",
                "disease",
                "treatment",
            ][..],
        ),
        (
            "environment",
            &[
                "environment",
                "ecology",
                "pollution",
                "green",
                "climate",
                "sustainability",
                "renewable",
            ][..],
        ),
    ] {
        if words.iter().any(|word| text.contains(word)) {
            tags.push(category.into());
        }
    }
    tags.truncate(limit);
    tags
}
