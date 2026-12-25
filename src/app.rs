//! 应用状态机：输入、命令、弹层、后台任务与事件处理。
//!
//! 本文件定义状态与核心任务派发；键盘处理位于 `app/keys.rs`，事件处理位于 `app/events.rs`。

mod agent;
mod archive;
mod catalog;
mod console;
mod context;
mod conversation;
mod events;
mod keys;
mod models;
mod mouse;
mod multi_model;
pub(crate) mod perm;
mod project;
mod queue;
mod restore;
mod selection;
mod session_ops;
mod settings;
pub use self::multi_model::{ConnectedModel, ModelRuntime, ModelWorkspace};
mod progress;
pub use self::progress::ProgressInfo;
mod history_delete;
mod input_history;
mod input_view;
mod local_services;
mod network;
mod new_session_setup;
mod quick_config;
mod services;
mod terminal;
pub use self::terminal::TerminalPane;
mod voice;
pub use self::voice::VoiceState;
mod thinking;
mod tools;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::config::*;
use crate::dsh::*;
use crate::dsh_stream::DshForwardFrame;
use crate::export::{self, ExportOptions};
use crate::hardware::{self, HardwareInfo};
use crate::input::InputEditor;
use crate::mcp::{McpServerState, McpStatus, McpToolInfo};
use crate::model::*;
use crate::openai::*;
use crate::permissions::{self, ToolCategory};
use crate::providers::{self, BalanceStatus, ProviderDiscovery, ProviderState};
use crate::session::*;
use crate::strata::*;
use crate::sysmon::{self, SystemMetrics};
use crate::theme::ThemeKind;
use crate::util::{byte_index, format_amount, human_tokens, plain_title, relative_time, truncate_display};

pub(crate) use self::local_services::{
    LocalDiskModel, LocalModelCandidate, LocalServiceEditorForm, LocalServiceEntry,
};
pub(crate) use self::local_services::{LocalServiceAction, format_bytes};
pub(crate) use self::services::{
    ModelRowAction, OnlineProviderEditorForm, ServiceModelSearchState, ServiceRowAction, ServiceTarget,
    ServicesLevel, ServicesPendingReturn, ServicesTab,
};
use self::tools::local_tool_system_prompt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub level: ToastLevel,
    pub text: String,
    pub expires_at: Instant,
}

impl Toast {
    pub fn new(level: ToastLevel, text: impl Into<String>) -> Self {
        let secs = match level {
            ToastLevel::Error => 7,
            ToastLevel::Warn => 6,
            _ => 4,
        };
        Self { level, text: text.into(), expires_at: Instant::now() + Duration::from_secs(secs) }
    }
}

/// UI 绘制时记录的鼠标命中区域（屏幕坐标，随每帧布局更新）。
#[derive(Debug, Clone, Copy, Default)]
pub struct UiRects {
    pub results: Rect,
    pub thinking: Rect,
    pub tools: Rect,
    pub terminal: Rect,
    pub input: Rect,
    pub queue: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStatusTone {
    Busy,
    Connected,
    Idle,
    Error,
    Muted,
    Done,
}

#[derive(Debug, Clone)]
pub struct ModelStatusEntry {
    pub label: String,
    pub model: String,
    pub state: String,
    pub detail: String,
    pub tone: ModelStatusTone,
    pub busy: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelRunStatus {
    Running,
    Completed,
    Failed,
}

/// 后台并行模型运行记录（/parallel 启动，不占用主会话）。
#[derive(Debug, Clone)]
pub struct ModelRun {
    pub id: u64,
    pub model_key: String,
    pub assistant_id: String,
    pub backend: BackendKind,
    pub label: String,
    pub model: String,
    pub prompt: String,
    pub status: ModelRunStatus,
    pub content: String,
    pub reasoning: String,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub tok_per_sec: Option<f64>,
    pub started_at: Instant,
    pub elapsed_ms: u64,
    pub error: Option<String>,
    pub finished_at: Option<i64>,
}

/// 主界面焦点：输入框、三个内容窗口（Alt+1..4 开关/点击切换）或系统终端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneFocus {
    Input,
    Results,
    Thinking,
    Tools,
    Terminal,
}

impl PaneFocus {
    pub fn next(self) -> Self {
        match self {
            Self::Input => Self::Results,
            Self::Results => Self::Thinking,
            Self::Thinking => Self::Tools,
            Self::Tools => Self::Terminal,
            Self::Terminal => Self::Input,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Input => Self::Terminal,
            Self::Results => Self::Input,
            Self::Thinking => Self::Results,
            Self::Tools => Self::Thinking,
            Self::Terminal => Self::Tools,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Input => "输入框",
            Self::Results => "执行过程与结果",
            Self::Thinking => "思考过程",
            Self::Tools => "模型调用工具",
            Self::Terminal => "系统命令行",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LocalToolCallSpec {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone)]
pub struct LocalToolTurn {
    pub endpoint: OpenAiEndpoint,
    pub prompt_budget: usize,
    pub seq: u64,
    pub api_messages: Vec<Value>,
    pub tools: Vec<Value>,
    pub pending_calls: VecDeque<LocalToolCallSpec>,
    pub current_call: Option<LocalToolCallSpec>,
    pub iterations: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    Help,
    Login,
    DeepSeekKey,
    AccountAuth,
    NetworkAuth,
    Strata,
    Sessions,
    Models,
    Dsh,
    Params,
    Usage,
    Backends,
    Permissions,
    Queue,
    Confirm,
    HistoryDelete,
    Quit,
    Rename,
    Save,
    Projects,
    Rounds,
    InputHistory,
    Commands,
    ThinkingDetail,
    ToolDetail,
    QueueQuick,
    RecentCommands,
    UploadPicker,
    AttachPath,
    StagedAttachments,
    Console,
    SystemSettings,
    LocalServiceConfig,
    LocalModelPicker,
    Services,
    OnlineProviderConfig,
    ServiceModelSearch,
    NewSessionSetup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayShortcut {
    Help,
    Backends,
    Sessions,
    Strata,
    Models,
    Dsh,
    Params,
    Usage,
    Permissions,
    Queue,
    QueueQuick,
    Rounds,
    InputHistory,
    RecentCommands,
    Commands,
    Upload,
    StagedAttachments,
    Console,
    SystemSettings,
    Services,
    ModelSessions,
}

/// DeepSeek 账号网页登录授权后的访问/运行能力检测状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DeepSeekAccountCheckState {
    #[default]
    Unknown,
    Checking,
    LoggedIn {
        profile: Option<String>,
        contact: Option<String>,
        model: String,
    },
    Failed(String),
}

impl DeepSeekAccountCheckState {
    pub fn is_logged_in(&self) -> bool {
        matches!(self, Self::LoggedIn { .. })
    }

    pub fn identity(&self) -> Option<String> {
        match self {
            Self::LoggedIn { profile, contact, .. } => match (profile, contact) {
                (Some(name), Some(contact)) => Some(format!("{name} · {contact}")),
                (Some(name), None) => Some(name.clone()),
                (None, Some(contact)) => Some(contact.clone()),
                (None, None) => None,
            },
            _ => None,
        }
    }

    pub fn model_label(&self) -> Option<&str> {
        match self {
            Self::LoggedIn { model, .. } => Some(model.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeepSeekAccountAccess {
    pub profile_name: Option<String>,
    pub contact: Option<String>,
    pub account_info: DshAccountInfo,
    pub catalog: DshModelCatalog,
    pub model: DshModelSelection,
    pub model_label: String,
}

#[derive(Debug, Clone)]
pub enum DeepSeekAccountCheckResult {
    NotSignedIn,
    Verified(Box<DeepSeekAccountAccess>),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DshConnStatus {
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

impl DshConnStatus {
    pub fn is_connected(&self) -> bool {
        matches!(self, DshConnStatus::Connected)
    }

    pub fn label(&self) -> String {
        match self {
            DshConnStatus::Disconnected => "未登录".to_string(),
            DshConnStatus::Connecting => "连接中…".to_string(),
            DshConnStatus::Connected => "已连接".to_string(),
            DshConnStatus::Error(e) => format!("连接失败：{e}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoginField {
    pub label: &'static str,
    pub value: String,
    pub secret: bool,
    pub cursor: usize,
    pub hint: &'static str,
}

impl LoginField {
    fn new(label: &'static str, value: String, secret: bool, hint: &'static str) -> Self {
        let cursor = value.chars().count();
        Self { label, value, secret, cursor, hint }
    }

    fn byte_cursor(&self) -> usize {
        byte_index(&self.value, self.cursor)
    }

    fn insert_char(&mut self, ch: char) {
        let at = self.byte_cursor();
        self.value.insert(at, ch);
        self.cursor += 1;
    }

    fn insert_str(&mut self, raw: &str) {
        let clean: String =
            raw.replace("\r\n", "").replace(['\r', '\n'], "").chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        let at = self.byte_cursor();
        self.value.insert_str(at, &clean);
        self.cursor += clean.chars().count();
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = byte_index(&self.value, self.cursor - 1);
        let end = self.byte_cursor();
        self.value.replace_range(start..end, "");
        self.cursor -= 1;
    }

    fn delete(&mut self) {
        if self.cursor >= self.value.chars().count() {
            return;
        }
        let start = self.byte_cursor();
        let end = byte_index(&self.value, self.cursor + 1);
        self.value.replace_range(start..end, "");
    }

    fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    fn right(&mut self) {
        if self.cursor < self.value.chars().count() {
            self.cursor += 1;
        }
    }

    fn home(&mut self) {
        self.cursor = 0;
    }

    fn end(&mut self) {
        self.cursor = self.value.chars().count();
    }

    fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
    }

    pub fn display_value(&self) -> String {
        if self.secret { "•".repeat(self.value.chars().count()) } else { self.value.clone() }
    }
}

#[derive(Debug, Clone)]
pub struct LoginForm {
    pub fields: Vec<LoginField>,
    pub focus: usize,
    pub submitting: bool,
    pub error: Option<String>,
}

impl LoginForm {
    pub fn build(account: Option<&DshAccount>, fallback_url: &str) -> Self {
        let (url, username, password, token) = match account {
            Some(a) => (a.url.clone(), a.username.clone(), a.password.clone(), a.token.clone()),
            None => (fallback_url.trim().to_string(), String::new(), String::new(), String::new()),
        };
        let fields = vec![
            LoginField::new(
                "服务器地址",
                url,
                false,
                "dsh web 启动地址，例如 https://dsh.example.com 或 http://127.0.0.1:39123；不是 platform.deepseek.com / api.deepseek.com",
            ),
            LoginField::new(
                "用户名（Basic Auth，可选）",
                username,
                false,
                "在线部署在 Nginx/Caddy 后启用 HTTP Basic Auth 时填写",
            ),
            LoginField::new(
                "密码（Basic Auth，可选）",
                password,
                true,
                "只通过 HTTPS 发送（回环地址允许 http）；保存在本机 0600 凭据文件中",
            ),
            LoginField::new(
                "API 令牌（DSH Web Token）",
                token,
                true,
                "dsh web 启动日志中 ?token= 后的值或 DSH_WEB_TOKEN（不是 DeepSeek API Key）",
            ),
        ];
        let focus = if account.is_some() { 3 } else { 0 };
        Self { fields, focus, submitting: false, error: None }
    }
}

pub struct CommandSpec {
    pub name: &'static str,
    pub usage: &'static str,
    pub desc: &'static str,
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec { name: "help", usage: "/help", desc: "快捷键与命令帮助" },
    CommandSpec {
        name: "services",
        usage: "/services",
        desc: "服务设置（F2 统一面板：本地/在线服务、配置、模型参数/权限/用量/历史）",
    },
    CommandSpec { name: "service", usage: "/service", desc: "服务设置（同 /services，F2）" },
    CommandSpec {
        name: "login", usage: "/login", desc: "登录在线 DSH（用户名/密码 + API 令牌）"
    },
    CommandSpec { name: "logout", usage: "/logout", desc: "退出在线 DSH 并清除本机保存的凭据" },
    CommandSpec { name: "dsh", usage: "/dsh", desc: "在线 DSH 连接面板" },
    CommandSpec { name: "strata", usage: "/strata", desc: "打开本地 Strata 控制台" },
    CommandSpec { name: "start", usage: "/start", desc: "启动本地 Strata 运行时" },
    CommandSpec { name: "stop", usage: "/stop", desc: "停止本地 Strata 运行时" },
    CommandSpec { name: "restart", usage: "/restart", desc: "重启本地 Strata 运行时" },
    CommandSpec { name: "verify", usage: "/verify", desc: "校验 Strata API 与一次生成" },
    CommandSpec { name: "status", usage: "/status", desc: "把连接与运行状态写入当前会话" },
    CommandSpec {
        name: "mode",
        usage: "/mode [strata|dsh|provider:id]",
        desc: "选择后端 / 模型提供方（旧面板；F2 服务设置为统一入口）",
    },
    CommandSpec {
        name: "providers", usage: "/providers", desc: "查看与切换在线/本地模型提供方"
    },
    CommandSpec {
        name: "model",
        usage: "/model",
        desc: "选择全部本地/在线模型（旧 /model 面板；F2 服务设置 → 模型）",
    },
    CommandSpec { name: "params", usage: "/params", desc: "模型参数设置（自动/手动）" },
    CommandSpec {
        name: "console",
        usage: "/console",
        desc: "旧控制台面板（/console；F2 服务设置为统一入口）",
    },
    CommandSpec {
        name: "settings", usage: "/settings", desc: "系统设置：语言/主题/插件/快捷键/滚动（F12）"
    },
    CommandSpec { name: "new", usage: "/new", desc: "新建会话（Ctrl+N）" },
    CommandSpec {
        name: "sessions",
        usage: "/sessions",
        desc: "旧历史面板（/sessions；F2 服务设置 → 模型 → 历史会话）",
    },
    CommandSpec {
        name: "history",
        usage: "/history",
        desc: "旧历史面板（同 /sessions；F2 模型设置内也可打开）",
    },
    CommandSpec {
        name: "model_sessions",
        usage: "/model_sessions",
        desc: "当前模型全部项目会话列表（F3；↑↓ 选择、Enter 切换）",
    },
    CommandSpec { name: "clear", usage: "/clear", desc: "清空当前会话内容" },
    CommandSpec { name: "reasoning", usage: "/reasoning", desc: "显示/隐藏右侧思考过程窗格" },
    CommandSpec {
        name: "usage",
        usage: "/usage",
        desc: "旧用量余额面板（/usage；F2 服务设置 → 模型详情实时显示）",
    },
    CommandSpec {
        name: "balance", usage: "/balance", desc: "刷新并显示当前在线模型余额（右上角）"
    },
    CommandSpec {
        name: "permissions",
        usage: "/permissions",
        desc: "旧权限面板（/permissions；F2 服务设置 → 模型 → 权限与审批）",
    },
    CommandSpec {
        name: "project",
        usage: "/project [项目路径]",
        desc: "设置当前会话项目地址；不带参数打开项目会话选择器（按项目查看/选择会话）",
    },
    CommandSpec {
        name: "rounds",
        usage: "/rounds",
        desc: "历史对话选择：跳到对应需求的思考过程并高亮（Alt+H）",
    },
    CommandSpec {
        name: "agent",
        usage: "/agent [任务|on|off|status]",
        desc: "Agent 模式：自主规划并多步调用工具完成任务（不带参数切换模式）",
    },
    CommandSpec {
        name: "code",
        usage: "/code <需求>",
        desc: "编程助手：创建/修改代码并运行测试（自动使用本地工具与 MCP）",
    },
    CommandSpec {
        name: "explain",
        usage: "/explain <文件/主题>",
        desc: "编程助手：讲解代码结构、流程与注意事项",
    },
    CommandSpec {
        name: "review",
        usage: "/review <文件/目录>",
        desc: "编程助手：审查代码正确性、安全与性能问题",
    },
    CommandSpec {
        name: "fix", usage: "/fix <问题>", desc: "编程助手：定位根因、修复代码并运行测试"
    },
    CommandSpec {
        name: "test", usage: "/test <目标>", desc: "编程助手：运行测试、分析失败并修复"
    },
    CommandSpec {
        name: "mcp",
        usage: "/mcp [list|refresh|call|add|remove|enable|disable]",
        desc: "MCP 外部工具：挂载 stdio/HTTP 服务器、列出并执行外部工具",
    },
    CommandSpec {
        name: "attach",
        usage: "/attach <文件路径>|list|clear|remove <N>",
        desc: "上传图片/音频/文本或二进制文件，随下一条消息发送给模型",
    },
    CommandSpec {
        name: "context", usage: "/context", desc: "显示当前设定与已使用的上下文大小（实时估算）"
    },
    CommandSpec {
        name: "compact",
        usage: "/compact [保留最近消息数]",
        desc: "手动压缩本地上下文：较早消息生成摘要并保留最近消息（默认保留最近 6 条，可指定 2–40）",
    },
    CommandSpec {
        name: "autocompact",
        usage: "/autocompact [on|off|threshold <30-95>|keep <2-40>|status]",
        desc: "本地模型上下文自动压缩：开关、触发阈值、保留条数与状态（保存到 [context]）",
    },
    CommandSpec {
        name: "network",
        usage: "/network [on|off|status]",
        desc: "本地模型联网开关（默认关闭，仅本次会话有效；开启需输入系统密码确认；别名 /net）",
    },
    CommandSpec {
        name: "parallel",
        usage: "/parallel <任务>|status|clear|stop",
        desc: "多模型并行：同时向所有已连接模型发任务，实时显示状态与 token",
    },
    CommandSpec {
        name: "detail",
        usage: "/detail",
        desc: "把当前对话详细内容写入项目 .rmat/conversations 并显示路径",
    },
    CommandSpec {
        name: "queue",
        usage: "/queue",
        desc: "查看和管理排队请求（/queue 或 Alt+` 快捷面板；F12 可绑定快捷键）",
    },
    CommandSpec { name: "rename", usage: "/rename [新名称]", desc: "修改当前会话名称" },
    CommandSpec {
        name: "save",
        usage: "/save [路径]",
        desc: "保存当前聊天记录到本地（可指定保存路径与格式）",
    },
    CommandSpec { name: "sidebar", usage: "/sidebar", desc: "显示/隐藏侧栏" },
    CommandSpec { name: "theme", usage: "/theme", desc: "切换主题（极光 / 余烬 / 单色）" },
    CommandSpec {
        name: "quit",
        usage: "/quit",
        desc: "退出 RMAT（唯一退出方式；模型运行或队列非空时弹出确认）",
    },
];

pub fn find_command(name: &str) -> Option<&'static CommandSpec> {
    let canonical = match name {
        "upload" | "file" => "attach",
        "compress" => "compact",
        "auto-compact" | "auto_compact" => "autocompact",
        "ctx" => "context",
        "net" => "network",
        "multi" | "broadcast" | "parallel-run" => "parallel",
        "details" | "conversations" => "detail",
        other => other,
    };
    COMMANDS.iter().find(|c| c.name == canonical)
}

/// 斜杠命令菜单匹配：仅当输入以 `/` 开头且尚无空白时返回候选。
pub fn command_matches(input: &str) -> Vec<&'static CommandSpec> {
    let Some(rest) = input.strip_prefix('/') else { return Vec::new() };
    if rest.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let lower = rest.to_ascii_lowercase();
    COMMANDS.iter().filter(|c| c.name.starts_with(&lower)).collect()
}

#[derive(Debug, Clone)]
pub enum PickerSelection {
    Local { model: String },
    Dsh { selection: DshModelSelection },
    Provider { provider_id: String, model: String },
}

#[derive(Debug, Clone)]
pub struct PickerEntry {
    pub header: bool,
    pub title: String,
    pub detail: String,
    /// 详情前缀（不含思考档位），用于在 DSH 切换档位时刷新详情。
    pub base_detail: String,
    pub selection: Option<PickerSelection>,
    pub current: bool,
    /// DSH 模型可用的思考档位；空表示不支持。
    pub efforts: Vec<String>,
    pub effort_index: Option<usize>,
}

/// 检测到的本地/在线模型（F3 用量/余额、F4 选择、F5 权限、F6 控制台共用）。
#[derive(Debug, Clone)]
pub struct DetectedModel {
    /// 与 active_model_key / [model_permissions] / [model_params] 一致的模型键。
    pub key: String,
    pub backend: BackendKind,
    pub provider_id: Option<String>,
    pub model_id: String,
    pub name: String,
    /// 本地模型（Strata / 本地提供方）还是在线模型（DSH / 在线提供方）。
    pub local: bool,
    /// 是否为当前激活模型。
    pub active: bool,
    pub available: bool,
    pub status: String,
    pub detail: String,
    pub context_length: Option<u64>,
    pub dsh_selection: Option<DshModelSelection>,
}

impl DetectedModel {
    pub fn class_label(&self) -> &'static str {
        if self.local { "本地" } else { "在线" }
    }

    pub fn backend_label(&self) -> String {
        match &self.backend {
            BackendKind::Strata => "本地 Strata".to_string(),
            BackendKind::Dsh => "在线 DSH".to_string(),
            BackendKind::Provider(id) => match &self.provider_id {
                Some(pid) if pid == id => {
                    format!("{}提供方 {}", self.class_label(), self.detail.split(" · ").next().unwrap_or(id))
                }
                _ => format!("提供方 {id}"),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub is_new: bool,
    pub backend: BackendKind,
    pub key: String,
    pub title: String,
    pub detail: String,
    pub preview: String,
    pub messages: Vec<Message>,
    pub current: bool,
    pub remote_only: bool,
    /// 该会话所属项目地址（本地路径 / DSH 工作目录）。
    pub project_path: String,
    pub updated_at: i64,
}

/// 当前会话中的一轮历史对话（需求）及其关联的思考过程消息 ID。
#[derive(Debug, Clone)]
pub struct RoundEntry {
    pub demand: String,
    pub created_at: i64,
    pub user_index: usize,
    pub thinking_ids: Vec<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProjectEntry {
    /// true 表示「全部项目」聚合行。
    pub all: bool,
    pub path: String,
    pub count: usize,
    pub latest: i64,
    /// 当前会话的项目地址等于该行路径。
    pub current: bool,
}

/// F3/项目选择器的本地历史删除目标。
#[derive(Debug, Clone)]
pub enum HistoryDeleteTarget {
    Conversation { id: String, title: String, backend: BackendKind, project_path: String, remote_only: bool },
    Project { path: String, count: usize },
}

#[derive(Debug, Clone)]
pub struct HistoryDeleteState {
    pub target: HistoryDeleteTarget,
    pub return_to: OverlayKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendAction {
    Switch,
    DeepSeekApiKey,
    DeepSeekAccount,
}

#[derive(Debug, Clone)]
pub struct BackendEntry {
    pub kind: BackendKind,
    pub action: BackendAction,
    pub title: String,
    pub detail: String,
    pub current: bool,
    /// 分类标题行（不可选择，仅用于本地/在线/功能分区显示）。
    pub header: bool,
}

/// 排队等待执行的用户需求。
#[derive(Debug, Clone)]
pub struct QueueItem {
    pub id: u64,
    pub text: String,
    pub backend: BackendKind,
    pub created_at: i64,
    pub attachments: Vec<Attachment>,
}

/// 需要用户在弹窗中确认的 DSH 工具审批请求。
#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
    pub client_id: String,
    pub event_id: String,
    pub agent_id: String,
    pub tool_name: String,
    pub call_id: Option<String>,
    pub reason: Option<String>,
    pub display_reason: Option<String>,
    pub request_excerpt: String,
    pub category: ToolCategory,
    /// 本地模型工具审批：对应本地工具调用 ID；DSH 审批为 None。
    pub local_call_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmMode {
    Menu,
    Supplement,
}

#[derive(Debug, Clone)]
pub struct QueueEditState {
    pub index: usize,
    pub editor: InputEditor,
}

#[derive(Debug, Clone)]
pub struct NewSessionSetupState {
    pub name: InputEditor,
    pub project: InputEditor,
    pub folder: InputEditor,
    pub focus: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SaveState {
    pub path: InputEditor,
    pub focus: usize,
    pub include_reasoning: bool,
    pub include_tools: bool,
}

#[derive(Debug)]
pub enum AppEvent {
    StrataInit {
        discovery: StrataDiscovery,
        status: StrataStatus,
    },
    StrataProbed(StrataStatus),
    StrataOpDone {
        op: StrataOp,
        result: Result<String, String>,
    },
    HardwareDetected(HardwareInfo),
    HardwareUsage(SystemMetrics),
    ProvidersDiscovered(ProviderDiscovery),
    ProviderBalance {
        provider_id: String,
        status: BalanceStatus,
    },
    LocalStream {
        seq: u64,
        session_id: String,
        assistant_id: String,
        item: ChatStreamItem,
    },
    LocalDone {
        seq: u64,
        session_id: String,
        assistant_id: String,
        result: Result<ChatOutcome, String>,
    },
    LocalToolDone {
        seq: u64,
        call_id: String,
        output: String,
        is_error: bool,
    },
    McpDiscovered {
        seq: u64,
        name: String,
        result: Result<Vec<McpToolInfo>, String>,
    },
    McpCallDone {
        seq: u64,
        server: String,
        tool: String,
        result: Result<String, String>,
    },
    ModelRunStream {
        run_id: u64,
        item: ChatStreamItem,
    },
    ModelRunUpdate {
        run_id: u64,
        content: String,
        reasoning: String,
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
        total_tokens: Option<u64>,
    },
    ModelRunDone {
        run_id: u64,
        result: Result<ChatOutcome, String>,
    },
    ModelRunDshSession {
        run_id: u64,
        session_id: String,
    },
    VoicePartial {
        seq: u64,
        result: Result<String, String>,
    },
    VoiceDone {
        seq: u64,
        result: Result<String, String>,
    },
    ProviderQuickChecked(Box<ProviderState>),
    NetworkAuthChecked {
        seq: u64,
        result: Result<(), String>,
    },
    DshAccountAuthStarted {
        seq: u64,
        authorize_url: String,
    },
    DshAccountAuthFinished {
        seq: u64,
        result: Result<DshAccount, String>,
    },
    DeepSeekAccountChecked {
        seq: u64,
        switch_after: bool,
        result: DeepSeekAccountCheckResult,
    },
    LocalServiceOpDone {
        service_id: String,
        action: String,
        result: Result<Option<u32>, String>,
    },
    LocalDiskModelsScanned {
        seq: u64,
        result: Result<Vec<LocalDiskModel>, String>,
    },
    LocalServiceDownloadDone {
        service_id: String,
        model: String,
        result: Result<Option<u32>, String>,
    },
    ServiceModelSearchResults {
        seq: u64,
        result: Result<Vec<String>, String>,
    },
    DshConnected {
        seq: u64,
        client: Arc<DshClient>,
        account: DshAccount,
        sessions: Vec<DshSessionSummary>,
        catalog: DshModelCatalog,
        verify: DshVerifyInfo,
        permission_catalog: DshPermissionCatalog,
    },
    DshConnectFailed {
        seq: u64,
        error: String,
    },
    DshSessionsRefreshed(Result<Vec<DshSessionSummary>, String>),
    DshLoaded {
        loaded: DshLoadedSession,
        title: Option<String>,
        model: Option<DshModelSelection>,
    },
    DshLoadFailed(String),
    DshSessionCreated {
        turn_seq: u64,
        session_id: String,
    },
    DshTurnUpdate {
        turn_seq: u64,
        session_id: String,
        update: DshTurnUpdate,
    },
    DshTurnFinished {
        turn_seq: u64,
        session_id: String,
        result: Result<(), String>,
        sessions: Option<Result<Vec<DshSessionSummary>, String>>,
    },
    DshSelectModelDone {
        result: Result<DshModelSelection, String>,
    },
    DshCancelDone {
        session_id: String,
        result: Result<DshLoadedSession, String>,
    },
    DshAccountLoaded {
        seq: u64,
        info: DshAccountInfo,
    },
    DshForward {
        seq: u64,
        frame: DshForwardFrame,
    },
    DshPermissionApplied {
        seq: u64,
        preset: String,
        result: Result<(), String>,
    },
    DshPermissionCatalogLoaded {
        seq: u64,
        result: Result<DshPermissionCatalog, String>,
    },
    ApprovalResolved {
        result: Result<(), String>,
        tool: String,
        allowed: bool,
    },
    DshRenameDone {
        result: Result<(), String>,
        title: String,
        previous: String,
    },
    Exported(Result<PathBuf, String>),
    TerminalBytes {
        data: Vec<u8>,
    },
    TerminalExit,
    QuitAfterStop,
}

/// 将最后一个用户需求的提交时间/总耗时写回消息（结束或取消请求时调用）。
pub(crate) fn record_request_elapsed(
    messages: &mut [Message],
    submitted_at: Option<i64>,
    finished_at: i64,
) -> Option<(i64, u64)> {
    let idx = messages.iter().rposition(|m| m.role == Role::User)?;
    let user = &mut messages[idx];
    let start = submitted_at.filter(|t| *t > 0).unwrap_or(user.created_at);
    if start > 0 {
        user.created_at = start;
    }
    let elapsed = finished_at.saturating_sub(start).max(0) as u64;
    user.total_elapsed_ms = Some(elapsed);
    Some((start, elapsed))
}

pub const HARDWARE_SOURCE_GPU_FALLBACK: &str = "strata";

pub struct App {
    pub http: Client,
    pub paths: Paths,
    pub config: Config,
    pub theme: ThemeKind,
    pub backend: BackendKind,
    pub overlay: Option<OverlayKind>,
    pub should_quit: bool,
    pub needs_clear: bool,
    pub tick: u64,
    /// 无按键/鼠标/粘贴操作的 tick 数（空闲后截断文本自动左滚）。
    pub idle_ticks: u64,
    pub tx: UnboundedSender<AppEvent>,
    pub editor: InputEditor,
    pub menu_selected: usize,
    /// 左侧“执行过程与结果”窗格距底部行数（单栏模式即整体滚动）。
    pub scroll: usize,
    /// 右侧“思考过程”窗格距底部行数。
    pub think_scroll: usize,
    /// 右侧下方“模型调用工具”窗格距底部行数（0 表示跟随底部最新调用）。
    pub tool_scroll: usize,
    /// 工具窗格当前最大可滚动行数（由 UI 渲染时更新；焦点在工具窗格时用于 ↑↓ 滚动限制）。
    pub tool_scroll_max: usize,
    pub toast: Option<Toast>,
    pub show_sidebar: bool,
    pub show_reasoning: bool,

    // 硬件与模型参数
    pub hardware: HardwareInfo,
    pub hardware_ready: bool,
    pub params_selected: usize,

    // 自定义模型提供方
    pub providers: Vec<ProviderState>,
    pub providers_probing: bool,
    pub providers_loaded: bool,
    pub provider_balances: HashMap<String, BalanceStatus>,
    pub balance_refresh_requested: bool,
    pub provider_choices: HashMap<String, String>,
    pending_initial_provider: Option<String>,

    // 本地/自定义提供方会话（OpenAI 兼容后端共享 local_session）
    pub store: SessionStore,
    pub local_session: Session,
    pub local_sessions: Vec<SessionMeta>,
    pub selected_local_model: Option<String>,
    pub local_model_override: bool,
    pub local_generating: bool,
    pub local_task: Option<JoinHandle<()>>,
    pub local_seq: u64,
    /// 当前活动本地请求序号（切换模型后用于区分前后台事件）。
    pub active_local_seq: u64,
    /// 各模型独立项目/会话/运行时工作区。
    pub model_spaces: HashMap<String, ModelWorkspace>,
    /// 模型工作区到会话存储的持久化引用。
    pub model_workspace_links: HashMap<String, ModelWorkspaceState>,
    pub last_tps: Option<f64>,

    // Strata 控制面
    pub strata: StrataDiscovery,
    pub strata_status: StrataStatus,
    pub strata_lifecycle: StrataLifecycle,
    pub strata_busy: bool,
    pub strata_probing: bool,
    pub strata_last_probe: Option<Instant>,
    pub strata_op_msg: Option<(String, bool)>,
    pub auto_start_attempted: bool,
    strata_gpu_merged: bool,

    // 在线 DSH
    pub dsh_account: Option<DshAccount>,
    pub dsh_status: DshConnStatus,
    pub dsh_client: Option<Arc<DshClient>>,
    pub dsh_sessions: Vec<DshSessionSummary>,
    pub dsh_catalog: Option<DshModelCatalog>,
    pub dsh_active_session: Option<String>,
    pub dsh_title: Option<String>,
    pub dsh_messages: Vec<Message>,
    pub dsh_selected_model: Option<DshModelSelection>,
    pub dsh_run_state: DshRunState,
    pub dsh_polling: bool,
    pub dsh_task: Option<JoinHandle<()>>,
    pub dsh_loading_session: bool,
    pub dsh_connect_seq: u64,
    pub dsh_turn_seq: u64,
    /// 当前活动 DSH 回合序号（切换模型后用于区分前后台事件）。
    pub active_dsh_turn_seq: u64,
    pub login_in_progress: bool,
    pub login_form: LoginForm,
    pub dsh_account_info: DshAccountInfo,
    pub dsh_account_loading: bool,
    // F2 快速配置：DeepSeek API Key / DeepSeek 账号网页登录
    pub deepseek_key_field: LoginField,
    pub deepseek_key_error: Option<String>,
    pub deepseek_key_submitting: bool,
    pub account_auth_url: String,
    pub account_auth_status: String,
    pub account_auth_error: Option<String>,
    pub account_auth_task: Option<JoinHandle<()>>,
    pub account_auth_seq: u64,
    pub dsh_switch_after_connect: bool,
    /// DeepSeek 账号网页登录授权后的访问/运行检测结果（只有验证通过才显示已登录）。
    pub deepseek_account_check: DeepSeekAccountCheckState,
    // 本地模型联网开关（默认关闭，仅本次会话有效；开启需系统密码确认）
    pub network_enabled: bool,
    pub network_auth_editor: InputEditor,
    pub network_auth_error: Option<String>,
    pub network_auth_submitting: bool,
    pub network_auth_task: Option<JoinHandle<()>>,
    pub network_auth_seq: u64,
    pub network_auth_return: Option<OverlayKind>,

    // 模型选择弹层
    pub picker_entries: Vec<PickerEntry>,
    pub picker_selected: usize,
    pub picker_scroll: usize,

    // 检测到的模型清单：F3 用量/余额、F5 权限、F6 控制台共用
    pub permission_models: Vec<DetectedModel>,
    pub permissions_model_selected: usize,
    pub permissions_focus_list: bool,
    pub permissions_model_scroll: usize,
    pub usage_models: Vec<DetectedModel>,
    pub usage_selected: usize,
    pub usage_scroll: usize,
    /// F3 冻结快照：打开/按 R 时才更新，避免后台流式/余额变化导致面板数字来回跳动。
    pub usage_totals_snapshot: HashMap<String, (TokenTotals, usize)>,
    pub usage_balance_snapshot: HashMap<String, String>,
    pub console_models: Vec<DetectedModel>,
    pub console_selected: usize,
    pub console_scroll: usize,
    pub console_focus_list: bool,
    pub console_setting_selected: usize,

    // F12 系统设置弹层
    pub settings_selected: usize,
    pub settings_scroll: usize,

    // F4 本地模型服务与 F6 实时硬盘本地模型监测
    pub local_services: Vec<LocalServiceEntry>,
    pub local_service_selected: usize,
    pub picker_focus_services: bool,
    pub local_service_editor: Option<LocalServiceEditorForm>,
    pub local_service_pids: HashMap<String, u32>,
    pub local_service_op_msg: Option<(String, bool)>,
    pub local_disk_models: Vec<LocalDiskModel>,
    pub local_disk_models_scanning: bool,
    pub local_disk_models_scan_seq: u64,
    pub local_disk_models_last_scan: Option<Instant>,
    pub local_disk_models_error: Option<String>,
    pub local_model_candidates: Vec<LocalModelCandidate>,
    pub local_model_picker_selected: usize,
    pub local_model_picker_scroll: usize,
    pub local_model_picker_target: Option<DetectedModel>,
    pub local_model_picker_return_to_services: bool,
    pub local_service_editor_return_to_services: bool,

    // F2 服务设置（统一整合 F2–F6）
    pub services_tab: ServicesTab,
    pub services_level: ServicesLevel,
    pub services_selected: usize,
    pub services_scroll: usize,
    pub services_service: Option<ServiceTarget>,
    pub services_service_selected: usize,
    pub services_service_scroll: usize,
    pub services_model: Option<DetectedModel>,
    pub services_model_selected: usize,
    pub services_model_scroll: usize,
    pub services_pending_return: Option<ServicesPendingReturn>,
    pub online_provider_editor: Option<OnlineProviderEditorForm>,
    pub service_search: Option<ServiceModelSearchState>,

    // 历史聊天记录弹层
    pub history_entries: Vec<HistoryEntry>,
    pub history_delete: Option<HistoryDeleteState>,
    /// 已从本地隐藏的 DSH 远端会话 ID（本地删除不影响远端历史）。
    pub deleted_remote_sessions: HashSet<String>,
    pub history_selected: usize,
    pub history_scroll: usize,
    pub history_preview_scroll: usize,

    // 后端 / 提供方选择弹层
    pub backend_entries: Vec<BackendEntry>,
    pub backend_selected: usize,
    pub backend_scroll: usize,

    pub help_scroll: usize,

    // 退出确认（仅 /quit 命令可退出）
    pub quit_selected: usize,
    pub quit_waiting: bool,
    quit_prev_queue_paused: bool,

    // 实时硬件使用率
    pub metrics: SystemMetrics,
    pub monitor_task: Option<JoinHandle<()>>,

    // 排队需求与 DSH 审批
    pub queue: Vec<QueueItem>,
    pub queue_selected: usize,
    pub queue_paused: bool,
    pub queue_next_id: u64,
    pub queue_editor: Option<QueueEditState>,
    pub approval_queue: VecDeque<ApprovalPrompt>,
    pub confirm_selected: usize,
    pub confirm_mode: ConfirmMode,
    pub confirm_editor: InputEditor,
    pub current_request_text: Option<String>,
    /// 当前正在执行的请求提交时间（毫秒时间戳；包含排队等待时间）
    pub active_request_submitted_at: Option<i64>,
    /// 队列派发时暂存的原始提交时间，由 send_* 创建用户消息时消费
    pending_submission_at: Option<i64>,
    /// 取消 DSH 请求时记录的 (提交时间, 总耗时)，用于 DshCancelDone 重新载入消息后回填
    pending_cancel_timing: Option<(i64, u64)>,
    pub dsh_forward_task: Option<JoinHandle<()>>,
    pub dsh_forward_client_id: Option<String>,
    /// 事件流专用 API Cookie：$events/result 必须由同一 Peer（同 Cookie）回传。
    pub dsh_forward_cookie: Option<String>,
    pub dsh_permission_catalog: Option<DshPermissionCatalog>,
    pub dsh_permission_applying: bool,

    // 权限、重命名与导出
    pub permissions_selected: usize,
    pub permissions_editor: Option<InputEditor>,
    pub rename_editor: InputEditor,
    pub save_state: Option<SaveState>,
    pub new_session_setup: Option<NewSessionSetupState>,

    // 会话项目地址与项目会话选择
    pub dsh_project_path: String,
    /// DSH 当前会话的模型产物目录 PRJ 与聊天归档目录 UD（新会话保存位置设置）。
    pub dsh_prj_dir: String,
    pub dsh_ud_dir: String,
    pub history_project_filter: Option<String>,
    /// 历史弹层范围：false=当前模型+当前项目（F2 服务设置历史）；true=当前模型全部项目会话（F3 模型会话）。
    pub history_all_projects: bool,
    pub project_entries: Vec<ProjectEntry>,
    pub projects_selected: usize,
    pub projects_scroll: usize,
    pub projects_editor: Option<InputEditor>,

    // 思考过程折叠、历史对话定位与工具调用展示
    pub expanded_thinking: HashSet<String>,
    pub highlight_thinking: Option<String>,
    pub think_scroll_to_focus: bool,
    pub pending_thinking_focus: bool,
    pub rounds_entries: Vec<RoundEntry>,
    pub rounds_selected: usize,
    pub rounds_scroll: usize,

    // 窗格焦点与历史输入/命令选择弹层
    pub pane_focus: PaneFocus,
    // 输入框全屏、滚动与鼠标支持（Alt+Enter 切换全屏/复原）
    pub input_fullscreen: bool,
    pub input_scroll: usize,
    pub input_scroll_manual: bool,
    pub input_view_top: usize,
    pub input_total_rows: usize,
    pub input_visible_rows: usize,
    pub input_scrollbar_drag: bool,
    pub input_history_selected: usize,
    pub input_history_scroll: usize,
    pub input_history_preview_scroll: usize,
    pub commands_selected: usize,
    pub commands_scroll: usize,

    // 系统命令行窗口
    pub terminal: TerminalPane,

    // 语音输入状态（Alt+←）
    pub voice: VoiceState,

    // 本地模型工具调用回合状态（工具审批/执行/继续对话）
    pub local_tool_turn: Option<LocalToolTurn>,

    // 鼠标命中区域（每帧由 UI 更新）
    pub ui_rects: UiRects,

    // MCP 外部工具服务器状态与 Agent 模式
    pub mcp_servers: Vec<McpServerState>,
    pub mcp_seq: u64,
    pub mcp_call_seq: u64,
    pub agent_mode: bool,
    pub agent_plan: Vec<String>,

    // 待随下一条消息发送的附件（/attach 添加；发送后清空）
    pub pending_attachments: Vec<Attachment>,

    // 多模型并行运行（/parallel）状态与任务句柄
    pub model_runs: Vec<ModelRun>,
    pub model_run_seq: u64,
    pub model_run_tasks: HashMap<u64, JoinHandle<()>>,

    // 思考/工具窗格选择光标与详情弹层
    pub thinking_selected: usize,
    pub tool_selected: usize,
    pub think_scroll_to_selection: bool,
    pub tool_scroll_to_selection: bool,
    pub detail_scroll: usize,
    pub thinking_detail_index: Option<usize>,
    pub tool_detail_index: Option<usize>,

    // Alt+` 排队快捷面板
    pub queue_picker_selected: usize,
    pub queue_picker_actions: bool,
    pub queue_picker_action: usize,
    pub queue_picker_move_mode: bool,
    pub queue_picker_move_origin: usize,

    // 历史命令后台同步与 Alt+↑/↓ 面板（按模型+会话分范围存储）
    pub history_file_mtime: Option<std::time::SystemTime>,
    pub input_history_scopes: std::collections::BTreeMap<String, Vec<String>>,
    pub history_scope_key: String,
    pub recent_commands_entries: Vec<String>,
    pub recent_commands_selected: usize,
    // Alt+↑ 历史有效用户输入记录快照
    pub input_history_entries: Vec<String>,
    // Alt+→ 上传选择面板（文件/图像/音频）与路径输入
    pub upload_picker_selected: usize,
    pub staged_selected: usize,
    pub attach_path_kind: Option<AttachmentKind>,
    pub attach_path_editor: InputEditor,
}

fn provider_balance_summary(status: &BalanceStatus) -> (String, bool) {
    match status {
        BalanceStatus::Idle => ("余额 --".to_string(), false),
        BalanceStatus::Loading => ("余额 查询中…".to_string(), false),
        BalanceStatus::Ready(list) => {
            if list.is_empty() {
                ("余额 --".to_string(), false)
            } else {
                let parts: Vec<String> =
                    list.iter().map(|b| format!("{} {}", format_amount(&b.total), b.currency)).collect();
                (format!("余额 {}", parts.join(" / ")), true)
            }
        }
        BalanceStatus::Unsupported(_) => ("余额 不可用".to_string(), false),
        BalanceStatus::Error(_) => ("余额 查询失败".to_string(), false),
    }
}

pub(crate) fn dsh_balance_summary(info: &DshAccountInfo, loading: bool) -> (String, bool) {
    if loading {
        return ("余额 查询中…".to_string(), false);
    }
    let join = |wallets: &[DshWallet]| -> String {
        wallets
            .iter()
            .map(|w| format!("{} {}", format_amount(&w.balance), w.currency))
            .collect::<Vec<_>>()
            .join(" / ")
    };
    let normal = join(&info.normal_wallets);
    let bonus = join(&info.bonus_wallets);
    match (normal.is_empty(), bonus.is_empty()) {
        (false, false) => (format!("余额 {normal} + 赠 {bonus}"), true),
        (false, true) => (format!("余额 {normal}"), true),
        (true, false) => (format!("余额 赠 {bonus}"), true),
        (true, true) => {
            if info.signed_in {
                ("余额 --".to_string(), false)
            } else {
                ("余额 不可用".to_string(), false)
            }
        }
    }
}

impl App {
    pub fn new(paths: Paths, config: Config, tx: UnboundedSender<AppEvent>) -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .user_agent(format!("rmat/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| Client::new());

        let theme = ThemeKind::parse(&config.ui.theme);

        let account_res = load_account(&paths.credentials_file());
        let deleted_remote_sessions = history_delete::load_deleted_remote_sessions(&paths);
        let mut toast = None;
        let dsh_account = match account_res {
            Ok(a) => a,
            Err(e) => {
                toast = Some(Toast::new(ToastLevel::Error, format!("读取 DSH 凭据失败：{e}")));
                None
            }
        };
        let dsh_status =
            if dsh_account.is_some() { DshConnStatus::Connecting } else { DshConnStatus::Disconnected };
        let login_form = LoginForm::build(dsh_account.as_ref(), &config.dsh.url);

        let store = SessionStore::new(paths.sessions_dir());
        let saved_ws = load_workspace_state(&paths.workspace_file());
        let model_workspace_links: HashMap<String, ModelWorkspaceState> = saved_ws
            .as_ref()
            .map(|w| w.model_workspaces.iter().cloned().map(|m| (m.key.clone(), m)).collect())
            .unwrap_or_default();
        for link in model_workspace_links.values() {
            if !link.local_project_path.trim().is_empty() {
                store.register_project(&link.local_project_path);
            }
            if !link.dsh_project_path.trim().is_empty() {
                store.register_project(&link.dsh_project_path);
            }
        }
        let restore = restore::build_restore_plan(&paths, &config, &store);
        let local_sessions = store.list();
        let local_session = restore.local_session;
        let backend = restore.backend;
        let pending_initial_provider = restore.pending_initial_provider;
        let selected_local_model = restore.selected_local_model;
        let local_model_override = restore.local_model_override;

        let voice = VoiceState::new(&paths);
        let editor = InputEditor::new(Vec::new());
        let history_file_mtime = None;

        let mut strata = StrataDiscovery::default();
        strata.effective_base_url =
            normalize_v1_base(&config.strata.base_url).unwrap_or_else(|_| DEFAULT_STRATA_BASE.to_string());

        let dsh_selected_model = DshModelSelection::parse_config(&config.dsh.model);
        let show_sidebar = config.ui.show_sidebar;
        let show_reasoning = config.ui.show_reasoning;
        let initial_dsh_project = restore.dsh_project_path;
        let initial_dsh_prj_dir = restore.dsh_prj_dir;
        let initial_dsh_ud_dir = restore.dsh_ud_dir;
        let restored_dsh_active = restore.dsh_active_session;
        let restored_dsh_title = restore.dsh_title;
        let restored_dsh_messages = restore.dsh_messages;
        let terminal_project = if backend == BackendKind::Dsh {
            initial_dsh_project.clone()
        } else {
            local_session.project_path.clone()
        };

        let local_service_pids = local_services::load_local_service_pids(&paths);
        let mut app = Self {
            http,
            paths,
            config,
            theme,
            backend,
            overlay: None,
            should_quit: false,
            needs_clear: false,
            tick: 0,
            idle_ticks: 0,
            tx,
            editor,
            menu_selected: 0,
            scroll: 0,
            think_scroll: 0,
            tool_scroll: 0,
            tool_scroll_max: 0,
            toast,
            show_sidebar,
            show_reasoning,
            hardware: HardwareInfo::default(),
            hardware_ready: false,
            params_selected: 0,
            providers: Vec::new(),
            providers_probing: false,
            providers_loaded: false,
            provider_balances: HashMap::new(),
            balance_refresh_requested: false,
            provider_choices: HashMap::new(),
            pending_initial_provider,
            store,
            local_session,
            local_sessions,
            selected_local_model,
            local_model_override,
            local_generating: false,
            local_task: None,
            local_seq: 0,
            active_local_seq: 0,
            model_spaces: HashMap::new(),
            model_workspace_links,
            last_tps: None,
            strata,
            strata_status: StrataStatus::default(),
            strata_lifecycle: StrataLifecycle::Unknown,
            strata_busy: false,
            strata_probing: false,
            strata_last_probe: None,
            strata_op_msg: None,
            auto_start_attempted: false,
            strata_gpu_merged: false,
            dsh_account,
            dsh_status,
            dsh_client: None,
            dsh_sessions: Vec::new(),
            dsh_catalog: None,
            dsh_active_session: restored_dsh_active,
            dsh_title: restored_dsh_title,
            dsh_messages: restored_dsh_messages,
            dsh_selected_model,
            dsh_run_state: DshRunState::default(),
            dsh_polling: false,
            dsh_task: None,
            dsh_loading_session: false,
            dsh_connect_seq: 0,
            dsh_turn_seq: 0,
            active_dsh_turn_seq: 0,
            login_in_progress: false,
            login_form,
            dsh_account_info: DshAccountInfo::default(),
            dsh_account_loading: false,
            deepseek_key_field: LoginField::new(
                "DeepSeek API Key",
                String::new(),
                true,
                "sk-...（platform.deepseek.com 创建；保存时 AES-256-GCM 加密）",
            ),
            deepseek_key_error: None,
            deepseek_key_submitting: false,
            account_auth_url: String::new(),
            account_auth_status: String::new(),
            account_auth_error: None,
            account_auth_task: None,
            account_auth_seq: 0,
            dsh_switch_after_connect: false,
            deepseek_account_check: DeepSeekAccountCheckState::Unknown,
            network_enabled: false,
            network_auth_editor: InputEditor::new(Vec::new()),
            network_auth_error: None,
            network_auth_submitting: false,
            network_auth_task: None,
            network_auth_seq: 0,
            network_auth_return: None,
            picker_entries: Vec::new(),
            picker_selected: 0,
            picker_scroll: 0,
            permission_models: Vec::new(),
            permissions_model_selected: 0,
            permissions_focus_list: false,
            permissions_model_scroll: 0,
            usage_models: Vec::new(),
            usage_selected: 0,
            usage_scroll: 0,
            usage_totals_snapshot: HashMap::new(),
            usage_balance_snapshot: HashMap::new(),
            console_models: Vec::new(),
            console_selected: 0,
            console_scroll: 0,
            console_focus_list: true,
            console_setting_selected: 0,
            settings_selected: 0,
            settings_scroll: 0,
            local_services: Vec::new(),
            local_service_selected: 0,
            picker_focus_services: false,
            local_service_editor: None,
            local_service_pids,
            local_service_op_msg: None,
            local_disk_models: Vec::new(),
            local_disk_models_scanning: false,
            local_disk_models_scan_seq: 0,
            local_disk_models_last_scan: None,
            local_disk_models_error: None,
            local_model_candidates: Vec::new(),
            local_model_picker_selected: 0,
            local_model_picker_scroll: 0,
            local_model_picker_target: None,
            local_model_picker_return_to_services: false,
            local_service_editor_return_to_services: false,
            services_tab: ServicesTab::Local,
            services_level: ServicesLevel::List,
            services_selected: 0,
            services_scroll: 0,
            services_service: None,
            services_service_selected: 0,
            services_service_scroll: 0,
            services_model: None,
            services_model_selected: 0,
            services_model_scroll: 0,
            services_pending_return: None,
            online_provider_editor: None,
            service_search: None,
            history_entries: Vec::new(),
            history_delete: None,
            deleted_remote_sessions,
            history_selected: 0,
            history_scroll: 0,
            history_preview_scroll: 0,
            backend_entries: Vec::new(),
            backend_selected: 0,
            backend_scroll: 0,
            help_scroll: 0,
            quit_selected: 0,
            quit_waiting: false,
            quit_prev_queue_paused: false,
            metrics: SystemMetrics::default(),
            monitor_task: None,
            queue: Vec::new(),
            queue_selected: 0,
            queue_paused: false,
            queue_next_id: 0,
            queue_editor: None,
            approval_queue: VecDeque::new(),
            confirm_selected: 0,
            confirm_mode: ConfirmMode::Menu,
            confirm_editor: InputEditor::new(Vec::new()),
            current_request_text: None,
            active_request_submitted_at: None,
            pending_submission_at: None,
            pending_cancel_timing: None,
            dsh_forward_task: None,
            dsh_forward_client_id: None,
            dsh_forward_cookie: None,
            dsh_permission_catalog: None,
            dsh_permission_applying: false,
            permissions_selected: 0,
            permissions_editor: None,
            rename_editor: InputEditor::new(Vec::new()),
            save_state: None,
            new_session_setup: None,
            dsh_project_path: initial_dsh_project,
            dsh_prj_dir: initial_dsh_prj_dir,
            dsh_ud_dir: initial_dsh_ud_dir,
            history_project_filter: None,
            history_all_projects: false,
            project_entries: Vec::new(),
            projects_selected: 0,
            projects_scroll: 0,
            projects_editor: None,
            expanded_thinking: HashSet::new(),
            highlight_thinking: None,
            think_scroll_to_focus: false,
            pending_thinking_focus: false,
            rounds_entries: Vec::new(),
            rounds_selected: 0,
            rounds_scroll: 0,
            pane_focus: PaneFocus::Input,
            input_fullscreen: false,
            input_scroll: 0,
            input_scroll_manual: false,
            input_view_top: 0,
            input_total_rows: 1,
            input_visible_rows: 1,
            input_scrollbar_drag: false,
            input_history_selected: 0,
            input_history_scroll: 0,
            input_history_preview_scroll: 0,
            commands_selected: 0,
            commands_scroll: 0,
            terminal: TerminalPane::new(&terminal_project),
            voice,
            local_tool_turn: None,
            ui_rects: UiRects::default(),
            mcp_servers: Vec::new(),
            mcp_seq: 0,
            mcp_call_seq: 0,
            agent_mode: false,
            agent_plan: Vec::new(),
            pending_attachments: Vec::new(),
            model_runs: Vec::new(),
            model_run_seq: 0,
            model_run_tasks: HashMap::new(),
            thinking_selected: 0,
            tool_selected: 0,
            think_scroll_to_selection: false,
            tool_scroll_to_selection: false,
            detail_scroll: 0,
            thinking_detail_index: None,
            tool_detail_index: None,
            queue_picker_selected: 0,
            queue_picker_actions: false,
            queue_picker_action: 0,
            queue_picker_move_mode: false,
            queue_picker_move_origin: 0,
            history_file_mtime,
            input_history_scopes: std::collections::BTreeMap::new(),
            history_scope_key: String::new(),
            recent_commands_entries: Vec::new(),
            recent_commands_selected: 0,
            input_history_entries: Vec::new(),
            upload_picker_selected: 0,
            staged_selected: 0,
            attach_path_kind: None,
            attach_path_editor: InputEditor::new(Vec::new()),
        };
        app.init_input_history_scope();
        app
    }

    // ───────────────────────────── 生命周期 ─────────────────────────────

    pub fn startup(&mut self) {
        self.spawn_strata_init();
        self.spawn_hardware_detect();
        self.refresh_mcp_servers();
        if let Some(task) = self.monitor_task.take() {
            task.abort();
        }
        {
            let (metric_tx, mut metric_rx) = tokio::sync::mpsc::unbounded_channel();
            let app_tx = self.tx.clone();
            let handle = tokio::spawn(async move {
                let sampler = sysmon::spawn_monitor(metric_tx);
                while let Some(metrics) = metric_rx.recv().await {
                    if app_tx.send(AppEvent::HardwareUsage(metrics)).is_err() {
                        break;
                    }
                }
                sampler.abort();
            });
            self.monitor_task = Some(handle);
        }
        if let Some(account) = self.dsh_account.clone() {
            self.spawn_dsh_connect(account, false);
        } else if self.backend == BackendKind::Dsh {
            self.open_login();
        }
        let _ = self.write_conversation_detail();
    }

    pub fn shutdown(&mut self) {
        let _ = self.sync_session_archive();
        self.terminal.shutdown();
        self.voice.shutdown();
        if let Some(task) = self.local_task.take() {
            task.abort();
        }
        if let Some(submitted) = self.active_request_submitted_at.take() {
            match &self.backend {
                BackendKind::Dsh => {
                    let _ = record_request_elapsed(&mut self.dsh_messages, Some(submitted), now_millis());
                }
                BackendKind::Strata | BackendKind::Provider(_) => {
                    let _ = record_request_elapsed(
                        &mut self.local_session.messages,
                        Some(submitted),
                        now_millis(),
                    );
                }
            }
        }
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        if let Some(task) = self.monitor_task.take() {
            task.abort();
        }
        if let Some(task) = self.dsh_forward_task.take() {
            task.abort();
        }
        if let Some(task) = self.network_auth_task.take() {
            task.abort();
        }
        self.network_auth_editor.clear();
        self.network_enabled = false;
        for (_, task) in self.model_run_tasks.drain() {
            task.abort();
        }
        for space in self.model_spaces.values_mut() {
            if let Some(task) = space.runtime.local_task.take() {
                task.abort();
            }
            if let Some(task) = space.runtime.dsh_task.take() {
                task.abort();
            }
            if let Some(session) = space.local_session.as_mut()
                && session.has_conversation()
            {
                session.touch();
                let _ = self.store.save(session);
            }
        }
        self.refresh_model_workspace_links();
        if self.local_generating {
            if let Some(msg) = self.local_session.messages.iter_mut().rev().find(|m| m.pending) {
                msg.pending = false;
                if msg.error.is_none() {
                    msg.error = Some("RMAT 退出，生成已中断".to_string());
                }
            }
            self.local_session.touch();
            let _ = self.store.save(&self.local_session);
        }
        if self.backend != BackendKind::Dsh && self.local_session.has_conversation() {
            self.local_session.touch();
            let _ = self.store.save(&self.local_session);
        }
        if self.dsh_active_session.is_some() && !self.dsh_messages.is_empty() {
            self.save_dsh_cache();
        }
        self.persist_current_input_history();
        self.save_workspace_state();
    }

    pub fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.toast = Some(Toast::new(level, text));
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        self.idle_ticks = self.idle_ticks.saturating_add(1);
        self.refresh_input_history_from_disk();
        self.voice_tick();
        // F4：本地模型服务实时检测；F6：硬盘本地模型实时监测与模型清单刷新。
        match self.overlay {
            Some(OverlayKind::Models) => {
                if self.tick.is_multiple_of(30) {
                    self.refresh_local_services();
                    if !self.providers_probing {
                        self.spawn_providers_discover();
                    }
                    if !self.strata_probing && !self.strata_busy {
                        self.spawn_strata_probe();
                    }
                }
            }
            Some(OverlayKind::Services) => {
                if self.tick.is_multiple_of(24) {
                    self.refresh_services_state();
                }
                if self.tick.is_multiple_of(72) {
                    if !self.providers_probing {
                        self.spawn_providers_discover();
                    }
                    if !self.strata_probing && !self.strata_busy {
                        self.spawn_strata_probe();
                    }
                }
                if !self.local_disk_models_scanning
                    && self.local_disk_models_last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
                {
                    self.spawn_local_disk_scan();
                }
            }
            Some(OverlayKind::Console) | Some(OverlayKind::LocalModelPicker) => {
                if self.tick.is_multiple_of(24) {
                    self.refresh_local_services();
                    if self.overlay == Some(OverlayKind::Console) {
                        self.refresh_console_models();
                    }
                }
                if self.tick.is_multiple_of(72) && !self.providers_probing {
                    self.spawn_providers_discover();
                }
                if !self.local_disk_models_scanning
                    && self.local_disk_models_last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
                {
                    self.spawn_local_disk_scan();
                }
            }
            _ => {}
        }
        if let Some(t) = &self.toast
            && Instant::now() >= t.expires_at
        {
            self.toast = None;
        }
        let due = self.strata_last_probe.map(|t| t.elapsed() >= Duration::from_secs(4)).unwrap_or(true);
        if due && !self.strata_probing && !self.strata_busy {
            self.spawn_strata_probe();
        }
    }

    // ───────────────────────────── 通用查询 ─────────────────────────────

    pub fn active_backend_key(&self) -> String {
        self.backend.key()
    }

    pub fn find_provider(&self, id: &str) -> Option<&ProviderState> {
        self.providers.iter().find(|p| p.id() == id)
    }

    pub fn backend_display_name(&self) -> String {
        match &self.backend {
            BackendKind::Strata => "本地 Strata".to_string(),
            BackendKind::Dsh => "在线 DSH".to_string(),
            BackendKind::Provider(id) => {
                self.find_provider(id).map(|p| p.name()).unwrap_or_else(|| format!("提供方 {id}"))
            }
        }
    }

    pub fn backend_short_label(&self) -> String {
        match &self.backend {
            BackendKind::Strata => "Strata".to_string(),
            BackendKind::Dsh => "DSH".to_string(),
            BackendKind::Provider(id) => {
                self.find_provider(id).map(|p| p.name()).unwrap_or_else(|| id.clone())
            }
        }
    }

    pub fn backend_is_local(&self) -> Option<bool> {
        match &self.backend {
            BackendKind::Strata => Some(true),
            BackendKind::Dsh => Some(false),
            BackendKind::Provider(id) => self.find_provider(id).map(|p| p.config.kind == ProviderKind::Local),
        }
    }

    pub fn is_dsh(&self) -> bool {
        self.backend == BackendKind::Dsh
    }

    pub fn active_generating(&self) -> bool {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => self.local_generating,
            BackendKind::Dsh => self.dsh_polling,
        }
    }

    pub fn active_messages(&self) -> &[Message] {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => &self.local_session.messages,
            BackendKind::Dsh => &self.dsh_messages,
        }
    }

    pub(crate) fn dsh_title_is_generic(&self) -> bool {
        self.dsh_title
            .as_deref()
            .map(str::trim)
            .is_none_or(|v| v.is_empty() || v == "新会话" || v == "未命名会话")
    }

    /// 远端会话标题仅在本地未自定义时同步（新会话面板输入的名称不被 DSH 自动标题覆盖）。
    pub(crate) fn update_dsh_title_from_remote(&mut self, title: &str) {
        if self.dsh_title_is_generic() && !title.trim().is_empty() {
            self.dsh_title = Some(title.to_string());
        }
    }

    pub fn active_title(&self) -> String {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => {
                if self.local_session.has_conversation() {
                    self.local_session.title.clone()
                } else {
                    "新会话".to_string()
                }
            }
            BackendKind::Dsh => self
                .dsh_title
                .as_deref()
                .map(plain_title)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "新会话".to_string()),
        }
    }

    pub fn active_session_label(&self) -> String {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => self.local_session.id.clone(),
            BackendKind::Dsh => self.dsh_active_session.clone().unwrap_or_else(|| "尚未创建".to_string()),
        }
    }

    pub fn effective_local_model(&self) -> String {
        if let Some(m) = &self.selected_local_model
            && !m.trim().is_empty()
        {
            return m.trim().to_string();
        }
        if !self.config.strata.model.trim().is_empty() {
            return self.config.strata.model.trim().to_string();
        }
        if let Some(m) = &self.strata_status.active_model
            && !m.trim().is_empty()
        {
            return m.trim().to_string();
        }
        if let Some(m) = &self.strata.plan_model
            && !m.trim().is_empty()
        {
            return m.trim().to_string();
        }
        "local".to_string()
    }

    pub fn effective_provider_model(&self, provider: &ProviderState) -> Option<String> {
        let chosen = self.provider_choices.get(provider.id()).map(String::as_str);
        provider.effective_model(chosen)
    }

    pub fn active_model_label(&self) -> String {
        match &self.backend {
            BackendKind::Strata => self.effective_local_model(),
            BackendKind::Dsh => self
                .dsh_selected_model
                .as_ref()
                .map(|m| m.display())
                .unwrap_or_else(|| "默认模型".to_string()),
            BackendKind::Provider(id) => match self.find_provider(id) {
                Some(p) => self.effective_provider_model(p).unwrap_or_else(|| "未选择模型".to_string()),
                None => format!("未知提供方 {id}"),
            },
        }
    }

    pub fn local_model_options(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |value: &str| {
            let v = value.trim();
            if !v.is_empty() && !out.iter().any(|x| x == v) {
                out.push(v.to_string());
            }
        };
        push(&self.effective_local_model());
        if let Some(m) = &self.selected_local_model {
            push(m);
        }
        push(&self.config.strata.model);
        if let Some(m) = &self.strata.plan_model {
            push(m);
        }
        if let Some(m) = &self.strata_status.active_model {
            push(m);
        }
        for m in &self.strata_status.models {
            push(&m.id);
        }
        out
    }

    pub fn local_model_context(&self, id: &str) -> Option<u64> {
        self.strata_status.models.iter().find(|m| m.id == id).and_then(|m| m.context_length).or_else(|| {
            if self.strata_status.active_model.as_deref() == Some(id) {
                self.strata_status.context_length
            } else {
                None
            }
        })
    }

    /// 当前会话的 token 消耗统计。
    pub fn session_token_totals(&self) -> TokenTotals {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => {
                TokenTotals::from_messages(&self.local_session.messages)
            }
            BackendKind::Dsh => {
                if let Some(active) = &self.dsh_active_session
                    && let Some(summary) = self.dsh_sessions.iter().find(|s| &s.id == active)
                    && let Some(u) = &summary.token_usage
                {
                    return TokenTotals {
                        prompt_tokens: u.input_total(),
                        completion_tokens: u.output,
                        total_tokens: u.total(),
                        cache_read_tokens: u.cache_read,
                        cache_write_tokens: u.cache_write,
                    };
                }
                TokenTotals::from_messages(&self.dsh_messages)
            }
        }
    }

    /// 当后端为 DSH 时，远端会话列表可见的累计 token 用量。
    pub fn dsh_remote_token_totals(&self) -> Option<TokenTotals> {
        let mut totals = TokenTotals::default();
        let mut any = false;
        for s in &self.dsh_sessions {
            if let Some(u) = &s.token_usage {
                any = true;
                totals.add_totals(&TokenTotals {
                    prompt_tokens: u.input_total(),
                    completion_tokens: u.output,
                    total_tokens: u.total(),
                    cache_read_tokens: u.cache_read,
                    cache_write_tokens: u.cache_write,
                });
            }
        }
        any.then_some(totals)
    }

    /// 本地缓存中某一后端的累计 token 用量（按消息统计求和）。
    pub fn cached_backend_token_totals(&self, backend_key: &str) -> TokenTotals {
        let mut totals = TokenTotals::default();
        for session in self.store.list_for_backend(backend_key) {
            totals.add_totals(&TokenTotals::from_messages(&session.messages));
        }
        totals
    }

    pub fn backdrop_summary(&self) -> String {
        match &self.backend {
            BackendKind::Strata => format!(
                "本地 Strata · {} · {}",
                if self.strata_status.reachable { "已连接" } else { self.strata_lifecycle.label() },
                self.effective_local_model()
            ),
            BackendKind::Dsh => {
                let status = match &self.dsh_status {
                    DshConnStatus::Connected => "已连接",
                    DshConnStatus::Connecting => "连接中",
                    DshConnStatus::Disconnected => "未登录",
                    DshConnStatus::Error(_) => "连接失败",
                };
                format!("在线 DSH · {status} · {}", self.active_model_label())
            }
            BackendKind::Provider(id) => match self.find_provider(id) {
                Some(p) => format!(
                    "{} · {} · {}",
                    p.name(),
                    if p.reachable { "可用" } else { "不可达" },
                    self.active_model_label()
                ),
                None => format!("提供方 {id} · 未找到"),
            },
        }
    }

    // ───────────────────────────── 持久化辅助 ─────────────────────────────

    pub(crate) fn refresh_local_sessions(&mut self) {
        self.local_sessions = self.store.list();
    }

    pub(crate) fn save_local_session(&mut self) {
        self.local_session.touch();
        if let Err(e) = self.store.save(&self.local_session) {
            self.toast(ToastLevel::Error, format!("保存会话失败：{e}"));
        }
        let _ = self.sync_session_archive();
        self.refresh_local_sessions();
        self.save_workspace_state();
    }

    pub(crate) fn persist_config(&mut self) {
        self.config.ui.theme = self.theme.config_name().to_string();
        self.config.ui.show_reasoning = self.show_reasoning;
        self.config.ui.show_sidebar = self.show_sidebar;
        if let Err(e) = self.config.save(&self.paths.config_file()) {
            self.toast(ToastLevel::Warn, format!("保存配置失败：{e}"));
        }
    }

    pub(crate) fn toggle_notification_sound(&mut self) {
        self.config.ui.notification_sound = !self.config.ui.notification_sound;
        self.persist_config();
        let on = self.config.ui.notification_sound;
        self.toast(
            ToastLevel::Info,
            format!("模型完成提示音：{}（Alt+N 切换）", if on { "开启" } else { "关闭" }),
        );
    }

    pub(crate) fn play_completion_sound(&self) {
        if self.config.ui.notification_sound {
            crate::sound::play_completion_sound();
        }
    }

    pub(crate) fn save_dsh_cache(&mut self) {
        let Some(active) = self.dsh_active_session.clone() else { return };
        if self.dsh_messages.is_empty() {
            return;
        }
        let has_content = self.dsh_messages.iter().any(|m| matches!(m.role, Role::User | Role::Assistant));
        if !has_content {
            return;
        }
        let title = self
            .dsh_title
            .as_deref()
            .map(plain_title)
            .filter(|t| !t.trim().is_empty() && t != "未命名会话")
            .unwrap_or_else(|| title_for_messages(&self.dsh_messages));
        let model = self.dsh_selected_model.as_ref().map(|m| m.to_config_string()).unwrap_or_default();
        let project = if !self.dsh_project_path.trim().is_empty() {
            self.dsh_project_path.trim().to_string()
        } else {
            self.dsh_sessions.iter().find(|s| s.id == active).and_then(|s| s.cwd.clone()).unwrap_or_default()
        };
        let existing = self.store.load(&active).ok().flatten();
        let mut session = Session::dsh_cache(
            &active,
            &title,
            &model,
            &project,
            self.dsh_messages.clone(),
            existing.as_ref(),
        );
        session.prj_dir = self.dsh_prj_dir.trim().to_string();
        session.ud_dir = self.dsh_ud_dir.trim().to_string();
        if let Err(e) = self.store.save(&session) {
            self.toast(ToastLevel::Warn, format!("保存 DSH 历史缓存失败：{e}"));
        }
        let _ = self.sync_session_archive();
        self.refresh_local_sessions();
        self.save_workspace_state();
    }

    pub(crate) fn push_history(&mut self, text: &str) {
        self.sync_input_history_scope();
        self.editor.push_history(text);
        self.persist_current_input_history();
    }

    // ───────────────────────────── 硬件与参数 ─────────────────────────────

    pub(crate) fn spawn_hardware_detect(&mut self) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let info = hardware::detect().await;
            let _ = tx.send(AppEvent::HardwareDetected(info));
        });
    }

    pub(crate) fn apply_hardware_info(&mut self, info: HardwareInfo) {
        self.hardware = info;
        self.hardware_ready = true;
        self.merge_strata_gpu_if_needed();
        if self.config.params.auto {
            self.apply_auto_params(true);
        }
    }

    pub(crate) fn merge_strata_gpu_if_needed(&mut self) {
        if self.hardware_ready && !self.hardware.has_gpu() && self.strata_status.reachable {
            let merged = hardware::merge_strata_gpu(
                &self.hardware,
                self.strata_status.gpu.as_deref(),
                self.strata_status.vram_total_mib,
                self.strata_status.vram_used_mib,
            );
            if merged.gpu_name.is_some() && !self.strata_gpu_merged {
                self.strata_gpu_merged = true;
                self.hardware = merged;
                if self.config.params.auto {
                    self.apply_auto_params(true);
                }
            }
        }
    }

    pub(crate) fn apply_auto_params(&mut self, announce: bool) {
        let rec = if self.hardware_ready {
            hardware::recommended_params(&self.hardware)
        } else {
            let mut p = ModelParams::default();
            p.clamp();
            p
        };
        self.config.params = rec;
        self.persist_config();
        if announce {
            let reason = if self.hardware_ready {
                hardware::recommendation_reason(&self.hardware)
            } else {
                "默认档位".to_string()
            };
            self.toast(ToastLevel::Success, format!("已按硬件自动设置模型参数：{reason}"));
        }
    }

    pub fn request_params_strata(&self) -> RequestParams {
        let p = self.active_model_params();
        let p = &p;
        RequestParams {
            temperature: Some(p.temperature),
            top_p: Some(p.top_p),
            top_k: (p.top_k > 0).then_some(p.top_k),
            max_tokens: Some(p.max_tokens),
            reasoning_effort: p.effective_reasoning_effort().map(ToString::to_string),
            reasoning_budget_tokens: (p.reasoning_budget > 0).then_some(p.reasoning_budget),
        }
    }

    pub fn request_params_generic(&self) -> RequestParams {
        let p = self.active_model_params();
        let p = &p;
        RequestParams {
            temperature: Some(p.temperature),
            top_p: Some(p.top_p),
            top_k: None,
            max_tokens: Some(p.max_tokens),
            reasoning_effort: None,
            reasoning_budget_tokens: None,
        }
    }

    /// 有效上下文预算：配置预算与（可选）服务端/模型上下文上限取较小值。
    pub fn effective_context_budget(&self, server_or_model_context: Option<u64>) -> usize {
        let configured = self.active_model_params().context_budget as u64;
        let capped = match server_or_model_context {
            Some(ctx) if ctx > 0 => configured.min(ctx),
            _ => configured,
        };
        capped.max(1024) as usize
    }

    pub fn prompt_budget(&self, context_budget: usize) -> usize {
        context_budget.saturating_sub(self.active_model_params().max_tokens as usize).max(512)
    }

    pub(crate) fn open_params_overlay(&mut self) {
        self.params_selected = 0;
        self.overlay = Some(OverlayKind::Params);
    }

    pub(crate) fn adjust_param_row(&mut self, row: usize, delta: i32, big: bool) {
        let mut p = self.config.params.clone();
        match row {
            0 => {
                let step = if big { 0.5 } else { 0.1 };
                p.temperature = ((p.temperature + delta as f32 * step) * 100.0).round() / 100.0;
                p.auto = false;
            }
            1 => {
                let step = if big { 0.2 } else { 0.05 };
                p.top_p = ((p.top_p + delta as f32 * step) * 100.0).round() / 100.0;
                p.auto = false;
            }
            2 => {
                let step = if big { 1024 } else { 128 };
                p.max_tokens = (p.max_tokens as i64 + delta as i64 * step).clamp(64, 65_536) as u32;
                p.auto = false;
            }
            3 => {
                let step = if big { 8192 } else { 1024 };
                p.context_budget =
                    (p.context_budget as i64 + delta as i64 * step).clamp(1024, 524_288) as u32;
                p.auto = false;
            }
            4 => {
                let step = if big { 8 } else { 1 };
                p.top_k = (p.top_k as i32 + delta * step).clamp(0, 64) as u32;
                p.auto = false;
            }
            5 => {
                let efforts = ModelParams::EFFORTS;
                let idx = efforts.iter().position(|e| *e == p.reasoning_effort).unwrap_or(0) as i32;
                let next = (idx + delta).rem_euclid(efforts.len() as i32) as usize;
                p.reasoning_effort = efforts[next].to_string();
                p.auto = false;
            }
            6 => {
                let step = if big { 2048 } else { 256 };
                p.reasoning_budget =
                    (p.reasoning_budget as i64 + delta as i64 * step).clamp(0, 65_536) as u32;
                p.auto = false;
            }
            _ => {}
        }
        p.clamp();
        self.config.params = p;
        self.persist_config();
    }

    // ───────────────────────────── 提供方 ─────────────────────────────

    pub(crate) fn spawn_providers_discover(&mut self) {
        if self.providers_probing {
            return;
        }
        self.providers_probing = true;
        let configured = self.config.providers.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let mut exclude = vec![self.strata.effective_base_url.clone()];
        if !self.config.strata.base_url.trim().is_empty()
            && let Ok(b) = normalize_v1_base(&self.config.strata.base_url)
        {
            exclude.push(b);
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.providers_probing = false;
            return;
        };
        handle.spawn(async move {
            let discovery = providers::discover_all(&configured, &http, &exclude).await;
            let _ = tx.send(AppEvent::ProvidersDiscovered(discovery));
        });
    }

    pub(crate) fn handle_providers_discovered(&mut self, discovery: ProviderDiscovery) {
        self.providers_probing = false;
        self.providers_loaded = true;
        self.providers = discovery.states;
        if let Some(note) = discovery.notes.first() {
            self.toast(ToastLevel::Warn, format!("提供方配置提示：{note}"));
        }
        // 若配置的默认后端是自定义提供方，待探测完成后自动切换。
        if let Some(id) = self.pending_initial_provider.take() {
            if self.find_provider(&id).is_some() {
                self.switch_backend(BackendKind::Provider(id));
            } else {
                self.toast(ToastLevel::Warn, format!("未发现默认模型提供方 `{id}`，已使用本地 Strata"));
            }
        }
        // 如果当前激活的提供方已从列表消失（被禁用/移除），回退到本地 Strata。
        if let BackendKind::Provider(id) = self.backend.clone()
            && self.find_provider(&id).is_none()
            && !self.local_generating
        {
            self.toast(ToastLevel::Warn, format!("提供方 `{id}` 已不可用，已回退到本地 Strata"));
            let _ = self.switch_backend_internal(BackendKind::Strata);
        }
        if let BackendKind::Provider(id) = self.backend.clone()
            && self.find_provider(&id).is_some_and(|p| p.config.kind == ProviderKind::Online)
            && !matches!(
                self.provider_balances.get(&id),
                Some(BalanceStatus::Loading)
                    | Some(BalanceStatus::Ready(_))
                    | Some(BalanceStatus::Unsupported(_))
            )
        {
            self.refresh_provider_balance(&id);
        }
    }

    pub(crate) fn refresh_provider_balance(&mut self, provider_id: &str) {
        if matches!(self.provider_balances.get(provider_id), Some(BalanceStatus::Loading)) {
            return;
        }
        let Some(provider) = self.find_provider(provider_id).cloned() else { return };
        if provider.config.kind == ProviderKind::Local {
            self.provider_balances.insert(
                provider_id.to_string(),
                BalanceStatus::Unsupported("本地模型不产生在线余额".to_string()),
            );
            return;
        }
        if !self.config.params.auto && !provider.config.has_balance_source() {
            // 仍然尝试，fetch_balance 会返回 Unsupported 说明。
        }
        self.provider_balances.insert(provider_id.to_string(), BalanceStatus::Loading);
        let cfg = provider.config.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let id = provider_id.to_string();
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        handle.spawn(async move {
            let status = providers::fetch_balance(&cfg, &http).await;
            let _ = tx.send(AppEvent::ProviderBalance { provider_id: id, status });
        });
    }

    pub(crate) fn spawn_dsh_account_refresh(&mut self) {
        let Some(client) = self.dsh_client.clone() else {
            self.dsh_account_info = DshAccountInfo::default();
            return;
        };
        if self.dsh_account_loading {
            return;
        }
        self.dsh_account_loading = true;
        let seq = self.dsh_connect_seq;
        let tx = self.tx.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        handle.spawn(async move {
            let info = client.account_info().await;
            let _ = tx.send(AppEvent::DshAccountLoaded { seq, info });
        });
    }

    pub(crate) fn open_usage_overlay(&mut self) {
        self.usage_models = self.detected_models();
        self.usage_selected = self.usage_models.iter().position(|m| m.active).unwrap_or(0);
        self.usage_scroll = 0;
        self.overlay = Some(OverlayKind::Usage);
        self.refresh_usage_data();
        self.refresh_usage_snapshot();
    }

    pub(crate) fn refresh_usage_models(&mut self) {
        let selected_key = self.usage_models.get(self.usage_selected).map(|m| m.key.clone());
        self.usage_models = self.detected_models();
        if let Some(key) = selected_key {
            self.usage_selected = self
                .usage_models
                .iter()
                .position(|m| m.key == key)
                .or_else(|| self.usage_models.iter().position(|m| m.active))
                .unwrap_or(0);
        } else {
            self.usage_selected = self.usage_models.iter().position(|m| m.active).unwrap_or(0);
        }
        if self.usage_selected >= self.usage_models.len() {
            self.usage_selected = self.usage_models.len().saturating_sub(1);
        }
    }

    pub(crate) fn refresh_usage_data(&mut self) {
        // 刷新所有在线模型（DSH 账号 + 全部在线提供方）的余额，本地模型不产生在线余额。
        if self.dsh_client.is_some() {
            self.spawn_dsh_account_refresh();
        }
        let online_ids: Vec<String> = self
            .providers
            .iter()
            .filter(|p| p.config.kind == ProviderKind::Online)
            .map(|p| p.id().to_string())
            .collect();
        for id in online_ids {
            self.refresh_provider_balance(&id);
        }
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Local) {
            self.provider_balances
                .entry(p.id().to_string())
                .or_insert_with(|| BalanceStatus::Unsupported("本地模型不产生在线余额".to_string()));
        }
    }

    pub fn header_balance_status(&self) -> Option<(String, bool)> {
        match &self.backend {
            BackendKind::Dsh => {
                if !matches!(self.dsh_status, DshConnStatus::Connected) {
                    return None;
                }
                Some(dsh_balance_summary(&self.dsh_account_info, self.dsh_account_loading))
            }
            BackendKind::Provider(id) => {
                let provider = self.find_provider(id)?;
                if provider.config.kind != ProviderKind::Online {
                    return None;
                }
                let status = self.provider_balances.get(id).cloned().unwrap_or(BalanceStatus::Idle);
                Some(provider_balance_summary(&status))
            }
            BackendKind::Strata => None,
        }
    }

    pub(crate) fn refresh_active_balance(&mut self, from_command: bool) {
        match self.backend.clone() {
            BackendKind::Dsh => {
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    if from_command {
                        self.balance_refresh_requested = true;
                        if self.dsh_account_loading {
                            self.toast(ToastLevel::Info, "余额正在刷新，请稍候…");
                        } else {
                            self.toast(ToastLevel::Info, "正在刷新在线 DSH 账号余额…");
                        }
                    }
                    self.spawn_dsh_account_refresh();
                } else if from_command {
                    self.toast(ToastLevel::Warn, "尚未连接在线 DSH，无法刷新余额");
                }
            }
            BackendKind::Provider(id) => {
                if let Some(p) = self.find_provider(&id).cloned() {
                    if p.config.kind == ProviderKind::Online {
                        if from_command {
                            self.balance_refresh_requested = true;
                            self.toast(ToastLevel::Info, format!("正在刷新 {} 余额…", p.name()));
                        }
                        self.refresh_provider_balance(&id);
                    } else if from_command {
                        self.toast(ToastLevel::Info, "当前后端是本地模型，不产生在线余额");
                    }
                } else if from_command {
                    self.toast(ToastLevel::Warn, "模型提供方不存在或已停用");
                }
            }
            BackendKind::Strata => {
                if from_command {
                    self.toast(ToastLevel::Info, "当前后端是本地 Strata，不产生在线余额");
                }
            }
        }
    }

    pub(crate) fn open_backend_overlay(&mut self) {
        self.rebuild_backend_entries();
        self.backend_selected = self
            .backend_entries
            .iter()
            .position(|e| !e.header && e.current)
            .or_else(|| self.backend_entries.iter().position(|e| !e.header))
            .unwrap_or(0);
        self.backend_scroll = 0;
        self.overlay = Some(OverlayKind::Backends);
    }

    pub(crate) fn rebuild_backend_entries(&mut self) {
        let mut entries = Vec::new();
        let header = |title: &str| BackendEntry {
            kind: BackendKind::Strata,
            action: BackendAction::Switch,
            title: title.to_string(),
            detail: String::new(),
            current: false,
            header: true,
        };
        let make_provider_entry = |app: &Self, p: &crate::providers::ProviderState| {
            let key = BackendKind::Provider(p.id().to_string());
            let model = app.effective_provider_model(p).unwrap_or_else(|| "未选择".to_string());
            let kind_label = match p.config.kind {
                ProviderKind::Local => "本地提供方",
                ProviderKind::Online => "在线提供方",
            };
            let mut detail = format!("{kind_label} · {} · 模型 {}", p.status_line(), model);
            if p.config.kind == ProviderKind::Online {
                detail.push_str(&format!(" · key {}", p.config.masked_api_key()));
            }
            BackendEntry {
                kind: key.clone(),
                action: BackendAction::Switch,
                title: p.name().to_string(),
                detail: format!("{} · {}", detail, p.config.base_url),
                current: app.backend == key,
                header: false,
            }
        };

        // 1) 本地后端：Strata 内置推理 + 本地提供方
        entries.push(header("本地后端 · Local（内置推理 / 本地提供方）"));
        let strata_status = if self.strata_status.reachable {
            format!("运行中 · {}", self.effective_local_model())
        } else {
            format!("{} · {}", self.strata_lifecycle.label(), self.effective_local_model())
        };
        entries.push(BackendEntry {
            kind: BackendKind::Strata,
            action: BackendAction::Switch,
            title: "本地 Strata".to_string(),
            detail: format!(
                "本地内置推理 · {strata_status} · 地址 {} · F2 服务设置",
                self.strata.effective_base_url
            ),
            current: self.backend == BackendKind::Strata,
            header: false,
        });
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Local) {
            entries.push(make_provider_entry(self, p));
        }

        // 2) 在线后端：DSH 在线模型网关 + 在线提供方
        entries.push(header("在线后端 · Online（在线 DSH / 在线提供方）"));
        let dsh_detail = match (&self.dsh_account, &self.dsh_status) {
            (Some(a), DshConnStatus::Connected) => {
                let login = match &self.deepseek_account_check {
                    DeepSeekAccountCheckState::LoggedIn { .. } => " · DeepSeek 账号已登录",
                    DeepSeekAccountCheckState::Checking => " · 检测账号登录中…",
                    DeepSeekAccountCheckState::Failed(_) => " · 账号检测未通过",
                    DeepSeekAccountCheckState::Unknown => "",
                };
                format!(
                    "在线 DeepSeek Harness · 已连接{login} · {} · {} 个会话 · F2 服务设置",
                    a.display_url(),
                    self.dsh_sessions.len()
                )
            }
            (Some(a), status) => {
                format!("在线 DeepSeek Harness · {} · {} · F2 服务设置", status.label(), a.display_url())
            }
            (None, _) => "在线 DeepSeek Harness · 未登录（Enter 后登录）· F2 服务设置".to_string(),
        };
        entries.push(BackendEntry {
            kind: BackendKind::Dsh,
            action: BackendAction::Switch,
            title: "在线 DSH".to_string(),
            detail: dsh_detail,
            current: self.backend == BackendKind::Dsh,
            header: false,
        });
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Online) {
            entries.push(make_provider_entry(self, p));
        }

        // 3) 在线 DeepSeek 快捷连接（与后端列表分组显示，避免与在线提供方/DSH 混淆）
        entries.push(header("在线 DeepSeek · 快捷连接（API Key / 账号网页登录）"));
        let has_deepseek_api = self.config.providers.iter().any(|p| p.is_deepseek());
        entries.push(BackendEntry {
            kind: BackendKind::Strata,
            action: BackendAction::DeepSeekApiKey,
            title: if has_deepseek_api {
                "更新 DeepSeek API Key".to_string()
            } else {
                "＋ DeepSeek API Key 快速连接".to_string()
            },
            detail: if has_deepseek_api {
                "DeepSeek 官方在线 API 提供方已配置 · Enter/A 更新 API Key（AES-256-GCM 加密保存）"
                    .to_string()
            } else {
                "只需输入 API Key · 自动创建 DeepSeek 官方在线提供方并连接（AES-256-GCM 加密保存）"
                    .to_string()
            },
            current: false,
            header: false,
        });
        let (account_title, account_detail) = match &self.deepseek_account_check {
            DeepSeekAccountCheckState::LoggedIn { model, .. } => {
                let identity = self
                    .deepseek_account_check
                    .identity()
                    .unwrap_or_else(|| "DeepSeek 账号".to_string());
                (
                    "DeepSeek 账号（已登录）".to_string(),
                    format!(
                        "✓ 已登录 · {identity} · 模型 {model} · 访问与运行检测通过（按 W 重新网页授权）"
                    ),
                )
            }
            DeepSeekAccountCheckState::Checking => (
                "DeepSeek 账号网页登录".to_string(),
                "账号授权已完成，正在检测 DeepSeek 账号访问与模型运行能力…".to_string(),
            ),
            DeepSeekAccountCheckState::Failed(err) => (
                "DeepSeek 账号网页登录".to_string(),
                format!(
                    "未登录 · 授权后访问/运行检测未通过：{}（按 W 重试网页登录）",
                    truncate_display(err, 72)
                ),
            ),
            DeepSeekAccountCheckState::Unknown => (
                "＋ DeepSeek 账号网页登录".to_string(),
                "浏览器打开 DeepSeek 平台登录页（用户名/密码/验证码）· 登录后自动检测访问与模型运行，通过后显示已登录（复用本机 DSH）"
                    .to_string(),
            ),
        };
        entries.push(BackendEntry {
            kind: BackendKind::Dsh,
            action: BackendAction::DeepSeekAccount,
            title: account_title,
            detail: account_detail,
            current: false,
            header: false,
        });

        self.backend_entries = entries;
        if self.backend_entries.iter().any(|e| e.header) {
            // 选择光标始终停在可选择条目；避免落在分类标题上。
            if self.backend_selected >= self.backend_entries.len()
                || self.backend_entries[self.backend_selected].header
            {
                self.backend_selected = self.backend_entries.iter().position(|e| !e.header).unwrap_or(0);
            }
        } else if self.backend_selected >= self.backend_entries.len() {
            self.backend_selected = self.backend_entries.len().saturating_sub(1);
        }
    }

    // ───────────────────────────── Strata 控制面 ─────────────────────────────

    pub(crate) fn spawn_strata_init(&mut self) {
        self.strata_probing = true;
        let cfg = self.config.strata.clone();
        let key = self.config.strata_api_key();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.strata_probing = false;
            return;
        };
        handle.spawn(async move {
            let discovery = discover(&cfg, &http).await;
            let status = probe(&http, &discovery.effective_base_url, &key).await;
            let _ = tx.send(AppEvent::StrataInit { discovery, status });
        });
    }

    pub fn spawn_strata_probe(&mut self) {
        if self.strata_probing || self.strata_busy {
            return;
        }
        let base = self.strata.effective_base_url.clone();
        if base.is_empty() {
            return;
        }
        let key = self.config.strata_api_key();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        self.strata_probing = true;
        handle.spawn(async move {
            let status = probe(&http, &base, &key).await;
            let _ = tx.send(AppEvent::StrataProbed(status));
        });
    }

    pub fn start_strata_op(&mut self, op: StrataOp) {
        if self.strata_busy {
            self.toast(ToastLevel::Info, "Strata 正在执行上一个操作，请稍候…");
            return;
        }
        let profile = self.strata.profile.clone().unwrap_or_default();
        if profile.trim().is_empty() {
            self.toast(
                ToastLevel::Error,
                "没有可用的 Strata profile：请先运行 `strata launch` 保存 profile，或在 config.toml 的 [strata].profile 指定",
            );
            return;
        }
        if !self.strata.cli_installed {
            self.toast(ToastLevel::Error, "未找到 strata 命令：请安装 Strata 或检查 [strata].command 配置");
            return;
        }
        self.strata_busy = true;
        self.strata_op_msg = Some((op.busy_label().to_string(), false));
        self.strata_lifecycle = match op {
            StrataOp::Start => StrataLifecycle::Starting,
            StrataOp::Stop => StrataLifecycle::Stopping,
            StrataOp::Restart => StrataLifecycle::Starting,
            StrataOp::Verify => StrataLifecycle::Verifying,
        };
        let cfg = self.config.strata.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = run_op(op, &cfg, &profile).await;
            let _ = tx.send(AppEvent::StrataOpDone { op, result });
        });
    }

    pub(crate) fn apply_strata_status(&mut self, status: StrataStatus) {
        self.strata_status = status;
        self.strata_probing = false;
        self.strata_last_probe = Some(Instant::now());
        if !self.strata_busy {
            self.strata_lifecycle = if self.strata_status.reachable {
                StrataLifecycle::Running
            } else {
                StrataLifecycle::Stopped
            };
        }
        if self.strata_status.reachable
            && !self.local_model_override
            && let Some(active) = self.strata_status.active_model.clone()
            && self.selected_local_model.as_deref() != Some(active.as_str())
        {
            self.selected_local_model = Some(active.clone());
            if !self.local_session.has_conversation() && self.local_session.backend == "strata" {
                self.local_session.model = active;
            }
        }
        self.merge_strata_gpu_if_needed();
    }

    // ───────────────────────────── 会话与模型辅助 ─────────────────────────────

    pub(crate) fn default_model_for_backend(&self, kind: &BackendKind) -> String {
        match kind {
            BackendKind::Strata => self.effective_local_model(),
            BackendKind::Provider(id) => {
                self.find_provider(id).and_then(|p| self.effective_provider_model(p)).unwrap_or_default()
            }
            BackendKind::Dsh => {
                self.dsh_selected_model.as_ref().map(|m| m.to_config_string()).unwrap_or_default()
            }
        }
    }

    pub(crate) fn apply_session_model(&mut self, kind: &BackendKind, model: &str) {
        match kind {
            BackendKind::Strata => {
                if !model.trim().is_empty() {
                    self.selected_local_model = Some(model.trim().to_string());
                    self.local_model_override = true;
                } else {
                    self.local_session.model = self.effective_local_model();
                }
            }
            BackendKind::Provider(id) => {
                if !model.trim().is_empty() {
                    self.provider_choices.insert(id.clone(), model.trim().to_string());
                } else {
                    self.local_session.model = self.default_model_for_backend(kind);
                }
            }
            BackendKind::Dsh => {}
        }
    }

    pub fn backend_name_for_key(&self, backend: &BackendKind) -> String {
        match backend {
            BackendKind::Strata => "本地 Strata".to_string(),
            BackendKind::Dsh => "在线 DSH".to_string(),
            BackendKind::Provider(id) => {
                self.find_provider(id).map(|p| p.name()).unwrap_or_else(|| format!("提供方 {id}"))
            }
        }
    }

    /// 切换到目标后端的内部实现；返回是否已切换到该后端。
    pub(crate) fn switch_backend_internal(&mut self, kind: BackendKind) -> bool {
        if kind == self.backend {
            return true;
        }
        if self.block_if_pipeline_busy("切换后端") {
            return false;
        }
        match kind {
            BackendKind::Dsh => {
                if self.local_generating {
                    self.toast(ToastLevel::Warn, "正在生成本地回复：请先按 Esc 取消或等待完成");
                    return false;
                }
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                    self.think_scroll = 0;
                    self.reset_thinking_view();
                    self.spawn_refresh_dsh_sessions();
                    self.spawn_dsh_account_refresh();
                    self.history_project_filter = None;
                    self.refresh_history_entries_following_current();
                    self.toast(ToastLevel::Info, "已切换到在线 DSH");
                    self.save_workspace_state();
                    true
                } else if let Some(account) = self.dsh_account.clone() {
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                    self.think_scroll = 0;
                    self.reset_thinking_view();
                    self.history_project_filter = None;
                    self.refresh_history_entries_following_current();
                    self.toast(ToastLevel::Info, "正在连接在线 DSH…");
                    self.spawn_dsh_connect(account, false);
                    self.save_workspace_state();
                    true
                } else {
                    self.open_login();
                    self.toast(ToastLevel::Info, "请先登录在线 DSH");
                    false
                }
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                if self.local_generating {
                    self.toast(ToastLevel::Warn, "正在生成本地回复：请先按 Esc 取消或等待完成");
                    return false;
                }
                if let BackendKind::Provider(id) = &kind
                    && self.find_provider(id).is_none()
                {
                    self.toast(
                        ToastLevel::Error,
                        format!("模型提供方 {id} 不存在或未启用（可在 /providers 查看）"),
                    );
                    return false;
                }
                // 保存当前非 DSH 会话，再为目标的 OpenAI 兼容后端准备会话。
                if self.backend != BackendKind::Dsh
                    && self.local_session.backend == self.backend.key()
                    && self.local_session.has_conversation()
                {
                    self.local_session.touch();
                    if let Err(e) = self.store.save(&self.local_session) {
                        self.toast(ToastLevel::Warn, format!("保存当前会话失败：{e}"));
                    }
                }
                if self.local_session.backend == kind.key() {
                    if self.local_session.model.trim().is_empty() {
                        self.local_session.model = self.default_model_for_backend(&kind);
                    }
                    if matches!(kind, BackendKind::Provider(_)) {
                        let model = self.local_session.model.clone();
                        self.apply_session_model(&kind, &model);
                    }
                } else {
                    let latest = self.store.most_recent_for_backend(&kind.key());
                    match latest {
                        Some(session) => {
                            self.local_session = session;
                            let model = self.local_session.model.clone();
                            self.apply_session_model(&kind, &model);
                        }
                        None => {
                            let model = self.default_model_for_backend(&kind);
                            self.local_session = Session::new(kind.key(), model);
                        }
                    }
                }
                self.backend = kind.clone();
                self.scroll = 0;
                self.think_scroll = 0;
                self.reset_thinking_view();
                self.overlay = None;
                self.refresh_local_sessions();
                if let BackendKind::Provider(id) = self.backend.clone()
                    && let Some(p) = self.find_provider(&id).cloned()
                {
                    if p.config.kind == ProviderKind::Online {
                        self.refresh_provider_balance(&id);
                    } else {
                        self.provider_balances
                            .insert(id, BalanceStatus::Unsupported("本地模型不产生在线余额".to_string()));
                    }
                }
                self.history_project_filter = None;
                self.refresh_history_entries_following_current();
                self.toast(ToastLevel::Info, format!("已切换到{}", self.backend_display_name()));
                self.save_workspace_state();
                true
            }
        }
    }

    pub fn switch_backend(&mut self, kind: BackendKind) {
        let _ = self.switch_backend_internal(kind);
    }

    // ───────────────────────────── OpenAI 兼容对话 ─────────────────────────────

    /// 创建带提交时间的用户消息：队列派发沿用原始提交时间，否则使用当前时间。
    pub(crate) fn next_user_message(&mut self, text: String) -> Message {
        let submitted_at = self.pending_submission_at.take().unwrap_or_else(now_millis);
        self.active_request_submitted_at = Some(submitted_at);
        let mut msg = Message::user(text);
        msg.created_at = submitted_at;
        msg
    }

    pub(crate) fn send_openai_like(&mut self, text: String) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        if self.local_generating {
            self.toast(ToastLevel::Warn, "本地回复生成中：按 Esc 取消，或等待完成");
            return false;
        }
        let request_text = text.trim().to_string();
        let (endpoint, prompt_budget) = match self.backend.clone() {
            BackendKind::Strata => {
                let model = self.effective_local_model();
                let ctx = self.effective_context_budget(self.strata_status.context_length);
                let endpoint = OpenAiEndpoint {
                    base_url: self.strata.effective_base_url.clone(),
                    api_key: self.config.strata_api_key(),
                    model,
                    timeout_secs: self.config.strata.request_timeout_secs,
                    label: "本地 Strata".to_string(),
                    flavor: EndpointFlavor::Strata,
                    params: self.request_params_strata(),
                };
                (endpoint, self.prompt_budget(ctx))
            }
            BackendKind::Provider(id) => {
                let Some(provider) = self.find_provider(&id).cloned() else {
                    self.toast(
                        ToastLevel::Error,
                        format!("模型提供方 {id} 不存在，请按 F2 服务设置检查服务配置或刷新提供方"),
                    );
                    return false;
                };
                let Some(model) = self.effective_provider_model(&provider) else {
                    self.toast(
                        ToastLevel::Warn,
                        format!(
                            "提供方 {} 没有可用模型：请检查配置或在 F2 服务设置中刷新探测",
                            provider.name()
                        ),
                    );
                    return false;
                };
                let base_url = match normalize_v1_base(&provider.config.base_url) {
                    Ok(b) => b,
                    Err(e) => {
                        self.toast(ToastLevel::Error, format!("提供方 {} 的地址无效：{e}", provider.name()));
                        return false;
                    }
                };
                let model_ctx = provider.models.iter().find(|m| m.id == model).and_then(|m| m.context_length);
                let ctx = self.effective_context_budget(model_ctx);
                let endpoint = OpenAiEndpoint {
                    base_url,
                    api_key: provider.api_key(),
                    model,
                    timeout_secs: self.config.strata.request_timeout_secs,
                    label: provider.name(),
                    flavor: EndpointFlavor::OpenAiCompatible,
                    params: self.request_params_generic(),
                };
                (endpoint, self.prompt_budget(ctx))
            }
            BackendKind::Dsh => return false,
        };

        self.local_session.backend = self.backend.key();
        if self.local_session.messages.is_empty() && self.local_session.model.trim().is_empty() {
            self.local_session.model = endpoint.model.clone();
        }
        let attachments = std::mem::take(&mut self.pending_attachments);
        let mut user_msg = self.next_user_message(text);
        user_msg.attachments = attachments;
        self.local_session.messages.push(user_msg);
        self.local_session.model = endpoint.model.clone();
        self.local_session.refresh_title();
        // 本地上下文达到阈值时自动压缩较早消息（在构建本轮 API 消息前执行）。
        self.maybe_auto_compact_local(prompt_budget);
        let assistant = Message::assistant_pending(endpoint.model.clone());
        let assistant_id = assistant.id.clone();
        self.local_session.messages.push(assistant);
        self.save_local_session();
        // 本地模型工具调用：加入系统提示（真实项目路径与工具使用要求）与工具定义；
        // 文件/命令执行前按 F9 权限设置弹窗请求授权。
        let root = self.local_project_root();
        let mut system_prompt = local_tool_system_prompt(&root, self.agent_mode);
        system_prompt.push_str(&network::local_network_prompt(self.network_enabled));
        let mcp_names = self.mcp_ready_tool_names();
        if !mcp_names.is_empty() {
            system_prompt.push_str(&format!(
                "\n\n已挂载的外部 MCP 工具（名称以 mcp__服务器__工具 开头）：{}。需要外部文件系统/shell/API 能力时可直接调用这些工具。",
                mcp_names.join("、")
            ));
        }
        let api_messages = self.build_local_api_messages(prompt_budget, &system_prompt);
        let tools = self.local_tools_with_mcp();

        self.tool_scroll = 0;
        self.local_seq += 1;
        let seq = self.local_seq;
        self.active_local_seq = seq;
        self.local_generating = true;
        self.local_task = None;
        self.local_tool_turn = Some(LocalToolTurn {
            endpoint,
            prompt_budget,
            seq,
            api_messages,
            tools,
            pending_calls: VecDeque::new(),
            current_call: None,
            iterations: 0,
        });
        self.current_request_text = Some(request_text);
        self.spawn_local_round(assistant_id);
        true
    }

    pub(crate) fn cancel_local(&mut self) {
        if !self.local_generating {
            return;
        }
        if let Some(task) = self.local_task.take() {
            task.abort();
        }
        self.cancel_local_tool_state();
        self.local_generating = false;
        self.active_local_seq = 0;
        self.local_seq += 1;
        if let Some(msg) = self.local_session.messages.iter_mut().rev().find(|m| m.pending) {
            msg.pending = false;
            msg.error = Some(if msg.has_visible_content() {
                "已取消（保留已生成的部分）".to_string()
            } else {
                "已取消".to_string()
            });
        }
        let submitted = self.active_request_submitted_at.take();
        let _ = record_request_elapsed(&mut self.local_session.messages, submitted, now_millis());
        self.save_local_session();
        self.current_request_text = None;
        let paused = self.pause_queue_for_cancel();
        if paused {
            self.toast(
                ToastLevel::Info,
                "已取消本地生成；排队请求已暂停（在 /queue 或 Alt+` 快捷面板管理或恢复）",
            );
        } else {
            self.toast(ToastLevel::Info, "已取消本地生成");
        }
    }

    pub(crate) fn new_local_session(&mut self) -> bool {
        if self.local_generating || !self.queue.is_empty() {
            self.toast(
                ToastLevel::Warn,
                "当前请求或排队请求未完成：请先等待完成或在 /queue 或 Alt+` 清空队列",
            );
            return false;
        }
        if self.local_session.has_conversation() {
            self.save_local_session();
        }
        let kind = self.backend.clone();
        let model = self.default_model_for_backend(&kind);
        let project = self.local_session.project_path.clone();
        self.local_session = Session::new(kind.key(), model);
        self.local_session.project_path = project;
        self.scroll = 0;
        self.think_scroll = 0;
        self.reset_thinking_view();
        self.refresh_local_sessions();
        self.save_workspace_state();
        self.refresh_history_entries_following_current();
        true
    }

    pub(crate) fn clear_local(&mut self) {
        if self.local_generating || !self.queue.is_empty() {
            self.toast(
                ToastLevel::Warn,
                "当前请求或排队请求未完成：请先等待完成或在 /queue 或 Alt+` 清空队列",
            );
            return;
        }
        self.local_session.messages.clear();
        self.local_session.title = "新会话".to_string();
        self.local_session.touch();
        if self.local_session.has_conversation() {
            self.save_local_session();
        } else {
            let _ = self.store.delete(&self.local_session.id);
        }
        self.scroll = 0;
        self.think_scroll = 0;
        self.reset_thinking_view();
        self.refresh_local_sessions();
        self.save_workspace_state();
        self.refresh_history_entries_following_current();
        self.toast(ToastLevel::Success, "已清空当前会话");
    }

    pub(crate) fn load_local_session(&mut self, id: &str) {
        if self.local_generating || !self.queue.is_empty() {
            self.toast(
                ToastLevel::Warn,
                "当前请求或排队请求未完成：请先等待完成或在 /queue 或 Alt+` 清空队列",
            );
            return;
        }
        match self.store.load(id) {
            Ok(Some(session)) => {
                if session.backend != self.backend.key() {
                    self.toast(
                        ToastLevel::Warn,
                        "该历史会话属于其它后端，请切换到对应模型后用 F3 模型会话或 F2 服务设置 → 模型 → 历史会话打开",
                    );
                    return;
                }
                self.local_session = session;
                let kind = self.backend.clone();
                let model = self.local_session.model.clone();
                self.apply_session_model(&kind, &model);
                if let BackendKind::Provider(pid) = &self.backend
                    && !self.local_session.model.trim().is_empty()
                {
                    self.provider_choices.insert(pid.clone(), self.local_session.model.clone());
                }
                self.scroll = 0;
                self.think_scroll = 0;
                self.reset_thinking_view();
                self.overlay = None;
                self.refresh_local_sessions();
                let _ = self.sync_session_archive();
                self.save_workspace_state();
                self.refresh_history_entries_following_current();
                self.toast(ToastLevel::Info, format!("已载入历史会话：{}", self.local_session.title));
            }
            Ok(None) => self.toast(ToastLevel::Warn, "会话不存在或已被删除"),
            Err(e) => self.toast(ToastLevel::Error, format!("载入会话失败：{e}")),
        }
    }

    // ───────────────────────────── 在线 DSH ─────────────────────────────

    pub(crate) fn open_login(&mut self) {
        self.login_form = LoginForm::build(self.dsh_account.as_ref(), &self.config.dsh.url);
        self.login_in_progress = false;
        self.overlay = Some(OverlayKind::Login);
    }

    pub(crate) fn submit_login(&mut self) {
        if self.login_form.submitting {
            return;
        }
        let values: Vec<String> = self.login_form.fields.iter().map(|f| f.value.clone()).collect();
        let raw_url = values.first().cloned().unwrap_or_default();
        let username = values.get(1).cloned().unwrap_or_default().trim().to_string();
        let password = values.get(2).cloned().unwrap_or_default();
        let raw_token = values.get(3).cloned().unwrap_or_default();
        let (url, token) = match parse_login_target(&raw_url, &raw_token) {
            Ok(v) => v,
            Err(e) => {
                self.login_form.error = Some(e);
                return;
            }
        };
        if token.trim().is_empty() {
            self.login_form.error = Some(
                "请填写 API 令牌（DSH Web Token，不是 DeepSeek API Key）：dsh web 启动日志里 ?token= 后的值，或部署环境变量 DSH_WEB_TOKEN"
                    .to_string(),
            );
            return;
        }
        let account = DshAccount {
            url,
            username,
            password,
            token: token.trim().to_string(),
            saved_at: now_millis(),
            ..Default::default()
        };
        self.login_form.submitting = true;
        self.login_form.error = None;
        self.login_in_progress = true;
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        if let Some(task) = self.dsh_forward_task.take() {
            task.abort();
        }
        self.clear_pending_approvals();
        self.dsh_forward_client_id = None;
        self.dsh_forward_cookie = None;
        self.dsh_polling = false;
        self.dsh_turn_seq += 1;
        self.spawn_dsh_connect(account, true);
    }

    /// 本机 DSH 一键连接：自动启动本机 dsh web 并复用 dst/dsh 在 ~/.dsh 中的登录凭据，
    /// 不需要手动输入服务器地址或 Web Token（由 RMAT 自动读取 dsh web 横幅并保存到凭据文件）。
    pub(crate) fn submit_local_dsh_login(&mut self) {
        if self.login_form.submitting {
            return;
        }
        self.login_form.submitting = true;
        self.login_form.error = None;
        self.login_in_progress = true;
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        if let Some(task) = self.dsh_forward_task.take() {
            task.abort();
        }
        self.clear_pending_approvals();
        self.dsh_forward_client_id = None;
        self.dsh_forward_cookie = None;
        self.dsh_polling = false;
        self.dsh_turn_seq += 1;
        let account = self
            .dsh_account
            .clone()
            .filter(|a| a.local_managed && a.is_configured())
            .unwrap_or(DshAccount { local_managed: true, ..Default::default() });
        self.spawn_dsh_connect(account, true);
    }

    pub(crate) fn spawn_dsh_connect(&mut self, account: DshAccount, from_login: bool) {
        self.dsh_connect_seq += 1;
        let seq = self.dsh_connect_seq;
        if !from_login {
            self.dsh_status = DshConnStatus::Connecting;
        }
        self.dsh_account_loading = false;
        if account.local_managed {
            let paths = self.paths.clone();
            let tx = self.tx.clone();
            let previous = if account.is_configured() { Some(account) } else { None };
            tokio::spawn(async move {
                match crate::dsh_local::local_dsh_connect(previous.as_ref(), &paths).await {
                    Ok(c) => {
                        let _ = tx.send(AppEvent::DshConnected {
                            seq,
                            client: c.client,
                            account: c.account,
                            sessions: c.sessions,
                            catalog: c.catalog,
                            verify: c.verify,
                            permission_catalog: c.permission_catalog,
                        });
                    }
                    Err(error) => {
                        let _ = tx.send(AppEvent::DshConnectFailed { seq, error });
                    }
                }
            });
            return;
        }
        let client = match DshClient::new(&account, self.config.dsh.request_timeout_secs) {
            Ok(c) => c,
            Err(e) => {
                let msg = e.to_string();
                self.handle_dsh_connect_failed(seq, msg);
                return;
            }
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = async {
                let verify = client.verify_login().await?;
                let sessions = client.list_sessions().await?;
                let catalog = client.model_catalog().await?;
                let permission_catalog = match client.permission_catalog().await {
                    Ok(c) => c,
                    Err(e) => {
                        let mut fallback = DshPermissionCatalog::fallback();
                        fallback.note = Some(format!("读取权限目录失败：{e}"));
                        fallback
                    }
                };
                Ok::<_, DshError>((verify, sessions, catalog, permission_catalog))
            }
            .await;
            match result {
                Ok((verify, sessions, catalog, permission_catalog)) => {
                    let _ = tx.send(AppEvent::DshConnected {
                        seq,
                        client,
                        account,
                        sessions,
                        catalog,
                        verify,
                        permission_catalog,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::DshConnectFailed { seq, error: e.to_string() });
                }
            }
        });
    }

    pub(crate) fn handle_dsh_connect_failed(&mut self, seq: u64, error: String) {
        if seq != self.dsh_connect_seq {
            return;
        }
        self.login_in_progress = false;
        self.login_form.submitting = false;
        let account_login_failed = self.dsh_switch_after_connect;
        if self.dsh_client.is_some() && self.dsh_account.is_some() {
            self.dsh_status = DshConnStatus::Connected;
        } else {
            self.dsh_status = DshConnStatus::Error(error.clone());
        }
        if account_login_failed {
            self.dsh_switch_after_connect = false;
            self.deepseek_account_check = DeepSeekAccountCheckState::Failed(error.clone());
            self.account_auth_url.clear();
            self.account_auth_status = "DeepSeek 账号授权完成，但连接 DSH / 检测失败".to_string();
            self.account_auth_error = Some(format!("DeepSeek 账号授权完成，但连接 DSH / 检测失败：{error}"));
            self.overlay = Some(OverlayKind::AccountAuth);
            self.toast(ToastLevel::Error, format!("DeepSeek 账号登录检测失败：{error}"));
            return;
        }
        if self.overlay == Some(OverlayKind::Login) {
            self.login_form.error = Some(error);
        } else {
            self.toast(ToastLevel::Error, format!("连接在线 DSH 失败：{error}"));
        }
    }

    pub fn logout_dsh(&mut self) {
        if self.pipeline_busy() {
            self.toast(
                ToastLevel::Warn,
                "当前请求或排队请求未完成：请先等待完成或在 /queue 或 Alt+` 清空队列后再退出登录",
            );
            return;
        }
        if let Some(account) = self.dsh_account.as_ref()
            && account.local_managed
        {
            crate::dsh_local::stop_local_web(account.local_pid);
        }
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        if let Some(task) = self.dsh_forward_task.take() {
            task.abort();
        }
        self.clear_pending_approvals();
        self.dsh_connect_seq += 1;
        self.dsh_turn_seq += 1;
        self.login_in_progress = false;
        self.dsh_polling = false;
        self.dsh_task = None;
        if let Err(e) = clear_account(&self.paths.credentials_file()) {
            self.toast(ToastLevel::Warn, format!("删除凭据文件失败：{e}"));
        }
        self.dsh_account = None;
        self.dsh_client = None;
        self.dsh_status = DshConnStatus::Disconnected;
        self.dsh_switch_after_connect = false;
        self.deepseek_account_check = DeepSeekAccountCheckState::Unknown;
        self.dsh_sessions.clear();
        self.dsh_catalog = None;
        self.dsh_active_session = None;
        self.dsh_title = None;
        self.dsh_messages.clear();
        self.dsh_prj_dir.clear();
        self.dsh_ud_dir.clear();
        self.dsh_run_state = DshRunState::default();
        self.dsh_loading_session = false;
        self.dsh_selected_model = DshModelSelection::parse_config(&self.config.dsh.model);
        self.dsh_account_info = DshAccountInfo::default();
        self.dsh_account_loading = false;
        self.dsh_permission_catalog = None;
        self.dsh_permission_applying = false;
        self.dsh_forward_client_id = None;
        self.dsh_forward_cookie = None;
        self.login_form = LoginForm::build(None, &self.config.dsh.url);
        if matches!(
            self.overlay,
            Some(OverlayKind::Dsh) | Some(OverlayKind::Login) | Some(OverlayKind::Confirm)
        ) {
            self.overlay = None;
        }
        self.reset_thinking_view();
        if self.backend == BackendKind::Dsh {
            let _ = self.switch_backend_internal(BackendKind::Strata);
        }
        self.save_workspace_state();
        self.toast(ToastLevel::Success, "已退出在线 DSH，并清除本机保存的凭据");
    }

    pub(crate) fn spawn_refresh_dsh_sessions(&mut self) {
        let Some(client) = self.dsh_client.clone() else { return };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.list_sessions().await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshSessionsRefreshed(result));
        });
    }

    pub(crate) fn spawn_load_dsh_session(&mut self, session_id: String) {
        let Some(client) = self.dsh_client.clone() else {
            self.toast(ToastLevel::Warn, "尚未连接在线 DSH");
            return;
        };
        self.dsh_active_session = Some(session_id.clone());
        let summary = self.dsh_sessions.iter().find(|s| s.id == session_id).cloned();
        let cached = self.store.load(&session_id).ok().flatten().filter(|s| s.has_conversation());
        let title =
            summary.as_ref().map(|s| s.title.clone()).or_else(|| cached.as_ref().map(|s| s.title.clone()));
        let model = summary.as_ref().and_then(|s| s.model.clone());
        let cached_project = cached.as_ref().map(|s| s.project_path.clone()).unwrap_or_default();
        let remote_cwd = summary.as_ref().and_then(|s| s.cwd.clone()).unwrap_or_default();
        self.dsh_project_path = if !cached_project.trim().is_empty() { cached_project } else { remote_cwd };
        self.dsh_prj_dir = cached.as_ref().map(|s| s.prj_dir.clone()).unwrap_or_default();
        self.dsh_ud_dir = cached.as_ref().map(|s| s.ud_dir.clone()).unwrap_or_default();
        self.dsh_title = title.clone();
        self.dsh_loading_session = true;
        self.sync_input_history_scope();
        self.save_workspace_state();
        self.dsh_messages = vec![Message::system("正在载入 DSH 会话…")];
        self.dsh_run_state = DshRunState::default();
        self.scroll = 0;
        self.think_scroll = 0;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            match client.load_session(&session_id, 40).await {
                Ok(loaded) => {
                    let _ = tx.send(AppEvent::DshLoaded { loaded, title, model });
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::DshLoadFailed(e.to_string()));
                }
            }
        });
    }

    pub(crate) fn cancel_dsh(&mut self) {
        if !self.dsh_polling {
            return;
        }
        let Some(sid) = self.dsh_active_session.clone() else {
            self.toast(ToastLevel::Info, "DSH 会话仍在创建中，请稍候片刻再取消");
            return;
        };
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        self.dsh_turn_seq += 1;
        self.dsh_polling = false;
        self.current_request_text = None;
        self.dsh_run_state.running = false;
        self.clear_pending_approvals();
        let submitted = self.active_request_submitted_at.take();
        self.pending_cancel_timing = record_request_elapsed(&mut self.dsh_messages, submitted, now_millis());
        self.dsh_messages.push(Message::system("已请求取消当前回合…"));
        if let Some(client) = self.dsh_client.clone() {
            let tx = self.tx.clone();
            let sid2 = sid.clone();
            tokio::spawn(async move {
                let result = match client.cancel(&sid2).await {
                    Ok(()) => client.load_session(&sid2, 32).await.map_err(|e| e.to_string()),
                    Err(e) => Err(format!("取消请求失败：{e}")),
                };
                let _ = tx.send(AppEvent::DshCancelDone { session_id: sid2.clone(), result });
                if let Ok(sessions) = client.list_sessions().await {
                    let _ = tx.send(AppEvent::DshSessionsRefreshed(Ok(sessions)));
                }
            });
        }
        let paused = self.pause_queue_for_cancel();
        if paused {
            self.toast(ToastLevel::Info, "已请求取消当前 DSH 回合；排队请求已暂停（/queue 或 Alt+` 管理）");
        } else {
            self.toast(ToastLevel::Info, "已请求取消当前 DSH 回合");
        }
    }

    pub(crate) fn send_dsh(&mut self, text: String) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        if !matches!(self.dsh_status, DshConnStatus::Connected) || self.dsh_client.is_none() {
            self.open_login();
            self.toast(ToastLevel::Warn, "请先登录在线 DSH");
            return false;
        }
        if self.dsh_polling {
            self.toast(ToastLevel::Warn, "DSH 正在运行中：可按 Esc 取消，或等待完成");
            return false;
        }
        let Some(client) = self.dsh_client.clone() else { return false };
        let request_text = text.trim().to_string();
        let existing = self.dsh_active_session.clone();
        // 会话项目地址（新 DSH 会话作为 cwd）：优先当前会话项目地址，其次权限工作区/旧 default_cwd。
        let fallback_project = if !self.current_permissions().workspace.trim().is_empty() {
            self.current_permissions().workspace.trim().to_string()
        } else {
            self.config.dsh.default_cwd.trim().to_string()
        };
        let project_for_session = if !self.dsh_project_path.trim().is_empty() {
            self.dsh_project_path.trim().to_string()
        } else {
            fallback_project
        };
        if existing.is_none() && self.dsh_project_path.trim().is_empty() && !project_for_session.is_empty() {
            self.dsh_project_path = project_for_session.clone();
        }
        let cwd_for_create = if !self.dsh_prj_dir.trim().is_empty() {
            self.dsh_prj_dir.trim().to_string()
        } else {
            project_for_session.clone()
        };
        let cwd = if existing.is_none() && !cwd_for_create.is_empty() { Some(cwd_for_create) } else { None };
        let permission_preset = self.current_permissions().dsh_preset.trim().to_string();
        let existing_permission = self.current_dsh_permission();
        let selected_model = self.dsh_selected_model.clone();
        let catalog_default = self.dsh_catalog.as_ref().and_then(|c| c.default_selection());
        let poll_interval = Duration::from_millis(self.config.dsh.poll_interval_ms.clamp(100, 5000));
        let wait_timeout = Duration::from_secs(self.config.dsh.wait_timeout_secs.clamp(30, 7200));

        self.tool_scroll = 0;
        self.dsh_turn_seq += 1;
        let turn_seq = self.dsh_turn_seq;
        self.dsh_polling = true;
        self.active_dsh_turn_seq = turn_seq;
        self.dsh_run_state = DshRunState { running: true, ..Default::default() };
        let attachments = std::mem::take(&mut self.pending_attachments);
        let mut prompt_text = text.clone();
        for att in &attachments {
            if let Some(content) = &att.text {
                prompt_text.push_str(&format!(
                    "\n\n[附件文件 {}（{}，{} 字节）]\n{}",
                    att.name, att.mime, att.size_bytes, content
                ));
            } else {
                prompt_text.push_str(&format!(
                    "\n\n[附件 {} {}（{}，{} 字节）已附加；在线 DSH 文本接口不发送原始二进制，请根据附件名称/说明处理]",
                    att.kind.label(),
                    att.name,
                    att.mime,
                    att.size_bytes
                ));
            }
        }
        let mut user_msg = self.next_user_message(text.clone());
        user_msg.attachments = attachments;
        self.dsh_messages.push(user_msg);
        self.scroll = 0;
        self.think_scroll = 0;

        let tx = self.tx.clone();
        let handle = tokio::spawn(async move {
            let mut needs_preset = !permission_preset.is_empty();
            let sid = match existing {
                Some(sid) => {
                    if existing_permission.as_deref() == Some(permission_preset.as_str()) {
                        needs_preset = false;
                    }
                    sid
                }
                None => match client.create_session(cwd.as_deref()).await {
                    Ok(created) => {
                        let sid = created.session_id.clone();
                        let _ = tx.send(AppEvent::DshSessionCreated { turn_seq, session_id: sid.clone() });
                        if let Some(sel) = selected_model.as_ref() {
                            let same = catalog_default.as_ref().is_some_and(|d| {
                                d.provider == sel.provider
                                    && d.model == sel.model
                                    && d.reasoning_effort == sel.reasoning_effort
                            });
                            if !same && let Err(e) = client.select_model(&sid, sel).await {
                                let _ = tx.send(AppEvent::DshTurnFinished {
                                    turn_seq,
                                    session_id: sid,
                                    result: Err(format!("选择 DSH 模型失败：{e}")),
                                    sessions: None,
                                });
                                return;
                            }
                        }
                        sid
                    }
                    Err(e) => {
                        let _ = tx.send(AppEvent::DshTurnFinished {
                            turn_seq,
                            session_id: String::new(),
                            result: Err(format!("创建 DSH 会话失败：{e}")),
                            sessions: None,
                        });
                        return;
                    }
                },
            };
            // 权限范围在每次执行前按用户配置强制应用，避免旧会话沿用更宽的权限。
            if needs_preset && let Err(e) = client.set_permission_preset(&sid, &permission_preset).await {
                let _ = tx.send(AppEvent::DshTurnFinished {
                    turn_seq,
                    session_id: sid,
                    result: Err(format!("设置 DSH 权限预设失败：{e}")),
                    sessions: None,
                });
                return;
            }
            let update_tx = tx.clone();
            let update_sid = sid.clone();
            let result = client
                .run_prompt_turn(&sid, &prompt_text, poll_interval, wait_timeout, move |update| {
                    let _ = update_tx.send(AppEvent::DshTurnUpdate {
                        turn_seq,
                        session_id: update_sid.clone(),
                        update,
                    });
                })
                .await;
            let sessions = client.list_sessions().await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshTurnFinished {
                turn_seq,
                session_id: sid,
                result: result.map_err(|e| e.to_string()),
                sessions: Some(sessions),
            });
        });
        self.current_request_text = Some(request_text);
        self.dsh_task = Some(handle);
        true
    }

    pub(crate) fn new_dsh_session(&mut self) -> bool {
        if self.dsh_polling || !self.queue.is_empty() {
            self.toast(
                ToastLevel::Warn,
                "当前请求或排队请求未完成：请先等待完成或在 /queue 或 Alt+` 清空队列",
            );
            return false;
        }
        if !matches!(self.dsh_status, DshConnStatus::Connected) {
            self.open_login();
            return false;
        }
        self.dsh_active_session = None;
        self.dsh_title = None;
        self.dsh_messages.clear();
        self.dsh_run_state = DshRunState::default();
        self.dsh_loading_session = false;
        self.scroll = 0;
        self.think_scroll = 0;
        self.reset_thinking_view();
        self.save_workspace_state();
        self.refresh_history_entries_following_current();
        true
    }

    pub(crate) fn spawn_select_dsh_model(&mut self, selection: DshModelSelection) {
        let (Some(client), Some(sid)) = (self.dsh_client.clone(), self.dsh_active_session.clone()) else {
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.select_model(&sid, &selection).await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshSelectModelDone { result });
        });
    }

    pub(crate) fn open_help(&mut self) {
        self.help_scroll = 0;
        self.overlay = Some(OverlayKind::Help);
    }

    pub fn open_strata_overlay(&mut self) {
        self.overlay = Some(OverlayKind::Strata);
    }

    pub(crate) fn open_dsh_overlay_or_login(&mut self) {
        if self.dsh_client.is_none() && self.dsh_account.is_none() {
            self.open_login();
        } else {
            self.overlay = Some(OverlayKind::Dsh);
            if matches!(self.dsh_status, DshConnStatus::Connected) {
                self.spawn_refresh_dsh_sessions();
            }
        }
    }

    // ───────────────────────────── 历史聊天记录 ─────────────────────────────

    /// 当前模型 + 当前项目历史（F2 服务设置 / 模型历史 / 旧 /history）。
    pub(crate) fn open_history_overlay(&mut self) {
        self.history_all_projects = false;
        self.open_history_overlay_with_scope();
    }

    /// F3 模型会话：当前激活模型在全部项目中的所有会话列表，可切换。
    pub(crate) fn open_model_sessions_overlay(&mut self) {
        self.history_all_projects = true;
        self.open_history_overlay_with_scope();
    }

    fn open_history_overlay_with_scope(&mut self) {
        self.history_project_filter = None;
        if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
            self.spawn_refresh_dsh_sessions();
        }
        self.rebuild_history_entries();
        self.history_selected = self
            .history_entries
            .iter()
            .position(|e| e.current)
            .or_else(|| self.history_entries.iter().position(|e| e.is_new))
            .unwrap_or(0);
        self.history_scroll = 0;
        self.history_preview_scroll = 0;
        self.overlay = Some(OverlayKind::Sessions);
    }

    pub(crate) fn active_model_id_for_history(&self) -> String {
        match &self.backend {
            BackendKind::Strata => self.effective_local_model(),
            BackendKind::Dsh => self.canonical_dsh_model_key(),
            BackendKind::Provider(id) => self
                .find_provider(id)
                .and_then(|p| self.effective_provider_model(p))
                .or_else(|| self.provider_choices.get(id).cloned().filter(|m| !m.trim().is_empty()))
                .or_else(|| {
                    let m = self.local_session.model.trim();
                    (!m.is_empty() && self.local_session.backend == self.backend.key()).then(|| m.to_string())
                })
                .unwrap_or_else(|| "未选择模型".to_string()),
        }
    }

    /// 历史记录只显示当前活动模型（后端 + 模型）的会话；旧会话未记录模型时归入当前后端。
    fn history_session_matches_active_model(&self, backend: &BackendKind, model: &str) -> bool {
        if backend != &self.backend {
            return false;
        }
        let model = model.trim();
        if model.is_empty() {
            return true;
        }
        let active = self.active_model_id_for_history();
        let active = active.trim();
        if active.is_empty() || active == "未选择模型" {
            return true;
        }
        if matches!(backend, BackendKind::Dsh) {
            let active_base = active.split('@').next().unwrap_or(active);
            let model_base = model.split('@').next().unwrap_or(model);
            return active_base == model_base || active_base == "default" || model_base == "default";
        }
        model == active
    }

    /// 历史记录跟随模型/会话切换：重建列表并在历史弹层打开时高亮当前会话。
    pub(crate) fn refresh_history_entries_following_current(&mut self) {
        self.sync_input_history_scope();
        let selected_key =
            self.history_entries.get(self.history_selected).filter(|e| !e.is_new).map(|e| e.key.clone());
        self.rebuild_history_entries();
        if self.overlay == Some(OverlayKind::Sessions) {
            if let Some(pos) = self.history_entries.iter().position(|e| e.current) {
                self.history_selected = pos;
                self.history_scroll = 0;
                self.history_preview_scroll = 0;
            } else if let Some(pos) = selected_key
                .as_deref()
                .and_then(|key| self.history_entries.iter().position(|e| !e.is_new && e.key == key))
            {
                self.history_selected = pos;
            } else {
                self.history_selected =
                    self.history_selected.min(self.history_entries.len().saturating_sub(1));
            }
        }
    }

    pub(crate) fn rebuild_history_entries(&mut self) {
        let current_project = self.current_project_path();
        let active_model = self.active_model_label();
        let mut entries: Vec<HistoryEntry> = Vec::new();
        let new_entry = HistoryEntry {
            is_new: true,
            backend: self.backend.clone(),
            key: String::new(),
            title: format!("＋ 新建会话 · {} · {}", self.backend_display_name(), active_model),
            detail: if self.active_generating() {
                "当前有回复在生成，完成或取消后可新建".to_string()
            } else {
                if self.history_all_projects {
                    "在当前模型与当前项目开始一段新的对话（列表显示当前模型全部项目的所有会话）".to_string()
                } else {
                    "在当前模型与当前项目开始一段新的对话（历史仅显示当前激活模型和当前项目）".to_string()
                }
            },
            preview: String::new(),
            messages: Vec::new(),
            current: false,
            remote_only: false,
            project_path: current_project.clone(),
            updated_at: i64::MAX,
        };
        let cached = self.store.list_sessions();
        for session in cached {
            let backend = BackendKind::parse(&session.backend).unwrap_or(BackendKind::Strata);
            if !self.history_session_matches_active_model(&backend, &session.model) {
                continue;
            }
            let is_current = match &backend {
                BackendKind::Dsh => self.dsh_active_session.as_deref() == Some(session.id.as_str()),
                _ => {
                    self.backend == backend
                        && self.local_session.id == session.id
                        && self.local_session.has_conversation()
                }
            };
            let backend_name = self.backend_name_for_key(&backend);
            let cached_title = plain_title(&session.title);
            let model =
                if session.model.trim().is_empty() { "未记录模型" } else { session.model.trim() };
            let detail = format!(
                "{} · {} · {} 条消息 · {}",
                backend_name,
                model,
                session.messages.len(),
                relative_time(session.updated_at)
            );
            let preview = session.preview();
            let project_path = session.project_path.clone();
            entries.push(HistoryEntry {
                is_new: false,
                backend,
                key: session.id,
                title: cached_title,
                detail,
                preview,
                messages: session.messages,
                current: is_current,
                remote_only: false,
                project_path,
                updated_at: session.updated_at,
            });
        }
        let connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        if connected && self.backend == BackendKind::Dsh {
            for remote in self.dsh_sessions.clone() {
                if self.deleted_remote_sessions.contains(&remote.id) {
                    continue;
                }
                let remote_model = remote.model.as_ref().map(|m| m.to_config_string()).unwrap_or_default();
                if !self.history_session_matches_active_model(&BackendKind::Dsh, &remote_model) {
                    continue;
                }
                if let Some(existing) = entries
                    .iter_mut()
                    .find(|e| !e.is_new && e.backend == BackendKind::Dsh && e.key == remote.id)
                {
                    if existing.project_path.trim().is_empty()
                        && let Some(cwd) = remote.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty())
                    {
                        existing.project_path = cwd.to_string();
                    }
                    if (!remote.title.trim().is_empty() && remote.title != "未命名会话")
                        || existing.title.is_empty()
                    {
                        existing.title = remote.title.clone();
                    }
                    existing.updated_at = existing.updated_at.max(remote.updated_at);
                    existing.current = self.dsh_active_session.as_deref() == Some(remote.id.as_str());
                    let mut detail = format!(
                        "在线 DSH · {} 条缓存消息 · {}",
                        existing.messages.len(),
                        relative_time(remote.updated_at)
                    );
                    if let Some(m) = &remote.model {
                        detail.push_str(&format!(" · {}", m.display()));
                    }
                    if let Some(u) = &remote.token_usage {
                        detail.push_str(&format!(" · {} tok", human_tokens(u.total())));
                    }
                    existing.detail = detail;
                } else {
                    let mut detail = format!("在线 DSH（远端未缓存） · {}", relative_time(remote.updated_at));
                    if let Some(m) = &remote.model {
                        detail.push_str(&format!(" · {}", m.display()));
                    }
                    if let Some(u) = &remote.token_usage {
                        detail.push_str(&format!(" · {} tok", human_tokens(u.total())));
                    }
                    if let Some(cwd) = &remote.cwd {
                        detail.push_str(&format!(" · {cwd}"));
                    }
                    entries.push(HistoryEntry {
                        is_new: false,
                        backend: BackendKind::Dsh,
                        key: remote.id.clone(),
                        title: remote.title.clone(),
                        detail,
                        preview: String::new(),
                        messages: Vec::new(),
                        current: self.dsh_active_session.as_deref() == Some(remote.id.as_str()),
                        remote_only: true,
                        project_path: remote.cwd.clone().unwrap_or_default(),
                        updated_at: remote.updated_at,
                    });
                }
            }
            for e in entries.iter_mut().filter(|e| e.backend == BackendKind::Dsh && !e.remote_only) {
                if !self.dsh_sessions.iter().any(|s| s.id == e.key) {
                    e.detail =
                        format!("在线 DSH（仅本地缓存） · {}", e.detail.trim_start_matches("在线 DSH · "));
                }
            }
        } else {
            for e in entries.iter_mut().filter(|e| e.backend == BackendKind::Dsh) {
                e.detail = format!(
                    "在线 DSH（本地缓存，离线可查看） · {}",
                    e.detail.trim_start_matches("在线 DSH · ")
                );
            }
        }
        entries.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        let new_entry_visible = new_entry.clone();
        let mut all = vec![new_entry];
        all.extend(entries);

        // 项目分组统计（含远端未缓存 DSH 会话的 cwd），用于项目会话选择器。
        let total = all.iter().filter(|e| !e.is_new).count();
        let latest_all = all.iter().filter(|e| !e.is_new).map(|e| e.updated_at).max().unwrap_or(0);
        let mut groups: HashMap<String, (usize, i64)> = HashMap::new();
        for e in all.iter().filter(|e| !e.is_new) {
            let slot = groups.entry(e.project_path.clone()).or_insert((0, 0));
            slot.0 += 1;
            slot.1 = slot.1.max(e.updated_at);
        }
        if !current_project.is_empty() {
            groups.entry(current_project.clone()).or_insert((0, now_millis()));
        }
        let mut project_entries = vec![ProjectEntry {
            all: true,
            path: String::new(),
            count: total,
            latest: latest_all,
            current: false,
        }];
        let mut rows: Vec<ProjectEntry> = groups
            .into_iter()
            .map(|(path, (count, latest))| ProjectEntry {
                all: false,
                current: !current_project.is_empty() && path == current_project,
                path,
                count,
                latest,
            })
            .collect();
        rows.sort_by(|a, b| {
            let a_empty = a.path.is_empty();
            let b_empty = b.path.is_empty();
            a_empty.cmp(&b_empty).then_with(|| b.latest.cmp(&a.latest)).then_with(|| a.path.cmp(&b.path))
        });
        project_entries.extend(rows);
        self.project_entries = project_entries;
        if self.projects_selected >= self.project_entries.len() {
            self.projects_selected = self.project_entries.len().saturating_sub(1);
        }

        // F2 历史会话：仅显示当前激活模型 + 当前项目的历史会话（始终保留新建会话行）。
        let current_project_norm = current_project.trim().trim_end_matches('/').to_string();
        let project_matches = |path: &str| {
            let path_norm = path.trim().trim_end_matches('/');
            if current_project_norm.is_empty() {
                path_norm.is_empty()
            } else {
                path_norm == current_project_norm
            }
        };
        let mut visible: Vec<HistoryEntry> = vec![new_entry_visible];
        if self.history_all_projects {
            visible.extend(all.into_iter().filter(|e| !e.is_new));
        } else {
            visible.extend(all.into_iter().filter(|e| !e.is_new && project_matches(&e.project_path)));
        }
        self.history_project_filter = None;
        self.history_entries = visible;
        if self.history_selected >= self.history_entries.len() {
            self.history_selected = self.history_entries.len().saturating_sub(1);
        }
    }

    pub(crate) fn apply_history_selection(&mut self) {
        if self.block_if_pipeline_busy("打开历史会话") {
            return;
        }
        let Some(entry) = self.history_entries.get(self.history_selected).cloned() else { return };
        if entry.is_new {
            self.new_session();
            return;
        }
        match entry.backend.clone() {
            BackendKind::Strata | BackendKind::Provider(_) => {
                if let BackendKind::Provider(id) = &entry.backend
                    && self.find_provider(id).is_none()
                {
                    self.toast(ToastLevel::Error, format!("模型提供方 {id} 不存在或未启用"));
                    return;
                }
                if self.local_generating {
                    self.toast(ToastLevel::Warn, "本地回复生成中：请先按 Esc 取消");
                    return;
                }
                if self.backend != entry.backend && !self.switch_backend_internal(entry.backend.clone()) {
                    return;
                }
                self.overlay = None;
                self.load_local_session(&entry.key);
                self.focus_first_thinking_on_open();
            }
            BackendKind::Dsh => {
                let connected =
                    self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
                if connected {
                    if self.backend != BackendKind::Dsh && !self.switch_backend_internal(BackendKind::Dsh) {
                        return;
                    }
                    self.overlay = None;
                    self.reset_thinking_view();
                    self.spawn_load_dsh_session(entry.key);
                    self.pending_thinking_focus = true;
                } else {
                    if entry.remote_only || entry.messages.is_empty() {
                        self.toast(ToastLevel::Warn, "该 DSH 会话尚未缓存到本地：请先登录在线 DSH，再打开");
                        return;
                    }
                    if self.local_generating {
                        self.toast(ToastLevel::Warn, "本地回复生成中：请先按 Esc 取消");
                        return;
                    }
                    if self.backend != BackendKind::Dsh
                        && self.local_session.backend == self.backend.key()
                        && self.local_session.has_conversation()
                    {
                        self.local_session.touch();
                        let _ = self.store.save(&self.local_session);
                    }
                    self.backend = BackendKind::Dsh;
                    self.dsh_active_session = Some(entry.key.clone());
                    self.dsh_title = Some(entry.title.clone());
                    self.dsh_project_path = entry.project_path.clone();
                    let cached = self.store.load(&entry.key).ok().flatten();
                    self.dsh_prj_dir = cached.as_ref().map(|s| s.prj_dir.clone()).unwrap_or_default();
                    self.dsh_ud_dir = cached.as_ref().map(|s| s.ud_dir.clone()).unwrap_or_default();
                    self.dsh_messages = entry.messages.clone();
                    self.dsh_run_state = DshRunState::default();
                    self.dsh_polling = false;
                    self.dsh_loading_session = false;
                    self.scroll = 0;
                    self.think_scroll = 0;
                    self.reset_thinking_view();
                    self.focus_first_thinking_on_open();
                    self.overlay = None;
                    self.save_workspace_state();
                    self.refresh_history_entries_following_current();
                    self.toast(ToastLevel::Info, "已打开本地缓存的 DSH 会话（离线只读；登录后可继续）");
                }
            }
        }
    }

    // ───────────────────────────── 模型选择器 ─────────────────────────────

    pub(crate) fn open_model_picker(&mut self) {
        self.refresh_local_services();
        self.picker_focus_services = true;
        let active_service = self.backend.service_id().map(ToString::to_string);
        self.local_service_selected =
            active_service.and_then(|id| self.local_services.iter().position(|s| s.id == id)).unwrap_or(0);
        self.picker_entries = self.build_picker_entries();
        let index = self
            .picker_entries
            .iter()
            .position(|e| !e.header && e.current)
            .or_else(|| self.picker_entries.iter().position(|e| !e.header))
            .unwrap_or(0);
        self.picker_selected = index;
        self.picker_scroll = 0;
        self.spawn_providers_discover();
        if !self.strata_probing && !self.strata_busy {
            self.spawn_strata_probe();
        }
        self.overlay = Some(OverlayKind::Models);
    }

    pub(crate) fn build_picker_entries(&self) -> Vec<PickerEntry> {
        let mut entries = Vec::new();
        let header = |title: String| PickerEntry {
            header: true,
            title,
            detail: String::new(),
            base_detail: String::new(),
            selection: None,
            current: false,
            efforts: Vec::new(),
            effort_index: None,
        };

        // 1) 本地模型：Strata 内置推理
        entries.push(header("本地模型 · Strata 内置推理".to_string()));
        let local_current = self.effective_local_model();
        for id in self.local_model_options() {
            let detail = match self.local_model_context(&id) {
                Some(ctx) => format!("本地推理 · 上下文 {ctx} tokens"),
                None => "本地推理 · 服务未运行时可先选择，启动 Strata 后生效".to_string(),
            };
            entries.push(PickerEntry {
                header: false,
                title: id.clone(),
                base_detail: detail.clone(),
                detail,
                current: self.backend == BackendKind::Strata && id == local_current,
                selection: Some(PickerSelection::Local { model: id }),
                efforts: Vec::new(),
                effort_index: None,
            });
        }

        // 2) 本地模型：本地自定义提供方
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Local) {
            let models: Vec<crate::openai::OpenAiModel> = if p.models.is_empty() {
                p.config
                    .models
                    .iter()
                    .map(|id| crate::openai::OpenAiModel { id: id.clone(), context_length: None })
                    .collect()
            } else {
                p.models.clone()
            };
            if models.is_empty() {
                continue;
            }
            entries.push(header(format!("本地模型 · 提供方 {} · {}", p.name(), p.config.base_url)));
            let current = self.effective_provider_model(p);
            let kind_key = BackendKind::Provider(p.id().to_string());
            let mut seen = HashSet::new();
            for m in &models {
                if !seen.insert(m.id.clone()) {
                    continue;
                }
                let detail = match m.context_length {
                    Some(ctx) => format!(
                        "本地提供方 · {} · 上下文 {ctx} tokens · {}",
                        p.status_line(),
                        p.config.base_url
                    ),
                    None => format!("本地提供方 · {} · {}", p.status_line(), p.config.base_url),
                };
                entries.push(PickerEntry {
                    header: false,
                    title: m.id.clone(),
                    base_detail: detail.clone(),
                    detail,
                    current: self.backend == kind_key && current.as_deref() == Some(m.id.as_str()),
                    selection: Some(PickerSelection::Provider {
                        provider_id: p.id().to_string(),
                        model: m.id.clone(),
                    }),
                    efforts: Vec::new(),
                    effort_index: None,
                });
            }
        }

        // 3) 在线模型：在线 DSH（DeepSeek Harness）
        if let Some(catalog) = &self.dsh_catalog {
            for group in &catalog.groups {
                if group.models.is_empty() {
                    continue;
                }
                let group_title = if group.name == group.id {
                    group.id.clone()
                } else {
                    format!("{}  ·  {}", group.name, group.id)
                };
                entries.push(header(format!("在线模型 · DSH · {group_title}")));
                let mut seen = HashSet::new();
                for m in &group.models {
                    if !seen.insert(m.id.clone()) {
                        continue;
                    }
                    let mut base_detail = format!("在线 DSH · {}", m.id);
                    if let Some(desc) = &m.description {
                        base_detail.push_str(" · ");
                        base_detail.push_str(desc);
                    }
                    let active_effort = self
                        .dsh_selected_model
                        .as_ref()
                        .filter(|s| {
                            self.backend == BackendKind::Dsh && s.provider == group.id && s.model == m.id
                        })
                        .and_then(|s| s.reasoning_effort.clone());
                    let effort_index = if m.efforts.is_empty() {
                        None
                    } else {
                        let wanted = active_effort.as_ref().or(m.default_effort.as_ref());
                        Some(wanted.and_then(|d| m.efforts.iter().position(|e| e == d)).unwrap_or(0))
                    };
                    let chosen_effort =
                        effort_index.map(|i| m.efforts[i].clone()).or_else(|| m.default_effort.clone());
                    let mut detail = base_detail.clone();
                    if let Some(idx) = effort_index {
                        detail.push_str(&format!(
                            " · 思考档位: {}（当前 {}）",
                            m.efforts.join("/"),
                            m.efforts[idx]
                        ));
                    }
                    let selection = DshModelSelection {
                        provider: group.id.clone(),
                        model: m.id.clone(),
                        reasoning_effort: chosen_effort,
                    };
                    let is_current = self.backend == BackendKind::Dsh
                        && self
                            .dsh_selected_model
                            .as_ref()
                            .is_some_and(|s| s.provider == group.id && s.model == m.id);
                    entries.push(PickerEntry {
                        header: false,
                        title: format!("{}  [{}]", m.name, m.id),
                        detail,
                        base_detail,
                        selection: Some(PickerSelection::Dsh { selection }),
                        current: is_current,
                        efforts: m.efforts.clone(),
                        effort_index,
                    });
                }
            }
        } else {
            entries.push(header("在线模型 · DSH · 尚未连接（按 F2 服务设置登录/连接）".to_string()));
        }
        if self.dsh_catalog.as_ref().is_some_and(|c| c.groups.is_empty()) {
            entries
                .push(header("在线模型 · DSH · 目录中没有可用模型（按 F2 服务设置刷新/重连）".to_string()));
        }

        // 4) 在线模型：在线自定义提供方
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Online) {
            let models: Vec<crate::openai::OpenAiModel> = if p.models.is_empty() {
                p.config
                    .models
                    .iter()
                    .map(|id| crate::openai::OpenAiModel { id: id.clone(), context_length: None })
                    .collect()
            } else {
                p.models.clone()
            };
            if models.is_empty() {
                continue;
            }
            entries.push(header(format!("在线模型 · 提供方 {} · {}", p.name(), p.config.base_url)));
            let current = self.effective_provider_model(p);
            let kind_key = BackendKind::Provider(p.id().to_string());
            let mut seen = HashSet::new();
            for m in &models {
                if !seen.insert(m.id.clone()) {
                    continue;
                }
                let detail = match m.context_length {
                    Some(ctx) => format!(
                        "在线提供方 · {} · 上下文 {ctx} tokens · key {}",
                        p.status_line(),
                        p.config.masked_api_key()
                    ),
                    None => format!("在线提供方 · {} · key {}", p.status_line(), p.config.masked_api_key()),
                };
                entries.push(PickerEntry {
                    header: false,
                    title: m.id.clone(),
                    base_detail: detail.clone(),
                    detail,
                    current: self.backend == kind_key && current.as_deref() == Some(m.id.as_str()),
                    selection: Some(PickerSelection::Provider {
                        provider_id: p.id().to_string(),
                        model: m.id.clone(),
                    }),
                    efforts: Vec::new(),
                    effort_index: None,
                });
            }
        }
        entries
    }

    pub(crate) fn picker_move(&mut self, delta: isize) {
        let len = self.picker_entries.len();
        if len == 0 {
            return;
        }
        let mut idx = self.picker_selected.min(len - 1) as isize;
        let step = if delta >= 0 { 1 } else { -1 };
        let mut remaining = delta.abs();
        while remaining > 0 {
            let mut next = idx + step;
            let mut found = None;
            while next >= 0 && (next as usize) < len {
                if !self.picker_entries[next as usize].header {
                    found = Some(next);
                    break;
                }
                next += step;
            }
            match found {
                Some(n) => {
                    idx = n;
                    remaining -= 1;
                }
                None => break,
            }
        }
        self.picker_selected = idx as usize;
    }

    pub(crate) fn picker_cycle_effort(&mut self, delta: isize) {
        let Some(entry) = self.picker_entries.get_mut(self.picker_selected) else { return };
        if entry.header || entry.efforts.is_empty() {
            return;
        }
        let len = entry.efforts.len() as isize;
        let cur = entry.effort_index.unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        let efforts_len = entry.efforts.len();
        let efforts_join = entry.efforts.join("/");
        let chosen = entry.efforts[next].clone();
        let base_detail = entry.base_detail.clone();
        entry.effort_index = Some(next);
        if let Some(PickerSelection::Dsh { selection }) = entry.selection.as_mut() {
            selection.reasoning_effort = Some(chosen.clone());
        }
        let _ = (efforts_len, chosen);
        entry.detail = format!("{} · 思考档位: {efforts_join}（当前 {}）", base_detail, entry.efforts[next]);
    }

    pub(crate) fn apply_picker_selection(&mut self) {
        let Some(entry) = self.picker_entries.get(self.picker_selected).cloned() else {
            return;
        };
        let Some(selection) = entry.selection else {
            return;
        };
        self.overlay = None;
        match selection {
            PickerSelection::Local { model } => {
                let target_backend = BackendKind::Strata;
                let target_key = crate::app::multi_model::endpoint_key(&target_backend, &model);
                let switched = self.active_model_key() != target_key;
                if switched {
                    let target =
                        self.connected_models().into_iter().find(|m| m.key == target_key).unwrap_or_else(
                            || ConnectedModel {
                                key: target_key.clone(),
                                backend: target_backend.clone(),
                                model: model.clone(),
                                label: "本地 Strata".to_string(),
                                connected: self.strata_status.reachable,
                                running: self.model_is_running(&target_key),
                                dsh_selection: None,
                                project_path: self.workspace_project_path(&target_key, &target_backend),
                            },
                        );
                    self.switch_to_model(&target);
                }
                self.selected_local_model = Some(model.clone());
                self.local_model_override = true;
                self.config.strata.model = model.clone();
                if self.backend == BackendKind::Strata {
                    self.local_session.model = model.clone();
                    if self.local_session.has_conversation() {
                        self.local_session.touch();
                        self.save_local_session();
                    }
                }
                self.persist_config();
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                if !switched {
                    self.toast(ToastLevel::Success, format!("本地 Strata 模型已切换：{model}"));
                }
            }
            PickerSelection::Dsh { selection } => {
                if self.backend != BackendKind::Dsh && !self.switch_backend_internal(BackendKind::Dsh) {
                    return;
                }
                self.overlay = None;
                self.dsh_selected_model = Some(selection.clone());
                self.config.dsh.model = selection.to_config_string();
                self.persist_config();
                if self.dsh_active_session.is_some() {
                    self.save_dsh_cache();
                }
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                if self.dsh_client.is_some()
                    && self.dsh_active_session.is_some()
                    && matches!(self.dsh_status, DshConnStatus::Connected)
                {
                    self.spawn_select_dsh_model(selection.clone());
                    self.toast(ToastLevel::Info, format!("正在切换 DSH 会话模型：{}", selection.display()));
                } else {
                    self.toast(
                        ToastLevel::Success,
                        format!("DSH 模型已选择：{}（新会话生效）", selection.display()),
                    );
                }
            }
            PickerSelection::Provider { provider_id, model } => {
                let target_backend = BackendKind::Provider(provider_id.clone());
                let target_key = crate::app::multi_model::endpoint_key(&target_backend, &model);
                let switched = self.active_model_key() != target_key;
                self.provider_choices.insert(provider_id.clone(), model.clone());
                if let Some(p) = self.config.providers.iter_mut().find(|p| p.id == provider_id) {
                    p.default_model = model.clone();
                }
                if switched {
                    let target = self
                        .connected_models()
                        .into_iter()
                        .find(|m| m.key == target_key)
                        .unwrap_or_else(|| {
                            let provider = self.find_provider(&provider_id);
                            let label =
                                provider.map(|p| p.name().to_string()).unwrap_or_else(|| provider_id.clone());
                            ConnectedModel {
                                key: target_key.clone(),
                                backend: target_backend.clone(),
                                model: model.clone(),
                                label,
                                connected: provider.is_some_and(|p| p.reachable),
                                running: self.model_is_running(&target_key),
                                dsh_selection: None,
                                project_path: self.workspace_project_path(&target_key, &target_backend),
                            }
                        });
                    self.switch_to_model(&target);
                } else if self.backend == BackendKind::Provider(provider_id.clone()) {
                    self.local_session.model = model.clone();
                    if self.local_session.has_conversation() {
                        self.local_session.touch();
                        self.save_local_session();
                    }
                }
                self.persist_config();
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                if !switched {
                    self.toast(ToastLevel::Success, format!("模型提供方 {provider_id} 已切换模型：{model}"));
                }
            }
        }
    }

    // ───────────────────────────── 新建 / 清空 / 侧栏 / 帮助 ─────────────────────────────

    pub(crate) fn toggle_sidebar(&mut self) {
        self.show_sidebar = !self.show_sidebar;
        self.persist_config();
        self.toast(ToastLevel::Info, if self.show_sidebar { "侧栏已显示" } else { "侧栏已隐藏" });
    }

    pub(crate) fn toggle_reasoning(&mut self) {
        self.show_reasoning = !self.show_reasoning;
        self.persist_config();
        self.toast(
            ToastLevel::Info,
            if self.show_reasoning { "已显示思考过程窗格" } else { "已隐藏思考过程窗格" },
        );
    }

    pub(crate) fn new_session(&mut self) {
        let ok = match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => self.new_local_session(),
            BackendKind::Dsh => self.new_dsh_session(),
        };
        if ok {
            self.overlay = None;
            self.open_new_session_setup();
            self.toast(
                ToastLevel::Info,
                format!(
                    "已新建{}会话：请填写会话名称、项目地址与文件夹（自动创建 PRJ/UD）",
                    self.backend_display_name()
                ),
            );
        }
    }

    pub(crate) fn clear_current(&mut self) {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => self.clear_local(),
            BackendKind::Dsh => {
                if self.new_dsh_session() {
                    self.toast(ToastLevel::Success, "已开始新的 DSH 会话（服务端历史仍保留在 DSH Web 中）");
                }
            }
        }
    }

    // ───────────────────────────── 命令 ─────────────────────────────

    pub(crate) fn execute_command(&mut self, name: &str, args: &str) {
        match name {
            "help" => self.open_help(),
            "services" | "service" => self.open_services_overlay(),
            "model_sessions" => self.open_model_sessions_overlay(),
            "login" => self.open_login(),
            "logout" => self.logout_dsh(),
            "dsh" => self.open_dsh_overlay_or_login(),
            "strata" => self.open_strata_overlay(),
            "start" => {
                self.overlay = Some(OverlayKind::Strata);
                self.start_strata_op(StrataOp::Start);
            }
            "stop" => {
                self.overlay = Some(OverlayKind::Strata);
                self.start_strata_op(StrataOp::Stop);
            }
            "restart" => {
                self.overlay = Some(OverlayKind::Strata);
                self.start_strata_op(StrataOp::Restart);
            }
            "verify" => {
                self.overlay = Some(OverlayKind::Strata);
                self.start_strata_op(StrataOp::Verify);
            }
            "status" => self.report_status(),
            "mode" => {
                let arg = args.trim();
                if arg.is_empty() {
                    self.open_backend_overlay();
                } else if let Some(kind) = BackendKind::parse(arg) {
                    self.switch_backend(kind);
                    self.refresh_active_balance(false);
                } else {
                    self.toast(
                        ToastLevel::Warn,
                        "用法：/mode [strata|dsh|provider:<id>]；不带参数打开后端选择",
                    );
                }
            }
            "providers" => self.open_backend_overlay(),
            "model" => self.open_model_picker(),
            "params" => self.open_params_overlay(),
            "console" => self.open_console_overlay(),
            "settings" => self.open_system_settings_overlay(),
            "new" => self.new_session(),
            "sessions" | "history" => self.open_history_overlay(),
            "clear" => self.clear_current(),
            "reasoning" => self.toggle_reasoning(),
            "usage" => self.open_usage_overlay(),
            "balance" => self.refresh_active_balance(true),
            "permissions" | "perm" => self.open_permissions_overlay(),
            "project" | "projects" => {
                let arg = args.trim();
                if arg.is_empty() {
                    self.open_project_overlay();
                } else {
                    self.set_current_project_path(arg);
                    self.refresh_projects_view();
                }
            }
            "rounds" | "dialogues" => self.open_rounds_overlay(),
            "agent" => self.execute_agent_command(args),
            "code" | "explain" | "review" | "fix" | "test" => self.execute_coding_command(name, args),
            "mcp" => self.execute_mcp_command(args),
            "attach" | "upload" | "file" => self.execute_attach_command(args),
            "context" | "ctx" => self.execute_context_command(),
            "compact" | "compress" => self.compact_context(args),
            "autocompact" | "auto-compact" => self.execute_autocompact_command(args),
            "network" | "net" => self.execute_network_command(args),
            "parallel" | "multi" | "broadcast" | "parallel-run" => self.execute_parallel_command(args),
            "detail" | "details" | "conversations" => self.execute_detail_command(),
            "queue" => self.open_queue_overlay(),
            "rename" => {
                let arg = args.trim();
                if arg.is_empty() {
                    self.open_rename_overlay();
                } else {
                    self.rename_with_title(arg);
                }
            }
            "save" => self.execute_save_command(args),
            "sidebar" => self.toggle_sidebar(),
            "theme" => {
                self.theme = self.theme.next();
                self.persist_config();
                self.toast(ToastLevel::Info, format!("主题：{}", self.theme.label()));
            }
            "quit" => self.request_quit(),
            _ => self.toast(ToastLevel::Warn, format!("未知命令：/{name}")),
        }
    }

    pub(crate) fn report_status(&mut self) {
        let mut lines = Vec::new();
        lines.push("RMAT 状态".to_string());
        lines.push(format!("• 当前后端：{}（{}）", self.backend_display_name(), self.active_model_label()));
        lines.push(format!(
            "• 本地 Strata：CLI {}；服务 {}；地址 {}；模型 {}",
            if self.strata.cli_installed { "已安装" } else { "未找到" },
            if self.strata_status.reachable { "运行中" } else { self.strata_lifecycle.label() },
            self.strata.effective_base_url,
            self.effective_local_model()
        ));
        if let Some(acct) = &self.dsh_account {
            lines.push(format!(
                "• 在线 DSH：{}；{}；账号 {}；会话 {} 个；模型 {}",
                acct.display_url(),
                self.dsh_status.label(),
                if acct.username.is_empty() { "(无 Basic Auth)" } else { acct.username.as_str() },
                self.dsh_sessions.len(),
                self.dsh_selected_model.as_ref().map(|m| m.display()).unwrap_or_else(|| "默认".to_string())
            ));
        } else {
            lines.push("• 在线 DSH：未登录（/login）".to_string());
        }
        lines.push(format!(
            "• 模型提供方：{} 个（在线 {} / 本地 {}）；当前模型参数：{}（{}）",
            self.providers.len(),
            self.providers.iter().filter(|p| p.config.kind == ProviderKind::Online).count(),
            self.providers.iter().filter(|p| p.config.kind == ProviderKind::Local).count(),
            self.config.params.summary(),
            if self.config.params.auto { "自动" } else { "手动" }
        ));
        let project = self.current_project_path();
        lines.push(format!(
            "• 当前会话项目：{}（/project 修改；F2 仅显示当前模型与当前项目的历史会话）",
            if project.is_empty() { "未设置".to_string() } else { project }
        ));
        lines.push(format!(
            "• 当前模型权限范围：{}（F2 服务设置 → 模型 → 权限与审批可按模型独立设置）；当前 DSH 会话权限：{}",
            permissions::summary(self.current_permissions()),
            self.current_dsh_permission()
                .map(|p| permissions::preset_label(&p))
                .unwrap_or_else(|| "—".to_string())
        ));
        lines.push(format!(
            "• Agent 模式：{}；任务计划步骤：{} 项",
            if self.agent_mode { "开启" } else { "关闭" },
            self.agent_plan.len()
        ));
        lines.push(self.mcp_status_report());
        let usage = self.context_usage();
        lines.push(format!(
            "• 上下文：已用 {} / 设定 {}（{}%）；待发送附件 {} 个（/attach 上传；/context 查看详情；/compact 压缩）",
            human_tokens(usage.used as u64),
            human_tokens(usage.configured as u64),
            usage.percent(),
            self.pending_attachments.len()
        ));
        lines.push(format!(
            "• 排队请求：{} 项（{}）；待确认审批：{} 项",
            self.queue.len(),
            if self.queue_paused { "已暂停" } else { "自动执行" },
            self.approval_queue.len()
        ));
        let totals = self.session_token_totals();
        lines.push(format!(
            "• 本会话 token：总计 {}（输入 {} / 输出 {}，缓存读 {}）；历史记录 {} 条",
            totals.total_tokens,
            totals.prompt_tokens,
            totals.completion_tokens,
            totals.cache_read_tokens,
            self.store.list().len()
        ));
        let text = lines.join("\n");
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => {
                self.local_session.messages.push(Message::system(text))
            }
            BackendKind::Dsh => self.dsh_messages.push(Message::system(text)),
        }
        self.scroll = 0;
        self.toast(ToastLevel::Info, "状态已写入当前会话");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::OpenAiModel;
    use crate::providers::ProviderSource;
    use crate::util::{collapse_ws, take_chars};

    fn test_app() -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-app-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(paths, Config::default(), tx);
        (app, root)
    }

    #[test]
    fn command_menu_matches_prefix_only_without_whitespace() {
        let all = command_matches("/");
        assert_eq!(all.len(), COMMANDS.len());
        let m = command_matches("/st");
        assert!(m.iter().any(|c| c.name == "start"));
        assert!(m.iter().all(|c| c.name.starts_with("st")));
        assert!(command_matches("/mode dsh").is_empty());
        assert!(command_matches("hello").is_empty());
        for name in [
            "help",
            "services",
            "params",
            "usage",
            "history",
            "sessions",
            "providers",
            "mode",
            "new",
            "model",
        ] {
            assert!(find_command(name).is_some(), "missing command {name}");
        }
        assert!(find_command("nope").is_none());
    }

    #[test]
    fn login_field_editing_is_unicode_safe() {
        let mut f = LoginField::new("url", "你好ab".into(), false, "");
        f.left();
        f.backspace();
        assert_eq!(f.value, "你好b");
        f.home();
        f.insert_char('！');
        assert_eq!(f.value, "！你好b");
        f.delete();
        assert_eq!(f.value, "！好b");
        let masked = LoginField::new("token", "secret123".into(), true, "");
        assert_eq!(masked.display_value(), "•••••••••");
        let mut line = LoginField::new("url", "".into(), false, "");
        line.insert_str("http://x\r\ny");
        assert_eq!(line.value, "http://xy");
    }

    #[test]
    fn login_form_prefills_account_and_focuses_token() {
        let account = DshAccount {
            url: "https://dsh.example.com".into(),
            username: "alice".into(),
            password: "pw".into(),
            token: "tok".into(),
            saved_at: 0,
            ..Default::default()
        };
        let form = LoginForm::build(Some(&account), "");
        assert_eq!(form.fields[0].value, "https://dsh.example.com");
        assert_eq!(form.fields[1].value, "alice");
        assert_eq!(form.fields[3].value, "tok");
        assert_eq!(form.focus, 3);
        let empty = LoginForm::build(None, "https://x");
        assert_eq!(empty.focus, 0);
        assert_eq!(empty.fields[0].value, "https://x");
    }

    #[test]
    fn hardware_auto_tunes_params_and_manual_edits_persist() {
        let (mut app, root) = test_app();
        let hw = HardwareInfo {
            cpu_cores: 16,
            ram_total_gib: 30.8,
            gpu_name: Some("Test GPU".into()),
            vram_total_mib: Some(8_188),
            ..Default::default()
        };
        app.apply_hardware_info(hw);
        assert!(app.hardware_ready);
        assert!(app.config.params.auto);
        assert_eq!(app.config.params.context_budget, 16_384);
        assert_eq!(app.config.params.max_tokens, 2_048);

        // 手动调整温度后自动切到手动模式，并写入配置文件
        app.adjust_param_row(0, 1, false);
        assert!(!app.config.params.auto);
        assert!((app.config.params.temperature - 0.8).abs() < 1e-4);
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert!(!saved.params.auto);
        assert!((saved.params.temperature - 0.8).abs() < 1e-4);

        // 思考强度循环：auto -> off -> low
        app.adjust_param_row(5, 1, false);
        assert_eq!(app.config.params.reasoning_effort, "off");
        app.adjust_param_row(5, 1, false);
        assert_eq!(app.config.params.reasoning_effort, "low");

        // 再次自动检测会覆盖手动值并恢复自动模式
        app.apply_auto_params(false);
        assert!(app.config.params.auto);
        assert!((app.config.params.temperature - 0.7).abs() < 1e-4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn switching_providers_keeps_separate_sessions_and_models() {
        let (mut app, root) = test_app();
        app.providers.push(ProviderState {
            config: ProviderConfig {
                id: "demo".into(),
                name: "Demo".into(),
                kind: ProviderKind::Online,
                base_url: "http://127.0.0.1:9/v1".into(),
                models: vec!["m1".into(), "m2".into()],
                default_model: "m1".into(),
                ..Default::default()
            },
            source: ProviderSource::Configured,
            reachable: true,
            models: vec![
                OpenAiModel { id: "m1".into(), context_length: Some(4096) },
                OpenAiModel { id: "m2".into(), context_length: None },
            ],
            error: None,
            api_key_configured: false,
            latency_ms: Some(1),
        });
        assert!(app.switch_backend_internal(BackendKind::Provider("demo".into())));
        assert_eq!(app.backend, BackendKind::Provider("demo".into()));
        assert_eq!(app.local_session.backend, "provider:demo");
        assert_eq!(app.active_model_label(), "m1");
        // 写入一条消息以保存 provider 会话
        app.local_session.messages.push(Message::user("provider hello"));
        app.local_session.messages.push(Message::assistant("ok"));
        app.save_local_session();

        assert!(app.switch_backend_internal(BackendKind::Strata));
        assert_eq!(app.backend, BackendKind::Strata);
        assert_eq!(app.local_session.backend, "strata");

        // 切回提供方时恢复其历史会话
        assert!(app.switch_backend_internal(BackendKind::Provider("demo".into())));
        assert_eq!(app.local_session.messages.len(), 2);
        assert_eq!(app.local_session.messages[0].content, "provider hello");

        // 不存在的提供方不允许切换
        assert!(!app.switch_backend_internal(BackendKind::Provider("missing".into())));
        assert_eq!(app.backend, BackendKind::Provider("demo".into()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn history_entries_scope_to_active_model_and_backend() {
        let (mut app, root) = test_app();
        let active = app.active_model_id_for_history();
        let mut local = Session::new("strata", active.clone());
        local.title = "当前模型对话".into();
        local.messages.push(Message::user("本地问题"));
        local.messages.push(Message::assistant("本地回答"));
        app.store.save(&local).unwrap();
        let mut other = Session::new("strata", "other-model");
        other.title = "其他模型对话".into();
        other.messages.push(Message::user("其他问题"));
        other.messages.push(Message::assistant("其他回答"));
        app.store.save(&other).unwrap();

        let mut dsh_msgs = vec![Message::user("DSH 问题")];
        let mut answer = Message::assistant("DSH 回答");
        answer.model = Some("demo/m1".into());
        answer.reasoning = Some("思考内容".into());
        dsh_msgs.push(answer);
        let dsh = Session::dsh_cache("session-test-1", "DSH 对话", "demo/m1", "", dsh_msgs, None);
        app.store.save(&dsh).unwrap();
        app.dsh_active_session = Some("session-test-1".into());
        app.refresh_local_sessions();
        app.rebuild_history_entries();
        assert_eq!(app.history_entries.len(), 2, "只显示当前 Strata 模型会话 + 新建入口");
        assert!(app.history_entries[0].is_new);
        assert!(app.history_entries[0].title.contains(&active));
        assert!(app.history_entries.iter().any(|e| e.title == "当前模型对话"));
        assert!(!app.history_entries.iter().any(|e| e.title == "其他模型对话"));
        assert!(!app.history_entries.iter().any(|e| e.key == "session-test-1"));

        // 切换到在线 DSH 对应模型：历史跟随 DSH 模型，当前 DSH 会话高亮
        app.backend = BackendKind::Dsh;
        app.dsh_selected_model =
            Some(DshModelSelection { provider: "demo".into(), model: "m1".into(), reasoning_effort: None });
        app.rebuild_history_entries();
        assert_eq!(app.history_entries.len(), 2);
        let dsh_entry = app.history_entries.iter().find(|e| e.key == "session-test-1").unwrap();
        assert_eq!(dsh_entry.backend, BackendKind::Dsh);
        assert!(dsh_entry.current);
        assert_eq!(dsh_entry.messages.len(), 2);
        assert!(!app.history_entries.iter().any(|e| e.title == "当前模型对话"));

        // 切到另一 DSH 模型：不匹配的 DSH 会话隐藏
        app.dsh_selected_model =
            Some(DshModelSelection { provider: "demo".into(), model: "m2".into(), reasoning_effort: None });
        app.rebuild_history_entries();
        assert_eq!(app.history_entries.len(), 1);
        assert!(app.history_entries[0].is_new);

        // 切回本地其他模型：只显示该模型会话
        app.backend = BackendKind::Strata;
        app.apply_session_model(&BackendKind::Strata, "other-model");
        app.rebuild_history_entries();
        assert_eq!(app.history_entries.len(), 2);
        assert!(app.history_entries.iter().any(|e| e.title == "其他模型对话"));
        assert!(!app.history_entries.iter().any(|e| e.title == "当前模型对话"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn truncation_and_whitespace_helpers() {
        let t = collapse_ws("a\n b   c");
        assert_eq!(t, "a b c");
        assert_eq!(take_chars("abcdef", 3), "abc");
    }

    #[test]
    fn queue_management_edit_reorder_delete_and_pause_dispatch() {
        let (mut app, root) = test_app();
        app.local_generating = true;
        app.enqueue_request("一".into());
        app.enqueue_request("二".into());
        app.enqueue_request("三".into());
        assert_eq!(app.queue.len(), 3);
        assert_eq!(app.queue_selected, 0);
        app.queue_select_delta(1);
        assert_eq!(app.queue_selected, 1);
        app.queue_move_selected(-1);
        assert_eq!(app.queue[0].text, "二");
        assert_eq!(app.queue[1].text, "一");
        assert_eq!(app.queue_selected, 0);
        app.queue_start_edit_selected();
        app.queue_editor.as_mut().unwrap().editor.set_text("二（修改）".to_string());
        app.queue_save_edit();
        assert_eq!(app.queue[0].text, "二（修改）");
        app.queue_toggle_pause();
        assert!(app.queue_paused);
        app.queue_delete_selected();
        assert_eq!(app.queue.len(), 2);
        app.queue_toggle_pause();
        assert!(!app.queue_paused);
        app.enqueue_request("四".into());
        assert_eq!(app.queue.last().unwrap().text, "四");
        assert_eq!(app.queue.len(), 3);

        // 切到未连接的 DSH 后恢复队列：无法发送时保留队列并自动暂停
        app.local_generating = false;
        app.backend = BackendKind::Dsh;
        app.dsh_status = DshConnStatus::Disconnected;
        app.dsh_client = None;
        app.dsh_polling = false;
        app.queue_toggle_pause();
        assert!(app.queue_paused);
        assert_eq!(app.queue.len(), 3);
        app.on_request_finished();
        assert_eq!(app.queue.len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn approval_popup_supplement_and_policy_auto_decisions() {
        let (mut app, root) = test_app();
        app.backend = BackendKind::Dsh;
        app.config.permissions.approval = "ask".into();
        app.config.permissions.allow_write = true;
        app.current_request_text = Some("原任务".into());
        let ev = || serde_json::json!({"toolName":"write","callId":"c1","reason":"写入文件"});
        app.handle_approval_event("cid".into(), "ev1".into(), "agent".into(), ev());
        assert_eq!(app.approval_queue.len(), 1);
        assert_eq!(app.overlay, Some(OverlayKind::Confirm));
        app.handle_approval_event("cid".into(), "ev2".into(), "agent".into(), ev());
        assert_eq!(app.approval_queue.len(), 2);
        app.cancel_pending_approval("ev2");
        assert_eq!(app.approval_queue.len(), 1);
        app.confirm_editor.set_text("请改用只读方式".to_string());
        app.submit_approval_supplement();
        assert!(app.approval_queue.is_empty());
        assert_eq!(app.overlay, None);
        assert_eq!(app.queue.len(), 1);
        assert!(app.queue[0].text.contains("原任务"));
        assert!(app.queue[0].text.contains("补充要求"));
        assert!(app.queue[0].text.contains("请改用只读方式"));
        let _ = std::fs::remove_dir_all(&root);

        // 工具类别禁止 → 自动拒绝，不弹窗
        let (mut app2, root2) = test_app();
        app2.backend = BackendKind::Dsh;
        app2.config.permissions.allow_write = false;
        app2.handle_approval_event("c".into(), "e1".into(), "a".into(), ev());
        assert!(app2.approval_queue.is_empty());
        assert_eq!(app2.overlay, None);
        assert!(app2.toast.as_ref().is_some_and(|t| t.text.contains("已按权限范围拒绝")));

        // 策略 auto_deny
        app2.config.permissions.allow_write = true;
        app2.config.permissions.approval = "auto_deny".into();
        app2.handle_approval_event("c".into(), "e2".into(), "a".into(), ev());
        assert!(app2.approval_queue.is_empty());
        assert!(app2.toast.as_ref().is_some_and(|t| t.text.contains("自动拒绝")));

        // 策略 auto_allow
        app2.config.permissions.approval = "auto_allow".into();
        app2.handle_approval_event("c".into(), "e3".into(), "a".into(), ev());
        assert!(app2.approval_queue.is_empty());
        assert!(app2.toast.as_ref().is_some_and(|t| t.text.contains("自动批准")));
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn permissions_overlay_cycles_presets_and_persists() {
        let (mut app, root) = test_app();
        app.open_permissions_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Permissions));
        let key = app.active_model_key();
        let global = app.config.permissions.clone();
        let before = app.current_permissions().dsh_preset.clone();
        app.adjust_permission_row(0, 1);
        assert_ne!(app.current_permissions().dsh_preset, before);
        app.adjust_permission_row(0, -1);
        assert_eq!(app.current_permissions().dsh_preset, before);
        app.adjust_permission_row(1, 1);
        assert_eq!(app.current_permissions().approval, "auto_allow");
        assert!(app.current_permissions().allow_write);
        app.adjust_permission_row(2, 1);
        assert!(!app.current_permissions().allow_write);
        app.adjust_permission_row(3, 1);
        assert!(!app.current_permissions().allow_exec);
        app.adjust_permission_row(4, 1);
        assert!(!app.current_permissions().allow_network);
        app.adjust_permission_row(5, 1);
        assert!(!app.current_permissions().allow_other);
        app.start_permission_workspace_edit();
        app.permissions_editor.as_mut().unwrap().set_text(" /tmp/rmat-ws/ ".to_string());
        app.save_permission_workspace_edit();
        assert_eq!(app.current_permissions().workspace, "/tmp/rmat-ws");
        // 全局默认权限不被 F5 修改
        assert_eq!(app.config.permissions, global);
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert_eq!(saved.permissions, global);
        let scoped = saved.model_permissions.get(&key).expect("当前模型权限应单独保存");
        assert_eq!(scoped.dsh_preset, before);
        assert_eq!(scoped.approval, "auto_allow");
        assert!(!scoped.allow_write);
        assert_eq!(scoped.workspace, "/tmp/rmat-ws");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn f9_permissions_are_scoped_per_model_and_persisted() {
        let (mut app, root) = test_app();
        let key1 = app.active_model_key();
        app.adjust_permission_row(2, 1);
        assert!(!app.current_permissions().allow_write);
        assert!(app.config.permissions.allow_write, "全局默认权限不应被 F5 修改");
        let other_key = "provider:other::other-model";
        assert!(app.config.permissions_for_model(other_key).allow_write, "其他模型应继续使用默认权限");
        // 切换到另一个模型：应使用该模型自己的默认权限，并可独立修改
        app.backend = BackendKind::Provider("other".to_string());
        app.provider_choices.insert("other".to_string(), "other-model".to_string());
        assert_eq!(app.active_model_key(), other_key);
        assert!(app.current_permissions().allow_write);
        app.adjust_permission_row(3, 1);
        assert!(!app.current_permissions().allow_exec);
        assert!(app.current_permissions().allow_write);
        let saved = Config::load(&app.paths.config_file()).unwrap();
        let first = saved.model_permissions.get(&key1).expect("第一个模型权限");
        assert!(!first.allow_write);
        assert!(first.allow_exec);
        let second = saved.model_permissions.get(other_key).expect("第二个模型权限");
        assert!(second.allow_write);
        assert!(!second.allow_exec);
        assert!(saved.permissions.allow_write && saved.permissions.allow_exec);
        assert_eq!(saved.model_permissions.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_local_session_updates_header_store_and_overlay() {
        let (mut app, root) = test_app();
        app.local_session.messages.push(Message::user("hi"));
        app.local_session.messages.push(Message::assistant("yo"));
        app.local_session.touch();
        app.save_local_session();
        app.rename_with_title("  新标题  ");
        assert_eq!(app.local_session.title, "新标题");
        let loaded = app.store.load(&app.local_session.id).unwrap().unwrap();
        assert_eq!(loaded.title, "新标题");
        app.open_rename_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Rename));
        assert_eq!(app.rename_editor.text, "新标题");
        app.rename_editor.set_text("   ".to_string());
        app.submit_rename();
        assert_eq!(app.local_session.title, "新标题");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn save_command_exports_local_session_to_user_path() {
        let root = std::env::temp_dir().join(format!("rmat-app-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        app.local_session.title = "保存测试".into();
        app.local_session.messages.push(Message::user("保存测试问题"));
        let mut answer = Message::assistant("保存测试回答");
        answer.reasoning = Some("内部思考".into());
        app.local_session.messages.push(answer);
        let path = root.join("out").join("chat.md");
        app.execute_save_command(path.to_str().unwrap());
        let event = tokio::time::timeout(Duration::from_secs(8), rx.recv()).await.unwrap().unwrap();
        match event {
            AppEvent::Exported(Ok(saved)) => assert_eq!(saved, path),
            other => panic!("unexpected export event: {other:?}"),
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# 保存测试"));
        assert!(text.contains("保存测试回答"));
        assert!(text.contains("内部思考"));
        let json_path = root.join("out").join("chat.json");
        app.execute_save_command(json_path.to_str().unwrap());
        let event = tokio::time::timeout(Duration::from_secs(8), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(event, AppEvent::Exported(Ok(_))));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&json_path).unwrap()).unwrap();
        assert_eq!(value["title"], "保存测试");
        assert_eq!(value["messages"][1]["reasoning"], "内部思考");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn quit_requires_command_and_confirms_when_running() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let (mut app, root) = test_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert!(!app.should_quit);
        assert!(app.toast.as_ref().is_some_and(|t| t.text.contains("/quit")));
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(!app.should_quit);
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(!app.should_quit);
        assert!(app.editor.is_empty());

        // 空闲时 /quit 直接退出
        let (mut idle, root2) = test_app();
        idle.execute_command("quit", "");
        assert!(idle.should_quit);

        // 生成中 /quit 弹出确认；取消后恢复队列状态；直接退出立即置位
        let (mut running, root3) = test_app();
        running.local_generating = true;
        running.local_session.messages.push(Message::assistant_pending("demo"));
        running.enqueue_request("排队需求".into());
        running.execute_command("quit", "");
        assert_eq!(running.overlay, Some(OverlayKind::Quit));
        assert!(!running.should_quit);
        assert!(running.queue_paused);
        running.quit_confirm_choice(2);
        assert_eq!(running.overlay, None);
        assert!(!running.queue_paused);
        assert!(!running.should_quit);
        running.execute_command("quit", "");
        running.quit_confirm_choice(1);
        assert!(running.should_quit);

        // 停止模型并退出：取消本地生成、清空队列并退出
        let (mut stop, root4) = test_app();
        stop.local_generating = true;
        stop.local_session.messages.push(Message::assistant_pending("demo"));
        stop.enqueue_request("排队需求".into());
        stop.execute_command("quit", "");
        stop.quit_confirm_choice(0);
        assert!(stop.should_quit);
        assert!(!stop.local_generating);
        assert!(stop.queue.is_empty());
        assert!(stop.local_session.messages.iter().all(|m| !m.pending));

        // 仅队列非空时也会确认，选择清空队列并退出
        let (mut queued, root5) = test_app();
        queued.local_generating = true;
        queued.enqueue_request("仅排队".into());
        queued.local_generating = false;
        queued.execute_command("quit", "");
        assert_eq!(queued.overlay, Some(OverlayKind::Quit));
        queued.quit_confirm_choice(0);
        assert!(queued.should_quit);
        assert!(queued.queue.is_empty());

        // DSH 运行中停止并退出（无 client 时直接退出）
        let (mut dsh, root6) = test_app();
        dsh.backend = BackendKind::Dsh;
        dsh.dsh_polling = true;
        dsh.dsh_active_session = Some("sid".into());
        dsh.dsh_client = None;
        dsh.execute_command("quit", "");
        assert_eq!(dsh.overlay, Some(OverlayKind::Quit));
        dsh.quit_confirm_choice(0);
        assert!(dsh.should_quit);
        assert!(!dsh.dsh_polling);

        // Ctrl+C 生成中只取消当前生成并暂停队列，不退出应用
        let (mut cancel, root7) = test_app();
        cancel.local_generating = true;
        cancel.local_session.messages.push(Message::assistant_pending("demo"));
        cancel.enqueue_request("排队需求".into());
        cancel.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(!cancel.should_quit);
        assert!(!cancel.local_generating);
        assert!(cancel.queue_paused);
        assert_eq!(cancel.queue.len(), 1);

        // 等待停止 DSH 的事件到达后才退出
        let (mut waiting, root8) = test_app();
        waiting.quit_waiting = true;
        waiting.overlay = Some(OverlayKind::Quit);
        waiting.handle_event(AppEvent::QuitAfterStop);
        assert!(waiting.should_quit);
        assert!(!waiting.quit_waiting);

        for r in [root, root2, root3, root4, root5, root6, root7, root8] {
            let _ = std::fs::remove_dir_all(r);
        }
    }

    #[tokio::test]
    async fn stop_dsh_for_exit_requests_cancel_then_quits_on_event() {
        let root = std::env::temp_dir().join(format!("rmat-app-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        app.http = reqwest::Client::new();
        let account = DshAccount {
            url: "http://127.0.0.1:9".into(),
            username: String::new(),
            password: String::new(),
            token: "tok".into(),
            saved_at: 0,
            ..Default::default()
        };
        app.backend = BackendKind::Dsh;
        app.dsh_client = Some(DshClient::new(&account, 5).unwrap());
        app.dsh_active_session = Some("sid".into());
        app.dsh_polling = true;
        app.dsh_messages.push(Message::user("测试"));
        app.execute_command("quit", "");
        assert_eq!(app.overlay, Some(OverlayKind::Quit));
        app.quit_confirm_choice(0);
        assert!(app.quit_waiting);
        assert!(!app.dsh_polling);
        assert_eq!(app.overlay, Some(OverlayKind::Quit));
        let event = tokio::time::timeout(Duration::from_secs(8), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(event, AppEvent::QuitAfterStop));
        app.handle_event(event);
        assert!(app.should_quit);
        assert!(!app.quit_waiting);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn history_follows_model_and_session_switching() {
        let (mut app, root) = test_app();
        let active = app.active_model_id_for_history();
        let mut s1 = Session::new("strata", active.clone());
        s1.title = "会话一".into();
        s1.messages.push(Message::user("一的问题"));
        s1.messages.push(Message::assistant("一的回答"));
        app.store.save(&s1).unwrap();
        let mut s2 = Session::new("strata", active.clone());
        s2.title = "会话二".into();
        s2.messages.push(Message::user("二的问题"));
        s2.messages.push(Message::assistant("二的回答"));
        app.store.save(&s2).unwrap();
        let mut other = Session::new("strata", "other-model");
        other.title = "其他模型会话".into();
        other.messages.push(Message::user("其他问题"));
        other.messages.push(Message::assistant("其他回答"));
        app.store.save(&other).unwrap();

        app.local_session = s1.clone();
        app.refresh_local_sessions();
        app.open_history_overlay();
        assert_eq!(app.history_entries.iter().filter(|e| !e.is_new).count(), 2);
        assert_eq!(app.history_entries[app.history_selected].key, s1.id);
        assert!(app.history_entries[app.history_selected].current);

        // 切换会话：历史当前高亮跟随新会话
        app.load_local_session(&s2.id);
        assert_eq!(app.local_session.id, s2.id);
        app.open_history_overlay();
        assert_eq!(app.history_entries[app.history_selected].key, s2.id);
        assert!(app.history_entries[app.history_selected].current);

        // 从历史记录打开会话：当前会话与高亮跟随
        let idx = app.history_entries.iter().position(|e| !e.is_new && e.key == s1.id).unwrap();
        app.history_selected = idx;
        app.apply_history_selection();
        assert_eq!(app.local_session.id, s1.id);
        app.open_history_overlay();
        assert_eq!(app.history_entries[app.history_selected].key, s1.id);
        assert!(app.history_entries[app.history_selected].current);

        // 新建会话：历史高亮新建入口，没有当前旧会话
        app.new_local_session();
        app.open_history_overlay();
        assert!(app.history_entries[app.history_selected].is_new);
        assert!(app.history_entries.iter().all(|e| !e.current));

        // 通过模型选择器切换模型：历史范围切换到新模型，当前会话跟随
        app.strata_status.models = vec![
            crate::strata::StrataModelInfo { id: active.clone(), ..Default::default() },
            crate::strata::StrataModelInfo { id: "other-model".into(), ..Default::default() },
        ];
        app.open_model_picker();
        let pos = app
            .picker_entries
            .iter()
            .position(
                |e| matches!(&e.selection, Some(PickerSelection::Local { model }) if model == "other-model"),
            )
            .expect("other-model option");
        app.picker_selected = pos;
        app.apply_picker_selection();
        assert_eq!(app.active_model_id_for_history(), "other-model");
        app.open_history_overlay();
        assert!(app.history_entries.iter().any(|e| e.title == "其他模型会话"));
        assert!(!app.history_entries.iter().any(|e| e.title == "会话一" || e.title == "会话二"));
        // 切回原模型：原模型会话重新出现
        app.open_model_picker();
        let pos = app
            .picker_entries
            .iter()
            .position(|e| matches!(&e.selection, Some(PickerSelection::Local { model }) if model == &active))
            .expect("active model option");
        app.picker_selected = pos;
        app.apply_picker_selection();
        assert_eq!(app.active_model_id_for_history(), active);
        app.open_history_overlay();
        assert!(app.history_entries.iter().any(|e| e.title == "会话一" || e.title == "会话二"));
        assert!(!app.history_entries.iter().any(|e| e.title == "其他模型会话"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_path_settings_group_and_filter_sessions() {
        let (mut app, root) = test_app();
        let proj_a = root.join("projA").to_string_lossy().to_string();
        let proj_b = root.join("projB").to_string_lossy().to_string();
        // 当前会话设置项目地址（带尾部斜杠会被规整）并保存到项目目录
        app.local_session.messages.push(Message::user("项目 A 的问题"));
        app.local_session.messages.push(Message::assistant("项目 A 的回答"));
        app.execute_command("project", &format!("{proj_a}/"));
        assert_eq!(app.current_project_path(), proj_a);
        // 含 ..、. 与软链接的路径会被规整为系统真实绝对路径
        let weird = format!("{}/nested/../projA/", root.display());
        app.execute_command("project", &weird);
        assert_eq!(app.current_project_path(), proj_a);
        let registry = std::fs::read_to_string(root.join("data").join("projects.json")).unwrap();
        assert!(registry.contains(&proj_a));
        assert!(!registry.contains(".."));
        let loaded = app.store.load(&app.local_session.id).unwrap().unwrap();
        assert_eq!(loaded.project_path, proj_a);
        let session_id = app.local_session.id.clone();
        let file_a = root.join("projA").join(".rmat").join("sessions").join(format!("{session_id}.json"));
        assert!(file_a.exists(), "项目 A 会话应保存到项目目录 .rmat/sessions");

        // 新建同后端会话继承项目地址；再改为项目 B
        app.local_generating = true;
        app.enqueue_request("排队".into());
        app.local_generating = false;
        app.queue.clear();
        app.new_local_session();
        assert_eq!(app.local_session.project_path, proj_a);
        app.local_session.messages.push(Message::user("项目 B 的问题"));
        app.local_session.messages.push(Message::assistant("项目 B 的回答"));
        app.execute_command("project", &proj_b);
        assert_eq!(app.current_project_path(), proj_b);
        let saved_b = app.store.load(&app.local_session.id).unwrap().unwrap();
        assert_eq!(saved_b.project_path, proj_b);
        let file_b =
            root.join("projB").join(".rmat").join("sessions").join(format!("{}.json", app.local_session.id));
        assert!(file_b.exists(), "项目 B 会话应保存到项目 B 目录 .rmat/sessions");
        assert!(
            !root
                .join("projA")
                .join(".rmat")
                .join("sessions")
                .join(format!("{}.json", app.local_session.id))
                .exists()
        );

        // 缓存一个同属项目 B 的 DSH 会话
        let mut dsh_msgs = vec![Message::user("远程问题")];
        dsh_msgs.push(Message::assistant("远程回答"));
        let dsh = Session::dsh_cache("session-proj-b", "远程项目 B", "demo/m", &proj_b, dsh_msgs, None);
        app.store.save(&dsh).unwrap();
        assert!(root.join("projB").join(".rmat").join("sessions").join("session-proj-b.json").exists());
        app.refresh_local_sessions();
        app.rebuild_history_entries();

        assert_eq!(app.project_entries.len(), 3);
        assert!(app.project_entries[0].all);
        // 项目统计同样只包含当前模型（Strata）的会话，DSH 缓存不计入当前模型
        assert_eq!(app.project_entries[0].count, 2);
        let a = app.project_entries.iter().find(|e| !e.all && e.path == proj_a).unwrap();
        assert_eq!(a.count, 1);
        assert!(!a.current);
        let b = app.project_entries.iter().find(|e| !e.all && e.path == proj_b).unwrap();
        assert_eq!(b.count, 1);
        assert!(b.current);

        // 项目选择器 → 按项目筛选历史（排除新建行）
        app.open_project_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Projects));
        app.projects_selected = app.project_entries.iter().position(|e| !e.all && e.path == proj_a).unwrap();
        app.open_selected_project_sessions();
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert_eq!(app.current_project_path(), proj_a, "打开项目会话会切换当前项目");
        assert_eq!(app.history_project_filter, None);
        assert!(app.history_entries.iter().any(|e| e.is_new));
        // 切换当前项目会迁移当前会话到新项目目录，因此项目 A 下现有两条会话
        assert_eq!(app.history_entries.iter().filter(|e| !e.is_new).count(), 2);
        assert!(app.history_entries.iter().filter(|e| !e.is_new).all(|e| e.project_path == proj_a));

        // F2 历史始终仅显示当前模型 + 当前项目
        app.open_history_overlay();
        assert_eq!(app.history_project_filter, None);
        assert!(app.history_entries.iter().any(|e| e.is_new));
        assert_eq!(app.history_entries.iter().filter(|e| !e.is_new).count(), 2);
        assert!(app.history_entries.iter().filter(|e| !e.is_new).all(|e| e.project_path == proj_a));

        // 在项目选择器中按 S 将项目设为当前会话项目（当前已只剩 A 项目会话）
        app.open_project_overlay();
        app.projects_selected = app.project_entries.iter().position(|e| !e.all && e.path == proj_a).unwrap();
        app.apply_selected_project_as_current();
        assert_eq!(app.current_project_path(), proj_a);

        // DSH 项目地址：保存到项目目录；切换项目时旧会话缓存保留在旧项目并重置活动会话
        let (mut dsh_app, root2) = test_app();
        let remote_old = root2.join("remote-old").to_string_lossy().to_string();
        let remote_new = root2.join("remote-new").to_string_lossy().to_string();
        dsh_app.backend = BackendKind::Dsh;
        dsh_app.dsh_active_session = Some("sid-p".into());
        dsh_app.dsh_messages.push(Message::user("你好"));
        dsh_app.dsh_project_path = remote_old.clone();
        dsh_app.save_dsh_cache();
        let cached = dsh_app.store.load("sid-p").unwrap().unwrap();
        assert_eq!(cached.project_path, remote_old);
        assert!(root2.join("remote-old").join(".rmat").join("sessions").join("sid-p.json").exists());
        dsh_app.execute_command("project", &remote_new);
        assert_eq!(dsh_app.current_project_path(), remote_new);
        assert!(dsh_app.dsh_active_session.is_none(), "切换 DSH 项目后应重置活动会话到新项目");
        assert!(dsh_app.dsh_messages.is_empty());
        assert!(root2.join("remote-new").join(".rmat").join("sessions").exists());
        let cached = dsh_app.store.load("sid-p").unwrap().unwrap();
        assert_eq!(cached.project_path, remote_old, "旧会话缓存保留在旧项目目录");
        assert!(!root2.join("remote-new").join(".rmat").join("sessions").join("sid-p.json").exists());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn thinking_rounds_fold_highlight_and_focus() {
        let (mut app, root) = test_app();
        let mut a1 = Message::assistant("回答一");
        a1.reasoning = Some("思考一".into());
        let mut a2 = Message::assistant("回答二");
        a2.reasoning = Some("思考二".into());
        app.local_session.messages = vec![Message::user("需求一"), a1, Message::user("需求二"), a2];
        app.rebuild_rounds_entries();
        assert_eq!(app.rounds_entries.len(), 2);
        assert_eq!(app.rounds_entries[0].demand, "需求一");
        assert_eq!(app.rounds_entries[1].thinking_ids.len(), 1);
        let id1 = app.rounds_entries[0].thinking_ids[0].clone();
        let id2 = app.rounds_entries[1].thinking_ids[0].clone();
        assert_ne!(id1, id2);

        app.open_rounds_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Rounds));
        assert_eq!(app.rounds_selected, 1);
        app.rounds_selected = 0;
        app.apply_rounds_selection();
        assert_eq!(app.overlay, None);
        assert_eq!(app.highlight_thinking.as_deref(), Some(id1.as_str()));
        assert!(app.expanded_thinking.contains(&id1));
        assert!(!app.expanded_thinking.contains(&id2));
        assert!(app.think_scroll_to_focus);
        assert!(app.show_reasoning);

        // Alt+T 折叠/展开当前高亮项
        app.toggle_thinking_fold();
        assert!(!app.expanded_thinking.contains(&id1));
        assert_eq!(app.highlight_thinking.as_deref(), Some(id1.as_str()));
        app.toggle_thinking_fold();
        assert!(app.expanded_thinking.contains(&id1));

        // 切换/重置会话状态
        app.reset_thinking_view();
        assert!(app.expanded_thinking.is_empty());
        assert!(app.highlight_thinking.is_none());
        assert!(!app.think_scroll_to_focus);

        // 打开历史会话自动定位最开始的思考项
        app.focus_first_thinking_on_open();
        assert_eq!(app.highlight_thinking.as_deref(), Some(id1.as_str()));
        assert!(app.expanded_thinking.contains(&id1));
        assert!(app.think_scroll_to_focus);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_done_records_request_total_elapsed() {
        let (mut app, root) = test_app();
        let submitted = now_millis() - 5_000;
        let mut user = Message::user("计时需求");
        user.created_at = submitted;
        app.local_session.messages.push(user);
        let mut assistant = Message::assistant_pending("demo");
        assistant.created_at = now_millis();
        let assistant_id = assistant.id.clone();
        app.local_session.messages.push(assistant);
        app.local_session.touch();
        app.local_generating = true;
        app.local_seq = 1;
        app.active_request_submitted_at = Some(submitted);
        let session_id = app.local_session.id.clone();
        app.handle_event(AppEvent::LocalDone {
            seq: 1,
            session_id,
            assistant_id,
            result: Err("测试结束".into()),
        });
        let saved = app.store.load(&app.local_session.id).unwrap().unwrap();
        let user = saved.messages.iter().find(|m| m.role == Role::User).unwrap();
        assert_eq!(user.created_at, submitted);
        assert!(user.total_elapsed_ms.unwrap() >= 4_900);
        assert!(app.active_request_submitted_at.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_state_restores_backend_project_and_conversation() {
        let root = std::env::temp_dir().join(format!("rmat-restore-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let proj = root.join("restore-proj");
        let proj_str = proj.to_string_lossy().to_string();

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths.clone(), Config::default(), tx);
        app.execute_command("project", &proj_str);
        let mut user = Message::user("恢复需求");
        user.total_elapsed_ms = Some(1234);
        let mut assistant = Message::assistant("恢复结果");
        assistant.reasoning = Some("恢复的思考过程".into());
        assistant.tool_calls = vec![ToolCallInfo {
            name: "bash".into(),
            summary: "echo ok".into(),
            status: Some(ToolCallStatus::Completed),
            output: Some("ok".into()),
            ..Default::default()
        }];
        app.local_session.messages.push(user);
        app.local_session.messages.push(assistant);
        app.local_session.title = "恢复测试会话".into();
        app.save_local_session();
        let session_id = app.local_session.id.clone();
        app.shutdown();

        // 新进程启动：恢复后台、项目地址、会话、思考与工具调用内容
        let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
        let restored = App::new(paths.clone(), Config::default(), tx2);
        assert_eq!(restored.backend, BackendKind::Strata);
        assert_eq!(restored.local_session.id, session_id);
        assert_eq!(restored.local_session.title, "恢复测试会话");
        assert_eq!(restored.current_project_path(), proj_str);
        assert_eq!(restored.local_session.messages.len(), 2);
        assert_eq!(restored.local_session.messages[1].reasoning.as_deref(), Some("恢复的思考过程"));
        assert_eq!(restored.local_session.messages[1].tool_calls.len(), 1);
        assert_eq!(restored.local_session.messages[1].tool_calls[0].name, "bash");
        assert_eq!(restored.local_session.messages[0].total_elapsed_ms, Some(1234));
        assert!(restored.local_sessions.iter().any(|s| s.id == session_id && s.project_path == proj_str));

        // DSH 会话与项目恢复
        let proj_dsh = root.join("restore-dsh-proj");
        let proj_dsh_str = proj_dsh.to_string_lossy().to_string();
        let (tx3, _rx3) = tokio::sync::mpsc::unbounded_channel();
        let mut dsh_app = App::new(paths.clone(), Config::default(), tx3);
        let mut dsh_user = Message::user("DSH 恢复需求");
        dsh_user.total_elapsed_ms = Some(4321);
        let mut dsh_assistant = Message::assistant("DSH 恢复结果");
        dsh_assistant.reasoning = Some("DSH 思考".into());
        let cache = Session::dsh_cache(
            "sid-restore",
            "DSH 恢复会话",
            "demo/m",
            &proj_dsh_str,
            vec![dsh_user, dsh_assistant],
            None,
        );
        dsh_app.store.save(&cache).unwrap();
        dsh_app.backend = BackendKind::Dsh;
        dsh_app.dsh_active_session = Some("sid-restore".into());
        dsh_app.dsh_title = Some("DSH 恢复会话".into());
        dsh_app.dsh_project_path = proj_dsh_str.clone();
        dsh_app.dsh_messages = cache.messages.clone();
        dsh_app.save_dsh_cache();
        dsh_app.shutdown();

        let (tx4, _rx4) = tokio::sync::mpsc::unbounded_channel();
        let restored_dsh = App::new(paths.clone(), Config::default(), tx4);
        assert_eq!(restored_dsh.backend, BackendKind::Dsh);
        assert_eq!(restored_dsh.dsh_active_session.as_deref(), Some("sid-restore"));
        assert_eq!(restored_dsh.current_project_path(), proj_dsh_str);
        assert_eq!(restored_dsh.dsh_title.as_deref(), Some("DSH 恢复会话"));
        assert_eq!(restored_dsh.dsh_messages.len(), 2);
        assert_eq!(restored_dsh.dsh_messages[1].reasoning.as_deref(), Some("DSH 思考"));
        assert_eq!(restored_dsh.dsh_messages[0].total_elapsed_ms, Some(4321));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn focus_shortcuts_cancel_shift_lr_and_input_alt_panels() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        app.scroll = 0;
        app.think_scroll = 0;
        app.tool_scroll = 0;
        app.tool_scroll_max = 10;
        // 构造 2 个思考项与 2 个工具调用项用于选择/详情测试
        app.local_session.messages.push(Message::user("测试需求"));
        for (i, label) in ["思考一", "思考二"].iter().enumerate() {
            let mut msg = Message::assistant(format!("执行结果 {i}"));
            msg.reasoning = Some((*label).to_string());
            msg.model = Some("demo".into());
            msg.tool_calls.push(ToolCallInfo {
                name: format!("tool_{i}"),
                summary: format!("summary_{i}"),
                is_error: false,
                call_id: Some(format!("call_{i}")),
                status: Some(ToolCallStatus::Completed),
                args: Some(format!("arg={i}")),
                full_args: None,
                output: Some(format!("output_{i}")),
                full_output: None,
                started_at: Some(1000),
                finished_at: Some(1200),
            });
            app.local_session.messages.push(msg);
        }
        assert_eq!(app.pane_focus, PaneFocus::Input);

        // Shift+←/→ 已取消：不切换焦点，也不移动输入框光标
        app.editor.set_text("abc");
        app.editor.cursor = 3;
        for code in [KeyCode::Left, KeyCode::Right] {
            app.handle_editor_key(KeyEvent::new(code, KeyModifiers::SHIFT));
            assert_eq!(app.pane_focus, PaneFocus::Input);
            assert_eq!(app.editor.cursor, 3);
        }
        app.editor.clear();

        // Alt+1..4 聚焦并纵向展开对应窗口
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Results);
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.scroll, 3);
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.scroll, 0);

        app.handle_editor_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Thinking);
        // 思考窗口：↑↓ 移动选择光标（不滚动）Enter 打开详情
        app.thinking_selected = 0;
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.thinking_selected, 0);
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.thinking_selected, 1);
        assert_eq!(app.think_scroll, 0);
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.thinking_selected, 0);
        app.handle_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::ThinkingDetail));
        assert_eq!(app.thinking_detail_index, Some(0));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);

        app.handle_editor_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Tools);
        app.tool_selected = 0;
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.tool_selected, 0);
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.tool_selected, 1);
        assert_eq!(app.tool_scroll, 0);
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.tool_selected, 0);
        app.handle_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::ToolDetail));
        assert_eq!(app.tool_detail_index, Some(0));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);

        app.handle_editor_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Terminal);
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Results);
        // 输入框快捷键在非输入框焦点时不触发
        app.editor.history = vec!["/help".into(), "普通输入".into()];
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.overlay, None);
        app.handle_editor_key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        assert_eq!(app.overlay, None);
        assert!(!app.voice.recording);
        app.handle_editor_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.pane_focus, PaneFocus::Input);

        // 焦点在窗格时 Esc 回到输入框（不清空输入）
        app.editor.set_text("保留文本");
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Results);
        app.handle_editor_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.pane_focus, PaneFocus::Input);
        assert_eq!(app.editor.text, "保留文本");

        // Shift+↑/↓ 上下功能保持不变
        app.editor.clear();
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(app.overlay, Some(OverlayKind::Commands));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        // 输入框焦点下 Alt+↑ / Alt+↓ 打开历史有效输入 / 最近有效命令
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::RecentCommands));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        // 输入框焦点下普通 ↑↓ 保持原有历史功能（不滚动窗格）
        app.scroll = 0;
        app.editor.history = vec!["old".into()];
        app.editor.clear();
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.scroll, 0);

        // Ctrl/Alt + 方向键快捷键已取消：不再移动光标/滚动/弹层
        app.editor.set_text("abc def");
        app.editor.cursor = 7;
        app.pane_focus = PaneFocus::Results;
        app.scroll = 0;
        app.think_scroll = 0;
        app.tool_scroll = 2;
        app.tool_scroll_max = 10;
        app.handle_editor_key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(app.editor.cursor, 7);
        for (code, mods) in [
            (KeyCode::Up, KeyModifiers::CONTROL),
            (KeyCode::Down, KeyModifiers::CONTROL),
            (KeyCode::Left, KeyModifiers::ALT),
            (KeyCode::Right, KeyModifiers::ALT),
        ] {
            app.handle_editor_key(KeyEvent::new(code, mods));
        }
        assert_eq!(app.scroll, 0);
        assert_eq!(app.think_scroll, 0);
        assert_eq!(app.tool_scroll, 2);
        assert_eq!(app.overlay, None);
        assert!(!app.voice.recording);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn multi_model_workspaces_keep_projects_sessions_and_switch_with_ctrl_tab() {
        use crate::openai::OpenAiModel;
        use crate::providers::ProviderSource;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let make_provider = |id: &str, model: &str| ProviderState {
            config: ProviderConfig {
                id: id.into(),
                name: format!("提供方 {id}"),
                kind: ProviderKind::Online,
                base_url: "http://127.0.0.1:9/v1".into(),
                default_model: model.into(),
                models: vec![model.into()],
                ..Default::default()
            },
            source: ProviderSource::Configured,
            reachable: true,
            models: vec![OpenAiModel { id: model.into(), context_length: None }],
            error: None,
            api_key_configured: true,
            latency_ms: None,
        };
        app.providers = vec![make_provider("p1", "mock-a"), make_provider("p2", "mock-b")];
        app.provider_choices.insert("p1".into(), "mock-a".into());
        app.provider_choices.insert("p2".into(), "mock-b".into());

        let proj_strata = root.join("proj-strata");
        let proj_p1 = root.join("proj-p1");
        let proj_p2 = root.join("proj-p2");
        app.set_current_project_path(proj_strata.to_str().unwrap());
        app.local_session.messages.push(Message::user("strata 问题"));
        app.local_session.messages.push(Message::assistant("strata 回答"));
        app.save_local_session();

        let models = app.connected_models();
        assert_eq!(models.len(), 3);
        assert_eq!(app.active_model_key(), "strata::local");
        assert!(models.iter().any(|m| m.key == "provider:p1::mock-a"));
        assert!(models.iter().any(|m| m.key == "provider:p2::mock-b"));

        // Ctrl+Tab 切到提供方 p1：独立会话与新项目
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(app.backend, BackendKind::Provider("p1".into()));
        assert_eq!(app.active_model_key(), "provider:p1::mock-a");
        assert_eq!(app.local_session.backend, "provider:p1");
        assert_eq!(app.local_session.model, "mock-a");
        assert!(app.local_session.messages.is_empty());
        app.set_current_project_path(proj_p1.to_str().unwrap());
        app.local_session.messages.push(Message::user("p1 问题"));
        app.local_session.messages.push(Message::assistant("p1 回答"));
        app.save_local_session();

        // 再按 Alt+. 切到 p2
        app.handle_key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::ALT));
        assert_eq!(app.active_model_key(), "provider:p2::mock-b");
        app.set_current_project_path(proj_p2.to_str().unwrap());
        app.local_session.messages.push(Message::user("p2 问题"));
        app.local_session.messages.push(Message::assistant("p2 回答"));
        app.save_local_session();
        // 切换模型后 F3 历史只显示该模型的会话并高亮当前会话
        app.open_history_overlay();
        assert_eq!(app.history_entries.iter().filter(|e| !e.is_new).count(), 1);
        assert_eq!(app.history_entries[app.history_selected].key, app.local_session.id);
        assert!(app.history_entries[app.history_selected].current);
        assert!(app.history_entries[app.history_selected].detail.contains("mock-b"));
        app.overlay = None;

        // Alt+, 回到 p1：项目/会话/消息保持独立
        app.handle_key(KeyEvent::new(KeyCode::Char(','), KeyModifiers::ALT));
        assert_eq!(app.active_model_key(), "provider:p1::mock-a");
        assert_eq!(app.local_session.project_path, proj_p1.to_string_lossy());
        assert!(app.local_session.messages.iter().any(|m| m.content == "p1 回答"));
        assert!(!app.local_session.messages.iter().any(|m| m.content == "p2 回答"));

        // 切回 Strata：原项目/会话仍在
        app.switch_to_model(&app.connected_models()[0].clone());
        assert_eq!(app.backend, BackendKind::Strata);
        assert_eq!(app.local_session.project_path, proj_strata.to_string_lossy());
        assert!(app.local_session.messages.iter().any(|m| m.content == "strata 回答"));

        // 后台运行：Strata 生成中切到 p1，运行状态保留；后台完成事件写回 Strata 工作区
        app.local_generating = true;
        app.active_local_seq = 77;
        let old_sid = app.local_session.id.clone();
        let assistant = Message::assistant_pending("local");
        let assistant_id = assistant.id.clone();
        app.local_session.messages.push(assistant);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(app.active_model_key(), "provider:p1::mock-a");
        assert!(!app.local_generating);
        let strata_space = app.model_spaces.get("strata::local").expect("parked strata space");
        assert!(strata_space.runtime.local_generating);
        assert!(app.connected_models().iter().any(|m| m.key == "strata::local" && m.running));

        let outcome = ChatOutcome { content: "后台模型完成".into(), ..Default::default() };
        app.handle_local_done(77, old_sid.clone(), assistant_id.clone(), Ok(outcome));
        let strata_space = app.model_spaces.get("strata::local").unwrap();
        assert!(!strata_space.runtime.local_generating);
        let done = strata_space
            .local_session
            .as_ref()
            .unwrap()
            .messages
            .iter()
            .find(|m| m.id == assistant_id)
            .unwrap();
        assert_eq!(done.content, "后台模型完成");
        assert!(!app.connected_models().iter().any(|m| m.key == "strata::local" && m.running));

        // 切回 Strata 可见后台结果
        app.switch_to_model(&app.connected_models()[0].clone());
        assert!(app.local_session.messages.iter().any(|m| m.content == "后台模型完成"));

        // 重启后仍可按模型恢复项目和会话
        let p2 = app.connected_models().into_iter().find(|m| m.key == "provider:p2::mock-b").unwrap();
        app.switch_to_model(&p2);
        app.save_workspace_state();
        let paths = app.paths.clone();
        let config = app.config.clone();
        app.shutdown();
        let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
        let mut restored = App::new(paths, config, tx2);
        let p2_restored =
            restored.connected_models().into_iter().find(|m| m.key == "provider:p2::mock-b").unwrap();
        restored.switch_to_model(&p2_restored);
        assert_eq!(restored.active_model_key(), "provider:p2::mock-b");
        assert_eq!(restored.local_session.project_path, proj_p2.to_string_lossy());
        assert!(restored.local_session.messages.iter().any(|m| m.content == "p2 回答"));
        restored.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn single_shortcut_toggles_panels_and_alt4_opens_closes_terminal() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let press = |app: &mut App, code: KeyCode, mods: KeyModifiers| {
            app.handle_key(KeyEvent::new(code, mods));
        };
        // 新默认 F1..F12：F1 帮助 / F2 服务设置（整合原 F2–F6）/ F3 模型会话（当前模型全部项目会话）/
        // F4–F11 为空 / F12 系统设置。
        let panels = [
            (KeyCode::F(1), OverlayKind::Help),
            (KeyCode::F(2), OverlayKind::Services),
            (KeyCode::F(3), OverlayKind::Sessions),
            (KeyCode::F(12), OverlayKind::SystemSettings),
        ];
        for (code, expected) in panels {
            press(&mut app, code, KeyModifiers::NONE);
            assert_eq!(app.overlay, Some(expected), "open {expected:?}");
            press(&mut app, code, KeyModifiers::NONE);
            assert_eq!(app.overlay, None, "toggle close {expected:?}");
            press(&mut app, code, KeyModifiers::NONE);
            assert_eq!(app.overlay, Some(expected));
            press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            assert_eq!(app.overlay, None, "esc close {expected:?}");
        }
        for n in 4..=11 {
            press(&mut app, KeyCode::F(n), KeyModifiers::NONE);
            assert_eq!(app.overlay, None, "F{n} 默认为空");
        }
        // F3 打开的是当前模型全部项目会话模式（非当前项目过滤模式）
        press(&mut app, KeyCode::F(3), KeyModifiers::NONE);
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(app.history_all_projects, "F3 应显示当前模型全部项目会话");
        press(&mut app, KeyCode::F(3), KeyModifiers::NONE);
        assert_eq!(app.overlay, None);
        // 空绑定在弹层打开时也不落给弹层处理
        press(&mut app, KeyCode::F(1), KeyModifiers::NONE);
        assert_eq!(app.overlay, Some(OverlayKind::Help));
        press(&mut app, KeyCode::F(7), KeyModifiers::NONE);
        assert_eq!(app.overlay, Some(OverlayKind::Help));
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        // 面板间快捷键切换（F1 打开帮助，再按 F2 切换为服务设置，不滞留在旧面板）
        press(&mut app, KeyCode::F(1), KeyModifiers::NONE);
        assert_eq!(app.overlay, Some(OverlayKind::Help));
        press(&mut app, KeyCode::F(2), KeyModifiers::NONE);
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        press(&mut app, KeyCode::F(2), KeyModifiers::NONE);
        assert_eq!(app.overlay, None);

        // 输入框历史/命令/上传面板开关
        app.editor.history = vec!["/help".into(), "你好".into()];
        app.editor.clear();
        press(&mut app, KeyCode::Up, KeyModifiers::ALT);
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        press(&mut app, KeyCode::Up, KeyModifiers::ALT);
        assert_eq!(app.overlay, None);
        press(&mut app, KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        press(&mut app, KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(app.overlay, None);
        press(&mut app, KeyCode::Down, KeyModifiers::ALT);
        assert_eq!(app.overlay, Some(OverlayKind::RecentCommands));
        press(&mut app, KeyCode::Down, KeyModifiers::ALT);
        assert_eq!(app.overlay, None);
        press(&mut app, KeyCode::Down, KeyModifiers::SHIFT);
        assert_eq!(app.overlay, Some(OverlayKind::Commands));
        press(&mut app, KeyCode::Down, KeyModifiers::SHIFT);
        assert_eq!(app.overlay, None);
        press(&mut app, KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(app.overlay, Some(OverlayKind::UploadPicker));
        press(&mut app, KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(app.overlay, None);
        press(&mut app, KeyCode::Right, KeyModifiers::ALT);
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.overlay, Some(OverlayKind::AttachPath));
        press(&mut app, KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(app.overlay, None);
        assert_eq!(app.attach_path_kind, None);

        // Alt+4：第一次打开/展开系统命令行，第二次关闭/收起回到输入框，可反复切换
        assert_eq!(app.pane_focus, PaneFocus::Input);
        for _ in 0..2 {
            app.handle_editor_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::ALT));
            assert_eq!(app.pane_focus, PaneFocus::Terminal, "Alt+4 open");
            app.handle_editor_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::ALT));
            assert_eq!(app.pane_focus, PaneFocus::Input, "Alt+4 close");
        }
        // Alt+1/2/3 同样是开关
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Results);
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Input);
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Tools);
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
        assert_eq!(app.pane_focus, PaneFocus::Input);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn voice_shortcut_disabled_and_esc_cancel_restores_input() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        app.config.voice.enabled = false;
        app.handle_editor_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert!(!app.voice.recording);
        app.config.voice.enabled = true;
        app.editor.set_text("前缀 ");
        app.voice.recording = true;
        app.voice.join_prefix = "前缀 ".into();
        app.editor.set_text("前缀 临时识别");
        app.handle_editor_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.voice.recording);
        assert_eq!(app.editor.text, "前缀");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shift_up_opens_history_copy_and_shift_down_runs_commands() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        app.editor.history = vec!["first prompt".into(), "second\\nmulti line prompt".into()];

        // Shift+↑：历史输入完整内容列表；最新条目在最前，Enter 复制到输入框
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.editor.text, "second\\nmulti line prompt");

        // 选择较早条目
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.editor.text, "first prompt");

        // Shift+↓：弹出所有命令列表，Enter 执行选中命令（/sidebar 切换侧栏）
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(app.overlay, Some(OverlayKind::Commands));
        let before = app.show_sidebar;
        app.commands_selected = COMMANDS.iter().position(|c| c.name == "sidebar").unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.editor.text, "");
        assert_ne!(app.show_sidebar, before);

        // Esc 关闭历史/命令弹层
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn non_ascii_ime_input_works_with_modifiers_in_input_and_terminal() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        // IME 提交的非 ASCII 字符即使带 Ctrl/Alt/Shift 修饰也不能被当作快捷键丢弃
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('中'), KeyModifiers::ALT));
        assert_eq!(app.editor.text, "中");
        // 系统终端内的中文输入由 PTY 测试覆盖；此处确认主输入框不受影响
        assert_eq!(app.editor.text, "中");
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('好'), KeyModifiers::SHIFT));
        assert_eq!(app.editor.text, "中好");
        let _ = std::fs::remove_dir_all(&root);
    }
    #[tokio::test]
    async fn local_online_classification_for_backends_models_params_and_shortcuts() {
        use crate::openai::OpenAiModel;
        use crate::providers::ProviderSource;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let make_provider = |id: &str, kind: ProviderKind, base_url: &str, model: &str| ProviderState {
            config: ProviderConfig {
                id: id.into(),
                name: format!("提供方 {id}"),
                kind,
                base_url: base_url.into(),
                default_model: model.into(),
                models: vec![model.into()],
                api_key: if kind == ProviderKind::Online { "sk-test".into() } else { String::new() },
                ..Default::default()
            },
            source: ProviderSource::Configured,
            reachable: true,
            models: vec![OpenAiModel { id: model.into(), context_length: Some(8192) }],
            error: None,
            api_key_configured: true,
            latency_ms: None,
        };
        let local = make_provider("lp", ProviderKind::Local, "http://127.0.0.1:11434/v1", "local-model");
        let online = make_provider("op", ProviderKind::Online, "https://api.example.com/v1", "online-model");
        let deepseek =
            make_provider("deepseek", ProviderKind::Online, "https://api.deepseek.com/v1", "deepseek-chat");
        app.config.providers = vec![local.config.clone(), online.config.clone(), deepseek.config.clone()];
        app.providers = vec![local, online, deepseek];
        app.provider_choices.insert("lp".into(), "local-model".into());
        app.provider_choices.insert("op".into(), "online-model".into());
        app.provider_choices.insert("deepseek".into(), "deepseek-chat".into());
        app.strata_status.models = vec![
            crate::strata::StrataModelInfo { id: "local-strata".into(), ..Default::default() },
            crate::strata::StrataModelInfo { id: "local-other".into(), ..Default::default() },
        ];
        app.selected_local_model = Some("local-strata".into());
        app.local_model_override = true;
        app.dsh_catalog = Some(DshModelCatalog {
            default: DshModelSelection::default(),
            routable_providers: vec!["deepseek-account".into()],
            groups: vec![DshModelGroup {
                id: "deepseek-account".into(),
                name: "DeepSeek 账号".into(),
                models: vec![DshModel {
                    id: "deepseek-chat".into(),
                    name: "DeepSeek Chat".into(),
                    description: None,
                    efforts: vec!["low".into(), "high".into()],
                    default_effort: Some("high".into()),
                }],
            }],
            failures: Vec::new(),
        });
        app.dsh_selected_model = Some(DshModelSelection {
            provider: "deepseek-account".into(),
            model: "deepseek-chat".into(),
            reasoning_effort: Some("high".into()),
        });

        // F2：本地后端 -> 在线后端 -> 在线 DeepSeek 快捷连接；分类标题不可选、后端不重复
        app.open_backend_overlay();
        let entries = &app.backend_entries;
        let find_header =
            |needle: &str| entries.iter().position(|e| e.header && e.title.contains(needle)).unwrap();
        let local_hdr = find_header("本地后端");
        let online_hdr = find_header("在线后端");
        let quick_hdr = find_header("在线 DeepSeek");
        let strata_idx = entries
            .iter()
            .position(|e| !e.header && e.action == BackendAction::Switch && e.kind == BackendKind::Strata)
            .unwrap();
        let dsh_idx = entries
            .iter()
            .position(|e| !e.header && e.action == BackendAction::Switch && e.kind == BackendKind::Dsh)
            .unwrap();
        let local_provider_idx =
            entries.iter().position(|e| e.kind == BackendKind::Provider("lp".into())).unwrap();
        let online_provider_idx =
            entries.iter().position(|e| e.kind == BackendKind::Provider("op".into())).unwrap();
        let deepseek_provider_idx =
            entries.iter().position(|e| e.kind == BackendKind::Provider("deepseek".into())).unwrap();
        let api_idx = entries.iter().position(|e| e.action == BackendAction::DeepSeekApiKey).unwrap();
        assert!(local_hdr < strata_idx && strata_idx < local_provider_idx && local_provider_idx < online_hdr);
        assert!(
            online_hdr < dsh_idx
                && dsh_idx < online_provider_idx
                && online_provider_idx < deepseek_provider_idx
                && deepseek_provider_idx < quick_hdr
        );
        assert!(api_idx > quick_hdr);
        assert_eq!(entries.iter().filter(|e| e.kind == BackendKind::Provider("deepseek".into())).count(), 1);
        assert!(entries[api_idx].title.contains("更新 DeepSeek API Key"));
        let first_selectable = entries.iter().position(|e| !e.header).unwrap();
        app.backend_selected = first_selectable;
        app.handle_backends_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.backend_selected, first_selectable);
        app.handle_backends_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(!app.backend_entries[app.backend_selected].header);

        // F5：所有本地/在线模型按分类显示，可直接切换对应后端/模型/工作区
        app.open_model_picker();
        let entries = app.build_picker_entries();
        let pos_header =
            |needle: &str| entries.iter().position(|e| e.header && e.title.contains(needle)).unwrap();
        let strata_hdr = pos_header("本地模型 · Strata");
        let local_hdr = pos_header("本地模型 · 提供方 提供方 lp");
        let dsh_hdr = pos_header("在线模型 · DSH");
        let online_hdr = pos_header("在线模型 · 提供方 提供方 op");
        assert!(strata_hdr < local_hdr && local_hdr < dsh_hdr && dsh_hdr < online_hdr);
        assert!(entries.iter().any(|e| matches!(&e.selection, Some(PickerSelection::Provider { provider_id, model }) if provider_id == "lp" && model == "local-model")));
        assert!(entries.iter().any(|e| matches!(&e.selection, Some(PickerSelection::Dsh { selection }) if selection.provider == "deepseek-account" && selection.model == "deepseek-chat")));
        let pos = entries
            .iter()
            .position(|e| matches!(&e.selection, Some(PickerSelection::Provider { provider_id, model }) if provider_id == "lp" && model == "local-model"))
            .unwrap();
        app.open_model_picker();
        app.picker_selected = pos;
        app.apply_picker_selection();
        assert_eq!(app.backend, BackendKind::Provider("lp".into()));
        assert_eq!(app.active_model_key(), "provider:lp::local-model");
        let pos = app
            .build_picker_entries()
            .iter()
            .position(|e| matches!(&e.selection, Some(PickerSelection::Provider { provider_id, model }) if provider_id == "op" && model == "online-model"))
            .unwrap();
        app.open_model_picker();
        app.picker_selected = pos;
        app.apply_picker_selection();
        assert_eq!(app.backend, BackendKind::Provider("op".into()));
        assert_eq!(app.active_model_key(), "provider:op::online-model");
        let pos = app
            .build_picker_entries()
            .iter()
            .position(
                |e| matches!(&e.selection, Some(PickerSelection::Local { model }) if model == "local-strata"),
            )
            .unwrap();
        app.open_model_picker();
        app.picker_selected = pos;
        app.apply_picker_selection();
        assert_eq!(app.backend, BackendKind::Strata);
        assert_eq!(app.active_model_key(), "strata::local-strata");
        // DSH 思考档位在 F5 条目中可循环，且当前档位从所选模型读取
        app.open_model_picker();
        let pos = app
            .picker_entries
            .iter()
            .position(|e| matches!(&e.selection, Some(PickerSelection::Dsh { selection }) if selection.provider == "deepseek-account"))
            .unwrap();
        app.picker_selected = pos;
        app.picker_cycle_effort(1);
        assert!(matches!(
            app.picker_entries[pos].selection,
            Some(PickerSelection::Dsh { ref selection }) if selection.reasoning_effort.as_deref() == Some("low")
        ));
        app.overlay = None;

        // F7：参数顺序分类为 温度/top_p/最大输出/上下文预算/本地 Strata 专属/自动调参
        let mut params = app.config.params.clone();
        params.max_tokens = 1000;
        params.top_k = 4;
        params.context_budget = 8192;
        params.auto = false;
        app.config.params = params;
        app.adjust_param_row(2, 1, true);
        assert_eq!(app.config.params.max_tokens, 2024);
        app.adjust_param_row(3, 1, false);
        assert_eq!(app.config.params.context_budget, 9216);
        app.adjust_param_row(4, 1, false);
        assert_eq!(app.config.params.top_k, 5);
        app.adjust_param_row(5, 1, false);
        assert_eq!(app.config.params.reasoning_effort, "off");

        // 新 F1-F12 映射：F2 服务设置（整合原 F2–F6）/ F3 模型会话 / F4-F11 为空 / F12 系统设置
        app.overlay = None;
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert_eq!(app.overlay, None, "旧 F4 默认空（融入 F2）");
        app.handle_key(KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE));
        assert_eq!(app.overlay, None, "旧 F5 默认空（融入 F2）");
        app.handle_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE));
        assert_eq!(app.overlay, None, "旧 F6 默认空（融入 F2）");
        app.handle_key(KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::SystemSettings));
        app.handle_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::SystemSettings), "默认空的 F7 不应切换面板");
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::SystemSettings), "默认空的 F4 不应切换面板");
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(app.history_all_projects, "F3 打开当前模型全部项目会话");
        // 旧 DSH 面板 U 已移除（用量统一由 F3 打开；旧 DSH 面板仍可通过命令/自定义快捷键打开）
        app.overlay = Some(OverlayKind::Dsh);
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Dsh));
        let _ = std::fs::remove_dir_all(&root);
    }
    fn provider_state(id: &str, kind: ProviderKind, base_url: &str, models: &[&str]) -> ProviderState {
        ProviderState {
            config: ProviderConfig {
                id: id.into(),
                name: format!("提供方 {id}"),
                kind,
                base_url: base_url.into(),
                api_key: if kind == ProviderKind::Online { "sk-test".into() } else { String::new() },
                models: models.iter().map(|m| m.to_string()).collect(),
                default_model: models.first().copied().unwrap_or("").into(),
                enabled: true,
                ..Default::default()
            },
            source: ProviderSource::Configured,
            reachable: true,
            models: models
                .iter()
                .map(|m| OpenAiModel { id: (*m).into(), context_length: Some(8192) })
                .collect(),
            error: None,
            api_key_configured: true,
            latency_ms: Some(1),
        }
    }

    #[test]
    fn f2_history_shows_only_active_model_and_current_project() {
        let (mut app, root) = test_app();
        let proj_a = root.join("projA");
        let proj_b = root.join("projB");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        app.set_current_project_path(&proj_a.to_string_lossy());
        let active = app.active_model_id_for_history();
        let mut a = Session::new("strata", active.clone());
        a.title = "A 项目当前模型".into();
        a.project_path = proj_a.to_string_lossy().to_string();
        a.messages.push(Message::user("a"));
        app.store.save(&a).unwrap();
        let mut b = Session::new("strata", active.clone());
        b.title = "B 项目当前模型".into();
        b.project_path = proj_b.to_string_lossy().to_string();
        b.messages.push(Message::user("b"));
        app.store.save(&b).unwrap();
        let mut other = Session::new("strata", "other-model");
        other.title = "A 项目其他模型".into();
        other.project_path = proj_a.to_string_lossy().to_string();
        other.messages.push(Message::user("o"));
        app.store.save(&other).unwrap();
        app.refresh_local_sessions();
        app.rebuild_history_entries();
        assert!(app.history_entries[0].is_new);
        let visible: Vec<_> = app.history_entries.iter().filter(|e| !e.is_new).collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].title, "A 项目当前模型");
        assert!(visible.iter().all(|e| e.project_path == proj_a.to_string_lossy()));
        // 切换当前项目：仅显示该项目当前模型会话
        app.set_current_project_path(&proj_b.to_string_lossy());
        app.rebuild_history_entries();
        let visible: Vec<_> = app.history_entries.iter().filter(|e| !e.is_new).collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].title, "B 项目当前模型");
        // 切换当前模型：仅显示该模型在当前项目的会话
        app.apply_session_model(&BackendKind::Strata, "other-model");
        app.set_current_project_path(&proj_a.to_string_lossy());
        app.rebuild_history_entries();
        let visible: Vec<_> = app.history_entries.iter().filter(|e| !e.is_new).collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].title, "A 项目其他模型");
        assert!(visible[0].project_path == proj_a.to_string_lossy());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn f3_usage_and_balance_lists_all_active_and_inactive_models() {
        let (mut app, root) = test_app();
        app.strata_status.models = vec![
            crate::strata::StrataModelInfo { id: "strata-a".into(), ..Default::default() },
            crate::strata::StrataModelInfo { id: "strata-b".into(), ..Default::default() },
        ];
        app.selected_local_model = Some("strata-a".into());
        app.local_model_override = true;
        let p1 = provider_state("p1", ProviderKind::Online, "https://p1.example/v1", &["m1", "m2"]);
        let lp = provider_state("lp", ProviderKind::Local, "http://127.0.0.1:11434/v1", &["lm"]);
        app.config.providers = vec![p1.config.clone(), lp.config.clone()];
        app.providers = vec![p1, lp];
        app.provider_choices.insert("p1".into(), "m1".into());
        app.provider_choices.insert("lp".into(), "lm".into());
        app.backend = BackendKind::Provider("p1".into());
        app.local_session.backend = "provider:p1".into();
        app.local_session.model = "m1".into();
        app.dsh_catalog = Some(DshModelCatalog {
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
                    default_effort: None,
                }],
            }],
            failures: Vec::new(),
        });
        app.dsh_selected_model = Some(DshModelSelection {
            provider: "deepseek-account".into(),
            model: "deepseek-chat".into(),
            reasoning_effort: None,
        });
        // 为当前激活提供方模型保存一条带 token 统计的会话
        let mut s = Session::new("provider:p1", "m1");
        s.messages.push(Message::user("q"));
        let mut answer = Message::assistant("a");
        answer.stats = Some(MessageStats {
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            total_tokens: Some(15),
            ..Default::default()
        });
        s.messages.push(answer);
        app.store.save(&s).unwrap();
        app.open_usage_overlay();
        app.provider_balances.insert(
            "p1".to_string(),
            BalanceStatus::Ready(vec![crate::providers::ProviderBalance {
                currency: "CNY".into(),
                total: "12.50".into(),
                granted: None,
                topped_up: None,
                is_available: Some(true),
            }]),
        );
        assert_eq!(app.overlay, Some(OverlayKind::Usage));
        let keys: Vec<&str> = app.usage_models.iter().map(|m| m.key.as_str()).collect();
        assert!(keys.contains(&"strata::strata-a"));
        assert!(keys.contains(&"strata::strata-b"));
        assert!(keys.contains(&"provider:p1::m1"));
        assert!(keys.contains(&"provider:p1::m2"));
        assert!(keys.contains(&"provider:lp::lm"));
        assert!(keys.iter().any(|k| k.starts_with("dsh::")));
        let active = app.usage_models.iter().find(|m| m.key == "provider:p1::m1").unwrap();
        assert!(active.active && !active.local);
        assert!(app.usage_models[app.usage_selected].active, "默认选中激活模型");
        assert!(!app.usage_models.iter().find(|m| m.key == "provider:p1::m2").unwrap().active);
        assert!(app.usage_models.iter().find(|m| m.key == "provider:lp::lm").unwrap().local);
        let totals = app.model_usage_totals();
        let (tt, count) = app.usage_for_detected_model(active, &totals);
        assert_eq!(tt.total_tokens, 15);
        assert_eq!(count, 1);
        let inactive = app.usage_models.iter().find(|m| m.key == "provider:p1::m2").unwrap();
        let (t2, c2) = app.usage_for_detected_model(inactive, &totals);
        assert_eq!(t2.total_tokens, 0);
        assert_eq!(c2, 0);
        // 键盘可浏览全部模型，激活项标记保持
        app.handle_usage_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_ne!(app.usage_selected, 0);
        assert!(app.usage_models.iter().any(|m| m.active));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn f5_permissions_lists_all_models_and_applies_realtime() {
        let (mut app, root) = test_app();
        let p1 = provider_state("p1", ProviderKind::Online, "https://p1.example/v1", &["m1", "m2"]);
        let p2 = provider_state("p2", ProviderKind::Local, "http://127.0.0.1:9/v1", &["m3"]);
        app.config.providers = vec![p1.config.clone(), p2.config.clone()];
        app.providers = vec![p1, p2];
        app.provider_choices.insert("p1".into(), "m1".into());
        app.provider_choices.insert("p2".into(), "m3".into());
        app.backend = BackendKind::Provider("p1".into());
        app.local_session.backend = "provider:p1".into();
        app.local_session.model = "m1".into();
        app.open_permissions_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Permissions));
        assert!(app.permissions_focus_list);
        let active_key = "provider:p1::m1";
        let inactive_key = "provider:p1::m2";
        let active_idx = app.permission_models.iter().position(|m| m.key == active_key).unwrap();
        let inactive_idx = app.permission_models.iter().position(|m| m.key == inactive_key).unwrap();
        assert!(app.permission_models[active_idx].active);
        assert_eq!(app.permissions_model_selected, active_idx);
        assert!(app.permission_models.iter().any(|m| m.key == "provider:p2::m3"));
        assert!(app.permission_models.iter().any(|m| m.key.starts_with("strata::")));
        // 选择未激活模型，Tab 切到权限行，修改写入其独立权限
        app.handle_permissions_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(!app.permissions_focus_list);
        app.permissions_focus_list = true;
        app.permissions_model_selected = inactive_idx;
        app.handle_permissions_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(!app.permissions_focus_list);
        app.permissions_selected = 2;
        app.handle_permissions_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Right,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(!app.config.permissions_for_model(inactive_key).allow_write);
        assert!(app.current_permissions().allow_write, "未激活模型修改不影响激活模型");
        assert!(app.config.permissions.allow_write, "全局默认权限不变");
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert!(!saved.model_permissions.get(inactive_key).unwrap().allow_write);
        // 修改激活模型：立即实时生效并持久化
        app.permissions_focus_list = true;
        app.permissions_model_selected = active_idx;
        app.handle_permissions_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        app.permissions_selected = 3;
        app.handle_permissions_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Right,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(!app.current_permissions().allow_exec, "激活模型权限修改立即生效");
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert!(!saved.model_permissions.get(active_key).unwrap().allow_exec);
        // 切换到之前设置的未激活模型：其已保存权限立即生效
        app.provider_choices.insert("p1".into(), "m2".into());
        app.local_session.model = "m2".into();
        assert_eq!(app.active_model_key(), inactive_key);
        assert!(!app.current_permissions().allow_write);
        assert!(app.current_permissions().allow_exec);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn f6_console_lists_all_models_and_saves_per_model_settings_realtime() {
        let (mut app, root) = test_app();
        app.strata_status.models = vec![
            crate::strata::StrataModelInfo { id: "strata-a".into(), ..Default::default() },
            crate::strata::StrataModelInfo { id: "strata-b".into(), ..Default::default() },
        ];
        app.selected_local_model = Some("strata-a".into());
        app.local_model_override = true;
        let p1 = provider_state("p1", ProviderKind::Online, "https://p1.example/v1", &["m1", "m2"]);
        app.config.providers = vec![p1.config.clone()];
        app.providers = vec![p1];
        app.provider_choices.insert("p1".into(), "m1".into());
        app.backend = BackendKind::Provider("p1".into());
        app.local_session.backend = "provider:p1".into();
        app.local_session.model = "m1".into();
        app.config.params.temperature = 0.7;
        app.config.params.max_tokens = 2048;
        app.open_console_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Console));
        assert!(app.console_focus_list);
        assert!(app.console_models.iter().any(|m| m.key == "strata::strata-a"));
        assert!(app.console_models.iter().any(|m| m.key == "strata::strata-b"));
        let active_idx = app.console_models.iter().position(|m| m.key == "provider:p1::m1").unwrap();
        let inactive_idx = app.console_models.iter().position(|m| m.key == "provider:p1::m2").unwrap();
        assert!(app.console_models[active_idx].active);
        assert_eq!(app.console_selected, active_idx);
        // 未激活模型：预设独立参数并保存到默认配置
        app.console_selected = inactive_idx;
        app.handle_console_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(!app.console_focus_list);
        app.console_setting_selected = 0;
        app.adjust_console_setting(1, false);
        let inactive_key = "provider:p1::m2";
        assert!((app.config.model_params.get(inactive_key).unwrap().temperature - 0.8).abs() < 1e-4);
        assert!((app.request_params_generic().temperature.unwrap() - 0.7).abs() < 1e-4);
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert!((saved.model_params.get(inactive_key).unwrap().temperature - 0.8).abs() < 1e-4);
        // 激活模型：调整 max_tokens 后立即用于请求参数
        app.console_focus_list = true;
        app.console_selected = active_idx;
        app.handle_console_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        app.console_setting_selected = 2;
        app.adjust_console_setting(1, true);
        assert_eq!(app.active_model_params().max_tokens, 3072);
        assert_eq!(app.request_params_generic().max_tokens, Some(3072));
        let active_key = "provider:p1::m1";
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert_eq!(saved.model_params.get(active_key).unwrap().max_tokens, 3072);
        // 激活未激活模型：之前保存的独立温度立即生效
        app.provider_choices.insert("p1".into(), "m2".into());
        app.local_session.model = "m2".into();
        assert_eq!(app.active_model_key(), inactive_key);
        assert!((app.request_params_generic().temperature.unwrap() - 0.8).abs() < 1e-4);
        // 恢复全局默认：移除覆盖后继承全局参数
        assert!(app.remove_model_params_override(inactive_key));
        app.persist_config();
        app.config.params.temperature = 0.5;
        assert!((app.request_params_generic().temperature.unwrap() - 0.5).abs() < 1e-4);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn f12_system_settings_persists_all_options_and_shortcut_dedupe() {
        use crate::mcp::McpStatus;
        let (mut app, root) = test_app();
        assert_eq!(app.config.ui.shortcuts.f1, "help");
        assert_eq!(app.config.ui.shortcuts.f2, "service_settings");
        assert_eq!(app.config.ui.shortcuts.f3, "model_sessions");
        for idx in 3..11 {
            assert!(app.config.ui.shortcuts.key_action(idx).is_empty(), "F{} 默认为空", idx + 1);
        }
        assert_eq!(app.config.ui.shortcuts.f12, "system_settings");
        app.config.mcp_servers.push(McpServerConfig {
            name: "demo-plugin".into(),
            enabled: true,
            transport: "stdio".into(),
            command: "echo".into(),
            ..Default::default()
        });
        app.refresh_mcp_servers();
        app.open_system_settings_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::SystemSettings));
        assert_eq!(app.settings_row_count(), 3 + 1 + 12);
        // 系统语言
        app.settings_selected = 0;
        app.adjust_system_setting(1);
        assert_eq!(app.config.ui.language, "en-US");
        assert!(app.is_english());
        // 主题配色
        let before_theme = app.theme;
        app.settings_selected = 1;
        app.adjust_system_setting(1);
        assert_ne!(app.theme, before_theme);
        // 截断信息滚动开关
        app.settings_selected = 2;
        app.adjust_system_setting(1);
        assert!(!app.config.ui.marquee_enabled);
        // 插件（MCP）启停
        app.settings_selected = 3;
        app.adjust_system_setting(1);
        assert!(!app.config.mcp_servers[0].enabled);
        assert_eq!(app.mcp_servers[0].status, McpStatus::Disabled);
        // 快捷键修改与去重：空 F4 -> 下一个动作 help，自动清除旧 F1 绑定
        let shortcut_start = app.settings_shortcut_start();
        app.settings_selected = shortcut_start + 3;
        app.adjust_system_setting(1);
        assert_eq!(app.config.ui.shortcuts.f4, "help");
        assert!(app.config.ui.shortcuts.f1.is_empty(), "重复动作应自动从旧按键清除");
        let mut seen = std::collections::HashSet::new();
        for idx in 0..12 {
            let action = app.config.ui.shortcuts.key_action(idx);
            if !action.is_empty() {
                assert!(seen.insert(action.to_string()), "快捷键动作不得重复：{action}");
            }
        }
        // 空按键 F7 绑定动作（空 -> help，但 help 已被 F4 占用则自动清除旧 F4）
        app.settings_selected = shortcut_start + 6;
        app.adjust_system_setting(1);
        assert_eq!(app.config.ui.shortcuts.f7, "help");
        assert!(app.config.ui.shortcuts.f4.is_empty());
        assert!(app.config.ui.shortcuts.f1.is_empty());
        app.persist_config();
        let path = app.paths.config_file();
        assert!(path.exists(), "配置应保存到默认配置目录：{}", path.display());
        let saved = Config::load(&path).unwrap();
        assert_eq!(saved.ui.language, "en-US");
        assert_eq!(saved.ui.theme, app.theme.config_name());
        assert!(!saved.ui.marquee_enabled);
        assert!(!saved.mcp_servers[0].enabled);
        assert_eq!(saved.ui.shortcuts.f3, "model_sessions");
        assert_eq!(saved.ui.shortcuts.f4, "");
        assert!(saved.ui.shortcuts.f1.is_empty());
        assert_eq!(saved.ui.shortcuts.f7, "help");
        // 快捷键修改后即时按新映射生效：F7 -> 帮助，F2 -> 服务设置
        app.overlay = None;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::F(7),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.overlay, Some(OverlayKind::Help));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::F(2),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[tokio::test]
    async fn f3_usage_snapshot_stays_stable_until_explicit_refresh() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        app.local_session.messages.push(Message::user("q"));
        let mut answer = Message::assistant("a");
        answer.stats = Some(MessageStats {
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            total_tokens: Some(15),
            ..Default::default()
        });
        app.local_session.messages.push(answer);
        app.open_usage_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Usage));
        let active_key = app.active_model_key();
        let model = app.usage_models.iter().find(|m| m.key == active_key).unwrap().clone();
        let (tt, _) = app.usage_for_detected_model(&model, &app.usage_totals_snapshot);
        assert_eq!(tt.total_tokens, 15);
        // 模拟本地模型继续流式输出/新增用量：面板快照不得自动变化
        let mut extra = Message::assistant("more");
        extra.stats = Some(MessageStats {
            prompt_tokens: Some(20),
            completion_tokens: Some(10),
            total_tokens: Some(30),
            ..Default::default()
        });
        app.local_session.messages.push(extra);
        let (tt, _) = app.usage_for_detected_model(&model, &app.usage_totals_snapshot);
        assert_eq!(tt.total_tokens, 15, "F3 打开期间数字必须保持冻结快照");
        assert_eq!(
            app.usage_balance_snapshot.get(&active_key).map(String::as_str),
            Some("本地 · 无在线余额")
        );
        // 按 R 才重新采集快照并更新数值
        app.handle_usage_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        let (tt, _) = app.usage_for_detected_model(&model, &app.usage_totals_snapshot);
        assert_eq!(tt.total_tokens, 45);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[tokio::test]
    async fn f4_local_services_list_config_and_start_stop_restart() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!("rmat-local-services-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        let model_dir = root.join("models");
        std::fs::create_dir_all(&model_dir).unwrap();
        app.config.providers.push(ProviderConfig {
            id: "customlocal".into(),
            name: "Custom Local".into(),
            kind: ProviderKind::Local,
            base_url: "http://127.0.0.1:19999/v1".into(),
            models: vec!["m1".into()],
            default_model: "m1".into(),
            enabled: true,
            start_command: "sleep 30".into(),
            stop_command: String::new(),
            restart_command: String::new(),
            model_dir: model_dir.to_string_lossy().to_string(),
            ..Default::default()
        });
        app.refresh_local_services();
        for expected in ["strata", "ollama", "lmstudio", "vllm", "llamacpp", "customlocal"] {
            assert!(
                app.local_services.iter().any(|s| s.id == expected),
                "missing local service {expected}: {:?}",
                app.local_services.iter().map(|s| s.id.clone()).collect::<Vec<_>>()
            );
        }
        let custom_idx = app.local_services.iter().position(|s| s.id == "customlocal").unwrap();
        assert!(app.local_services[custom_idx].configured);
        assert_eq!(app.local_services[custom_idx].start_command, "sleep 30");
        // F4 打开：默认聚焦本地服务列表，Tab 在服务/模型之间切换
        app.open_model_picker();
        assert_eq!(app.overlay, Some(OverlayKind::Models));
        assert!(app.picker_focus_services);
        app.local_service_selected = custom_idx;
        app.handle_models_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(!app.picker_focus_services);
        app.handle_models_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(app.picker_focus_services);
        // 编辑本地服务配置并保存到默认 config.toml
        app.local_service_selected = custom_idx;
        app.open_local_service_editor();
        assert_eq!(app.overlay, Some(OverlayKind::LocalServiceConfig));
        {
            let form = app.local_service_editor.as_mut().unwrap();
            assert_eq!(form.fields.len(), 8);
            form.fields[1].editor.set_text("http://127.0.0.1:19998/v1".to_string());
            form.fields[2].editor.set_text("m2, m3".to_string());
            form.fields[3].editor.set_text("sleep 45".to_string());
        }
        app.save_local_service_editor();
        assert_eq!(app.overlay, Some(OverlayKind::Models));
        let saved = Config::load(&app.paths.config_file()).unwrap();
        let saved_local = saved.providers.iter().find(|p| p.id == "customlocal").unwrap();
        assert_eq!(saved_local.base_url, "http://127.0.0.1:19998/v1");
        assert_eq!(saved_local.models, vec!["m2", "m3"]);
        assert_eq!(saved_local.default_model, "m2");
        assert_eq!(saved_local.start_command, "sleep 45");
        assert_eq!(saved_local.model_dir, model_dir.to_string_lossy());
        // 系统预置 Ollama 编辑后写入 config
        app.refresh_local_services();
        let ollama_idx = app.local_services.iter().position(|s| s.id == "ollama").unwrap();
        app.local_service_selected = ollama_idx;
        app.open_local_service_editor();
        app.save_local_service_editor();
        assert!(app.config.providers.iter().any(|p| p.id == "ollama" && p.kind == ProviderKind::Local));
        // 启动 → 记录 PID；停止 → 清理 PID；重启 → 重新启动
        let custom_idx = app.local_services.iter().position(|s| s.id == "customlocal").unwrap();
        app.local_service_selected = custom_idx;
        app.open_local_service_action(LocalServiceAction::Start);
        let event = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("start event");
        app.handle_event(event);
        let pid = *app.local_service_pids.get("customlocal").expect("started pid");
        assert!(pid > 0);
        assert!(app.local_service_op_msg.as_ref().is_some_and(|(_, err)| !*err));
        app.open_local_service_action(LocalServiceAction::Stop);
        let event = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("stop event");
        app.handle_event(event);
        assert!(!app.local_service_pids.contains_key("customlocal"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        let alive = std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(!alive, "停止后进程应已退出");
        app.open_local_service_action(LocalServiceAction::Start);
        let event = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("restart start event");
        app.handle_event(event);
        let pid1 = *app.local_service_pids.get("customlocal").unwrap();
        app.open_local_service_action(LocalServiceAction::Restart);
        let event = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("restart event");
        app.handle_event(event);
        let pid2 = *app.local_service_pids.get("customlocal").unwrap();
        assert_ne!(pid1, pid2);
        // 清理测试启动的进程
        app.open_local_service_action(LocalServiceAction::Stop);
        let event = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("cleanup stop event");
        app.handle_event(event);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn f6_monitors_disk_local_models_and_changes_local_model() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!("rmat-disk-models-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let model_dir = root.join("models");
        std::fs::create_dir_all(model_dir.join("sub")).unwrap();
        std::fs::write(model_dir.join("foo.gguf"), b"fake gguf data").unwrap();
        std::fs::write(model_dir.join("sub").join("bar.safetensors"), b"fake safetensors").unwrap();
        std::fs::write(model_dir.join("empty.gguf"), b"").unwrap();
        std::fs::write(model_dir.join("note.txt"), b"not a model").unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        let cfg = ProviderConfig {
            id: "loc1".into(),
            name: "Local One".into(),
            kind: ProviderKind::Local,
            base_url: "http://127.0.0.1:19997/v1".into(),
            models: vec!["m1".into()],
            default_model: "m1".into(),
            enabled: true,
            model_dir: model_dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        app.config.providers = vec![cfg.clone()];
        app.providers = vec![ProviderState {
            config: cfg,
            source: crate::providers::ProviderSource::Configured,
            reachable: true,
            models: vec![OpenAiModel { id: "m1".into(), context_length: Some(4096) }],
            error: None,
            api_key_configured: false,
            latency_ms: Some(1),
        }];
        app.provider_choices.insert("loc1".into(), "m1".into());
        app.backend = BackendKind::Provider("loc1".into());
        app.local_session.backend = "provider:loc1".into();
        app.local_session.model = "m1".into();
        app.open_console_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Console));
        let scanned = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalDiskModelsScanned { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("scan event");
        app.handle_event(scanned);
        let names: Vec<&str> = app.local_disk_models.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"foo"), "disk models: {:?}", names);
        assert!(names.contains(&"sub/bar"), "disk models: {:?}", names);
        assert!(!names.contains(&"empty"));
        assert!(!names.iter().any(|n| n.contains("note")));
        let foo = app.local_disk_models.iter().find(|d| d.name == "foo").unwrap();
        assert_eq!(foo.format, "GGUF");
        assert_eq!(foo.size_bytes, 14);
        assert!(foo.available);
        // 候选包含硬盘模型 + 本地服务模型
        app.rebuild_local_model_candidates();
        let cand_names: Vec<&str> = app.local_model_candidates.iter().map(|c| c.name.as_str()).collect();
        assert!(cand_names.contains(&"foo"));
        assert!(cand_names.contains(&"m1"));
        // F6 控制台选中本地模型后按 M 打开更换模型选择器
        app.console_models = app.detected_models();
        let active_idx = app
            .console_models
            .iter()
            .position(|m| m.key == "provider:loc1::m1")
            .expect("active local model in console");
        app.console_selected = active_idx;
        app.handle_console_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::LocalModelPicker));
        let target = app.local_model_picker_target.clone().unwrap();
        assert_eq!(target.key, "provider:loc1::m1");
        let foo_idx = app.local_model_candidates.iter().position(|c| c.name == "foo").expect("foo candidate");
        app.local_model_picker_selected = foo_idx;
        app.handle_local_model_picker_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Console));
        assert_eq!(app.provider_choices.get("loc1").map(String::as_str), Some("foo"));
        assert_eq!(app.active_model_key(), "provider:loc1::foo");
        assert_eq!(app.local_session.model, "foo");
        let saved = Config::load(&app.paths.config_file()).unwrap();
        let saved_local = saved.providers.iter().find(|p| p.id == "loc1").unwrap();
        assert_eq!(saved_local.default_model, "foo");
        assert!(saved_local.models.contains(&"foo".to_string()));
        // 实时监测：控制台打开期间新增硬盘模型文件 → 重新扫描可发现
        std::fs::write(model_dir.join("later.gguf"), b"new model").unwrap();
        for _ in 0..3 {
            if app.local_disk_models.iter().any(|d| d.name == "later") {
                break;
            }
            app.spawn_local_disk_scan();
            let scanned = tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let ev = rx.recv().await.expect("event");
                    if matches!(ev, AppEvent::LocalDiskModelsScanned { .. }) {
                        return ev;
                    }
                }
            })
            .await
            .expect("rescan event");
            app.handle_event(scanned);
        }

        // 也为本地 Strata 模型更换磁盘模型
        app.console_models = app.detected_models();
        let strata_idx = app
            .console_models
            .iter()
            .position(|m| m.backend == BackendKind::Strata)
            .expect("strata local model in console");
        app.console_selected = strata_idx;
        app.console_focus_list = true;
        app.open_local_model_picker();
        let later_idx =
            app.local_model_candidates.iter().position(|c| c.name == "later").expect("later candidate");
        app.local_model_picker_selected = later_idx;
        app.handle_local_model_picker_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.config.strata.model, "later");
        assert_eq!(app.selected_local_model.as_deref(), Some("later"));
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert_eq!(saved.strata.model, "later");
        assert!(app.local_disk_models.iter().any(|d| d.name == "later"));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[tokio::test]
    async fn f2_service_settings_local_and_online_flows_settings_and_details() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!("rmat-f2-services-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        let model_dir = root.join("models");
        std::fs::create_dir_all(&model_dir).unwrap();
        std::fs::write(model_dir.join("foo.gguf"), b"fake-gguf-content").unwrap();
        let local_cfg = ProviderConfig {
            id: "loc1".into(),
            name: "Local One".into(),
            kind: ProviderKind::Local,
            base_url: "http://127.0.0.1:19991/v1".into(),
            models: vec!["m1".into(), "m2".into()],
            default_model: "m1".into(),
            enabled: true,
            start_command: "sleep 30".into(),
            stop_command: String::new(),
            restart_command: String::new(),
            model_dir: model_dir.to_string_lossy().to_string(),
            download_command: "true {model}".into(),
            ..Default::default()
        };
        let online_cfg = ProviderConfig {
            id: "onp".into(),
            name: "Online One".into(),
            kind: ProviderKind::Online,
            base_url: "http://127.0.0.1:19992/v1".into(),
            api_key: "sk-old".into(),
            models: vec!["online-m1".into(), "online-m2".into()],
            default_model: "online-m1".into(),
            enabled: true,
            ..Default::default()
        };
        app.config.providers = vec![local_cfg.clone(), online_cfg.clone()];
        app.providers = vec![
            ProviderState {
                config: local_cfg,
                source: ProviderSource::Configured,
                reachable: true,
                models: vec![
                    OpenAiModel { id: "m1".into(), context_length: Some(8192) },
                    OpenAiModel { id: "m2".into(), context_length: Some(8192) },
                ],
                error: None,
                api_key_configured: false,
                latency_ms: Some(2),
            },
            ProviderState {
                config: online_cfg,
                source: ProviderSource::Configured,
                reachable: true,
                models: vec![
                    OpenAiModel { id: "online-m1".into(), context_length: Some(32768) },
                    OpenAiModel { id: "online-m2".into(), context_length: Some(32768) },
                ],
                error: None,
                api_key_configured: true,
                latency_ms: Some(5),
            },
        ];
        app.provider_choices.insert("loc1".into(), "m1".into());
        app.provider_choices.insert("onp".into(), "online-m1".into());
        app.backend = BackendKind::Provider("loc1".into());
        app.local_session.backend = "provider:loc1".into();
        app.local_session.model = "m1".into();
        app.local_session.messages.push(Message::user("hi"));
        let mut answer = Message::assistant("hello");
        answer.stats = Some(MessageStats {
            prompt_tokens: Some(40),
            completion_tokens: Some(20),
            total_tokens: Some(60),
            cache_read_tokens: Some(7),
            cache_write_tokens: Some(3),
            ..Default::default()
        });
        app.local_session.messages.push(answer);
        app.local_disk_models = vec![LocalDiskModel {
            name: "m1".into(),
            format: "GGUF".into(),
            source: "模型目录".into(),
            path: model_dir.join("m1.gguf").to_string_lossy().to_string(),
            size_bytes: 1024,
            available: true,
        }];
        // F2 打开 → 服务设置本地列表，Tab 切换在线，高亮已配置运行中的服务
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        assert_eq!(app.services_tab, ServicesTab::Local);
        assert_eq!(app.services_level, ServicesLevel::List);
        let local_idx = app.local_services.iter().position(|s| s.id == "loc1").unwrap();
        let loc = &app.local_services[local_idx];
        assert!(loc.configured && loc.running);
        app.services_selected = local_idx;
        // Tab 切换到在线服务列表
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.services_tab, ServicesTab::Online);
        let online_entries = app.online_service_entries();
        assert!(online_entries.iter().any(|e| e.id == "dsh"));
        let onp_idx = online_entries.iter().position(|e| e.id == "onp").unwrap();
        assert!(online_entries[onp_idx].configured && online_entries[onp_idx].running);
        assert!(app.services_online_list_len() >= online_entries.len() + 2);
        // Tab 回本地，Enter 打开本地服务设置
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.services_tab, ServicesTab::Local);
        app.services_selected = local_idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Service);
        assert_eq!(app.services_service, Some(ServiceTarget::Local("loc1".into())));
        let rows = app.service_panel_rows(&ServiceTarget::Local("loc1".into()));
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        for expected in [
            "Base URL",
            "启动命令",
            "停止命令",
            "重启命令",
            "下载命令",
            "启动服务",
            "停止服务",
            "重启服务",
            "查找并下载模型（在线）",
        ] {
            assert!(
                labels.iter().any(|l| l.contains(expected)),
                "missing service row {expected}: {labels:?}"
            );
        }
        assert!(labels.iter().any(|l| l == &"m1"), "自动发现模型列表应包含 m1: {labels:?}");
        assert!(labels.iter().any(|l| l == &"m2"), "自动发现模型列表应包含 m2: {labels:?}");
        let info = app.service_info_lines(&ServiceTarget::Local("loc1".into())).join(" ");
        assert!(info.contains("http://127.0.0.1:19991/v1"));
        assert!(info.contains("运行中"));
        assert!(info.contains("m1"));
        // 服务配置编辑 → Esc 返回服务设置面板
        let config_row = rows.iter().position(|r| matches!(r.action, ServiceRowAction::LocalConfig)).unwrap();
        app.services_service_selected = config_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::LocalServiceConfig));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        assert_eq!(app.services_level, ServicesLevel::Service);
        // 查找并下载模型面板 → Esc 返回服务
        let dl_row = app
            .service_panel_rows(&ServiceTarget::Local("loc1".into()))
            .iter()
            .position(|r| matches!(r.action, ServiceRowAction::LocalDownload))
            .unwrap();
        app.services_service_selected = dl_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::ServiceModelSearch));
        assert!(app.service_search.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        // 下载命令执行（使用配置的模板 true {model}）
        app.open_service_model_download("loc1", "foo");
        let ev = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceDownloadDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("download event");
        app.handle_event(ev);
        assert!(
            app.local_service_op_msg.as_ref().is_some_and(|(m, _)| m.contains("下载模型 foo")),
            "download msg: {:?}",
            app.local_service_op_msg
        );
        // 选择模型 m1 → 模型设置/详情
        let model_row = app
            .service_panel_rows(&ServiceTarget::Local("loc1".into()))
            .iter()
            .position(|r| matches!(&r.action, ServiceRowAction::OpenModel(m) if m.model_id == "m1"))
            .unwrap();
        app.services_service_selected = model_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Model);
        assert!(app.services_model.is_some());
        let model_rows = app.model_panel_rows(app.services_model.as_ref().unwrap());
        let mlabels: Vec<&str> = model_rows.iter().map(|r| r.label.as_str()).collect();
        for expected in [
            "切换 / 激活模型",
            "启动本地服务",
            "温度 temperature",
            "读取 / 权限预设",
            "审批方式",
            "写入 / 编辑文件权限",
            "命令执行权限",
            "网络访问权限",
            "其他工具调用权限",
            "工作区范围",
            "历史会话 / 项目",
            "更换模型",
        ] {
            assert!(
                mlabels.iter().any(|l| l.contains(expected)),
                "missing model row {expected}: {mlabels:?}"
            );
        }
        let minfo = app.model_info_lines(app.services_model.as_ref().unwrap()).join(" ");
        for expected in [
            "总计 60",
            "输入 40",
            "输出 20",
            "缓存读 7",
            "缓存写 3",
            "参与会话 1",
            "推理强度",
            "当前权限",
            "工作区范围",
            "模型路径",
            "m1.gguf",
        ] {
            assert!(minfo.contains(expected), "missing model detail {expected}: {minfo}");
        }
        // 调整参数：温度 +0.1
        let temp_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::Param(0)))
            .unwrap();
        app.services_model_selected = temp_row;
        let key = app.services_model.as_ref().unwrap().key.clone();
        let before_temp = app.model_params_for_key(&key).temperature;
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        let after_temp = app.model_params_for_key(&key).temperature;
        assert!((after_temp - (before_temp + 0.1)).abs() < 1e-4, "temperature {before_temp} -> {after_temp}");
        // 调整权限：审批方式、写入、工作区编辑并持久化
        let approval_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::Permission(1)))
            .unwrap();
        app.services_model_selected = approval_row;
        let before_approval = app.config.permissions_for_model(&key).approval.clone();
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        let after_approval = app.config.permissions_for_model(&key).approval.clone();
        assert_ne!(before_approval, after_approval);
        let write_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::Permission(2)))
            .unwrap();
        app.services_model_selected = write_row;
        let before_write = app.config.permissions_for_model(&key).allow_write;
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_ne!(before_write, app.config.permissions_for_model(&key).allow_write);
        let ws_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::Permission(6)))
            .unwrap();
        app.services_model_selected = ws_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.permissions_editor.is_some());
        if let Some(ed) = app.permissions_editor.as_mut() {
            ed.set_text(model_dir.to_string_lossy().to_string());
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.permissions_editor.is_none());
        assert_eq!(app.config.permissions_for_model(&key).workspace, model_dir.to_string_lossy());
        let saved = Config::load(&app.paths.config_file()).unwrap();
        let saved_perms = saved.permissions_for_model(&key);
        assert_eq!(saved_perms.approval, after_approval);
        assert_eq!(saved_perms.workspace, model_dir.to_string_lossy());
        assert!(
            (saved.model_params.get(&key).map(|p| p.temperature).unwrap_or(0.0) - after_temp).abs() < 1e-4
        );
        // 更换模型选择器 → Esc 返回模型设置
        let change_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::ChangeModel))
            .unwrap();
        app.services_model_selected = change_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::LocalModelPicker));
        let m2_idx = app.local_model_candidates.iter().position(|c| c.name == "m2").expect("m2 candidate");
        app.local_model_picker_selected = m2_idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        assert_eq!(app.services_level, ServicesLevel::Model);
        assert_eq!(app.services_model.as_ref().map(|m| m.model_id.as_str()), Some("m2"));
        assert_eq!(app.provider_choices.get("loc1").map(String::as_str), Some("m2"));
        assert!(
            app.active_model_key().starts_with("provider:loc1::")
                || app.backend != BackendKind::Provider("loc1".into())
        );
        // 返回服务 → 列表 → 在线服务设置
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Service);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::List);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.services_tab, ServicesTab::Online);
        let entries = app.online_service_entries();
        let onp_idx = entries.iter().position(|e| e.id == "onp").unwrap();
        app.services_selected = onp_idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Service);
        assert_eq!(app.services_service, Some(ServiceTarget::OnlineProvider("onp".into())));
        let online_rows = app.service_panel_rows(&ServiceTarget::OnlineProvider("onp".into()));
        let olabels: Vec<&str> = online_rows.iter().map(|r| r.label.as_str()).collect();
        for expected in [
            "服务地址 Base URL",
            "API Key",
            "API Key 环境变量",
            "模型列表",
            "默认模型",
            "余额查询地址",
            "网页登录",
            "测试连接",
        ] {
            assert!(
                olabels.iter().any(|l| l.contains(expected)),
                "missing online row {expected}: {olabels:?}"
            );
        }
        assert!(olabels.iter().any(|l| l == &"online-m1"));
        let oinfo = app.service_info_lines(&ServiceTarget::OnlineProvider("onp".into())).join(" ");
        assert!(oinfo.contains("http://127.0.0.1:19992/v1"));
        assert!(oinfo.contains("API Key"), "info: {oinfo}");
        assert!(!oinfo.contains("sk-old"), "API Key 在详情中应脱敏: {oinfo}");
        // 在线服务连接配置编辑保存
        let cfg_row = online_rows
            .iter()
            .position(|r| matches!(r.action, ServiceRowAction::OnlineProviderConfig))
            .unwrap();
        app.services_service_selected = cfg_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::OnlineProviderConfig));
        {
            let form = app.online_provider_editor.as_mut().unwrap();
            assert_eq!(form.fields.len(), 7);
            form.fields[1].editor.set_text("http://127.0.0.1:19993/v1".to_string());
            form.fields[2].editor.set_text("sk-new".to_string());
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        assert_eq!(app.services_level, ServicesLevel::Service);
        let saved_cfg = &app.config.providers.iter().find(|p| p.id == "onp").unwrap();
        assert_eq!(saved_cfg.base_url, "http://127.0.0.1:19993/v1");
        assert_eq!(saved_cfg.api_key, "sk-new");
        // 在线模型列表 → 模型设置 → 激活模型
        let online_model_row = app
            .service_panel_rows(&ServiceTarget::OnlineProvider("onp".into()))
            .iter()
            .position(|r| matches!(&r.action, ServiceRowAction::OpenModel(m) if m.model_id == "online-m1"))
            .unwrap();
        app.services_service_selected = online_model_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Model);
        assert!(app.services_model.as_ref().is_some_and(|m| m.model_id == "online-m1"));
        let activate_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::Activate))
            .unwrap();
        app.services_model_selected = activate_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.active_model_key(), "provider:onp::online-m1");
        assert_eq!(app.backend, BackendKind::Provider("onp".into()));
        // DSH 在线服务连接设置项与登录弹层返回
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::List);
        app.services_selected = 0;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_service, Some(ServiceTarget::Dsh));
        let dsh_rows = app.service_panel_rows(&ServiceTarget::Dsh);
        let dlabels: Vec<&str> = dsh_rows.iter().map(|r| r.label.as_str()).collect();
        for expected in
            ["服务地址", "用户名", "密码", "API 令牌", "网页登录", "本机 DSH 一键连接", "连接 / 重连服务"]
        {
            assert!(dlabels.iter().any(|l| l.contains(expected)), "missing DSH row {expected}: {dlabels:?}");
        }
        let login_row =
            dsh_rows.iter().position(|r| matches!(r.action, ServiceRowAction::DshEditLogin)).unwrap();
        app.services_service_selected = login_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Login));
        assert_eq!(app.services_pending_return, Some(ServicesPendingReturn::Service(ServiceTarget::Dsh)));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Services));
        assert_eq!(app.services_level, ServicesLevel::Service);
        assert_eq!(app.services_service, Some(ServiceTarget::Dsh));
        // 本机硬盘本地模型监测入口
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.services_tab, ServicesTab::Local);
        let disk_idx = app.local_services.len();
        app.services_selected = disk_idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_service, Some(ServiceTarget::LocalDisk));
        let disk_rows = app.service_panel_rows(&ServiceTarget::LocalDisk);
        assert!(disk_rows.iter().any(|r| matches!(r.action, ServiceRowAction::DiskRescan)));
        assert!(disk_rows.iter().any(|r| r.label.contains("m1")));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn f2_shortcut_migration_and_sidebar_label() {
        let mut shortcuts = crate::config::SystemShortcutsConfig {
            version: 0,
            f1: "help".into(),
            f2: "history".into(),
            f3: "usage".into(),
            f4: "models".into(),
            f5: "permissions".into(),
            f6: "console".into(),
            f7: String::new(),
            f8: String::new(),
            f9: String::new(),
            f10: String::new(),
            f11: String::new(),
            f12: "system_settings".into(),
        };
        shortcuts.normalize();
        assert_eq!(shortcuts.f2, "service_settings");
        assert_eq!(shortcuts.f3, "model_sessions");
        assert!(shortcuts.f4.is_empty());
        assert!(shortcuts.f5.is_empty());
        assert!(shortcuts.f6.is_empty());
        assert_eq!(shortcuts.version, crate::config::SHORTCUTS_VERSION);
        assert_eq!(crate::config::shortcut_action_label("service_settings", false), "服务设置");
        assert_eq!(crate::config::shortcut_action_label("service_settings", true), "Services");
        assert_eq!(crate::config::shortcut_action_label("model_sessions", false), "模型会话");
        // version=2 后显式清空 F3 不再被迁移覆盖（F12 可自由取消绑定）
        let mut explicit_empty =
            crate::config::SystemShortcutsConfig { f3: String::new(), ..Default::default() };
        explicit_empty.normalize();
        assert!(explicit_empty.f3.is_empty());
        // 老配置（无 version）F3 为空 → 迁移为模型会话
        let mut old_empty =
            crate::config::SystemShortcutsConfig { version: 0, f3: String::new(), ..Default::default() };
        old_empty.normalize();
        assert_eq!(old_empty.f3, "model_sessions");
    }
    #[tokio::test]
    async fn f2_local_service_panel_start_stop_and_disk_rescan() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!("rmat-f2-local-actions-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        app.config.providers.push(ProviderConfig {
            id: "svc1".into(),
            name: "Service One".into(),
            kind: ProviderKind::Local,
            base_url: "http://127.0.0.1:19981/v1".into(),
            models: vec!["m1".into()],
            default_model: "m1".into(),
            enabled: true,
            start_command: "sleep 30".into(),
            ..Default::default()
        });
        app.refresh_local_services();
        let idx = app.local_services.iter().position(|s| s.id == "svc1").unwrap();
        app.open_services_overlay();
        let scan = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalDiskModelsScanned { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("initial scan event");
        app.handle_event(scan);
        app.services_selected = idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Service);
        let start_row = app
            .service_panel_rows(&ServiceTarget::Local("svc1".into()))
            .iter()
            .position(|r| matches!(r.action, ServiceRowAction::LocalStart))
            .unwrap();
        app.services_service_selected = start_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let ev = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("start event");
        app.handle_event(ev);
        let pid = *app.local_service_pids.get("svc1").expect("pid recorded");
        assert!(pid > 0);
        // 停止服务
        let stop_row = app
            .service_panel_rows(&ServiceTarget::Local("svc1".into()))
            .iter()
            .position(|r| matches!(r.action, ServiceRowAction::LocalStop))
            .unwrap();
        app.services_service_selected = stop_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let ev = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalServiceOpDone { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("stop event");
        app.handle_event(ev);
        assert!(!app.local_service_pids.contains_key("svc1"));
        // 硬盘重新扫描（服务设置 → 硬盘本地模型 → Enter）
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::List);
        let disk_idx = app.local_services.len();
        app.services_selected = disk_idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_service, Some(ServiceTarget::LocalDisk));
        let rescan_row = app
            .service_panel_rows(&ServiceTarget::LocalDisk)
            .iter()
            .position(|r| matches!(r.action, ServiceRowAction::DiskRescan))
            .unwrap();
        app.services_service_selected = rescan_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let ev = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let ev = rx.recv().await.expect("event");
                if matches!(ev, AppEvent::LocalDiskModelsScanned { .. }) {
                    return ev;
                }
            }
        })
        .await
        .expect("scan event");
        app.handle_event(ev);
        assert!(app.local_disk_models_last_scan.is_some());
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn f2_dsh_model_reasoning_effort_and_model_details() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let group = DshModelGroup {
            id: "grp".into(),
            name: "Group".into(),
            models: vec![DshModel {
                id: "model".into(),
                name: "Model".into(),
                description: None,
                efforts: vec!["low".into(), "high".into()],
                default_effort: Some("low".into()),
            }],
        };
        app.dsh_catalog = Some(DshModelCatalog {
            default: DshModelSelection {
                provider: "grp".into(),
                model: "model".into(),
                reasoning_effort: Some("high".into()),
            },
            routable_providers: vec!["grp".into()],
            groups: vec![group],
            failures: Vec::new(),
        });
        let selection = DshModelSelection {
            provider: "grp".into(),
            model: "model".into(),
            reasoning_effort: Some("high".into()),
        };
        app.dsh_selected_model = Some(selection.clone());
        app.config.dsh.model = selection.to_config_string();
        app.backend = BackendKind::Dsh;
        let model =
            app.detected_models().into_iter().find(|m| m.backend == BackendKind::Dsh).expect("dsh model");
        assert_eq!(model.model_id, "model");
        app.open_services_overlay_at(ServiceTarget::Dsh);
        app.services_level = ServicesLevel::Model;
        app.services_model = Some(model);
        app.services_model_selected = 0;
        let effort_row = app
            .model_panel_rows(app.services_model.as_ref().unwrap())
            .iter()
            .position(|r| matches!(r.action, ModelRowAction::DshEffort))
            .unwrap();
        app.services_model_selected = effort_row;
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.dsh_selected_model.as_ref().and_then(|s| s.reasoning_effort.as_deref()), Some("low"));
        assert_eq!(app.config.dsh.model, "grp/model@low");
        let saved = Config::load(&app.paths.config_file()).unwrap();
        assert_eq!(saved.dsh.model, "grp/model@low");
        let info = app.model_info_lines(app.services_model.as_ref().unwrap()).join(" ");
        assert!(info.contains("推理强度"));
        assert!(info.contains("当前权限"));
        assert!(info.contains("模型路径"));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn f2_dsh_connected_service_lists_models_and_model_settings() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let account = DshAccount {
            url: "http://127.0.0.1:1".into(),
            username: "user".into(),
            password: String::new(),
            token: "token".into(),
            ..Default::default()
        };
        let client = DshClient::new(&account, 5).expect("client");
        app.dsh_client = Some(client);
        app.dsh_account = Some(account);
        app.dsh_status = DshConnStatus::Connected;
        let selection = DshModelSelection {
            provider: "grp".into(),
            model: "model".into(),
            reasoning_effort: Some("high".into()),
        };
        app.dsh_selected_model = Some(selection.clone());
        app.config.dsh.model = selection.to_config_string();
        app.backend = BackendKind::Dsh;
        app.dsh_catalog = Some(DshModelCatalog {
            default: selection.clone(),
            routable_providers: vec!["grp".into()],
            groups: vec![DshModelGroup {
                id: "grp".into(),
                name: "Group".into(),
                models: vec![DshModel {
                    id: "model".into(),
                    name: "Model".into(),
                    description: None,
                    efforts: vec!["low".into(), "high".into()],
                    default_effort: Some("low".into()),
                }],
            }],
            failures: Vec::new(),
        });
        app.open_services_overlay_at(ServiceTarget::Dsh);
        assert_eq!(app.services_level, ServicesLevel::Service);
        let rows = app.service_panel_rows(&ServiceTarget::Dsh);
        let model_row = rows
            .iter()
            .position(
                |r| matches!(&r.action, ServiceRowAction::OpenModel(m) if m.backend == BackendKind::Dsh),
            )
            .expect("DSH model listed after connected");
        let info = app.service_info_lines(&ServiceTarget::Dsh).join(" ");
        assert!(info.contains("http://127.0.0.1:1"));
        assert!(info.contains("Connection") || info.contains("已连接") || info.contains("连接"));
        app.services_service_selected = model_row;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.services_level, ServicesLevel::Model);
        let model = app.services_model.clone().expect("model");
        assert_eq!(model.backend, BackendKind::Dsh);
        let model_rows = app.model_panel_rows(&model);
        assert!(model_rows.iter().any(|r| matches!(r.action, ModelRowAction::DshEffort)));
        assert!(model_rows.iter().any(|r| matches!(r.action, ModelRowAction::Permission(1))));
        assert!(model_rows.iter().any(|r| matches!(r.action, ModelRowAction::Permission(6))));
        let minfo = app.model_info_lines(&model).join(" ");
        assert!(minfo.contains("推理强度"));
        assert!(minfo.contains("http://127.0.0.1:1"));
        assert!(minfo.contains("工作区范围"));
        assert!(minfo.contains("输入"));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn f2_model_search_results_and_errors_update_search_panel_state() {
        let (mut app, root) = test_app();
        app.config.providers.push(ProviderConfig {
            id: "ollama".into(),
            name: "Ollama".into(),
            kind: ProviderKind::Local,
            base_url: "http://127.0.0.1:11434/v1".into(),
            enabled: true,
            ..Default::default()
        });
        app.refresh_local_services();
        app.open_services_overlay_at(ServiceTarget::Local("ollama".into()));
        app.open_service_model_search("ollama");
        assert_eq!(app.overlay, Some(OverlayKind::ServiceModelSearch));
        let seq = app.service_search.as_ref().unwrap().seq;
        app.handle_service_model_search_results(seq + 99, Ok(vec!["ignored/model".into()]));
        assert!(app.service_search.as_ref().unwrap().results.is_empty());
        app.handle_service_model_search_results(
            seq + 1,
            Ok(vec!["org/model-a".into(), "org/model-b".into()]),
        );
        {
            let search = app.service_search.as_mut().unwrap();
            search.seq = seq + 1;
        }
        // 新序列结果生效：已消费后 seq 不匹配被忽略；重新打开搜索面板验证成功/失败状态
        app.open_service_model_search("ollama");
        let seq = app.service_search.as_ref().unwrap().seq;
        app.handle_service_model_search_results(seq, Ok(vec!["org/model-a".into(), "org/model-b".into()]));
        let search = app.service_search.as_ref().unwrap();
        assert_eq!(search.results.len(), 2);
        assert!(search.focus_results);
        assert!(!search.searching);
        assert!(search.error.is_none());
        let seq = search.seq;
        app.handle_service_model_search_results(seq, Err("network down".into()));
        let search = app.service_search.as_ref().unwrap();
        assert_eq!(search.error.as_deref(), Some("network down"));
        assert!(!search.searching);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn input_fullscreen_alt_enter_scrollbar_and_mouse_support() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;
        let (mut app, root) = test_app();
        app.editor.set_text("第一行\n第二行");
        app.editor.cursor = 2;
        // Alt+Enter 切换输入框全屏/复原，不再插入换行；文本与光标保持不变
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        assert!(app.input_fullscreen);
        assert_eq!(app.editor.text, "第一行\n第二行");
        assert_eq!(app.editor.cursor, 2);
        assert_eq!(app.pane_focus, PaneFocus::Input);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        assert!(!app.input_fullscreen);
        // Shift+Enter / Ctrl+J 仍插入换行（在光标位置插入）
        let newlines = app.editor.text.matches(char::from(10)).count();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(app.editor.text.matches(char::from(10)).count(), newlines + 1);
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        assert_eq!(app.editor.text.matches(char::from(10)).count(), newlines + 2);
        // 多行长文本 → 滚动条/鼠标状态
        let long: String = (1..=40).map(|i| format!("第{i}行")).collect::<Vec<_>>().join("\n");
        app.editor.set_text(long);
        app.input_total_rows = 40;
        app.input_visible_rows = 10;
        app.input_view_top = 30;
        app.input_scroll = 30;
        app.input_scroll_manual = false;
        app.ui_rects.input = Rect::new(0, 0, 40, 12);
        app.pane_focus = PaneFocus::Input;
        // 滚轮向上滚动 3 行，向下滚回
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.input_scroll_manual);
        assert_eq!(app.input_scroll, 27);
        assert_eq!(app.input_view_top, 27);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.input_scroll, 30);
        // 点击滚动条顶部 → 跳到首行，并进入拖动状态
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 39,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.input_scrollbar_drag);
        assert_eq!(app.input_scroll, 0);
        assert_eq!(app.input_view_top, 0);
        // 拖动滚动条到轨道底部 → 到最大滚动位置
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 39,
            row: 6,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.input_scroll > 0 && app.input_scroll <= 30);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 39,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.input_scroll, 30);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 39,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.input_scrollbar_drag);
        // 点击文本区恢复光标跟随并聚焦输入框
        app.pane_focus = PaneFocus::Results;
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.pane_focus, PaneFocus::Input);
        assert!(!app.input_scroll_manual);
        // 全屏下 PgUp/PgDn 滚动输入视口，且不被普通按键重置
        app.input_fullscreen = true;
        app.input_total_rows = 40;
        app.input_visible_rows = 10;
        app.input_view_top = 30;
        app.input_scroll = 30;
        app.input_scroll_manual = false;
        app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(app.input_scroll, 22);
        assert!(app.input_scroll_manual);
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.input_scroll, 30);
        // 输入字符时恢复自动跟随（下一次绘制重新以光标为准）
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(!app.input_scroll_manual);
        app.input_fullscreen = false;
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn f3_model_sessions_lists_all_projects_for_current_model_and_switches() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let proj_a = root.join("projA");
        let proj_b = root.join("projB");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        let active = app.active_model_id_for_history();
        app.set_current_project_path(&proj_a.to_string_lossy());
        let mut a = Session::new("strata", active.clone());
        a.title = "A 项目会话".into();
        a.project_path = proj_a.to_string_lossy().to_string();
        a.messages.push(Message::user("在 A 项目"));
        a.updated_at = 1_000;
        app.store.save(&a).unwrap();
        let mut b = Session::new("strata", active.clone());
        b.title = "B 项目会话".into();
        b.project_path = proj_b.to_string_lossy().to_string();
        b.messages.push(Message::user("在 B 项目"));
        b.updated_at = 2_000;
        app.store.save(&b).unwrap();
        let mut other = Session::new("strata", "other-model");
        other.title = "其他模型会话".into();
        other.project_path = proj_a.to_string_lossy().to_string();
        other.messages.push(Message::user("other"));
        other.updated_at = 3_000;
        app.store.save(&other).unwrap();
        app.refresh_local_sessions();
        app.set_current_project_path(&proj_a.to_string_lossy());
        app.rebuild_history_entries();
        let visible: Vec<&HistoryEntry> = app.history_entries.iter().filter(|e| !e.is_new).collect();
        assert_eq!(visible.len(), 1, "默认历史（F2 模式）仍只显示当前模型+当前项目");
        assert_eq!(visible[0].title, "A 项目会话");
        // F3 → 当前模型全部项目会话
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(app.history_all_projects);
        let visible: Vec<&HistoryEntry> = app.history_entries.iter().filter(|e| !e.is_new).collect();
        let titles: Vec<&str> = visible.iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"A 项目会话"), "F3 应包含 A 项目会话: {titles:?}");
        assert!(titles.contains(&"B 项目会话"), "F3 应包含 B 项目会话: {titles:?}");
        assert!(!titles.contains(&"其他模型会话"), "F3 只显示当前模型会话: {titles:?}");
        assert_eq!(visible.len(), 2);
        // 选择 B 项目会话并 Enter 切换（载入会话并跟随其项目工作区）
        let b_idx = app
            .history_entries
            .iter()
            .position(|e| !e.is_new && e.title == "B 项目会话")
            .expect("B session row");
        app.history_selected = b_idx;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.local_session.title, "B 项目会话");
        assert_eq!(app.current_project_path(), proj_b.to_string_lossy());
        assert_eq!(app.local_session.project_path, proj_b.to_string_lossy());
        assert!(app.local_session.messages.iter().any(|m| m.content == "在 B 项目"));
        // 再按 F3 打开：当前会话 B 高亮，且全部项目列表仍包含 A
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(app.history_all_projects);
        assert!(app.history_entries[app.history_selected].current);
        assert_eq!(app.history_entries[app.history_selected].title, "B 项目会话");
        assert!(app.history_entries.iter().any(|e| !e.is_new && e.title == "A 项目会话"));
        // F3 再次按下关闭（开关式）
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        // F2 模型历史（当前项目）仅显示 B；在 F2 历史弹层按 F3 切换到当前模型全部项目模式
        app.open_history_overlay();
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(!app.history_all_projects);
        let visible: Vec<&HistoryEntry> = app.history_entries.iter().filter(|e| !e.is_new).collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].title, "B 项目会话");
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(app.history_all_projects);
        assert!(app.history_entries.iter().any(|e| !e.is_new && e.title == "A 项目会话"));
        assert_eq!(app.history_entries.iter().filter(|e| !e.is_new).count(), 2);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn dsh_model_usage_aggregates_all_reasoning_efforts_deterministically() {
        let (mut app, root) = test_app();
        let model = DetectedModel {
            key: "dsh::deepseek-official/deepseek-flash@high".into(),
            backend: BackendKind::Dsh,
            provider_id: None,
            model_id: "deepseek-flash".into(),
            name: "DeepSeek Flash".into(),
            local: false,
            active: false,
            available: true,
            status: "已连接".into(),
            detail: "在线 DSH".into(),
            context_length: None,
            dsh_selection: Some(crate::dsh::DshModelSelection {
                provider: "deepseek-official".into(),
                model: "deepseek-flash".into(),
                reasoning_effort: Some("high".into()),
            }),
        };
        let mut totals: HashMap<String, (TokenTotals, usize)> = HashMap::new();
        totals.insert(
            "dsh::deepseek-official/deepseek-flash@high".into(),
            (
                TokenTotals {
                    prompt_tokens: 100,
                    completion_tokens: 20,
                    total_tokens: 120,
                    ..Default::default()
                },
                1,
            ),
        );
        totals.insert(
            "dsh::deepseek-official/deepseek-flash@low".into(),
            (
                TokenTotals {
                    prompt_tokens: 200,
                    completion_tokens: 30,
                    total_tokens: 230,
                    ..Default::default()
                },
                2,
            ),
        );
        // 相似模型名与其他提供方/模型的用量不得被匹配
        totals.insert(
            "dsh::deepseek-official/deepseek-flash-lite@high".into(),
            (TokenTotals { prompt_tokens: 9_999, total_tokens: 9_999, ..Default::default() }, 5),
        );
        totals.insert(
            "dsh::deepseek-account/deepseek-flash@high".into(),
            (TokenTotals { prompt_tokens: 7_777, total_tokens: 7_777, ..Default::default() }, 3),
        );
        for _ in 0..32 {
            let (t, n) = app.usage_for_detected_model(&model, &totals);
            assert_eq!(t.prompt_tokens, 300);
            assert_eq!(t.completion_tokens, 50);
            assert_eq!(t.total_tokens, 350);
            assert_eq!(n, 3);
        }
        // 没有当前档位键时（只存在其他档位）也必须稳定聚合，不能随 HashMap 迭代顺序跳动
        let model_default = DetectedModel {
            key: "dsh::deepseek-official/deepseek-flash@max".into(),
            dsh_selection: Some(crate::dsh::DshModelSelection {
                provider: "deepseek-official".into(),
                model: "deepseek-flash".into(),
                reasoning_effort: Some("max".into()),
            }),
            ..model.clone()
        };
        for _ in 0..32 {
            let (t, n) = app.usage_for_detected_model(&model_default, &totals);
            assert_eq!(t.total_tokens, 350);
            assert_eq!(n, 3);
        }
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn new_session_setup_creates_prj_ud_and_full_archive() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let project = root.join("workspace");
        std::fs::create_dir_all(&project).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.overlay, Some(OverlayKind::NewSessionSetup));
        let state = app.new_session_setup.as_mut().expect("setup state");
        assert!(state.name.text.starts_with("会话-"));
        state.name.set_text("测试归档会话");
        state.project.set_text(project.to_string_lossy().to_string());
        state.folder.set_text("demo");
        app.submit_new_session_setup();
        assert_eq!(app.overlay, None);
        assert!(app.new_session_setup.is_none());
        let base = std::fs::canonicalize(project.join("demo")).unwrap();
        let prj = base.join("PRJ");
        let ud = base.join("UD");
        assert!(prj.is_dir());
        assert!(ud.is_dir());
        assert_eq!(app.local_session.title, "测试归档会话");
        assert_eq!(app.local_session.project_path, base.to_string_lossy());
        assert_eq!(app.local_session.prj_dir, prj.to_string_lossy());
        assert_eq!(app.local_session.ud_dir, ud.to_string_lossy());
        assert_eq!(app.local_project_root(), std::fs::canonicalize(&prj).unwrap());
        // 构造完整消息（含思考中英文、工具调用参数/输出）与 PRJ 产物
        std::fs::write(prj.join("hello.txt"), "hello project").unwrap();
        app.local_session.messages.push(Message::user("请创建 hello.txt"));
        let mut assistant = Message::assistant("已完成文件创建与执行结果。");
        assistant.model = Some("demo-model".into());
        assistant.reasoning =
            Some("中文思考：先分析需求。\nEnglish thinking: analyze requirements then write file.".into());
        assistant.tool_calls.push(ToolCallInfo {
            name: "write_file".into(),
            summary: "写入 hello.txt".into(),
            is_error: false,
            call_id: Some("call-1".into()),
            status: Some(ToolCallStatus::Completed),
            args: Some("摘要参数".into()),
            full_args: Some(format!("{{\"path\":\"hello.txt\",\"tail\":\"{}\"}}", "A".repeat(700))),
            output: Some("摘要输出".into()),
            full_output: Some(format!("完整工具输出 {}", "B".repeat(900))),
            started_at: Some(1_700_000_000_000),
            finished_at: Some(1_700_000_001_500),
        });
        assistant.stats = Some(MessageStats {
            prompt_tokens: Some(12),
            completion_tokens: Some(8),
            total_tokens: Some(20),
            ..Default::default()
        });
        app.local_session.messages.push(assistant);
        app.save_local_session();
        for name in [
            "chat.md",
            "chat.json",
            "execution.md",
            "thinking.md",
            "tools.md",
            "project_files.md",
            "README.md",
        ] {
            assert!(ud.join(name).is_file(), "缺少归档文件 {name}");
        }
        let chat_md = std::fs::read_to_string(ud.join("chat.md")).unwrap();
        assert!(chat_md.contains("完整聊天与执行记录"));
        assert!(chat_md.contains("用户需求 / User Request"));
        assert!(chat_md.contains("请创建 hello.txt"));
        assert!(chat_md.contains("执行结果与回答"));
        assert!(chat_md.contains("中文思考：先分析需求。"));
        assert!(chat_md.contains("English thinking: analyze requirements"));
        assert!(chat_md.contains("write_file"));
        assert!(chat_md.contains("hello.txt"));
        assert!(chat_md.contains("完整工具输出"));
        assert!(chat_md.contains(&"B".repeat(900)));
        assert!(chat_md.contains(&"A".repeat(700)));
        assert!(chat_md.contains("输入/Prompt"));
        let thinking = std::fs::read_to_string(ud.join("thinking.md")).unwrap();
        assert!(thinking.contains("中文思考"));
        assert!(thinking.contains("English thinking"));
        let tools = std::fs::read_to_string(ud.join("tools.md")).unwrap();
        assert!(tools.contains("write_file"));
        assert!(tools.contains(&"A".repeat(700)));
        assert!(tools.contains(&"B".repeat(900)));
        assert!(tools.contains("完整工具输出"));
        let execution = std::fs::read_to_string(ud.join("execution.md")).unwrap();
        assert!(execution.contains("已完成文件创建与执行结果"));
        assert!(execution.contains("write_file"));
        assert!(execution.contains(&"B".repeat(900)));
        let files = std::fs::read_to_string(ud.join("project_files.md")).unwrap();
        assert!(files.contains("hello.txt"));
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(ud.join("chat.json")).unwrap()).unwrap();
        assert_eq!(json["title"], "测试归档会话");
        assert_eq!(json["message_count"], 2);
        let msgs = json["messages"].as_array().unwrap();
        assert!(msgs[1]["reasoning"].as_str().unwrap().contains("English thinking"));
        assert_eq!(msgs[1]["tool_calls"][0]["name"], "write_file");
        // 选中失败校验：非法文件夹（绝对路径/..）保留面板并显示错误
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        let state = app.new_session_setup.as_mut().unwrap();
        state.project.set_text(project.to_string_lossy().to_string());
        state.folder.set_text("../escape");
        app.submit_new_session_setup();
        assert_eq!(app.overlay, Some(OverlayKind::NewSessionSetup));
        assert!(app.new_session_setup.as_ref().unwrap().error.as_deref().unwrap().contains("相对子目录"));
        assert!(!project.join("../escape").exists());
        let state = app.new_session_setup.as_mut().unwrap();
        state.folder.set_text("/tmp/absolute-not-allowed");
        app.submit_new_session_setup();
        assert_eq!(app.overlay, Some(OverlayKind::NewSessionSetup));
        assert!(app.new_session_setup.as_ref().unwrap().error.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn new_session_setup_supports_dsh_and_workspace_archive_fields() {
        let (mut app, root) = test_app();
        let project = root.join("dshproj");
        let account = DshAccount {
            url: "http://127.0.0.1:1".into(),
            username: "user".into(),
            password: String::new(),
            token: "token".into(),
            ..Default::default()
        };
        let client = DshClient::new(&account, 5).expect("client");
        app.backend = BackendKind::Dsh;
        app.dsh_client = Some(client);
        app.dsh_account = Some(account);
        app.dsh_status = DshConnStatus::Connected;
        app.new_session();
        assert_eq!(app.overlay, Some(OverlayKind::NewSessionSetup));
        let state = app.new_session_setup.as_mut().unwrap();
        state.name.set_text("DSH 归档会话");
        state.project.set_text(project.to_string_lossy().to_string());
        state.folder.set_text("chat1");
        app.submit_new_session_setup();
        assert_eq!(app.overlay, None);
        let base = std::fs::canonicalize(project.join("chat1")).unwrap();
        assert_eq!(app.dsh_title.as_deref(), Some("DSH 归档会话"));
        assert_eq!(app.dsh_project_path, base.to_string_lossy());
        assert_eq!(app.dsh_prj_dir, base.join("PRJ").to_string_lossy());
        assert_eq!(app.dsh_ud_dir, base.join("UD").to_string_lossy());
        assert!(base.join("PRJ").is_dir());
        assert!(base.join("UD").is_dir());
        assert!(base.join("UD").join("chat.md").is_file());
        assert!(base.join("UD").join("README.md").is_file());
        // 模拟 DSH 首条消息完成后的会话缓存与归档同步
        app.dsh_active_session = Some("dsh-sid".into());
        app.dsh_messages.push(Message::user("DSH 项目需求"));
        let mut answer = Message::assistant("DSH 执行结果");
        answer.reasoning = Some("DSH thinking 中英文".into());
        answer.tool_calls.push(ToolCallInfo {
            name: "bash".into(),
            summary: "echo hi".into(),
            status: Some(ToolCallStatus::Completed),
            args: Some("摘要参数".into()),
            full_args: Some(format!("{{\"path\":\"hello.txt\",\"tail\":\"{}\"}}", "A".repeat(700))),
            output: Some("hi".into()),
            ..Default::default()
        });
        app.dsh_messages.push(answer);
        std::fs::write(base.join("PRJ").join("dsh.txt"), "dsh output").unwrap();
        app.save_dsh_cache();
        let ud = base.join("UD");
        let chat = std::fs::read_to_string(ud.join("chat.md")).unwrap();
        assert!(chat.contains("DSH 项目需求"));
        assert!(chat.contains("DSH thinking 中英文"));
        assert!(chat.contains("bash"));
        let files = std::fs::read_to_string(ud.join("project_files.md")).unwrap();
        assert!(files.contains("dsh.txt"));
        let cached = app.store.load("dsh-sid").unwrap().unwrap();
        assert_eq!(cached.prj_dir, base.join("PRJ").to_string_lossy());
        assert_eq!(cached.ud_dir, base.join("UD").to_string_lossy());
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overlay_disables_marquee_to_prevent_info_jitter() {
        let (mut app, root) = test_app();
        app.idle_ticks = 50;
        assert!(crate::ui::marquee_phase_for(&app).is_some());
        for overlay in
            [OverlayKind::Services, OverlayKind::NewSessionSetup, OverlayKind::Help, OverlayKind::Sessions]
        {
            app.overlay = Some(overlay);
            assert!(crate::ui::marquee_phase_for(&app).is_none(), "弹层 {overlay:?} 打开期间不应跑马灯抖动");
        }
        app.overlay = None;
        app.config.ui.marquee_enabled = false;
        assert!(crate::ui::marquee_phase_for(&app).is_none());
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
