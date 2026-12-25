//! 在线 DSH（DeepSeek Harness Web）客户端。
//!
//! 连接流程对应 DSH Web 的 API 接入方式：
//! 1. `GET {base}/connect?token=<API 令牌>&interactions=answer`，由 DSH 签发绑定当前主机的 API Cookie；
//! 2. 之后对 `POST {base}/api/<namespace>/<method>` 发送 Connection RPC 信封；
//! 3. 若在线部署在反向代理后启用了 HTTP Basic Auth，则所有请求附带用户名/密码。
//!
//! 在线会话通过 `session/*` Remote 完成：创建、选模型、发送 prompt、轮询状态、读取事件历史。
//! 当 DSH 等待审批/提问（pendingInput）时，本客户端会如实提示，但审批本身需在 DSH Web 中处理或取消本次回合。

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_TYPE, COOKIE, HeaderMap, SET_COOKIE};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use tokio::sync::Mutex;

use crate::config::{DshAccount, PermissionsConfig, join_url, normalize_server_url, validate_dsh_server_url};
use crate::model::{Message, messages_from_dsh_events};

#[derive(Debug, Error)]
pub enum DshError {
    #[error("{0}")]
    Network(String),
    #[error("认证失败：{0}")]
    Auth(String),
    #[error("DSH 返回错误（{code}）：{message}")]
    Rpc { code: String, message: String },
    #[error("协议错误：{0}")]
    Protocol(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DshModelSelection {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

impl DshModelSelection {
    pub fn parse(value: &Value) -> Option<Self> {
        let provider = value.get("provider").and_then(Value::as_str)?;
        let model = value.get("model").and_then(Value::as_str)?;
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some(Self {
            provider: provider.to_string(),
            model: model.to_string(),
            reasoning_effort: value
                .get("reasoningEffort")
                .or_else(|| value.get("reasoning_effort"))
                .and_then(Value::as_str)
                .map(ToString::to_string),
        })
    }

    pub fn display(&self) -> String {
        match &self.reasoning_effort {
            Some(effort) if !effort.is_empty() => format!("{}/{} · {effort}", self.provider, self.model),
            _ => format!("{}/{}", self.provider, self.model),
        }
    }

    pub fn to_wire(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("provider".into(), Value::String(self.provider.clone()));
        obj.insert("model".into(), Value::String(self.model.clone()));
        if let Some(effort) = &self.reasoning_effort
            && !effort.is_empty()
        {
            obj.insert("reasoningEffort".into(), Value::String(effort.clone()));
        }
        Value::Object(obj)
    }

    /// 解析配置文件中的 `provider/model` 或 `provider/model@effort`。
    pub fn parse_config(text: &str) -> Option<Self> {
        let text = text.trim();
        let (model_part, effort) = match text.rsplit_once('@') {
            Some((left, right)) if !right.is_empty() && !left.is_empty() => (left, Some(right.to_string())),
            _ => (text, None),
        };
        let (provider, model) = model_part.split_once('/')?;
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some(Self { provider: provider.to_string(), model: model.to_string(), reasoning_effort: effort })
    }

    pub fn to_config_string(&self) -> String {
        match &self.reasoning_effort {
            Some(e) if !e.is_empty() => format!("{}/{}@{e}", self.provider, self.model),
            _ => format!("{}/{}", self.provider, self.model),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DshModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DshModelGroup {
    pub id: String,
    pub name: String,
    pub models: Vec<DshModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DshModelCatalog {
    pub default: DshModelSelection,
    pub routable_providers: Vec<String>,
    pub groups: Vec<DshModelGroup>,
    #[serde(default)]
    pub failures: Vec<String>,
}

/// 查找 DeepSeek 账号提供方分组（优先 deepseek-account；兼容旧命名）。
pub fn find_deepseek_account_group(catalog: &DshModelCatalog) -> Option<&DshModelGroup> {
    catalog.groups.iter().find(|g| {
        let id = g.id.to_ascii_lowercase();
        let name = g.name.to_ascii_lowercase();
        id.contains("deepseek-account")
            || name.contains("deepseek account")
            || g.name.contains("DeepSeek 账号")
    })
}

/// 校验 DeepSeek 账号是否具备可访问/可运行的模型路由，并选择账号模型。
pub fn select_deepseek_account_model(
    catalog: &DshModelCatalog,
) -> Result<(DshModelSelection, String), String> {
    let Some(group) = find_deepseek_account_group(catalog) else {
        return Err("DSH 模型目录中未找到 DeepSeek 账号提供方（deepseek-account）".to_string());
    };
    if group.models.is_empty() {
        return Err(format!("DeepSeek 账号提供方 {} 没有可用模型", group.id));
    }
    if !catalog.routable_providers.is_empty() && !catalog.routable_providers.iter().any(|p| p == &group.id) {
        return Err(format!("DeepSeek 账号提供方 {} 不在可路由列表中", group.id));
    }
    let gid = group.id.to_ascii_lowercase();
    if let Some(failure) = catalog.failures.iter().find(|f| {
        let lower = f.to_ascii_lowercase();
        lower.contains(&gid) || lower.contains("deepseek-account") || lower.contains("deepseek account")
    }) {
        return Err(format!("DeepSeek 账号提供方不可用：{failure}"));
    }
    let model = &group.models[0];
    let selection = DshModelSelection {
        provider: group.id.clone(),
        model: model.id.clone(),
        reasoning_effort: model.default_effort.clone(),
    };
    Ok((selection, format!("{} / {}", group.name, model.name)))
}

impl DshModelCatalog {
    pub fn model_count(&self) -> usize {
        self.groups.iter().map(|g| g.models.len()).sum()
    }

    pub fn find(&self, provider: &str, model: &str) -> Option<(String, DshModel)> {
        for group in &self.groups {
            if group.id == provider {
                for m in &group.models {
                    if m.id == model {
                        return Some((group.name.clone(), m.clone()));
                    }
                }
            }
        }
        None
    }

    pub fn default_selection(&self) -> Option<DshModelSelection> {
        if self.default.model.is_empty() { None } else { Some(self.default.clone()) }
    }

    /// 返回一个确实存在于目录中的模型选择：优先服务端默认，否则取目录中的第一个模型。
    pub fn first_valid_selection(&self) -> Option<DshModelSelection> {
        if self.find(&self.default.provider, &self.default.model).is_some() {
            return Some(self.default.clone());
        }
        for group in &self.groups {
            if let Some(m) = group.models.first() {
                return Some(DshModelSelection {
                    provider: group.id.clone(),
                    model: m.id.clone(),
                    reasoning_effort: m.default_effort.clone(),
                });
            }
        }
        None
    }
}

/// DSH 会话累计 token 用量（计数互斥：uncached_input 为未缓存输入，cache_read/cache_write 为缓存读写）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DshTokenUsage {
    #[serde(default)]
    pub uncached_input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
}

impl DshTokenUsage {
    pub fn parse(value: &Value) -> Option<Self> {
        if !value.is_object() {
            return None;
        }
        let read = |key: &str| value.get(key).and_then(Value::as_u64);
        let usage = Self {
            uncached_input: read("uncachedInputTokens").unwrap_or(0),
            output: read("outputTokens").unwrap_or(0),
            cache_read: read("cacheReadTokens").unwrap_or(0),
            cache_write: read("cacheWriteTokens").unwrap_or(0),
        };
        if usage.uncached_input == 0 && usage.output == 0 && usage.cache_read == 0 && usage.cache_write == 0 {
            // 也可能来自其它键名（例如 inputTokens/totalTokens）；保留可解析的退化值。
            let alt_input = read("inputTokens").unwrap_or(0);
            let alt_output = read("outputTokens").or_else(|| read("completionTokens")).unwrap_or(0);
            if alt_input == 0 && alt_output == 0 {
                return None;
            }
            return Some(Self {
                uncached_input: alt_input,
                output: alt_output,
                cache_read: 0,
                cache_write: 0,
            });
        }
        Some(usage)
    }

    pub fn input_total(&self) -> u64 {
        self.uncached_input.saturating_add(self.cache_read).saturating_add(self.cache_write)
    }

    pub fn total(&self) -> u64 {
        self.input_total().saturating_add(self.output)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DshSessionSummary {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub cwd: Option<String>,
    pub updated_at: i64,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub blank: bool,
    #[serde(default)]
    pub model: Option<DshModelSelection>,
    #[serde(default)]
    pub token_usage: Option<DshTokenUsage>,
    /// 当前会话的权限预设（来自 projections.values.permissions.currentValue）。
    #[serde(default)]
    pub permission: Option<String>,
}

/// DSH 主机账号的钱包余额（来自 DeepSeek Platform）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DshWallet {
    pub currency: String,
    pub balance: String,
}

/// 在线 DSH 账号资料与余额快照（通过 `account/getState`、`account/getProfile`、`account/getBalance` 获取）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DshAccountInfo {
    pub signed_in: bool,
    pub profile_name: Option<String>,
    pub contact: Option<String>,
    pub normal_wallets: Vec<DshWallet>,
    pub bonus_wallets: Vec<DshWallet>,
    pub usage_url: Option<String>,
    pub topup_url: Option<String>,
    /// 未登录、余额接口不可用或查询失败时的说明（非致命）。
    pub note: Option<String>,
}

/// DSH 主机允许选择的权限预设（来自 `permissionPresets/catalog`）。
/// DeepSeek 账号网页登录状态（来自 account/startSignIn 与 account/getState）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DshAccountSignIn {
    pub signed_in: bool,
    pub attempt_id: Option<String>,
    pub phase: Option<String>,
    pub authorize_url: Option<String>,
    pub expires_at: Option<i64>,
    pub error_code: Option<String>,
}

impl DshAccountSignIn {
    pub fn parse(value: &Value) -> Self {
        Self {
            signed_in: value.get("status").and_then(Value::as_str) == Some("credential-stored"),
            attempt_id: value.pointer("/attempt/id").and_then(Value::as_str).map(ToString::to_string),
            phase: value.pointer("/attempt/phase").and_then(Value::as_str).map(ToString::to_string),
            authorize_url: value
                .pointer("/attempt/authorizeUrl")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            expires_at: value.pointer("/attempt/expiresAt").and_then(Value::as_i64),
            error_code: value.pointer("/attempt/errorCode").and_then(Value::as_str).map(ToString::to_string),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DshPermissionOption {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DshPermissionCatalog {
    pub options: Vec<DshPermissionOption>,
    pub default_preset: String,
    /// 读取失败时使用的回退说明（使用内置三个预设）。
    pub note: Option<String>,
}

impl DshPermissionCatalog {
    /// 无服务端目录时的回退选项。
    pub fn fallback() -> Self {
        Self {
            options: PermissionsConfig::DEFAULT_PRESETS
                .iter()
                .map(|v| DshPermissionOption {
                    value: (*v).to_string(),
                    name: crate::permissions::preset_label(v),
                    description: Some(crate::permissions::preset_description(v).to_string()),
                })
                .collect(),
            default_preset: "workspace-write".to_string(),
            note: None,
        }
    }

    pub fn option_values(&self) -> Vec<String> {
        let values: Vec<String> = self.options.iter().map(|o| o.value.clone()).collect();
        if values.is_empty() {
            PermissionsConfig::DEFAULT_PRESETS.iter().map(|s| s.to_string()).collect()
        } else {
            values
        }
    }

    pub fn find(&self, value: &str) -> Option<&DshPermissionOption> {
        self.options.iter().find(|o| o.value == value)
    }
}

pub fn parse_permission_catalog(value: &Value) -> DshPermissionCatalog {
    let mut catalog = DshPermissionCatalog::default();
    if let Some(options) = value.get("options").and_then(Value::as_array) {
        for item in options {
            let Some(option_value) = item.get("value").and_then(Value::as_str) else { continue };
            if option_value.trim().is_empty() {
                continue;
            }
            let name = crate::permissions::preset_label(option_value);
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .filter(|d| !d.trim().is_empty())
                .map(ToString::to_string);
            catalog.options.push(DshPermissionOption { value: option_value.to_string(), name, description });
        }
    }
    if catalog.options.is_empty() {
        let mut fallback = DshPermissionCatalog::fallback();
        fallback.note = Some("DSH 主机未返回权限目录，已使用内置预设".to_string());
        catalog = fallback;
    }
    catalog.default_preset = value
        .get("defaultPreset")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "workspace-write".to_string());
    catalog
}

/// `AccountClientMetadata`：DSH 用它推导平台请求头与语言。
pub fn account_client_metadata() -> Value {
    let offset = chrono::Local::now().offset().local_minus_utc();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "locale": "zh-CN",
        "timezoneOffsetSeconds": offset,
    })
}

pub fn parse_wallets(value: Option<&Value>) -> Vec<DshWallet> {
    let Some(arr) = value.and_then(Value::as_array) else { return Vec::new() };
    arr.iter()
        .filter_map(|w| {
            let currency = w.get("currency").and_then(Value::as_str).unwrap_or("CNY").to_string();
            let balance = match w.get("balance")? {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            Some(DshWallet { currency, balance })
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DshRunState {
    pub cursor: u64,
    pub active: bool,
    pub running: bool,
    pub queue_len: usize,
    pub pending_input: Vec<String>,
}

impl DshRunState {
    pub fn is_idle(&self) -> bool {
        !self.running && self.queue_len == 0
    }
}

#[derive(Debug, Clone, Default)]
pub struct DshEventsPage {
    pub cursor: u64,
    pub records: Vec<Value>,
}

#[derive(Debug, Clone, Default)]
pub struct DshVerifyInfo {
    pub session_count: usize,
    pub model_count: usize,
    pub provider_count: usize,
    pub default_model: Option<DshModelSelection>,
}

#[derive(Debug, Clone, Default)]
pub struct DshCreatedSession {
    pub session_id: String,
    pub agent_preset: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DshLoadedSession {
    pub session_id: String,
    pub messages: Vec<Message>,
    pub state: DshRunState,
    pub cursor: u64,
}

#[derive(Debug, Clone)]
pub struct DshTurnUpdate {
    pub messages: Vec<Message>,
    pub state: DshRunState,
    pub title: Option<String>,
    pub finished: bool,
}

fn network_error(e: &reqwest::Error, base_url: &str) -> DshError {
    if e.is_connect() {
        DshError::Network(format!("无法连接在线 DSH（{base_url}）：{e}"))
    } else if e.is_timeout() {
        DshError::Network(format!("请求在线 DSH 超时：{e}"))
    } else {
        DshError::Network(format!("在线 DSH 网络错误：{e}"))
    }
}

fn short_text(text: &str, max: usize) -> String {
    let cleaned = text.trim().replace(['\n', '\r'], " ");
    cleaned.chars().take(max).collect()
}

/// 从 Set-Cookie 头中提取 `name=value` 并用 `; ` 连接。
pub fn collect_set_cookies(headers: &HeaderMap) -> String {
    let mut parts = Vec::new();
    for value in headers.get_all(SET_COOKIE).iter() {
        if let Ok(text) = value.to_str()
            && let Some(first) = text.split(';').next()
        {
            let first = first.trim();
            if first.contains('=') && !first.starts_with('=') {
                parts.push(first.to_string());
            }
        }
    }
    parts.join("; ")
}

/// DSH /connect 必须签发名为 dsh-auth-* 的会话 Cookie；
/// 普通网站/WAF/DeepSeek 平台返回的其他 Cookie 不能当作 DSH 会话。
fn has_dsh_auth_cookie(cookies: &str) -> bool {
    cookies.split(';').any(|part| {
        let name = part.trim().split('=').next().unwrap_or("").trim();
        name.to_ascii_lowercase().starts_with("dsh-auth-")
    })
}

/// 解析会话列表（`session/list` 的 value）。
pub fn parse_sessions(value: &Value) -> Vec<DshSessionSummary> {
    let mut out = Vec::new();
    let Some(items) = value.get("items").and_then(Value::as_array) else { return out };
    for item in items {
        let Some(id) = item.get("sessionId").and_then(Value::as_str) else { continue };
        if item.get("origin").and_then(Value::as_str) == Some("subagent")
            || item.get("parentSessionId").is_some()
        {
            continue;
        }
        let values = item.pointer("/projections/values");
        let title = values
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(crate::util::plain_title)
            .unwrap_or_else(|| "未命名会话".to_string());
        let model = values
            .and_then(|v| v.pointer("/modelSelection/next").or_else(|| v.pointer("/modelSelection/lastUsed")))
            .and_then(DshModelSelection::parse);
        let token_usage = values.and_then(|v| v.get("tokenUsage")).and_then(DshTokenUsage::parse);
        let permission = values
            .and_then(|v| v.get("permissions"))
            .and_then(|p| p.get("currentValue"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        out.push(DshSessionSummary {
            id: id.to_string(),
            title,
            cwd: item.get("cwd").and_then(Value::as_str).map(ToString::to_string),
            updated_at: item.get("updatedAt").and_then(Value::as_i64).unwrap_or(0),
            running: item.get("running").and_then(Value::as_bool).unwrap_or(false),
            blank: item.get("blank").and_then(Value::as_bool).unwrap_or(false),
            model,
            token_usage,
            permission,
        });
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    out
}

/// 解析模型目录（`session/modelCatalog` 的 value）。
pub fn parse_catalog(value: &Value) -> DshModelCatalog {
    let mut catalog = DshModelCatalog {
        default: value.get("default").and_then(DshModelSelection::parse).unwrap_or_default(),
        ..Default::default()
    };
    catalog.routable_providers = value
        .get("routableProviders")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(ToString::to_string).collect())
        .unwrap_or_default();
    if let Some(groups) = value.get("groups").and_then(Value::as_array) {
        for group in groups {
            let gid = group.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let gname = group
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&gid)
                .to_string();
            let mut models = Vec::new();
            if let Some(arr) = group.get("models").and_then(Value::as_array) {
                for m in arr {
                    let Some(id) = m.get("id").and_then(Value::as_str) else { continue };
                    let name = m.get("name").and_then(Value::as_str).unwrap_or(id).to_string();
                    let efforts = m
                        .pointer("/reasoning/efforts")
                        .and_then(Value::as_array)
                        .map(|es| {
                            es.iter()
                                .filter_map(|e| e.get("id").and_then(Value::as_str))
                                .map(ToString::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let default_effort = m
                        .pointer("/reasoning/defaultEffort")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                    models.push(DshModel {
                        id: id.to_string(),
                        name,
                        description: m.get("description").and_then(Value::as_str).map(ToString::to_string),
                        efforts,
                        default_effort,
                    });
                }
            }
            catalog.groups.push(DshModelGroup { id: gid, name: gname, models });
        }
    }
    if let Some(failures) = value.get("failures").and_then(Value::as_array) {
        for f in failures {
            let name = f.get("name").or_else(|| f.get("id")).and_then(Value::as_str).unwrap_or("provider");
            let message = f.get("message").and_then(Value::as_str).unwrap_or("模型目录加载失败");
            catalog.failures.push(format!("{name}: {message}"));
        }
    }
    catalog
}

pub fn parse_run_state(value: &Value) -> DshRunState {
    DshRunState {
        cursor: value.get("cursor").and_then(Value::as_u64).unwrap_or(0),
        active: value.get("active").and_then(Value::as_bool).unwrap_or(false),
        running: value.get("running").and_then(Value::as_bool).unwrap_or(false),
        queue_len: value.get("queue").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
        pending_input: value
            .get("pendingInput")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(ToString::to_string).collect())
            .unwrap_or_default(),
    }
}

pub fn parse_events_page(value: &Value) -> DshEventsPage {
    DshEventsPage {
        cursor: value.get("cursor").and_then(Value::as_u64).unwrap_or(0),
        records: value.get("records").and_then(Value::as_array).cloned().unwrap_or_default(),
    }
}

/// 解析 Connection RPC 响应信封，返回 `result.value` 或错误。
pub fn parse_rpc_envelope(value: &Value, expected_rpc_id: &str) -> Result<Value, DshError> {
    if value.get("type").and_then(Value::as_str) != Some("server-response") {
        return Err(DshError::Protocol("DSH 响应不是 server-response 信封".to_string()));
    }
    if value.get("rpcId").and_then(Value::as_str) != Some(expected_rpc_id) {
        return Err(DshError::Protocol("DSH 响应的 rpcId 不匹配".to_string()));
    }
    let result = value.get("result").ok_or_else(|| DshError::Protocol("DSH 响应缺少 result".to_string()))?;
    match result.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(result.get("value").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let err = result.get("error");
            let code =
                err.and_then(|e| e.get("code")).and_then(Value::as_str).unwrap_or("unknown").to_string();
            let message =
                err.and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("未知错误").to_string();
            Err(DshError::Rpc { code, message })
        }
        None => Err(DshError::Protocol("DSH 响应的 result.ok 缺失".to_string())),
    }
}

pub struct DshClient {
    http: Client,
    base_url: String,
    token: String,
    username: String,
    password: String,
    cookie: Mutex<Option<String>>,
    rpc_timeout: Duration,
}

impl fmt::Debug for DshClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DshClient")
            .field("base_url", &self.base_url)
            .field("username", &self.username)
            .finish()
    }
}

impl DshClient {
    pub fn new(account: &DshAccount, rpc_timeout_secs: u64) -> Result<Arc<Self>, DshError> {
        let base_url = normalize_server_url(&account.url).map_err(DshError::Other)?;
        validate_dsh_server_url(&base_url).map_err(DshError::Other)?;
        if account.token.trim().is_empty() {
            return Err(DshError::Auth("缺少 API 令牌（DSH Web Token）".to_string()));
        }
        // 关键：禁止自动跟随重定向。/connect 会返回 302 并签发 Cookie，
        // 若自动跟随到 /api/remote.mux 反而会因为尚未携带 Cookie 而得到 401。
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(6))
            .user_agent(format!("rmat/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| DshError::Other(format!("初始化 DSH HTTP 客户端失败：{e}")))?;
        Ok(Arc::new(Self {
            http,
            base_url,
            token: account.token.trim().to_string(),
            username: account.username.clone(),
            password: account.password.clone(),
            cookie: Mutex::new(None),
            rpc_timeout: Duration::from_secs(rpc_timeout_secs.clamp(5, 300)),
        }))
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn has_basic_auth(&self) -> bool {
        !self.username.is_empty() || !self.password.is_empty()
    }

    /// WebSocket 握手的 Authorization 头（HTTP Basic Auth，可选）。
    pub fn basic_auth_header(&self) -> Option<String> {
        if !self.has_basic_auth() {
            return None;
        }
        use base64::Engine as _;
        let raw = format!("{}:{}", self.username, self.password);
        Some(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(raw)))
    }

    fn apply_basic(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.username.is_empty() && self.password.is_empty() {
            req
        } else {
            req.basic_auth(&self.username, Some(&self.password))
        }
    }

    async fn exchange_token(&self) -> Result<String, DshError> {
        let mut url = reqwest::Url::parse(&join_url(&self.base_url, "connect"))
            .map_err(|e| DshError::Other(format!("服务器地址无效：{e}")))?;
        url.query_pairs_mut().append_pair("token", &self.token).append_pair("interactions", "answer");
        let req = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json, text/html;q=0.9, */*;q=0.1")
            .timeout(Duration::from_secs(15));
        let resp = self.apply_basic(req).send().await.map_err(|e| network_error(&e, &self.base_url))?;
        let status = resp.status();
        if status.is_redirection() || status.is_success() {
            let cookies = collect_set_cookies(resp.headers());
            if cookies.is_empty() {
                return Err(DshError::Auth(
                    "DSH 接受了连接请求但没有签发会话 Cookie：请确认令牌有效且地址指向 DSH Web".to_string(),
                ));
            }
            if !has_dsh_auth_cookie(&cookies) {
                return Err(DshError::Other(
                    "该地址不是 DSH Web 服务：/connect 未返回 dsh-auth-* 会话 Cookie（可能只是普通网站、反向代理或 DeepSeek 平台）。DSH 需填写 dsh web 启动地址；DeepSeek 官方 API 请改用 config.toml [[providers]]（base_url=https://api.deepseek.com/v1 + api_key）。"
                        .to_string(),
                ));
            }
            return Ok(cookies);
        }
        let body = resp.text().await.unwrap_or_default();
        let snippet = short_text(&body, 160);
        match status {
            StatusCode::UNAUTHORIZED => {
                Err(DshError::Auth("用户名/密码错误，或 API 令牌无效（/connect 返回 401）".to_string()))
            }
            StatusCode::FORBIDDEN => Err(DshError::Auth(
                "服务器拒绝了连接（HTTP 403）：请检查用户名/密码，以及 DSH 的 Host/可信代理设置".to_string(),
            )),
            StatusCode::BAD_REQUEST => Err(DshError::Other(format!(
                "DSH /connect 拒绝了参数（HTTP 400）：{snippet}。请确认地址是 DSH Web 服务"
            ))),
            StatusCode::NOT_FOUND => Err(DshError::Other(
                "该地址没有 DSH 的 /connect 接口（HTTP 404）：请检查地址或反向代理路径前缀".to_string(),
            )),
            other => Err(DshError::Other(format!("DSH /connect 返回 HTTP {other}：{snippet}"))),
        }
    }

    async fn ensure_cookie(&self) -> Result<String, DshError> {
        let mut guard = self.cookie.lock().await;
        if let Some(cookie) = guard.as_ref() {
            return Ok(cookie.clone());
        }
        let cookie = self.exchange_token().await?;
        *guard = Some(cookie.clone());
        Ok(cookie)
    }

    pub async fn reset_connection(&self) {
        *self.cookie.lock().await = None;
    }

    /// 为转发事件流（`$events`）单独握手获得一个新的 API Cookie/Peer，避免与 RPC 连接互相影响。
    pub async fn fresh_cookie(&self) -> Result<String, DshError> {
        self.exchange_token().await
    }

    /// 转发事件流的 WebSocket 地址：`ws(s)://{host}{prefix}/api/remote.mux`。
    pub fn event_stream_url(&self) -> Result<String, DshError> {
        let mut url = reqwest::Url::parse(&join_url(&self.base_url, "api/remote.mux"))
            .map_err(|e| DshError::Other(format!("DSH 地址无效：{e}")))?;
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme).map_err(|_| DshError::Other("无法生成 WebSocket 地址".to_string()))?;
        Ok(url.to_string())
    }

    /// 调用一个 Connection RPC。`args` 是 Typert 网关的具名参数对象。
    pub async fn rpc(&self, endpoint: &str, args: Value) -> Result<Value, DshError> {
        let mut retried = false;
        loop {
            let cookie = self.ensure_cookie().await?;
            let rpc_id = uuid::Uuid::new_v4().to_string();
            let url = join_url(&self.base_url, &format!("api/{endpoint}"));
            let message = json!({
                "type": "client-request",
                "rpcId": rpc_id,
                "method": endpoint,
                "payload": { "args": args },
            });
            let req = self
                .http
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .header(reqwest::header::ACCEPT, "application/json")
                .header(COOKIE, &cookie)
                .timeout(self.rpc_timeout)
                .json(&message);
            let resp = self.apply_basic(req).send().await.map_err(|e| network_error(&e, &self.base_url))?;
            let status = resp.status();
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                if !retried {
                    retried = true;
                    *self.cookie.lock().await = None;
                    continue;
                }
                return Err(if status == StatusCode::FORBIDDEN {
                    DshError::Auth(format!(
                        "DSH 拒绝了 {endpoint}（HTTP 403）：请检查 HTTP Basic Auth 与服务器信任配置"
                    ))
                } else {
                    DshError::Auth(format!("DSH 拒绝了 {endpoint}（HTTP 401）：API 令牌或会话 Cookie 已失效"))
                });
            }
            let text = resp.text().await.map_err(|e| DshError::Network(format!("读取 DSH 响应失败：{e}")))?;
            if !status.is_success() {
                let hint = if status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED {
                    "；请确认地址是 DSH Web 服务（不是普通网站或 DeepSeek 开放平台；DeepSeek API 请用 [[providers]]）"
                } else {
                    ""
                };
                return Err(DshError::Other(format!(
                    "DSH {endpoint} 返回 HTTP {}：{}{hint}",
                    status.as_u16(),
                    short_text(&text, 180)
                )));
            }
            let envelope: Value = serde_json::from_str(&text).map_err(|e| {
                DshError::Protocol(format!("解析 {endpoint} 响应失败：{e}（{}）", short_text(&text, 120)))
            })?;
            return parse_rpc_envelope(&envelope, &rpc_id);
        }
    }

    /// 使用指定 Cookie 调用 Connection RPC（用于转发事件流同一 Peer 回传结果）。
    pub async fn rpc_with_cookie(
        &self,
        cookie: &str,
        endpoint: &str,
        args: Value,
    ) -> Result<Value, DshError> {
        let rpc_id = uuid::Uuid::new_v4().to_string();
        let url = join_url(&self.base_url, &format!("api/{endpoint}"));
        let message = json!({
            "type": "client-request",
            "rpcId": rpc_id,
            "method": endpoint,
            "payload": { "args": args },
        });
        let req = self
            .http
            .post(&url)
            .header(CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "application/json")
            .header(COOKIE, cookie)
            .timeout(self.rpc_timeout)
            .json(&message);
        let resp = self.apply_basic(req).send().await.map_err(|e| network_error(&e, &self.base_url))?;
        let status = resp.status();
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(DshError::Auth(format!(
                "DSH 拒绝了 {endpoint}（HTTP {}）：事件流 Cookie 已失效或缺少 answer 权限",
                status.as_u16()
            )));
        }
        let text = resp.text().await.map_err(|e| DshError::Network(format!("读取 DSH 响应失败：{e}")))?;
        if !status.is_success() {
            let hint = if status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED {
                "；请确认地址是 DSH Web 服务（不是普通网站或 DeepSeek 开放平台；DeepSeek API 请用 [[providers]]）"
            } else {
                ""
            };
            return Err(DshError::Other(format!(
                "DSH {endpoint} 返回 HTTP {}：{}{hint}",
                status.as_u16(),
                short_text(&text, 180)
            )));
        }
        let envelope: Value = serde_json::from_str(&text).map_err(|e| {
            DshError::Protocol(format!("解析 {endpoint} 响应失败：{e}（{}）", short_text(&text, 120)))
        })?;
        parse_rpc_envelope(&envelope, &rpc_id)
    }

    /// 强制重新握手，并验证令牌可以列出会话与模型目录。
    pub async fn verify_login(&self) -> Result<DshVerifyInfo, DshError> {
        self.reset_connection().await;
        let _ = self.ensure_cookie().await?;
        let catalog = self.model_catalog().await?;
        let sessions = self.list_sessions().await?;
        Ok(DshVerifyInfo {
            session_count: sessions.len(),
            model_count: catalog.model_count(),
            provider_count: catalog.groups.len(),
            default_model: catalog.first_valid_selection(),
        })
    }

    pub async fn list_sessions(&self) -> Result<Vec<DshSessionSummary>, DshError> {
        let value = self.rpc("session/list", json!({ "_request": {} })).await?;
        Ok(parse_sessions(&value))
    }

    pub async fn model_catalog(&self) -> Result<DshModelCatalog, DshError> {
        let value = self.rpc("session/modelCatalog", json!({})).await?;
        Ok(parse_catalog(&value))
    }

    pub async fn create_session(&self, cwd: Option<&str>) -> Result<DshCreatedSession, DshError> {
        let mut request = Map::new();
        if let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
            request.insert("cwd".to_string(), Value::String(cwd.to_string()));
        }
        let value = self.rpc("session/create", json!({ "request": Value::Object(request) })).await?;
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| DshError::Protocol("session/create 未返回 sessionId".to_string()))?
            .to_string();
        Ok(DshCreatedSession {
            session_id,
            agent_preset: value.get("agentPreset").and_then(Value::as_str).map(ToString::to_string),
        })
    }

    pub async fn select_model(
        &self,
        session_id: &str,
        selection: &DshModelSelection,
    ) -> Result<DshModelSelection, DshError> {
        let mut request = Map::new();
        request.insert("sessionId".to_string(), Value::String(session_id.to_string()));
        request.insert("provider".to_string(), Value::String(selection.provider.clone()));
        request.insert("model".to_string(), Value::String(selection.model.clone()));
        if let Some(effort) = &selection.reasoning_effort
            && !effort.is_empty()
        {
            request.insert("reasoningEffort".to_string(), Value::String(effort.clone()));
        }
        let value = self.rpc("session/selectModel", json!({ "request": Value::Object(request) })).await?;
        Ok(value.get("selected").and_then(DshModelSelection::parse).unwrap_or_else(|| selection.clone()))
    }

    pub async fn prompt(&self, session_id: &str, text: &str) -> Result<(), DshError> {
        let request = json!({
            "requestId": uuid::Uuid::new_v4().to_string(),
            "sessionId": session_id,
            "mode": "queue",
            "content": [{ "type": "text", "text": text }],
        });
        let value = self.rpc("session/prompt", json!({ "request": request })).await?;
        if value.get("accepted").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(DshError::Protocol("session/prompt 未确认 accepted=true".to_string()))
        }
    }

    pub async fn state(&self, session_id: &str) -> Result<DshRunState, DshError> {
        let value = self.rpc("session/state", json!({ "request": { "sessionId": session_id } })).await?;
        Ok(parse_run_state(&value))
    }

    pub async fn cancel(&self, session_id: &str) -> Result<(), DshError> {
        let value = self.rpc("session/cancel", json!({ "request": { "sessionId": session_id } })).await?;
        if value.get("accepted").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(DshError::Protocol("session/cancel 未确认 accepted=true".to_string()))
        }
    }

    pub async fn events(&self, session_id: &str, max_messages: u32) -> Result<DshEventsPage, DshError> {
        let value = self
            .rpc(
                "session/events",
                json!({
                    "request": {
                        "address": { "kind": "session", "sessionId": session_id },
                        "maxMessages": max_messages.max(1),
                    }
                }),
            )
            .await?;
        Ok(parse_events_page(&value))
    }

    /// 读取 DSH 主机允许选择的权限预设目录。
    pub async fn permission_catalog(&self) -> Result<DshPermissionCatalog, DshError> {
        let value = self.rpc("permissionPresets/catalog", json!({})).await?;
        Ok(parse_permission_catalog(&value))
    }

    /// 通过 `/permission <preset>` 命令为指定 DSH 会话设置权限预设。
    pub async fn set_permission_preset(&self, session_id: &str, preset: &str) -> Result<(), DshError> {
        let preset = preset.trim();
        if preset.is_empty() {
            return Err(DshError::Other("权限预设不能为空".to_string()));
        }
        let line = format!("/permission {preset}");
        let value = self
            .rpc(
                "commands/execute",
                json!({
                    "agentId": session_id,
                    "line": line,
                    "submittedAttachments": [],
                }),
            )
            .await?;
        match value.pointer("/result/kind").and_then(Value::as_str) {
            Some("success") => Ok(()),
            Some(other) => {
                let text = value.pointer("/result/text").and_then(Value::as_str).unwrap_or(other);
                Err(DshError::Other(format!("设置权限预设失败：{text}")))
            }
            None => Ok(()),
        }
    }

    /// 回应一个 Host 转发给 Client 的 waterfall 事件（例如审批 `approval/request`）。
    /// `outcome` 例如 `{"kind":"result","value":"allowed-once"}` 或 `{"kind":"result","value":"rejected"}`。
    pub async fn resolve_forwarded_event(
        &self,
        cookie: &str,
        client_id: &str,
        event_id: &str,
        outcome: Value,
    ) -> Result<(), DshError> {
        self.rpc_with_cookie(
            cookie,
            "$events/result",
            json!({
                "clientId": client_id,
                "eventId": event_id,
                "outcome": outcome,
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn rename(&self, session_id: &str, title: &str) -> Result<(), DshError> {
        let value = self
            .rpc("session/rename", json!({ "request": { "sessionId": session_id, "title": title } }))
            .await?;
        if value.get("title").and_then(Value::as_str).is_some() {
            Ok(())
        } else {
            Err(DshError::Protocol("session/rename 响应异常".into()))
        }
    }

    /// 读取 DSH 主机账号状态（是否存有 DeepSeek 账号凭据、用量/充值链接）。
    pub async fn account_state(&self) -> Result<Value, DshError> {
        self.rpc("account/getState", json!({})).await
    }

    /// 读取 DSH 主机账号资料（未登录或凭据不可用时返回 None）。
    /// 启动 DeepSeek 账号浏览器登录（DSH Web 提供 /oauth/callback 回调）；返回初始状态/授权链接。
    pub async fn start_account_sign_in(&self) -> Result<DshAccountSignIn, DshError> {
        let value = self
            .rpc(
                "account/startSignIn",
                json!({
                    "client": account_client_metadata(),
                    "callbackOrigin": self.base_url,
                    "loginSource": "web",
                }),
            )
            .await?;
        Ok(DshAccountSignIn::parse(&value))
    }

    /// 查询 DeepSeek 账号网页登录尝试状态。
    pub async fn account_sign_in_state(&self) -> Result<DshAccountSignIn, DshError> {
        let value = self.account_state().await?;
        Ok(DshAccountSignIn::parse(&value))
    }

    /// 取消指定的账号登录尝试（尽力而为）。
    pub async fn cancel_account_sign_in(&self, attempt_id: &str) -> Result<(), DshError> {
        self.rpc("account/cancelSignIn", json!({ "attemptId": attempt_id })).await?;
        Ok(())
    }

    /// 读取 DSH 主机账号资料（未登录或凭据不可用时返回 None）。
    pub async fn account_profile(&self) -> Result<Option<Value>, DshError> {
        let value = self.rpc("account/getProfile", json!({ "client": account_client_metadata() })).await?;
        if value.is_null() { Ok(None) } else { Ok(Some(value)) }
    }

    /// 读取 DSH 主机账号余额（未登录或凭据不可用时返回 None）。
    pub async fn account_balance(&self) -> Result<Option<Value>, DshError> {
        let value = self.rpc("account/getBalance", json!({ "client": account_client_metadata() })).await?;
        if value.is_null() { Ok(None) } else { Ok(Some(value)) }
    }

    /// 汇总账号资料与余额供“用量与余额”面板展示。任何账号接口失败都以说明字段返回，不抛出致命错误。
    pub async fn account_info(&self) -> DshAccountInfo {
        let mut info = DshAccountInfo::default();
        let state = match self.account_state().await {
            Ok(v) => v,
            Err(e) => {
                info.note = Some(format!("当前 DSH 部署未提供账号接口：{e}"));
                return info;
            }
        };
        info.signed_in = state.get("status").and_then(Value::as_str) == Some("credential-stored");
        info.usage_url = state.pointer("/links/usageUrl").and_then(Value::as_str).map(ToString::to_string);
        info.topup_url = state.pointer("/links/topUpUrl").and_then(Value::as_str).map(ToString::to_string);
        if !info.signed_in {
            info.note = Some(
                "在线 DSH 未登录 DeepSeek 账号（仅使用 API key 或本地模型时无法读取账号余额）".to_string(),
            );
            return info;
        }
        match self.account_profile().await {
            Ok(Some(profile)) => {
                if profile.get("status").and_then(Value::as_str) == Some("ready") {
                    info.profile_name =
                        profile.pointer("/value/name").and_then(Value::as_str).map(ToString::to_string);
                    info.contact =
                        profile.pointer("/value/contact").and_then(Value::as_str).map(ToString::to_string);
                }
            }
            Ok(None) => {
                info.note = Some("账号凭据不可用或已过期，无法读取资料与余额".to_string());
                return info;
            }
            Err(e) => {
                info.note = Some(format!("账号资料查询失败：{e}"));
            }
        }
        match self.account_balance().await {
            Ok(Some(balance)) => {
                if balance.get("status").and_then(Value::as_str) == Some("ready") {
                    info.normal_wallets = parse_wallets(balance.get("value"));
                    info.bonus_wallets = parse_wallets(balance.get("bonusWallets"));
                    if info.normal_wallets.is_empty() && info.bonus_wallets.is_empty() {
                        info.note = Some("余额响应为空".to_string());
                    }
                } else {
                    info.note = Some("DSH 账号余额查询失败（凭据可能已过期）".to_string());
                }
            }
            Ok(None) => {
                info.note = Some("账号凭据不可用或已过期，无法读取余额".to_string());
            }
            Err(e) => {
                info.note = Some(format!("当前 DSH 部署未提供余额查询：{e}"));
            }
        }
        info
    }

    /// 读取一个会话最近的消息与运行状态。
    pub async fn load_session(
        &self,
        session_id: &str,
        max_messages: u32,
    ) -> Result<DshLoadedSession, DshError> {
        let page = self.events(session_id, max_messages).await?;
        let state = self.state(session_id).await.unwrap_or_default();
        Ok(DshLoadedSession {
            session_id: session_id.to_string(),
            messages: messages_from_dsh_events(&page.records),
            state,
            cursor: page.cursor,
        })
    }

    /// 发送一条 prompt，并轮询直到本回合完成（或超时/出错）。状态变化通过 `on_update` 回报。
    pub async fn run_prompt_turn<F>(
        self: &Arc<Self>,
        session_id: &str,
        text: &str,
        poll_interval: Duration,
        wait_timeout: Duration,
        mut on_update: F,
    ) -> Result<(), DshError>
    where
        F: FnMut(DshTurnUpdate),
    {
        let baseline = self.state(session_id).await?.cursor;
        self.prompt(session_id, text).await?;

        let started = Instant::now();
        let mut last_cursor: Option<u64> = None;
        let mut last_pending: Option<Vec<String>> = None;
        let mut idle_ticks = 0u32;
        let mut last_messages: Vec<Message> = Vec::new();

        loop {
            if started.elapsed() > wait_timeout {
                return Err(DshError::Other(format!(
                    "等待在线 DSH 完成超时（{} 秒）。可在 DSH Web 中查看会话，或在 RMAT 中按 Esc 取消。",
                    wait_timeout.as_secs()
                )));
            }
            let state = self.state(session_id).await?;
            let cursor_changed = last_cursor != Some(state.cursor);
            let pending_changed = last_pending.as_ref() != Some(&state.pending_input);
            let mut fetched = false;

            if cursor_changed || pending_changed || last_cursor.is_none() {
                let page = self.events(session_id, 32).await?;
                last_messages = messages_from_dsh_events(&page.records);
                fetched = true;
                on_update(DshTurnUpdate {
                    messages: last_messages.clone(),
                    state: state.clone(),
                    title: None,
                    finished: false,
                });
            }
            last_cursor = Some(state.cursor);
            last_pending = Some(state.pending_input.clone());

            if state.is_idle() && state.pending_input.is_empty() {
                if state.cursor > baseline {
                    if !fetched {
                        let page = self.events(session_id, 32).await?;
                        last_messages = messages_from_dsh_events(&page.records);
                    }
                    on_update(DshTurnUpdate { messages: last_messages, state, title: None, finished: true });
                    return Ok(());
                }
                idle_ticks += 1;
                if idle_ticks >= 8 {
                    if !fetched {
                        let page = self.events(session_id, 32).await?;
                        last_messages = messages_from_dsh_events(&page.records);
                    }
                    on_update(DshTurnUpdate { messages: last_messages, state, title: None, finished: true });
                    return Ok(());
                }
            } else {
                idle_ticks = 0;
            }
            tokio::time::sleep(poll_interval).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn parses_account_sign_in_attempt() {
        let value = json!({
            "status": "signed-out",
            "links": {"usageUrl": "https://platform.deepseek.com/usage", "topUpUrl": "https://platform.deepseek.com/top_up"},
            "attempt": {
                "id": "attempt-1",
                "phase": "waiting-browser",
                "authorizeUrl": "https://platform.deepseek.com/dsh/authorize?authorize_id=x",
                "expiresAt": 123456,
                "errorCode": "expired"
            }
        });
        let parsed = DshAccountSignIn::parse(&value);
        assert_eq!(parsed.attempt_id.as_deref(), Some("attempt-1"));
        assert_eq!(parsed.phase.as_deref(), Some("waiting-browser"));
        assert_eq!(parsed.expires_at, Some(123456));
        assert_eq!(parsed.error_code.as_deref(), Some("expired"));
        assert!(!parsed.signed_in);
        assert!(
            parsed
                .authorize_url
                .as_deref()
                .is_some_and(|u| u.contains("platform.deepseek.com/dsh/authorize"))
        );
    }

    #[test]
    fn dsh_auth_cookie_must_be_dsh_auth_prefixed() {
        assert!(has_dsh_auth_cookie("dsh-auth-example=v2.abc.def; Path=/; HttpOnly"));
        assert!(has_dsh_auth_cookie("foo=bar; dsh-auth-127-0-0-1=xyz"));
        assert!(!has_dsh_auth_cookie("HWWAFSESID=abc; HWWAFSESTIME=123"));
        assert!(!has_dsh_auth_cookie("sessionid=abc"));
        assert!(!has_dsh_auth_cookie(""));
    }

    #[test]
    fn selection_roundtrips_config_string() {
        let s = DshModelSelection::parse_config("strata-local/qwen4-35b-a3b-compact").unwrap();
        assert_eq!(s.provider, "strata-local");
        assert_eq!(s.model, "qwen4-35b-a3b-compact");
        assert_eq!(s.to_config_string(), "strata-local/qwen4-35b-a3b-compact");
        let s = DshModelSelection::parse_config("deepseek-account/deepseek-v4-pro@max").unwrap();
        assert_eq!(s.reasoning_effort.as_deref(), Some("max"));
        assert_eq!(s.to_config_string(), "deepseek-account/deepseek-v4-pro@max");
        assert!(DshModelSelection::parse_config("invalid").is_none());
    }

    #[test]
    fn collects_cookie_pairs_from_set_cookie_headers() {
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("dsh-auth-abc=v2.sig; Max-Age=100; Path=/; HttpOnly"),
        );
        headers.append(SET_COOKIE, HeaderValue::from_static("other=1; Path=/"));
        assert_eq!(collect_set_cookies(&headers), "dsh-auth-abc=v2.sig; other=1");
    }

    #[test]
    fn parses_sessions_skipping_subagents() {
        let value = json!({"items": [
            {"sessionId":"s1","updatedAt":20,"cwd":"/work","running":false,"projections":{"kind":"cached","asOfSeq":3,"values":{"title":"修复登录","modelSelection":{"next":{"provider":"deepseek-official","model":"deepseek-flash","reasoningEffort":"high"}}}}},
            {"sessionId":"s2","updatedAt":30,"origin":"subagent","projections":{"values":{"title":"child"}}},
            {"sessionId":"s3","updatedAt":10,"blank":true,"projections":{"values":{}}}
        ]});
        let sessions = parse_sessions(&value);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, "s1");
        assert_eq!(sessions[0].title, "修复登录");
        assert_eq!(sessions[0].model.as_ref().unwrap().model, "deepseek-flash");
        assert_eq!(sessions[1].title, "未命名会话");
    }

    #[test]
    fn parses_model_catalog_with_reasoning() {
        let value = json!({
            "default":{"provider":"deepseek-official","model":"deepseek-flash","reasoningEffort":"high"},
            "routableProviders":["deepseek-official","strata-local"],
            "groups":[{"id":"strata-local","name":"Strata 本地","models":[{"id":"qwen4-35b-a3b-compact","name":"Qwen4","description":"本地"}]},
                      {"id":"deepseek-official","name":"DeepSeek","models":[{"id":"deepseek-flash","name":"Flash","reasoning":{"efforts":[{"id":"off"},{"id":"high"}],"defaultEffort":"high"}}]}],
            "failures":[{"id":"broken","name":"Broken","message":"no key"}]
        });
        let c = parse_catalog(&value);
        assert_eq!(c.model_count(), 2);
        assert_eq!(c.default.model, "deepseek-flash");
        assert_eq!(c.groups[0].name, "Strata 本地");
        assert_eq!(c.groups[1].models[0].efforts, vec!["off", "high"]);
        assert_eq!(c.failures.len(), 1);
        assert!(c.find("strata-local", "qwen4-35b-a3b-compact").is_some());
    }

    #[test]
    fn parses_token_usage_and_wallets() {
        let usage = DshTokenUsage::parse(&json!({
            "uncachedInputTokens": 100, "outputTokens": 20, "cacheReadTokens": 900, "cacheWriteTokens": 5
        }))
        .unwrap();
        assert_eq!(usage.input_total(), 1005);
        assert_eq!(usage.total(), 1025);
        let value = json!({"items": [{"sessionId":"s1","updatedAt":1,"projections":{"values":{"title":"t","tokenUsage":{"uncachedInputTokens":10,"outputTokens":5,"cacheReadTokens":20,"cacheWriteTokens":0}}}}]});
        let sessions = parse_sessions(&value);
        let u = sessions[0].token_usage.as_ref().unwrap();
        assert_eq!(u.total(), 35);

        let wallets = parse_wallets(Some(&json!([
            {"currency":"CNY","balance":"12.34"},
            {"currency":"USD","balance":"1.00"}
        ])));
        assert_eq!(wallets.len(), 2);
        assert_eq!(wallets[0].currency, "CNY");
        assert_eq!(wallets[0].balance, "12.34");
        let meta = account_client_metadata();
        assert!(meta["version"].is_string());
        assert_eq!(meta["locale"], "zh-CN");
        assert!(meta["timezoneOffsetSeconds"].is_i64());
    }

    #[test]
    fn parses_rpc_envelopes() {
        let ok = json!({"type":"server-response","rpcId":"r1","result":{"ok":true,"value":{"x":1}}});
        assert_eq!(parse_rpc_envelope(&ok, "r1").unwrap()["x"], 1);
        let mismatch = parse_rpc_envelope(&ok, "r2").unwrap_err();
        assert!(matches!(mismatch, DshError::Protocol(_)));
        let failed = json!({"type":"server-response","rpcId":"r1","result":{"ok":false,"error":{"code":"gateway/bad-request","message":"bad","details":{}}}});
        let err = parse_rpc_envelope(&failed, "r1").unwrap_err();
        assert!(matches!(err, DshError::Rpc { ref code, .. } if code == "gateway/bad-request"));
        let wrong_type = json!({"type":"event","rpcId":"r1","result":{"ok":true}});
        assert!(parse_rpc_envelope(&wrong_type, "r1").is_err());
    }

    #[test]
    fn parses_run_state_and_events_page() {
        let state = parse_run_state(
            &json!({"cursor":21,"active":true,"running":false,"queue":[],"pendingInput":["approval"]}),
        );
        assert_eq!(state.cursor, 21);
        assert!(state.is_idle());
        assert_eq!(state.pending_input, vec!["approval"]);
        let page = parse_events_page(&json!({"cursor":9,"records":[{"type":"event"}],"hasMore":false}));
        assert_eq!(page.cursor, 9);
        assert_eq!(page.records.len(), 1);
    }

    #[test]
    fn builds_client_and_rejects_missing_token() {
        let mut account =
            DshAccount { url: "http://127.0.0.1:9/".into(), token: "".into(), ..Default::default() };
        assert!(matches!(DshClient::new(&account, 10), Err(DshError::Auth(_))));
        account.token = "secret".into();
        let client = DshClient::new(&account, 10).unwrap();
        assert_eq!(client.base_url(), "http://127.0.0.1:9");
        assert!(!format!("{client:?}").contains("secret"));
    }

    #[test]
    fn parses_permission_catalog_and_session_permission_projection() {
        let catalog = parse_permission_catalog(&json!({
            "options": [
                {"value":"read-only","name":"read-only"},
                {"value":"workspace-write","name":"workspace-write"},
                {"value":"danger-full-access","name":"danger-full-access"}
            ],
            "defaultPreset": "workspace-write"
        }));
        assert_eq!(catalog.option_values(), vec!["read-only", "workspace-write", "danger-full-access"]);
        assert_eq!(catalog.default_preset, "workspace-write");
        assert_eq!(catalog.find("read-only").unwrap().name, "只读");
        let fallback = parse_permission_catalog(&json!({}));
        assert_eq!(fallback.option_values().len(), 3);
        assert!(fallback.note.is_some());
        let sessions = parse_sessions(&json!({
            "items": [{
                "sessionId": "s1", "updatedAt": 1,
                "projections": {"values": {"title": "T", "permissions": {"currentValue": "read-only"}}}
            }]
        }));
        assert_eq!(sessions[0].permission.as_deref(), Some("read-only"));
        let custom = parse_permission_catalog(&json!({
            "options": [{"value": "custom-x", "name": "X"}], "defaultPreset": "custom-x"
        }));
        assert_eq!(custom.option_values(), vec!["custom-x"]);
    }
    #[test]
    fn selects_deepseek_account_model_only_when_routable_and_healthy() {
        let catalog = DshModelCatalog {
            default: DshModelSelection::default(),
            routable_providers: vec!["deepseek-account".into()],
            groups: vec![DshModelGroup {
                id: "deepseek-account".into(),
                name: "DeepSeek 账号".into(),
                models: vec![DshModel {
                    id: "deepseek-chat".into(),
                    name: "DeepSeek Chat".into(),
                    description: None,
                    efforts: Vec::new(),
                    default_effort: Some("high".into()),
                }],
            }],
            failures: Vec::new(),
        };
        let (selection, label) = select_deepseek_account_model(&catalog).unwrap();
        assert_eq!(selection.provider, "deepseek-account");
        assert_eq!(selection.model, "deepseek-chat");
        assert_eq!(selection.reasoning_effort.as_deref(), Some("high"));
        assert!(label.contains("DeepSeek 账号"));
        let mut unroutable = catalog.clone();
        unroutable.routable_providers = vec!["other-provider".into()];
        assert!(select_deepseek_account_model(&unroutable).unwrap_err().contains("可路由"));
        let mut failed = catalog.clone();
        failed.failures = vec!["deepseek-account: credential expired".into()];
        assert!(select_deepseek_account_model(&failed).unwrap_err().contains("不可用"));
        let mut missing = catalog.clone();
        missing.groups.clear();
        assert!(select_deepseek_account_model(&missing).unwrap_err().contains("未找到 DeepSeek 账号"));
    }
}
