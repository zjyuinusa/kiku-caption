//! Client-side sentence cutting for streaming recognition: where confirmed text may be closed as
//! a caption (sentence-end punctuation, or a length limit preferring a comma or a space), and how
//! a completed transcript lines up with the text already emitted.

use kiku_core::lang::{can_cut_between, cluster_end, cluster_prefix, is_combining_mark};

/// Sentence-end marks, Arabic and Devanagari ones included. ASCII `.` only counts when followed
/// by whitespace (not `3.5`, not a period whose next character has not arrived yet).
pub(crate) const STRONG_END: &[char] = &['。', '！', '？', '｡', '!', '?', '．', '…', '؟', '۔', '।', '॥'];
/// Closing quotes and brackets stay with the sentence they end.
pub(crate) const CLOSERS: &[char] = &['」', '』', '）', ')', '"', '”', '’', '\'', '】', '》', '〉', ']', '»'];
/// Preferred places for a length cut.
const SOFT_BREAK: &[char] = &['、', '，', ',', '；', ';', '：', ':', '・', '،', '؛'];

/// Display width in half units: a CJK (or other wide) character is 2, an ASCII character or a
/// character of an alphabetic script (accented Latin, Cyrillic, Arabic, Devanagari, Thai) 1,
/// whitespace and combining marks 0. So `max_units` 50 is ~50 Japanese characters or ~100
/// Latin characters.
pub fn half_units(s: &str) -> usize {
    s.chars().map(char_units).sum()
}

fn char_units(c: char) -> usize {
    match c {
        c if c.is_whitespace() || is_combining_mark(c) => 0,
        c if c.is_ascii() => 1,
        '\u{00A0}'..='\u{0EFF}' | '\u{1E00}'..='\u{1FFF}' | '„' | '‚' => 1,
        _ => 2,
    }
}

/// Whether `c` belongs to a script whose clusters may still grow with the next character.
fn grows_clusters(c: char) -> bool {
    matches!(c, '\u{0900}'..='\u{097F}' | '\u{0E00}'..='\u{0E7F}')
}

/// Limits for [`next_cut`], in full units (see [`half_units`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutLimits {
    /// A punctuation-closed piece shorter than this waits to be joined with the next one.
    pub min_units: usize,
    /// Confirmed text without a sentence end is cut once it reaches this length.
    pub max_units: usize,
}

impl Default for CutLimits {
    fn default() -> Self {
        Self { min_units: 4, max_units: 50 }
    }
}

/// Why [`next_cut`] closed a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutKind {
    Punctuation,
    Length,
}

/// The byte length of the first piece of `text` that can be closed now, if any.
///
/// * The first sentence end (with its closers) whose piece is at least `min_units` long.
/// * Otherwise, when `text` is at least `max_units` long: after the last soft break (`、`, `,`,
///   ...) in the first `max_units`, if that keeps a third of the limit; else at the last space
///   (text with spaces); else exactly at `max_units`, or just before it where that would cut a
///   written cluster.
///
/// `final_text` is true for a completed transcript: a trailing `.` then counts as a sentence end.
pub fn next_cut(text: &str, limits: CutLimits, final_text: bool) -> Option<(usize, CutKind)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let min = limits.min_units * 2;
    let max = limits.max_units.max(limits.min_units + 1) * 2;
    let mut units = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let (_, c) = chars[i];
        units += char_units(c);
        let is_end = STRONG_END.contains(&c)
            || (c == '.' && match chars.get(i + 1) {
                Some((_, n)) => n.is_whitespace(),
                None => final_text,
            });
        if is_end {
            let mut j = i + 1;
            // Repeated marks ("?!", "……") and closers belong to this sentence.
            while j < chars.len() && (STRONG_END.contains(&chars[j].1) || CLOSERS.contains(&chars[j].1) || chars[j].1 == '.') {
                j += 1;
            }
            if units >= min {
                let end = chars.get(j).map_or(text.len(), |(b, _)| *b);
                return Some((end, CutKind::Punctuation));
            }
            i = j;
            continue;
        }
        if units >= max {
            return Some((length_cut(text, &chars, i, max, final_text), CutKind::Length));
        }
        i += 1;
    }
    None
}

/// The cut for a piece that reached the length limit at char index `at`.
fn length_cut(text: &str, chars: &[(usize, char)], at: usize, max_half: usize, final_text: bool) -> usize {
    let byte_after = |k: usize| chars.get(k + 1).map_or(text.len(), |(b, _)| *b);
    let prefix_units = |k: usize| half_units(&text[..byte_after(k)]);
    let keep = max_half / 3;
    if let Some(k) = (0..=at).rev().find(|&k| SOFT_BREAK.contains(&chars[k].1) && prefix_units(k) >= keep) {
        return byte_after(k);
    }
    if let Some(k) = (0..=at).rev().find(|&k| chars[k].1.is_whitespace() && half_units(&text[..chars[k].0]) >= keep) {
        return chars[k].0;
    }
    let only: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    let mut n = cluster_prefix(&only, at + 1);
    // The marks of the last cluster may not have arrived yet.
    if !final_text && n == only.len() && grows_clusters(only[n - 1]) {
        n = cluster_prefix(&only, n - 1);
    }
    match only.get(n) {
        _ if n == 0 => cluster_end(text, byte_after(at)),
        Some(_) => chars[n].0,
        None => text.len(),
    }
}

/// Splits a completed piece of text into captions with [`next_cut`]; the remainder (no sentence
/// end, under the limit) is the last piece. Empty pieces are dropped.
pub fn split_all(text: &str, limits: CutLimits) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((cut, _)) = next_cut(rest, limits, true) {
        if cut == 0 {
            break;
        }
        push_piece(&mut out, &rest[..cut]);
        rest = &rest[cut..];
    }
    push_piece(&mut out, rest);
    out
}

fn push_piece(out: &mut Vec<String>, piece: &str) {
    let piece = piece.trim();
    if !piece.is_empty() {
        out.push(piece.to_string());
    }
}

/// The part of `full` after the already emitted `emitted` prefix.
///
/// Confirmed text is append-only, so this is normally `full[emitted.len()..]`. When the server
/// rewrote something (a completed transcript differing from the last confirmed text), the cut is
/// placed where `full` repeats the last few characters of `emitted`, nearest to the expected
/// position; failing that, at the same character count.
pub fn remainder<'a>(full: &'a str, emitted: &str) -> &'a str {
    if emitted.is_empty() {
        return full;
    }
    if full.starts_with(emitted) {
        return &full[cluster_end(full, emitted.len())..];
    }
    let expected = emitted.chars().count();
    let tail: String = {
        let t: Vec<char> = emitted.chars().filter(|c| !c.is_whitespace()).collect();
        t[t.len().saturating_sub(4)..].iter().collect()
    };
    let bounds: Vec<usize> = full.char_indices().map(|(b, _)| b).chain(std::iter::once(full.len())).collect();
    if !tail.is_empty() {
        let mut best: Option<(usize, usize)> = None; // (distance, byte)
        for (ci, &b) in bounds.iter().enumerate() {
            if ci > 0 && b < full.len() {
                let (before, after) = (full[..b].chars().next_back().unwrap_or(' '), full[b..].chars().next().unwrap_or(' '));
                if !can_cut_between(before, after) {
                    continue;
                }
            }
            let head: String = full[..b].chars().filter(|c| !c.is_whitespace()).collect();
            if head.ends_with(&tail) {
                let d = ci.abs_diff(expected);
                if d <= 12 && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, b));
                }
            }
        }
        if let Some((_, b)) = best {
            return &full[cluster_end(full, b)..];
        }
    }
    let b = bounds.get(expected).copied().unwrap_or(full.len());
    &full[cluster_end(full, b)..]
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: CutLimits = CutLimits { min_units: 4, max_units: 20 };

    fn cut(s: &str, final_text: bool) -> Option<(&str, CutKind)> {
        next_cut(s, L, final_text).map(|(b, k)| (&s[..b], k))
    }

    #[test]
    fn punctuation_closes_sentences() {
        assert_eq!(cut("今日はいい天気です。明日は", false), Some(("今日はいい天気です。", CutKind::Punctuation)));
        assert_eq!(cut("本当ですか？」と聞いた", false), Some(("本当ですか？」", CutKind::Punctuation)));
        assert_eq!(cut("今日は", false), None);
        // too short alone: joined with the next sentence
        assert_eq!(cut("はい。そうですね。次", false), Some(("はい。そうですね。", CutKind::Punctuation)));
        assert_eq!(cut("我们开始吧！好", false), Some(("我们开始吧！", CutKind::Punctuation)));
    }

    #[test]
    fn ascii_period_needs_a_following_space() {
        assert_eq!(cut("It costs 3.5 dollars. Next", false), Some(("It costs 3.5 dollars.", CutKind::Punctuation)));
        assert_eq!(cut("It costs 3.5 dollars.", false), None, "the next character may be a digit");
        assert_eq!(cut("It costs 3.5 dollars.", true), Some(("It costs 3.5 dollars.", CutKind::Punctuation)));
        assert_eq!(cut("Really now? Yes", false), Some(("Really now?", CutKind::Punctuation)));
        assert_eq!(cut("Ok? Yes", false), None, "too short alone");
    }

    #[test]
    fn length_cut_prefers_commas_then_spaces() {
        let ja = "これはとても長い文章で、句点がまだ来ないまま続いていくのでどこかで切ります";
        let (piece, kind) = cut(ja, false).unwrap();
        assert_eq!((piece, kind), ("これはとても長い文章で、", CutKind::Length));
        let no_comma = "これはとても長い文章で句点がまだ来ないまま続いていくのでどこかで切ります";
        assert_eq!(cut(no_comma, false).unwrap().0.chars().count(), 20);
        let en = "so what we are going to do today is talk about the plan for next year and more";
        let (piece, kind) = cut(en, false).unwrap();
        assert_eq!(kind, CutKind::Length);
        assert!(half_units(piece) <= 40 && !piece.ends_with(' ') && en[piece.len()..].starts_with(' '), "{piece:?}");
    }

    #[test]
    fn split_all_keeps_the_tail() {
        assert_eq!(split_all("はい。そうですね。今日は会議です。終わり", L), ["はい。そうですね。", "今日は会議です。", "終わり"]);
        assert_eq!(split_all("  ", L), Vec::<String>::new());
        assert_eq!(split_all("Hello there. Bye.", L), ["Hello there.", "Bye."]);
    }

    #[test]
    fn remainder_after_emitted_text() {
        assert_eq!(remainder("今日は会議です。明日は休み。", "今日は会議です。"), "明日は休み。");
        // the completed transcript changed one character inside the emitted part
        assert_eq!(remainder("今日は會議です。明日は休み。", "今日は会議です。"), "明日は休み。");
        // punctuation added at the boundary
        assert_eq!(remainder("Hello there, friend. Bye.", "Hello there friend."), " Bye.");
        assert_eq!(remainder("abc", ""), "abc");
        assert_eq!(remainder("短い", "ずっと長い既出のテキスト"), "");
    }

    #[test]
    fn units() {
        assert_eq!(half_units("日本 ab"), 6);
        assert_eq!(half_units("한국"), 4);
        assert_eq!(half_units("été"), 3);
        assert_eq!(half_units("да"), 2);
        assert_eq!(half_units("नमस्ते"), 4);
        assert_eq!(half_units("ที่"), 1);
    }

    #[test]
    fn other_scripts_close_sentences_and_keep_their_order() {
        assert_eq!(cut("هل نبدأ الاجتماع الآن؟ نعم", false), Some(("هل نبدأ الاجتماع الآن؟", CutKind::Punctuation)));
        assert_eq!(cut("आज हमारी बैठक है। कल छुट्टी है", false), Some(("आज हमारी बैठक है।", CutKind::Punctuation)));
        assert_eq!(cut("¿Empezamos ya? Claro", false), Some(("¿Empezamos ya?", CutKind::Punctuation)));
        let ar = "لدينا اجتماع مهم اليوم. سنناقش الميزانية الجديدة";
        assert_eq!(split_all(ar, L), ["لدينا اجتماع مهم اليوم.", "سنناقش الميزانية الجديدة"]);
        let ru = "сегодня мы будем обсуждать бюджет на следующий год и планы команды";
        let (piece, kind) = cut(ru, false).unwrap();
        assert_eq!(kind, CutKind::Length);
        assert!(ru[piece.len()..].starts_with(' ') && piece.chars().count() > 25, "{piece:?}");
    }

    #[test]
    fn cuts_never_split_a_cluster() {
        let whole = |text: &str, at: usize| {
            let (a, b) = (text[..at].chars().next_back(), text[at..].chars().next());
            !matches!((a, b), (Some(a), Some(b)) if !can_cut_between(a, b))
        };
        let thai = "วันนี้เรามีการประชุมเรื่องงบประมาณของปีหน้าและแผนงานของทีม".repeat(3);
        let hindi = "क्षत्रियस्त्रीप्रवृत्तिस्वतन्त्रता".repeat(8);
        for text in [&thai, &hindi] {
            for max_units in 5..40 {
                let limits = CutLimits { min_units: 1, max_units };
                for final_text in [false, true] {
                    let (at, _) = next_cut(text, limits, final_text).unwrap();
                    assert!(at > 0 && whole(text, at), "{max_units}: {:?}", &text[..at]);
                }
                assert_eq!(split_all(text, limits).concat(), *text);
            }
            for (at, _) in text.char_indices().take(60) {
                let rest = remainder(text, &text[..at]);
                assert!(whole(text, text.len() - rest.len()));
                let rewritten = format!("x{}", &text[..at]);
                let rest = remainder(text, &rewritten);
                assert!(whole(text, text.len() - rest.len()));
            }
        }
        // Still streaming: the last cluster may get more marks.
        let open: String = "ก".repeat(40);
        assert_eq!(cut(&open, false).unwrap().0.chars().count(), 39);
        assert_eq!(cut(&open, true).unwrap().0.chars().count(), 40);
    }
}
