//! Language tags shared by captions, translation and the CLI.
//!
//! UI languages are the BCP-47 tags in [`UI_LANGUAGES`]. Caption languages are the short codes of
//! [`CAPTION_LANGUAGES`], plus `auto` (no hint) and `und` (nothing known).

use crate::CaptionMode;

/// One supported caption language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptionLanguage {
    /// Short code stored in settings and on captions.
    pub code: &'static str,
    /// English name for model prompts.
    pub name: &'static str,
    /// Written without spaces between words.
    pub unspaced: bool,
    /// Written in the Latin script.
    pub latin: bool,
}

const fn spaced(code: &'static str, name: &'static str) -> CaptionLanguage {
    CaptionLanguage { code, name, unspaced: false, latin: false }
}

const fn unspaced(code: &'static str, name: &'static str) -> CaptionLanguage {
    CaptionLanguage { code, name, unspaced: true, latin: false }
}

const fn latin(code: &'static str, name: &'static str) -> CaptionLanguage {
    CaptionLanguage { code, name, unspaced: false, latin: true }
}

/// Every supported caption language, in display order. Which of them local captions can use
/// depends on the installed models.
pub const CAPTION_LANGUAGES: [CaptionLanguage; 17] = [
    unspaced("zh", "Simplified Chinese"),
    latin("en", "English"),
    unspaced("ja", "Japanese"),
    spaced("ko", "Korean"),
    unspaced("yue", "Cantonese"),
    latin("es", "Spanish"),
    latin("fr", "French"),
    latin("de", "German"),
    latin("pt", "Portuguese"),
    latin("it", "Italian"),
    spaced("ru", "Russian"),
    spaced("ar", "Arabic"),
    spaced("hi", "Hindi"),
    latin("id", "Indonesian"),
    latin("vi", "Vietnamese"),
    unspaced("th", "Thai"),
    latin("tr", "Turkish"),
];

const fn codes() -> [&'static str; 17] {
    let mut out = [""; 17];
    let mut i = 0;
    while i < 17 {
        out[i] = CAPTION_LANGUAGES[i].code;
        i += 1;
    }
    out
}

/// The codes of [`CAPTION_LANGUAGES`], in the same order.
pub const LOCAL_LANGUAGES: [&str; 17] = codes();

/// The table row of a supported caption language (`zh-CN` finds `zh`).
pub fn caption_language(code: &str) -> Option<&'static CaptionLanguage> {
    let tag = language_tag(code);
    CAPTION_LANGUAGES.iter().find(|l| l.code == tag)
}

/// Whether a language is written without spaces between words (`zh`, `ja`, `yue`, `th`).
pub fn is_unspaced_language(code: &str) -> bool {
    caption_language(code).is_some_and(|l| l.unspaced)
}

/// `zh-CN`, `ja-JP`, `en-US` and the short codes all collapse to their short code (`zh`, `ja`,
/// `en`, `ko`, ...).
pub fn language_tag(code: &str) -> String {
    let trimmed = code.trim().to_ascii_lowercase();
    let head = trimmed.split(['_', '-']).next().unwrap_or(trimmed.as_str());
    match head {
        "" | "auto" => "auto".into(),
        "und" => "und".into(),
        "zh" | "cmn" => "zh".into(),
        "ja" | "jp" => "ja".into(),
        other => other.to_string(),
    }
}

/// English name of a language for model prompts (translation, transcription, minutes). `zh` is
/// explicitly Simplified Chinese; `auto` / `und` read as "the spoken language"; an unknown code is
/// returned as its tag.
pub fn language_name(code: &str) -> String {
    match language_tag(code).as_str() {
        "auto" | "und" => "the spoken language".into(),
        other => CAPTION_LANGUAGES.iter().find(|l| l.code == other).map_or(other, |l| l.name).to_string(),
    }
}

/// True when both sides are a concrete language and they match (`ja` and `ja-JP` match).
pub fn same_language(a: &str, b: &str) -> bool {
    let a = language_tag(a);
    let b = language_tag(b);
    !matches!(a.as_str(), "" | "auto" | "und") && a == b
}

/// Interface languages stored in settings, in the Settings list order.
pub const UI_LANGUAGES: [&str; 15] = [
    "zh-CN", "en-US", "ja-JP", "ko-KR", "es-ES", "fr-FR", "de-DE", "pt-BR", "it-IT", "ru-RU", "hi-IN", "id-ID", "vi-VN",
    "th-TH", "tr-TR",
];

/// Short codes the translation target may take from the interface language.
const UI_TARGET_CODES: [&str; 15] = ["zh", "en", "ja", "ko", "es", "fr", "de", "pt", "it", "ru", "hi", "id", "vi", "th", "tr"];

/// A stored interface language, or `zh-CN` when the value is missing or unknown.
pub fn normalize_ui_language(ui_language: &str) -> &'static str {
    UI_LANGUAGES.iter().copied().find(|l| *l == ui_language).unwrap_or("zh-CN")
}

/// Translation target for a UI language. Unknown values follow the default UI, Chinese.
pub fn ui_target_language(ui_language: &str) -> &'static str {
    let tag = language_tag(ui_language);
    UI_TARGET_CODES.iter().copied().find(|c| *c == tag).unwrap_or("zh")
}

/// The supported caption language a stored value names; `None` for empty, `auto` and unknown
/// codes. Nothing stands in for a missing language.
pub fn local_language(configured: &str) -> Option<&'static str> {
    caption_language(configured).map(|l| l.code)
}

/// A local recognition language as settings keep it: the short code of a supported language,
/// empty when none is set, and any other value as its tag, so starting captions refuses it
/// instead of recognizing some other language.
pub fn stored_local_language(configured: &str) -> String {
    if configured.trim().is_empty() {
        return String::new();
    }
    language_tag(configured)
}

/// Language the caption engine should be asked for. Local mode uses `local` (see
/// [`local_language`]; an unsupported value is passed on as is and an empty one is `und`); API
/// mode keeps `api`, including `auto`.
pub fn effective_recognition_language(mode: CaptionMode, api: &str, local: &str) -> String {
    if mode == CaptionMode::LocalCtc {
        let tag = language_tag(local);
        return if tag == "auto" { "und".into() } else { tag };
    }
    let tag = language_tag(api);
    if tag == "auto" { "auto".into() } else { tag }
}

/// True when the caller asked not to force a recognition language.
pub fn is_auto_language(code: &str) -> bool {
    language_tag(code) == "auto"
}

/// Languages push-to-talk will translate into. `auto` and anything else are not a concrete target.
pub const VOICE_TARGET_LANGUAGES: [&str; 3] = ["en", "ja", "zh"];

/// The recognition language push-to-talk follows when its target setting is `auto`: the running
/// caption session's language, otherwise the language selected for the active caption mode.
/// An empty session language falls through to the selected language (API mode may be `auto`).
pub fn voice_meeting_language(
    captions_running: bool,
    session_language: Option<&str>,
    mode: CaptionMode,
    api_language: &str,
    local_language_code: &str,
) -> String {
    if captions_running {
        if let Some(lang) = session_language.map(str::trim).filter(|s| !s.is_empty()) {
            return lang.to_string();
        }
    }
    effective_recognition_language(mode, api_language, local_language_code)
}

/// Concrete push-to-talk target for one utterance. Never `auto`.
///
/// A supported `configured` code (`en`, `ja`, `zh`, also `ja-JP`) is returned as-is, including
/// when it equals the source language. `auto` and empty use `meeting_language` when that is
/// supported, and English otherwise. Any other code is English.
pub fn resolve_voice_target(configured: &str, meeting_language: &str) -> &'static str {
    let configured = language_tag(configured);
    if let Some(lang) = voice_target_code(&configured) {
        return lang;
    }
    if configured != "auto" {
        return "en";
    }
    voice_target_code(&language_tag(meeting_language)).unwrap_or("en")
}

fn voice_target_code(tag: &str) -> Option<&'static str> {
    VOICE_TARGET_LANGUAGES.into_iter().find(|l| *l == tag)
}

/// A Latin letter, with or without accents.
pub fn is_latin_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || (matches!(c, '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}') && c.is_alphabetic())
}

/// Script heuristic for one caption. Hiragana or katakana means Japanese even when kanji
/// outnumber the kana. Hangul is Korean. Ideographs without kana are Chinese (written Cantonese
/// included, see [`is_cantonese`]). Cyrillic, Arabic, Devanagari and Thai script name their
/// language. Latin text is told apart by typical letters and words, and is English otherwise.
pub fn detect_language(text: &str) -> Option<&'static str> {
    let mut kana = 0u32;
    let mut hangul = 0u32;
    let mut han = 0u32;
    let mut latin = 0u32;
    let mut others = [("ru", 0u32), ("ar", 0), ("hi", 0), ("th", 0)];
    for c in text.chars() {
        match c {
            '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9D}' => kana += 1,
            '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7AF}' => hangul += 1,
            '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' => han += 1,
            '\u{0400}'..='\u{04FF}' => others[0].1 += 1,
            '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' if c != '\u{FEFF}' => {
                others[1].1 += 1
            }
            '\u{0900}'..='\u{097F}' => others[2].1 += 1,
            '\u{0E00}'..='\u{0E7F}' => others[3].1 += 1,
            c if is_latin_letter(c) => latin += 1,
            _ => {}
        }
    }
    if kana > 0 && kana >= hangul {
        return Some("ja");
    }
    if hangul > 0 {
        return Some("ko");
    }
    if han > 0 && han >= latin {
        return Some("zh");
    }
    if let Some((code, n)) = others.into_iter().max_by_key(|(_, n)| *n)
        && n > 0
        && n >= latin
    {
        return Some(code);
    }
    if latin > 0 {
        return Some(detect_latin(text));
    }
    None
}

/// Common words of each Latin-script language, leaving out those several of them share.
const LATIN_WORDS: [(&str, &str); 8] = [
    ("en", "the and is are was were this that with you have for of it we they what will would there which been from"),
    ("es", "el los las y es por pero muy está están también hay esto eso del nosotros gracias hola porque ahora"),
    ("fr", "le les et est des une pas je vous nous avec pour dans sur cette sont mais très merci bonjour c'est qu'il être aussi"),
    ("de", "der das und ist nicht ich wir sie ein eine mit auf für auch aber dass sind haben wird dem den oder danke"),
    ("pt", "não uma os com você isso são também muito obrigado em um dos das nós então agora"),
    ("it", "il gli che di è non sono per questo della anche perché molto grazie ciao abbiamo nel degli alla"),
    ("id", "yang dan ini itu dengan untuk tidak saya kami kita akan ada dari pada adalah juga sudah bisa mereka atau"),
    ("vi", "và của là không có những được một này cho với người các trong đã"),
];
const TURKISH_WORDS: &str = "ve bir bu için ile çok değil olarak daha ama var gibi ben biz şey evet teşekkürler merhaba";

fn detect_latin(text: &str) -> &'static str {
    let lower = text.to_lowercase();
    let mut scores = [0i32; 9];
    let mut bump = |code: &str, n: i32| {
        let i = LATIN_WORDS.iter().position(|(c, _)| *c == code).unwrap_or(8);
        scores[i] += n;
    };
    for word in lower.split(|c: char| !(is_latin_letter(c) || c == '\'' || c == '’' || ('\u{0300}'..='\u{036F}').contains(&c))) {
        let word = word.trim_matches(['\'', '’']);
        if word.is_empty() {
            continue;
        }
        for (code, list) in LATIN_WORDS {
            if list.split(' ').any(|w| w == word) {
                bump(code, 2);
            }
        }
        if TURKISH_WORDS.split(' ').any(|w| w == word) {
            bump("tr", 2);
        }
    }
    for c in lower.chars().filter(|c| !c.is_ascii()) {
        match c {
            'ñ' | '¿' | '¡' => bump("es", 3),
            'ß' => bump("de", 3),
            'ä' => bump("de", 2),
            'ã' | 'õ' => bump("pt", 3),
            'œ' | 'è' | 'ê' | 'ë' | 'î' | 'û' => bump("fr", 1),
            'ì' | 'ò' => bump("it", 1),
            'ğ' | 'ş' | 'ı' => bump("tr", 3),
            'ă' | 'đ' | 'ơ' | 'ư' | '\u{1EA0}'..='\u{1EF9}' => bump("vi", 3),
            _ => {}
        }
    }
    let (best, score) = scores.iter().copied().enumerate().max_by_key(|(i, s)| (*s, std::cmp::Reverse(*i))).unwrap_or((0, 0));
    if best == 0 || score < 3 {
        return "en";
    }
    LATIN_WORDS.get(best).map_or("tr", |(code, _)| code)
}

/// Characters written Cantonese uses and standard Chinese practically never does.
const CANTONESE_STRONG: &str = "嘅咗冇喺嘢佢哋啲嚟嗰咩攞搵揾畀㗎噉嘥啱嘞喎冚";
/// Cantonese words that also turn up in standard Chinese (唔 as a hum, 關係, 一睇).
const CANTONESE_WEAK: &str = "唔係睇乜咁";

/// Whether Chinese text is written Cantonese: one strong marker, or two weak ones.
pub fn is_cantonese(text: &str) -> bool {
    let score: u32 = text
        .chars()
        .map(|c| if CANTONESE_STRONG.contains(c) { 2 } else if CANTONESE_WEAK.contains(c) { 1 } else { 0 })
        .sum();
    score >= 2
}

/// Language stored on one API caption: the script when it is obvious, otherwise the requested
/// language, or `und` when the request was `auto` and the script was not obvious. Chinese text
/// in written Cantonese is `yue`, so a Chinese target still translates it into Mandarin.
/// Where one script serves several languages, the requested one stands: Cantonese stays `yue`
/// and a requested Latin-script language stays itself.
pub fn segment_language(requested: &str, text: &str) -> String {
    let tag = language_tag(requested);
    if let Some(found) = detect_language(text) {
        if found == "zh" && (tag == "yue" || is_cantonese(text)) {
            return "yue".into();
        }
        let is_latin = |code: &str| caption_language(code).is_some_and(|l| l.latin);
        if is_latin(found) && is_latin(&tag) {
            return tag;
        }
        return found.into();
    }
    if tag == "auto" { "und".into() } else { tag }
}

/// A mark that belongs to the character before it: Latin diacritics, Arabic vowel signs,
/// Devanagari and Thai vowel and tone signs, and the zero-width joiners.
pub fn is_combining_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{0483}'..='\u{0489}'
        | '\u{0610}'..='\u{061A}'
        | '\u{064B}'..='\u{065F}'
        | '\u{0670}'
        | '\u{06D6}'..='\u{06DC}'
        | '\u{06DF}'..='\u{06E4}'
        | '\u{06E7}'..='\u{06E8}'
        | '\u{06EA}'..='\u{06ED}'
        | '\u{0900}'..='\u{0903}'
        | '\u{093A}'..='\u{093C}'
        | '\u{093E}'..='\u{094F}'
        | '\u{0951}'..='\u{0957}'
        | '\u{0962}'..='\u{0963}'
        | '\u{0E31}'
        | '\u{0E33}'..='\u{0E3A}'
        | '\u{0E47}'..='\u{0E4E}'
        | '\u{200C}'..='\u{200D}'
        | '\u{3099}'..='\u{309A}'
        | '\u{FE00}'..='\u{FE0F}')
}

/// Whether text may be cut between `before` and `after` without breaking a written cluster:
/// never before a combining mark, after a virama or joiner, or after a Thai leading vowel.
pub fn can_cut_between(before: char, after: char) -> bool {
    !is_combining_mark(after) && !matches!(before, '\u{094D}' | '\u{200D}' | '\u{0E40}'..='\u{0E44}')
}

/// `chars[..n]`, shortened so that no written cluster is cut.
pub fn cluster_prefix(chars: &[char], n: usize) -> usize {
    let mut n = n.min(chars.len());
    while n > 0 && n < chars.len() && !can_cut_between(chars[n - 1], chars[n]) {
        n -= 1;
    }
    n
}

/// The first `n` characters of `text` at most, without cutting a written cluster.
pub fn truncate_chars(text: &str, n: usize) -> &str {
    let Some((end, _)) = text.char_indices().nth(n) else { return text };
    let mut cut = end;
    while cut > 0 {
        let after = text[cut..].chars().next().unwrap_or(' ');
        let before = text[..cut].chars().next_back().unwrap_or(' ');
        if can_cut_between(before, after) {
            break;
        }
        cut -= before.len_utf8();
    }
    &text[..cut]
}

/// A character of a script written without spaces between words (Han, kana, Thai, and the CJK
/// punctuation around them).
pub fn is_unspaced_char(c: char) -> bool {
    matches!(c,
        '\u{0E00}'..='\u{0E7F}'
        | '\u{2E80}'..='\u{30FF}'
        | '\u{31F0}'..='\u{31FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{3FFFF}')
}

/// A letter, digit or mark of a script that separates words with spaces (Latin with accents,
/// Cyrillic, Arabic, Devanagari, Hangul).
pub fn is_spaced_word_char(c: char) -> bool {
    (c.is_alphanumeric() || is_combining_mark(c)) && !is_unspaced_char(c)
}

/// A letter of an alphabetic script whose letters are about as narrow as Latin ones (Latin,
/// Greek, Cyrillic, Arabic, Devanagari, Thai). Hangul, kana and Han are not.
pub fn is_narrow_letter(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '\u{00C0}'..='\u{0EFF}' | '\u{1E00}'..='\u{1FFF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
        && c.is_alphabetic()
        && !is_combining_mark(c)
}

/// `at`, a byte offset on a character boundary of `text`, moved forward past the rest of the
/// written cluster it falls in.
pub fn cluster_end(text: &str, mut at: usize) -> usize {
    while let (Some(before), Some(after)) = (text[..at].chars().next_back(), text[at..].chars().next()) {
        if can_cut_between(before, after) {
            break;
        }
        at += after.len_utf8();
    }
    at
}

/// Joins two pieces of text in `language`.
pub fn join_text(language: &str, left: &str, right: &str) -> String {
    let (left, right) = (left.trim(), right.trim());
    if left.is_empty() || right.is_empty() {
        return format!("{left}{right}");
    }
    let latin_edge = left.ends_with(|c: char| c.is_ascii_alphanumeric()) && right.starts_with(|c: char| c.is_ascii_alphanumeric());
    let space = match caption_language(language) {
        Some(l) if l.unspaced => latin_edge,
        Some(_) => true,
        None => !left.ends_with(is_unspaced_char) && !right.starts_with(is_unspaced_char),
    };
    if space { format!("{left} {right}") } else { format!("{left}{right}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_names_for_prompts() {
        for (code, name) in [
            ("ja", "Japanese"),
            ("ja-JP", "Japanese"),
            ("zh", "Simplified Chinese"),
            ("zh-CN", "Simplified Chinese"),
            ("cmn", "Simplified Chinese"),
            ("en-US", "English"),
            ("ko", "Korean"),
            ("yue", "Cantonese"),
            ("auto", "the spoken language"),
            ("und", "the spoken language"),
            ("fr-FR", "French"),
            ("th", "Thai"),
            ("sw", "sw"),
        ] {
            assert_eq!(language_name(code), name, "{code}");
        }
    }

    #[test]
    fn tags_and_ui_targets() {
        assert_eq!(language_tag(" ja-JP "), "ja");
        assert_eq!(language_tag("zh-CN"), "zh");
        assert_eq!(language_tag("en-US"), "en");
        assert_eq!(language_tag("AUTO"), "auto");
        assert!(same_language("ja", "ja-JP"));
        assert!(!same_language("auto", "ja"));
        assert!(!same_language("und", "zh"));
        assert_eq!(ui_target_language("en-US"), "en");
        assert_eq!(ui_target_language("ja-JP"), "ja");
        assert_eq!(ui_target_language("zh-CN"), "zh");
        assert_eq!(ui_target_language("nope"), "zh");
        assert_eq!(ui_target_language("ko-KR"), "ko");
        assert_eq!(ui_target_language("de-DE"), "de");
        assert_eq!(ui_target_language("pt-BR"), "pt");
        assert_eq!(ui_target_language("th-TH"), "th");
        assert_eq!(ui_target_language("ar"), "zh");
        assert_eq!(normalize_ui_language("ja-JP"), "ja-JP");
        assert_eq!(normalize_ui_language("ko-KR"), "ko-KR");
        assert_eq!(normalize_ui_language("en"), "zh-CN");
        assert_eq!(normalize_ui_language("nope"), "zh-CN");
        assert_eq!(normalize_ui_language(""), "zh-CN");
    }

    #[test]
    fn local_mode_uses_its_own_language_and_api_keeps_auto() {
        assert_eq!(effective_recognition_language(CaptionMode::LocalCtc, "auto", "ja"), "ja");
        assert_eq!(effective_recognition_language(CaptionMode::LocalCtc, "ja", "en"), "en");
        assert_eq!(effective_recognition_language(CaptionMode::LocalCtc, "auto", "zh-CN"), "zh");
        assert_eq!(effective_recognition_language(CaptionMode::LlmApi, "auto", "en"), "auto");
        assert_eq!(effective_recognition_language(CaptionMode::LlmApi, "zh-CN", "ja"), "zh");
        assert_eq!(effective_recognition_language(CaptionMode::LlmApi, "  ", "ja"), "auto");
    }

    #[test]
    fn unknown_local_languages_never_become_japanese() {
        assert_eq!(local_language(""), None);
        assert_eq!(local_language("auto"), None);
        assert_eq!(local_language("sw"), None);
        assert_eq!(local_language("ko"), Some("ko"));
        assert_eq!(local_language(" EN-us "), Some("en"));
        assert_eq!(stored_local_language("  "), "");
        assert_eq!(stored_local_language("pt-BR"), "pt");
        assert_eq!(stored_local_language("SW"), "sw");
        assert_eq!(effective_recognition_language(CaptionMode::LocalCtc, "ja", ""), "und");
        assert_eq!(effective_recognition_language(CaptionMode::LocalCtc, "ja", "sw"), "sw");
        assert_eq!(effective_recognition_language(CaptionMode::LocalCtc, "auto", "yue"), "yue");
    }

    #[test]
    fn the_table_has_seventeen_languages_in_order() {
        assert_eq!(LOCAL_LANGUAGES.join(" "), "zh en ja ko yue es fr de pt it ru ar hi id vi th tr");
        let unspaced: Vec<&str> = LOCAL_LANGUAGES.into_iter().filter(|l| is_unspaced_language(l)).collect();
        assert_eq!(unspaced, ["zh", "ja", "yue", "th"]);
        for code in LOCAL_LANGUAGES {
            assert_eq!(language_tag(code), code);
            assert_eq!(local_language(code), Some(code));
            assert_ne!(language_name(code), code);
        }
    }

    #[test]
    fn every_table_language_is_detected() {
        for (code, text) in [
            ("zh", "今天的会议我们讨论一下"),
            ("en", "We will meet again tomorrow to discuss the budget"),
            ("ja", "今日は会議です"),
            ("ko", "오늘 회의를 시작합니다"),
            ("yue", "我哋今日喺度开会"),
            ("es", "Los niños están en la casa y mañana vamos al parque"),
            ("fr", "Nous avons une réunion avec les clients dans la salle"),
            ("de", "Wir haben heute eine Besprechung mit dem Team"),
            ("pt", "Nós não temos uma reunião com você amanhã"),
            ("it", "Questo è il progetto che abbiamo per la città"),
            ("ru", "Сегодня у нас совещание"),
            ("ar", "لدينا اجتماع اليوم"),
            ("hi", "आज हमारी बैठक है"),
            ("id", "Kami akan membahas rencana ini dengan tim yang baru"),
            ("vi", "Hôm nay chúng ta có cuộc họp với khách hàng"),
            ("th", "วันนี้เรามีการประชุม"),
            ("tr", "Bugün müşterilerle çok önemli bir toplantı var"),
        ] {
            assert_eq!(segment_language("auto", text), code, "{text}");
        }
        assert_eq!(segment_language("yue", "今天开会"), "yue");
        assert_eq!(segment_language("fr", "OK"), "fr");
        assert_eq!(segment_language("en", "Nous avons une réunion"), "en");
        assert_eq!(segment_language("fr", "今日は会議です"), "ja");
        assert_eq!(segment_language("ru", "Hello"), "en");
    }

    #[test]
    fn clusters_stay_whole_and_pieces_join_by_script() {
        // हिन्दी: ह + ि, न + ् + द + ी
        assert_eq!(truncate_chars("हिन्दी", 1), "");
        assert_eq!(truncate_chars("हिन्दी", 3), "हि");
        assert_eq!(truncate_chars("हिन्दी", 4), "हि");
        assert_eq!(truncate_chars("हिन्दी", 5), "हि");
        assert_eq!(truncate_chars("เก่ง", 1), "");
        assert_eq!(truncate_chars("น้ำ", 2), "");
        assert_eq!(truncate_chars("ที่นี่", 4), "ที่");
        assert_eq!(truncate_chars("abc", 2), "ab");
        let chars: Vec<char> = "ที่นี่".chars().collect();
        assert_eq!(cluster_prefix(&chars, 5), 3);
        assert_eq!(join_text("ja", "今日は", "晴れ"), "今日は晴れ");
        assert_eq!(join_text("th", "วันนี้", "ดี"), "วันนี้ดี");
        assert_eq!(join_text("ru", "Привет,", "мир"), "Привет, мир");
        assert_eq!(join_text("ar", "مرحبا", "بالعالم"), "مرحبا بالعالم");
        assert_eq!(join_text("auto", "café", "crème"), "café crème");
        assert!(is_spaced_word_char('\u{094D}') && !is_spaced_word_char('中'));
        assert_eq!(&"हिन्दी"[cluster_end("हिन्दी", 9)..], "");
        assert_eq!(&"ที่นี่"[cluster_end("ที่นี่", 3)..], "นี่");
        assert_eq!(cluster_end("abc", 0), 0);
        assert!(is_narrow_letter('é') && is_narrow_letter('ж') && is_narrow_letter('ก') && !is_narrow_letter('한'));
    }

    #[test]
    fn script_detection_prefers_kana_then_hangul_then_han_then_latin() {
        assert_eq!(detect_language("今日は会議です"), Some("ja"));
        assert_eq!(detect_language("OKです"), Some("ja"));
        assert_eq!(detect_language("안녕하세요"), Some("ko"));
        assert_eq!(detect_language("今天的会议"), Some("zh"));
        assert_eq!(detect_language("Hello"), Some("en"));
        assert_eq!(detect_language("了解"), Some("zh"));
        assert_eq!(detect_language("……"), None);
        assert_eq!(segment_language("auto", "Hello"), "en");
        assert_eq!(segment_language("auto", "……"), "und");
        assert_eq!(segment_language("ja", "……"), "ja");
    }

    #[test]
    fn written_cantonese_is_yue_and_standard_chinese_stays_zh() {
        assert_eq!(segment_language("auto", "我哋今日喺度开会"), "yue");
        assert_eq!(segment_language("zh", "佢话听日唔得闲"), "yue");
        assert_eq!(segment_language("auto", "唔係噉樣"), "yue");
        assert_eq!(segment_language("auto", "唔係呀"), "yue");
        assert_eq!(segment_language("auto", "今天的会议我们讨论一下"), "zh");
        assert_eq!(segment_language("auto", "唔，好的"), "zh");
        assert_eq!(segment_language("auto", "這兩者的關係"), "zh");
        assert!(!same_language("yue", "zh"));
    }

    #[test]
    fn voice_target_auto_follows_the_meeting_and_unsupported_codes_are_english() {
        assert_eq!(VOICE_TARGET_LANGUAGES, ["en", "ja", "zh"]);
        assert_eq!(resolve_voice_target("en", "ja"), "en");
        assert_eq!(resolve_voice_target("JA", "en"), "ja");
        assert_eq!(resolve_voice_target("zh-CN", "en"), "zh");
        assert_eq!(resolve_voice_target("ko", "ja"), "en");
        assert_eq!(resolve_voice_target("", "ja"), "ja");
        assert_eq!(resolve_voice_target("auto", "ja"), "ja");
        assert_eq!(resolve_voice_target("auto", "ja-JP"), "ja");
        assert_eq!(resolve_voice_target("auto", "zh"), "zh");
        assert_eq!(resolve_voice_target("auto", "en-US"), "en");
        assert_eq!(resolve_voice_target("auto", "auto"), "en");
        assert_eq!(resolve_voice_target("auto", "ko"), "en");
        assert_eq!(resolve_voice_target("auto", ""), "en");
        assert_eq!(resolve_voice_target("auto", "und"), "en");
        // A target that matches a non-auto source is still that language.
        assert_eq!(resolve_voice_target("ja", "ja"), "ja");
        assert_eq!(resolve_voice_target("auto", "ja"), "ja");

        assert_eq!(voice_meeting_language(true, Some("zh"), CaptionMode::LlmApi, "en", "ja"), "zh");
        assert_eq!(voice_meeting_language(true, Some("  "), CaptionMode::LlmApi, "en", "ja"), "en");
        assert_eq!(voice_meeting_language(true, None, CaptionMode::LocalCtc, "zh", "en"), "en");
        assert_eq!(voice_meeting_language(false, Some("zh"), CaptionMode::LlmApi, "en", "ja"), "en");
        assert_eq!(voice_meeting_language(false, None, CaptionMode::LocalCtc, "en", "ja"), "ja");
        assert_eq!(voice_meeting_language(false, None, CaptionMode::LlmApi, "auto", "ja"), "auto");
        assert_eq!(voice_meeting_language(false, None, CaptionMode::LlmApi, "zh-CN", "ja"), "zh");

        let running_auto = voice_meeting_language(true, Some("auto"), CaptionMode::LlmApi, "ja", "en");
        assert_eq!(resolve_voice_target("auto", &running_auto), "en");
        let local = voice_meeting_language(false, None, CaptionMode::LocalCtc, "auto", "ja");
        assert_eq!(resolve_voice_target("auto", &local), "ja");
        let api = voice_meeting_language(false, None, CaptionMode::LlmApi, "zh", "en");
        assert_eq!(resolve_voice_target("auto", &api), "zh");
        // Saved explicit target ignores a later meeting language.
        assert_eq!(resolve_voice_target("en", &api), "en");
    }
}
