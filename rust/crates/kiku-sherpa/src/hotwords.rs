//! Dictionary terms as sherpa-onnx hotword text for transducer models.
//!
//! sherpa-onnx encodes hotwords itself, but for BPE models it needs a `bpe.vocab` that most
//! exports do not ship. A line whose first piece starts with the word marker `▁` and whose pieces
//! are all in `tokens.txt` is used as is, and so is a line of single characters (`cjkchar`). So
//! each term is cut into pieces here (fewest pieces first): as written, lower case and capitalised,
//! each also with every CJK character as its own word (`▁自 ▁制 ▁力` for models that mark CJK
//! characters), always with a leading `▁`. Only when no such cut exists is the term sent as
//! single characters without a marker.

use crate::SherpaError;
use std::collections::{HashMap, HashSet};
use std::path::Path;

const WORD_START: char = '\u{2581}';
/// Upper bound on token sequences per term (all spellings together).
const MAX_SEQUENCES_PER_TERM: usize = 8;

/// The pieces of one model's `tokens.txt`.
#[derive(Debug, Clone)]
pub struct HotwordEncoder {
    pieces: HashSet<String>,
    /// Piece ids; in a SentencePiece BPE vocabulary a lower id is an earlier merge.
    ids: HashMap<String, u32>,
    max_chars: usize,
}

/// Hotword text for `SherpaOnnxCreateOfflineStreamWithHotwords`: one sequence per line, lines
/// joined by `/`, each line `piece piece … [:score]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EncodedHotwords {
    pub text: String,
    pub sequences: usize,
    /// Terms no cut could spell.
    pub skipped: Vec<String>,
}

impl HotwordEncoder {
    pub fn load(tokens: &Path) -> Result<Self, SherpaError> {
        let text = std::fs::read_to_string(tokens).map_err(|_| SherpaError::ModelNotFound(tokens.to_path_buf()))?;
        Ok(Self::parse(&text))
    }

    /// `<piece> <id>` per line; `<...>` symbols are not pieces.
    pub fn parse(tokens: &str) -> Self {
        let mut pieces = HashSet::new();
        let mut ids = HashMap::new();
        let mut max_chars = 1;
        for line in tokens.lines() {
            let Some((piece, id)) = line.rsplit_once(' ') else { continue };
            if piece.is_empty() || (piece.starts_with('<') && piece.ends_with('>')) {
                continue;
            }
            max_chars = max_chars.max(piece.chars().count());
            pieces.insert(piece.to_string());
            if let Ok(id) = id.trim().parse() {
                ids.insert(piece.to_string(), id);
            }
        }
        Self { pieces, ids, max_chars }
    }

    /// Dictionary lines (`term` or `term :score`) to hotword text.
    pub fn encode<S: AsRef<str>>(&self, lines: &[S]) -> EncodedHotwords {
        let mut out: Vec<String> = Vec::new();
        let mut skipped = Vec::new();
        for line in lines {
            let line = line.as_ref().trim();
            if line.is_empty() {
                continue;
            }
            let (term, score) = kiku_core::hotwords::split_score(line);
            let term = term.trim();
            if term.contains('/') {
                skipped.push(term.to_string());
                continue;
            }
            let suffix = score.map(|s| format!(" :{s}")).unwrap_or_default();
            let forms = spellings(term);
            let mut seen: Vec<String> = Vec::new();
            for marked in [true, false] {
                for form in &forms {
                    let text = if marked { format!("{WORD_START}{form}") } else { form.clone() };
                    let Some(pieces) = self.cut(&text) else { continue };
                    let verbatim =
                        if marked { pieces[0].starts_with(WORD_START) } else { pieces.iter().all(|p| p.chars().count() == 1) };
                    let joined = pieces.join(" ");
                    if verbatim && !seen.contains(&joined) {
                        seen.push(joined);
                    }
                }
                if !seen.is_empty() {
                    break;
                }
            }
            if seen.is_empty() {
                skipped.push(term.to_string());
            }
            out.extend(seen.into_iter().take(MAX_SEQUENCES_PER_TERM).map(|s| s + &suffix));
        }
        EncodedHotwords { sequences: out.len(), text: out.join("/"), skipped }
    }

    /// Dictionary lines as plain terms for a model with a `bpe.vocab`: sherpa-onnx cuts them with
    /// the model's own SentencePiece vocabulary, which matches the pieces the model emits (a cut
    /// of `tokens.txt` may not, and a hotword whose tail never matches can hold the beam and drop
    /// the rest of the segment). sherpa-onnx drops the **whole** list when one term encodes to
    /// `<unk>`, so a term with a character that no piece covers is skipped here.
    pub fn encode_plain<S: AsRef<str>>(&self, lines: &[S]) -> EncodedHotwords {
        let mut out = Vec::new();
        let mut skipped = Vec::new();
        for line in lines {
            let line = line.as_ref().trim();
            if line.is_empty() {
                continue;
            }
            let (term, score) = kiku_core::hotwords::split_score(line);
            let term = term.split_whitespace().collect::<Vec<_>>().join(" ");
            let covered = term.chars().all(|c| {
                c == ' '
                    || self.pieces.contains(c.encode_utf8(&mut [0; 4]) as &str)
                    || self.pieces.contains(&format!("{WORD_START}{c}"))
            });
            if term.is_empty() || term.contains('/') || term.starts_with([':', '#', '@']) || !covered {
                skipped.push(term);
                continue;
            }
            out.push(match score {
                Some(s) => format!("{term} :{s}"),
                None => term,
            });
        }
        EncodedHotwords { sequences: out.len(), text: out.join("/"), skipped }
    }

    /// Dictionary lines as single characters (`今 井 :2`), as written and in lower case, for a
    /// model whose hotwords sherpa-onnx reads as `cjkchar` (Nemotron streaming: its Japanese
    /// pieces carry no word marker, and spelling a term character by character is what raised
    /// recall there, `asr-bench/streaming/REPORT.md`). The lower-case variant matters: the model
    /// tends to write Latin letters in lower case (`深掘りfm`), and without it such terms are not
    /// found at all. sherpa-onnx drops the **whole** list when one character is not a piece, so
    /// such a term is skipped here.
    pub fn encode_chars<S: AsRef<str>>(&self, lines: &[S]) -> EncodedHotwords {
        let mut out: Vec<String> = Vec::new();
        let mut skipped = Vec::new();
        for line in lines {
            let line = line.as_ref().trim();
            if line.is_empty() {
                continue;
            }
            let (term, score) = kiku_core::hotwords::split_score(line);
            let term = term.trim();
            let suffix = score.map(|s| format!(" :{s}")).unwrap_or_default();
            let spelled = |t: &str| -> Option<String> {
                let chars: Vec<String> = t.chars().filter(|c| !c.is_whitespace()).map(String::from).collect();
                (!chars.is_empty() && chars.iter().all(|c| self.pieces.contains(c))).then(|| chars.join(" "))
            };
            if term.contains('/') || term.starts_with([':', '#', '@']) {
                skipped.push(term.to_string());
                continue;
            }
            let forms: Vec<String> = [term.to_string(), term.to_lowercase()].iter().filter_map(|f| spelled(f)).collect();
            if forms.is_empty() {
                skipped.push(term.to_string());
            }
            for seq in forms.into_iter().map(|s| s + &suffix) {
                if !out.contains(&seq) {
                    out.push(seq);
                }
            }
        }
        EncodedHotwords { sequences: out.len(), text: out.join("/"), skipped }
    }

    /// Dictionary lines cut the way a SentencePiece BPE model cuts text, for a model without a
    /// `bpe.vocab` (Nemotron English): each word gets the `▁` marker, starts as single characters,
    /// and the adjacent pair whose joined piece has the lowest id is merged until none is left. A
    /// BPE vocabulary lists its pieces in merge order, so this is the model's own tokenizer (checked
    /// against NVIDIA's `tokenizer.json` on every word of `asr-bench`'s English reference and
    /// hotword lists). The fewest-pieces cut of [`Self::encode`] can differ (`▁Pod cas t` against
    /// the model's `▁P od c ast`), and a hotword whose pieces the model never emits cannot match
    /// (`asr-bench/multilang/REPORT.md` §2). As written, lower case and capitalised; a term with a
    /// character that no piece covers is skipped (sherpa-onnx would drop the whole list).
    pub fn encode_bpe<S: AsRef<str>>(&self, lines: &[S]) -> EncodedHotwords {
        let mut out: Vec<String> = Vec::new();
        let mut skipped = Vec::new();
        for line in lines {
            let line = line.as_ref().trim();
            if line.is_empty() {
                continue;
            }
            let (term, score) = kiku_core::hotwords::split_score(line);
            let term = term.split_whitespace().collect::<Vec<_>>().join(" ");
            if term.is_empty() || term.contains('/') || term.starts_with([':', '#', '@']) {
                skipped.push(term);
                continue;
            }
            let suffix = score.map(|s| format!(" :{s}")).unwrap_or_default();
            let lower = term.to_lowercase();
            let mut chars = lower.chars();
            let capital: String = chars.next().map(|f| f.to_uppercase().chain(chars).collect()).unwrap_or_default();
            let mut seqs: Vec<String> = Vec::new();
            for form in [term.clone(), lower, capital] {
                let cut: Option<Vec<String>> =
                    form.split(' ').map(|w| self.bpe_cut(&format!("{WORD_START}{w}"))).collect::<Option<Vec<_>>>().map(|w| w.concat());
                if let Some(seq) = cut.map(|p| p.join(" ")) {
                    if !seqs.contains(&seq) {
                        seqs.push(seq);
                    }
                }
            }
            if seqs.is_empty() {
                skipped.push(term);
            }
            for seq in seqs.into_iter().take(MAX_SEQUENCES_PER_TERM).map(|s| s + &suffix) {
                if !out.contains(&seq) {
                    out.push(seq);
                }
            }
        }
        EncodedHotwords { sequences: out.len(), text: out.join("/"), skipped }
    }

    /// One word through the BPE merges (see [`Self::encode_bpe`]), or `None` when a character is
    /// not a piece.
    fn bpe_cut(&self, word: &str) -> Option<Vec<String>> {
        let mut parts: Vec<String> = word.chars().map(String::from).collect();
        if parts.is_empty() || parts.iter().any(|c| !self.ids.contains_key(c)) {
            return None;
        }
        loop {
            let best = (0..parts.len().saturating_sub(1))
                .filter_map(|k| self.ids.get(&format!("{}{}", parts[k], parts[k + 1])).map(|&id| (id, k)))
                .min();
            let Some((_, k)) = best else { return Some(parts) };
            let right = parts.remove(k + 1);
            parts[k].push_str(&right);
        }
    }

    /// The cut of `text` into the fewest pieces (ties: longer first piece), or `None`.
    fn cut(&self, text: &str) -> Option<Vec<String>> {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        if n == 0 {
            return None;
        }
        let mut best: Vec<Option<Vec<String>>> = vec![None; n + 1];
        best[n] = Some(Vec::new());
        for i in (0..n).rev() {
            for len in (1..=self.max_chars.min(n - i)).rev() {
                let piece: String = chars[i..i + len].iter().collect();
                if !self.pieces.contains(&piece) {
                    continue;
                }
                let Some(tail) = &best[i + len] else { continue };
                if best[i].as_ref().is_none_or(|b| tail.len() + 1 < b.len()) {
                    let mut seq = Vec::with_capacity(tail.len() + 1);
                    seq.push(piece);
                    seq.extend_from_slice(tail);
                    best[i] = Some(seq);
                }
            }
        }
        best.swap_remove(0)
    }
}

/// Spellings tried for a term, without the leading marker: as written, lower case and capitalised,
/// then the same with every CJK character as its own word. Spaces become word markers.
fn spellings(term: &str) -> Vec<String> {
    let marker = WORD_START.to_string();
    let words = term.split_whitespace().collect::<Vec<_>>().join(&marker);
    let mut split = String::new();
    for c in term.chars() {
        if is_cjk(c) {
            split.push(' ');
            split.push(c);
            split.push(' ');
        } else {
            split.push(c);
        }
    }
    let split = split.split_whitespace().collect::<Vec<_>>().join(&marker);
    let mut out: Vec<String> = Vec::new();
    for base in [words, split] {
        let lower = base.to_lowercase();
        let mut chars = lower.chars();
        let capital: String = chars.next().map(|f| f.to_uppercase().chain(chars).collect()).unwrap_or_default();
        for form in [base, lower, capital] {
            if !form.is_empty() && !out.contains(&form) {
                out.push(form);
            }
        }
    }
    out
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bpe() -> HotwordEncoder {
        HotwordEncoder::parse(
            "<unk> 0\n\u{2581}So 1\nyuz 2\n\u{2581}Da 3\nna 4\n\u{2581}Far 5\nber 6\n\u{2581}so 7\n\u{2581}d 8\na 9\nn 10\n\u{2581} 11\n<blk> 12\n",
        )
    }

    #[test]
    fn bpe_terms_start_with_a_word_marker_and_keep_scores() {
        let e = bpe();
        let enc = e.encode(&["Soyuz :2.5", "Dana Farber"]);
        let lines: Vec<&str> = enc.text.split('/').collect();
        assert!(lines.contains(&"\u{2581}So yuz :2.5"), "{lines:?}");
        assert!(lines.contains(&"\u{2581}so yuz :2.5"), "{lines:?}");
        assert!(lines.contains(&"\u{2581}Da na \u{2581}Far ber"), "{lines:?}");
        assert!(lines.iter().all(|l| l.starts_with('\u{2581}')), "{lines:?}");
        assert_eq!(enc.sequences, lines.len());
        assert!(enc.skipped.is_empty());
    }

    #[test]
    fn fewest_pieces_win() {
        let e = bpe();
        assert_eq!(e.cut("\u{2581}Dana").unwrap(), vec!["\u{2581}Da", "na"]);
    }

    #[test]
    fn bpe_terms_follow_the_merge_order_not_the_fewest_pieces() {
        // Merges in id order: "▁D", "an", "▁d", then "▁Da" and "na" exist but are never reached
        // from "▁D an a": the fewest-pieces cut is "▁Da na", the model writes "▁D an a".
        let e = HotwordEncoder::parse(
            "<unk> 0\n\u{2581}D 1\nan 2\n\u{2581}d 3\n\u{2581} 4\nD 5\na 6\nn 7\nd 8\n\u{2581}Da 10\nna 11\n<blk> 12\n",
        );
        assert_eq!(e.encode(&["Dana"]).text.split('/').next(), Some("\u{2581}Da na"));
        let enc = e.encode_bpe(&["Dana :2", "Däna", "a/b", "  "]);
        assert_eq!(enc.text, "\u{2581}D an a :2/\u{2581}d an a :2");
        assert_eq!(enc.sequences, 2);
        assert_eq!(enc.skipped, vec!["Däna", "a/b"]);
    }

    #[test]
    fn bpe_terms_cut_each_word_with_its_own_marker() {
        let e = HotwordEncoder::parse(
            "\u{2581}J 0\nam 1\n\u{2581}Jam 2\n\u{2581}W 3\nbb 4\n\u{2581} 5\nJ 6\nW 7\na 8\nm 9\ne 10\ns 11\nb 12\n",
        );
        // Lower case cannot be spelled ("j", "w" are no pieces); "▁Jame" is not a piece either.
        assert_eq!(e.encode_bpe(&["James  Webb"]).text, "\u{2581}Jam e s \u{2581}W e bb");
    }

    #[test]
    fn cjk_terms_are_single_characters() {
        let e = HotwordEncoder::parse("深 0\n度 1\n学 2\n习 3\n<blk> 4\n");
        let enc = e.encode(&["深度学习"]);
        assert_eq!(enc.text, "深 度 学 习");
        assert_eq!(enc.sequences, 1);
    }

    #[test]
    fn marked_cjk_pieces_get_one_word_per_character() {
        // X-ASR style: every CJK character is a word-start piece, English is cased BPE.
        let e = HotwordEncoder::parse("<blk> 0\n\u{2581}自 1\n\u{2581}制 2\n\u{2581}力 3\n\u{2581}U 4\nS 5\nT 6\n\u{2581}AI 7\n");
        assert_eq!(e.encode(&["自制力"]).text, "\u{2581}自 \u{2581}制 \u{2581}力");
        assert_eq!(e.encode(&["UST"]).text, "\u{2581}U S T");
        assert_eq!(e.encode(&["AI自制力 :2"]).text, "\u{2581}AI \u{2581}自 \u{2581}制 \u{2581}力 :2");
    }

    #[test]
    fn plain_terms_keep_scores_and_skip_uncovered_characters() {
        let e = HotwordEncoder::parse("<unk> 0\n\u{2581}D 1\na 2\nn 3\ne 4\n\u{2581}T 5\nu 6\nr 7\n\u{2581}S 8\no 9\ny 10\nz 11\n<blk> 12\n");
        let enc = e.encode_plain(&["  Dane   Turner ", "Soyuz :2.5", "Sojus", "空间站", "a/b", "#x"]);
        assert_eq!(enc.text, "Dane Turner/Soyuz :2.5");
        assert_eq!(enc.sequences, 2);
        assert_eq!(enc.skipped, vec!["Sojus", "空间站", "a/b", "#x"]);
    }

    #[test]
    fn char_terms_are_spelled_as_written_and_in_lower_case_and_unknown_characters_skip_the_term() {
        let e = HotwordEncoder::parse("<unk> 0\n今 1\n井 2\nG 3\ni 4\nt 5\nH 6\nu 7\nb 8\ng 9\nh 10\nD 11\nN 12\nA 13\nd 14\nn 15\n\u{2581} 16\n");
        let enc = e.encode_chars(&["今井 :2", "GitHub", "Git Hub", "DNA", "鬱", "a/b", " "]);
        // "dna" cannot be spelled ("a" is no piece): only the form as written is sent.
        assert_eq!(enc.text, "今 井 :2/G i t H u b/g i t h u b/D N A");
        assert_eq!(enc.sequences, 4);
        assert_eq!(enc.skipped, vec!["鬱", "a/b"]);
    }

    #[test]
    fn no_upper_case_letter_by_letter_variants() {
        let e = HotwordEncoder::parse("<blk> 0\n\u{2581}ma 1\nster 2\n\u{2581}M 3\nA 4\nS 5\nT 6\nE 7\nR 8\n\u{2581}Ma 9\n");
        let enc = e.encode(&["master"]);
        assert_eq!(enc.text, "\u{2581}ma ster/\u{2581}Ma ster");
    }

    #[test]
    fn unspellable_and_slash_terms_are_skipped() {
        let e = bpe();
        let enc = e.encode(&["xyz", "a/b", "  "]);
        assert_eq!(enc.skipped, vec!["xyz", "a/b"]);
        assert_eq!((enc.text.as_str(), enc.sequences), ("", 0));
    }

    #[test]
    fn multi_char_pieces_without_word_marker_are_not_sent() {
        // sherpa would split "ab" into characters (cjkchar) and look up "a", "b" separately.
        let e = HotwordEncoder::parse("ab 0\ncd 1\n<blk> 2\n");
        assert_eq!(e.encode(&["abcd"]).skipped, vec!["abcd"]);
    }
}
