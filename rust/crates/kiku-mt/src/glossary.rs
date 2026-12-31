//! Local translation cannot constrain generation, so glossary terms are applied afterwards:
//! known misrecognitions are rewritten, and a term that appears in the source is rewritten to
//! the listed spelling wherever the translation already contains a case/width variant of it.

use kiku_core::hotwords::fold_key;
use kiku_core::lang::can_cut_between;

/// Apply glossary post-replacement to `translation`. `source` is the original caption.
pub fn apply_glossary(source: &str, translation: &str, terms: &[String], corrections: &[(String, String)]) -> String {
    let mut out = translation.to_string();
    for (heard, name) in corrections {
        if contains_folded(source, heard) || contains_folded(&out, heard) {
            out = replace_folded(&out, heard, name);
        }
    }
    for term in terms {
        let hit = contains_folded(source, term) || corrections.iter().any(|(heard, name)| name == term && contains_folded(source, heard));
        if hit {
            out = replace_folded(&out, term, term);
        }
    }
    out
}

fn contains_folded(haystack: &str, needle: &str) -> bool {
    let n = fold_key(needle);
    !n.is_empty() && fold_key(haystack).contains(&n)
}

fn replace_folded(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_string();
    }
    let folded_from = fold_key(from);
    if folded_from.is_empty() {
        return text.to_string();
    }
    // A match must not end inside a written cluster.
    let whole = |end: Option<char>| !matches!((from.chars().next_back(), end), (Some(a), Some(b)) if !can_cut_between(a, b));
    // Fast path: exact substring.
    if text.contains(from) && text.match_indices(from).all(|(at, m)| whole(text[at + m.len()..].chars().next())) {
        return text.replace(from, to);
    }
    // Walk chars so a full-width / case variant still matches.
    let chars: Vec<char> = text.chars().collect();
    let needle: Vec<char> = from.chars().collect();
    if needle.is_empty() || chars.len() < needle.len() {
        return text.to_string();
    }
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if i + needle.len() <= chars.len() {
            let slice: String = chars[i..i + needle.len()].iter().collect();
            if fold_key(&slice) == folded_from && whole(chars.get(i + needle.len()).copied()) {
                out.push_str(to);
                i += needle.len();
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_heard_forms_and_canonical_spellings() {
        let terms = vec!["Milvus".into()];
        let corrections = vec![("ミルバス".into(), "Milvus".into())];
        let out = apply_glossary("ミルバスを導入します", "引入milvus。", &terms, &corrections);
        assert!(out.contains("Milvus"), "{out}");
        let heard = apply_glossary("ミルバスを導入します", "引入ミルバス。", &terms, &corrections);
        assert!(heard.contains("Milvus") && !heard.contains("ミルバス"), "{heard}");
    }

    #[test]
    fn replacement_keeps_clusters_whole() {
        assert_eq!(replace_folded("राम रामा", "राम", "X"), "X रामा");
        assert_eq!(replace_folded("привет мир", "МИР", "Мир"), "привет Мир");
    }
}
