/** Always-loaded names so market search finds a language by its native name
 *  and by its name in every interface language, even before a locale pack loads. */

export const UI_LANGUAGE_IDS = [
  "zh-CN",
  "en-US",
  "ja-JP",
  "ko-KR",
  "es-ES",
  "fr-FR",
  "de-DE",
  "pt-BR",
  "it-IT",
  "ru-RU",
  "hi-IN",
  "id-ID",
  "vi-VN",
  "th-TH",
  "tr-TR",
] as const;

export type UiLang = (typeof UI_LANGUAGE_IDS)[number];

/** Native labels for Settings → interface language. */
export const UI_LANGUAGE_NATIVE: Record<UiLang, string> = {
  "zh-CN": "简体中文",
  "en-US": "English",
  "ja-JP": "日本語",
  "ko-KR": "한국어",
  "es-ES": "Español",
  "fr-FR": "Français",
  "de-DE": "Deutsch",
  "pt-BR": "Português",
  "it-IT": "Italiano",
  "ru-RU": "Русский",
  "hi-IN": "हिन्दी",
  "id-ID": "Bahasa Indonesia",
  "vi-VN": "Tiếng Việt",
  "th-TH": "ไทย",
  "tr-TR": "Türkçe",
};

/** Short translation-target codes for each interface language. */
export const UI_TARGET: Record<UiLang, string> = {
  "zh-CN": "zh",
  "en-US": "en",
  "ja-JP": "ja",
  "ko-KR": "ko",
  "es-ES": "es",
  "fr-FR": "fr",
  "de-DE": "de",
  "pt-BR": "pt",
  "it-IT": "it",
  "ru-RU": "ru",
  "hi-IN": "hi",
  "id-ID": "id",
  "vi-VN": "vi",
  "th-TH": "th",
  "tr-TR": "tr",
};

export function isUiLang(value: string | undefined | null): value is UiLang {
  return !!value && (UI_LANGUAGE_IDS as readonly string[]).includes(value);
}

export function normalizeUiLang(value: string | undefined | null): UiLang {
  return isUiLang(value) ? value : "zh-CN";
}

/** Native name, English name, Chinese name, Japanese name, and common aliases. */
export const LANG_SEARCH: Record<string, string[]> = {
  auto: ["Auto", "自动", "自動", "자동", "Automático", "Automatique", "Automatisch", "Automatico", "Авто", "स्वतः", "Otomatis", "Tự động", "อัตโนมัติ", "Otomatik"],
  und: ["Undetermined", "未判定", "미판정", "Sin determinar", "Non déterminé", "Unbestimmt", "Indeterminado", "Non determinato", "Не определено", "अनिर्धारित", "Tidak diketahui", "Chưa xác định", "ยังไม่ทราบ", "Belirsiz"],
  zh: ["中文", "简体中文", "Chinese", "中国語", "汉语", "普通话", "国语", "Mandarin", "중국어", "Chino", "Chinois", "Chinesisch", "Chinês", "Cinese", "Китайский", "चीनी", "Tionghoa", "Tiếng Trung", "จีน", "Çince"],
  en: ["English", "英语", "英語", "英文", "영어", "Inglés", "Anglais", "Englisch", "Inggris", "Tiếng Anh", "อังกฤษ", "İngilizce", "अंग्रेज़ी", "Inglese", "Английский"],
  ja: ["日本語", "Japanese", "日语", "日文", "일본어", "Japonés", "Japonais", "Japanisch", "Japonês", "Giapponese", "Японский", "जापानी", "Jepang", "Tiếng Nhật", "ญี่ปุ่น", "Japonca"],
  ko: ["한국어", "Korean", "韩语", "韓国語", "韩文", "朝鲜语", "朝鮮語", "Coreano", "Coréen", "Koreanisch", "Coreano", "Coreano", "Корейский", "कोरियाई", "Korea", "Tiếng Hàn", "เกาหลี", "Korece"],
  yue: ["粤语", "廣東話", "Cantonese", "広東語", "广东话", "광둥어", "Cantonés", "Cantonais", "Kantonesisch", "Cantonês", "Cantonese", "Кантонский", "कैंटोनीज़", "Kanton", "Tiếng Quảng Đông", "กวางตุ้ง", "Kantonca"],
  es: ["Español", "Spanish", "西班牙语", "スペイン語", "스페인어", "Espagnol", "Spanisch", "Espanhol", "Spagnolo", "Испанский", "स्पेनी", "Spanyol", "Tiếng Tây Ban Nha", "สเปน", "İspanyolca"],
  fr: ["Français", "French", "法语", "フランス語", "프랑스어", "Francés", "Französisch", "Francês", "Francese", "Французский", "फ़्रेंच", "Prancis", "Tiếng Pháp", "ฝรั่งเศส", "Fransızca"],
  de: ["Deutsch", "German", "德语", "ドイツ語", "독일어", "Alemán", "Allemand", "Alemão", "Tedesco", "Немецкий", "जर्मन", "Jerman", "Tiếng Đức", "เยอรมัน", "Almanca"],
  pt: ["Português", "Portuguese", "葡萄牙语", "ポルトガル語", "포르투갈어", "Portugués", "Portugais", "Portugiesisch", "Portoghese", "Португальский", "पुर्तगाली", "Portugis", "Tiếng Bồ Đào Nha", "โปรตุเกส", "Portekizce"],
  it: ["Italiano", "Italian", "意大利语", "イタリア語", "이탈리아어", "Italiano", "Italien", "Italienisch", "Italiano", "Итальянский", "इतालवी", "Italia", "Tiếng Ý", "อิตาลี", "İtalyanca"],
  ru: ["Русский", "Russian", "俄语", "ロシア語", "러시아어", "Ruso", "Russe", "Russisch", "Russo", "Russo", "रूसी", "Rusia", "Tiếng Nga", "รัสเซีย", "Rusça"],
  ar: ["العربية", "Arabic", "阿拉伯语", "アラビア語", "아랍어", "Árabe", "Arabe", "Arabisch", "Árabe", "Arabo", "Арабский", "अरबी", "Arab", "Tiếng Ả Rập", "อาหรับ", "Arapça"],
  hi: ["हिन्दी", "Hindi", "印地语", "ヒンディー語", "힌디어", "Hindi", "Hindi", "Hindi", "Híndi", "Hindi", "Хинди", "Hindi", "Tiếng Hindi", "ฮินดี", "Hintçe"],
  id: ["Bahasa Indonesia", "Indonesian", "印尼语", "インドネシア語", "인도네시아어", "Indonesio", "Indonésien", "Indonesisch", "Indonésio", "Indonesiano", "Индонезийский", "इंडोनेशियाई", "Tiếng Indonesia", "อินโดนีเซีย", "Endonezce"],
  vi: ["Tiếng Việt", "Vietnamese", "越南语", "ベトナム語", "베트남어", "Vietnamita", "Vietnamien", "Vietnamesisch", "Vietnamita", "Vietnamita", "Вьетнамский", "वियतनामी", "Vietnam", "เวียดนาม", "Vietnamca"],
  th: ["ไทย", "Thai", "泰语", "タイ語", "태국어", "Tailandés", "Thaï", "Thailändisch", "Tailandês", "Tailandese", "Тайский", "थाई", "Thai", "Tiếng Thái", "Tayca"],
  tr: ["Türkçe", "Turkish", "土耳其语", "トルコ語", "터키어", "Turco", "Turc", "Türkisch", "Turco", "Turco", "Турецкий", "तुर्की", "Turki", "Tiếng Thổ Nhĩ Kỳ", "ตุรกี"],
};
