//! 会话消息模型，以及 DSH Remote 事件到消息的转换。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::now_millis;
use crate::hardware::estimate_tokens;
use crate::util::{collapse_ws, take_chars, title_from_text, truncate_display};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    System,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::User => "你",
            Role::Assistant => "RMAT",
            Role::System => "提示",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    /// 已发起调用，尚未收到 tool/result。
    Running,
    /// 等待用户审批（运行期可推导；持久化语义保留）。
    WaitingApproval,
    /// 工具调用完成。
    Completed,
    /// 工具调用失败或被拒绝。
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ToolCallInfo {
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub is_error: bool,
    /// DSH 调用标识（tool-call block id / tool/call.callId / tool/result.toolCallId）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// 调用状态；旧缓存缺省由 is_error 推断完成/失败。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    /// 原始参数摘要（压缩空白后最多 200 字符），用于展示具体执行过程。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    /// 完整原始参数（新会话 UD 归档使用；不截断）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_args: Option<String>,
    /// 工具结果摘要（失败时为错误信息），最多保留约 500 字符。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// 完整工具结果（新会话 UD 归档使用；不截断）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct MessageStats {
    /// 输入 token 总数（含缓存读写）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tok_per_sec: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

impl MessageStats {
    pub fn total(&self) -> u64 {
        self.total_tokens.unwrap_or_else(|| {
            self.prompt_tokens.unwrap_or(0).saturating_add(self.completion_tokens.unwrap_or(0))
        })
    }
}

/// 跨消息累计的 token 用量。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenTotals {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl TokenTotals {
    pub fn from_messages(messages: &[Message]) -> Self {
        let mut totals = Self::default();
        for m in messages {
            if let Some(stats) = &m.stats {
                totals.add_stats(stats);
            }
        }
        totals
    }

    pub fn add_stats(&mut self, stats: &MessageStats) {
        self.prompt_tokens = self.prompt_tokens.saturating_add(stats.prompt_tokens.unwrap_or(0));
        self.completion_tokens = self.completion_tokens.saturating_add(stats.completion_tokens.unwrap_or(0));
        let total = stats.total();
        self.total_tokens = self.total_tokens.saturating_add(total);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(stats.cache_read_tokens.unwrap_or(0));
        self.cache_write_tokens =
            self.cache_write_tokens.saturating_add(stats.cache_write_tokens.unwrap_or(0));
    }

    pub fn add_totals(&mut self, other: &TokenTotals) {
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self.completion_tokens.saturating_add(other.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(other.cache_write_tokens);
    }

    pub fn cache_hit_rate(&self) -> Option<f64> {
        if self.prompt_tokens == 0 {
            None
        } else {
            Some(self.cache_read_tokens as f64 / self.prompt_tokens as f64)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Audio,
    File,
}

impl AttachmentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Audio => "音频",
            Self::File => "文件",
        }
    }
}

/// 随用户消息上传给模型的附件（图片/音频/文本或二进制文件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub kind: AttachmentKind,
    pub name: String,
    pub mime: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 原始字节的 base64（图片/音频/二进制文件用于 data URL / input_audio / file_data）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data_base64: String,
    /// 文本类文件的内联文本内容（超长会截断并注明）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Attachment {
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.data_base64)
    }

    pub fn summary(&self) -> String {
        format!("{} {}（{}，{} 字节）", self.kind.label(), self.name, self.mime, self.size_bytes)
    }

    /// 估算附件占用上下文的 token（用于实时上下文用量与压缩预算）。
    pub fn estimated_tokens(&self) -> usize {
        match self.kind {
            AttachmentKind::Image => 512,
            AttachmentKind::Audio => 512,
            AttachmentKind::File => {
                if let Some(text) = &self.text {
                    estimate_tokens(text)
                } else {
                    128
                }
            }
        }
    }

    /// 转换为 OpenAI Chat Completions 多模态 content part。
    /// 返回 None 表示仅作为文本元数据说明（不附加二进制）。
    pub fn content_parts(&self) -> Vec<Value> {
        let mut parts = Vec::new();
        match self.kind {
            AttachmentKind::Image => {
                if !self.data_base64.is_empty() {
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": {"url": self.data_url()}
                    }));
                } else {
                    parts.push(json!({"type": "text", "text": format!("[图片附件 {} 无数据]", self.name)}));
                }
            }
            AttachmentKind::Audio => {
                let ext = self.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
                let format = match self.mime.as_str() {
                    "audio/mpeg" | "audio/mp3" => "mp3",
                    "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
                    "audio/ogg" => "ogg",
                    "audio/flac" | "audio/x-flac" => "flac",
                    "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
                    "audio/aac" => "aac",
                    _ => match ext.as_str() {
                        "mp3" => "mp3",
                        "wav" => "wav",
                        "ogg" | "oga" => "ogg",
                        "flac" => "flac",
                        "m4a" | "mp4" => "m4a",
                        "aac" => "aac",
                        _ => "",
                    },
                };
                if matches!(format, "mp3" | "wav") && !self.data_base64.is_empty() {
                    parts.push(json!({
                        "type": "input_audio",
                        "input_audio": {"data": self.data_base64, "format": format}
                    }));
                } else if !self.data_base64.is_empty() {
                    parts.push(json!({
                        "type": "file",
                        "file": {"filename": self.name, "file_data": self.data_url()}
                    }));
                } else {
                    parts.push(json!({"type": "text", "text": format!("[音频附件 {} 无数据]", self.name)}));
                }
            }
            AttachmentKind::File => {
                if let Some(text) = &self.text {
                    parts.push(json!({
                        "type": "text",
                        "text": format!("[附件文件 {}]
                    {}", self.name, text)
                    }));
                } else if !self.data_base64.is_empty() {
                    parts.push(json!({
                        "type": "file",
                        "file": {"filename": self.name, "file_data": self.data_url()}
                    }));
                } else {
                    parts.push(json!({"type": "text", "text": format!("[文件附件 {} 无数据]", self.name)}));
                }
            }
        }
        parts
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<MessageStats>,
    #[serde(default)]
    pub created_at: i64,
    /// 需求从提交到最终完成的总耗时（毫秒；用户消息记录；进行中可为空）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_elapsed_ms: Option<u64>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            role: Role::User,
            content: content.into(),
            reasoning: None,
            tool_calls: Vec::new(),
            attachments: Vec::new(),
            pending: false,
            error: None,
            model: None,
            stats: None,
            created_at: now_millis(),
            total_elapsed_ms: None,
        }
    }

    pub fn assistant_pending(model: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            role: Role::Assistant,
            content: String::new(),
            reasoning: None,
            tool_calls: Vec::new(),
            attachments: Vec::new(),
            pending: true,
            error: None,
            model: Some(model.into()),
            stats: None,
            created_at: now_millis(),
            total_elapsed_ms: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        let mut m = Self::assistant_pending("");
        m.content = content.into();
        m.pending = false;
        if m.model.as_deref() == Some("") {
            m.model = None;
        }
        m
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            role: Role::System,
            content: content.into(),
            reasoning: None,
            tool_calls: Vec::new(),
            attachments: Vec::new(),
            pending: false,
            error: None,
            model: None,
            stats: None,
            created_at: now_millis(),
            total_elapsed_ms: None,
        }
    }

    pub fn has_visible_content(&self) -> bool {
        !self.content.trim().is_empty()
            || self.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
            || !self.tool_calls.is_empty()
            || !self.attachments.is_empty()
            || self.error.is_some()
    }
}

/// 供 OpenAI 兼容接口使用的对话轮次。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatTurn {
    pub role: String,
    pub content: String,
}

/// 把本地会话消息转换为模型请求历史（不包含系统提示、流式占位与空消息）。
pub fn history_to_turns(messages: &[Message]) -> Vec<ChatTurn> {
    let mut turns = Vec::new();
    for m in messages {
        if m.pending {
            continue;
        }
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => continue,
        };
        if m.content.trim().is_empty() {
            continue;
        }
        turns.push(ChatTurn { role: role.to_string(), content: m.content.clone() });
    }
    turns
}

/// 在 token 预算内保留最近的消息窗口（用于上下文预算与 `max_tokens` 预留）。
pub fn history_to_turns_budget(messages: &[Message], max_prompt_tokens: usize) -> Vec<ChatTurn> {
    let all = history_to_turns(messages);
    if max_prompt_tokens == 0 || all.is_empty() {
        return all;
    }
    let mut selected: Vec<ChatTurn> = Vec::new();
    let mut used = 0usize;
    for turn in all.iter().rev() {
        let cost = estimate_tokens(&turn.content) + 6;
        if !selected.is_empty() && used.saturating_add(cost) > max_prompt_tokens {
            break;
        }
        used = used.saturating_add(cost);
        selected.push(turn.clone());
        if used >= max_prompt_tokens {
            break;
        }
    }
    selected.reverse();
    selected
}

/// 从 DSH `assistant/message` 事件的 `usage` 字段构造统计信息。
/// DSH 的计数是互斥的：inputTokens 为未缓存输入，缓存读写单独计。
pub fn stats_from_dsh_usage(usage: &Value) -> Option<MessageStats> {
    if !usage.is_object() {
        return None;
    }
    let uncached = usage.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
    let output = usage.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
    let cache_read = usage.get("cacheReadTokens").and_then(Value::as_u64).unwrap_or(0);
    let cache_write = usage.get("cacheWriteTokens").and_then(Value::as_u64).unwrap_or(0);
    let prompt = uncached.saturating_add(cache_read).saturating_add(cache_write);
    let total =
        usage.get("totalTokens").and_then(Value::as_u64).unwrap_or_else(|| prompt.saturating_add(output));
    if prompt == 0 && output == 0 && total == 0 {
        return None;
    }
    Some(MessageStats {
        prompt_tokens: Some(prompt),
        completion_tokens: Some(output),
        total_tokens: Some(total),
        cache_read_tokens: Some(cache_read),
        cache_write_tokens: Some(cache_write),
        tok_per_sec: None,
        elapsed_ms: None,
    })
}

/// 单条需求的提交时间与总耗时展示信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestTiming {
    pub submitted_at: i64,
    pub elapsed_ms: Option<u64>,
    pub running: bool,
}

/// 计算某个用户需求从提交到完成的总耗时（毫秒）。
///
/// 优先级：
/// 1. 用户消息上持久化的 total_elapsed_ms；
/// 2. 单助手消息的统计耗时 stats.elapsed_ms（旧本地会话兼容）；
/// 3. 该需求后到下一个用户消息之间的助手/工具事件时间戳差（DSH 等步骤级事件兼容）。
pub fn request_total_elapsed_ms(messages: &[Message], user_index: usize) -> Option<u64> {
    let user = messages.get(user_index)?;
    if user.role != Role::User {
        return None;
    }
    if let Some(ms) = user.total_elapsed_ms {
        return Some(ms);
    }
    let end = messages[user_index + 1..]
        .iter()
        .position(|m| m.role == Role::User)
        .map(|i| user_index + 1 + i)
        .unwrap_or(messages.len());
    let segment = &messages[user_index + 1..end];
    if segment.is_empty() {
        return None;
    }
    let assistant_count = segment.iter().filter(|m| m.role == Role::Assistant).count();
    if assistant_count == 1
        && let Some(ms) = segment.iter().find_map(|m| m.stats.as_ref().and_then(|s| s.elapsed_ms))
    {
        return Some(ms);
    }
    let max_ts = segment
        .iter()
        .map(|m| {
            let mut ts = m.created_at;
            for tc in &m.tool_calls {
                if let Some(f) = tc.finished_at {
                    ts = ts.max(f);
                }
                if let Some(s) = tc.started_at {
                    ts = ts.max(s);
                }
            }
            ts
        })
        .max()
        .unwrap_or(0);
    if user.created_at > 0 && max_ts > user.created_at {
        return Some((max_ts - user.created_at) as u64);
    }
    let stats_sum: u64 = segment.iter().filter_map(|m| m.stats.as_ref().and_then(|s| s.elapsed_ms)).sum();
    (stats_sum > 0).then_some(stats_sum)
}

/// 计算需求展示用时间信息：支持进行中实时耗时（从提交时间到 now_ms）。
pub fn request_timing(
    messages: &[Message],
    user_index: usize,
    active_started_at: Option<i64>,
    active: bool,
    now_ms: i64,
) -> Option<RequestTiming> {
    let user = messages.get(user_index)?;
    if user.role != Role::User {
        return None;
    }
    let is_last_user = messages[user_index + 1..].iter().all(|m| m.role != Role::User);
    if active && is_last_user {
        let submitted_at = active_started_at.filter(|t| *t > 0).unwrap_or(user.created_at);
        let elapsed = now_ms.saturating_sub(submitted_at).max(0) as u64;
        return Some(RequestTiming { submitted_at, elapsed_ms: Some(elapsed), running: true });
    }
    let submitted_at =
        active_started_at.filter(|t| *t > 0 && user.total_elapsed_ms.is_some()).unwrap_or(user.created_at);
    Some(RequestTiming {
        submitted_at,
        elapsed_ms: request_total_elapsed_ms(messages, user_index),
        running: false,
    })
}

/// 从服务器重新载入或轮询刷新消息后，按内容/顺序把旧消息上的需求提交时间与总耗时
/// 映射回新的用户消息，避免服务端事件时间覆盖本地提交时间/已完成耗时。
pub fn carry_user_request_timing(previous: &[Message], next: &mut [Message]) {
    let prev_users: Vec<&Message> = previous.iter().filter(|m| m.role == Role::User).collect();
    if prev_users.is_empty() {
        return;
    }
    let next_users: Vec<usize> =
        next.iter().enumerate().filter(|(_, m)| m.role == Role::User).map(|(i, _)| i).collect();
    let mut used = vec![false; prev_users.len()];
    for (j, idx) in next_users.into_iter().enumerate() {
        let msg = &mut next[idx];
        let mut found: Option<usize> = None;
        if let Some(p) = prev_users.get(j)
            && p.content == msg.content
            && !used[j]
        {
            found = Some(j);
        }
        if found.is_none() {
            for (k, p) in prev_users.iter().enumerate() {
                if !used[k] && p.content == msg.content {
                    found = Some(k);
                    break;
                }
            }
        }
        if let Some(k) = found {
            used[k] = true;
            let prev = prev_users[k];
            if prev.created_at > 0 {
                msg.created_at = prev.created_at;
            }
            if msg.total_elapsed_ms.is_none() && prev.total_elapsed_ms.is_some() {
                msg.total_elapsed_ms = prev.total_elapsed_ms;
            }
        }
    }
}

/// 根据第一条用户消息生成会话标题。
pub fn title_for_messages(messages: &[Message]) -> String {
    messages
        .iter()
        .find(|m| m.role == Role::User && !m.content.trim().is_empty())
        .map(|m| title_from_text(&m.content, 46))
        .unwrap_or_else(|| "新会话".to_string())
}

/// 从 DSH `session/events` 返回的 records 中还原可读消息。
///
/// 仅呈现用户真正输入的 `user/message`（`source.kind == "user"`）、
/// 助手的文本/思考/工具调用，以及出错的 `turn/end`；系统提醒、工具原始输出等不进入正文。
pub fn messages_from_dsh_events(records: &[Value]) -> Vec<Message> {
    let mut out = Vec::new();
    let mut tool_events: HashMap<String, ToolCallInfo> = HashMap::new();
    for record in records {
        let event = record.get("event").unwrap_or(record);
        let Some(typ) = event.get("type").and_then(Value::as_str) else { continue };
        let seq = event.get("seq").and_then(Value::as_i64).unwrap_or(0);
        let time = event.get("time").and_then(Value::as_i64).unwrap_or_else(now_millis);
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        match typ {
            "user/message" => {
                let source_kind = data.pointer("/source/kind").and_then(Value::as_str).unwrap_or("user");
                if source_kind != "user" {
                    continue;
                }
                let text = extract_text_parts(data.get("content"));
                if text.trim().is_empty() {
                    continue;
                }
                let mut m = Message::user(text.trim().to_string());
                m.id = format!("dsh-{seq}");
                m.created_at = time;
                out.push(m);
            }
            "assistant/message" => {
                let message = data.get("message");
                let blocks = message
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut text = String::new();
                let mut reasoning = String::new();
                let mut tools = Vec::new();
                for block in &blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = block.get("text").and_then(Value::as_str) {
                                text.push_str(t);
                            }
                        }
                        Some("reasoning") => {
                            if let Some(t) = block.get("text").and_then(Value::as_str) {
                                reasoning.push_str(t);
                            }
                        }
                        Some("tool-call") => {
                            let name =
                                block.get("name").and_then(Value::as_str).unwrap_or("tool").to_string();
                            let summary = summarize_tool_args(block.get("arguments"));
                            let call_id = block
                                .get("id")
                                .or_else(|| block.get("callId"))
                                .and_then(Value::as_str)
                                .filter(|id| !id.trim().is_empty())
                                .map(ToString::to_string);
                            let full_args = block.get("arguments").map(|v| match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            });
                            tools.push(ToolCallInfo {
                                name,
                                summary,
                                is_error: false,
                                call_id,
                                status: Some(ToolCallStatus::Running),
                                args: tool_args_excerpt(block.get("arguments")),
                                full_args,
                                output: None,
                                full_output: None,
                                started_at: Some(time),
                                finished_at: None,
                            });
                        }
                        _ => {}
                    }
                }
                let reasoning = reasoning.trim().to_string();
                let text = text.trim().to_string();
                if text.is_empty() && reasoning.is_empty() && tools.is_empty() {
                    continue;
                }
                let mut m = Message {
                    id: format!("dsh-{seq}"),
                    role: Role::Assistant,
                    content: text,
                    reasoning: (!reasoning.is_empty()).then_some(reasoning),
                    tool_calls: tools,
                    attachments: Vec::new(),
                    pending: false,
                    error: None,
                    model: message
                        .and_then(|msg| msg.pointer("/source/model"))
                        .and_then(Value::as_str)
                        .map(ToString::to_string),
                    stats: data.get("usage").and_then(stats_from_dsh_usage),
                    created_at: time,
                    total_elapsed_ms: None,
                };
                m.created_at = time;
                out.push(m);
            }
            "tool/call" => {
                let Some(call_id) = data
                    .get("callId")
                    .or_else(|| data.get("call_id"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(ToString::to_string)
                else {
                    continue;
                };
                let name = data.get("name").and_then(Value::as_str).unwrap_or("tool").to_string();
                let summary = summarize_tool_args(data.get("arguments"));
                let args = tool_args_excerpt(data.get("arguments"));
                let full_args = data.get("arguments").map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                });
                let entry = tool_events.entry(call_id.clone()).or_insert_with(|| ToolCallInfo {
                    name: name.clone(),
                    summary: String::new(),
                    is_error: false,
                    call_id: Some(call_id.clone()),
                    status: Some(ToolCallStatus::Running),
                    args: args.clone(),
                    full_args: full_args.clone(),
                    output: None,
                    full_output: None,
                    started_at: Some(time),
                    finished_at: None,
                });
                if !name.is_empty() {
                    entry.name = name;
                }
                if entry.summary.is_empty() {
                    entry.summary = summary;
                }
                if entry.args.is_none() && args.is_some() {
                    entry.args = args;
                }
                if entry.full_args.is_none() && full_args.is_some() {
                    entry.full_args = full_args;
                }
                if entry.status.is_none() || entry.status == Some(ToolCallStatus::Running) {
                    entry.status = Some(ToolCallStatus::Running);
                }
                if entry.started_at.is_none() {
                    entry.started_at = Some(time);
                }
            }
            "tool/result" => {
                let message = data.get("message");
                let call_id = message
                    .and_then(|m| m.get("toolCallId"))
                    .or_else(|| message.and_then(|m| m.get("tool_call_id")))
                    .or_else(|| data.get("callId"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(ToString::to_string);
                let Some(call_id) = call_id else { continue };
                let is_error = message
                    .and_then(|m| m.get("isError"))
                    .or_else(|| message.and_then(|m| m.get("is_error")))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || data.get("error").is_some_and(|v| !v.is_null());
                let reason = data.pointer("/error/reason").and_then(Value::as_str).unwrap_or("");
                let content = message
                    .and_then(|m| m.get("content"))
                    .map(|v| extract_text_parts(Some(v)))
                    .unwrap_or_default();
                let merged = if reason.trim().is_empty() {
                    content.trim().to_string()
                } else if content.trim().is_empty() {
                    reason.trim().to_string()
                } else {
                    format!("{}：{}", reason.trim(), content.trim())
                };
                let output = (!merged.is_empty()).then(|| truncate_display(&collapse_ws(&merged), 500));
                let full_output = (!merged.is_empty()).then(|| merged.clone());
                let entry = tool_events.entry(call_id.clone()).or_insert_with(|| ToolCallInfo {
                    name: "工具".to_string(),
                    summary: String::new(),
                    is_error,
                    call_id: Some(call_id.clone()),
                    status: None,
                    args: None,
                    full_args: None,
                    output: None,
                    full_output: None,
                    started_at: Some(time),
                    finished_at: None,
                });
                entry.is_error = is_error;
                entry.status =
                    Some(if is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed });
                entry.output = output;
                entry.full_output = full_output;
                entry.finished_at = Some(time);
                if entry.started_at.is_none() {
                    entry.started_at = Some(time);
                }
            }
            "turn/end" => {
                let kind = data.pointer("/reason/kind").and_then(Value::as_str).unwrap_or("");
                if kind == "error" {
                    let detail = data
                        .pointer("/reason/message")
                        .and_then(Value::as_str)
                        .or_else(|| data.pointer("/reason/error").and_then(Value::as_str))
                        .unwrap_or("未知错误");
                    let mut m = Message::system(format!("DSH 回合出错：{detail}"));
                    m.created_at = time;
                    out.push(m);
                }
            }
            "session/title" => {
                // 标题由 projections / 会话列表提供，不在这里生成消息。
            }
            _ => {}
        }
    }

    // 把 tool/call 与 tool/result 事件的状态/输出合并回 assistant 消息的工具调用。
    let mut known_ids: HashSet<String> = HashSet::new();
    for msg in &mut out {
        for tc in &mut msg.tool_calls {
            let Some(cid) = tc.call_id.clone() else { continue };
            known_ids.insert(cid.clone());
            if let Some(ev) = tool_events.get(&cid) {
                if !ev.name.trim().is_empty() && ev.name != "工具" {
                    tc.name = ev.name.clone();
                }
                if tc.summary.is_empty() && !ev.summary.is_empty() {
                    tc.summary = ev.summary.clone();
                }
                if tc.args.is_none() && ev.args.is_some() {
                    tc.args = ev.args.clone();
                }
                tc.is_error |= ev.is_error;
                if ev.status.is_some() {
                    tc.status = ev.status;
                }
                if ev.output.is_some() {
                    tc.output = ev.output.clone();
                }
                if ev.started_at.is_some() {
                    tc.started_at = ev.started_at;
                }
                if ev.finished_at.is_some() {
                    tc.finished_at = ev.finished_at;
                }
            }
        }
    }
    // 某些极端事件序列可能只有 tool/call 而没有对应 assistant tool-call block：挂到最后一条助手消息上。
    let leftovers: Vec<ToolCallInfo> = tool_events
        .values()
        .filter(|t| t.call_id.as_ref().is_some_and(|id| !known_ids.contains(id)))
        .cloned()
        .collect();
    if !leftovers.is_empty()
        && let Some(last_assistant) = out.iter_mut().rev().find(|m| m.role == Role::Assistant)
    {
        last_assistant.tool_calls.extend(leftovers);
    }
    out
}

pub fn extract_text_parts(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut text = String::new();
            for part in parts {
                match part {
                    Value::String(s) => text.push_str(s),
                    Value::Object(_) => {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            text.push_str(t);
                        } else if let Some(t) = part.pointer("/source/text").and_then(Value::as_str) {
                            text.push_str(t);
                        }
                    }
                    _ => {}
                }
            }
            text
        }
        Some(Value::Object(obj)) => obj.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
        _ => String::new(),
    }
}

/// 工具调用原始参数文本（压缩空白并截断），用于在工具面板显示具体执行过程。
pub fn tool_args_excerpt(arguments: Option<&Value>) -> Option<String> {
    let parsed = match arguments {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        Some(v) => Some(v.clone()),
        None => None,
    };
    if let Some(obj) = parsed.as_ref().and_then(Value::as_object) {
        for key in ["command", "cmd", "file_path", "path", "query", "pattern", "url"] {
            if let Some(Value::String(v)) = obj.get(key) {
                let line = collapse_ws(v);
                if !line.is_empty() {
                    return Some(truncate_display(&line, 200));
                }
            }
        }
    }
    let text = match arguments {
        Some(Value::String(s)) => s.clone(),
        Some(v) => serde_json::to_string(v).unwrap_or_default(),
        None => String::new(),
    };
    let line = collapse_ws(&text);
    (!line.is_empty()).then(|| truncate_display(&line, 200))
}

/// 从工具调用参数里提取一句可读摘要。
pub fn summarize_tool_args(arguments: Option<&Value>) -> String {
    let parsed: Option<Value> = match arguments {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        Some(v) => Some(v.clone()),
        None => None,
    };
    let value = parsed.unwrap_or(Value::Null);
    if let Some(obj) = value.as_object() {
        for key in ["description", "command", "cmd", "file_path", "path", "query", "pattern", "url", "prompt"]
        {
            if let Some(Value::String(s)) = obj.get(key) {
                let line = collapse_ws(s);
                if !line.is_empty() {
                    return truncate_display(&line, 88);
                }
            }
        }
        for v in obj.values() {
            if let Value::String(s) = v {
                let line = collapse_ws(s);
                if !line.is_empty() {
                    return truncate_display(&line, 88);
                }
            }
        }
        return String::new();
    }
    if let Value::String(s) = value {
        return truncate_display(&collapse_ws(&s), 88);
    }
    String::new()
}

/// 把 DSH 会话的新事件截取为较短的标签（用于状态栏/调试，不展示给用户）。
pub fn short_id(id: &str) -> String {
    if id.chars().count() <= 14 { id.to_string() } else { take_chars(id, 12) + "…" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_history_without_system_or_pending() {
        let msgs = vec![
            Message::system("notice"),
            Message::user("hi"),
            Message::assistant("hello"),
            Message::assistant_pending("model"),
        ];
        let turns = history_to_turns(&msgs);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].role, "user");
        assert_eq!(turns[1].role, "assistant");
    }

    #[test]
    fn converts_dsh_events_to_messages() {
        let records = vec![
            json!({"type":"event","event":{"type":"user/message","seq":9,"time":100,"data":{"content":[{"type":"text","text":"你好"}],"source":{"kind":"user"}}}}),
            json!({"type":"event","event":{"type":"user/message","seq":10,"time":100,"data":{"content":[{"type":"text","text":"<system-reminder>"}],"source":{"kind":"system"}}}}),
            json!({"type":"event","event":{"type":"assistant/message","seq":19,"time":110,"data":{"message":{"role":"assistant","content":[{"type":"reasoning","text":"想一想"},{"type":"text","text":"你好！"},{"type":"tool-call","name":"run_code","arguments":"{\"description\":\"列目录\",\"code\":\"ls\"}"}],"source":{"model":"qwen4"}}}}}),
            json!({"type":"event","event":{"type":"turn/end","seq":21,"time":120,"data":{"turn":1,"reason":{"kind":"completed"}}}}),
        ];
        let msgs = messages_from_dsh_events(&records);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, Role::User);
        assert_eq!(msgs[0].content, "你好");
        assert_eq!(msgs[1].role, Role::Assistant);
        assert_eq!(msgs[1].content, "你好！");
        assert_eq!(msgs[1].reasoning.as_deref(), Some("想一想"));
        assert_eq!(msgs[1].model.as_deref(), Some("qwen4"));
        assert_eq!(msgs[1].tool_calls.len(), 1);
        assert_eq!(msgs[1].tool_calls[0].name, "run_code");
        assert_eq!(msgs[1].tool_calls[0].summary, "列目录");
    }

    #[test]
    fn error_turn_end_becomes_notice() {
        let records = vec![
            json!({"event":{"type":"turn/end","seq":3,"time":1,"data":{"reason":{"kind":"error","message":"boom"}}}}),
        ];
        let msgs = messages_from_dsh_events(&records);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, Role::System);
        assert!(msgs[0].content.contains("boom"));
    }

    #[test]
    fn history_budget_keeps_latest_turns_and_drops_oldest() {
        let msgs = vec![
            Message::user("旧消息".repeat(200)),
            Message::assistant("旧回复".repeat(200)),
            Message::user("最新问题"),
        ];
        let turns = history_to_turns_budget(&msgs, 64);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].content, "最新问题");
        let all = history_to_turns_budget(&msgs, 100_000);
        assert_eq!(all.len(), 3);
        let none = history_to_turns_budget(&msgs, 0);
        assert_eq!(none.len(), 3);
    }

    #[test]
    fn dsh_usage_becomes_message_stats_and_totals() {
        let records = vec![json!({"event":{"type":"assistant/message","seq":1,"time":10,"data":{
            "message":{"role":"assistant","content":[{"type":"text","text":"ok"}],"source":{"model":"m"}},
            "usage":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":900,"cacheWriteTokens":0,"totalTokens":1020}
        }}})];
        let msgs = messages_from_dsh_events(&records);
        let stats = msgs[0].stats.as_ref().unwrap();
        assert_eq!(stats.prompt_tokens, Some(1000));
        assert_eq!(stats.completion_tokens, Some(20));
        assert_eq!(stats.total_tokens, Some(1020));
        assert_eq!(stats.cache_read_tokens, Some(900));
        let totals = TokenTotals::from_messages(&msgs);
        assert_eq!(totals.total_tokens, 1020);
        assert_eq!(totals.prompt_tokens, 1000);
        assert!((totals.cache_hit_rate().unwrap() - 0.9).abs() < 1e-9);
    }

    #[test]
    fn dsh_tool_call_and_result_events_update_status_and_output() {
        let records = vec![
            json!({"event":{"type":"user/message","seq":1,"time":10,"data":{"source":{"kind":"user"},"content":[{"type":"text","text":"跑个命令"}]}}}),
            json!({"event":{"type":"assistant/message","seq":2,"time":20,"data":{"message":{"role":"assistant","source":{"model":"m"},"content":[
                {"type":"reasoning","text":"先执行命令"},
                {"type":"tool-call","id":"c1","name":"bash","arguments":"{\"command\":\"ls -la\"}"},
                {"type":"tool-call","id":"c2","name":"write","arguments":"{\"file_path\":\"/tmp/x\"}"}
            ]},"usage":{"inputTokens":10,"outputTokens":5,"totalTokens":15}}}}),
            json!({"event":{"type":"tool/call","seq":3,"time":30,"data":{"callId":"c1","name":"bash","arguments":"{\"command\":\"ls -la\"}"}}}),
            json!({"event":{"type":"tool/result","seq":4,"time":1200,"data":{"message":{"role":"tool","toolCallId":"c1","content":[{"type":"text","text":"file1\nfile2"}]}}}}),
            json!({"event":{"type":"tool/call","seq":5,"time":1300,"data":{"callId":"c2","name":"write","arguments":"{\"file_path\":\"/tmp/x\"}"}}}),
            json!({"event":{"type":"tool/result","seq":6,"time":1400,"data":{"error":{"name":"E","code":"denied","reason":"用户拒绝"},"message":{"role":"tool","toolCallId":"c2","isError":true,"content":[{"type":"text","text":"approval rejected"}]}}}}),
            json!({"event":{"type":"assistant/message","seq":7,"time":1500,"data":{"message":{"role":"assistant","source":{"model":"m"},"content":[{"type":"tool-call","id":"c3","name":"bash","arguments":"{\"command\":\"sleep 1\"}"}]}}}}),
            json!({"event":{"type":"tool/call","seq":8,"time":1600,"data":{"callId":"c3","name":"bash","arguments":"{\"command\":\"sleep 1\"}"}}}),
        ];
        let msgs = messages_from_dsh_events(&records);
        let tool1 = msgs
            .iter()
            .flat_map(|m| m.tool_calls.iter())
            .find(|t| t.call_id.as_deref() == Some("c1"))
            .unwrap();
        assert_eq!(tool1.name, "bash");
        assert_eq!(tool1.status, Some(ToolCallStatus::Completed));
        assert!(!tool1.is_error);
        assert_eq!(tool1.output.as_deref(), Some("file1 file2"));
        assert_eq!(tool1.started_at, Some(30));
        assert_eq!(tool1.finished_at, Some(1200));
        assert!(tool1.args.as_deref().unwrap_or("").contains("ls -la"));
        let tool2 = msgs
            .iter()
            .flat_map(|m| m.tool_calls.iter())
            .find(|t| t.call_id.as_deref() == Some("c2"))
            .unwrap();
        assert_eq!(tool2.status, Some(ToolCallStatus::Failed));
        assert!(tool2.is_error);
        assert!(tool2.output.as_deref().unwrap_or("").contains("用户拒绝"));
        assert!(tool2.output.as_deref().unwrap_or("").contains("approval rejected"));
        let tool3 = msgs
            .iter()
            .flat_map(|m| m.tool_calls.iter())
            .find(|t| t.call_id.as_deref() == Some("c3"))
            .unwrap();
        assert_eq!(tool3.status, Some(ToolCallStatus::Running));
        assert!(tool3.output.is_none());
        assert_eq!(tool3.started_at, Some(1600));
    }

    #[test]
    fn tool_arg_summary_prefers_description() {
        let v = json!("{\"code\":\"x\",\"description\":\"检查状态\"}");
        assert_eq!(summarize_tool_args(Some(&v)), "检查状态");
        let v = json!({"command": "ls -la\n pwd"});
        assert_eq!(summarize_tool_args(Some(&v)), "ls -la pwd");
    }

    #[test]
    fn request_timing_covers_stored_live_and_legacy_sessions() {
        let mut u = Message::user("需求");
        u.created_at = 1_000;
        let mut a = Message::assistant("完成");
        a.created_at = 1_500;
        let msgs = vec![u, a];
        // 旧数据：按事件时间戳推导
        assert_eq!(request_total_elapsed_ms(&msgs, 0), Some(500));
        let t = request_timing(&msgs, 0, None, false, 9_999).unwrap();
        assert_eq!(t.submitted_at, 1_000);
        assert_eq!(t.elapsed_ms, Some(500));
        assert!(!t.running);

        // 进行中：按 submission/active_started_at 实时计算（含排队等待）
        let live = request_timing(&msgs, 0, Some(900), true, 4_000).unwrap();
        assert_eq!(live.submitted_at, 900);
        assert_eq!(live.elapsed_ms, Some(3_100));
        assert!(live.running);

        // 持久化的总耗时优先
        let mut msgs2 = msgs.clone();
        msgs2[0].created_at = 800;
        msgs2[0].total_elapsed_ms = Some(4_200);
        assert_eq!(request_total_elapsed_ms(&msgs2, 0), Some(4_200));
        let t2 = request_timing(&msgs2, 0, Some(800), false, 9_999).unwrap();
        assert_eq!(t2.submitted_at, 800);
        assert_eq!(t2.elapsed_ms, Some(4_200));

        // 单助手旧本地会话优先使用 stats.elapsed_ms
        let mut u3 = Message::user("旧本地");
        u3.created_at = 100;
        let mut a3 = Message::assistant("回答");
        a3.created_at = 110;
        a3.stats = Some(MessageStats { elapsed_ms: Some(2_345), ..Default::default() });
        let msgs3 = vec![u3, a3];
        assert_eq!(request_total_elapsed_ms(&msgs3, 0), Some(2_345));

        // DSH 工具时间戳也计入
        let mut u4 = Message::user("工具");
        u4.created_at = 100;
        let mut a4 = Message::assistant("结果");
        a4.created_at = 200;
        a4.tool_calls = vec![ToolCallInfo {
            name: "bash".into(),
            started_at: Some(150),
            finished_at: Some(900),
            ..Default::default()
        }];
        let msgs4 = vec![u4, a4];
        assert_eq!(request_total_elapsed_ms(&msgs4, 0), Some(800));

        // 服务器重载后保留本地提交时间与总耗时
        let mut old_user = Message::user("固定需求");
        old_user.created_at = 500;
        old_user.total_elapsed_ms = Some(12_345);
        let old = vec![old_user, Message::assistant("旧回答")];
        let mut next = vec![Message::user("固定需求"), Message::assistant("新回答")];
        next[0].created_at = 900;
        carry_user_request_timing(&old, &mut next);
        assert_eq!(next[0].created_at, 500);
        assert_eq!(next[0].total_elapsed_ms, Some(12_345));
    }
}
