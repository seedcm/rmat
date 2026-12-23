//! 应用状态机：输入、命令、弹层、后台任务与事件处理。
//!
//! 该模块不直接绘制界面；它暴露状态与按键处理，由 `ui` 模块渲染，由 `tui` 模块驱动事件循环。

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use reqwest::Client;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::config::*;
use crate::dsh::*;
use crate::input::InputEditor;
use crate::model::*;
use crate::openai::*;
use crate::session::*;
use crate::strata::*;
use crate::theme::ThemeKind;
use crate::util::{byte_index, relative_time, truncate_display};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    Help,
    Login,
    Strata,
    Sessions,
    Models,
    Dsh,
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
            DshConnStatus::Error(e) => format!("连接失败：{}", truncate_display(e, 48)),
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
                "例如 https://dsh.example.com 或 http://127.0.0.1:39123；可直接粘贴带 ?token=... 的启动地址",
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
                "dsh web 启动日志中 ?token= 后面的值，或部署环境变量 DSH_WEB_TOKEN",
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
        name: "mode", usage: "/mode [strata|dsh]", desc: "切换后端：本地 Strata / 在线 DSH"
    },
    CommandSpec { name: "model", usage: "/model", desc: "选择当前后端的模型" },
    CommandSpec { name: "new", usage: "/new", desc: "新建会话" },
    CommandSpec { name: "sessions", usage: "/sessions", desc: "打开会话列表" },
    CommandSpec { name: "clear", usage: "/clear", desc: "清空当前会话内容" },
    CommandSpec { name: "reasoning", usage: "/reasoning", desc: "显示/隐藏模型思考过程" },
    CommandSpec { name: "sidebar", usage: "/sidebar", desc: "显示/隐藏侧栏" },
    CommandSpec { name: "theme", usage: "/theme", desc: "切换主题（极光 / 余烬 / 单色）" },
    CommandSpec { name: "quit", usage: "/quit", desc: "退出 MT" },
];

pub fn find_command(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.name == name)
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
}

#[derive(Debug, Clone)]
pub struct PickerEntry {
    pub header: bool,
    pub title: String,
    pub detail: String,
    pub selection: Option<PickerSelection>,
    pub current: bool,
}

#[derive(Debug, Clone)]
pub struct SessionEntry {
    pub is_new: bool,
    pub key: String,
    pub title: String,
    pub detail: String,
    pub current: bool,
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
    DshConnected {
        seq: u64,
        client: Arc<DshClient>,
        account: DshAccount,
        sessions: Vec<DshSessionSummary>,
        catalog: DshModelCatalog,
        verify: DshVerifyInfo,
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
}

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
    pub tx: UnboundedSender<AppEvent>,
    pub editor: InputEditor,
    pub menu_selected: usize,
    pub scroll: usize,
    pub toast: Option<Toast>,
    pub show_sidebar: bool,
    pub show_reasoning: bool,

    // 本地 Strata 会话
    pub store: SessionStore,
    pub local_session: Session,
    pub local_sessions: Vec<SessionMeta>,
    pub selected_local_model: Option<String>,
    pub local_model_override: bool,
    pub local_generating: bool,
    pub local_task: Option<JoinHandle<()>>,
    pub local_seq: u64,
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
    pub login_in_progress: bool,
    pub login_form: LoginForm,

    // 弹层状态
    pub picker_entries: Vec<PickerEntry>,
    pub picker_selected: usize,
    pub picker_scroll: usize,
    pub session_entries: Vec<SessionEntry>,
    pub session_selected: usize,
    pub session_scroll: usize,
    pub help_scroll: usize,
    pub last_ctrl_c: Option<Instant>,
}

impl App {
    pub fn new(paths: Paths, config: Config, tx: UnboundedSender<AppEvent>) -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .user_agent(format!("mt/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| Client::new());

        let theme = ThemeKind::parse(&config.ui.theme);
        let backend = config.general.default_backend;

        let account_res = load_account(&paths.credentials_file());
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
        let local_sessions = store.list();
        let restored = store.most_recent();
        let had_restore = restored.is_some();
        let mut local_session = restored.unwrap_or_else(|| Session::new(String::new()));

        let mut selected_local_model = None;
        let mut local_model_override = false;
        if !config.strata.model.trim().is_empty() {
            selected_local_model = Some(config.strata.model.trim().to_string());
            local_model_override = true;
        } else if had_restore && !local_session.model.trim().is_empty() {
            selected_local_model = Some(local_session.model.trim().to_string());
            local_model_override = true;
        }
        if local_session.messages.is_empty() && local_session.model.trim().is_empty() {
            local_session.model = selected_local_model.clone().unwrap_or_default();
        }

        let history = load_history(&paths.history_file());
        let editor = InputEditor::new(history);

        let mut strata = StrataDiscovery::default();
        strata.effective_base_url =
            normalize_v1_base(&config.strata.base_url).unwrap_or_else(|_| DEFAULT_STRATA_BASE.to_string());

        let dsh_selected_model = DshModelSelection::parse_config(&config.dsh.model);
        let show_sidebar = config.ui.show_sidebar;
        let show_reasoning = config.ui.show_reasoning;

        Self {
            http,
            paths,
            config,
            theme,
            backend,
            overlay: None,
            should_quit: false,
            needs_clear: false,
            tick: 0,
            tx,
            editor,
            menu_selected: 0,
            scroll: 0,
            toast,
            show_sidebar,
            show_reasoning,
            store,
            local_session,
            local_sessions,
            selected_local_model,
            local_model_override,
            local_generating: false,
            local_task: None,
            local_seq: 0,
            last_tps: None,
            strata,
            strata_status: StrataStatus::default(),
            strata_lifecycle: StrataLifecycle::Unknown,
            strata_busy: false,
            strata_probing: false,
            strata_last_probe: None,
            strata_op_msg: None,
            auto_start_attempted: false,
            dsh_account,
            dsh_status,
            dsh_client: None,
            dsh_sessions: Vec::new(),
            dsh_catalog: None,
            dsh_active_session: None,
            dsh_title: None,
            dsh_messages: Vec::new(),
            dsh_selected_model,
            dsh_run_state: DshRunState::default(),
            dsh_polling: false,
            dsh_task: None,
            dsh_loading_session: false,
            dsh_connect_seq: 0,
            dsh_turn_seq: 0,
            login_in_progress: false,
            login_form,
            picker_entries: Vec::new(),
            picker_selected: 0,
            picker_scroll: 0,
            session_entries: Vec::new(),
            session_selected: 0,
            session_scroll: 0,
            help_scroll: 0,
            last_ctrl_c: None,
        }
    }

    // ───────────────────────────── 生命周期 ─────────────────────────────

    pub fn startup(&mut self) {
        self.spawn_strata_init();
        if let Some(account) = self.dsh_account.clone() {
            self.spawn_dsh_connect(account, false);
        } else if self.backend == BackendKind::Dsh {
            self.open_login();
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(task) = self.local_task.take() {
            task.abort();
        }
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        if self.local_generating {
            if let Some(msg) = self.local_session.messages.iter_mut().rev().find(|m| m.pending) {
                msg.pending = false;
                if msg.error.is_none() {
                    msg.error = Some("MT 退出，生成已中断".to_string());
                }
            }
            self.local_session.touch();
            let _ = self.store.save(&self.local_session);
        }
        let _ = save_history(&self.paths.history_file(), &self.editor.history);
    }

    pub fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.toast = Some(Toast::new(level, text));
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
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

    pub fn active_generating(&self) -> bool {
        match self.backend {
            BackendKind::Strata => self.local_generating,
            BackendKind::Dsh => self.dsh_polling,
        }
    }

    pub fn active_messages(&self) -> &[Message] {
        match self.backend {
            BackendKind::Strata => &self.local_session.messages,
            BackendKind::Dsh => &self.dsh_messages,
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

    pub fn active_title(&self) -> String {
        match self.backend {
            BackendKind::Strata => {
                if self.local_session.has_conversation() {
                    self.local_session.title.clone()
                } else {
                    "新会话".to_string()
                }
            }
            BackendKind::Dsh => self.dsh_title.clone().unwrap_or_else(|| "新会话".to_string()),
        }
    }

    pub fn active_model_label(&self) -> String {
        match self.backend {
            BackendKind::Strata => self.effective_local_model(),
            BackendKind::Dsh => self
                .dsh_selected_model
                .as_ref()
                .map(|m| m.display())
                .unwrap_or_else(|| "默认模型".to_string()),
        }
    }

    pub fn active_session_label(&self) -> String {
        match self.backend {
            BackendKind::Strata => self.local_session.id.clone(),
            BackendKind::Dsh => self.dsh_active_session.clone().unwrap_or_else(|| "尚未创建".to_string()),
        }
    }

    pub fn backdrop_summary(&self) -> String {
        match self.backend {
            BackendKind::Strata => {
                format!(
                    "{} · {} · {}",
                    BackendKind::Strata.label(),
                    if self.strata_status.reachable { "已连接" } else { self.strata_lifecycle.label() },
                    truncate_display(&self.effective_local_model(), 30)
                )
            }
            BackendKind::Dsh => {
                let status = match &self.dsh_status {
                    DshConnStatus::Connected => "已连接",
                    DshConnStatus::Connecting => "连接中",
                    DshConnStatus::Disconnected => "未登录",
                    DshConnStatus::Error(_) => "连接失败",
                };
                format!(
                    "{} · {status} · {}",
                    BackendKind::Dsh.label(),
                    truncate_display(&self.active_model_label(), 34)
                )
            }
        }
    }

    fn refresh_local_sessions(&mut self) {
        self.local_sessions = self.store.list();
    }

    fn save_local_session(&mut self) {
        self.local_session.touch();
        if let Err(e) = self.store.save(&self.local_session) {
            self.toast(ToastLevel::Error, format!("保存本地会话失败：{e}"));
        }
        self.refresh_local_sessions();
    }

    fn persist_config(&mut self) {
        self.config.ui.theme = self.theme.config_name().to_string();
        self.config.ui.show_reasoning = self.show_reasoning;
        self.config.ui.show_sidebar = self.show_sidebar;
        if let Err(e) = self.config.save(&self.paths.config_file()) {
            self.toast(ToastLevel::Warn, format!("保存配置失败：{e}"));
        }
    }

    // ───────────────────────────── Strata ─────────────────────────────

    fn spawn_strata_init(&mut self) {
        self.strata_probing = true;
        let cfg = self.config.strata.clone();
        let key = self.config.strata_api_key();
        let http = self.http.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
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
        self.strata_probing = true;
        tokio::spawn(async move {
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

    fn apply_strata_status(&mut self, status: StrataStatus, from_probe: bool) {
        let _ = from_probe;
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
            if !self.local_session.has_conversation() {
                self.local_session.model = active;
            }
        }
    }

    // ───────────────────────────── 本地会话 ─────────────────────────────

    fn send_local(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if self.local_generating {
            self.toast(ToastLevel::Warn, "本地回复生成中：按 Esc 取消，或等待完成");
            return;
        }
        let model = self.effective_local_model();
        let endpoint = OpenAiEndpoint {
            base_url: self.strata.effective_base_url.clone(),
            api_key: self.config.strata_api_key(),
            model: model.clone(),
            timeout_secs: self.config.strata.request_timeout_secs,
        };
        let session_id = self.local_session.id.clone();
        self.local_session.messages.push(Message::user(text));
        self.local_session.model = model.clone();
        self.local_session.refresh_title();
        let assistant = Message::assistant_pending(model);
        let assistant_id = assistant.id.clone();
        self.local_session.messages.push(assistant);
        self.save_local_session();
        let turns = history_to_turns(&self.local_session.messages);

        self.local_seq += 1;
        let seq = self.local_seq;
        self.local_generating = true;
        self.local_task = None;

        let tx = self.tx.clone();
        let http = self.http.clone();
        let sid = session_id.clone();
        let aid = assistant_id.clone();
        let handle = tokio::spawn(async move {
            let stream_tx = tx.clone();
            let s_sid = sid.clone();
            let s_aid = aid.clone();
            let result = stream_chat(&http, &endpoint, &turns, move |item| {
                let _ = stream_tx.send(AppEvent::LocalStream {
                    seq,
                    session_id: s_sid.clone(),
                    assistant_id: s_aid.clone(),
                    item,
                });
            })
            .await;
            let _ = tx.send(AppEvent::LocalDone { seq, session_id: sid, assistant_id: aid, result });
        });
        self.local_task = Some(handle);
    }

    fn cancel_local(&mut self) {
        if !self.local_generating {
            return;
        }
        if let Some(task) = self.local_task.take() {
            task.abort();
        }
        self.local_generating = false;
        self.local_seq += 1;
        if let Some(msg) = self.local_session.messages.iter_mut().rev().find(|m| m.pending) {
            msg.pending = false;
            msg.error = Some(if msg.has_visible_content() {
                "已取消（保留已生成的部分）".to_string()
            } else {
                "已取消".to_string()
            });
        }
        self.save_local_session();
        self.toast(ToastLevel::Info, "已取消本地生成");
    }

    fn new_local_session(&mut self) -> bool {
        if self.local_generating {
            self.toast(ToastLevel::Warn, "本地回复生成中：请先按 Esc 取消");
            return false;
        }
        if self.local_session.has_conversation() {
            self.save_local_session();
        }
        let model = self.effective_local_model();
        self.local_session = Session::new(model);
        self.scroll = 0;
        self.refresh_local_sessions();
        true
    }

    fn clear_local(&mut self) {
        if self.local_generating {
            self.toast(ToastLevel::Warn, "本地回复生成中：请先按 Esc 取消");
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
        self.refresh_local_sessions();
        self.toast(ToastLevel::Success, "已清空当前本地会话");
    }

    fn load_local_session(&mut self, id: &str) {
        if self.local_generating {
            self.toast(ToastLevel::Warn, "本地回复生成中：请先按 Esc 取消");
            return;
        }
        match self.store.load(id) {
            Ok(Some(session)) => {
                self.local_session = session;
                if !self.local_session.model.trim().is_empty() {
                    self.selected_local_model = Some(self.local_session.model.clone());
                    self.local_model_override = true;
                }
                self.scroll = 0;
                self.overlay = None;
                self.refresh_local_sessions();
                self.toast(
                    ToastLevel::Info,
                    format!("已载入本地会话：{}", truncate_display(&self.local_session.title, 32)),
                );
            }
            Ok(None) => self.toast(ToastLevel::Warn, "会话不存在或已被删除"),
            Err(e) => self.toast(ToastLevel::Error, format!("载入会话失败：{e}")),
        }
    }

    // ───────────────────────────── 在线 DSH ─────────────────────────────

    fn open_login(&mut self) {
        self.login_form = LoginForm::build(self.dsh_account.as_ref(), &self.config.dsh.url);
        self.login_in_progress = false;
        self.overlay = Some(OverlayKind::Login);
    }

    fn submit_login(&mut self) {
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
                "请填写 API 令牌（DSH Web Token）：dsh web 启动日志里 ?token= 后的值，或部署环境变量 DSH_WEB_TOKEN".to_string(),
            );
            return;
        }
        let account =
            DshAccount { url, username, password, token: token.trim().to_string(), saved_at: now_millis() };
        self.login_form.submitting = true;
        self.login_form.error = None;
        self.login_in_progress = true;
        // 切换账号时中止旧的 DSH 轮询与连接
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        self.dsh_polling = false;
        self.dsh_turn_seq += 1;
        self.spawn_dsh_connect(account, true);
    }

    fn spawn_dsh_connect(&mut self, account: DshAccount, from_login: bool) {
        self.dsh_connect_seq += 1;
        let seq = self.dsh_connect_seq;
        if !from_login {
            self.dsh_status = DshConnStatus::Connecting;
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
                Ok::<_, DshError>((verify, sessions, catalog))
            }
            .await;
            match result {
                Ok((verify, sessions, catalog)) => {
                    let _ =
                        tx.send(AppEvent::DshConnected { seq, client, account, sessions, catalog, verify });
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::DshConnectFailed { seq, error: e.to_string() });
                }
            }
        });
    }

    fn handle_dsh_connect_failed(&mut self, seq: u64, error: String) {
        if seq != self.dsh_connect_seq {
            return;
        }
        self.login_in_progress = false;
        self.login_form.submitting = false;
        // 若已有可用连接（例如已登录后再次打开 /login 尝试切换账号但失败），保留旧连接。
        if self.dsh_client.is_some() && self.dsh_account.is_some() {
            self.dsh_status = DshConnStatus::Connected;
        } else {
            self.dsh_status = DshConnStatus::Error(error.clone());
        }
        if self.overlay == Some(OverlayKind::Login) {
            self.login_form.error = Some(error);
        } else {
            self.toast(ToastLevel::Error, format!("连接在线 DSH 失败：{error}"));
        }
    }

    pub fn logout_dsh(&mut self) {
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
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
        self.dsh_sessions.clear();
        self.dsh_catalog = None;
        self.dsh_active_session = None;
        self.dsh_title = None;
        self.dsh_messages.clear();
        self.dsh_run_state = DshRunState::default();
        self.dsh_loading_session = false;
        self.dsh_selected_model = DshModelSelection::parse_config(&self.config.dsh.model);
        self.login_form = LoginForm::build(None, &self.config.dsh.url);
        if matches!(self.overlay, Some(OverlayKind::Dsh) | Some(OverlayKind::Login)) {
            self.overlay = None;
        }
        if self.backend == BackendKind::Dsh {
            self.backend = BackendKind::Strata;
            self.scroll = 0;
        }
        self.toast(ToastLevel::Success, "已退出在线 DSH，并清除本机保存的凭据");
    }

    fn spawn_refresh_dsh_sessions(&mut self) {
        let Some(client) = self.dsh_client.clone() else { return };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.list_sessions().await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshSessionsRefreshed(result));
        });
    }

    fn spawn_load_dsh_session(&mut self, session_id: String) {
        let Some(client) = self.dsh_client.clone() else {
            self.toast(ToastLevel::Warn, "尚未连接在线 DSH");
            return;
        };
        self.dsh_active_session = Some(session_id.clone());
        self.dsh_title = self.dsh_sessions.iter().find(|s| s.id == session_id).map(|s| s.title.clone());
        self.dsh_loading_session = true;
        self.dsh_messages = vec![Message::system("正在载入 DSH 会话…")];
        self.dsh_run_state = DshRunState::default();
        self.dsh_loading_session = true;
        let title = self.dsh_title.clone();
        let model = self.dsh_sessions.iter().find(|s| s.id == session_id).and_then(|s| s.model.clone());
        let tx = self.tx.clone();
        let summary = self.dsh_sessions.iter().find(|s| s.id == session_id).cloned();
        let _ = summary;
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

    fn cancel_dsh(&mut self) {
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
        self.dsh_run_state.running = false;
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
        self.toast(ToastLevel::Info, "已请求取消当前 DSH 回合");
    }

    fn send_dsh(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if !matches!(self.dsh_status, DshConnStatus::Connected) || self.dsh_client.is_none() {
            self.open_login();
            self.toast(ToastLevel::Warn, "请先登录在线 DSH");
            return;
        }
        if self.dsh_polling {
            self.toast(ToastLevel::Warn, "DSH 正在运行中：按 Esc 取消或稍候");
            return;
        }
        let Some(client) = self.dsh_client.clone() else { return };
        let cwd = {
            let c = self.config.dsh.default_cwd.trim();
            (!c.is_empty()).then(|| c.to_string())
        };
        let selected_model = self.dsh_selected_model.clone();
        let catalog_default = self.dsh_catalog.as_ref().and_then(|c| c.default_selection());
        let existing = self.dsh_active_session.clone();
        let poll_interval = Duration::from_millis(self.config.dsh.poll_interval_ms.clamp(100, 5000));
        let wait_timeout = Duration::from_secs(self.config.dsh.wait_timeout_secs.clamp(30, 7200));

        self.dsh_turn_seq += 1;
        let turn_seq = self.dsh_turn_seq;
        self.dsh_polling = true;
        self.dsh_run_state = DshRunState { running: true, ..Default::default() };
        self.dsh_messages.push(Message::user(text.clone()));
        self.scroll = 0;

        let tx = self.tx.clone();
        let handle = tokio::spawn(async move {
            let sid = match existing {
                Some(sid) => sid,
                None => match client.create_session(cwd.as_deref()).await {
                    Ok(created) => {
                        let sid = created.session_id.clone();
                        let _ = tx.send(AppEvent::DshSessionCreated { session_id: sid.clone() });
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
            let update_tx = tx.clone();
            let update_sid = sid.clone();
            let result = client
                .run_prompt_turn(&sid, &text, poll_interval, wait_timeout, move |update| {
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
        self.dsh_task = Some(handle);
    }

    fn new_dsh_session(&mut self) -> bool {
        if self.dsh_polling {
            self.toast(ToastLevel::Warn, "DSH 正在运行中：请先按 Esc 取消");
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
        true
    }

    fn spawn_select_dsh_model(&mut self, selection: DshModelSelection) {
        let (Some(client), Some(sid)) = (self.dsh_client.clone(), self.dsh_active_session.clone()) else {
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.select_model(&sid, &selection).await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshSelectModelDone { result });
        });
    }

    // ───────────────────────────── 弹层与切换 ─────────────────────────────

    fn open_help(&mut self) {
        self.help_scroll = 0;
        self.overlay = Some(OverlayKind::Help);
    }

    pub fn open_strata_overlay(&mut self) {
        self.overlay = Some(OverlayKind::Strata);
    }

    fn open_dsh_overlay_or_login(&mut self) {
        if self.dsh_client.is_none() && self.dsh_account.is_none() {
            self.open_login();
        } else {
            self.overlay = Some(OverlayKind::Dsh);
            if matches!(self.dsh_status, DshConnStatus::Connected) {
                self.spawn_refresh_dsh_sessions();
            }
        }
    }

    pub fn toggle_backend(&mut self) {
        self.switch_backend(self.backend.other());
    }

    pub fn switch_backend(&mut self, kind: BackendKind) {
        if kind == self.backend {
            return;
        }
        match kind {
            BackendKind::Strata => {
                self.backend = BackendKind::Strata;
                self.scroll = 0;
                self.refresh_local_sessions();
                self.toast(ToastLevel::Info, "已切换到本地 Strata");
            }
            BackendKind::Dsh => {
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                    self.spawn_refresh_dsh_sessions();
                    self.toast(ToastLevel::Info, "已切换到在线 DSH");
                } else if let Some(account) = self.dsh_account.clone() {
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                    self.toast(ToastLevel::Info, "正在连接在线 DSH…");
                    self.spawn_dsh_connect(account, false);
                } else {
                    self.open_login();
                    self.toast(ToastLevel::Info, "请先登录在线 DSH");
                }
            }
        }
    }

    fn open_sessions_overlay(&mut self) {
        if self.backend == BackendKind::Dsh && matches!(self.dsh_status, DshConnStatus::Connected) {
            self.spawn_refresh_dsh_sessions();
        }
        self.rebuild_session_entries();
        let preferred = self
            .session_entries
            .iter()
            .position(|e| e.current)
            .or_else(|| self.session_entries.iter().position(|e| e.is_new))
            .unwrap_or(0);
        self.session_selected = preferred;
        self.session_scroll = 0;
        self.overlay = Some(OverlayKind::Sessions);
    }

    fn rebuild_session_entries(&mut self) {
        let mut entries = Vec::new();
        match self.backend {
            BackendKind::Strata => {
                let note = if self.local_generating {
                    "当前有回复在生成"
                } else {
                    "开始一段新的本地对话"
                };
                entries.push(SessionEntry {
                    is_new: true,
                    key: String::new(),
                    title: "＋ 新建本地会话".to_string(),
                    detail: note.to_string(),
                    current: false,
                });
                self.refresh_local_sessions();
                for meta in &self.local_sessions {
                    let mut detail = format!(
                        "{} · {} 条消息 · {}",
                        if meta.model.trim().is_empty() { "未记录模型" } else { meta.model.trim() },
                        meta.message_count,
                        relative_time(meta.updated_at)
                    );
                    if !meta.preview.is_empty() && meta.preview != meta.title {
                        detail.push_str(" · ");
                        detail.push_str(&truncate_display(&meta.preview, 36));
                    }
                    entries.push(SessionEntry {
                        is_new: false,
                        key: meta.id.clone(),
                        title: meta.title.clone(),
                        detail,
                        current: meta.id == self.local_session.id,
                    });
                }
            }
            BackendKind::Dsh => {
                if matches!(self.dsh_status, DshConnStatus::Connected) {
                    entries.push(SessionEntry {
                        is_new: true,
                        key: String::new(),
                        title: "＋ 新建 DSH 会话".to_string(),
                        detail: "发送第一条消息时在服务端创建".to_string(),
                        current: self.dsh_active_session.is_none(),
                    });
                    for s in &self.dsh_sessions {
                        let mut detail = String::new();
                        if let Some(cwd) = &s.cwd {
                            detail.push_str(&truncate_display(cwd, 28));
                            detail.push_str(" · ");
                        }
                        detail.push_str(&relative_time(s.updated_at));
                        if s.running {
                            detail.push_str(" · 运行中");
                        }
                        if let Some(m) = &s.model {
                            detail.push_str(" · ");
                            detail.push_str(&truncate_display(&m.display(), 32));
                        }
                        entries.push(SessionEntry {
                            is_new: false,
                            key: s.id.clone(),
                            title: s.title.clone(),
                            detail,
                            current: self.dsh_active_session.as_deref() == Some(s.id.as_str()),
                        });
                    }
                }
            }
        }
        self.session_entries = entries;
        if self.session_entries.is_empty() {
            self.session_selected = 0;
        } else if self.session_selected >= self.session_entries.len() {
            self.session_selected = self.session_entries.len() - 1;
        }
    }

    fn open_model_picker(&mut self) {
        self.picker_entries = self.build_picker_entries();
        if !self.picker_entries.iter().any(|e| !e.header) {
            self.toast(
                ToastLevel::Warn,
                match self.backend {
                    BackendKind::Strata => "没有可用的本地模型：请先启动 Strata 服务（F4），再按 P 刷新",
                    BackendKind::Dsh => "没有可用的 DSH 模型：请先登录并连接在线 DSH",
                },
            );
            return;
        }
        let index = self
            .picker_entries
            .iter()
            .position(|e| !e.header && e.current)
            .or_else(|| self.picker_entries.iter().position(|e| !e.header))
            .unwrap_or(0);
        self.picker_selected = index;
        self.picker_scroll = 0;
        self.overlay = Some(OverlayKind::Models);
    }

    fn build_picker_entries(&self) -> Vec<PickerEntry> {
        let mut entries = Vec::new();
        match self.backend {
            BackendKind::Strata => {
                entries.push(PickerEntry {
                    header: true,
                    title: "本地 Strata 模型".to_string(),
                    detail: String::new(),
                    selection: None,
                    current: false,
                });
                let current = self.effective_local_model();
                for id in self.local_model_options() {
                    let detail = match self.local_model_context(&id) {
                        Some(ctx) => format!("上下文 {ctx} tokens · 本地推理"),
                        None => "本地模型（服务未运行时可先选择）".to_string(),
                    };
                    let is_current = id == current;
                    entries.push(PickerEntry {
                        header: false,
                        title: id.clone(),
                        detail,
                        selection: Some(PickerSelection::Local { model: id }),
                        current: is_current,
                    });
                }
            }
            BackendKind::Dsh => {
                if let Some(catalog) = &self.dsh_catalog {
                    for group in &catalog.groups {
                        let header_title = if group.name == group.id {
                            group.id.clone()
                        } else {
                            format!("{}  ·  {}", group.name, group.id)
                        };
                        entries.push(PickerEntry {
                            header: true,
                            title: header_title,
                            detail: String::new(),
                            selection: None,
                            current: false,
                        });
                        for m in &group.models {
                            let mut detail = m.id.clone();
                            if let Some(desc) = &m.description {
                                detail.push_str(" · ");
                                detail.push_str(&truncate_display(desc, 54));
                            }
                            if !m.efforts.is_empty() {
                                detail.push_str(&format!(" · 思考档位: {}", m.efforts.join("/")));
                            }
                            let selection = DshModelSelection {
                                provider: group.id.clone(),
                                model: m.id.clone(),
                                reasoning_effort: m.default_effort.clone(),
                            };
                            let is_current = self
                                .dsh_selected_model
                                .as_ref()
                                .is_some_and(|s| s.provider == group.id && s.model == m.id);
                            entries.push(PickerEntry {
                                header: false,
                                title: format!("{}  [{}]", m.name, m.id),
                                detail,
                                selection: Some(PickerSelection::Dsh { selection }),
                                current: is_current,
                            });
                        }
                    }
                }
            }
        }
        entries
    }

    fn picker_move(&mut self, delta: isize) {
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

    fn apply_picker_selection(&mut self) {
        let Some(entry) = self.picker_entries.get(self.picker_selected).cloned() else { return };
        let Some(selection) = entry.selection else { return };
        self.overlay = None;
        match selection {
            PickerSelection::Local { model } => {
                self.selected_local_model = Some(model.clone());
                self.local_model_override = true;
                self.config.strata.model = model.clone();
                if !self.local_session.has_conversation() {
                    self.local_session.model = model.clone();
                }
                self.persist_config();
                self.toast(ToastLevel::Success, format!("本地模型已切换：{model}"));
            }
            PickerSelection::Dsh { selection } => {
                self.dsh_selected_model = Some(selection.clone());
                self.config.dsh.model = selection.to_config_string();
                self.persist_config();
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
        }
    }

    fn toggle_sidebar(&mut self) {
        self.show_sidebar = !self.show_sidebar;
        self.persist_config();
        self.toast(ToastLevel::Info, if self.show_sidebar { "侧栏已显示" } else { "侧栏已隐藏" });
    }

    fn toggle_reasoning(&mut self) {
        self.show_reasoning = !self.show_reasoning;
        self.persist_config();
        self.toast(ToastLevel::Info, if self.show_reasoning { "已显示思考过程" } else { "已隐藏思考过程" });
    }

    fn new_session(&mut self) {
        let ok = match self.backend {
            BackendKind::Strata => self.new_local_session(),
            BackendKind::Dsh => self.new_dsh_session(),
        };
        if ok {
            self.overlay = None;
            self.toast(ToastLevel::Info, "已新建会话");
        }
    }

    fn clear_current(&mut self) {
        match self.backend {
            BackendKind::Strata => self.clear_local(),
            BackendKind::Dsh => {
                if self.new_dsh_session() {
                    self.toast(ToastLevel::Success, "已开始新的 DSH 会话（服务端历史仍保留在 DSH Web 中）");
                }
            }
        }
    }

    // ───────────────────────────── 命令执行 ─────────────────────────────

    fn execute_command(&mut self, name: &str, args: &str) {
        match name {
            "help" => self.open_help(),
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
                    self.toggle_backend();
                } else if let Some(kind) = BackendKind::parse(arg) {
                    self.switch_backend(kind);
                } else {
                    self.toast(ToastLevel::Warn, "用法：/mode [strata|dsh]");
                }
            }
            "model" => self.open_model_picker(),
            "new" => self.new_session(),
            "sessions" => self.open_sessions_overlay(),
            "clear" => self.clear_current(),
            "reasoning" => self.toggle_reasoning(),
            "sidebar" => self.toggle_sidebar(),
            "theme" => {
                self.theme = self.theme.next();
                self.persist_config();
                self.toast(ToastLevel::Info, format!("主题：{}", self.theme.label()));
            }
            "quit" => self.should_quit = true,
            _ => self.toast(ToastLevel::Warn, format!("未知命令：/{name}")),
        }
    }

    fn report_status(&mut self) {
        let mut lines = Vec::new();
        lines.push("MT 状态".to_string());
        lines.push(format!("• 当前后端：{}", self.backend.label()));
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
                self.active_model_label_dsh()
            ));
        } else {
            lines.push("• 在线 DSH：未登录（/login）".to_string());
        }
        lines.push(format!(
            "• 当前会话：{}（{}）",
            self.active_title(),
            match self.backend {
                BackendKind::Strata => format!("{} 条消息", self.local_session.messages.len()),
                BackendKind::Dsh =>
                    format!("{} 条消息（远端会话 {}）", self.dsh_messages.len(), self.active_session_label()),
            }
        ));
        let text = lines.join("\n");
        match self.backend {
            BackendKind::Strata => self.local_session.messages.push(Message::system(text)),
            BackendKind::Dsh => self.dsh_messages.push(Message::system(text)),
        }
        self.scroll = 0;
        self.toast(ToastLevel::Info, "状态已写入当前会话");
    }

    fn active_model_label_dsh(&self) -> String {
        self.dsh_selected_model.as_ref().map(|m| m.display()).unwrap_or_else(|| "默认".to_string())
    }

    // ───────────────────────────── 键盘处理 ─────────────────────────────

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if let Some(overlay) = self.overlay {
            match overlay {
                OverlayKind::Help => self.handle_help_key(key),
                OverlayKind::Login => self.handle_login_key(key),
                OverlayKind::Strata => self.handle_strata_overlay_key(key),
                OverlayKind::Sessions => self.handle_sessions_key(key),
                OverlayKind::Models => self.handle_models_key(key),
                OverlayKind::Dsh => self.handle_dsh_overlay_key(key),
            }
            return;
        }
        match key.code {
            KeyCode::F(1) => {
                self.open_help();
                return;
            }
            KeyCode::F(2) => {
                self.toggle_backend();
                return;
            }
            KeyCode::F(3) => {
                self.open_sessions_overlay();
                return;
            }
            KeyCode::F(4) => {
                self.open_strata_overlay();
                return;
            }
            KeyCode::F(5) => {
                self.open_model_picker();
                return;
            }
            KeyCode::F(6) => {
                self.open_dsh_overlay_or_login();
                return;
            }
            _ => {}
        }
        self.handle_editor_key(key);
    }

    pub fn handle_paste(&mut self, text: &str) {
        if let Some(OverlayKind::Login) = self.overlay {
            if !self.login_form.submitting
                && let Some(field) = self.login_form.fields.get_mut(self.login_form.focus)
            {
                field.insert_str(text);
            }
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        self.editor.insert_str(text);
        self.menu_selected = 0;
    }

    fn handle_editor_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter => {
                if shift || alt {
                    self.editor.insert_newline();
                    self.menu_selected = 0;
                } else {
                    self.handle_enter();
                }
            }
            KeyCode::Char('j') if ctrl => {
                self.editor.insert_newline();
                self.menu_selected = 0;
            }
            KeyCode::Char('c') if ctrl => self.handle_ctrl_c(),
            KeyCode::Char('q') if ctrl => self.should_quit = true,
            KeyCode::Char('d') if ctrl => {
                if self.editor.is_empty() && !self.active_generating() {
                    self.should_quit = true;
                } else if self.editor.delete() {
                    self.menu_selected = 0;
                }
            }
            KeyCode::Char('u') if ctrl => {
                self.editor.kill_to_start();
                self.menu_selected = 0;
            }
            KeyCode::Char('k') if ctrl => {
                self.editor.kill_to_end();
                self.menu_selected = 0;
            }
            KeyCode::Char('w') if ctrl => {
                self.editor.delete_word_back();
                self.menu_selected = 0;
            }
            KeyCode::Char('a') if ctrl => self.editor.home(),
            KeyCode::Char('e') if ctrl => self.editor.end(),
            KeyCode::Char('l') if ctrl => self.needs_clear = true,
            KeyCode::Char('b') if ctrl => self.toggle_sidebar(),
            KeyCode::Char('o') if ctrl => self.toggle_reasoning(),
            KeyCode::Char('p') if ctrl => {
                self.editor.set_text("/");
                self.menu_selected = 0;
            }
            KeyCode::Char('h') if ctrl => {
                self.editor.backspace();
                self.menu_selected = 0;
            }
            KeyCode::Char(_) if ctrl || alt => {}
            KeyCode::Char(c) => {
                if c == '?' && self.editor.is_empty() {
                    self.open_help();
                } else {
                    self.editor.insert_char(c);
                    self.menu_selected = 0;
                }
            }
            KeyCode::Tab => self.handle_tab(),
            KeyCode::Backspace => {
                self.editor.backspace();
                self.menu_selected = 0;
            }
            KeyCode::Delete => {
                self.editor.delete();
                self.menu_selected = 0;
            }
            KeyCode::Left => {
                if ctrl {
                    self.editor.move_word_left();
                } else {
                    self.editor.move_left();
                }
            }
            KeyCode::Right => {
                if ctrl {
                    self.editor.move_word_right();
                } else {
                    self.editor.move_right();
                }
            }
            KeyCode::Home => {
                if ctrl {
                    self.scroll = 1_000_000;
                } else {
                    self.editor.home();
                }
            }
            KeyCode::End => {
                if ctrl {
                    self.scroll = 0;
                } else {
                    self.editor.end();
                }
            }
            KeyCode::Up => self.handle_editor_up(),
            KeyCode::Down => self.handle_editor_down(),
            KeyCode::PageUp => self.scroll_up(10),
            KeyCode::PageDown => self.scroll_down(10),
            KeyCode::Esc => self.handle_escape(),
            _ => {}
        }
    }

    fn handle_enter(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() && self.editor.text.starts_with('/') {
            let idx = self.menu_selected.min(matches.len() - 1);
            let name = matches[idx].name.to_string();
            let raw = self.editor.take();
            self.push_history(&raw);
            self.menu_selected = 0;
            self.execute_command(&name, "");
            return;
        }
        let raw = self.editor.text.trim().to_string();
        if raw.is_empty() {
            return;
        }
        if let Some(rest) = raw.strip_prefix('/') {
            let (name, args) = match rest.split_once(char::is_whitespace) {
                Some((n, a)) => (n, a.trim()),
                None => (rest, ""),
            };
            if find_command(name).is_some() {
                let raw = self.editor.take();
                self.push_history(&raw);
                self.menu_selected = 0;
                self.execute_command(name, args);
                return;
            }
        }
        if self.active_generating() {
            self.toast(ToastLevel::Warn, "正在生成中：按 Esc 取消，或等待完成后再发送");
            return;
        }
        let raw = self.editor.take();
        self.push_history(&raw);
        self.menu_selected = 0;
        self.scroll = 0;
        let text = raw.trim().to_string();
        match self.backend {
            BackendKind::Strata => self.send_local(text),
            BackendKind::Dsh => self.send_dsh(text),
        }
    }

    fn push_history(&mut self, text: &str) {
        self.editor.push_history(text);
        let _ = save_history(&self.paths.history_file(), &self.editor.history);
    }

    fn handle_tab(&mut self) {
        let matches = command_matches(&self.editor.text);
        if matches.is_empty() {
            return;
        }
        let idx = self.menu_selected.min(matches.len() - 1);
        let name = matches[idx].name;
        self.editor.set_text(format!("/{name} "));
        self.menu_selected = 0;
    }

    fn handle_editor_up(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() {
            self.menu_selected = self.menu_selected.saturating_sub(1);
        } else if !self.editor.text.contains('\n') || self.editor.hist_pos.is_some() {
            self.editor.history_prev();
        }
    }

    fn handle_editor_down(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() {
            let max = matches.len().saturating_sub(1);
            self.menu_selected = (self.menu_selected + 1).min(max);
        } else if !self.editor.text.contains('\n') || self.editor.hist_pos.is_some() {
            self.editor.history_next();
        }
    }

    pub fn menu_matches(&self) -> Vec<&'static CommandSpec> {
        command_matches(&self.editor.text)
    }

    fn scroll_up(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_add(lines).min(1_000_000);
    }

    fn scroll_down(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_sub(lines);
    }

    fn handle_escape(&mut self) {
        if self.backend == BackendKind::Strata && self.local_generating {
            self.cancel_local();
            return;
        }
        if self.backend == BackendKind::Dsh && self.dsh_polling {
            self.cancel_dsh();
            return;
        }
        if !self.editor.is_empty() {
            self.editor.clear();
            self.menu_selected = 0;
        }
    }

    fn handle_ctrl_c(&mut self) {
        if self.active_generating() {
            match self.backend {
                BackendKind::Strata => self.cancel_local(),
                BackendKind::Dsh => self.cancel_dsh(),
            }
            self.last_ctrl_c = None;
            return;
        }
        if !self.editor.is_empty() {
            self.editor.clear();
            self.menu_selected = 0;
            self.last_ctrl_c = None;
            return;
        }
        let now = Instant::now();
        if self.last_ctrl_c.is_some_and(|t| now.duration_since(t) <= Duration::from_millis(1500)) {
            self.should_quit = true;
        } else {
            self.last_ctrl_c = Some(now);
            self.toast(ToastLevel::Info, "再按一次 Ctrl+C 退出 MT（Ctrl+Q 立即退出）");
        }
    }

    fn handle_help_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::F(1) => self.overlay = None,
            KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => self.help_scroll = self.help_scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.help_scroll = self.help_scroll.saturating_add(1),
            KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(8),
            KeyCode::PageDown => self.help_scroll = self.help_scroll.saturating_add(8),
            KeyCode::Home => self.help_scroll = 0,
            _ => {}
        }
    }

    fn handle_login_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                if !self.login_form.submitting {
                    self.overlay = None;
                    self.login_form.error = None;
                }
            }
            KeyCode::Char('c') if ctrl => {
                if !self.login_form.submitting {
                    self.overlay = None;
                    self.login_form.error = None;
                }
            }
            _ if self.login_form.submitting => {}
            KeyCode::Tab | KeyCode::Down => {
                let len = self.login_form.fields.len();
                self.login_form.focus = (self.login_form.focus + 1) % len;
            }
            KeyCode::BackTab | KeyCode::Up => {
                let len = self.login_form.fields.len();
                self.login_form.focus = (self.login_form.focus + len - 1) % len;
            }
            KeyCode::Enter => self.submit_login(),
            KeyCode::Backspace => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.backspace();
                }
            }
            KeyCode::Delete => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.delete();
                }
            }
            KeyCode::Left => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.left();
                }
            }
            KeyCode::Right => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.right();
                }
            }
            KeyCode::Home => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.home();
                }
            }
            KeyCode::End => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.end();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.clear();
                }
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.insert_char(c);
                }
            }
            _ => {}
        }
    }

    fn handle_strata_overlay_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = None,
            KeyCode::Char('s') | KeyCode::Char('S') => self.start_strata_op(StrataOp::Start),
            KeyCode::Char('x') | KeyCode::Char('X') => self.start_strata_op(StrataOp::Stop),
            KeyCode::Char('r') | KeyCode::Char('R') => self.start_strata_op(StrataOp::Restart),
            KeyCode::Char('v') | KeyCode::Char('V') => self.start_strata_op(StrataOp::Verify),
            KeyCode::Char('p') | KeyCode::Char('P') => self.spawn_strata_probe(),
            _ => {}
        }
    }

    fn handle_sessions_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.session_selected = self.session_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.session_selected + 1 < self.session_entries.len() {
                    self.session_selected += 1;
                }
            }
            KeyCode::PageUp => self.session_selected = self.session_selected.saturating_sub(6),
            KeyCode::PageDown => {
                if !self.session_entries.is_empty() {
                    self.session_selected = (self.session_selected + 6).min(self.session_entries.len() - 1);
                }
            }
            KeyCode::Enter => {
                let Some(entry) = self.session_entries.get(self.session_selected).cloned() else { return };
                if entry.is_new {
                    self.new_session();
                } else {
                    match self.backend {
                        BackendKind::Strata => self.load_local_session(&entry.key),
                        BackendKind::Dsh => {
                            self.overlay = None;
                            self.spawn_load_dsh_session(entry.key);
                        }
                    }
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if self.backend == BackendKind::Dsh {
                    if matches!(self.dsh_status, DshConnStatus::Connected) {
                        self.spawn_refresh_dsh_sessions();
                        self.toast(ToastLevel::Info, "正在刷新 DSH 会话…");
                    } else {
                        self.toast(ToastLevel::Warn, "尚未连接在线 DSH");
                    }
                } else {
                    self.rebuild_session_entries();
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => self.new_session(),
            _ => {}
        }
    }

    fn handle_models_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => self.picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => self.picker_move(1),
            KeyCode::PageUp => self.picker_move(-8),
            KeyCode::PageDown => self.picker_move(8),
            KeyCode::Enter => self.apply_picker_selection(),
            _ => {}
        }
    }

    fn handle_dsh_overlay_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if let Some(account) = self.dsh_account.clone() {
                    self.toast(ToastLevel::Info, "正在重新连接在线 DSH…");
                    self.spawn_dsh_connect(account, false);
                } else {
                    self.open_login();
                }
            }
            KeyCode::Char('l') | KeyCode::Char('L') => self.open_login(),
            KeyCode::Char('o') | KeyCode::Char('O') => self.logout_dsh(),
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.toast(ToastLevel::Info, "正在刷新 DSH 会话…");
                } else {
                    self.toast(ToastLevel::Warn, "尚未连接在线 DSH");
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.overlay = None;
                self.new_dsh_session();
            }
            _ => {}
        }
    }

    // ───────────────────────────── 事件处理 ─────────────────────────────

    pub fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::StrataInit { discovery, status } => {
                self.strata = discovery;
                self.apply_strata_status(status, false);
                self.strata_probing = false;
                if !self.strata_status.reachable
                    && self.config.strata.auto_start
                    && !self.auto_start_attempted
                {
                    self.auto_start_attempted = true;
                    if self.strata.has_profile() && self.strata.cli_installed {
                        self.toast(ToastLevel::Info, "按配置自动启动本地 Strata 运行时…");
                        self.start_strata_op(StrataOp::Start);
                    }
                }
            }
            AppEvent::StrataProbed(status) => {
                let was_probing = self.strata_probing;
                let _ = was_probing;
                self.apply_strata_status(status, true);
            }
            AppEvent::StrataOpDone { op, result } => {
                self.strata_busy = false;
                match result {
                    Ok(msg) => {
                        self.toast(ToastLevel::Success, msg.clone());
                        self.strata_op_msg = Some((msg, false));
                    }
                    Err(err) => {
                        self.toast(ToastLevel::Error, err.clone());
                        self.strata_op_msg = Some((err, true));
                        if op == StrataOp::Stop && self.strata_status.reachable {
                            // 等待探测结果确认最终状态
                        }
                        if !self.strata_status.reachable {
                            self.strata_lifecycle = StrataLifecycle::Stopped;
                        }
                    }
                }
                self.spawn_strata_probe();
            }
            AppEvent::LocalStream { seq, session_id, assistant_id, item } => {
                if seq != self.local_seq || session_id != self.local_session.id {
                    return;
                }
                if let Some(msg) = self.local_session.messages.iter_mut().find(|m| m.id == assistant_id) {
                    match item {
                        ChatStreamItem::Content(c) => msg.content.push_str(&c),
                        ChatStreamItem::Reasoning(r) => {
                            msg.reasoning.get_or_insert_with(String::new).push_str(&r);
                        }
                        ChatStreamItem::Usage { prompt_tokens, completion_tokens, total_tokens } => {
                            let stats = msg.stats.get_or_insert_with(MessageStats::default);
                            stats.prompt_tokens = prompt_tokens;
                            stats.completion_tokens = completion_tokens;
                            stats.total_tokens = total_tokens;
                        }
                    }
                }
            }
            AppEvent::LocalDone { seq, session_id, assistant_id, result } => {
                if seq != self.local_seq || session_id != self.local_session.id {
                    return;
                }
                self.local_generating = false;
                self.local_task = None;
                let mut error_toast: Option<String> = None;
                let mut new_tps: Option<f64> = None;
                if let Some(msg) = self.local_session.messages.iter_mut().find(|m| m.id == assistant_id) {
                    msg.pending = false;
                    match result {
                        Ok(outcome) => {
                            let secs = outcome.elapsed_ms as f64 / 1000.0;
                            let tps = outcome
                                .usage
                                .completion_tokens
                                .map(|c| if secs > 0.0 { c as f64 / secs } else { 0.0 })
                                .filter(|v| *v > 0.0);
                            let total = outcome.usage.total_tokens.or_else(|| {
                                match (outcome.usage.prompt_tokens, outcome.usage.completion_tokens) {
                                    (Some(p), Some(c)) => Some(p + c),
                                    _ => None,
                                }
                            });
                            msg.stats = Some(MessageStats {
                                prompt_tokens: outcome.usage.prompt_tokens,
                                completion_tokens: outcome.usage.completion_tokens,
                                total_tokens: total,
                                tok_per_sec: tps,
                                elapsed_ms: Some(outcome.elapsed_ms),
                            });
                            if msg.content.trim().is_empty()
                                && msg.reasoning.as_deref().unwrap_or("").trim().is_empty()
                            {
                                msg.content = "（模型没有返回内容）".to_string();
                            }
                            msg.error = None;
                            new_tps = tps;
                        }
                        Err(err) => {
                            msg.error = Some(err.clone());
                            error_toast = Some(err);
                        }
                    }
                }
                if let Some(tps) = new_tps {
                    self.last_tps = Some(tps);
                }
                if let Some(err) = error_toast {
                    self.toast(ToastLevel::Error, format!("本地生成失败：{err}"));
                }
                self.local_session.touch();
                self.save_local_session();
            }
            AppEvent::DshConnected { seq, client, account, sessions, catalog, verify } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                let was_login = self.login_in_progress;
                self.login_in_progress = false;
                self.login_form.submitting = false;
                self.login_form.error = None;
                self.dsh_client = Some(client);
                self.dsh_account = Some(account.clone());
                self.dsh_status = DshConnStatus::Connected;
                self.dsh_sessions = sessions;
                self.dsh_catalog = Some(catalog.clone());
                if let Err(e) = save_account(&self.paths.credentials_file(), &account) {
                    self.toast(ToastLevel::Warn, format!("保存 DSH 凭据失败：{e}"));
                }
                // 决定当前选中的模型：配置指定优先，其次目录默认
                let configured = DshModelSelection::parse_config(&self.config.dsh.model);
                let chosen = match configured {
                    Some(sel) if catalog.find(&sel.provider, &sel.model).is_some() => Some(sel),
                    _ => catalog.default_selection(),
                };
                self.dsh_selected_model = chosen;
                if was_login {
                    self.overlay = None;
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                }
                // 重新连接后尽量恢复之前选中的会话
                if let Some(active) = self.dsh_active_session.clone() {
                    if self.dsh_sessions.iter().any(|s| s.id == active) {
                        self.spawn_load_dsh_session(active);
                    } else {
                        self.dsh_active_session = None;
                        self.dsh_title = None;
                        self.dsh_messages.clear();
                        self.dsh_run_state = DshRunState::default();
                    }
                }
                self.toast(
                    ToastLevel::Success,
                    format!(
                        "已连接在线 DSH（{}）：{} 个会话，{} 个模型",
                        display_authority(&account.url),
                        verify.session_count,
                        verify.model_count
                    ),
                );
            }
            AppEvent::DshConnectFailed { seq, error } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                self.handle_dsh_connect_failed(seq, error);
            }
            AppEvent::DshSessionsRefreshed(result) => match result {
                Ok(sessions) => {
                    self.dsh_sessions = sessions;
                    if let Some(active) = &self.dsh_active_session
                        && let Some(found) = self.dsh_sessions.iter().find(|s| &s.id == active)
                    {
                        self.dsh_title = Some(found.title.clone());
                    }
                    if self.overlay == Some(OverlayKind::Sessions) && self.backend == BackendKind::Dsh {
                        let selected_key =
                            self.session_entries.get(self.session_selected).map(|e| e.key.clone());
                        self.rebuild_session_entries();
                        if let Some(key) = selected_key
                            && let Some(pos) = self.session_entries.iter().position(|e| e.key == key)
                        {
                            self.session_selected = pos;
                        }
                    }
                }
                Err(e) => {
                    if self.dsh_client.is_some() {
                        self.toast(ToastLevel::Warn, format!("刷新 DSH 会话失败：{e}"));
                    }
                }
            },
            AppEvent::DshLoaded { loaded, title, model } => {
                if self.dsh_active_session.as_deref() != Some(loaded.session_id.as_str()) {
                    return;
                }
                self.dsh_loading_session = false;
                self.dsh_messages = loaded.messages;
                self.dsh_run_state = loaded.state;
                self.dsh_polling = false;
                if let Some(t) = title {
                    self.dsh_title = Some(t);
                }
                if let Some(sel) = model
                    && self.dsh_catalog.as_ref().is_some_and(|c| c.find(&sel.provider, &sel.model).is_some())
                {
                    self.dsh_selected_model = Some(sel);
                }
                self.scroll = 0;
            }
            AppEvent::DshLoadFailed(error) => {
                self.dsh_loading_session = false;
                self.dsh_polling = false;
                self.dsh_messages.push(Message::system(format!("载入 DSH 会话失败：{error}")));
                self.toast(ToastLevel::Error, format!("载入 DSH 会话失败：{error}"));
            }
            AppEvent::DshSessionCreated { session_id } => {
                self.dsh_active_session = Some(session_id);
                self.dsh_title = None;
                self.dsh_run_state = DshRunState::default();
                self.dsh_loading_session = false;
            }
            AppEvent::DshTurnUpdate { turn_seq, session_id, update } => {
                if turn_seq != self.dsh_turn_seq
                    || self.dsh_active_session.as_deref() != Some(session_id.as_str())
                {
                    return;
                }
                let had_pending = !self.dsh_run_state.pending_input.is_empty();
                self.dsh_messages = update.messages;
                self.dsh_run_state = update.state;
                if !had_pending && !self.dsh_run_state.pending_input.is_empty() {
                    self.toast(
                        ToastLevel::Warn,
                        "DSH 正在等待审批/输入：请在 DSH Web 中处理，或按 Esc 取消本次回合",
                    );
                }
                if update.finished {
                    self.dsh_polling = false;
                }
            }
            AppEvent::DshTurnFinished { turn_seq, session_id, result, sessions } => {
                if turn_seq != self.dsh_turn_seq {
                    return;
                }
                let is_current =
                    session_id.is_empty() || self.dsh_active_session.as_deref() == Some(session_id.as_str());
                if !is_current {
                    return;
                }
                self.dsh_polling = false;
                self.dsh_task = None;
                if let Err(error) = result {
                    self.dsh_messages.push(Message::system(format!("DSH 回合失败：{error}")));
                    self.toast(ToastLevel::Error, format!("DSH 回合失败：{error}"));
                }
                if let Some(Ok(list)) = sessions.clone() {
                    self.dsh_sessions = list;
                    if let Some(active) = &self.dsh_active_session
                        && let Some(found) = self.dsh_sessions.iter().find(|s| &s.id == active)
                    {
                        self.dsh_title = Some(found.title.clone());
                    }
                } else if let Some(Err(e)) = sessions {
                    if self.dsh_client.is_some() {
                        self.toast(ToastLevel::Warn, format!("刷新 DSH 会话失败：{e}"));
                    }
                    self.spawn_refresh_dsh_sessions();
                }
                if self.overlay == Some(OverlayKind::Sessions) && self.backend == BackendKind::Dsh {
                    let selected_key = self.session_entries.get(self.session_selected).map(|e| e.key.clone());
                    self.rebuild_session_entries();
                    if let Some(key) = selected_key
                        && let Some(pos) = self.session_entries.iter().position(|e| e.key == key)
                    {
                        self.session_selected = pos;
                    }
                }
            }
            AppEvent::DshSelectModelDone { result } => match result {
                Ok(sel) => self.toast(ToastLevel::Success, format!("DSH 会话模型已切换：{}", sel.display())),
                Err(e) => self.toast(ToastLevel::Error, format!("切换 DSH 模型失败：{e}")),
            },
            AppEvent::DshCancelDone { session_id, result } => {
                if self.dsh_active_session.as_deref() != Some(session_id.as_str()) {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        self.dsh_messages = loaded.messages;
                        self.dsh_messages.push(Message::system("已取消当前回合"));
                        self.dsh_run_state = loaded.state;
                        self.dsh_run_state.running = false;
                        self.dsh_polling = false;
                    }
                    Err(e) => {
                        self.dsh_messages.push(Message::system(format!("取消 DSH 回合失败：{e}")));
                        self.toast(ToastLevel::Error, format!("取消 DSH 回合失败：{e}"));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::{collapse_ws, take_chars};

    #[test]
    fn command_menu_matches_prefix_only_without_whitespace() {
        let all = command_matches("/");
        assert_eq!(all.len(), COMMANDS.len());
        let m = command_matches("/st");
        assert!(m.iter().any(|c| c.name == "start"));
        assert!(m.iter().all(|c| c.name.starts_with("st")));
        assert!(command_matches("/mode dsh").is_empty());
        assert!(command_matches("hello").is_empty());
        assert!(find_command("help").is_some());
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
    fn truncation_helper_used_for_status() {
        let t = collapse_ws("a\n b   c");
        assert_eq!(t, "a b c");
        let s = take_chars("abcdef", 3);
        assert_eq!(s, "abc");
    }
}
