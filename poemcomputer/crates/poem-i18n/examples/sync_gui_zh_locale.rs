use poem_i18n::{I18nCatalog, Locale};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::Path;

fn main() -> Result<(), String> {
    let write = env::args().skip(1).any(|arg| arg == "--write");
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let locale_dir = manifest_dir
        .parent()
        .ok_or_else(|| "poem-i18n has no crates parent".to_string())?
        .join("poem-gui")
        .join("ui")
        .join("src")
        .join("locales");
    let en_path = locale_dir.join("en-US.json");
    let zh_path = locale_dir.join("zh-CN.json");
    let en_source = fs::read_to_string(&en_path)
        .map_err(|error| format!("failed to read {}: {error}", en_path.display()))?;
    let zh_source = fs::read_to_string(&zh_path)
        .map_err(|error| format!("failed to read {}: {error}", zh_path.display()))?;
    let en: BTreeMap<String, String> = serde_json::from_str(&en_source)
        .map_err(|error| format!("failed to parse {}: {error}", en_path.display()))?;
    let zh: BTreeMap<String, String> = serde_json::from_str(&zh_source)
        .map_err(|error| format!("failed to parse {}: {error}", zh_path.display()))?;

    let compact = I18nCatalog::compact_fallback();
    let legacy = I18nCatalog::legacy_full()
        .map_err(|error| format!("failed to build legacy catalog: {error:?}"))?;
    let replacements = collect_replacements(&en, &zh, [&compact, &legacy]);

    println!(
        "gui zh locale: keys={}, untranslated={}, recoverable={}",
        en.len(),
        en.iter()
            .filter(|(key, value)| zh.get(*key) == Some(*value))
            .count(),
        replacements.len()
    );

    if write && !replacements.is_empty() {
        let updated = replace_json_lines(&zh_source, &replacements)?;
        fs::write(&zh_path, updated)
            .map_err(|error| format!("failed to write {}: {error}", zh_path.display()))?;
        println!("updated {}", zh_path.display());
    } else if !write && !replacements.is_empty() {
        println!("run with --write to apply recoverable translations");
    }

    Ok(())
}

fn collect_replacements<'a>(
    en: &BTreeMap<String, String>,
    zh: &BTreeMap<String, String>,
    catalogs: impl IntoIterator<Item = &'a I18nCatalog>,
) -> BTreeMap<String, String> {
    let catalogs = catalogs.into_iter().collect::<Vec<_>>();
    let mut replacements = BTreeMap::new();
    for catalog in &catalogs {
        let Some(candidate_en) = catalog.entries_for_locale(Locale::En) else {
            continue;
        };
        let Some(candidate_zh) = catalog.entries_for_locale(Locale::Zh) else {
            continue;
        };
        for (key, current_en) in en {
            let Some(current_zh) = zh.get(key) else {
                continue;
            };
            let Some(translated) = candidate_zh.get(key) else {
                continue;
            };
            let candidate_english = candidate_en.get(key);
            if current_zh == current_en
                && translated != current_en
                && candidate_english != Some(translated)
            {
                replacements
                    .entry(key.clone())
                    .or_insert_with(|| translated.clone());
            }
        }
    }

    // New GUI keys often rename an existing legacy key while retaining the
    // 完全相同的英文文本。仅当所有现有目录都同意某个中文值时才复用该值级翻译，
    // 以便让含义不明确的标签保持可见，供人工审核而不是猜测。
    let mut translations_by_english = BTreeMap::<String, BTreeSet<String>>::new();
    for catalog in catalogs {
        let Some(candidate_en) = catalog.entries_for_locale(Locale::En) else {
            continue;
        };
        let Some(candidate_zh) = catalog.entries_for_locale(Locale::Zh) else {
            continue;
        };
        for (key, english) in candidate_en {
            let Some(translated) = candidate_zh.get(key) else {
                continue;
            };
            if translated != english {
                translations_by_english
                    .entry(english.clone())
                    .or_default()
                    .insert(translated.clone());
            }
        }
    }
    for (key, current_en) in en {
        if replacements.contains_key(key) || zh.get(key) != Some(current_en) {
            continue;
        }
        let Some(candidates) = translations_by_english.get(current_en) else {
            continue;
        };
        if candidates.len() == 1
            && let Some(translated) = candidates.first()
        {
            replacements.insert(key.clone(), translated.clone());
        }
    }
    replacements
}

fn replace_json_lines(
    source: &str,
    replacements: &BTreeMap<String, String>,
) -> Result<String, String> {
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let had_trailing_newline = source.ends_with('\n');
    let mut replaced = 0usize;
    let lines = source
        .lines()
        .map(|line| {
            let Some((indent, key_literal, key, comma)) = json_entry_parts(line)? else {
                return Ok(line.to_string());
            };
            let Some(value) = replacements.get(&key) else {
                return Ok(line.to_string());
            };
            replaced += 1;
            let value = serde_json::to_string(value)
                .map_err(|error| format!("failed to encode translation {key}: {error}"))?;
            Ok(format!("{indent}{key_literal}: {value}{comma}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if replaced != replacements.len() {
        return Err(format!(
            "locale rewrite replaced {replaced} entries but expected {}",
            replacements.len()
        ));
    }
    let mut output = lines.join(newline);
    if had_trailing_newline {
        output.push_str(newline);
    }
    Ok(output)
}

fn json_entry_parts(line: &str) -> Result<Option<(&str, &str, String, &str)>, String> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('"') {
        return Ok(None);
    }
    let indent_len = line.len() - trimmed.len();
    let mut escaped = false;
    let mut end = None;
    for (index, ch) in trimmed.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            end = Some(index + ch.len_utf8());
            break;
        }
    }
    let end = end.ok_or_else(|| format!("unterminated locale key line: {line}"))?;
    let key_literal = &trimmed[..end];
    let rest = trimmed[end..].trim();
    if !rest.starts_with(':') {
        return Ok(None);
    }
    let key: String = serde_json::from_str(key_literal)
        .map_err(|error| format!("invalid locale key {key_literal}: {error}"))?;
    let comma = if rest.ends_with(',') { "," } else { "" };
    Ok(Some((&line[..indent_len], key_literal, key, comma)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_requested_json_values_without_reordering() {
        let source = "{\n  \"a\": \"A\",\n  \"b\": \"B\"\n}\n";
        let replacements = BTreeMap::from([("a".to_string(), "中文".to_string())]);
        assert_eq!(
            replace_json_lines(source, &replacements).unwrap(),
            "{\n  \"a\": \"中文\",\n  \"b\": \"B\"\n}\n"
        );
    }
}
