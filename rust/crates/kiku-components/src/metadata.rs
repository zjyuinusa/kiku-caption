//! What the model market shows about a built-in catalog entry: family, size label, speed tier,
//! display names and one line of plain help. Kept beside [`crate::catalog`] so the pinned files
//! and the presentation can change independently. An entry without a row here still works: its
//! metadata is derived from the entry itself.

use crate::catalog::*;
use crate::download::hex_lower;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The caption language codes the model list uses, in display order.
const LIST_LANGUAGES: [&str; 17] = ["zh", "en", "ja", "ko", "yue", "es", "fr", "de", "pt", "it", "ru", "ar", "hi", "id", "vi", "th", "tr"];

/// Whether `code` is a caption language the model list knows.
pub fn is_known_language(code: &str) -> bool {
    LIST_LANGUAGES.contains(&code) || kiku_core::LOCAL_LANGUAGES.contains(&code)
}

/// The known codes of `codes`, each once, in their given order. Unknown codes are dropped.
pub fn known_languages<S: AsRef<str>>(codes: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in codes {
        let code = code.as_ref().trim().to_ascii_lowercase();
        if is_known_language(&code) && !out.contains(&code) {
            out.push(code);
        }
    }
    out
}

/// The languages M2M100 translates in this app (`kiku_mt::language_token`).
const M2M100_LANGUAGES: [&str; 3] = ["zh", "en", "ja"];

/// Fields a catalog entry may carry itself (`languages`, `family`, `sizeLabel`, `speed`,
/// `speedTier`), read from its serialized form, at the top level or inside `metadata`.
struct Carried(Value);

impl Carried {
    fn of(entry: &ModelCatalogEntry) -> Self {
        Self(serde_json::to_value(entry).unwrap_or(Value::Null))
    }

    fn get(&self, key: &str) -> Option<&Value> {
        let present = |v: &&Value| !v.is_null();
        self.0.get(key).filter(present).or_else(|| self.0.get("metadata")?.get(key).filter(present))
    }

    fn text(&self, keys: &[&str]) -> Option<String> {
        keys.iter().filter_map(|k| self.get(k)?.as_str()).map(str::trim).find(|t| !t.is_empty()).map(str::to_string)
    }

    fn languages(&self) -> Option<Vec<String>> {
        let list: Vec<&str> = self.get("languages")?.as_array()?.iter().filter_map(Value::as_str).collect();
        Some(known_languages(&list)).filter(|l| !l.is_empty())
    }
}

/// One text in the three interface languages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalizedText {
    pub zh: String,
    pub en: String,
    pub ja: String,
}

impl LocalizedText {
    pub fn new(zh: &str, en: &str, ja: &str) -> Self {
        Self { zh: zh.into(), en: en.into(), ja: ja.into() }
    }

    pub fn same(text: &str) -> Self {
        Self::new(text, text, text)
    }

    pub fn all(&self) -> [&str; 3] {
        [&self.zh, &self.en, &self.ja]
    }

    pub fn is_empty(&self) -> bool {
        self.all().iter().all(|t| t.trim().is_empty())
    }

    /// Fills missing languages from the first one present (English first).
    pub fn filled(mut self) -> Self {
        let fallback = [&self.en, &self.zh, &self.ja].into_iter().find(|t| !t.trim().is_empty()).cloned().unwrap_or_default();
        for t in [&mut self.zh, &mut self.en, &mut self.ja] {
            if t.trim().is_empty() {
                t.clone_from(&fallback);
            }
        }
        self
    }
}

/// Presentation metadata of one model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelMetadata {
    /// Models of one family are shown together (`Whisper`, `TinyASR`).
    pub family: String,
    pub streaming: bool,
    /// Short size name within the family (`tiny`, `0.6B`); may be empty.
    pub size_label: String,
    /// `fast`, `medium`, `slow` or empty.
    pub speed: String,
    /// The kind of computer this model is suggested for: `strong`, `standard`, `light` or empty.
    pub recommend_for: String,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
    pub name: LocalizedText,
    pub help: LocalizedText,
}

struct Row {
    id: &'static str,
    family: &'static str,
    size_label: &'static str,
    speed: &'static str,
    recommend_for: &'static str,
    tags: &'static [&'static str],
    name: [&'static str; 3],
    help: [&'static str; 3],
}

const ACCURATE: [&str; 3] = ["识别最准，适合大多数电脑。", "Most accurate; suits most PCs.", "いちばん正確で、たいていの PC に向いています。"];
const LIVE: [&str; 3] = ["边说边出字，需要较快的电脑。", "Text appears as people speak; needs a faster PC.", "話すそばから文字が出ます。速めの PC 向けです。"];
const LIGHT: [&str; 3] = ["体积小、运行轻，准确度稍低。", "Small and light to run; a little less accurate.", "小さく動作も軽め。精度はやや下がります。"];

const ROWS: &[Row] = &[
    Row { id: PARAKEET_JA, family: "Parakeet", size_label: "0.6B", speed: "medium", recommend_for: "standard", tags: &["nvidia", "ctc"], name: ["Parakeet 日语", "Parakeet Japanese", "Parakeet 日本語"], help: ACCURATE },
    Row { id: PARAKEET_EN, family: "Parakeet", size_label: "0.6B", speed: "medium", recommend_for: "standard", tags: &["nvidia", "tdt", "v3"], name: ["Parakeet 英语", "Parakeet English", "Parakeet 英語"], help: ACCURATE },
    Row { id: NEMOTRON_JA, family: "Nemotron", size_label: "0.6B", speed: "medium", recommend_for: "strong", tags: &["nvidia"], name: ["Nemotron 日语", "Nemotron Japanese", "Nemotron 日本語"], help: LIVE },
    Row { id: NEMOTRON_EN, family: "Nemotron", size_label: "0.6B", speed: "medium", recommend_for: "strong", tags: &["nvidia", "punctuation"], name: ["Nemotron 英语", "Nemotron English", "Nemotron 英語"], help: LIVE },
    Row {
        id: XASR_ZH,
        family: "X-ASR",
        size_label: "",
        speed: "fast",
        recommend_for: "standard",
        tags: &["xasr", "zipformer", "punctuation"],
        name: ["X-ASR 中文", "X-ASR Chinese", "X-ASR 中国語"],
        help: ["识别准，带标点，也能听懂夹杂的英语。", "Accurate, with punctuation; follows mixed-in English.", "正確で句読点付き。英語が混ざっても認識します。"],
    },
    Row {
        id: XASR_ZH_STREAMING,
        family: "X-ASR",
        size_label: "",
        speed: "fast",
        recommend_for: "strong",
        tags: &["xasr", "zipformer", "punctuation"],
        name: ["X-ASR 中文（实时）", "X-ASR Chinese (live)", "X-ASR 中国語（リアルタイム）"],
        help: LIVE,
    },
    Row { id: TINYASR_JA, family: "TinyASR", size_label: "tiny", speed: "fast", recommend_for: "light", tags: &["telegram", "zipformer", "light"], name: ["TinyASR 日语", "TinyASR Japanese", "TinyASR 日本語"], help: LIGHT },
    Row { id: TINYASR_EN, family: "TinyASR", size_label: "tiny", speed: "fast", recommend_for: "light", tags: &["telegram", "zipformer", "light"], name: ["TinyASR 英语", "TinyASR English", "TinyASR 英語"], help: LIGHT },
    Row { id: TINYASR_ZH, family: "TinyASR", size_label: "tiny", speed: "fast", recommend_for: "light", tags: &["telegram", "zipformer", "light"], name: ["TinyASR 中文", "TinyASR Chinese", "TinyASR 中国語"], help: LIGHT },
    Row {
        id: SILERO_VAD,
        family: "Silero",
        size_label: "",
        speed: "fast",
        recommend_for: "",
        tags: &["vad"],
        name: ["语音切分（Silero）", "Speech detection (Silero)", "音声の区切り（Silero）"],
        help: ["找出有人说话的部分，所有字幕方式都要用。", "Finds where people speak; every caption mode needs it.", "話している部分を見つけます。どの字幕方式でも必要です。"],
    },
    Row {
        id: SPEAKER_CAMPPLUS,
        family: "3D-Speaker",
        size_label: "",
        speed: "fast",
        recommend_for: "",
        tags: &["speaker", "campplus", "voiceprint"],
        name: ["说话人识别（CAM++）", "Speaker labels (CAM++)", "話者の区別（CAM++）"],
        help: ["给字幕标上是谁在说话，不需要可以不装。", "Marks who is speaking; optional.", "誰が話しているかを字幕に付けます。任意です。"],
    },
    Row {
        id: M2M100_418M,
        family: "M2M100",
        size_label: "418M",
        speed: "medium",
        recommend_for: "",
        tags: &["meta", "translation"],
        name: ["M2M100 翻译", "M2M100 translation", "M2M100 翻訳"],
        help: ["在本机翻译字幕，不需要联网和 API。", "Translates captions on this PC, offline and without an API.", "この PC で字幕を翻訳します。ネットも API も不要です。"],
    },
    Row {
        id: FIREFOX_TRANSLATIONS,
        family: "Firefox",
        size_label: "7 pairs",
        speed: "fast",
        recommend_for: "standard",
        tags: &["mozilla", "firefox", "translation"],
        name: ["Firefox 翻译", "Firefox translation", "Firefox 翻訳"],
        help: [
            "体积小、速度快、占用内存少。支持中、英、日、韩、法、德；部分语言经英语转译，其他语言保留原文。",
            "Small, fast and light on memory. Covers Chinese, English, Japanese, Korean, French and German; some pairs go through English, other languages keep the original text.",
            "小さく速く、メモリも軽めです。中国語・英語・日本語・韓国語・フランス語・ドイツ語に対応。英語経由の組もあり、それ以外の言語は原文のままです。",
        ],
    },
    Row {
        id: SUPERTONIC_3,
        family: "Supertonic",
        size_label: "129MB",
        speed: "medium",
        recommend_for: "standard",
        tags: &["tts", "supertonic", "openrail"],
        name: ["Supertonic 3", "Supertonic 3", "Supertonic 3"],
        help: [
            "在本机把日语和英语读成语音。没有中文。输出是合成语音。",
            "Reads Japanese and English on this PC. No Chinese. The output is synthetic speech.",
            "この PC で日本語と英語を読み上げます。中国語はありません。出力は合成音声です。",
        ],
    },
];

fn text(t: [&str; 3]) -> LocalizedText {
    LocalizedText::new(t[0], t[1], t[2])
}

/// The name of a row's model once it serves several languages: the language chips say which.
fn multilingual_name(row: &Row) -> LocalizedText {
    match row.id {
        NEMOTRON_JA => LocalizedText::same("Nemotron 3.5"),
        PARAKEET_EN => LocalizedText::same("Parakeet v3"),
        XASR_ZH_STREAMING => text(["X-ASR（实时）", "X-ASR (live)", "X-ASR（リアルタイム）"]),
        TINYASR_EN => pack_name(row.family, &["en".to_string(), "ru".to_string()]),
        _ => LocalizedText::same(row.family),
    }
}

/// `TinyASR` packs share a family and a size, so the languages tell them apart.
fn pack_name(family: &str, languages: &[String]) -> LocalizedText {
    const NAMES: [(&str, [&str; 3]); 17] = [
        ("zh", ["中文", "Chinese", "中国語"]),
        ("en", ["英语", "English", "英語"]),
        ("ja", ["日语", "Japanese", "日本語"]),
        ("ko", ["韩语", "Korean", "韓国語"]),
        ("yue", ["粤语", "Cantonese", "広東語"]),
        ("es", ["西班牙语", "Spanish", "スペイン語"]),
        ("fr", ["法语", "French", "フランス語"]),
        ("de", ["德语", "German", "ドイツ語"]),
        ("pt", ["葡萄牙语", "Portuguese", "ポルトガル語"]),
        ("it", ["意大利语", "Italian", "イタリア語"]),
        ("ru", ["俄语", "Russian", "ロシア語"]),
        ("ar", ["阿拉伯语", "Arabic", "アラビア語"]),
        ("hi", ["印地语", "Hindi", "ヒンディー語"]),
        ("id", ["印尼语", "Indonesian", "インドネシア語"]),
        ("vi", ["越南语", "Vietnamese", "ベトナム語"]),
        ("th", ["泰语", "Thai", "タイ語"]),
        ("tr", ["土耳其语", "Turkish", "トルコ語"]),
    ];
    let name = |i: usize| {
        let list: Vec<&str> = languages.iter().filter_map(|l| NAMES.iter().find(|(c, _)| c == l)).map(|(_, n)| n[i]).collect();
        format!("{family} {}", list.join(" / ")).trim().to_string()
    };
    LocalizedText { zh: name(0), en: name(1), ja: name(2) }
}

/// Display form of a family id (`sensevoice` → `SenseVoice`); a name with capitals is kept.
fn family_name(id: &str) -> String {
    if id.chars().any(|c| c.is_uppercase()) {
        return id.to_string();
    }
    if let Some(row) = ROWS.iter().find(|r| r.family.eq_ignore_ascii_case(id)) {
        return row.family.to_string();
    }
    match id {
        "sensevoice" | "sense-voice" => "SenseVoice".into(),
        _ => {
            let mut chars = id.chars();
            chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}

impl ModelCatalogEntry {
    /// The caption languages this built-in entry serves. Only what the entry (or the catalog's
    /// own per-language lookup) names; no model is assumed to serve them all.
    pub fn served_languages(&self) -> Vec<String> {
        let carried = Carried::of(self);
        match self.kind {
            ComponentKind::LocalAsrModel => {
                if let Some(list) = carried.languages() {
                    return list;
                }
                let mut list: Vec<String> = carried.text(&["language"]).into_iter().collect();
                for code in kiku_core::LOCAL_LANGUAGES {
                    if !list.iter().any(|l| l == code)
                        && ModelCatalog::local_models_for(code).iter().any(|e| e.component_id == self.component_id)
                    {
                        list.push(code.to_string());
                    }
                }
                known_languages(&list)
            }
            ComponentKind::TranslationModel => carried.languages().unwrap_or_else(|| known_languages(&M2M100_LANGUAGES)),
            ComponentKind::TtsModel => carried.languages().unwrap_or_else(|| known_languages(&["ja", "en"])),
            _ => Vec::new(),
        }
    }

    /// The market metadata of this built-in entry. This is the one place to read metadata that
    /// other catalog entries carry themselves.
    pub fn metadata(&self) -> ModelMetadata {
        let carried = Carried::of(self);
        let languages = self.served_languages();
        let streaming = carried.get("streaming").and_then(Value::as_bool).unwrap_or_else(|| self.is_streaming());
        let family = carried.text(&["family"]).map(|f| family_name(&f));
        let size = carried.text(&["sizeLabel"]);
        let speed = carried.text(&["speed", "speedTier"]).map(|s| s.to_ascii_lowercase());
        if let Some(row) = ROWS.iter().find(|r| r.id == self.component_id) {
            return ModelMetadata {
                family: family.unwrap_or_else(|| row.family.into()),
                streaming,
                size_label: size.unwrap_or_else(|| row.size_label.into()),
                speed: speed.unwrap_or_else(|| row.speed.into()),
                recommend_for: row.recommend_for.into(),
                languages,
                tags: row.tags.iter().map(|t| t.to_string()).collect(),
                name: if self.kind == ComponentKind::LocalAsrModel && self.served_languages().len() > 1 { multilingual_name(row) } else { text(row.name) },
                help: text(row.help),
            };
        }
        // No row: `whisper-small` becomes family `Whisper`, size `small`.
        let id = self.component_id.to_ascii_lowercase();
        let mut parts = id.split(['-', '_', '.']).filter(|p| !p.is_empty());
        let head = parts.next().unwrap_or(&id);
        let family = family.unwrap_or_else(|| family_name(if id.starts_with("sense-voice") { "sensevoice" } else { head }));
        let size_label = size.unwrap_or_else(|| {
            id.split(['-', '_', '.'])
                .find(|p| ["tiny", "base", "small", "medium", "large", "turbo"].contains(p))
                .unwrap_or_default()
                .to_string()
        });
        let speed = speed.unwrap_or_else(|| {
            match self.total_bytes() {
                0..=250_000_000 => "fast",
                250_000_001..=1_000_000_000 => "medium",
                _ => "slow",
            }
            .into()
        });
        let tiny = self.is_tinyasr();
        let name = if size_label.is_empty() || tiny { family.clone() } else { format!("{family} {size_label}") };
        let recommend_for = match (self.kind, id.as_str()) {
            (ComponentKind::LocalAsrModel, _) if tiny => "light",
            (ComponentKind::LocalAsrModel, "sensevoice-small") => "standard",
            _ => "",
        };
        let help = match self.kind {
            ComponentKind::LocalAsrModel if tiny => text(LIGHT),
            ComponentKind::LocalAsrModel if streaming => text(LIVE),
            ComponentKind::LocalAsrModel if speed == "slow" => text(["更准一些，但较慢，需要较快的电脑。", "More accurate but slower; needs a faster PC.", "より正確ですが遅めです。速めの PC 向けです。"]),
            ComponentKind::LocalAsrModel if speed == "fast" => text(["运行轻快，适合大多数电脑。", "Quick and light; suits most PCs.", "軽快に動き、たいていの PC に向いています。"]),
            ComponentKind::LocalAsrModel => LocalizedText::new("在本机把语音转成字幕。", "Turns speech into captions on this PC.", "この PC で音声を字幕にします。"),
            ComponentKind::TranslationModel => LocalizedText::new("在本机翻译字幕。", "Translates captions on this PC.", "この PC で字幕を翻訳します。"),
            ComponentKind::TtsModel => LocalizedText::new("在本机把文字读成语音。", "Reads text aloud on this PC.", "この PC で文字を読み上げます。"),
            _ => LocalizedText::new("字幕功能用到的辅助模型。", "A helper model for captions.", "字幕機能を補助するモデルです。"),
        };
        let name = if tiny { pack_name(&family, &languages) } else { LocalizedText::same(&name) };
        ModelMetadata {
            family,
            streaming,
            size_label,
            speed,
            recommend_for: recommend_for.into(),
            languages,
            tags: Vec::new(),
            name,
            help,
        }
    }

    /// The engine name the model list uses: the `LocalModelType` name for recognition models.
    pub fn engine(&self) -> String {
        match (self.model_type, self.kind) {
            (Some(t), _) => engine_name(t),
            (None, ComponentKind::VadModel) => "SileroVad".into(),
            (None, ComponentKind::SpeakerModel) => "SpeakerEmbedding".into(),
            (None, ComponentKind::TranslationModel) if self.component_id == FIREFOX_TRANSLATIONS => "Firefox".into(),
            (None, ComponentKind::TranslationModel) => "M2m100".into(),
            (None, ComponentKind::TtsModel) => "Supertonic".into(),
            (None, ComponentKind::LocalAsrModel) => String::new(),
        }
    }

    /// The revision of this entry's pinned files: the pinned commit when the URL names one,
    /// else a digest of the pins. It changes whenever the pinned files change.
    pub fn revision(&self) -> String {
        let url = self.archive.as_ref().map(|a| a.url.as_str()).or_else(|| self.files.first().map(|f| f.url.as_str())).unwrap_or_default();
        if let Some(commit) = url.split("/resolve/").nth(1).and_then(|rest| rest.split('/').next())
            && commit.len() == 40
            && commit.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return commit[..12].to_ascii_lowercase();
        }
        let mut hasher = Sha256::new();
        for f in &self.files {
            hasher.update(f.name.as_bytes());
            hasher.update(f.sha256.as_bytes());
        }
        hex_lower(&hasher.finalize())[..12].to_string()
    }
}

pub(crate) fn engine_name(t: LocalModelType) -> String {
    serde_json::to_value(t).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// The recognition engine this build knows under `name`: one that a built-in model uses.
pub(crate) fn parse_engine(name: &str) -> Option<LocalModelType> {
    ModelCatalog::entries().into_iter().filter_map(|e| e.model_type).find(|t| engine_name(*t) == name)
}

/// UI string key of the help text an install status may carry (`helpKey`); empty otherwise.
pub(crate) fn help_key(status: &crate::coordinator::ModelInstallStatus) -> String {
    let carried = Carried(serde_json::to_value(status).unwrap_or(Value::Null));
    carried.text(&["helpKey"]).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_caption_model_has_its_own_name_and_every_language_is_named() {
        let mut seen = std::collections::BTreeSet::new();
        for e in ModelCatalog::entries_of(ComponentKind::LocalAsrModel) {
            assert!(seen.insert(e.metadata().name.zh), "{}", e.component_id);
        }
        for code in kiku_core::LOCAL_LANGUAGES {
            assert!(pack_name("X", &[code.to_string()]).all().iter().all(|t| t.len() > 2), "{code}");
        }
    }

    #[test]
    fn every_row_names_a_catalog_entry_and_has_all_languages() {
        for row in ROWS {
            let entry = ModelCatalog::find(row.id).expect(row.id);
            let m = entry.metadata();
            assert_eq!(m.family, row.family);
            assert!(m.name.all().iter().chain(m.help.all().iter()).all(|t| !t.is_empty()), "{}", row.id);
            assert_eq!(m.streaming, entry.is_streaming());
        }
    }

    #[test]
    fn entries_without_a_row_get_derived_metadata() {
        let entry = ModelCatalogEntry { component_id: "example-small".into(), ..ModelCatalogEntry::parakeet_ja() };
        let m = entry.metadata();
        let carried = Carried::of(&entry);
        if carried.text(&["family"]).is_none() {
            assert_eq!((m.family.as_str(), m.size_label.as_str()), ("Example", "small"));
        }
        assert!(!m.family.is_empty() && !m.name.is_empty() && !m.help.is_empty());
        assert_eq!(m.languages, ["ja"]);
        assert_eq!((family_name("tinyasr"), family_name("sensevoice"), family_name("whisper")), ("TinyASR".into(), "SenseVoice".into(), "Whisper".into()));
        assert_eq!(parse_engine(&entry.engine()), Some(LocalModelType::NemoCtc));
        assert_eq!(parse_engine("NoSuchEngine"), None);
        assert_eq!(entry.revision(), "bef18eb06680");
        assert_eq!(ModelCatalogEntry::silero_vad().revision().len(), 12);
    }

    #[test]
    fn languages_are_known_codes_and_never_assumed() {
        assert_eq!(known_languages(&["ja", "xx", " KO ", "ja", "yue", "", "zh-CN"]), ["ja", "ko", "yue"]);
        assert!(ModelCatalogEntry::silero_vad().served_languages().is_empty());
        assert!(ModelCatalogEntry::m2m100_418m().served_languages().iter().any(|l| l == "ja"));
        for e in ModelCatalog::entries_of(ComponentKind::LocalAsrModel) {
            assert!(!e.served_languages().is_empty(), "{}", e.component_id);
        }
        let carried = Carried(serde_json::json!({ "languages": ["ko", "sw", "fr"], "metadata": { "speedTier": "Fast" } }));
        assert_eq!(carried.languages().unwrap(), ["ko", "fr"]);
        assert_eq!(carried.text(&["speed", "speedTier"]).as_deref(), Some("Fast"));
    }
}
