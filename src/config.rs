//! 配置、路径、凭据与 URL 规整。
//!
//! 配置位于 `~/.config/rmat/config.toml`（可用 `RMAT_CONFIG_DIR` 覆盖），
//! 在线 DSH 的账号凭据单独存放在 `dsh_account.toml`（0600 权限），
//! 本地会话与输入历史位于 `~/.local/share/rmat`（可用 `RMAT_DATA_DIR` 覆盖）。

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 后端：内置本地 Strata、内置在线 DSH，或一个 OpenAI 兼容的自定义模型提供方。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum BackendKind {
    #[default]
    Strata,
    Dsh,
    Provider(String),
}

impl BackendKind {
    pub fn provider(id: impl Into<String>) -> Self {
        BackendKind::Provider(id.into().trim().to_ascii_lowercase())
    }

    pub fn is_provider(&self) -> bool {
        matches!(self, BackendKind::Provider(_))
    }

    pub fn provider_id(&self) -> Option<&str> {
        match self {
            BackendKind::Provider(id) => Some(id.as_str()),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self {
            BackendKind::Strata => "本地 Strata".to_string(),
            BackendKind::Dsh => "在线 DSH".to_string(),
            BackendKind::Provider(id) => format!("模型提供方 {id}"),
        }
    }

    pub fn short_label(&self) -> String {
        match self {
            BackendKind::Strata => "Strata".to_string(),
            BackendKind::Dsh => "DSH".to_string(),
            BackendKind::Provider(id) => id.clone(),
        }
    }

    /// 持久化与比较用的稳定键：`strata` / `dsh` / `provider:<id>`。
    pub fn key(&self) -> String {
        match self {
            BackendKind::Strata => "strata".to_string(),
            BackendKind::Dsh => "dsh".to_string(),
            BackendKind::Provider(id) => format!("provider:{id}"),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "strata" | "local" | "本地" => Some(BackendKind::Strata),
            "dsh" | "online" | "在线" => Some(BackendKind::Dsh),
            _ => {
                let id = lower.strip_prefix("provider:").unwrap_or(lower.as_str());
                if valid_provider_id(id) { Some(BackendKind::Provider(id.to_string())) } else { None }
            }
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.key())
    }
}

impl Serialize for BackendKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.key())
    }
}

impl<'de> Deserialize<'de> for BackendKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        BackendKind::parse(&raw).ok_or_else(|| D::Error::custom(format!("未知后端：{raw}")))
    }
}

pub fn valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && id != "strata"
        && id != "dsh"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    /// 在线模型（OpenAI 兼容 API，如 DeepSeek 官方、OpenAI、OpenRouter 等）。
    #[default]
    Online,
    /// 本地运行的 OpenAI 兼容服务（Ollama、LM Studio、vLLM、llama.cpp 等）。
    Local,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Online => "在线模型",
            ProviderKind::Local => "本地模型",
        }
    }
}

/// 自定义模型提供方（OpenAI 兼容 `/v1/chat/completions`、`/v1/models`）。
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    /// 唯一标识（小写字母、数字、`-`、`_`）。
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    /// API key（0600 配置文件中）；也可用 `api_key_env` 指向环境变量。
    pub api_key: String,
    pub api_key_env: String,
    /// 手动列出的模型；与 `/v1/models` 返回结果合并。
    pub models: Vec<String>,
    pub default_model: String,
    /// 可选余额查询地址。DeepSeek 官方地址会自动使用 `/user/balance`。
    pub balance_url: String,
    pub enabled: bool,
    #[serde(default)]
    pub start_command: String,
    #[serde(default)]
    pub stop_command: String,
    #[serde(default)]
    pub restart_command: String,
    #[serde(default)]
    pub model_dir: String,
    /// 本地服务在线查找/下载模型的命令模板（支持 {model} 占位符；留空使用内置默认/需配置）。
    #[serde(default)]
    pub download_command: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: ProviderKind::Online,
            base_url: String::new(),
            api_key: String::new(),
            api_key_env: String::new(),
            models: Vec::new(),
            default_model: String::new(),
            balance_url: String::new(),
            enabled: true,
            start_command: String::new(),
            stop_command: String::new(),
            restart_command: String::new(),
            model_dir: String::new(),
            download_command: String::new(),
        }
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("api_key", &if self.api_key.is_empty() { "" } else { "<redacted>" })
            .field("api_key_env", &self.api_key_env)
            .field("models", &self.models)
            .field("default_model", &self.default_model)
            .field("enabled", &self.enabled)
            .finish()
    }
}

impl ProviderConfig {
    pub fn effective_name(&self) -> String {
        if self.name.trim().is_empty() { self.id.clone() } else { self.name.trim().to_string() }
    }

    pub fn resolved_api_key(&self) -> String {
        if !self.api_key.trim().is_empty() {
            self.api_key.trim().to_string()
        } else if !self.api_key_env.trim().is_empty() {
            std::env::var(self.api_key_env.trim()).unwrap_or_default().trim().to_string()
        } else {
            String::new()
        }
    }

    pub fn masked_api_key(&self) -> String {
        let key = self.resolved_api_key();
        if key.is_empty() { "(未设置)".to_string() } else { mask_secret(&key) }
    }

    pub fn is_deepseek(&self) -> bool {
        reqwest::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
            .is_some_and(|h| h == "api.deepseek.com" || h.ends_with(".deepseek.com"))
    }

    pub fn has_balance_source(&self) -> bool {
        self.kind == ProviderKind::Online && (!self.balance_url.trim().is_empty() || self.is_deepseek())
    }

    /// 返回配置错误描述（合法时返回 None）。
    pub fn validate(&self) -> Option<String> {
        if !valid_provider_id(&self.id) {
            return Some(format!(
                "提供方 id `{}` 非法：需为小写字母/数字/-/_（1–32 字符），且不能是 strata 或 dsh",
                self.id
            ));
        }
        if self.base_url.trim().is_empty() {
            return Some(format!("提供方 `{}` 缺少 base_url", self.id));
        }
        if normalize_server_url(&self.base_url).is_err() {
            return Some(format!("提供方 `{}` 的 base_url 无效：{}", self.id, self.base_url));
        }
        None
    }
}

/// 模型请求参数。默认 `auto = true`：RMAT 启动时按当前硬件推荐值自动填写；手动修改后变为手动模式。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelParams {
    pub auto: bool,
    pub temperature: f32,
    pub top_p: f32,
    /// 0 表示不发送 top_k；Strata 本地模型支持 1–64。
    pub top_k: u32,
    pub max_tokens: u32,
    /// 上下文预算（prompt + 历史的 token 估算上限）。
    pub context_budget: u32,
    /// Strata 思考强度：`auto`、`off`、`low`、`high`、`xhigh`。
    pub reasoning_effort: String,
    /// Strata 思考预算 tokens；0 表示不限制（不发送）。
    pub reasoning_budget: u32,
}

impl Default for ModelParams {
    fn default() -> Self {
        Self {
            auto: true,
            temperature: 0.7,
            top_p: 0.9,
            top_k: 40,
            max_tokens: 2048,
            context_budget: 8192,
            reasoning_effort: "auto".to_string(),
            reasoning_budget: 0,
        }
    }
}

impl ModelParams {
    pub const EFFORTS: [&'static str; 5] = ["auto", "off", "low", "high", "xhigh"];

    pub fn clamp(&mut self) {
        self.temperature = (self.temperature.clamp(0.0, 2.0) * 100.0).round() / 100.0;
        self.top_p = (self.top_p.clamp(0.05, 1.0) * 100.0).round() / 100.0;
        self.top_k = self.top_k.min(64);
        self.max_tokens = self.max_tokens.clamp(64, 65_536);
        self.context_budget = self.context_budget.clamp(1024, 524_288);
        self.reasoning_budget = self.reasoning_budget.min(65_536);
        if !Self::EFFORTS.contains(&self.reasoning_effort.as_str()) {
            self.reasoning_effort = "auto".to_string();
        }
    }

    pub fn effective_reasoning_effort(&self) -> Option<&str> {
        let value = self.reasoning_effort.trim();
        if value.is_empty() || value == "auto" { None } else { Some(value) }
    }

    pub fn effort_label(&self) -> &str {
        match self.reasoning_effort.as_str() {
            "off" => "off（关闭思考）",
            "low" => "low（低）",
            "high" => "high（高）",
            "xhigh" => "xhigh（最高）",
            _ => "auto（模型默认）",
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "temp {:.2} · top_p {:.2} · top_k {} · max_tokens {} · 上下文 {} · 思考 {}",
            self.temperature,
            self.top_p,
            if self.top_k == 0 { "关".to_string() } else { self.top_k.to_string() },
            self.max_tokens,
            self.context_budget,
            if self.reasoning_effort == "auto" { "auto".to_string() } else { self.reasoning_effort.clone() }
        )
    }
}

/// 模型执行操作的权限范围（主要作用于会执行工具的在线 DSH 会话）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PermissionsConfig {
    /// DSH 权限预设：read-only / workspace-write / danger-full-access / auto，或主机自定义预设。
    pub dsh_preset: String,
    /// 工作区范围：新 DSH 会话的 cwd；留空使用 DSH 服务端默认工作目录。
    pub workspace: String,
    /// 审批请求处理策略：ask=弹窗询问；auto_allow=自动批准；auto_deny=自动拒绝。
    pub approval: String,
    /// 允许审批通过的工具类别：写入/修改文件。
    pub allow_write: bool,
    /// 允许审批通过的工具类别：执行命令。
    pub allow_exec: bool,
    /// 允许审批通过的工具类别：网络访问/检索。
    pub allow_network: bool,
    /// 允许审批通过的工具类别：其他工具。
    pub allow_other: bool,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            dsh_preset: "workspace-write".to_string(),
            workspace: String::new(),
            approval: "ask".to_string(),
            allow_write: true,
            allow_exec: true,
            allow_network: true,
            allow_other: true,
        }
    }
}

impl PermissionsConfig {
    pub const APPROVALS: [&'static str; 3] = ["ask", "auto_allow", "auto_deny"];
    pub const DEFAULT_PRESETS: [&'static str; 3] = ["read-only", "workspace-write", "danger-full-access"];

    pub fn normalize(&mut self) {
        self.dsh_preset = self.dsh_preset.trim().to_string();
        if self.dsh_preset.is_empty() {
            self.dsh_preset = "workspace-write".to_string();
        }
        self.workspace = self.workspace.trim().to_string();
        if !Self::APPROVALS.contains(&self.approval.as_str()) {
            self.approval = "ask".to_string();
        }
    }

    pub fn approval_label(&self) -> &'static str {
        match self.approval.as_str() {
            "auto_allow" => "自动批准",
            "auto_deny" => "自动拒绝",
            _ => "每次询问（弹窗确认）",
        }
    }

    pub fn approval_index(&self) -> usize {
        Self::APPROVALS.iter().position(|a| *a == self.approval).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct Config {
    pub general: GeneralConfig,
    pub strata: StrataConfig,
    pub dsh: DshConfig,
    pub ui: UiConfig,
    #[serde(default)]
    pub params: ModelParams,
    /// 本地模型上下文自动压缩（手动压缩命令 /compact 始终可用）。
    #[serde(default)]
    pub context: ContextConfig,
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    /// 模型工具执行权限默认值（DSH 权限预设、工作区范围、审批策略与工具类别开关）。
    #[serde(default)]
    pub permissions: PermissionsConfig,
    /// 按模型隔离的权限设置（键为 active_model_key，如 strata::<model> / dsh::<model> / provider:<id>::<model>）；
    /// 未在此表中的模型沿用 permissions 默认值。F2 服务设置可为任意检测到的模型设置权限，实时生效。
    #[serde(default)]
    pub model_permissions: std::collections::BTreeMap<String, PermissionsConfig>,
    /// 按模型隔离的可选参数覆盖（键为 active_model_key）；未设置时继承全局 [params]。
    #[serde(default)]
    pub model_params: std::collections::BTreeMap<String, ModelParams>,
    /// MCP（Model Context Protocol）外部工具服务器：通过 stdio 或 HTTP/SSE API 挂载。
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    /// 语音输入（Alt+←）：麦克风录音与系统转写后端（Superwhisper / Whisper / 自定义命令）。
    #[serde(default)]
    pub voice: VoiceConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ContextConfig {
    /// 本地模型请求前/完成后上下文达到阈值时自动压缩较早消息。
    pub auto_compact: bool,
    /// 自动压缩触发阈值：占提示预算（context_budget - max_tokens）的百分比（30–95）。
    pub auto_compact_threshold: u8,
    /// 压缩时默认保留最近消息条数（2–40；手动 /compact N 可单次覆盖）。
    pub keep_messages: usize,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self { auto_compact: true, auto_compact_threshold: 80, keep_messages: 6 }
    }
}

impl ContextConfig {
    pub fn normalize(&mut self) {
        self.auto_compact_threshold = self.auto_compact_threshold.clamp(30, 95);
        self.keep_messages = self.keep_messages.clamp(2, 40);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceConfig {
    /// 是否启用语音输入快捷键。
    pub enabled: bool,
    /// 转写后端：auto / superwhisper / whisper / command。
    pub backend: String,
    /// 自定义转写命令模板（stdout 输出文本，可使用 {audio} {language} {model}）。
    pub command: String,
    /// 自定义录音命令模板（输出原始 s16le PCM，可使用 {output} {sample_rate} {channels}）。
    pub record_command: String,
    /// 麦克风设备名（空为系统默认输入；arecord -D / ffmpeg alsa 设备）。
    pub device: String,
    /// Whisper 模型路径（使用 whisper-cli / whisper 后端时需要）。
    pub model: String,
    /// 识别语言（如 zh / en / auto；Superwhisper 使用其系统配置语言）。
    pub language: String,
    /// 录音中实时转写更新间隔（毫秒，0 表示只在停止时转写）。
    pub partial_interval_ms: u64,
    /// 录音采样率（Hz）。
    pub sample_rate: u32,
    /// 录音声道数。
    pub channels: u16,
    /// 单次转写超时（秒）。
    pub timeout_secs: u64,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            backend: "auto".to_string(),
            command: String::new(),
            record_command: String::new(),
            device: String::new(),
            model: String::new(),
            language: "zh".to_string(),
            partial_interval_ms: 1800,
            sample_rate: 16000,
            channels: 1,
            timeout_secs: 60,
        }
    }
}

impl VoiceConfig {
    pub fn normalize(&mut self) {
        self.backend = self.backend.trim().to_ascii_lowercase();
        if self.backend.is_empty() {
            self.backend = "auto".to_string();
        }
        self.command = self.command.trim().to_string();
        self.record_command = self.record_command.trim().to_string();
        self.device = self.device.trim().to_string();
        self.model = self.model.trim().to_string();
        self.language = self.language.trim().to_string();
        if self.language.is_empty() {
            self.language = "zh".to_string();
        }
        self.partial_interval_ms = self.partial_interval_ms.min(10_000);
        if self.partial_interval_ms != 0 && self.partial_interval_ms < 300 {
            self.partial_interval_ms = 300;
        }
        self.sample_rate = self.sample_rate.clamp(8000, 48000);
        self.channels = self.channels.clamp(1, 2);
        self.timeout_secs = self.timeout_secs.clamp(10, 300);
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct McpServerConfig {
    /// 服务器唯一名称（MCP 工具名以 mcp__<name>__<tool> 暴露给模型）。
    pub name: String,
    /// 是否启用并在启动/刷新时连接。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 传输方式：stdio（默认，子进程 JSON-RPC）或 http（Streamable HTTP / SSE）。
    pub transport: String,
    /// stdio 模式：可执行命令。
    pub command: String,
    /// stdio 模式：命令参数。
    pub args: Vec<String>,
    /// stdio 模式：附加环境变量。
    pub env: std::collections::BTreeMap<String, String>,
    /// http 模式：MCP 端点 URL。
    pub url: String,
    /// http 模式：附加请求头（如 Authorization）。
    pub headers: std::collections::BTreeMap<String, String>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            transport: "stdio".to_string(),
            command: String::new(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            url: String::new(),
            headers: std::collections::BTreeMap::new(),
        }
    }
}

impl McpServerConfig {
    pub fn normalize(&mut self) {
        self.name = self.name.trim().to_string();
        self.transport = self.transport.trim().to_ascii_lowercase();
        if self.transport.is_empty() {
            self.transport = "stdio".to_string();
        }
        self.command = self.command.trim().to_string();
        self.url = self.url.trim().to_string();
        self.args = self.args.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// 默认后端：`strata`（本地）或 `dsh`（在线）。
    pub default_backend: BackendKind,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self { default_backend: BackendKind::Strata }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StrataConfig {
    /// Strata CLI 可执行文件（默认 `strata`）。
    pub command: String,
    /// 本地 Strata 服务地址（例如 `http://127.0.0.1:18080/v1`）。留空自动探测。
    pub base_url: String,
    /// `strata runtime` 使用的已保存 profile。留空自动选择。
    pub profile: String,
    /// 若 Strata 服务启用了 API key，在此填写（也读取 `STRATA_API_KEY`）。
    pub api_key: String,
    /// 打开 RMAT 时是否自动启动 Strata 运行时。
    pub auto_start: bool,
    /// 启动运行时等待就绪的秒数。
    pub start_timeout_secs: u64,
    /// 单次本地推理的请求超时秒数。
    pub request_timeout_secs: u64,
    /// 选用的模型；留空使用服务端报告的第一个模型。
    pub model: String,
    #[serde(default)]
    pub start_command: String,
    #[serde(default)]
    pub stop_command: String,
    #[serde(default)]
    pub restart_command: String,
    #[serde(default)]
    pub model_dir: String,
    /// 本地服务在线查找/下载模型的命令模板（支持 {model} 占位符；留空使用内置默认/需配置）。
    #[serde(default)]
    pub download_command: String,
}

impl Default for StrataConfig {
    fn default() -> Self {
        Self {
            command: "strata".to_string(),
            base_url: String::new(),
            profile: String::new(),
            api_key: String::new(),
            auto_start: false,
            start_timeout_secs: 90,
            request_timeout_secs: 600,
            model: String::new(),
            start_command: String::new(),
            stop_command: String::new(),
            restart_command: String::new(),
            model_dir: String::new(),
            download_command: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DshConfig {
    /// 上次登录的在线 DSH 地址（凭据文件保存后以此为准，这里仅作预填）。
    pub url: String,
    /// 新会话的远端工作目录；留空使用 DSH 服务端默认值。
    pub default_cwd: String,
    /// 偏好的模型，格式 `provider/model`（例如 `strata-local/qwen4-35b-a3b-compact`）。
    pub model: String,
    /// RPC 请求超时秒数。
    pub request_timeout_secs: u64,
    /// 等待在线会话时的轮询间隔（毫秒）。
    pub poll_interval_ms: u64,
    /// 等待在线会话完成的最长秒数。
    pub wait_timeout_secs: u64,
}

impl Default for DshConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            default_cwd: String::new(),
            model: String::new(),
            request_timeout_secs: 30,
            poll_interval_ms: 500,
            wait_timeout_secs: 900,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PaneShortcutsConfig {
    /// 执行过程与结果窗口快捷键（默认 alt+1）。
    pub results: String,
    /// 思考过程窗口快捷键（默认 alt+2）。
    pub thinking: String,
    /// 模型调用工具窗口快捷键（默认 alt+3）。
    pub tools: String,
    /// 系统命令行窗口快捷键（默认 alt+4）。
    pub terminal: String,
}

impl Default for PaneShortcutsConfig {
    fn default() -> Self {
        Self {
            results: "alt+1".to_string(),
            thinking: "alt+2".to_string(),
            tools: "alt+3".to_string(),
            terminal: "alt+4".to_string(),
        }
    }
}

/// 系统可用功能动作（可在 F12 系统设置中重新绑定到 F1–F12）。
pub const SYSTEM_SHORTCUT_ACTIONS: &[(&str, &str, &str)] = &[
    ("", "（空）", "(empty)"),
    ("help", "帮助", "Help"),
    ("service_settings", "服务设置", "Services"),
    ("model_sessions", "模型会话", "Model Sessions"),
    ("system_settings", "系统设置", "System Settings"),
    ("queue", "队列管理", "Queue"),
    ("backends", "后端与提供方", "Backends"),
    ("strata", "Strata 本地控制台", "Strata Local Console"),
    ("dsh", "在线 DSH 控制台", "Online DSH Console"),
    ("params", "模型参数", "Model Parameters"),
];

pub fn shortcut_action_label(action: &str, english: bool) -> &'static str {
    SYSTEM_SHORTCUT_ACTIONS
        .iter()
        .find(|(key, _, _)| *key == action)
        .map(|(_, zh, en)| if english { *en } else { *zh })
        .unwrap_or(if english { "(unknown)" } else { "（未知）" })
}

/// F1–F12 功能键绑定（值来自 SYSTEM_SHORTCUT_ACTIONS；空字符串表示未分配）。
/// 默认：F1 帮助、F2 服务设置（整合原 F2–F6 全部功能）、F3 模型会话（当前模型全部项目会话）、
/// F4–F11 为空、F12 系统设置。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SystemShortcutsConfig {
    /// 快捷键配置迁移版本：0/1 = 旧版本（缺省），2 = F3 默认模型会话（可显式清空）。
    #[serde(default)]
    pub version: u32,
    pub f1: String,
    pub f2: String,
    pub f3: String,
    pub f4: String,
    pub f5: String,
    pub f6: String,
    pub f7: String,
    pub f8: String,
    pub f9: String,
    pub f10: String,
    pub f11: String,
    pub f12: String,
}

pub const SHORTCUTS_VERSION: u32 = 2;

impl Default for SystemShortcutsConfig {
    fn default() -> Self {
        Self {
            version: SHORTCUTS_VERSION,
            f1: "help".to_string(),
            f2: "service_settings".to_string(),
            f3: "model_sessions".to_string(),
            f4: String::new(),
            f5: String::new(),
            f6: String::new(),
            f7: String::new(),
            f8: String::new(),
            f9: String::new(),
            f10: String::new(),
            f11: String::new(),
            f12: "system_settings".to_string(),
        }
    }
}

impl SystemShortcutsConfig {
    pub fn key_action(&self, index: usize) -> &str {
        match index {
            0 => &self.f1,
            1 => &self.f2,
            2 => &self.f3,
            3 => &self.f4,
            4 => &self.f5,
            5 => &self.f6,
            6 => &self.f7,
            7 => &self.f8,
            8 => &self.f9,
            9 => &self.f10,
            10 => &self.f11,
            11 => &self.f12,
            _ => "",
        }
    }

    pub fn key_action_mut(&mut self, index: usize) -> Option<&mut String> {
        match index {
            0 => Some(&mut self.f1),
            1 => Some(&mut self.f2),
            2 => Some(&mut self.f3),
            3 => Some(&mut self.f4),
            4 => Some(&mut self.f5),
            5 => Some(&mut self.f6),
            6 => Some(&mut self.f7),
            7 => Some(&mut self.f8),
            8 => Some(&mut self.f9),
            9 => Some(&mut self.f10),
            10 => Some(&mut self.f11),
            11 => Some(&mut self.f12),
            _ => None,
        }
    }

    /// 规范化动作名并去重：同一动作只保留第一个按键，未知动作清空。
    pub fn normalize(&mut self) {
        let valid: Vec<&str> =
            SYSTEM_SHORTCUT_ACTIONS.iter().map(|(key, _, _)| *key).filter(|k| !k.is_empty()).collect();
        let mut seen = std::collections::HashSet::new();
        for idx in 0..12 {
            let Some(slot) = self.key_action_mut(idx) else { continue };
            let mut action = slot.trim().to_ascii_lowercase();
            // 升级迁移：旧 F2 历史会话动作迁移为统一服务设置；旧 F3–F6 动作不再作为快捷键动作。
            if action == "history" {
                action = "service_settings".to_string();
            }
            if !action.is_empty() && (!valid.contains(&action.as_str()) || !seen.insert(action.clone())) {
                slot.clear();
            } else {
                *slot = action;
            }
        }
        // v0.33 迁移：旧配置未记录 version 时，若 F3 为空则默认绑定「模型会话」；
        // 迁移后写入 version=2，用户在 F12 主动清空 F3 后不会再次被覆盖。
        if self.version < SHORTCUTS_VERSION {
            let has_model_sessions = (0..12).any(|i| self.key_action(i) == "model_sessions");
            if self.f3.trim().is_empty() && !has_model_sessions {
                self.f3 = "model_sessions".to_string();
            }
            self.version = SHORTCUTS_VERSION;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// 主题：aurora、ember 或 mono。
    pub theme: String,
    /// 系统语言：zh-CN 或 en-US。
    #[serde(default = "default_language")]
    pub language: String,
    /// 是否展示模型思考过程。
    pub show_reasoning: bool,
    /// 是否展示侧栏（宽终端）。
    pub show_sidebar: bool,
    /// 可操作窗口的聚焦快捷键（默认 alt+1/2/3/4）。
    #[serde(default)]
    pub pane_shortcuts: PaneShortcutsConfig,
    /// 模型执行完成时播放系统提示音（Alt+N 开关）。
    pub notification_sound: bool,
    /// 截断文本空闲自动滚动（跑马灯）开关。
    #[serde(default = "default_true")]
    pub marquee_enabled: bool,
    /// F1–F12 系统功能键绑定。
    #[serde(default)]
    pub shortcuts: SystemShortcutsConfig,
}

fn default_language() -> String {
    "zh-CN".to_string()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "aurora".to_string(),
            language: default_language(),
            show_reasoning: true,
            show_sidebar: true,
            pane_shortcuts: PaneShortcutsConfig::default(),
            notification_sound: true,
            marquee_enabled: true,
            shortcuts: SystemShortcutsConfig::default(),
        }
    }
}

impl UiConfig {
    pub fn normalize(&mut self) {
        self.theme = self.theme.trim().to_ascii_lowercase();
        if self.theme.is_empty() {
            self.theme = "aurora".to_string();
        }
        self.language = match self.language.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" => "en-US".to_string(),
            _ => "zh-CN".to_string(),
        };
        self.shortcuts.normalize();
    }
}

fn encrypt_field(path: &Path, value: &mut String) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    *value = crate::secret::encrypt_for_file(path, value)?;
    Ok(())
}

fn decrypt_field(path: &Path, value: &mut String, legacy_plaintext: &mut bool) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    if crate::secret::is_encrypted(value) {
        *value = crate::secret::decrypt_for_file(path, value)
            .with_context(|| format!("解密配置字段失败：{}", path.display()))?;
    } else {
        *legacy_plaintext = true;
    }
    Ok(())
}

fn encrypt_config_secrets(config: &mut Config, path: &Path) -> Result<()> {
    encrypt_field(path, &mut config.strata.base_url)?;
    encrypt_field(path, &mut config.strata.api_key)?;
    encrypt_field(path, &mut config.dsh.url)?;
    for provider in &mut config.providers {
        encrypt_field(path, &mut provider.base_url)?;
        encrypt_field(path, &mut provider.api_key)?;
    }
    for server in &mut config.mcp_servers {
        encrypt_field(path, &mut server.url)?;
        for value in server.headers.values_mut() {
            encrypt_field(path, value)?;
        }
    }
    Ok(())
}

fn decrypt_config_secrets(config: &mut Config, path: &Path) -> Result<bool> {
    let mut legacy = false;
    decrypt_field(path, &mut config.strata.base_url, &mut legacy)?;
    decrypt_field(path, &mut config.strata.api_key, &mut legacy)?;
    decrypt_field(path, &mut config.dsh.url, &mut legacy)?;
    for provider in &mut config.providers {
        decrypt_field(path, &mut provider.base_url, &mut legacy)?;
        decrypt_field(path, &mut provider.api_key, &mut legacy)?;
    }
    for server in &mut config.mcp_servers {
        decrypt_field(path, &mut server.url, &mut legacy)?;
        for value in server.headers.values_mut() {
            decrypt_field(path, value, &mut legacy)?;
        }
    }
    Ok(legacy)
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => {
                let mut config: Config =
                    toml::from_str(&text).with_context(|| format!("解析配置文件失败：{}", path.display()))?;
                config.permissions.normalize();
                for perms in config.model_permissions.values_mut() {
                    perms.normalize();
                }
                config.voice.normalize();
                config.context.normalize();
                config.ui.normalize();
                for params in config.model_params.values_mut() {
                    params.clamp();
                }
                config.strata.start_command = config.strata.start_command.trim().to_string();
                config.strata.stop_command = config.strata.stop_command.trim().to_string();
                config.strata.restart_command = config.strata.restart_command.trim().to_string();
                config.strata.model_dir = config.strata.model_dir.trim().to_string();
                config.strata.download_command = config.strata.download_command.trim().to_string();
                for p in &mut config.providers {
                    p.start_command = p.start_command.trim().to_string();
                    p.stop_command = p.stop_command.trim().to_string();
                    p.restart_command = p.restart_command.trim().to_string();
                    p.model_dir = p.model_dir.trim().to_string();
                    p.download_command = p.download_command.trim().to_string();
                }
                for server in &mut config.mcp_servers {
                    server.normalize();
                }
                config.mcp_servers.retain(|s| !s.name.is_empty());
                let legacy_plaintext = decrypt_config_secrets(&mut config, path)?;
                if legacy_plaintext {
                    // 旧版明文凭据自动迁移为加密存储（失败不阻止使用）。
                    let _ = config.save(path);
                }
                Ok(config)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => Err(err).with_context(|| format!("读取配置文件失败：{}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut stored = self.clone();
        encrypt_config_secrets(&mut stored, path)?;
        let text = toml::to_string_pretty(&stored).context("序列化配置失败")?;
        write_private_atomic(path, text.as_bytes(), 0o600)?;
        Ok(())
    }

    /// 某模型工作区键对应的权限设置；未单独设置时使用全局默认 permissions。
    pub fn permissions_for_model(&self, key: &str) -> &PermissionsConfig {
        self.model_permissions.get(key).unwrap_or(&self.permissions)
    }

    /// 取得某模型的可变权限设置；首次修改时从全局默认 permissions 复制一份。
    pub fn permissions_for_model_mut(&mut self, key: &str) -> &mut PermissionsConfig {
        if !self.model_permissions.contains_key(key) {
            let defaults = self.permissions.clone();
            self.model_permissions.insert(key.to_string(), defaults);
        }
        self.model_permissions.get_mut(key).expect("inserted model permissions")
    }

    /// Strata 实际使用的 API key：配置优先，其次环境变量。
    pub fn strata_api_key(&self) -> String {
        if !self.strata.api_key.trim().is_empty() {
            self.strata.api_key.trim().to_string()
        } else {
            std::env::var("STRATA_API_KEY").unwrap_or_default().trim().to_string()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

fn migrate_legacy_dir(old: &Path, new: &Path) {
    if !new.exists() && old.exists() && fs::rename(old, new).is_err() {
        // 迁移失败时保留旧目录，继续使用新的默认目录。
    }
}

impl Paths {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let config_dir = std::env::var_os("RMAT_CONFIG_DIR")
            .or_else(|| std::env::var_os("MT_CONFIG_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let dir = home.join(".config").join("rmat");
                migrate_legacy_dir(&home.join(".config").join("mt"), &dir);
                dir
            });
        let data_dir = std::env::var_os("RMAT_DATA_DIR")
            .or_else(|| std::env::var_os("MT_DATA_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let dir = home.join(".local").join("share").join("rmat");
                migrate_legacy_dir(&home.join(".local").join("share").join("mt"), &dir);
                dir
            });
        Self { config_dir, data_dir }
    }

    pub fn for_test(root: &Path) -> Self {
        Self { config_dir: root.join("config"), data_dir: root.join("data") }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn credentials_file(&self) -> PathBuf {
        self.config_dir.join("dsh_account.toml")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }

    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("input_history.json")
    }

    /// 上次退出前的后台/会话/项目状态，用于启动时自动恢复。
    pub fn workspace_file(&self) -> PathBuf {
        self.data_dir.join("workspace.json")
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.config_dir)
            .with_context(|| format!("创建配置目录失败：{}", self.config_dir.display()))?;
        fs::create_dir_all(self.sessions_dir())
            .with_context(|| format!("创建数据目录失败：{}", self.sessions_dir().display()))?;
        Ok(())
    }
}

/// 把用户设置的项目地址解析为本地绝对路径（支持 ~ 与相对当前目录）。
pub fn resolve_project_path(project_path: &str) -> Option<PathBuf> {
    let trimmed = project_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let expanded = if trimmed == "~" {
        home()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    if expanded.is_absolute() {
        Some(expanded)
    } else {
        Some(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(expanded))
    }
}

/// 词法规整路径：去掉 .，折叠 ..（配合 resolve_project_path 的绝对路径使用）。
pub fn normalize_path_lexically(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() { PathBuf::from("/") } else { out }
}

/// 解析项目的系统真实绝对路径：展开 ~/相对路径、词法折叠 ./..，可选创建目录并解析符号链接。
pub fn real_project_path(raw: &str, create: bool) -> Result<String, String> {
    let single = char::from(39);
    let cleaned =
        raw.replace(['\r', '\n'], " ").trim().trim_matches(|c| c == '"' || c == single).trim().to_string();
    if cleaned.is_empty() {
        return Ok(String::new());
    }
    let Some(resolved) = resolve_project_path(&cleaned) else {
        return Ok(String::new());
    };
    let path = normalize_path_lexically(&resolved);
    if create {
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("无法创建项目目录 {}：{e}（请检查路径是否可写）", path.display()))?;
    }
    let real = if path.exists() {
        std::fs::canonicalize(&path).map_err(|e| format!("无法解析项目真实路径 {}：{e}", path.display()))?
    } else {
        path
    };
    let mut out = real.to_string_lossy().to_string();
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    Ok(out)
}

/// RMAT 上次退出/操作时的后台、会话与项目状态（启动时自动恢复）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceState {
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub local_session_id: String,
    #[serde(default)]
    pub local_project_path: String,
    #[serde(default)]
    pub dsh_session_id: String,
    #[serde(default)]
    pub dsh_project_path: String,
    #[serde(default)]
    pub dsh_title: String,
    #[serde(default)]
    pub local_prj_dir: String,
    #[serde(default)]
    pub local_ud_dir: String,
    #[serde(default)]
    pub dsh_prj_dir: String,
    #[serde(default)]
    pub dsh_ud_dir: String,
    #[serde(default)]
    pub updated_at: i64,
    /// 当前激活的模型端点键（按模型隔离项目/会话/记录）。
    #[serde(default)]
    pub active_model_key: String,
    /// 每个模型端点对应的项目与会话引用（会话内容存于 SessionStore）。
    #[serde(default)]
    pub model_workspaces: Vec<ModelWorkspaceState>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct ModelWorkspaceState {
    pub key: String,
    pub backend: String,
    pub model: String,
    pub label: String,
    pub local_session_id: String,
    pub local_project_path: String,
    pub dsh_session_id: String,
    pub dsh_title: String,
    pub dsh_project_path: String,
    pub dsh_model: String,
    pub local_prj_dir: String,
    pub local_ud_dir: String,
    pub dsh_prj_dir: String,
    pub dsh_ud_dir: String,
}

pub fn load_workspace_state(path: &Path) -> Option<WorkspaceState> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<WorkspaceState>(&text).ok()
}

pub fn save_workspace_state(path: &Path, state: &WorkspaceState) -> Result<()> {
    let text = serde_json::to_string_pretty(state)?;
    write_private_atomic(path, text.as_bytes(), 0o600)
}

/// 在线 DSH 登录凭据。手动实现 Debug，避免把密码/令牌写入日志或 panic 输出。
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct DshAccount {
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    pub token: String,
    #[serde(default)]
    pub saved_at: i64,
    /// 由 RMAT 自动启动的本机 dsh web（复用 ~/.dsh 的 dst/dsh 登录凭据），退出登录时停止其 PID。
    #[serde(default)]
    pub local_managed: bool,
    /// 本机 dsh web 进程 PID（仅 local_managed）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_pid: Option<u32>,
}

impl fmt::Debug for DshAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DshAccount")
            .field("url", &self.url)
            .field("username", &self.username)
            .field("password", &if self.password.is_empty() { "" } else { "<redacted>" })
            .field("token", &if self.token.is_empty() { "" } else { "<redacted>" })
            .field("local_managed", &self.local_managed)
            .field("local_pid", &self.local_pid)
            .finish()
    }
}

impl DshAccount {
    pub fn is_configured(&self) -> bool {
        !self.url.trim().is_empty() && !self.token.trim().is_empty()
    }

    pub fn basic_auth(&self) -> Option<(String, String)> {
        if self.username.is_empty() && self.password.is_empty() {
            None
        } else {
            Some((self.username.clone(), self.password.clone()))
        }
    }

    pub fn display_url(&self) -> String {
        normalize_server_url(&self.url).unwrap_or_else(|_| self.url.clone())
    }

    pub fn masked_token(&self) -> String {
        mask_secret(&self.token)
    }
}

pub fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.is_empty() {
        return "(未设置)".to_string();
    }
    if chars.len() <= 6 {
        return "•".repeat(chars.len());
    }
    let head: String = chars.iter().take(3).collect();
    let tail: String = chars.iter().skip(chars.len() - 2).collect();
    format!("{head}…{tail}")
}

pub fn load_account(path: &Path) -> Result<Option<DshAccount>> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let mut account: DshAccount =
                toml::from_str(&text).with_context(|| format!("解析凭据文件失败：{}", path.display()))?;
            let mut legacy = false;
            decrypt_field(path, &mut account.url, &mut legacy)?;
            decrypt_field(path, &mut account.username, &mut legacy)?;
            decrypt_field(path, &mut account.password, &mut legacy)?;
            decrypt_field(path, &mut account.token, &mut legacy)?;
            if legacy {
                // 旧版明文凭据自动迁移为加密存储。
                let _ = save_account(path, &account);
            }
            if account.is_configured() { Ok(Some(account)) } else { Ok(None) }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("读取凭据文件失败：{}", path.display())),
    }
}

pub fn save_account(path: &Path, account: &DshAccount) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut stored = account.clone();
    encrypt_field(path, &mut stored.url)?;
    encrypt_field(path, &mut stored.username)?;
    encrypt_field(path, &mut stored.password)?;
    encrypt_field(path, &mut stored.token)?;
    let text = toml::to_string_pretty(&stored).context("序列化凭据失败")?;
    write_private_atomic(path, text.as_bytes(), 0o600)
}

pub fn clear_account(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("删除凭据文件失败：{}", path.display())),
    }
}

/// 私有文件原子写入：先写同目录临时文件、设置权限，再 rename。
pub fn write_private_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("rmat"),
        uuid::Uuid::new_v4()
    ));
    {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        file.write_all(bytes)?;
        file.sync_all().ok();
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// 拒绝把 DeepSeek 开放平台/官方 API 当作 DSH Web 地址。
/// DSH 是自建的 DeepSeek Harness Web（/connect?token=... 握手 + /api/session/* Remote）；
/// DeepSeek 官方 API 是 OpenAI 兼容提供方，应配置到 [[providers]]（base_url=https://api.deepseek.com/v1）。
pub fn validate_dsh_server_url(url: &str) -> Result<(), String> {
    const NON_DSH_HOSTS: &[&str] = &[
        "platform.deepseek.com",
        "api.deepseek.com",
        "chat.deepseek.com",
        "www.deepseek.com",
        "deepseek.com",
    ];
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("服务器地址无效：{e}"))?;
    let host = parsed.host_str().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
    if NON_DSH_HOSTS.contains(&host.as_str()) {
        return Err(
            "这是 DeepSeek 平台/API 地址，不是 DSH Web：DSH 需填写 dsh web 启动地址；DeepSeek 官方 API 请在 config.toml 的 [[providers]] 配置 base_url = \"https://api.deepseek.com/v1\" 与 api_key（或设置 DEEPSEEK_API_KEY）。"
                .to_string(),
        );
    }
    Ok(())
}

/// 解析登录地址：允许省略协议（回环地址默认 http，其余默认 https），
/// 也接受从浏览器复制的 `https://host/?token=...` 形式并提取 token。
pub fn parse_login_target(raw_url: &str, raw_token: &str) -> Result<(String, String), String> {
    let mut input = raw_url.trim().to_string();
    if input.is_empty() {
        return Err("服务器地址不能为空".to_string());
    }
    let mut token = raw_token.trim().to_string();
    if !input.contains("://") {
        let lower = input.to_ascii_lowercase();
        let local = lower.starts_with("localhost") || lower.starts_with("127.") || lower.starts_with("[::1]");
        input = format!("{}://{}", if local { "http" } else { "https" }, input);
    }
    let mut url = reqwest::Url::parse(&input).map_err(|e| format!("服务器地址无效：{e}"))?;
    if let Some(pairs) =
        url.query_pairs().find(|(k, _)| k == "token" || k == "web_token").map(|(_, v)| v.to_string())
        && token.is_empty()
    {
        token = pairs;
    }
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("不支持的协议：{scheme}（只支持 http/https）"));
    }
    if url.host_str().is_none() {
        return Err("服务器地址缺少主机名".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("请不要把用户名/密码写进地址，使用下面的用户名和密码输入框".to_string());
    }
    validate_dsh_server_url(url.as_str())?;
    url.set_query(None);
    url.set_fragment(None);
    let mut normalized = url.to_string();
    while normalized.ends_with('/') {
        normalized.pop();
    }
    if normalized.is_empty() {
        return Err("服务器地址无效".to_string());
    }
    Ok((normalized, token))
}

/// 规整 DSH 基础地址（不含末尾斜杠）。
pub fn normalize_server_url(input: &str) -> std::result::Result<String, String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("地址为空".to_string());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        let lower = trimmed.to_ascii_lowercase();
        let local = lower.starts_with("localhost") || lower.starts_with("127.") || lower.starts_with("[::1]");
        format!("{}://{}", if local { "http" } else { "https" }, trimmed)
    };
    let mut url = reqwest::Url::parse(&with_scheme).map_err(|e| format!("地址无效：{e}"))?;
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("不支持的协议：{scheme}"));
    }
    if url.host_str().is_none() {
        return Err("地址缺少主机名".to_string());
    }
    url.set_query(None);
    url.set_fragment(None);
    let mut out = url.to_string();
    while out.ends_with('/') {
        out.pop();
    }
    Ok(out)
}

/// 规整 OpenAI 兼容的 base URL，确保以 `/v1` 结尾。
pub fn normalize_v1_base(input: &str) -> Result<String> {
    let normalized = normalize_server_url(input).map_err(|e| anyhow!(e))?;
    if normalized.ends_with("/v1") { Ok(normalized) } else { Ok(format!("{normalized}/v1")) }
}

/// 由 `/v1` base 得到服务根地址（用于 /health、/v1/status 等）。
pub fn server_root(v1_base: &str) -> String {
    let s = v1_base.trim_end_matches('/');
    s.strip_suffix("/v1").unwrap_or(s).to_string()
}

/// 拼接基础地址与路径。
pub fn join_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

pub fn is_loopback_url(url: &str) -> bool {
    let candidate = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    match reqwest::Url::parse(&candidate) {
        Ok(u) => matches!(u.host_str(), Some("localhost") | Some("127.0.0.1") | Some("::1") | Some("[::1]")),
        Err(_) => false,
    }
}

/// 返回不含协议与路径的显示主机。
pub fn display_authority(url: &str) -> String {
    let candidate = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    match reqwest::Url::parse(&candidate) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("?");
            match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
        Err(_) => url.to_string(),
    }
}

pub fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn format_timestamp(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.format("%m-%d %H:%M").to_string(),
        _ => "--".to_string(),
    }
}

pub fn format_clock(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.format("%H:%M").to_string(),
        _ => "--:--".to_string(),
    }
}

/// 展示到秒的本地时间：HH:MM:SS。
pub fn format_clock_secs(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.format("%H:%M:%S").to_string(),
        _ => "--:--:--".to_string(),
    }
}

/// 展示日期与到秒的时间：MM-DD HH:MM:SS。
pub fn format_timestamp_secs(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.format("%m-%d %H:%M:%S").to_string(),
        _ => "--".to_string(),
    }
}

/// 耗时格式：毫秒 / 秒（保留一位小数）/ 分秒 / 时分秒。
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else if ms < 3_600_000 {
        format!("{}m{:02}s", ms / 60_000, (ms % 60_000) / 1_000)
    } else {
        format!("{}h{:02}m{:02}s", ms / 3_600_000, (ms % 3_600_000) / 60_000, (ms % 60_000) / 1_000)
    }
}

pub fn anyhow_err(msg: impl Into<String>) -> anyhow::Error {
    anyhow!(msg.into())
}

pub fn bail_msg<T>(msg: impl Into<String>) -> Result<T> {
    bail!(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_duration_for_requests() {
        assert_eq!(format_duration_ms(0), "0ms");
        assert_eq!(format_duration_ms(450), "450ms");
        assert_eq!(format_duration_ms(1_250), "1.2s");
        assert_eq!(format_duration_ms(65_000), "1m05s");
        assert_eq!(format_duration_ms(3_665_000), "1h01m05s");
        assert_eq!(format_clock_secs(0).len(), 8);
        assert_eq!(format_timestamp_secs(0).len(), 14);
    }

    #[test]
    fn parse_launch_url_extracts_token_and_strips_query() {
        let (url, token) = parse_login_target("http://127.0.0.1:39123/?token=abc123", "").unwrap();
        assert_eq!(url, "http://127.0.0.1:39123");
        assert_eq!(token, "abc123");
    }

    #[test]
    fn dsh_login_rejects_deepseek_platform_and_api_urls() {
        for raw in [
            "https://platform.deepseek.com",
            "platform.deepseek.com/",
            "https://api.deepseek.com/v1",
            "https://chat.deepseek.com",
        ] {
            let err = parse_login_target(raw, "sk-test").unwrap_err();
            assert!(err.contains("不是 DSH Web"), "unexpected error for {raw}: {err}");
            assert!(err.contains("api.deepseek.com") || err.contains("DSH Web"), "{err}");
        }
        assert!(validate_dsh_server_url("https://dsh.example.com").is_ok());
        assert!(validate_dsh_server_url("http://127.0.0.1:39123").is_ok());
    }

    #[test]
    fn login_target_defaults_scheme_by_host() {
        let (url, _) = parse_login_target("localhost:39123", "t").unwrap();
        assert_eq!(url, "http://localhost:39123");
        let (url, _) = parse_login_target("dsh.example.com", "t").unwrap();
        assert_eq!(url, "https://dsh.example.com");
        let (url, _) = parse_login_target("https://dsh.example.com/prefix/", "t").unwrap();
        assert_eq!(url, "https://dsh.example.com/prefix");
    }

    #[test]
    fn v1_base_normalization() {
        assert_eq!(normalize_v1_base("http://127.0.0.1:18080").unwrap(), "http://127.0.0.1:18080/v1");
        assert_eq!(normalize_v1_base("http://127.0.0.1:18080/v1/").unwrap(), "http://127.0.0.1:18080/v1");
        assert_eq!(server_root("http://127.0.0.1:18080/v1"), "http://127.0.0.1:18080");
        assert!(is_loopback_url("http://localhost:8080"));
        assert!(!is_loopback_url("https://dsh.example.com"));
    }

    #[test]
    fn account_roundtrip_is_private_and_redacted() {
        let root = std::env::temp_dir().join(format!("rmat-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let account = DshAccount {
            url: "https://dsh.example.com".into(),
            username: "alice".into(),
            password: "s3cret".into(),
            token: "tok-123456789".into(),
            saved_at: 1,
            ..Default::default()
        };
        let file = paths.credentials_file();
        save_account(&file, &account).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let raw = fs::read_to_string(&file).unwrap();
        assert!(raw.contains("rmat-enc:v1:"), "凭据字段必须加密存储");
        for secret in ["dsh.example.com", "alice", "s3cret", "tok-123456789"] {
            assert!(!raw.contains(secret), "凭据明文不得落盘：{secret}");
        }
        let debug = format!("{account:?}");
        assert!(!debug.contains("s3cret"));
        assert!(!debug.contains("tok-123456789"));
        let loaded = load_account(&file).unwrap().unwrap();
        assert_eq!(loaded.url, account.url);
        assert_eq!(loaded.username, account.username);
        assert_eq!(loaded.password, account.password);
        assert_eq!(loaded.token, account.token);
        clear_account(&file).unwrap();
        assert!(load_account(&file).unwrap().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_roundtrip_and_defaults() {
        let root = std::env::temp_dir().join(format!("rmat-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        let mut cfg = Config::default();
        assert_eq!(cfg.general.default_backend, BackendKind::Strata);
        assert_eq!(cfg.strata.command, "strata");
        cfg.dsh.url = "https://dsh.example.com".into();
        cfg.ui.theme = "ember".into();
        let file = paths.config_file();
        cfg.save(&file).unwrap();
        let raw = fs::read_to_string(&file).unwrap();
        assert!(raw.contains("rmat-enc:v1:"), "在线服务器地址必须加密存储");
        assert!(!raw.contains("https://dsh.example.com"));
        let loaded = Config::load(&file).unwrap();
        assert_eq!(loaded.dsh.url, "https://dsh.example.com");
        assert_eq!(loaded.ui.theme, "ember");
        assert!(loaded.ui.show_sidebar);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn backend_kind_provider_roundtrip_and_parsing() {
        assert_eq!(BackendKind::parse("local"), Some(BackendKind::Strata));
        assert_eq!(BackendKind::parse("online"), Some(BackendKind::Dsh));
        let p = BackendKind::parse("provider:demo-local").unwrap();
        assert_eq!(p.key(), "provider:demo-local");
        assert_eq!(p.provider_id(), Some("demo-local"));
        assert!(p.is_provider());
        assert!(BackendKind::parse("provider:Bad ID").is_none());
        assert!(BackendKind::parse("strata").unwrap() != BackendKind::Dsh);

        let root = std::env::temp_dir().join(format!("rmat-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        let mut cfg = Config::default();
        cfg.general.default_backend = BackendKind::Provider("demo-local".into());
        let file = paths.config_file();
        cfg.save(&file).unwrap();
        let loaded = Config::load(&file).unwrap();
        assert_eq!(loaded.general.default_backend, BackendKind::Provider("demo-local".into()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn params_and_provider_defaults_are_serialized_and_redacted() {
        let root = std::env::temp_dir().join(format!("rmat-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        let mut cfg = Config::default();
        assert!(cfg.params.auto);
        assert_eq!(cfg.params.temperature, 0.7);
        assert!(cfg.providers.is_empty());
        let provider = ProviderConfig {
            id: "demo".into(),
            name: "Demo".into(),
            kind: ProviderKind::Online,
            base_url: "https://api.deepseek.com/v1".into(),
            api_key: "sk-super-secret".into(),
            default_model: "deepseek-chat".into(),
            models: vec!["deepseek-chat".into()],
            ..Default::default()
        };
        assert!(provider.validate().is_none());
        assert!(provider.has_balance_source());
        assert!(!format!("{provider:?}").contains("sk-super-secret"));
        cfg.providers.push(provider);
        cfg.params.auto = false;
        cfg.params.temperature = 1.35;
        cfg.params.reasoning_effort = "high".into();
        let file = paths.config_file();
        cfg.save(&file).unwrap();
        let raw = fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("sk-super-secret"), "API key 必须加密存储");
        assert!(!raw.contains("api.deepseek.com"), "在线模型服务器地址必须加密存储");
        assert!(raw.matches("rmat-enc:v1:").count() >= 2);
        let loaded = Config::load(&file).unwrap();
        assert!(!loaded.params.auto);
        assert_eq!(loaded.params.temperature, 1.35);
        assert_eq!(loaded.params.reasoning_effort, "high");
        assert_eq!(loaded.providers.len(), 1);
        assert_eq!(loaded.providers[0].id, "demo");
        assert!(loaded.providers[0].enabled);
        assert_eq!(loaded.providers[0].resolved_api_key(), "sk-super-secret");

        let mut p = ModelParams {
            temperature: 9.0,
            top_p: -1.0,
            top_k: 999,
            max_tokens: 1,
            reasoning_effort: "weird".into(),
            ..Default::default()
        };
        p.clamp();
        assert_eq!(p.temperature, 2.0);
        assert_eq!(p.top_p, 0.05);
        assert_eq!(p.top_k, 64);
        assert_eq!(p.max_tokens, 64);
        assert_eq!(p.reasoning_effort, "auto");
        assert!(p.effective_reasoning_effort().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn permissions_roundtrip_and_normalize() {
        let root = std::env::temp_dir().join(format!("rmat-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        let mut cfg = Config::default();
        cfg.permissions.dsh_preset = "read-only".into();
        cfg.permissions.workspace = "/tmp/ws".into();
        cfg.permissions.approval = "auto_deny".into();
        cfg.permissions.allow_exec = false;
        let file = paths.config_file();
        cfg.save(&file).unwrap();
        let loaded = Config::load(&file).unwrap();
        assert_eq!(loaded.permissions.dsh_preset, "read-only");
        assert_eq!(loaded.permissions.workspace, "/tmp/ws");
        assert_eq!(loaded.permissions.approval, "auto_deny");
        assert!(!loaded.permissions.allow_exec);
        assert_eq!(loaded.permissions.approval_index(), 2);
        let mut bad =
            PermissionsConfig { dsh_preset: " ".into(), approval: "x".into(), ..Default::default() };
        bad.normalize();
        assert_eq!(bad.dsh_preset, "workspace-write");
        assert_eq!(bad.approval, "ask");
        assert_eq!(PermissionsConfig::default().approval_index(), 0);
        assert_eq!(PermissionsConfig::default().approval_label(), "每次询问（弹窗确认）");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_plaintext_config_and_account_are_migrated_to_ciphertext() {
        let root = std::env::temp_dir().join(format!("rmat-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        fs::create_dir_all(&paths.config_dir).unwrap();
        let config_file = paths.config_file();
        let legacy = r#"
[general]
default_backend = "strata"

[strata]
base_url = "http://127.0.0.1:18080/v1"
api_key = "strata-secret"

[dsh]
url = "https://legacy-dsh.example.com"

[[providers]]
id = "legacy"
name = "Legacy"
kind = "online"
base_url = "https://legacy-api.example.com/v1"
api_key = "sk-legacy-secret"
default_model = "legacy-model"
models = ["legacy-model"]
enabled = true
"#;
        fs::write(&config_file, legacy).unwrap();
        let loaded = Config::load(&config_file).unwrap();
        assert_eq!(loaded.strata.api_key, "strata-secret");
        assert_eq!(loaded.dsh.url, "https://legacy-dsh.example.com");
        assert_eq!(loaded.providers[0].base_url, "https://legacy-api.example.com/v1");
        assert_eq!(loaded.providers[0].api_key, "sk-legacy-secret");
        let raw = fs::read_to_string(&config_file).unwrap();
        assert!(raw.contains("rmat-enc:v1:"));
        for secret in
            ["strata-secret", "legacy-dsh.example.com", "legacy-api.example.com", "sk-legacy-secret"]
        {
            assert!(!raw.contains(secret), "旧明文应已迁移加密：{secret}");
        }

        let account_file = paths.credentials_file();
        fs::write(
            &account_file,
            r#"url = "https://legacy-dsh.example.com"
username = "legacy-user"
password = "legacy-pass"
token = "legacy-token"
saved_at = 1
"#,
        )
        .unwrap();
        let account = load_account(&account_file).unwrap().unwrap();
        assert_eq!(account.username, "legacy-user");
        assert_eq!(account.token, "legacy-token");
        let raw = fs::read_to_string(&account_file).unwrap();
        assert!(raw.contains("rmat-enc:v1:"));
        for secret in ["legacy-dsh.example.com", "legacy-user", "legacy-pass", "legacy-token"] {
            assert!(!raw.contains(secret), "旧凭据明文应已迁移加密：{secret}");
        }
        let _ = fs::remove_dir_all(&root);
    }
}
