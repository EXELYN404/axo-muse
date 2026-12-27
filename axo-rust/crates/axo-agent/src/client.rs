//! Streaming chat completions against an OpenAI-compatible provider.

use anyhow::{bail, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CompletionStats {
    pub input_tokens: i64,
    pub output_tokens: i64,
}

pub struct CompletionRequest<'a> {
    pub base_url: &'a str,
    pub api_key: Option<&'a str>,
    pub model: &'a str,
    pub messages: &'a [ChatMessage],
    pub temperature: f32,
    pub max_tokens: Option<i64>,
}

pub fn estimate_tokens(text: &str) -> i64 {
    ((text.chars().count() as f64) / 4.0).ceil() as i64
}

/// Streams tokens to `on_delta`. Returns usage when the provider reports it and
/// an estimate otherwise. Any non-success response is an error; the caller tries
/// the next model instead of inventing an answer.
pub async fn stream_completion<F: FnMut(&str)>(
    client: &reqwest::Client,
    request: CompletionRequest<'_>,
    mut on_delta: F,
) -> Result<CompletionStats> {
    let mut body = serde_json::json!({
        "model": request.model,
        "messages": request.messages,
        "stream": true,
        "temperature": request.temperature,
    });
    if let Some(max_tokens) = request.max_tokens {
        body["max_tokens"] = serde_json::json!(max_tokens);
    }

    let mut builder = client.post(request.base_url).json(&body);
    if let Some(key) = request.api_key {
        builder = builder.bearer_auth(key);
    }
    let response = builder.send().await?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let snippet: String = text.chars().take(400).collect();
        bail!("provider returned {status}: {snippet}");
    }

    let mut stats = CompletionStats::default();
    let mut buffer = String::new();
    let mut stream = response.bytes_stream();
    let mut produced = String::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        buffer = buffer.replace("\r\n", "\n");
        while let Some(boundary) = buffer.find("\n\n") {
            let block = buffer[..boundary].to_string();
            buffer = buffer[boundary + 2..].to_string();
            process_block(&block, &mut on_delta, &mut produced, &mut stats)?;
        }
    }
    if !buffer.trim().is_empty() {
        process_block(&buffer, &mut on_delta, &mut produced, &mut stats)?;
    }

    if stats.input_tokens == 0 {
        stats.input_tokens = request
            .messages
            .iter()
            .map(|message| estimate_tokens(&message.content))
            .sum();
    }
    if stats.output_tokens == 0 {
        stats.output_tokens = estimate_tokens(&produced);
    }
    Ok(stats)
}

fn process_block<F: FnMut(&str)>(
    block: &str,
    on_delta: &mut F,
    produced: &mut String,
    stats: &mut CompletionStats,
) -> Result<()> {
    for line in block.lines() {
        let line = line.trim_start();
        let Some(payload) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = payload.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
            continue;
        };
        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            stats.input_tokens = usage["prompt_tokens"].as_i64().unwrap_or(stats.input_tokens);
            stats.output_tokens = usage["completion_tokens"]
                .as_i64()
                .unwrap_or(stats.output_tokens);
        }
        let choice = &value["choices"][0];
        let text = choice["delta"]["content"]
            .as_str()
            .or_else(|| choice["message"]["content"].as_str())
            .or_else(|| choice["text"].as_str());
        if let Some(text) = text {
            if !text.is_empty() {
                produced.push_str(text);
                on_delta(text);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_tokens_from_characters() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcdefgh"), 2);
        assert_eq!(estimate_tokens(&"x".repeat(100)), 25);
    }

    #[test]
    fn reads_stream_blocks_without_duplicating_text() {
        let block = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let mut text = String::new();
        let mut produced = String::new();
        let mut stats = CompletionStats::default();
        process_block(block, &mut |delta| text.push_str(delta), &mut produced, &mut stats)
            .unwrap();
        assert_eq!(text, "Hello");
        assert_eq!(produced, "Hello");
    }
}
