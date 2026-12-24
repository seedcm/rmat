//! OpenAI 兼容接口（Strata 本地服务与自定义模型提供方）的流式客户端。
//!
//! 支持 `reasoning_content` 思考增量、SSE 分片与 UTF-8 跨块边界、JSON 退化响应、
//! 请求参数（temperature / top_p / top_k / max_tokens / 思考强度与预算），以及部分提供方
//! 不接受 `stream_options` 时的自动重试。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{Map, Value, json};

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

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Default)]
pub struct ChatOutcome {
    pub content: String,
    pub reasoning: String,
    pub usage: ChatUsage,
    pub finish_reason: Option<String>,
    pub elapsed_ms: u64,
    /// 模型请求调用的本地工具（OpenAI tool_calls 累积结果）。
    pub tool_calls: Vec<ChatToolCall>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointFlavor {
    /// 本地 Strata：额外支持 top_k、reasoning_effort、reasoning_budget_tokens。
    Strata,
    /// 通用 OpenAI 兼容提供方（在线或本地）：只发送通用参数。
    OpenAiCompatible,
}

/// 单次请求的参数（由配置的 `ModelParams` 按后端裁剪得到）。
#[derive(Debug, Clone, Default)]
pub struct RequestParams {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub max_tokens: Option<u32>,
    pub reasoning_effort: Option<String>,
    pub reasoning_budget_tokens: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct OpenAiEndpoint {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout_secs: u64,
    /// 展示给用户的名称，例如“本地 Strata”或提供方名称。
    pub label: String,
    pub flavor: EndpointFlavor,
    pub params: RequestParams,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiModel {
    pub id: String,
    pub context_length: Option<u64>,
}

fn build_body(
    endpoint: &OpenAiEndpoint,
    messages: Value,
    tools: Option<&[Value]>,
    include_stream_options: bool,
) -> Value {
    let mut obj = Map::new();
    obj.insert("model".into(), Value::String(endpoint.model.clone()));
    obj.insert("messages".into(), messages);
    obj.insert("stream".into(), Value::Bool(true));
    if include_stream_options {
        obj.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if let Some(tools) = tools.filter(|t| !t.is_empty()) {
        obj.insert("tools".into(), Value::Array(tools.to_vec()));
        obj.insert("tool_choice".into(), Value::String("auto".to_string()));
    }
    let p = &endpoint.params;
    // f32 直接转 JSON 会带出 0.699999988 这类二进制浮点噪声；按两位小数规整后再发送。
    if let Some(t) = p.temperature {
        let value = ((t as f64) * 100.0).round() / 100.0;
        obj.insert("temperature".into(), json!(value));
    }
    if let Some(tp) = p.top_p {
        let value = ((tp as f64) * 100.0).round() / 100.0;
        obj.insert("top_p".into(), json!(value));
    }
    if let Some(max_tokens) = p.max_tokens.filter(|v| *v > 0) {
        obj.insert("max_tokens".into(), json!(max_tokens));
    }
    if endpoint.flavor == EndpointFlavor::Strata {
        if let Some(tk) = p.top_k.filter(|v| *v > 0) {
            obj.insert("top_k".into(), json!(tk));
        }
        if let Some(effort) =
            p.reasoning_effort.as_deref().map(str::trim).filter(|e| !e.is_empty() && *e != "auto")
        {
            obj.insert("reasoning_effort".into(), Value::String(effort.to_string()));
        }
        if let Some(budget) = p.reasoning_budget_tokens.filter(|v| *v > 0) {
            obj.insert("reasoning_budget_tokens".into(), json!(budget));
        }
    }
    Value::Object(obj)
}

/// 构造 chat/completions 请求体。单独拆出便于单元测试参数裁剪逻辑。
pub fn build_request_body(
    endpoint: &OpenAiEndpoint,
    turns: &[ChatTurn],
    include_stream_options: bool,
) -> Value {
    build_body(endpoint, json!(turns), None, include_stream_options)
}

/// 构造带原始消息数组（支持 assistant tool_calls / tool 角色）与工具定义的请求体。
pub fn build_request_body_messages(
    endpoint: &OpenAiEndpoint,
    messages: &[Value],
    tools: Option<&[Value]>,
    include_stream_options: bool,
) -> Value {
    build_body(endpoint, Value::Array(messages.to_vec()), tools, include_stream_options)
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
    pub tool_calls: Vec<ChatToolCall>,
    tool_call_slots: HashMap<usize, usize>,
}

impl ChatCollector {
    fn merge_tool_calls(&mut self, value: Option<&Value>) {
        let Some(Value::Array(items)) = value else { return };
        for (pos, item) in items.iter().enumerate() {
            let idx = item.get("index").and_then(Value::as_u64).map(|v| v as usize).unwrap_or(pos);
            let slot = if let Some(&slot) = self.tool_call_slots.get(&idx) {
                slot
            } else {
                let slot = self.tool_calls.len();
                self.tool_calls.push(ChatToolCall::default());
                self.tool_call_slots.insert(idx, slot);
                slot
            };
            let call = &mut self.tool_calls[slot];
            if let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                call.id = id.to_string();
            }
            if let Some(func) = item.get("function") {
                if let Some(name) = func.get("name").and_then(Value::as_str) {
                    if call.name.is_empty() {
                        call.name = name.to_string();
                    } else if !name.is_empty() && name != call.name {
                        call.name.push_str(name);
                    }
                }
                if let Some(args) = func.get("arguments") {
                    match args {
                        Value::String(text) => call.arguments.push_str(text),
                        Value::Object(_) => call.arguments = args.to_string(),
                        _ => {}
                    }
                }
            }
        }
    }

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
                self.merge_tool_calls(delta.get("tool_calls"));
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

fn api_error_hint(status: u16, detail: &str, base_url: &str, label: &str, flavor: EndpointFlavor) -> String {
    let lower = detail.to_ascii_lowercase();
    match status {
        401 | 403 => match flavor {
            EndpointFlavor::Strata => format!(
                "{label} 拒绝了请求（HTTP {status}）：{detail}。请检查 [strata].api_key 或 STRATA_API_KEY。"
            ),
            EndpointFlavor::OpenAiCompatible => format!(
                "{label} 拒绝了请求（HTTP {status}）：{detail}。请检查提供方的 api_key / api_key_env 以及模型权限。"
            ),
        },
        402 => format!("{label} 账户余额不足或额度用尽（HTTP 402）：{detail}。可按 /usage 查看用量与余额。"),
        404 if base_url.contains("/v1") => {
            format!("{label} 接口不存在（HTTP 404）：{detail}。请确认 base_url 指向正确的 /v1 地址。")
        }
        400 | 422
            if lower.contains("insufficient") || lower.contains("balance") || lower.contains("quota") =>
        {
            format!("{label} 余额不足或额度用尽：{detail}。可按 /usage 查看用量与余额。")
        }
        400 | 422 if lower.contains("context") || lower.contains("too long") || lower.contains("exceed") => {
            format!(
                "{label} 请求超出模型上下文窗口：{detail}。可以 /new 新建会话或在 /params 调小上下文预算。"
            )
        }
        _ => format!("{label} 请求失败（HTTP {status}）：{detail}"),
    }
}

fn connect_error(e: &reqwest::Error, endpoint: &OpenAiEndpoint) -> String {
    if e.is_connect() {
        match endpoint.flavor {
            EndpointFlavor::Strata => format!(
                "无法连接本地 Strata 服务（{}）。请确认服务已启动：/strata 打开控制台后按 S，或先运行 strata launch。（{e}）",
                endpoint.base_url
            ),
            EndpointFlavor::OpenAiCompatible => format!(
                "无法连接 {}（{}）。请检查提供方地址、服务是否启动与网络；可在 /providers 查看探测状态。（{e}）",
                endpoint.label, endpoint.base_url
            ),
        }
    } else if e.is_timeout() {
        format!("{} 请求超时：{e}", endpoint.label)
    } else {
        format!("{} 请求失败：{e}", endpoint.label)
    }
}

fn build_request(
    client: &Client,
    url: &str,
    endpoint: &OpenAiEndpoint,
    body: &Value,
) -> reqwest::RequestBuilder {
    let mut req = client
        .post(url)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .timeout(Duration::from_secs(endpoint.timeout_secs.max(10)))
        .json(body);
    if !endpoint.api_key.trim().is_empty() {
        req = req.bearer_auth(endpoint.api_key.trim());
    }
    req
}

/// 向 OpenAI 兼容服务发起流式对话。`on_item` 会在每个增量/用量到达时被调用。
pub async fn stream_chat<F>(
    client: &Client,
    endpoint: &OpenAiEndpoint,
    turns: &[ChatTurn],
    mut on_item: F,
) -> Result<ChatOutcome, String>
where
    F: FnMut(ChatStreamItem),
{
    let mut body = |include_stream_options: bool| build_request_body(endpoint, turns, include_stream_options);
    stream_chat_impl(client, endpoint, &mut body, &mut on_item).await
}

/// 带工具定义的原始消息流式对话；若提供方不支持 tools 字段，HTTP 400/422 时自动去掉 tools 重试一次。
pub async fn stream_chat_messages<F>(
    client: &Client,
    endpoint: &OpenAiEndpoint,
    messages: &[Value],
    tools: Option<&[Value]>,
    mut on_item: F,
) -> Result<ChatOutcome, String>
where
    F: FnMut(ChatStreamItem),
{
    let mut active_tools = tools.filter(|t| !t.is_empty());
    loop {
        let mut body = |include_stream_options: bool| {
            build_request_body_messages(endpoint, messages, active_tools, include_stream_options)
        };
        let result = stream_chat_impl(client, endpoint, &mut body, &mut on_item).await;
        match result {
            Err(err) if active_tools.is_some() && tools_unsupported_error(&err) => {
                active_tools = None;
                continue;
            }
            other => return other,
        }
    }
}

fn tools_unsupported_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    (err.contains("HTTP 400") || err.contains("HTTP 422"))
        && (lower.contains("tool") || lower.contains("function"))
}

async fn stream_chat_impl<F, B>(
    client: &Client,
    endpoint: &OpenAiEndpoint,
    make_body: &mut B,
    on_item: &mut F,
) -> Result<ChatOutcome, String>
where
    F: FnMut(ChatStreamItem),
    B: FnMut(bool) -> Value,
{
    let started = Instant::now();
    let url = format!("{}/chat/completions", endpoint.base_url.trim_end_matches('/'));
    let mut include_stream_options = true;
    let mut retried_without_stream_options = false;
    let resp = loop {
        let body = make_body(include_stream_options);
        let resp = build_request(client, &url, endpoint, &body)
            .send()
            .await
            .map_err(|e| connect_error(&e, endpoint))?;
        let status = resp.status();
        if status.is_success() {
            break resp;
        }
        let code = status.as_u16();
        let text = resp.text().await.unwrap_or_default();
        // 部分 OpenAI 兼容服务不认识 stream_options；自动去掉后重试一次。
        let lower = text.to_ascii_lowercase();
        if include_stream_options
            && !retried_without_stream_options
            && !matches!(endpoint.flavor, EndpointFlavor::Strata)
            && (lower.contains("stream_options") || lower.contains("include_usage"))
            && matches!(code, 400 | 422)
        {
            include_stream_options = false;
            retried_without_stream_options = true;
            continue;
        }
        let detail = extract_api_error(&text);
        return Err(api_error_hint(code, &detail, &endpoint.base_url, &endpoint.label, endpoint.flavor));
    };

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
            return Err(format!("{} 返回错误：{}", endpoint.label, extract_error_value(err)));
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
                collector.merge_tool_calls(message.get("tool_calls"));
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
            tool_calls: collector.tool_calls,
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
        tool_calls: collector.tool_calls,
    })
}

/// 获取 OpenAI 兼容服务的模型列表。`label` 用于错误信息。
pub async fn list_models(
    client: &Client,
    base_url: &str,
    api_key: &str,
    label: &str,
) -> Result<Vec<OpenAiModel>, String> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let mut req = client.get(&url).timeout(Duration::from_secs(6));
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    let resp = req.send().await.map_err(|e| format!("无法获取 {label} 的模型列表：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error_hint(
            status.as_u16(),
            &extract_api_error(&text),
            base_url,
            label,
            EndpointFlavor::OpenAiCompatible,
        ));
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
    use crate::config::ModelParams;
    use crate::hardware::recommended_params;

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
        let hint = api_error_hint(
            401,
            "bad key",
            "http://127.0.0.1:18080/v1",
            "本地 Strata",
            EndpointFlavor::Strata,
        );
        assert!(hint.contains("api_key"));
        let hint = api_error_hint(
            400,
            "maximum context length exceeded",
            "http://x/v1",
            "测试模型",
            EndpointFlavor::OpenAiCompatible,
        );
        assert!(hint.contains("上下文窗口"));
        let hint = api_error_hint(
            402,
            "Insufficient Balance",
            "https://api.deepseek.com/v1",
            "DeepSeek",
            EndpointFlavor::OpenAiCompatible,
        );
        assert!(hint.contains("余额"));
        assert!(hint.contains("/usage"));
    }

    fn endpoint_with(params: &ModelParams, flavor: EndpointFlavor) -> OpenAiEndpoint {
        OpenAiEndpoint {
            base_url: "http://127.0.0.1:18080/v1".into(),
            api_key: String::new(),
            model: "qwen4-test".into(),
            timeout_secs: 30,
            label: "本地 Strata".into(),
            flavor,
            params: RequestParams {
                temperature: Some(params.temperature),
                top_p: Some(params.top_p),
                max_tokens: Some(params.max_tokens),
                top_k: (params.top_k > 0).then_some(params.top_k),
                reasoning_effort: params.effective_reasoning_effort().map(ToString::to_string),
                reasoning_budget_tokens: (params.reasoning_budget > 0).then_some(params.reasoning_budget),
            },
        }
    }

    #[test]
    fn request_body_includes_auto_tuned_params_for_strata() {
        let hw = crate::hardware::HardwareInfo {
            vram_total_mib: Some(8_188),
            ram_total_gib: 30.8,
            ..Default::default()
        };
        let mut params = recommended_params(&hw);
        params.reasoning_effort = "high".into();
        params.reasoning_budget = 4096;
        let endpoint = endpoint_with(&params, EndpointFlavor::Strata);
        let body =
            build_request_body(&endpoint, &[ChatTurn { role: "user".into(), content: "hi".into() }], true);
        assert_eq!(body["temperature"], 0.7);
        assert_eq!(body["top_p"], 0.9);
        assert_eq!(body["top_k"], 40);
        assert_eq!(body["max_tokens"], 2048);
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["reasoning_budget_tokens"], 4096);
        assert_eq!(body["stream_options"]["include_usage"], true);
    }

    #[test]
    fn request_body_strips_strata_only_fields_for_generic_providers() {
        let params = ModelParams {
            top_k: 40,
            reasoning_effort: "high".into(),
            reasoning_budget: 2048,
            ..Default::default()
        };
        let endpoint = endpoint_with(&params, EndpointFlavor::OpenAiCompatible);
        let body =
            build_request_body(&endpoint, &[ChatTurn { role: "user".into(), content: "hi".into() }], false);
        assert!(body.get("top_k").is_none());
        assert!(body.get("reasoning_effort").is_none());
        assert!(body.get("reasoning_budget_tokens").is_none());
        assert!(body.get("stream_options").is_none());
        assert_eq!(body["temperature"], 0.7);
        assert_eq!(body["max_tokens"], 2048);
    }

    #[test]
    fn collector_accumulates_streamed_tool_calls_and_request_body_includes_tools() {
        let mut c = ChatCollector::default();
        c.apply_payload(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"write_file","arguments":""}}]}}]}"#).unwrap();
        c.apply_payload(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":\"a.txt\","}}]}}]}"#).unwrap();
        c.apply_payload(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"content\":\"hi\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":5,"completion_tokens":3,"total_tokens":8}}"#).unwrap();
        assert_eq!(c.tool_calls.len(), 1);
        assert_eq!(c.tool_calls[0].id, "call_1");
        assert_eq!(c.tool_calls[0].name, "write_file");
        assert_eq!(c.tool_calls[0].arguments, r#"{"path":"a.txt","content":"hi"}"#);
        assert_eq!(c.finish_reason.as_deref(), Some("tool_calls"));

        let mut endpoint = endpoint_with(&ModelParams::default(), EndpointFlavor::OpenAiCompatible);
        endpoint.model = "demo".into();
        let messages = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "write_file", "arguments": "{}"}}]}),
            json!({"role": "tool", "tool_call_id": "call_1", "content": "ok"}),
        ];
        let tools = vec![json!({"type": "function", "function": {"name": "write_file"}})];
        let body = build_request_body_messages(&endpoint, &messages, Some(&tools), true);
        assert_eq!(body["tools"][0]["function"]["name"], "write_file");
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "call_1");
        assert_eq!(body["messages"][2]["role"], "tool");
    }
}
