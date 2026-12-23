//! MCP（Model Context Protocol）客户端：通过 stdio 或 Streamable HTTP/SSE API
//! 挂载外部工具（文件系统、shell 等），发现 tools/list 并执行 tools/call。

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use reqwest::Client;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

use crate::config::McpServerConfig;

const PROTOCOL_VERSION: &str = "2024-11-05";
const RPC_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Clone)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStatus {
    Idle,
    Connecting,
    Ready,
    Error,
    Disabled,
}

impl McpStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "空闲",
            Self::Connecting => "连接中…",
            Self::Ready => "已连接",
            Self::Error => "连接失败",
            Self::Disabled => "已禁用",
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpServerState {
    pub config: McpServerConfig,
    pub tools: Vec<McpToolInfo>,
    pub status: McpStatus,
    pub error: Option<String>,
}

impl McpServerState {
    pub fn new(config: McpServerConfig) -> Self {
        let status = if config.enabled { McpStatus::Idle } else { McpStatus::Disabled };
        Self { config, tools: Vec::new(), status, error: None }
    }
}

fn initialize_params() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {"name": "mt-ai-tui", "version": env!("CARGO_PKG_VERSION")}
    })
}

fn parse_tool_list(result: &Value) -> Vec<McpToolInfo> {
    let mut out = Vec::new();
    let Some(items) = result.get("tools").and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(name) = item.get("name").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let description = item.get("description").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let parameters = item
            .get("inputSchema")
            .or_else(|| item.get("parameters"))
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        out.push(McpToolInfo { name: name.to_string(), description, parameters });
    }
    out
}

fn parse_call_result(result: &Value) -> Result<String, String> {
    let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for item in content {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "text" => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    }
                }
                "resource" => {
                    if let Some(text) = item.pointer("/resource/text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    } else if let Some(uri) = item.pointer("/resource/uri").and_then(Value::as_str) {
                        parts.push(uri.to_string());
                    }
                }
                "image" | "audio" => {
                    parts.push(format!("[{} 内容]", kind));
                }
                _ => {
                    parts.push(item.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        if let Some(structured) = result.get("structuredContent") {
            parts.push(serde_json::to_string_pretty(structured).unwrap_or_default());
        } else if !result.is_null() {
            parts.push(serde_json::to_string_pretty(result).unwrap_or_default());
        }
    }
    let text = parts.join("\n");
    if is_error {
        Err(if text.trim().is_empty() { "MCP 工具返回错误".to_string() } else { text })
    } else if text.trim().is_empty() {
        Ok("（MCP 工具已完成，无输出）".to_string())
    } else {
        Ok(text)
    }
}

fn rpc_error(value: &Value) -> String {
    if let Some(err) = value.get("error") {
        if let Some(msg) = err.get("message").and_then(Value::as_str) {
            let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
            return format!("MCP 错误 {code}：{msg}");
        }
        return format!("MCP 错误：{err}");
    }
    String::new()
}

struct StdioClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl StdioClient {
    async fn start(config: &McpServerConfig, cwd: &Path) -> Result<Self, String> {
        let command = config.command.trim();
        if command.is_empty() {
            return Err("stdio MCP 服务器缺少 command".to_string());
        }
        let mut cmd = tokio::process::Command::new(command);
        cmd.args(&config.args)
            .envs(&config.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if cwd.is_dir() {
            cmd.current_dir(cwd);
        }
        let mut child = cmd.spawn().map_err(|e| format!("启动 MCP 命令 {} 失败：{e}", config.command))?;
        let stdin = child.stdin.take().ok_or_else(|| "无法打开 MCP 标准输入".to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| "无法打开 MCP 标准输出".to_string())?;
        Ok(Self { child, stdin, stdout: BufReader::new(stdout), next_id: 0 })
    }

    async fn send(&mut self, value: &Value) -> Result<(), String> {
        let mut line = value.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await.map_err(|e| format!("写入 MCP 请求失败：{e}"))?;
        self.stdin.flush().await.map_err(|e| format!("刷新 MCP 请求失败：{e}"))
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(&request).await?;
        let mut line = String::new();
        loop {
            line.clear();
            let read =
                tokio::time::timeout(Duration::from_secs(RPC_TIMEOUT_SECS), self.stdout.read_line(&mut line))
                    .await
                    .map_err(|_| format!("等待 MCP 响应超时（{method}）"))?
                    .map_err(|e| format!("读取 MCP 响应失败：{e}"))?;
            if read == 0 {
                return Err(format!("MCP 服务器已退出（等待 {method} 响应）"));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let value: Value = match serde_json::from_str(trimmed) {
                Ok(value) => value,
                Err(_) => continue,
            };
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err) = value.get("error") {
                return Err(rpc_error(&json!({"error": err})));
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params})).await
    }

    async fn initialize(&mut self) -> Result<(), String> {
        let _ = self.request("initialize", initialize_params()).await?;
        self.notify("notifications/initialized", json!({})).await
    }

    async fn list_tools(&mut self) -> Result<Vec<McpToolInfo>, String> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = cursor.as_ref().map(|c| json!({"cursor": c})).unwrap_or_else(|| json!({}));
            let result = self.request("tools/list", params).await?;
            tools.extend(parse_tool_list(&result));
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    async fn shutdown(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

fn parse_http_rpc_body(content_type: &str, body: &str, id: Option<u64>) -> Result<Option<Value>, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parse_value = |text: &str| -> Result<Vec<Value>, String> {
        let value: Value = serde_json::from_str(text).map_err(|e| {
            format!("解析 MCP HTTP 响应失败：{e}（{}）", text.chars().take(120).collect::<String>())
        })?;
        Ok(if let Value::Array(items) = value { items } else { vec![value] })
    };
    let values = if content_type.contains("text/event-stream")
        || trimmed.starts_with("event:")
        || trimmed.starts_with("data:")
    {
        let mut out = Vec::new();
        let mut data = String::new();
        for line in trimmed.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.trim_start());
            } else if line.trim().is_empty() && !data.is_empty() {
                if let Ok(mut parsed) = parse_value(&data) {
                    out.append(&mut parsed);
                }
                data.clear();
            }
        }
        if !data.is_empty()
            && let Ok(mut parsed) = parse_value(&data)
        {
            out.append(&mut parsed);
        }
        out
    } else {
        parse_value(trimmed)?
    };
    let Some(id) = id else {
        return Ok(values.into_iter().next());
    };
    for value in values {
        if value.get("id").and_then(Value::as_u64) == Some(id) {
            if value.get("error").is_some() {
                return Err(rpc_error(&value));
            }
            return Ok(Some(value.get("result").cloned().unwrap_or(Value::Null)));
        }
    }
    Ok(None)
}

async fn http_rpc(
    http: &Client,
    config: &McpServerConfig,
    session: &mut Option<String>,
    id: Option<u64>,
    method: &str,
    params: Value,
) -> Result<Option<Value>, String> {
    let url = config.url.trim();
    if url.is_empty() {
        return Err("http MCP 服务器缺少 url".to_string());
    }
    let payload = match id {
        Some(id) => json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        None => json!({"jsonrpc": "2.0", "method": method, "params": params}),
    };
    let mut req = http
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json, text/event-stream")
        .header(reqwest::header::CONNECTION, "close")
        .timeout(Duration::from_secs(RPC_TIMEOUT_SECS))
        .json(&payload);
    if let Some(sid) = session.as_deref() {
        req = req.header("Mcp-Session-Id", sid);
    }
    for (key, value) in &config.headers {
        req = req.header(key, value);
    }
    let resp = req.send().await.map_err(|e| format!("MCP HTTP 请求失败：{e}"))?;
    let status = resp.status();
    if let Some(sid) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
        *session = Some(sid.to_string());
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let body = resp.text().await.map_err(|e| format!("读取 MCP HTTP 响应失败：{e}"))?;
    if !status.is_success() {
        return Err(format!("MCP HTTP {}：{}", status.as_u16(), body.chars().take(300).collect::<String>()));
    }
    parse_http_rpc_body(&content_type, &body, id)
}

async fn discover_stdio(config: &McpServerConfig, cwd: &Path) -> Result<Vec<McpToolInfo>, String> {
    let mut client = StdioClient::start(config, cwd).await?;
    client.initialize().await?;
    let tools = client.list_tools().await;
    client.shutdown().await;
    tools
}

async fn call_stdio(
    config: &McpServerConfig,
    tool: &str,
    arguments: Value,
    cwd: &Path,
) -> Result<String, String> {
    let mut client = StdioClient::start(config, cwd).await?;
    client.initialize().await?;
    let result = match client.request("tools/call", json!({"name": tool, "arguments": arguments})).await {
        Ok(result) => parse_call_result(&result),
        Err(err) => Err(err),
    };
    client.shutdown().await;
    result
}

async fn discover_http(http: &Client, config: &McpServerConfig) -> Result<Vec<McpToolInfo>, String> {
    let mut session = None;
    let _ = http_rpc(http, config, &mut session, Some(1), "initialize", initialize_params()).await?;
    let _ = http_rpc(http, config, &mut session, None, "notifications/initialized", json!({})).await;
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for step in 0..20u64 {
        let params = cursor.as_ref().map(|c| json!({"cursor": c})).unwrap_or_else(|| json!({}));
        let result = http_rpc(http, config, &mut session, Some(2 + step), "tools/list", params).await?;
        if let Some(result) = result {
            tools.extend(parse_tool_list(&result));
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
        } else {
            break;
        }
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}

async fn call_http(
    http: &Client,
    config: &McpServerConfig,
    tool: &str,
    arguments: Value,
) -> Result<String, String> {
    let mut session = None;
    let _ = http_rpc(http, config, &mut session, Some(1), "initialize", initialize_params()).await?;
    let _ = http_rpc(http, config, &mut session, None, "notifications/initialized", json!({})).await;
    let result = http_rpc(
        http,
        config,
        &mut session,
        Some(2),
        "tools/call",
        json!({"name": tool, "arguments": arguments}),
    )
    .await?;
    match result {
        Some(result) => parse_call_result(&result),
        None => Err("MCP HTTP 未返回 tools/call 结果".to_string()),
    }
}

pub async fn discover_tools(
    http: &Client,
    config: &McpServerConfig,
    cwd: &Path,
) -> Result<Vec<McpToolInfo>, String> {
    if !config.enabled {
        return Ok(Vec::new());
    }
    match config.transport.trim().to_ascii_lowercase().as_str() {
        "http" | "streamable-http" | "sse" => discover_http(http, config).await,
        _ => discover_stdio(config, cwd).await,
    }
}

pub async fn call_tool(
    http: &Client,
    config: &McpServerConfig,
    tool: &str,
    arguments: Value,
    cwd: &Path,
) -> Result<String, String> {
    if !config.enabled {
        return Err(format!("MCP 服务器 {} 已禁用", config.name));
    }
    match config.transport.trim().to_ascii_lowercase().as_str() {
        "http" | "streamable-http" | "sse" => call_http(http, config, tool, arguments).await,
        _ => call_stdio(config, tool, arguments, cwd).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tools_and_results_and_jsonrpc_errors() {
        let tools = parse_tool_list(&json!({
            "tools": [
                {"name": "read_file", "description": "读取文件", "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}},
                {"name": "echo", "description": "回显"}
            ]
        }));
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "read_file");
        assert_eq!(tools[0].parameters["properties"]["path"]["type"], "string");
        assert_eq!(tools[1].parameters["type"], "object");
        assert_eq!(parse_call_result(&json!({"content": [{"type": "text", "text": "hi"}]})).unwrap(), "hi");
        assert!(
            parse_call_result(&json!({"isError": true, "content": [{"type": "text", "text": "bad"}]}))
                .is_err()
        );
        assert!(
            rpc_error(&json!({"error": {"code": -32601, "message": "Method not found"}}))
                .contains("Method not found")
        );
        assert_eq!(
            parse_http_rpc_body(
                "application/json",
                r#"{"jsonrpc":"2.0","id":3,"result":{"ok":true}}"#,
                Some(3)
            )
            .unwrap()
            .unwrap()["ok"],
            true
        );
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[]}}\n\n";
        assert_eq!(
            parse_http_rpc_body("text/event-stream", sse, Some(2)).unwrap().unwrap()["tools"],
            json!([])
        );
    }

    #[test]
    fn config_defaults_enable_stdio_server() {
        let cfg = McpServerConfig {
            name: "fs".into(),
            command: "mcp-server-filesystem".into(),
            ..Default::default()
        };
        assert!(cfg.enabled);
        assert_eq!(cfg.transport, "stdio");
    }
}
