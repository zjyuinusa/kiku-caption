//! The multilingual catalog entries added beside the first nine: SenseVoice, Whisper in five
//! sizes and further TinyASR packs. Each lists exactly the caption languages its model card
//! names.

use super::*;

/// Catalog id of FunAudioLLM SenseVoice small (int8).
pub const SENSEVOICE_SMALL: &str = "sensevoice-small";
/// Catalog ids of the OpenAI Whisper sizes (int8); `turbo` is large-v3-turbo.
pub const WHISPER_TINY: &str = "whisper-tiny";
pub const WHISPER_BASE: &str = "whisper-base";
pub const WHISPER_SMALL: &str = "whisper-small";
pub const WHISPER_MEDIUM: &str = "whisper-medium";
pub const WHISPER_TURBO: &str = "whisper-turbo";

pub(super) fn codes(list: &[&str]) -> Vec<String> {
    list.iter().map(|c| c.to_string()).collect()
}

const SENSEVOICE_BASE: &str =
    "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07";

/// Whisper tiny to medium know 99 languages; Cantonese (`yue`) came with large-v3.
const WHISPER_LANGUAGES: &[&str] = &["zh", "en", "ja", "ko", "es", "fr", "de", "pt", "it", "ru", "ar", "hi", "id", "vi", "th", "tr"];

type Pin = (&'static str, u64);

/// `csukuangfj/sherpa-onnx-whisper-<size>` at one commit.
struct WhisperSize {
    id: &'static str,
    size: &'static str,
    name_key: &'static str,
    commit: &'static str,
    languages: &'static [&'static str],
    speed: &'static str,
    encoder: Pin,
    decoder: Pin,
    tokens: Pin,
}

const WHISPER_SIZES: [WhisperSize; 5] = [
    WhisperSize {
        id: WHISPER_TINY,
        size: "tiny",
        name_key: "Models.WhisperTiny",
        commit: "65176e2deb88badc814a94058666cadccc29b61c",
        languages: WHISPER_LANGUAGES,
        speed: "fast",
        encoder: ("d24fb083ae3b1041fc24e97971d60e280c9342201fbb67b0ab428a8b4a51a434", 12_937_772),
        decoder: ("d2fece8dd42771f1df975c6c0445770d0c292bf7547c2cae04a6c0cc57540925", 89_855_401),
        tokens: ("b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126", 816_730),
    },
    WhisperSize {
        id: WHISPER_BASE,
        size: "base",
        name_key: "Models.WhisperBase",
        commit: "bb53ee204431c90d314c1cc08d28d23e5b7927cc",
        languages: WHISPER_LANGUAGES,
        speed: "medium",
        encoder: ("0b8fb1304b6109976038efff5ace81720e00386f3ff6b54ee8c75291ca0a1e11", 29_120_534),
        decoder: ("9759d217388a01b3a4c7c15533201067b48ae819c4daafc8624e64b9409dc02d", 130_672_026),
        tokens: ("b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126", 816_730),
    },
    WhisperSize {
        id: WHISPER_SMALL,
        size: "small",
        name_key: "Models.WhisperSmall",
        commit: "8f3c18b358db4d1f2fc1eae49d75cd20989e4309",
        languages: WHISPER_LANGUAGES,
        speed: "slow",
        encoder: ("4cbe7b22fa9026b843b60a68640c747de05bafb1a11b57edc0e66c232d9f33a9", 112_442_483),
        decoder: ("acad50b5c782696e91b55914cc5ab4f756f1532f76e22aa6fc615f39fb69a8ee", 262_226_114),
        tokens: ("b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126", 816_730),
    },
    WhisperSize {
        id: WHISPER_MEDIUM,
        size: "medium",
        name_key: "Models.WhisperMedium",
        commit: "8c31d28503847560985df21f90e14f0c736e075e",
        languages: WHISPER_LANGUAGES,
        speed: "slow",
        encoder: ("1c54582b4d829de0089f6cb63bbbdb3bf7555398bacaf855fbecf1a84dfd193e", 374_196_283),
        decoder: ("595d00a338a365a7bfa0ca7f296cabc639583bef770ab6130df90f49a6412747", 571_059_257),
        tokens: ("b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126", 816_730),
    },
    WhisperSize {
        id: WHISPER_TURBO,
        size: "turbo",
        name_key: "Models.WhisperTurbo",
        commit: "2ca6ff69fc878651b770880507669577ac41c2ff",
        languages: &kiku_core::LOCAL_LANGUAGES,
        speed: "slow",
        encoder: ("b02dcdf54f348741e93fe732b67d933c8dcb6735655f710640143081db38878b", 674_716_297),
        decoder: ("20accd02388482eb3a46bd615631adfdc85e1eb2c7db9ea3f02a40ffe6b81547", 361_080_764),
        tokens: ("b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126", 816_730),
    },
];

/// One `<pack>.tzf.gz` of TelegramMessenger/TinyASR, with the caption languages it serves.
struct TinyAsrPack {
    pack: &'static str,
    name_key: &'static str,
    languages: &'static [&'static str],
    download: Pin,
    unpacked: Pin,
}

const TINYASR_PACKS: [TinyAsrPack; 10] = [
    TinyAsrPack {
        pack: "ko",
        name_key: "Models.TinyAsrKo",
        languages: &["ko"],
        download: ("90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0", 37_771_646),
        unpacked: ("e35c44fd5da9f41daed7a7a2f18ef5cf3c00946a828de698258a28dce367dc4b", 42_241_406),
    },
    TinyAsrPack {
        pack: "yue",
        name_key: "Models.TinyAsrYue",
        languages: &["yue"],
        download: ("8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e", 39_728_127),
        unpacked: ("a1976fee77ded43003a17bfd6c77645b264c79b3d09543e2bb07d26fa648132c", 44_359_429),
    },
    TinyAsrPack {
        pack: "en-es-it-pt",
        name_key: "Models.TinyAsrEnEsItPt",
        languages: &["en", "es", "pt", "it"],
        download: ("7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20", 32_201_841),
        unpacked: ("93d31b5893148bc52012611ad0075fd84d1b51eee5b32bac8fca39fa1c8afdf3", 36_923_569),
    },
    TinyAsrPack {
        pack: "fr-de",
        name_key: "Models.TinyAsrFrDe",
        languages: &["fr", "de"],
        download: ("bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226", 32_274_593),
        unpacked: ("18d414e8063fc51930fde88790432d1072043f8a23962c494371471d3cdbb4dc", 37_013_290),
    },
    TinyAsrPack {
        pack: "ar",
        name_key: "Models.TinyAsrAr",
        languages: &["ar"],
        download: ("ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3", 31_288_180),
        unpacked: ("9d7104277ee5cb5e6e2b66ad135ea1eea841ea43b1eb4108227e1ad47bcfaf41", 47_732_701),
    },
    TinyAsrPack {
        pack: "hi-mr-ur",
        name_key: "Models.TinyAsrHi",
        languages: &["hi"],
        download: ("e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed", 31_845_582),
        unpacked: ("8b936c34c4aa1857425c016e5e304db87419129d3509835fd539ade5ddd4a133", 42_916_681),
    },
    TinyAsrPack {
        pack: "id-ms",
        name_key: "Models.TinyAsrId",
        languages: &["id"],
        download: ("5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac", 31_307_736),
        unpacked: ("6cf71c6dff66da4e56b82cba4aa1b2042674cd3da3ba599e84e9fdf9b3533b3b", 37_020_915),
    },
    TinyAsrPack {
        pack: "vi",
        name_key: "Models.TinyAsrVi",
        languages: &["vi"],
        download: ("57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe", 36_794_068),
        unpacked: ("6c4f2ad58ad6444bae8c636c98d0ed6ef8305f266bac5769d948dcb366ade31f", 41_179_177),
    },
    TinyAsrPack {
        pack: "th-lo",
        name_key: "Models.TinyAsrTh",
        languages: &["th"],
        download: ("0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8", 36_804_870),
        unpacked: ("2d80ed75a6ac3e7e7bf7a584f8ec3c879e82f100e5d0a5559147623e1764a42e", 41_183_271),
    },
    TinyAsrPack {
        pack: "tr-az",
        name_key: "Models.TinyAsrTr",
        languages: &["tr"],
        download: ("8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78", 31_313_496),
        unpacked: ("7026d94521e77c9a85daa14a24a5b255cb27fce9455de2bb4d1c92a3ff2cd3e6", 37_020_527),
    },
];

struct Added {
    id: String,
    name_key: &'static str,
    install_dir: String,
    model_type: LocalModelType,
    languages: &'static [&'static str],
    family: &'static str,
    size_label: &'static str,
    speed: &'static str,
    files: Vec<ComponentFile>,
}

impl From<Added> for ModelCatalogEntry {
    fn from(a: Added) -> Self {
        ModelCatalogEntry {
            component_id: a.id,
            kind: ComponentKind::LocalAsrModel,
            name_key: a.name_key.into(),
            install_dir: a.install_dir,
            model_type: Some(a.model_type),
            // The single-language field of the older entries; `languages` is what counts.
            language: match a.languages {
                [only] => Some(only.to_string()),
                _ => None,
            },
            languages: codes(a.languages),
            family: a.family.into(),
            streaming: a.model_type.is_streaming(),
            size_label: a.size_label.into(),
            speed: a.speed.into(),
            files: a.files,
            archive: None,
        }
    }
}

impl ModelCatalogEntry {
    pub fn sensevoice_small() -> Self {
        let file = |name: &str, sha256: &str, size: u64| ComponentFile::new(name, format!("{SENSEVOICE_BASE}/{name}"), sha256, size);
        Added {
            id: SENSEVOICE_SMALL.into(),
            name_key: "Models.SenseVoiceSmall",
            install_dir: "sensevoice-small-int8".into(),
            model_type: LocalModelType::SenseVoice,
            languages: &["zh", "en", "ja", "ko", "yue"],
            family: "sensevoice",
            size_label: "small",
            speed: "fast",
            files: vec![
                file("model.int8.onnx", "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51", 239_233_841),
                file("tokens.txt", "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc", 315_894),
            ],
        }
        .into()
    }

    /// Whether this recognition model serves `language`.
    pub fn serves(&self, language: &str) -> bool {
        self.kind == ComponentKind::LocalAsrModel && kiku_core::local_language(language).is_some_and(|l| self.languages.iter().any(|c| c == l))
    }

    /// UI string key of the one-line help text.
    pub fn help_key(&self) -> String {
        if self.name_key.is_empty() { String::new() } else { format!("{}.Help", self.name_key) }
    }

    /// Order among the models of one language: the models that were that language's own come
    /// first, then offline, streaming, TinyASR and Whisper.
    pub(super) fn preference(&self, language: &str) -> (bool, u8) {
        let legacy = [PARAKEET_JA, NEMOTRON_JA, TINYASR_JA, PARAKEET_EN, NEMOTRON_EN, TINYASR_EN, XASR_ZH, XASR_ZH_STREAMING, TINYASR_ZH];
        let own = self.language.as_deref() == Some(language) && legacy.contains(&self.component_id.as_str());
        let rank = match (self.model_type, self.component_id.as_str()) {
            (_, WHISPER_SMALL) => 3,
            (_, WHISPER_BASE) => 4,
            (_, WHISPER_TURBO) => 5,
            (_, WHISPER_TINY) => 6,
            (Some(LocalModelType::Whisper), _) => 7,
            _ if self.is_streaming() => 1,
            _ if self.is_tinyasr() => 2,
            _ => 0,
        };
        (!own, rank)
    }
}

impl WhisperSize {
    fn entry(&self) -> ModelCatalogEntry {
        let size = self.size;
        // The repository prefixes every file with the size; the loader expects plain names.
        let file = |name: &str, (sha256, bytes): Pin| {
            ComponentFile::new(name, format!("https://huggingface.co/csukuangfj/sherpa-onnx-whisper-{size}/resolve/{}/{size}-{name}", self.commit), sha256, bytes)
        };
        Added {
            id: self.id.into(),
            name_key: self.name_key,
            install_dir: format!("whisper-{size}-int8"),
            model_type: LocalModelType::Whisper,
            languages: self.languages,
            family: "whisper",
            size_label: size,
            speed: self.speed,
            files: vec![file("encoder.int8.onnx", self.encoder), file("decoder.int8.onnx", self.decoder), file("tokens.txt", self.tokens)],
        }
        .into()
    }
}

impl TinyAsrPack {
    fn entry(&self) -> ModelCatalogEntry {
        let id = format!("tinyasr-{}", self.pack);
        let name = format!("{}.tzf", self.pack);
        Added {
            install_dir: id.clone(),
            id,
            name_key: self.name_key,
            model_type: LocalModelType::TinyAsrOffline,
            languages: self.languages,
            family: "tinyasr",
            size_label: "tiny",
            speed: "fast",
            files: vec![
                ComponentFile::new_gzipped(&name, format!("{TINYASR_BASE}/{name}.gz"), self.download.0, self.download.1, self.unpacked.0, self.unpacked.1),
                ModelCatalogEntry::tinyasr_vad_file(),
            ],
        }
        .into()
    }
}

pub(super) fn added_entries() -> Vec<ModelCatalogEntry> {
    let mut out = vec![ModelCatalogEntry::sensevoice_small()];
    out.extend(WHISPER_SIZES.iter().map(WhisperSize::entry));
    out.extend(TINYASR_PACKS.iter().map(TinyAsrPack::entry));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn langs(id: &str) -> String {
        ModelCatalog::find(id).unwrap().languages.join(" ")
    }

    #[test]
    fn every_model_lists_the_languages_of_its_model_card() {
        assert_eq!(langs(PARAKEET_JA), "ja");
        assert_eq!(langs(PARAKEET_EN), "en es fr de pt it ru");
        assert_eq!(langs(NEMOTRON_JA), "zh en ja ko es fr de pt it ru ar hi vi tr");
        assert_eq!(langs(NEMOTRON_EN), "en");
        assert_eq!(langs(XASR_ZH), "zh en");
        assert_eq!(langs(XASR_ZH_STREAMING), "zh en");
        assert_eq!(langs(SENSEVOICE_SMALL), "zh en ja ko yue");
        for id in [WHISPER_TINY, WHISPER_BASE, WHISPER_SMALL, WHISPER_MEDIUM] {
            let e = ModelCatalog::find(id).unwrap();
            assert_eq!(e.languages.len(), 16, "{id}");
            assert!(!e.serves("yue"), "{id} predates Cantonese");
        }
        assert_eq!(langs(WHISPER_TURBO), kiku_core::LOCAL_LANGUAGES.join(" "));
        for (id, want) in [
            ("tinyasr-en-ru-uk", "en ru"),
            ("tinyasr-en-es-it-pt", "en es pt it"),
            ("tinyasr-fr-de", "fr de"),
            ("tinyasr-ko", "ko"),
            ("tinyasr-yue", "yue"),
            ("tinyasr-ar", "ar"),
            ("tinyasr-hi-mr-ur", "hi"),
            ("tinyasr-id-ms", "id"),
            ("tinyasr-vi", "vi"),
            ("tinyasr-th-lo", "th"),
            ("tinyasr-tr-az", "tr"),
        ] {
            assert_eq!(langs(id), want, "{id}");
        }
        assert!(!ModelCatalogEntry::m2m100_418m().serves("en"), "translation models are not caption models");
    }

    #[test]
    fn every_entry_carries_market_metadata() {
        for e in ModelCatalog::entries() {
            let id = &e.component_id;
            assert!(!e.family.is_empty(), "{id}");
            // The Firefox bundle is several small models, so it has no single size name.
            let unnamed = matches!(e.kind, ComponentKind::VadModel | ComponentKind::SpeakerModel) || id == crate::FIREFOX_TRANSLATIONS;
            assert!(!e.size_label.is_empty() || unnamed, "{id}");
            assert!(["fast", "medium", "slow"].contains(&e.speed.as_str()), "{id}");
            assert_eq!(e.streaming, e.is_streaming(), "{id}");
            assert!(e.languages.iter().all(|l| kiku_core::LOCAL_LANGUAGES.contains(&l.as_str())), "{id}");
            if e.kind == ComponentKind::LocalAsrModel {
                assert!(!e.languages.is_empty(), "{id}");
                assert!(["parakeet", "nemotron", "x-asr", "tinyasr", "whisper", "sensevoice"].contains(&e.family.as_str()), "{id}");
            }
        }
        let json = serde_json::to_value(ModelCatalog::find(WHISPER_TURBO).unwrap()).unwrap();
        assert_eq!((json["family"].as_str(), json["sizeLabel"].as_str(), json["speed"].as_str()), (Some("whisper"), Some("turbo"), Some("slow")));
        assert_eq!(json["streaming"], false);
        assert_eq!(json["languages"].as_array().unwrap().len(), 17);
        assert_eq!(ModelCatalogEntry::m2m100_418m().family, "m2m100");
    }

    #[test]
    fn every_entry_has_ui_text_in_three_languages() {
        let strings = include_str!("../../../ui/src/strings.ts");
        for e in ModelCatalog::entries() {
            for key in [e.name_key.clone(), format!("{}.Tip", e.name_key), e.help_key()] {
                assert_eq!(strings.matches(&format!("\"{key}\":")).count(), 3, "{key}");
            }
        }
    }

    #[test]
    fn whisper_files_are_pinned_to_a_commit_and_installed_under_plain_names() {
        for size in ["tiny", "base", "small", "medium", "turbo"] {
            let e = ModelCatalog::find(&format!("whisper-{size}")).unwrap();
            assert_eq!(e.install_dir, format!("whisper-{size}-int8"));
            for f in &e.files {
                let rest = f.url.strip_prefix(&format!("https://huggingface.co/csukuangfj/sherpa-onnx-whisper-{size}/resolve/")).unwrap();
                let (commit, remote) = rest.split_once('/').unwrap();
                assert_eq!(commit.len(), 40);
                assert_eq!(remote, format!("{size}-{}", f.name));
            }
        }
    }
}
