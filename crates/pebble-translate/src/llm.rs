use pebble_core::{PebbleError, Result};

use crate::deeplx::build_segments;
use crate::types::{LLMMode, TranslateResult};

#[allow(clippy::too_many_arguments)]
pub async fn translate(
    client: &reqwest::Client,
    endpoint: &str,
    api_key: &str,
    model: &str,
    mode: &LLMMode,
    text: &str,
    from: &str,
    to: &str,
) -> Result<TranslateResult> {
    let system_prompt = format!(
        "You are a professional translator. Translate the following text from {from} to {to}. \
         Output ONLY the translation, nothing else. Preserve formatting and line breaks."
    );

    let url = api_url(endpoint, mode);

    let body = match mode {
        LLMMode::Completions => serde_json::json!({
            "model": model,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": text }
            ],
            "temperature": 0.3,
        }),
        LLMMode::Responses => serde_json::json!({
            "model": model,
            "input": format!("{system_prompt}\n\n{text}"),
        }),
    };

    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&body)
        .send()
        .await
        .map_err(|e| PebbleError::Translate(format!("LLM request failed: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body_text = resp.text().await.unwrap_or_default();
        return Err(PebbleError::Translate(format!(
            "LLM error {status}: {body_text}"
        )));
    }

    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| PebbleError::Translate(format!("LLM parse failed: {e}")))?;

    let translated = match mode {
        LLMMode::Completions => json
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string(),
        LLMMode::Responses => responses_text(&json),
    };

    Ok(TranslateResult {
        segments: build_segments(text, &translated),
        translated,
    })
}

/// The API URL for an endpoint written as a base URL (`https://x`), one
/// ending in `/v1`, or the full URL of either API. A full URL is kept as
/// written, `/v1` or not (`https://gateway/api/chat/completions`), the same
/// as the assistant does with the shared connection.
pub fn api_url(endpoint: &str, mode: &LLMMode) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    let base = match trimmed
        .strip_suffix("/chat/completions")
        .or_else(|| trimmed.strip_suffix("/responses"))
    {
        Some(base) => base.to_string(),
        None if trimmed.ends_with("/v1") => trimmed.to_string(),
        None => format!("{trimmed}/v1"),
    };
    match mode {
        LLMMode::Completions => format!("{base}/chat/completions"),
        LLMMode::Responses => format!("{base}/responses"),
    }
}

/// The answer text of a Responses API reply: every `output_text` part of
/// its message items (reasoning models put a reasoning item first).
pub fn responses_text(json: &serde_json::Value) -> String {
    if let Some(text) = json.get("output_text").and_then(|t| t.as_str()) {
        return text.to_string();
    }
    json.get("output")
        .and_then(|o| o.as_array())
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("type").and_then(|t| t.as_str()) == Some("message"))
                .filter_map(|item| item.get("content").and_then(|c| c.as_array()))
                .flatten()
                .filter(|part| part.get("type").and_then(|t| t.as_str()) == Some("output_text"))
                .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
                .collect::<String>()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_accept_a_base_a_v1_base_or_the_full_url() {
        for endpoint in [
            "https://api.openai.com",
            "https://api.openai.com/",
            "https://api.openai.com/v1",
            "https://api.openai.com/v1/chat/completions",
        ] {
            assert_eq!(
                api_url(endpoint, &LLMMode::Completions),
                "https://api.openai.com/v1/chat/completions",
                "{endpoint}"
            );
        }
        assert_eq!(
            api_url("https://api.openai.com/v1/responses", &LLMMode::Responses),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            api_url("http://localhost:11434", &LLMMode::Responses),
            "http://localhost:11434/v1/responses"
        );
    }

    #[test]
    fn full_urls_without_v1_are_kept_as_written() {
        let gateway = "https://gateway.example/api/chat/completions";
        assert_eq!(api_url(gateway, &LLMMode::Completions), gateway);
        assert_eq!(
            api_url(gateway, &LLMMode::Responses),
            "https://gateway.example/api/responses"
        );
        assert_eq!(
            api_url(
                "https://gateway.example/api/responses/",
                &LLMMode::Responses
            ),
            "https://gateway.example/api/responses"
        );
        assert_eq!(
            api_url(
                "https://gateway.example/api/responses",
                &LLMMode::Completions
            ),
            "https://gateway.example/api/chat/completions"
        );
    }

    #[test]
    fn responses_text_skips_reasoning_items() {
        let reply = serde_json::json!({"output":[
            {"type":"reasoning","summary":[]},
            {"type":"message","role":"assistant","content":[
                {"type":"output_text","text":"你好"},
                {"type":"output_text","text":"，世界"}
            ]}
        ]});
        assert_eq!(responses_text(&reply), "你好，世界");
        assert_eq!(responses_text(&serde_json::json!({"output":[]})), "");
    }
}
