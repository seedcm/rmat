//! OpenAI 兼容接口（Strata 本地服务：/v1/chat/completions、/v1/models）的流式客户端。
//!
//! 支持 `reasoning_content` 思考增量、SSE 分片与 UTF-8 跨块边界，以及服务端直接返回 JSON 的退化情况。

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{Value, json};

use crate::model::ChatTurn;

#[derive(Debug, Clone, PartialEq)]
pub enum ChatStreamItem {
    Content(String),
    Reasoning(String),
    Usage { prompt_tokens: Option<u64>, completion_tokens: Option<u64>, total_tokens: Option<u64> },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

impl ChatUsage {
    pub fn merge_usage(&mut self, value: &Value) {
        if let Some(v) = value.get("prompt_tokens").and_then(Value::as_u64) {
            self.prompt_tokens = Some(v);
        }
        if let Some(v) = value.get("completion_tokens").and_then(Value::as_u64) {
            self.completion_tokens = Some(v);
        }
        if let Some(v) = value.get("total_tokens").and_then(Value::as_u64) {
            self.total_tokens = Some(v);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChatOutcome {
    pub content: String,
    pub reasoning: String,
    pub usage: ChatUsage,
    pub finish_reason: Option<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone)]
pub struct OpenAiEndpoint {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiModel {
    pub id: String,
    pub context_length: Option<u64>,
}

/// 增量 SSE 解析器：在字节层面按换行切分，避免 UTF-8 多字节字符被网络分片截断。
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            if let Some(payload) = parse_sse_line(&line) {
                out.push(payload);
            }
        }
        out
    }

    pub fn finish(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        let line = std::mem::take(&mut self.buf);
        parse_sse_line(&line)
    }
}

fn parse_sse_line(line: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end_matches(['\r', '\n']);
    if text.is_empty() || text.starts_with(':') {
        return None;
    }
    let rest = text.strip_prefix("data:")?;
    let payload = rest.trim_start();
    if payload.is_empty() { None } else { Some(payload.to_string()) }
}

/// 汇总 SSE 数据行的收集器（也用于单元测试）。
#[derive(Debug, Default)]
pub struct ChatCollector {
    pub content: String,
    pub reasoning: String,
    pub usage: ChatUsage,
    pub finish_reason: Option<String>,
    pub done: bool,
}

impl ChatCollector {
    pub fn apply_payload(&mut self, payload: &str) -> Result<Vec<ChatStreamItem>, String> {
        if payload.trim() == "[DONE]" {
            self.done = true;
            return Ok(Vec::new());
        }
        let value: Value = serde_json::from_str(payload).map_err(|e| format!("解析流式响应失败：{e}"))?;
        if let Some(err) = value.get("error") {
            return Err(extract_error_value(err));
        }
        let mut items = Vec::new();
        if let Some(usage) = value.get("usage").filter(|u| u.is_object()) {
            let before = self.usage.clone();
            self.usage.merge_usage(usage);
            if self.usage != before {
                items.push(ChatStreamItem::Usage {
                    prompt_tokens: self.usage.prompt_tokens,
                    completion_tokens: self.usage.completion_tokens,
                    total_tokens: self.usage.total_tokens,
                });
            }
        }
        if let Some(choice) = value.get("choices").and_then(Value::as_array).and_then(|a| a.first()) {
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(reason.to_string());
            }
            if let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) {
                let reasoning =
                    extract_delta_text(delta.get("reasoning_content").or_else(|| delta.get("reasoning")));
                if !reasoning.is_empty() {
                    self.reasoning.push_str(&reasoning);
                    items.push(ChatStreamItem::Reasoning(reasoning));
                }
                let content = extract_delta_text(delta.get("content"));
                if !content.is_empty() {
                    self.content.push_str(&content);
                    items.push(ChatStreamItem::Content(content));
                }
            }
        }
        Ok(items)
    }
}

fn extract_delta_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for p in parts {
                if let Some(s) = p.as_str() {
                    out.push_str(s);
                } else if let Some(s) = p.get("text").and_then(Value::as_str) {
                    out.push_str(s);
                }
            }
            out
        }
        _ => String::new(),
    }
}

pub fn extract_error_value(err: &Value) -> String {
    if let Some(s) = err.as_str() {
        return s.to_string();
    }
    if let Some(msg) = err.get("message").and_then(Value::as_str) {
        return msg.to_string();
    }
    err.to_string()
}

/// 从错误响应体提取可读信息。
pub fn extract_api_error(body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(err) = v.get("error") {
            return extract_error_value(err);
        }
        if let Some(msg) = v.get("message").and_then(Value::as_str) {
            return msg.to_string();
        }
        if let Some(msg) = v.get("detail").and_then(Value::as_str) {
            return msg.to_string();
        }
    }
    trimmed.chars().take(240).collect()
}

fn api_error_hint(status: u16, detail: &str, base_url: &str) -> String {
    let lower = detail.to_ascii_lowercase();
    match status {
        401 | 403 => format!(
            "Strata 拒绝了请求（HTTP {status}）：{detail}。请检查 [strata].api_key 或 STRATA_API_KEY。"
        ),
        404 if base_url.contains("/v1") => {
            format!("接口不存在（HTTP 404）：{detail}。请确认 [strata].base_url 指向 Strata 的 /v1 地址。")
        }
        400 | 422 if lower.contains("context") || lower.contains("too long") || lower.contains("exceed") => {
            format!("请求超出模型上下文窗口：{detail}。可以 /new 新建会话或缩短输入。")
        }
        _ => format!("本地 Strata 请求失败（HTTP {status}）：{detail}"),
    }
}

/// 向本地 Strata 发起流式对话。`on_item` 会在每个增量/用量到达时被调用。
pub async fn stream_chat<F>(
    client: &Client,
    endpoint: &OpenAiEndpoint,
    turns: &[ChatTurn],
    mut on_item: F,
) -> Result<ChatOutcome, String>
where
    F: FnMut(ChatStreamItem),
{
    let started = Instant::now();
    let url = format!("{}/chat/completions", endpoint.base_url.trim_end_matches('/'));
    let body = json!({
        "model": endpoint.model,
        "messages": turns,
        "stream": true,
        "stream_options": { "include_usage": true }
    });
    let mut req = client
        .post(&url)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .timeout(Duration::from_secs(endpoint.timeout_secs.max(10)))
        .json(&body);
    if !endpoint.api_key.trim().is_empty() {
        req = req.bearer_auth(endpoint.api_key.trim());
    }
    let resp = req.send().await.map_err(|e| {
        if e.is_connect() {
            format!(
                "无法连接本地 Strata 服务（{}）。请确认服务已启动：/strata 打开控制台后按 S，或先运行 `strata launch`。（{e}）",
                endpoint.base_url
            )
        } else if e.is_timeout() {
            format!("本地 Strata 请求超时：{e}")
        } else {
            format!("本地 Strata 请求失败：{e}")
        }
    })?;

    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        let detail = extract_api_error(&text);
        return Err(api_error_hint(status.as_u16(), &detail, &endpoint.base_url));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut collector = ChatCollector::default();

    if content_type.contains("application/json") {
        let text = resp.text().await.map_err(|e| format!("读取响应失败：{e}"))?;
        let value: Value = serde_json::from_str(&text).map_err(|e| format!("解析响应失败：{e}"))?;
        if let Some(err) = value.get("error") {
            return Err(format!("本地 Strata 返回错误：{}", extract_error_value(err)));
        }
        if let Some(choice) = value.get("choices").and_then(Value::as_array).and_then(|a| a.first()) {
            if let Some(message) = choice.get("message") {
                let reasoning =
                    extract_delta_text(message.get("reasoning_content").or_else(|| message.get("reasoning")));
                if !reasoning.is_empty() {
                    collector.reasoning.push_str(&reasoning);
                    on_item(ChatStreamItem::Reasoning(reasoning));
                }
                let content = extract_delta_text(message.get("content"));
                if !content.is_empty() {
                    collector.content.push_str(&content);
                    on_item(ChatStreamItem::Content(content));
                }
            }
            collector.finish_reason =
                choice.get("finish_reason").and_then(Value::as_str).map(ToString::to_string);
        }
        if let Some(usage) = value.get("usage").filter(|u| u.is_object()) {
            collector.usage.merge_usage(usage);
            on_item(ChatStreamItem::Usage {
                prompt_tokens: collector.usage.prompt_tokens,
                completion_tokens: collector.usage.completion_tokens,
                total_tokens: collector.usage.total_tokens,
            });
        }
        return Ok(ChatOutcome {
            content: collector.content,
            reasoning: collector.reasoning,
            usage: collector.usage,
            finish_reason: collector.finish_reason,
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    }

    let mut parser = SseParser::new();
    let mut stream = resp.bytes_stream();
    let mut finished = false;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("读取流式响应失败：{e}"))?;
        for payload in parser.push(&chunk) {
            for item in collector.apply_payload(&payload)? {
                on_item(item);
            }
            if collector.done {
                finished = true;
                break;
            }
        }
        if finished {
            break;
        }
    }
    if !finished && let Some(payload) = parser.finish() {
        for item in collector.apply_payload(&payload)? {
            on_item(item);
        }
    }

    Ok(ChatOutcome {
        content: collector.content,
        reasoning: collector.reasoning,
        usage: collector.usage,
        finish_reason: collector.finish_reason,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// 获取 OpenAI 兼容服务的模型列表。
pub async fn list_models(client: &Client, base_url: &str, api_key: &str) -> Result<Vec<OpenAiModel>, String> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let mut req = client.get(&url).timeout(Duration::from_secs(6));
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    let resp = req.send().await.map_err(|e| format!("无法获取模型列表：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error_hint(status.as_u16(), &extract_api_error(&text), base_url));
    }
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("解析模型列表失败：{e}"))?;
    let mut models = Vec::new();
    if let Some(arr) = value.get("data").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                let context_length = item
                    .get("context_length")
                    .or_else(|| item.get("max_model_len"))
                    .or_else(|| item.get("max_context_length"))
                    .and_then(Value::as_u64);
                models.push(OpenAiModel { id: id.to_string(), context_length });
            }
        }
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_parser_handles_fragmented_utf8_and_done() {
        let mut parser = SseParser::new();
        let bytes = "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\ndata: [DONE]\n".as_bytes();
        // 故意在“你”的 UTF-8 字节中间切开
        let split = "data: {\"choices\":[{\"delta\":{\"content\":\"".len() + 1;
        let mut out = parser.push(&bytes[..split]);
        out.extend(parser.push(&bytes[split..]));
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], "[DONE]");
        let mut collector = ChatCollector::default();
        let items = collector.apply_payload(&out[0]).unwrap();
        assert_eq!(items, vec![ChatStreamItem::Content("你好".to_string())]);
        assert!(collector.apply_payload(&out[1]).unwrap().is_empty());
        assert!(collector.done);
        assert_eq!(collector.content, "你好");
    }

    #[test]
    fn collector_extracts_reasoning_content_usage_and_finish() {
        let mut c = ChatCollector::default();
        let p1 = r#"{"choices":[{"delta":{"reasoning_content":"think "},"finish_reason":null}]}"#;
        let p2 =
            r#"{"choices":[{"delta":{"reasoning_content":"more","content":"Hello"},"finish_reason":null}]}"#;
        let p3 = r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":24,"completion_tokens":13,"total_tokens":37}}"#;
        let i1 = c.apply_payload(p1).unwrap();
        assert_eq!(i1, vec![ChatStreamItem::Reasoning("think ".into())]);
        let i2 = c.apply_payload(p2).unwrap();
        assert_eq!(
            i2,
            vec![ChatStreamItem::Reasoning("more".into()), ChatStreamItem::Content("Hello".into())]
        );
        let i3 = c.apply_payload(p3).unwrap();
        assert!(matches!(i3.as_slice(), [ChatStreamItem::Usage { total_tokens: Some(37), .. }]));
        assert_eq!(c.finish_reason.as_deref(), Some("stop"));
        assert_eq!(c.reasoning, "think more");
        assert_eq!(c.content, "Hello");
        assert_eq!(c.usage.completion_tokens, Some(13));
    }

    #[test]
    fn collector_surfaces_error_and_bad_json() {
        let mut c = ChatCollector::default();
        let err = c.apply_payload(r#"{"error":{"message":"context exceeded"}}"#).unwrap_err();
        assert!(err.contains("context exceeded"));
        assert!(c.apply_payload("{not json").unwrap_err().contains("解析"));
    }

    #[test]
    fn api_error_extraction_and_hints() {
        assert_eq!(extract_api_error(r#"{"error":{"message":"bad key"}}"#), "bad key");
        let hint = api_error_hint(401, "bad key", "http://127.0.0.1:18080/v1");
        assert!(hint.contains("api_key"));
        let hint = api_error_hint(400, "maximum context length exceeded", "http://x/v1");
        assert!(hint.contains("上下文窗口"));
    }
}
