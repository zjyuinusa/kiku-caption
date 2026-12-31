//! What Whisper needs around the decoder: audio cut below its 30 s window, and the text it
//! invents on silence or noise taken out.

use crate::SAMPLE_RATE;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

/// Longest piece handed to Whisper. sherpa-onnx drops everything past 29.5 s; stopping at 25 s
/// leaves room for tail padding and keeps the text inside the decoder's token budget.
pub const WHISPER_MAX_SECONDS: usize = 25;
/// How far from the even split point a quieter place to cut is looked for.
const SEARCH_SECONDS: usize = 3;
const FRAME: usize = SAMPLE_RATE as usize / 10;

/// Zero frames appended to each piece (sherpa-onnx's own value).
pub(crate) const TAIL_PADDINGS: i32 = 1000;
/// sherpa-onnx allows 6 tokens per second by default, too few for Japanese, Thai or Hindi.
pub(crate) const MAX_TOKENS_PER_SECOND: i32 = 24;
/// Whisper's text context (448) minus the prompt tokens.
const MAX_CONTEXT_TOKENS: i32 = 440;

/// The per-stream token budget: short pieces get at least about 30 tokens.
pub(crate) fn tokens_per_second(samples: usize) -> i32 {
    let seconds = samples as f32 / SAMPLE_RATE as f32;
    MAX_TOKENS_PER_SECOND.max((30.0 / seconds.max(0.1)).ceil() as i32)
}

pub(crate) fn token_limit(samples: usize) -> i32 {
    let frames = (samples / (SAMPLE_RATE as usize / 100)) as f64;
    ((frames / 100.0 * f64::from(tokens_per_second(samples))) as i32).min(MAX_CONTEXT_TOKENS)
}

/// Cuts `samples` into pieces of at most [`WHISPER_MAX_SECONDS`], of similar length, each cut
/// moved to the quietest nearby frame. The pieces cover the input without gaps.
pub fn split_for_whisper(samples: &[f32]) -> Vec<Range<usize>> {
    let max = WHISPER_MAX_SECONDS * SAMPLE_RATE as usize;
    let search = SEARCH_SECONDS * SAMPLE_RATE as usize;
    let mut out = Vec::new();
    let mut start = 0;
    while samples.len() - start > max {
        let left = samples.len() - start;
        let target = start + left / left.div_ceil(max);
        let from = target.saturating_sub(search).max(start + FRAME);
        let to = (target + search).min(start + max);
        let energy = |at: usize| samples[at - FRAME..at].iter().map(|s| s * s).sum::<f32>();
        let mut cut = target;
        let mut best = f32::INFINITY;
        let mut at = from + FRAME;
        while at <= to {
            let e = energy(at);
            if e < best || (e == best && at.abs_diff(target) < cut.abs_diff(target)) {
                best = e;
                cut = at - FRAME / 2;
            }
            at += FRAME / 2;
        }
        out.push(start..cut);
        start = cut;
    }
    if start < samples.len() {
        out.push(start..samples.len());
    }
    out
}

/// Digital silence or a signal far below any speech: Whisper only invents text for it.
pub(crate) fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|s| s.abs() < 1e-4)
}

/// The language codes a Whisper encoder declares in its ONNX metadata (`all_language_codes`,
/// stored at the end of the file). `None` when it cannot be read.
pub(crate) fn declared_languages(encoder: &Path) -> Option<Vec<String>> {
    let mut file = std::fs::File::open(encoder).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(256 * 1024))).ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    parse_declared(&tail)
}

fn parse_declared(bytes: &[u8]) -> Option<Vec<String>> {
    const KEY: &[u8] = b"all_language_codes";
    let at = bytes.windows(KEY.len()).rposition(|w| w == KEY)? + KEY.len();
    // Protobuf: field 2, length-delimited, then a varint length.
    let rest = bytes.get(at..)?;
    if *rest.first()? != 0x12 {
        return None;
    }
    let (mut len, mut shift, mut i) = (0usize, 0, 1);
    loop {
        let b = *rest.get(i)?;
        i += 1;
        len |= usize::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 21 {
            return None;
        }
    }
    let list = std::str::from_utf8(rest.get(i..i + len)?).ok()?;
    Some(list.split(',').map(str::to_string).collect())
}

/// Credits and outros Whisper writes over silence. Matched anywhere in the text.
const CREDITS: &[&str] = &[
    "amara.org",
    "amara org",
    "字幕由",
    "字幕志愿者",
    "字幕志願者",
    "明镜与点点",
    "明鏡與點點",
    "sous-titrage",
    "sous-titres réalisés",
    "untertitel im auftrag",
    "untertitelung",
    "untertitel der amara",
    "sottotitoli creati",
    "sottotitoli e revisione",
    "subtítulos realizados",
    "subtitulado por",
    "legendas pela comunidade",
    "субтитры сделал",
    "субтитры создавал",
    "редактор субтитров",
    "dimatorzok",
    "ترجمة نانسي",
    "altyazı m.k",
    "ghiền mì gõ",
    "한글자막 by",
    "mbc 뉴스 이덕영",
];

/// Whole outputs that are outros of online videos. Dropped only when they are all there is.
const OUTROS: &[&str] = &[
    "thanks for watching",
    "thank you for watching",
    "thank you so much for watching",
    "ご視聴ありがとうございました",
    "ご視聴ありがとうございます",
    "チャンネル登録をお願いします",
    "谢谢观看",
    "谢谢大家观看",
    "感谢观看",
    "謝謝觀看",
    "感謝觀看",
    "시청해주셔서 감사합니다",
    "시청해 주셔서 감사합니다",
    "구독과 좋아요 부탁드립니다",
    "merci d'avoir regardé",
    "merci d'avoir regardé cette vidéo",
    "gracias por ver el video",
    "vielen dank fürs zuschauen",
    "danke fürs zuschauen",
    "obrigado por assistir",
    "grazie per la visione",
    "продолжение следует",
    "спасибо за просмотр",
    "اشتركوا في القناة",
    "terima kasih telah menonton",
    "cảm ơn các bạn đã theo dõi",
    "ขอบคุณที่รับชม",
    "देखने के लिए धन्यवाद",
    "izlediğiniz için teşekkür ederim",
    "izlediğiniz için teşekkürler",
];

/// Letters, digits and the marks that belong to them.
fn is_spoken(c: char) -> bool {
    c.is_alphanumeric() || kiku_core::lang::is_combining_mark(c)
}

fn fold(text: &str) -> String {
    let kept: String = text.to_lowercase().chars().map(|c| if is_spoken(c) || c == '\'' { c } else { ' ' }).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn closer(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '（' => Some('）'),
        '【' => Some('】'),
        '［' => Some('］'),
        '*' => Some('*'),
        _ => None,
    }
}

/// Removes `[Music]`-style tags and music notes. Whisper does not write brackets for speech.
fn strip_tags(text: &str) -> String {
    let chars: Vec<char> = text.chars().filter(|c| !matches!(c, '♪' | '♫' | '♬' | '♩')).collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = closer(chars[i]) {
            match chars[i + 1..].iter().position(|&c| c == end) {
                Some(n) => {
                    i += n + 2;
                    continue;
                }
                // An unclosed tag at the start is all tag.
                None if out.trim().is_empty() && chars[i] != '*' => break,
                None => {}
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first run where a unit of up to 40 characters repeats back to back often enough to be a
/// decoding loop: (start, unit length, end).
fn find_loop(chars: &[char]) -> Option<(usize, usize, usize)> {
    for start in 0..chars.len() {
        for unit in 1..=40.min((chars.len() - start) / 4) {
            let pattern = &chars[start..start + unit];
            if !pattern.iter().any(|&c| is_spoken(c)) {
                continue;
            }
            let mut count = 1;
            while chars.get(start + count * unit..start + (count + 1) * unit) == Some(pattern) {
                count += 1;
            }
            // "1000000" and "哈哈哈" are real; loops run much longer.
            let needed = if unit == 1 { 10 } else if unit <= 3 { 6 } else { 5 };
            if count >= needed {
                return Some((start, unit, start + count * unit));
            }
        }
    }
    None
}

/// Cleans one Whisper result. `hit_limit`: decoding ran out of tokens before an end of text.
/// Empty when nothing spoken is left.
pub fn clean_whisper_text(text: &str, hit_limit: bool) -> String {
    let text = strip_tags(text);
    if !text.chars().any(is_spoken) {
        return String::new();
    }
    let lower = text.to_lowercase();
    if CREDITS.iter().any(|c| lower.contains(c)) {
        return String::new();
    }
    let folded = fold(&text);
    if OUTROS.iter().any(|o| fold(o) == folded) {
        return String::new();
    }
    let mut chars: Vec<char> = text.chars().collect();
    let mut looped = false;
    while let Some((start, unit, end)) = find_loop(&chars) {
        looped = true;
        // A loop that fills most of the output: only real speech before it is worth keeping.
        if (end - start) * 10 >= chars.len() * 7 {
            let before: usize = chars[..start]
                .iter()
                .filter(|&&c| is_spoken(c) && !kiku_core::lang::is_combining_mark(c))
                .map(|&c| if kiku_core::lang::is_narrow_letter(c) || c.is_ascii_digit() { 1 } else { 2 })
                .sum();
            if before < 20 {
                return String::new();
            }
            chars.truncate(start + unit);
            break;
        }
        chars.drain(start + unit..end);
    }
    let out: String = chars.into_iter().collect();
    if hit_limit && looped {
        // What came before the loop is kept only when it is more than a fragment.
        if out.chars().filter(|&c| is_spoken(c)).count() < 4 {
            return String::new();
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: usize = SAMPLE_RATE as usize;

    fn tone(seconds: f32) -> Vec<f32> {
        (0..(seconds * SR as f32) as usize).map(|i| (i as f32 * 0.05).sin() * 0.3).collect()
    }

    #[test]
    fn long_audio_is_split_below_thirty_seconds_without_gaps() {
        assert!(split_for_whisper(&[]).is_empty());
        assert_eq!(split_for_whisper(&tone(12.0)), vec![0..12 * SR]);
        assert_eq!(split_for_whisper(&tone(25.0)).len(), 1);
        for seconds in [26.0, 30.0, 31.0, 50.0, 61.5, 180.0] {
            let audio = tone(seconds);
            let parts = split_for_whisper(&audio);
            assert!(parts.len() >= 2, "{seconds}");
            assert_eq!(parts[0].start, 0);
            assert_eq!(parts.last().unwrap().end, audio.len());
            assert!(parts.windows(2).all(|w| w[0].end == w[1].start));
            assert!(parts.iter().all(|p| p.len() <= WHISPER_MAX_SECONDS * SR && p.len() > 5 * SR), "{seconds}: {parts:?}");
        }
    }

    #[test]
    fn the_cut_lands_in_a_pause() {
        let mut audio = tone(40.0);
        audio[21 * SR..22 * SR].fill(0.0);
        let parts = split_for_whisper(&audio);
        assert!((21 * SR..22 * SR).contains(&parts[0].end), "{parts:?}");
    }

    #[test]
    fn silence_tags_credits_and_loops_are_dropped() {
        assert!(is_silent(&[0.0; 1600]) && !is_silent(&tone(0.1)));
        for junk in [
            "",
            " ... ",
            "[MUSIC]",
            "(音楽)",
            "(字幕:J Chong)",
            "(     )",
            "♪♪",
            "( 詞: 詞: 詞: 詞",
            "Subtitles by the Amara.org community",
            "字幕由Amara.org社区提供",
            "ご視聴ありがとうございました。",
            "Thank you for watching!",
            "Продолжение следует...",
            "このように、このように、このように、このように、このように、このように、このように、",
            "我不是我不是我不是我不是我不是我不是我不是",
            "3.5.5.5.5.5.5.5.5.5.5.5.5.5.",
            "the the the the the the the the",
        ] {
            assert_eq!(clean_whisper_text(junk, true), "", "{junk}");
        }
    }

    #[test]
    fn real_speech_is_kept() {
        for text in ["Thank you.", "ありがとうございました。", "预算是1000000元。", "哈哈哈哈", "no no no", "आज हमारी बैठक है।", "لدينا اجتماع اليوم"] {
            assert_eq!(clean_whisper_text(text, false), text);
        }
        assert_eq!(clean_whisper_text("[Music] Let's begin.", false), "Let's begin.");
        let tail = format!("We agreed on the budget for next quarter and {}", "so on ".repeat(6));
        assert_eq!(clean_whisper_text(&tail, false), "We agreed on the budget for next quarter and so on");
        // A loop that runs to the token limit after a real sentence.
        let runaway = format!("来週の会議で予算について話します。{}", "それで、".repeat(80));
        assert_eq!(clean_whisper_text(&runaway, true), "来週の会議で予算について話します。それで、");
    }

    #[test]
    fn token_budget_and_declared_languages() {
        assert_eq!(tokens_per_second(10 * SR), MAX_TOKENS_PER_SECOND);
        assert!(token_limit(SR / 2) >= 29);
        assert_eq!(token_limit(25 * SR), MAX_CONTEXT_TOKENS);
        let list = "en,zh,de,".repeat(20) + "yue";
        let mut bytes = b"\x0a\x12all_language_codes\x12".to_vec();
        bytes.extend([(list.len() & 0x7f) as u8 | 0x80, (list.len() >> 7) as u8]);
        bytes.extend(list.as_bytes());
        assert_eq!(parse_declared(&bytes).unwrap().last().unwrap(), "yue");
        assert!(parse_declared(b"nothing").is_none());
    }
}
