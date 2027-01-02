use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum MtError {
    #[error("本地翻译模型未安装：{0}")]
    ModelMissing(PathBuf),
    #[error("无法加载本地翻译模型：{0}")]
    Load(String),
    #[error("本地翻译失败：{0}")]
    Translate(String),
    #[error("不支持的语言：{0}")]
    Language(String),
    #[error("这个语言对没有本机翻译模型，保留原文：{0}")]
    UnsupportedPair(String),
    #[error("Firefox 翻译只支持简体中文原文，繁体中文请改用 M2M100，保留原文：{0}")]
    TraditionalChinese(String),
    #[error("本地翻译正忙，已丢弃过期请求。")]
    Dropped,
    #[error("{0}")]
    Runtime(String),
}
