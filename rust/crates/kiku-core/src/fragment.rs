//! A caption of a few characters that only finishes the line before it.
//!
//! Long speech is cut while it goes on (kiku-speech `split`), and a cut just before the last
//! syllable leaves a line of its own: 思いま / す。 Such a line is joined to the previous one when it
//! arrives. Nothing waits for it: the previous line was shown at once, and only grows.
//!
//! A line is a fragment when it weighs at most [`MAX_CHARS`] characters (kana and the letters of
//! alphabetic scripts count half: めちゃくちゃ is 3, a kanji or hanzi 1), starts where the
//! previous line ended (a cut, not a pause: at most [`MAX_GAP`]) and the previous line does not
//! end a sentence. Speakers are not compared: a clip that short gets no reliable voiceprint.

use crate::lang::{is_combining_mark, is_narrow_letter, is_spaced_word_char};
use std::time::Duration;

/// What a fragment may weigh, in characters (see [`weight`]).
pub const MAX_CHARS: f32 = 3.0;
/// A cut leaves no gap; a pause before a new utterance leaves at least the VAD's padding.
pub const MAX_GAP: Duration = Duration::from_millis(200);

/// The previous line's text with `text` appended when `text` is a fragment of it, else `None`.
pub fn join_fragment(prev_text: &str, prev_end: Duration, text: &str, start: Duration) -> Option<String> {
    let text = text.trim();
    let prev = prev_text.trim_end();
    let w = weight(text);
    if w == 0.0 || w > MAX_CHARS || prev.is_empty() {
        return None;
    }
    if start.saturating_sub(prev_end) > MAX_GAP {
        return None;
    }
    if prev.ends_with(['。', '！', '？', '.', '!', '?', '…', '؟', '۔', '।', '॥']) {
        return None;
    }
    // After a comma of a spaced script (`so,` + `yes`) the space is needed too.
    let left = prev.trim_end_matches([',', ';', ':', '،', '؛']);
    let space = left.ends_with(is_spaced_word_char) && text.starts_with(|c| is_spaced_word_char(c) || matches!(c, '¿' | '¡'));
    Some(if space { format!("{prev} {text}") } else { format!("{prev}{text}") })
}

/// Letters and digits, with kana and alphabetic letters at half: they carry about half a kanji
/// each. Combining marks belong to their letter.
fn weight(text: &str) -> f32 {
    text.chars()
        .filter(|c| c.is_alphanumeric() && !is_combining_mark(*c))
        .map(|c| match c {
            '\u{3040}'..='\u{30FF}' => 0.5,
            c if is_narrow_letter(c) => 0.5,
            _ => 1.0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: f64) -> Duration {
        Duration::from_secs_f64(secs)
    }

    #[test]
    fn a_short_line_right_after_a_cut_joins_the_previous_one() {
        assert_eq!(join_fragment("と思いま", s(9.0), "す。", s(9.0)).as_deref(), Some("と思います。"));
        assert_eq!(join_fragment("習慣できたんで", s(342.26), "めちゃくちゃ", s(342.26)).as_deref(), Some("習慣できたんでめちゃくちゃ"));
        assert_eq!(join_fragment("我们下周", s(5.0), "再说。", s(5.0)).as_deref(), Some("我们下周再说。"));
        assert_eq!(join_fragment("we should", s(5.0), "go.", s(5.1)).as_deref(), Some("we should go."));
    }

    #[test]
    fn longer_lines_pauses_and_finished_sentences_stay_apart() {
        // Too much to be a fragment: four hanzi, eight kana, a few English words.
        assert_eq!(join_fragment("我们", s(5.0), "下周再说", s(5.0)), None);
        assert_eq!(join_fragment("と思いま", s(9.0), "ありがとうござい", s(9.0)), None);
        assert_eq!(join_fragment("we should", s(5.0), "go home now", s(5.0)), None);
        // A pause before it: a new utterance (a reply), not a cut.
        assert_eq!(join_fragment("と思いま", s(9.0), "はい。", s(9.6)), None);
        // The previous line ended a sentence.
        assert_eq!(join_fragment("お願いします。", s(9.0), "はい。", s(9.0)), None);
        // Punctuation only, or nothing before it.
        assert_eq!(join_fragment("と思いま", s(9.0), "。", s(9.0)), None);
        assert_eq!(join_fragment("", s(9.0), "す。", s(9.0)), None);
    }

    #[test]
    fn every_script_joins_its_own_way() {
        let join = |a: &str, b: &str| join_fragment(a, s(5.0), b, s(5.0));
        assert_eq!(join("nous avons été", "élus.").as_deref(), Some("nous avons été élus."));
        assert_eq!(join("мы должны", "идти").as_deref(), Some("мы должны идти"));
        assert_eq!(join("نحن سوف", "نذهب").as_deref(), Some("نحن سوف نذهب"));
        assert_eq!(join("हम कल", "जाएंगे").as_deref(), Some("हम कल जाएंगे"));
        assert_eq!(join("우리는 내일", "가요.").as_deref(), Some("우리는 내일 가요."));
        assert_eq!(join("เราจะไป", "กัน").as_deref(), Some("เราจะไปกัน"));
        assert_eq!(join("我哋聽日", "再講。").as_deref(), Some("我哋聽日再講。"));
        assert_eq!(join("well,", "yes").as_deref(), Some("well, yes"));
        assert_eq!(join("هل نذهب؟", "نعم"), None);
        assert_eq!(join("हम चलेंगे।", "हाँ"), None);
        assert_eq!(join("мы", "обязательно пойдём"), None);
    }
}
