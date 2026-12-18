use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum TranslateProviderConfig {
    #[serde(rename = "deeplx")]
    DeepLX { endpoint: String },
    #[serde(rename = "deepl")]
    DeepL { api_key: String, use_free_api: bool },
    #[serde(rename = "generic_api")]
    GenericApi {
        endpoint: String,
        api_key: Option<String>,
        source_lang_param: String,
        target_lang_param: String,
        text_param: String,
        result_path: String,
    },
    /// A model on an AI service. Either the service itself (`endpoint` and
    /// `api_key`, as earlier versions stored it) or one of the app's shared
    /// model connections (`connection_id`, #156), which the app resolves to
    /// a service before translating.
    #[serde(rename = "llm")]
    LLM {
        #[serde(default)]
        endpoint: String,
        #[serde(default)]
        api_key: String,
        model: String,
        #[serde(default)]
        mode: LLMMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        connection_id: Option<String>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LLMMode {
    #[default]
    Completions,
    Responses,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
pub struct TranslateResult {
    pub translated: String,
    pub segments: Vec<BilingualSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
pub struct BilingualSegment {
    pub source: String,
    pub target: String,
}
