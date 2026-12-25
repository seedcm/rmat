//! F2 服务设置：统一整合原 F2 历史、F3 用量、F4 模型选择、F5 权限、F6 控制台。
//!
//! 层级：服务列表（Tab 本地/在线） → 服务设置与自动发现的模型列表 → 模型设置与详细信息。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::local_services::LocalServiceFormField;
use super::*;
use crate::app::keys::edit_buffer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServicesTab {
    Local,
    Online,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServicesLevel {
    List,
    Service,
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceTarget {
    Local(String),
    LocalDisk,
    Dsh,
    OnlineProvider(String),
}

impl ServiceTarget {
    pub fn tab(&self) -> ServicesTab {
        match self {
            ServiceTarget::Local(_) | ServiceTarget::LocalDisk => ServicesTab::Local,
            ServiceTarget::Dsh | ServiceTarget::OnlineProvider(_) => ServicesTab::Online,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServicesPendingReturn {
    Service(ServiceTarget),
    OnlineList,
}

#[derive(Debug, Clone)]
pub struct OnlineServiceEntry {
    pub id: String,
    pub name: String,
    pub kind_label: &'static str,
    pub base_url: String,
    pub status: String,
    pub running: bool,
    pub configured: bool,
    pub models_count: usize,
    pub current_model: String,
    pub key_hint: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub enum ServiceRowAction {
    Header,
    Hint,
    LocalConfig,
    LocalStart,
    LocalStop,
    LocalRestart,
    LocalVerify,
    LocalDownload,
    LocalRefresh,
    DiskRescan,
    DiskModel(usize),
    OnlineProviderConfig,
    OnlineProbe,
    OnlineDeepSeekKey,
    OnlineWebLogin,
    DshEditLogin,
    DshLocalConnect,
    DshWebLogin,
    DshReconnect,
    DshLogout,
    DshRefresh,
    DshNewSession,
    DshAccountCheck,
    OpenModel(Box<DetectedModel>),
}

impl ServiceRowAction {
    pub fn selectable(&self) -> bool {
        !matches!(self, ServiceRowAction::Header | ServiceRowAction::Hint)
    }
}

#[derive(Debug, Clone)]
pub struct ServicePanelRow {
    pub action: ServiceRowAction,
    pub label: String,
    pub value: String,
    pub hint: String,
}

#[derive(Debug, Clone)]
pub enum ModelRowAction {
    Header,
    Hint,
    Activate,
    StartService,
    StopService,
    RestartService,
    RefreshService,
    Param(usize),
    DshEffort,
    Permission(usize),
    History,
    RefreshUsage,
    ChangeModel,
}

impl ModelRowAction {
    pub fn selectable(&self) -> bool {
        !matches!(self, ModelRowAction::Header | ModelRowAction::Hint)
    }
}

#[derive(Debug, Clone)]
pub struct ModelPanelRow {
    pub action: ModelRowAction,
    pub label: String,
    pub value: String,
    pub hint: String,
}

pub struct OnlineProviderEditorForm {
    pub provider_id: String,
    pub title: String,
    pub fields: Vec<LocalServiceFormField>,
    pub focus: usize,
    pub error: Option<String>,
}

pub struct ServiceModelSearchState {
    pub service_id: String,
    pub service_name: String,
    pub query: InputEditor,
    pub results: Vec<String>,
    pub selected: usize,
    pub scroll: usize,
    pub focus_results: bool,
    pub searching: bool,
    pub status: String,
    pub error: Option<String>,
    pub seq: u64,
}

fn row_header(title: impl Into<String>) -> ServicePanelRow {
    ServicePanelRow {
        action: ServiceRowAction::Header,
        label: title.into(),
        value: String::new(),
        hint: String::new(),
    }
}

fn row_hint(text: impl Into<String>) -> ServicePanelRow {
    ServicePanelRow {
        action: ServiceRowAction::Hint,
        label: text.into(),
        value: String::new(),
        hint: String::new(),
    }
}

fn setting_row(
    action: ServiceRowAction,
    label: impl Into<String>,
    value: impl Into<String>,
    hint: impl Into<String>,
) -> ServicePanelRow {
    ServicePanelRow { action, label: label.into(), value: value.into(), hint: hint.into() }
}

fn model_header(title: impl Into<String>) -> ModelPanelRow {
    ModelPanelRow {
        action: ModelRowAction::Header,
        label: title.into(),
        value: String::new(),
        hint: String::new(),
    }
}

fn model_hint(text: impl Into<String>) -> ModelPanelRow {
    ModelPanelRow {
        action: ModelRowAction::Hint,
        label: text.into(),
        value: String::new(),
        hint: String::new(),
    }
}

fn model_row(
    action: ModelRowAction,
    label: impl Into<String>,
    value: impl Into<String>,
    hint: impl Into<String>,
) -> ModelPanelRow {
    ModelPanelRow { action, label: label.into(), value: value.into(), hint: hint.into() }
}

impl App {
    pub(crate) fn open_services_overlay(&mut self) {
        self.open_services_overlay_inner(None);
    }

    pub(crate) fn open_services_overlay_at(&mut self, target: ServiceTarget) {
        self.open_services_overlay_inner(Some(target));
    }

    fn open_services_overlay_inner(&mut self, target: Option<ServiceTarget>) {
        self.refresh_local_services();
        self.spawn_local_disk_scan();
        if !self.providers_probing {
            self.spawn_providers_discover();
        }
        if !self.strata_probing && !self.strata_busy {
            self.spawn_strata_probe();
        }
        if tokio::runtime::Handle::try_current().is_ok()
            && self.dsh_client.is_some()
            && matches!(self.dsh_status, DshConnStatus::Connected)
        {
            self.spawn_refresh_dsh_sessions();
            self.spawn_dsh_account_refresh();
        }
        self.services_pending_return = None;
        self.permissions_editor = None;
        self.services_model_selected = 0;
        self.services_model_scroll = 0;
        self.services_service_selected = 0;
        self.services_service_scroll = 0;
        if let Some(target) = target {
            self.services_tab = target.tab();
            self.services_level = ServicesLevel::Service;
            self.services_service = Some(target);
            self.sync_services_selection_to_service();
        } else {
            self.services_tab = ServicesTab::Local;
            self.services_level = ServicesLevel::List;
            self.services_service = None;
            self.services_selected = self.initial_services_selection(ServicesTab::Local);
            self.local_service_selected = self
                .local_services
                .iter()
                .position(|s| s.id == self.backend.service_id().unwrap_or(""))
                .unwrap_or(0);
        }
        self.services_scroll = 0;
        self.services_model = None;
        self.overlay = Some(OverlayKind::Services);
    }

    fn initial_services_selection(&self, tab: ServicesTab) -> usize {
        match tab {
            ServicesTab::Local => self.local_services.iter().position(|s| s.active_backend).unwrap_or(0),
            ServicesTab::Online => self.online_service_entries().iter().position(|e| e.running).unwrap_or(0),
        }
    }

    fn sync_services_selection_to_service(&mut self) {
        if let Some(target) = &self.services_service {
            match target {
                ServiceTarget::Local(id) => {
                    if let Some(pos) = self.local_services.iter().position(|s| &s.id == id) {
                        self.local_service_selected = pos;
                    }
                }
                ServiceTarget::Dsh => {
                    self.services_tab = ServicesTab::Online;
                }
                ServiceTarget::OnlineProvider(_) => {
                    self.services_tab = ServicesTab::Online;
                }
                ServiceTarget::LocalDisk => {}
            }
        }
    }

    pub(crate) fn services_sync_model_snapshot(&mut self) {
        let Some(cur) = self.services_model.clone() else { return };
        let models = self.detected_models();
        let found = models
            .iter()
            .find(|m| m.key == cur.key)
            .or_else(|| models.iter().find(|m| m.backend == cur.backend && m.model_id == cur.model_id))
            .or_else(|| match &cur.backend {
                BackendKind::Strata => {
                    let model = self.effective_local_model();
                    models.iter().find(|m| m.backend == BackendKind::Strata && m.model_id == model)
                }
                BackendKind::Provider(id) => {
                    let chosen = self.provider_choices.get(id);
                    models.iter().find(|m| {
                        m.backend == BackendKind::Provider(id.clone())
                            && chosen.is_some_and(|c| &m.model_id == c)
                    })
                }
                BackendKind::Dsh => models.iter().find(|m| m.backend == BackendKind::Dsh && m.active),
            })
            .cloned();
        if let Some(found) = found {
            self.services_model = Some(found);
        }
    }

    pub(crate) fn refresh_services_state(&mut self) {
        self.refresh_local_services();
        self.sync_services_selection_to_service();
        self.services_sync_model_snapshot();
    }

    pub(crate) fn handle_services_event_refresh(&mut self) {
        if self.overlay == Some(OverlayKind::Services) {
            self.refresh_services_state();
        }
    }

    // ── 服务列表数据 ────────────────────────────────────────────────

    pub(crate) fn online_service_entries(&self) -> Vec<OnlineServiceEntry> {
        let mut out: Vec<OnlineServiceEntry> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        // 在线 DSH
        let dsh_configured = self.dsh_account.is_some() || self.dsh_client.is_some();
        let dsh_connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        let dsh_models = self.detected_models().into_iter().filter(|m| m.backend == BackendKind::Dsh).count();
        let dsh_url = self
            .dsh_account
            .as_ref()
            .map(|a| a.display_url())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| (!self.config.dsh.url.trim().is_empty()).then(|| self.config.dsh.url.clone()))
            .unwrap_or_else(|| "未配置".to_string());
        let dsh_identity = if self.deepseek_account_check.is_logged_in() {
            format!(
                "DeepSeek 账号已登录（{}）",
                self.deepseek_account_check.identity().unwrap_or_else(|| "账号".into())
            )
        } else if let Some(account) = &self.dsh_account {
            if account.username.trim().is_empty() {
                "API 令牌 / 未登录账号".to_string()
            } else {
                format!("用户 {}", account.username)
            }
        } else {
            "未登录".to_string()
        };
        out.push(OnlineServiceEntry {
            id: "dsh".to_string(),
            name: "在线 DSH（DeepSeek Harness Web）".to_string(),
            kind_label: "在线 DSH",
            base_url: dsh_url,
            status: self.dsh_status.label().to_string(),
            running: dsh_connected,
            configured: dsh_configured,
            models_count: dsh_models,
            current_model: if self.backend == BackendKind::Dsh {
                self.active_model_label()
            } else {
                self.dsh_selected_model
                    .as_ref()
                    .map(DshModelSelection::display)
                    .unwrap_or_else(|| "未选择".to_string())
            },
            key_hint: dsh_identity,
            detail: format!(
                "会话 {} 个 · {} · {} 个模型",
                self.dsh_sessions.len(),
                if dsh_connected { "连接成功" } else { "可配置/连接" },
                dsh_models
            ),
        });
        seen.insert("dsh".to_string());
        // 配置的在线提供方 + 自动发现的环境在线提供方
        let mut ids: Vec<String> = Vec::new();
        for p in self.config.providers.iter().filter(|p| p.kind == ProviderKind::Online) {
            if !ids.contains(&p.id) {
                ids.push(p.id.clone());
            }
        }
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Online) {
            if !ids.contains(&p.id().to_string()) {
                ids.push(p.id().to_string());
            }
        }
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            let cfg_opt =
                self.config.providers.iter().find(|p| p.id == id && p.kind == ProviderKind::Online).cloned();
            let state = self.providers.iter().find(|p| p.id() == id).cloned();
            let Some(cfg) = cfg_opt.clone().or_else(|| state.as_ref().map(|s| s.config.clone())) else {
                continue;
            };
            let configured = cfg_opt.is_some();
            let reachable = state.as_ref().is_some_and(|s| s.reachable);
            let models_count =
                state.as_ref().map(|s| s.models.len()).filter(|n| *n > 0).unwrap_or(cfg.models.len());
            let current_model = state
                .as_ref()
                .and_then(|s| self.effective_provider_model(s))
                .or_else(|| self.provider_choices.get(&id).cloned())
                .or_else(|| (!cfg.default_model.trim().is_empty()).then(|| cfg.default_model.clone()))
                .unwrap_or_default();
            let balance = self.model_balance_label(&DetectedModel {
                key: format!("provider:{id}::{}", current_model),
                backend: BackendKind::Provider(id.clone()),
                provider_id: Some(id.clone()),
                model_id: current_model.clone(),
                name: current_model.clone(),
                local: false,
                active: false,
                available: reachable,
                status: String::new(),
                detail: String::new(),
                context_length: None,
                dsh_selection: None,
            });
            let status =
                state.as_ref().map(|s| s.status_line().to_string()).unwrap_or_else(|| "未检测".to_string());
            let key_hint = if !cfg.resolved_api_key().is_empty() {
                format!("API Key {}", cfg.masked_api_key())
            } else if !cfg.api_key_env.trim().is_empty() {
                format!("API Key 环境变量 {}", cfg.api_key_env.trim())
            } else {
                "API Key 未设置".to_string()
            };
            let detail = if reachable {
                format!("{} · {} 个模型 · {}", balance, models_count, cfg.base_url)
            } else if let Some(err) = state.as_ref().and_then(|s| s.error.clone()) {
                format!("不可用：{} · {}", truncate_display(&err, 36), cfg.base_url)
            } else {
                format!("未连接/不可用 · {}", cfg.base_url)
            };
            out.push(OnlineServiceEntry {
                id: id.clone(),
                name: cfg.effective_name(),
                kind_label: "在线提供方",
                base_url: cfg.base_url.clone(),
                status,
                running: reachable,
                configured,
                models_count,
                current_model,
                key_hint,
                detail,
            });
        }
        out
    }

    pub(crate) fn services_local_target(&self, index: usize) -> Option<ServiceTarget> {
        if index < self.local_services.len() {
            Some(ServiceTarget::Local(self.local_services[index].id.clone()))
        } else if index == self.local_services.len() {
            Some(ServiceTarget::LocalDisk)
        } else {
            None
        }
    }

    pub(crate) fn services_local_list_len(&self) -> usize {
        self.local_services.len() + 1
    }

    pub(crate) fn services_online_target(&self, index: usize) -> Option<ServiceTarget> {
        let entries = self.online_service_entries();
        if index < entries.len() {
            if index == 0 {
                Some(ServiceTarget::Dsh)
            } else {
                Some(ServiceTarget::OnlineProvider(entries[index].id.clone()))
            }
        } else {
            None
        }
    }

    pub(crate) fn services_online_list_len(&self) -> usize {
        self.online_service_entries().len() + 2
    }

    // ── 服务面板行构建（设置项 + 自动发现模型）────────────────────────

    pub(crate) fn service_panel_rows(&self, target: &ServiceTarget) -> Vec<ServicePanelRow> {
        match target {
            ServiceTarget::Local(id) => self.local_service_rows(id),
            ServiceTarget::LocalDisk => self.local_disk_rows(),
            ServiceTarget::Dsh => self.dsh_service_rows(),
            ServiceTarget::OnlineProvider(id) => self.online_provider_rows(id),
        }
    }

    fn local_service_rows(&self, id: &str) -> Vec<ServicePanelRow> {
        let Some(svc) = self.local_services.iter().find(|s| s.id == id).cloned() else {
            return vec![row_hint("本地服务不存在或尚未检测到；按 R 刷新服务列表")];
        };
        let mut rows = Vec::new();
        rows.push(row_header("服务配置（Enter 打开配置编辑）"));
        if svc.is_strata {
            let cfg = &self.config.strata;
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "Profile",
                if cfg.profile.trim().is_empty() { "(自动选择)" } else { cfg.profile.trim() },
                "strata profile 名称",
            ));
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "Base URL",
                if svc.base_url.trim().is_empty() { "(自动探测)" } else { svc.base_url.trim() },
                "本地 Strata 服务地址",
            ));
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "当前模型",
                if cfg.model.trim().is_empty() { svc.current_model.clone() } else { cfg.model.clone() },
                "Strata 默认/当前模型",
            ));
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "模型目录",
                if cfg.model_dir.trim().is_empty() { "(未设置)" } else { cfg.model_dir.trim() },
                "额外扫描的本地模型目录",
            ));
        } else {
            let cfg =
                self.config.providers.iter().find(|p| p.id == id && p.kind == ProviderKind::Local).cloned();
            let models = cfg.as_ref().map(|c| c.models.join(", ")).unwrap_or_default();
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "Base URL",
                svc.base_url.clone(),
                "OpenAI 兼容服务地址",
            ));
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "模型列表",
                if models.trim().is_empty() { "(由 /models 自动发现)" } else { models.as_str() },
                "配置模型（留空自动发现）",
            ));
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "默认模型",
                cfg.as_ref().map(|c| c.default_model.clone()).unwrap_or_else(|| svc.current_model.clone()),
                "当前默认模型",
            ));
            rows.push(setting_row(
                ServiceRowAction::LocalConfig,
                "模型目录",
                if svc.model_dir.trim().is_empty() { "(未设置)" } else { svc.model_dir.trim() },
                "实时硬盘本地模型监测附加目录",
            ));
        }
        rows.push(setting_row(
            ServiceRowAction::LocalConfig,
            "启动命令",
            if svc.start_command.trim().is_empty() { "(未配置)" } else { svc.start_command.trim() },
            "S 启动；Enter 打开配置",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalConfig,
            "停止命令",
            if svc.stop_command.trim().is_empty() {
                "(留空：停止 RMAT 启动记录的 PID)"
            } else {
                svc.stop_command.trim()
            },
            "X 停止；Enter 打开配置",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalConfig,
            "重启命令",
            if svc.restart_command.trim().is_empty() {
                "(留空：自动停止 + 启动)"
            } else {
                svc.restart_command.trim()
            },
            "T 重启；Enter 打开配置",
        ));
        let download_cmd = self.effective_download_command(id);
        rows.push(setting_row(
            ServiceRowAction::LocalConfig,
            "下载命令",
            if download_cmd.trim().is_empty() { "(未配置)" } else { download_cmd.as_str() },
            "在线模型查找/下载命令模板（{model} 占位符）",
        ));
        rows.push(row_header("服务操作"));
        rows.push(setting_row(
            ServiceRowAction::LocalStart,
            "启动服务",
            if svc.running { "运行中" } else { "未运行" },
            "Enter / S：执行启动命令或 strata runtime start",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalStop,
            "停止服务",
            if svc.running { "可停止" } else { "当前未运行" },
            "Enter / X：执行停止命令或停止记录的 PID",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalRestart,
            "重启服务",
            svc.state.clone(),
            "Enter / T：重启本地服务",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalVerify,
            "检测服务",
            if svc.cli_name.trim().is_empty() {
                "(无 CLI)".to_string()
            } else if svc.cli_available {
                format!("{} 可用", svc.cli_name)
            } else {
                format!("{} 未找到", svc.cli_name)
            },
            "Enter / V：探测 API、模型与运行状态",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalDownload,
            "查找并下载模型（在线）",
            if download_cmd.trim().is_empty() { "未配置下载命令" } else { download_cmd.as_str() },
            "Enter：搜索在线模型并后台下载到本服务",
        ));
        rows.push(setting_row(
            ServiceRowAction::LocalRefresh,
            "刷新服务与模型列表",
            format!("{} 个模型", svc.models.len()),
            "Enter / R：重新检查本地服务与模型",
        ));
        let models = if svc.running { self.models_for_local_service(id) } else { Vec::new() };
        rows.push(row_header(format!("可用本地模型（启动成功后自动发现 · {} 个）", models.len())));
        if !svc.running {
            rows.push(row_hint("服务当前未运行：启动成功后自动探测并列出可用本地模型"));
        } else if models.is_empty() {
            rows.push(row_hint("运行中但尚未探测到模型：按 R 刷新/探测本地服务模型"));
        } else {
            for model in models {
                rows.push(setting_row(
                    ServiceRowAction::OpenModel(Box::new(model.clone())),
                    model.name.clone(),
                    if model.active { "当前激活".to_string() } else { "未激活".to_string() },
                    format!(
                        "{} · {} · {} · Enter 打开模型设置",
                        model.class_label(),
                        model.status,
                        if model.available { "可用" } else { "不可用" }
                    ),
                ));
            }
        }
        rows
    }

    fn models_for_local_service(&self, id: &str) -> Vec<DetectedModel> {
        let backend =
            if id == "strata" { BackendKind::Strata } else { BackendKind::Provider(id.to_string()) };
        self.detected_models().into_iter().filter(|m| m.backend == backend && m.local).collect()
    }

    fn local_disk_rows(&self) -> Vec<ServicePanelRow> {
        let mut rows = Vec::new();
        let scan_status = if self.local_disk_models_scanning {
            "扫描中…".to_string()
        } else if let Some(err) = &self.local_disk_models_error {
            format!("扫描失败：{err}")
        } else {
            format!("{} 个有效可用模型", self.local_disk_models.len())
        };
        rows.push(row_header("本机硬盘本地模型实时监测（每 5 秒自动扫描）"));
        rows.push(setting_row(
            ServiceRowAction::DiskRescan,
            "重新扫描硬盘模型",
            scan_status,
            "Enter：立即重新扫描本地模型目录",
        ));
        rows.push(row_hint(format!(
            "监测路径：{} 个目录（Ollama/LM Studio/HuggingFace/llama.cpp/Strata/~/models + 服务 model_dir + RMAT_MODEL_DIRS）",
            self.local_model_scan_dirs().len()
        )));
        if self.local_disk_models.is_empty() {
            rows.push(row_hint(
                "尚未发现有效可用本地模型（支持 .gguf/.ggml/.safetensors/.bin/.pt/.pth/.onnx/.awq/.gptq）",
            ));
        } else {
            rows.push(row_header(format!("硬盘本地模型 · {} 个", self.local_disk_models.len())));
            for (idx, d) in self.local_disk_models.iter().enumerate() {
                rows.push(setting_row(
                    ServiceRowAction::DiskModel(idx),
                    d.name.clone(),
                    format!("{} · {} · {}", d.format, format_bytes(d.size_bytes), d.source),
                    format!("硬盘模型路径：{} · Enter 查看/确认", d.path),
                ));
            }
        }
        rows.push(row_hint(
            "本地模型更换：进入任意本地服务模型设置按 M，可从上述硬盘模型/本地服务模型选择更换",
        ));
        rows
    }

    fn dsh_service_rows(&self) -> Vec<ServicePanelRow> {
        let mut rows = Vec::new();
        let connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        let account = self.dsh_account.as_ref();
        let url = account
            .map(|a| a.display_url())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| (!self.config.dsh.url.trim().is_empty()).then(|| self.config.dsh.url.clone()))
            .unwrap_or_else(|| "(未设置)".to_string());
        let username = account
            .map(|a| a.username.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(未设置)".to_string());
        let password_set = account.is_some_and(|a| !a.password.is_empty());
        let token_set = account.is_some_and(|a| !a.token.trim().is_empty());
        rows.push(row_header("连接设置"));
        rows.push(setting_row(
            ServiceRowAction::DshEditLogin,
            "服务地址",
            url,
            "Enter / L：编辑服务器地址、用户名、密码、API 令牌等连接设置",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshEditLogin,
            "用户名",
            username,
            "HTTP Basic Auth 用户名（可选）",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshEditLogin,
            "密码",
            if password_set { "已保存（加密）" } else { "(未设置)" },
            "HTTP Basic Auth 密码（可选）",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshEditLogin,
            "API 令牌（Web Token）",
            if token_set { "已保存（加密）" } else { "(未设置)" },
            "DSH Web Token，不是 DeepSeek API Key",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshWebLogin,
            "网页登录（自动获取权限）",
            if self.deepseek_account_check.is_logged_in() {
                "DeepSeek 账号已登录"
            } else {
                "未登录 / Enter 网页授权"
            },
            "Enter / W：启动本机 dsh web，浏览器登录/授权 DeepSeek 账号并自动检测权限与模型",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshLocalConnect,
            "本机 DSH 一键连接",
            "Ctrl+L / Enter",
            "自动启动本机 dsh web 并复用 dst/dsh 在 ~/.dsh 中的登录凭据",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshReconnect,
            "连接 / 重连服务",
            self.dsh_status.label().to_string(),
            if connected { "已连接；Enter 重新连接/刷新" } else { "Enter 连接在线 DSH" },
        ));
        rows.push(setting_row(
            ServiceRowAction::DshLogout,
            "退出登录并停止服务",
            if account.is_some() { "已配置凭据" } else { "未登录" },
            "Enter / O：清除 DSH 凭据并停止本机 dsh web 实例",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshRefresh,
            "刷新会话与账号状态",
            format!("{} 个会话", self.dsh_sessions.len()),
            "Enter / R：刷新远端会话、账号资料与余额",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshNewSession,
            "新建 DSH 会话",
            "Enter / N",
            "创建新的在线 DSH 会话",
        ));
        rows.push(setting_row(
            ServiceRowAction::DshAccountCheck,
            "账号登录状态检测 / 刷新",
            match &self.deepseek_account_check {
                DeepSeekAccountCheckState::LoggedIn { model, .. } => format!("已登录 · {model}"),
                DeepSeekAccountCheckState::Checking => "检测中…".to_string(),
                DeepSeekAccountCheckState::Failed(_) => "检测未通过".to_string(),
                DeepSeekAccountCheckState::Unknown => "未知/未登录".to_string(),
            },
            "Enter：重新检测 DeepSeek 账号访问与可路由模型",
        ));
        let models: Vec<DetectedModel> =
            self.detected_models().into_iter().filter(|m| m.backend == BackendKind::Dsh).collect();
        rows.push(row_header(format!(
            "可用在线模型（连接成功后自动列出 · {} 个）",
            if connected { models.len() } else { 0 }
        )));
        if !connected {
            rows.push(row_hint("连接成功/网页登录后自动列出在线 DSH 可用模型"));
            if !models.is_empty() {
                for model in models {
                    rows.push(row_hint(format!("{}（未连接/缓存模型）", model.name)));
                }
            }
        } else if models.is_empty() {
            rows.push(row_hint("已连接，但模型目录为空：按 R 刷新会话与模型目录"));
        } else {
            for model in models {
                rows.push(setting_row(
                    ServiceRowAction::OpenModel(Box::new(model.clone())),
                    model.name.clone(),
                    if model.active { "当前激活".to_string() } else { "未激活".to_string() },
                    format!(
                        "{} · {} · Enter 打开模型设置（推理强度/权限/审批/工作区）",
                        model.class_label(),
                        model.status
                    ),
                ));
            }
        }
        rows
    }

    fn online_provider_rows(&self, id: &str) -> Vec<ServicePanelRow> {
        let Some(cfg) = self
            .config
            .providers
            .iter()
            .find(|p| p.id == id && p.kind == ProviderKind::Online)
            .cloned()
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|p| p.id() == id && p.config.kind == ProviderKind::Online)
                    .map(|p| p.config.clone())
            })
        else {
            return vec![row_hint("在线服务不存在或已删除；按 R 刷新在线服务列表")];
        };
        let state = self.providers.iter().find(|p| p.id() == id).cloned();
        let reachable = state.as_ref().is_some_and(|s| s.reachable);
        let mut rows = Vec::new();
        rows.push(row_header("连接设置（Enter 编辑配置）"));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "服务名称",
            cfg.effective_name(),
            "显示名称",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "服务地址 Base URL",
            cfg.base_url.clone(),
            "OpenAI 兼容地址（/v1 可省略自动补全）",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "API Key",
            cfg.masked_api_key(),
            "AES-256-GCM 加密保存；Enter 编辑（留空保持不变）",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "API Key 环境变量",
            if cfg.api_key_env.trim().is_empty() { "(未设置)" } else { cfg.api_key_env.trim() },
            "可选：从环境变量读取 API Key",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "模型列表",
            if cfg.models.is_empty() {
                "(由 /models 自动获取)".to_string()
            } else {
                cfg.models.join(", ")
            },
            "逗号/空格分隔；Enter 编辑",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "默认模型",
            if cfg.default_model.trim().is_empty() { "(未设置)" } else { cfg.default_model.trim() },
            "默认选择的模型",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProviderConfig,
            "余额查询地址",
            if cfg.balance_url.trim().is_empty() { "(自动/不支持)" } else { cfg.balance_url.trim() },
            "可选自定义余额查询接口",
        ));
        rows.push(row_header("在线服务操作"));
        rows.push(setting_row(
            ServiceRowAction::OnlineWebLogin,
            "网页登录（自动获取权限）",
            if self.deepseek_account_check.is_logged_in() {
                "DeepSeek 账号已登录"
            } else {
                "按 Enter 网页授权"
            },
            "Enter / W：打开浏览器登录 DeepSeek 账号并自动检测权限/模型",
        ));
        rows.push(setting_row(
            ServiceRowAction::OnlineProbe,
            "测试连接 / 刷新模型与余额",
            state.as_ref().map(|s| s.status_line().to_string()).unwrap_or_else(|| "未检测".into()),
            "Enter / R：探测 /v1/models 并查询余额",
        ));
        if cfg.is_deepseek() {
            rows.push(setting_row(
                ServiceRowAction::OnlineDeepSeekKey,
                "更新 DeepSeek API Key（快速验证）",
                cfg.masked_api_key(),
                "Enter / A：输入 API Key，验证通过后加密保存并更新此服务",
            ));
        }
        let models: Vec<DetectedModel> = self
            .detected_models()
            .into_iter()
            .filter(|m| m.backend == BackendKind::Provider(id.to_string()) && !m.local)
            .collect();
        rows.push(row_header(format!(
            "可用在线模型（连接成功后自动列出 · {} 个）",
            if reachable { models.len() } else { 0 }
        )));
        if !reachable {
            let reason =
                state.as_ref().and_then(|s| s.error.clone()).unwrap_or_else(|| "未连接/未检测".to_string());
            rows.push(row_hint(format!(
                "未连接成功：{} · 配置并测试连接成功后自动列出可用在线模型",
                truncate_display(&reason, 52)
            )));
        } else if models.is_empty() {
            rows.push(row_hint("已连接但 /v1/models 未返回模型：按 R 刷新或编辑模型列表"));
        } else {
            for model in models {
                rows.push(setting_row(
                    ServiceRowAction::OpenModel(Box::new(model.clone())),
                    model.name.clone(),
                    if model.active { "当前激活".to_string() } else { "未激活".to_string() },
                    format!(
                        "{} · {} · Enter 打开模型设置（推理强度/权限/审批/工作区）",
                        model.class_label(),
                        model.status
                    ),
                ));
            }
        }
        rows
    }

    pub(crate) fn service_info_lines(&self, target: &ServiceTarget) -> Vec<String> {
        let mut lines = Vec::new();
        match target {
            ServiceTarget::Local(id) => {
                if let Some(svc) = self.local_services.iter().find(|s| s.id == *id) {
                    lines.push(format!(
                        "服务：{}（{}） · 状态：{} · 运行：{}",
                        svc.name,
                        if svc.is_strata { "本地 Strata" } else { "本地提供方" },
                        svc.state,
                        if svc.running { "是" } else { "否" }
                    ));
                    lines.push(format!(
                        "地址：{} · 当前运行/选择模型：{} · 模型 {} 个",
                        if svc.base_url.trim().is_empty() { "(自动探测)" } else { svc.base_url.trim() },
                        if svc.current_model.trim().is_empty() { "(无)" } else { svc.current_model.trim() },
                        svc.models.len()
                    ));
                    lines.push(format!(
                        "来源：{} · 已配置：{} · CLI：{}{} · PID：{} · 模型目录：{}",
                        svc.source_label,
                        if svc.configured { "是" } else { "否" },
                        if svc.cli_name.trim().is_empty() { "(无)" } else { svc.cli_name.trim() },
                        if svc.cli_available { " 可用" } else { " 未找到" },
                        svc.pid.map(|p| p.to_string()).unwrap_or_else(|| "(未记录)".into()),
                        if svc.model_dir.trim().is_empty() { "(未设置)" } else { svc.model_dir.trim() }
                    ));
                    lines.push(format!(
                        "启动命令：{} · 停止命令：{} · 重启命令：{}",
                        if svc.start_command.trim().is_empty() {
                            "(未配置)"
                        } else {
                            svc.start_command.trim()
                        },
                        if svc.stop_command.trim().is_empty() {
                            "(留空：PID)"
                        } else {
                            svc.stop_command.trim()
                        },
                        if svc.restart_command.trim().is_empty() {
                            "(留空：停止+启动)"
                        } else {
                            svc.restart_command.trim()
                        }
                    ));
                    lines.push(format!(
                        "硬盘本地模型监测：{} 个有效可用{} · 配置文件：{}",
                        self.local_disk_models.len(),
                        if self.local_disk_models_scanning { "（扫描中…）" } else { "" },
                        self.paths.config_file().display()
                    ));
                } else {
                    lines.push("未找到本地服务信息；按 R 刷新检查".to_string());
                }
            }
            ServiceTarget::LocalDisk => {
                lines.push(format!(
                    "本机硬盘本地模型：{} 个有效可用 · {}",
                    self.local_disk_models.len(),
                    if self.local_disk_models_scanning {
                        "正在扫描…".to_string()
                    } else if let Some(last) = self.local_disk_models_last_scan {
                        format!("最近扫描 {} 秒前（每 5s 自动扫描）", last.elapsed().as_secs())
                    } else {
                        "尚未扫描".to_string()
                    }
                ));
                lines.push(format!(
                    "扫描目录：{} 个（环境 OLLAMA_MODELS / 已知模型目录 / 各服务 model_dir / RMAT_MODEL_DIRS）",
                    self.local_model_scan_dirs().len()
                ));
                if let Some(err) = &self.local_disk_models_error {
                    lines.push(format!("扫描错误：{err}"));
                }
                lines.push(
                    "校验：文件可读、非空、非符号链接目录循环；过滤非模型文件与空文件；按来源/名称排序"
                        .to_string(),
                );
            }
            ServiceTarget::Dsh => {
                let account = self.dsh_account.as_ref();
                lines.push(format!(
                    "在线 DSH 服务 · 状态：{} · 连接：{} · 账号：{}",
                    self.dsh_status.label(),
                    if self.dsh_client.is_some() { "已连接" } else { "未连接" },
                    if self.deepseek_account_check.is_logged_in() {
                        format!(
                            "DeepSeek 已登录（{}）",
                            self.deepseek_account_check.identity().unwrap_or_else(|| "账号".into())
                        )
                    } else {
                        "未登录/仅令牌".to_string()
                    }
                ));
                lines.push(format!(
                    "地址：{} · 用户名：{} · 密码：{} · API 令牌：{}",
                    account
                        .map(|a| a.display_url())
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| (!self.config.dsh.url.trim().is_empty()).then(|| self
                            .config
                            .dsh
                            .url
                            .clone()))
                        .unwrap_or_else(|| "(未设置)".into()),
                    account
                        .map(|a| a.username.clone())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "(未设置)".into()),
                    if account.is_some_and(|a| !a.password.is_empty()) {
                        "已保存（加密）"
                    } else {
                        "(未设置)"
                    },
                    if account.is_some_and(|a| !a.token.trim().is_empty()) {
                        "已保存（加密）"
                    } else {
                        "(未设置)"
                    }
                ));
                lines.push(format!(
                    "当前模型：{} · 可用模型：{} 个 · 会话：{} 个 · 余额：{}",
                    self.dsh_selected_model
                        .as_ref()
                        .map(DshModelSelection::display)
                        .unwrap_or_else(|| "未选择".into()),
                    self.detected_models().iter().filter(|m| m.backend == BackendKind::Dsh).count(),
                    self.dsh_sessions.len(),
                    dsh_balance_summary(&self.dsh_account_info, self.dsh_account_loading).0
                ));
                lines.push(format!(
                    "凭据：{} · 配置文件：{}",
                    self.paths.credentials_file().display(),
                    self.paths.config_file().display()
                ));
            }
            ServiceTarget::OnlineProvider(id) => {
                if let Some(entry) = self.online_service_entries().into_iter().find(|e| e.id == *id) {
                    lines.push(format!(
                        "在线服务：{}（{}） · 状态：{} · {}",
                        entry.name,
                        entry.kind_label,
                        entry.status,
                        if entry.running { "已配置且运行中/可用" } else { "未运行/不可用" }
                    ));
                    lines.push(format!(
                        "地址：{} · API Key / 认证：{} · 模型：{} 个",
                        entry.base_url, entry.key_hint, entry.models_count
                    ));
                    lines.push(format!(
                        "当前模型：{} · {} · 配置文件：{}",
                        if entry.current_model.trim().is_empty() {
                            "(无)"
                        } else {
                            entry.current_model.trim()
                        },
                        entry.detail,
                        self.paths.config_file().display()
                    ));
                    lines.push(
                        "连接设置包括 API Key、服务地址、模型列表、默认模型、余额查询地址与自动网页登录授权"
                            .to_string(),
                    );
                } else {
                    lines.push("未找到在线服务信息；按 R 刷新在线服务列表".to_string());
                }
            }
        }
        if let Some((msg, err)) = &self.local_service_op_msg {
            lines.push(format!("最近操作：{msg}{}", if *err { "（失败）" } else { "" }));
        }
        lines
    }
}

impl App {
    // ── 模型设置行构建与详细信息 ────────────────────────────────────

    pub(crate) fn model_panel_rows(&self, model: &DetectedModel) -> Vec<ModelPanelRow> {
        let mut rows = Vec::new();
        rows.push(model_header("模型操作"));
        rows.push(model_row(
            ModelRowAction::Activate,
            "切换 / 激活模型",
            if model.active { "当前激活" } else { "未激活" },
            "Enter：切换到该模型（同时切换对应后端/模型工作区）",
        ));
        match &model.backend {
            BackendKind::Strata => {
                rows.push(model_row(
                    ModelRowAction::StartService,
                    "启动本地服务",
                    "Strata",
                    "S / Enter：启动本地 Strata 运行时",
                ));
                rows.push(model_row(
                    ModelRowAction::StopService,
                    "停止本地服务",
                    "Strata",
                    "X / Enter：停止本地 Strata 运行时",
                ));
                rows.push(model_row(
                    ModelRowAction::RestartService,
                    "重启本地服务",
                    "Strata",
                    "T / Enter：重启本地 Strata 运行时",
                ));
                rows.push(model_row(
                    ModelRowAction::RefreshService,
                    "检测本地服务",
                    "Strata",
                    "V / Enter：校验本地 Strata 生成",
                ));
                rows.push(model_row(
                    ModelRowAction::ChangeModel,
                    "更换模型",
                    "硬盘/本地服务模型",
                    "M / Enter：打开本地模型选择器，将服务当前模型更换为硬盘或本地服务模型",
                ));
            }
            BackendKind::Provider(id) if model.local => {
                let svc_name =
                    self.find_provider(id).map(|p| p.name().to_string()).unwrap_or_else(|| id.clone());
                rows.push(model_row(
                    ModelRowAction::StartService,
                    "启动本地服务",
                    svc_name.clone(),
                    "S / Enter：启动本地服务",
                ));
                rows.push(model_row(
                    ModelRowAction::StopService,
                    "停止本地服务",
                    svc_name.clone(),
                    "X / Enter：停止本地服务",
                ));
                rows.push(model_row(
                    ModelRowAction::RestartService,
                    "重启本地服务",
                    svc_name,
                    "T / Enter：重启本地服务",
                ));
                rows.push(model_row(
                    ModelRowAction::RefreshService,
                    "检测本地服务",
                    "探测模型",
                    "V / Enter：探测本地服务与模型列表",
                ));
                rows.push(model_row(
                    ModelRowAction::ChangeModel,
                    "更换模型",
                    "硬盘/本地服务模型",
                    "M / Enter：打开本地模型选择器，将服务当前模型更换为硬盘或本地服务模型",
                ));
            }
            BackendKind::Provider(id) => {
                let name = self.find_provider(id).map(|p| p.name().to_string()).unwrap_or_else(|| id.clone());
                rows.push(model_row(
                    ModelRowAction::RefreshService,
                    "测试连接 / 刷新在线服务",
                    name,
                    "Enter：探测在线服务模型并刷新余额",
                ));
                rows.push(model_row(
                    ModelRowAction::RefreshUsage,
                    "刷新余额与用量",
                    self.model_balance_label(model),
                    "Enter / R：刷新在线余额与模型目录",
                ));
            }
            BackendKind::Dsh => {
                rows.push(model_row(
                    ModelRowAction::RefreshService,
                    "连接 / 重连在线服务",
                    self.dsh_status.label().to_string(),
                    "Enter：重新连接/刷新在线 DSH 会话与模型目录",
                ));
                rows.push(model_row(
                    ModelRowAction::RefreshUsage,
                    "刷新会话 / 账号 / 余额",
                    self.model_balance_label(model),
                    "Enter / R：刷新在线 DSH 会话、账号资料与余额",
                ));
            }
        }

        rows.push(model_header("模型参数"));
        if model.backend == BackendKind::Dsh {
            let (efforts, current) = self.service_dsh_efforts(model);
            rows.push(model_row(
                ModelRowAction::DshEffort,
                "推理强度 / 思考档位",
                if current.trim().is_empty() { "默认".to_string() } else { current },
                if efforts.is_empty() {
                    "当前模型无可用档位；连接后读取模型目录".to_string()
                } else {
                    format!("←→/Enter 循环：{}（仅当前激活模型实时切换）", efforts.join(" / "))
                },
            ));
            rows.push(model_hint("在线 DSH 的采样/输出上限由服务端管理；其余参数只读"));
        } else {
            let params = self.model_params_for_key(&model.key);
            let rows_data: [(&str, String, &str); 8] = [
                ("温度 temperature", format!("{:.2}", params.temperature), "←→ 0.10 / Ctrl+←→ 0.50"),
                ("top_p", format!("{:.2}", params.top_p), "←→ 0.05 / Ctrl+←→ 0.20"),
                ("最大输出 tokens", params.max_tokens.to_string(), "←→ 128 / Ctrl+←→ 1024"),
                ("上下文预算", format!("{} tokens", params.context_budget), "←→ 1024 / Ctrl+←→ 8192"),
                (
                    "top_k",
                    if params.top_k == 0 { "关闭（0）".into() } else { params.top_k.to_string() },
                    "仅本地 Strata · 0–64",
                ),
                ("思考强度", params.effort_label().to_string(), "←→ 循环：auto/off/low/high/xhigh"),
                (
                    "思考预算",
                    if params.reasoning_budget == 0 {
                        "不限制（0）".to_string()
                    } else {
                        format!("{} tokens", params.reasoning_budget)
                    },
                    "←→ 256 / Ctrl+←→ 2048 · 仅本地 Strata",
                ),
                (
                    "自动参数标记",
                    if params.auto { "开启".into() } else { "关闭（手动）".into() },
                    "Enter / ←→ 切换；D 恢复继承全局 [params]",
                ),
            ];
            for (idx, (label, value, hint)) in rows_data.iter().enumerate() {
                rows.push(model_row(ModelRowAction::Param(idx), *label, value.clone(), *hint));
            }
        }

        let perms = self.config.permissions_for_model(&model.key);
        let workspace = if perms.workspace.trim().is_empty() {
            "(默认/未设置)".to_string()
        } else {
            perms.workspace.clone()
        };
        rows.push(model_header("权限、审批与工作区"));
        rows.push(model_row(
            ModelRowAction::Permission(0),
            "读取 / 权限预设",
            permissions::preset_label(&perms.dsh_preset),
            "←→ 切换权限预设（只读/工作区写/完全访问等；控制读/写总范围）",
        ));
        rows.push(model_row(
            ModelRowAction::Permission(1),
            "审批方式",
            perms.approval_label().to_string(),
            "←→ 切换：每次询问 / 自动批准 / 自动拒绝",
        ));
        rows.push(model_row(
            ModelRowAction::Permission(2),
            "写入 / 编辑文件权限",
            if perms.allow_write { "允许" } else { "禁止" },
            "工具调用类别：写入/修改文件（禁止时自动拒绝该类审批）",
        ));
        rows.push(model_row(
            ModelRowAction::Permission(3),
            "命令执行权限",
            if perms.allow_exec { "允许" } else { "禁止" },
            "工具调用类别：执行命令（shell/tool/terminal）",
        ));
        rows.push(model_row(
            ModelRowAction::Permission(4),
            "网络访问权限",
            if perms.allow_network { "允许" } else { "禁止" },
            "工具调用类别：网络检索/抓取；本地模型联网还需 N 开关",
        ));
        rows.push(model_row(
            ModelRowAction::Permission(5),
            "其他工具调用权限",
            if perms.allow_other { "允许" } else { "禁止" },
            "工具调用类别：其他工具",
        ));
        if let Some(editor) = &self.permissions_editor {
            let byte = byte_index(&editor.text, editor.cursor);
            let mut text = String::new();
            text.push_str(&editor.text[..byte]);
            text.push('▌');
            text.push_str(&editor.text[byte..]);
            rows.push(model_row(
                ModelRowAction::Permission(6),
                "工作区范围（编辑中）",
                text,
                "Enter 保存 · Esc 取消：DSH 新会话工作目录/权限工作区",
            ));
        } else {
            rows.push(model_row(
                ModelRowAction::Permission(6),
                "工作区范围",
                workspace,
                "Enter 编辑：DSH 新会话 cwd / 权限工作区（清空=服务端默认）",
            ));
        }
        rows.push(model_hint(format!(
            "当前项目工作区：{} · 本地联网开关：{}（N 切换，需系统密码）",
            {
                let p = self.workspace_project_path(&model.key, &model.backend);
                if p.trim().is_empty() { "(未设置)".to_string() } else { p }
            },
            if self.network_enabled { "已开启（本次会话）" } else { "关闭（默认）" }
        )));

        rows.push(model_header("历史会话与用量"));
        rows.push(model_row(
            ModelRowAction::History,
            "历史会话 / 项目",
            "当前模型 + 当前项目",
            "Enter / H：打开历史会话面板；只列当前模型+当前项目的会话；支持新建/删除/项目选择",
        ));
        rows.push(model_row(
            ModelRowAction::RefreshUsage,
            "刷新用量与余额",
            "Enter / R",
            "立即刷新模型 token 统计、会话数、在线余额与目录",
        ));
        rows
    }

    pub(crate) fn service_dsh_efforts(&self, model: &DetectedModel) -> (Vec<String>, String) {
        let mut efforts = Vec::new();
        let mut default_effort = None;
        if let (Some(catalog), Some(provider)) = (&self.dsh_catalog, &model.provider_id)
            && let Some(group) = catalog.groups.iter().find(|g| &g.id == provider)
            && let Some(m) = group.models.iter().find(|m| m.id == model.model_id)
        {
            efforts = m.efforts.clone();
            default_effort = m.default_effort.clone();
        }
        let current = model
            .dsh_selection
            .as_ref()
            .and_then(|s| s.reasoning_effort.clone())
            .filter(|e| !e.trim().is_empty())
            .or(default_effort)
            .or_else(|| {
                if model.active {
                    self.dsh_selected_model.as_ref().and_then(|s| s.reasoning_effort.clone())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| "默认".to_string());
        (efforts, current)
    }

    pub(crate) fn services_lookup_model_path(&self, model: &DetectedModel) -> String {
        if model.local {
            let name_matches = |disk_name: &str| {
                let dn = disk_name.to_ascii_lowercase();
                let id = model.model_id.to_ascii_lowercase();
                let nm = model.name.to_ascii_lowercase();
                !dn.is_empty()
                    && (dn == id
                        || dn == nm
                        || dn.contains(&id)
                        || id.contains(&dn)
                        || dn.contains(&nm)
                        || nm.contains(&dn)
                        || dn.split(':').next() == id.split(':').next())
            };
            if let Some(d) = self.local_disk_models.iter().find(|d| name_matches(&d.name)) {
                return format!(
                    "{}（硬盘 · {} · {} · {}）",
                    d.path,
                    d.format,
                    format_bytes(d.size_bytes),
                    d.source
                );
            }
            let fallback = match &model.backend {
                BackendKind::Strata => {
                    if !self.config.strata.model_dir.trim().is_empty() {
                        format!("模型目录 {}", self.config.strata.model_dir.trim())
                    } else if !self.strata.effective_base_url.trim().is_empty() {
                        format!("Strata 端点 {}", self.strata.effective_base_url)
                    } else {
                        "未配置模型目录/端点".to_string()
                    }
                }
                BackendKind::Provider(id) => {
                    if let Some(cfg) = self.config.providers.iter().find(|p| &p.id == id) {
                        if !cfg.model_dir.trim().is_empty() {
                            format!("模型目录 {}", cfg.model_dir.trim())
                        } else {
                            format!("服务端点 {}", cfg.base_url)
                        }
                    } else {
                        "服务未配置".to_string()
                    }
                }
                _ => "未知".to_string(),
            };
            format!(
                "{}（未在硬盘监测路径中精确匹配；{}；可在服务配置中设置模型目录）",
                model.model_id, fallback
            )
        } else {
            match &model.backend {
                BackendKind::Dsh => {
                    let endpoint = self
                        .dsh_account
                        .as_ref()
                        .map(|a| a.display_url())
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| {
                            (!self.config.dsh.url.trim().is_empty()).then(|| self.config.dsh.url.clone())
                        })
                        .unwrap_or_else(|| "(未配置地址)".into());
                    format!("在线 DSH · {endpoint} · 模型 {}", model.model_id)
                }
                BackendKind::Provider(id) => {
                    let base = self
                        .config
                        .providers
                        .iter()
                        .find(|p| &p.id == id)
                        .map(|p| p.base_url.clone())
                        .or_else(|| self.find_provider(id).map(|p| p.config.base_url.clone()))
                        .unwrap_or_else(|| "(未配置地址)".into());
                    format!("在线提供方 {id} · {base} · 模型 {}", model.model_id)
                }
                BackendKind::Strata => format!("本地 Strata · 模型 {}", model.model_id),
            }
        }
    }

    pub(crate) fn model_info_lines(&self, model: &DetectedModel) -> Vec<String> {
        let totals_map = self.model_usage_totals();
        let (totals, session_count) = self.usage_for_detected_model(model, &totals_map);
        let running = self.model_is_running(&model.key);
        let perms = self.config.permissions_for_model(&model.key);
        let params = self.model_params_for_key(&model.key);
        let effort = if model.backend == BackendKind::Dsh {
            self.service_dsh_efforts(model).1
        } else {
            params.effort_label().to_string()
        };
        let workspace = if perms.workspace.trim().is_empty() {
            "(默认/未设置)".to_string()
        } else {
            perms.workspace.trim().to_string()
        };
        let project = self.workspace_project_path(&model.key, &model.backend);
        let project = if project.trim().is_empty() { "(未设置)".to_string() } else { project };
        let balance = self.model_balance_label(model);
        let mut lines = Vec::new();
        lines.push(format!(
            "状态：{} · {} · {} · 运行中：{} · 可用：{} · 上下文：{}",
            if model.active { "● 当前激活" } else { "○ 未激活" },
            model.backend_label(),
            model.status,
            if running { "是（正在推理/生成）" } else { "否" },
            if model.available { "是" } else { "否" },
            model.context_length.map(|c| c.to_string()).unwrap_or_else(|| "--".to_string())
        ));
        lines.push(format!("模型键：{} · 模型：{} · {}", model.key, model.name, model.detail));
        lines.push(format!(
            "Token：总计 {}（输入 {} / 输出 {} / 缓存读 {} / 缓存写 {}）· 参与会话 {} 个 · 余额：{}",
            totals.total_tokens,
            totals.prompt_tokens,
            totals.completion_tokens,
            totals.cache_read_tokens,
            totals.cache_write_tokens,
            session_count,
            balance
        ));
        lines.push(format!("推理强度：{} · 当前权限：{}", effort, permissions::summary(perms)));
        lines.push(format!(
            "读取权限：{} · 写入/编辑：{} · 命令执行：{} · 网络访问：{} · 其他工具：{} · 审批：{}",
            if perms.dsh_preset == "read-only" { "只读" } else { "允许（按预设/工具类别）" },
            if perms.allow_write { "允许" } else { "禁止" },
            if perms.allow_exec { "允许" } else { "禁止" },
            if perms.allow_network { "允许" } else { "禁止" },
            if perms.allow_other { "允许" } else { "禁止" },
            perms.approval_label()
        ));
        lines.push(format!(
            "工作区范围：{} · 当前项目：{} · 本地联网开关：{}",
            workspace,
            project,
            if self.network_enabled { "已开启（本次会话）" } else { "关闭（默认）" }
        ));
        lines.push(format!(
            "模型路径：{} · 参数：{}",
            self.services_lookup_model_path(model),
            if model.backend == BackendKind::Dsh {
                "由 DSH 服务端管理".to_string()
            } else if self.config.model_params.contains_key(&model.key) {
                format!(
                    "本模型独立覆盖 · T {:.2} / p {:.2} / max {} / ctx {}",
                    params.temperature, params.top_p, params.max_tokens, params.context_budget
                )
            } else {
                format!(
                    "继承全局 [params] · T {:.2} / p {:.2} / max {} / ctx {}",
                    params.temperature, params.top_p, params.max_tokens, params.context_budget
                )
            }
        ));
        lines
    }

    // ── F2 键盘处理 ────────────────────────────────────────────────

    pub(crate) fn handle_services_key(&mut self, key: KeyEvent) {
        if self.permissions_editor.is_some() && self.services_level == ServicesLevel::Model {
            match key.code {
                KeyCode::Esc => {
                    self.permissions_editor = None;
                    self.refresh_services_state();
                }
                KeyCode::Enter => {
                    self.save_permission_workspace_edit();
                    self.refresh_services_state();
                }
                _ => {
                    if let Some(ed) = self.permissions_editor.as_mut() {
                        let _ = edit_buffer(ed, key, false);
                    }
                }
            }
            return;
        }
        match self.services_level {
            ServicesLevel::List => self.handle_services_list_key(key),
            ServicesLevel::Service => self.handle_services_service_key(key),
            ServicesLevel::Model => self.handle_services_model_key(key),
        }
    }

    fn services_list_index_for_target(&self, target: &ServiceTarget) -> Option<usize> {
        match target {
            ServiceTarget::Local(id) => self.local_services.iter().position(|s| &s.id == id),
            ServiceTarget::LocalDisk => Some(self.local_services.len()),
            ServiceTarget::Dsh => self.online_service_entries().iter().position(|e| e.id == "dsh"),
            ServiceTarget::OnlineProvider(id) => {
                self.online_service_entries().iter().position(|e| &e.id == id).map(|i| i + 1)
            }
        }
    }

    fn handle_services_list_key(&mut self, key: KeyEvent) {
        self.refresh_services_state();
        let len = match self.services_tab {
            ServicesTab::Local => self.services_local_list_len(),
            ServicesTab::Online => self.services_online_list_len(),
        }
        .max(1);
        self.services_selected = self.services_selected.min(len - 1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Tab | KeyCode::BackTab => {
                self.services_tab = match self.services_tab {
                    ServicesTab::Local => ServicesTab::Online,
                    ServicesTab::Online => ServicesTab::Local,
                };
                self.services_selected = self.initial_services_selection(self.services_tab);
                self.services_scroll = 0;
                if self.services_tab == ServicesTab::Local {
                    if !self.local_disk_models_scanning {
                        self.spawn_local_disk_scan();
                    }
                    if !self.providers_probing {
                        self.spawn_providers_discover();
                    }
                } else if !self.providers_probing {
                    self.spawn_providers_discover();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.services_selected = self.services_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.services_selected = (self.services_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => self.services_selected = self.services_selected.saturating_sub(6),
            KeyCode::PageDown => self.services_selected = (self.services_selected + 6).min(len - 1),
            KeyCode::Home => self.services_selected = 0,
            KeyCode::End => self.services_selected = len - 1,
            KeyCode::Enter => match self.services_tab {
                ServicesTab::Local => {
                    if let Some(target) = self.services_local_target(self.services_selected) {
                        self.enter_services_target(target);
                    }
                }
                ServicesTab::Online => {
                    let entries_len = self.online_service_entries().len();
                    if self.services_selected < entries_len {
                        if self.services_selected == 0 {
                            self.enter_services_target(ServiceTarget::Dsh);
                        } else if let Some(target) = self.services_online_target(self.services_selected) {
                            self.enter_services_target(target);
                        }
                    } else if self.services_selected == entries_len {
                        self.open_deepseek_key_setup();
                        self.services_pending_return = Some(ServicesPendingReturn::OnlineList);
                    } else {
                        self.services_pending_return =
                            Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                        self.start_account_web_login();
                    }
                }
            },
            KeyCode::Char('s') | KeyCode::Char('S') if self.services_tab == ServicesTab::Local => {
                if let Some(ServiceTarget::Local(id)) = self.services_local_target(self.services_selected) {
                    self.select_local_service_by_id(&id);
                    self.open_local_service_action(LocalServiceAction::Start);
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') if self.services_tab == ServicesTab::Local => {
                if let Some(ServiceTarget::Local(id)) = self.services_local_target(self.services_selected) {
                    self.select_local_service_by_id(&id);
                    self.open_local_service_action(LocalServiceAction::Stop);
                }
            }
            KeyCode::Char('t') | KeyCode::Char('T') if self.services_tab == ServicesTab::Local => {
                if let Some(ServiceTarget::Local(id)) = self.services_local_target(self.services_selected) {
                    self.select_local_service_by_id(&id);
                    self.open_local_service_action(LocalServiceAction::Restart);
                }
            }
            KeyCode::Char('v') | KeyCode::Char('V') if self.services_tab == ServicesTab::Local => {
                if let Some(ServiceTarget::Local(id)) = self.services_local_target(self.services_selected) {
                    self.select_local_service_by_id(&id);
                    self.open_local_service_action(LocalServiceAction::Verify);
                }
            }
            KeyCode::Char('e') | KeyCode::Char('E') if self.services_tab == ServicesTab::Local => {
                if let Some(ServiceTarget::Local(id)) = self.services_local_target(self.services_selected) {
                    self.select_local_service_by_id(&id);
                    self.open_local_service_editor();
                    self.local_service_editor_return_to_services = true;
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => self.services_manual_refresh(),
            _ => {}
        }
    }

    fn enter_services_target(&mut self, target: ServiceTarget) {
        self.refresh_services_state();
        self.services_tab = target.tab();
        self.services_service = Some(target.clone());
        self.services_level = ServicesLevel::Service;
        self.services_service_selected = 0;
        self.services_service_scroll = 0;
        self.permissions_editor = None;
        self.sync_services_selection_to_service();
        if target.tab() == ServicesTab::Local
            && let Some(idx) = self.services_list_index_for_target(&target)
        {
            self.services_selected = idx;
        } else if let Some(idx) = self.services_list_index_for_target(&target) {
            self.services_selected = idx;
        }
        self.refresh_services_state();
    }

    fn handle_services_service_key(&mut self, key: KeyEvent) {
        self.refresh_services_state();
        let Some(target) = self.services_service.clone() else {
            self.services_level = ServicesLevel::List;
            return;
        };
        let rows = self.service_panel_rows(&target);
        let selectable: Vec<usize> =
            rows.iter().enumerate().filter_map(|(i, r)| r.action.selectable().then_some(i)).collect();
        if selectable.is_empty() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                self.leave_services_service();
            }
            return;
        }
        self.services_service_selected =
            self.clamp_to_selectable(self.services_service_selected, &selectable);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Backspace => self.leave_services_service(),
            KeyCode::Up | KeyCode::Char('k') => {
                self.services_service_selected =
                    self.move_selectable(self.services_service_selected, -1, &selectable);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.services_service_selected =
                    self.move_selectable(self.services_service_selected, 1, &selectable);
            }
            KeyCode::PageUp => {
                self.services_service_selected =
                    self.move_selectable(self.services_service_selected, -6, &selectable);
            }
            KeyCode::PageDown => {
                self.services_service_selected =
                    self.move_selectable(self.services_service_selected, 6, &selectable);
            }
            KeyCode::Home => self.services_service_selected = selectable[0],
            KeyCode::End => self.services_service_selected = *selectable.last().unwrap(),
            KeyCode::Enter => {
                if let Some(row) = rows.get(self.services_service_selected).cloned() {
                    self.execute_service_row_action(&target, row.action);
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') if matches!(target, ServiceTarget::Local(_)) => {
                self.services_action_for_target(&target, LocalServiceAction::Start);
            }
            KeyCode::Char('x') | KeyCode::Char('X') if matches!(target, ServiceTarget::Local(_)) => {
                self.services_action_for_target(&target, LocalServiceAction::Stop);
            }
            KeyCode::Char('t') | KeyCode::Char('T') if matches!(target, ServiceTarget::Local(_)) => {
                self.services_action_for_target(&target, LocalServiceAction::Restart);
            }
            KeyCode::Char('v') | KeyCode::Char('V') if matches!(target, ServiceTarget::Local(_)) => {
                self.services_action_for_target(&target, LocalServiceAction::Verify);
            }
            KeyCode::Char('e') | KeyCode::Char('E') if matches!(target, ServiceTarget::Local(_)) => {
                self.execute_service_row_action(&target, ServiceRowAction::LocalConfig);
            }
            KeyCode::Char('w') | KeyCode::Char('W') if target == ServiceTarget::Dsh => {
                self.execute_service_row_action(&target, ServiceRowAction::DshWebLogin);
            }
            KeyCode::Char('l') | KeyCode::Char('L') if target == ServiceTarget::Dsh => {
                self.execute_service_row_action(&target, ServiceRowAction::DshEditLogin);
            }
            KeyCode::Char('o') | KeyCode::Char('O') if target == ServiceTarget::Dsh => {
                self.execute_service_row_action(&target, ServiceRowAction::DshLogout);
            }
            KeyCode::Char('n') | KeyCode::Char('N') if target == ServiceTarget::Dsh => {
                self.execute_service_row_action(&target, ServiceRowAction::DshNewSession);
            }
            KeyCode::Char('m') | KeyCode::Char('M') if matches!(target, ServiceTarget::Local(_)) => {
                self.execute_service_row_action(&target, ServiceRowAction::LocalDownload);
            }
            KeyCode::Char('r') | KeyCode::Char('R') => self.services_manual_refresh(),
            _ => {}
        }
    }

    fn leave_services_service(&mut self) {
        if let Some(target) = self.services_service.clone()
            && let Some(idx) = self.services_list_index_for_target(&target)
        {
            self.services_selected = idx;
        }
        self.services_level = ServicesLevel::List;
        self.services_service = None;
        self.services_service_selected = 0;
        self.services_service_scroll = 0;
        self.services_model = None;
        self.permissions_editor = None;
    }

    fn select_local_service_by_id(&mut self, id: &str) {
        if let Some(idx) = self.local_services.iter().position(|s| s.id == id) {
            self.local_service_selected = idx;
        }
    }

    fn services_action_for_target(&mut self, target: &ServiceTarget, action: LocalServiceAction) {
        if let ServiceTarget::Local(id) = target {
            self.select_local_service_by_id(id);
            self.open_local_service_action(action);
            self.refresh_services_state();
        }
    }

    fn services_manual_refresh(&mut self) {
        self.refresh_services_state();
        self.spawn_local_disk_scan();
        if !self.providers_probing {
            self.spawn_providers_discover();
        }
        if !self.strata_probing && !self.strata_busy {
            self.spawn_strata_probe();
        }
        if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
            self.spawn_refresh_dsh_sessions();
            self.spawn_dsh_account_refresh();
        }
        let online_ids: Vec<String> = self
            .providers
            .iter()
            .filter(|p| p.config.kind == ProviderKind::Online)
            .map(|p| p.id().to_string())
            .collect();
        for id in online_ids {
            if !self.provider_balances.contains_key(&id) {
                self.refresh_provider_balance(&id);
            }
        }
        self.toast(ToastLevel::Info, "正在刷新本地/在线服务、模型、账号与余额…");
    }

    fn clamp_to_selectable(&self, selected: usize, selectable: &[usize]) -> usize {
        if selectable.contains(&selected) {
            selected
        } else if let Some(next) = selectable.iter().copied().find(|i| *i >= selected) {
            next
        } else {
            selectable.last().copied().unwrap_or(0)
        }
    }

    fn move_selectable(&self, selected: usize, delta: isize, selectable: &[usize]) -> usize {
        if selectable.is_empty() {
            return selected;
        }
        let pos = selectable.iter().position(|i| *i == selected).unwrap_or_else(|| {
            selectable.iter().position(|i| *i >= selected).unwrap_or(selectable.len() - 1)
        });
        let next = (pos as isize + delta).clamp(0, selectable.len() as isize - 1) as usize;
        selectable[next]
    }

    fn execute_service_row_action(&mut self, target: &ServiceTarget, action: ServiceRowAction) {
        match action {
            ServiceRowAction::Header | ServiceRowAction::Hint => {}
            ServiceRowAction::LocalConfig => {
                if let ServiceTarget::Local(id) = target {
                    self.select_local_service_by_id(id);
                    self.open_local_service_editor();
                    self.local_service_editor_return_to_services = true;
                }
            }
            ServiceRowAction::LocalStart => {
                self.services_action_for_target(target, LocalServiceAction::Start)
            }
            ServiceRowAction::LocalStop => self.services_action_for_target(target, LocalServiceAction::Stop),
            ServiceRowAction::LocalRestart => {
                self.services_action_for_target(target, LocalServiceAction::Restart)
            }
            ServiceRowAction::LocalVerify => {
                self.services_action_for_target(target, LocalServiceAction::Verify)
            }
            ServiceRowAction::LocalDownload => {
                if let ServiceTarget::Local(id) = target {
                    self.open_service_model_search(id);
                }
            }
            ServiceRowAction::LocalRefresh => self.services_manual_refresh(),
            ServiceRowAction::DiskRescan => {
                self.spawn_local_disk_scan();
                self.local_service_op_msg = Some(("正在重新扫描本机硬盘本地模型…".into(), false));
                self.toast(ToastLevel::Info, "正在重新扫描本机硬盘本地模型…");
            }
            ServiceRowAction::DiskModel(idx) => {
                if let Some(d) = self.local_disk_models.get(idx) {
                    let msg = format!(
                        "硬盘本地模型 {} · {} · {} · {} · 路径 {}",
                        d.name,
                        d.format,
                        format_bytes(d.size_bytes),
                        d.source,
                        d.path
                    );
                    self.local_service_op_msg = Some((msg.clone(), false));
                    self.toast(ToastLevel::Info, msg);
                }
            }
            ServiceRowAction::OnlineProviderConfig => {
                if let ServiceTarget::OnlineProvider(id) = target {
                    self.open_online_provider_editor(id);
                }
            }
            ServiceRowAction::OnlineProbe => {
                if let ServiceTarget::OnlineProvider(id) = target {
                    self.spawn_providers_discover();
                    self.refresh_provider_balance(id);
                    self.toast(ToastLevel::Info, format!("正在测试在线服务 {id} 并刷新模型与余额…"));
                }
            }
            ServiceRowAction::OnlineDeepSeekKey => {
                if let ServiceTarget::OnlineProvider(id) = target {
                    self.services_pending_return =
                        Some(ServicesPendingReturn::Service(ServiceTarget::OnlineProvider(id.clone())));
                    self.open_deepseek_key_setup();
                }
            }
            ServiceRowAction::OnlineWebLogin => {
                self.services_pending_return = Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                self.start_account_web_login();
            }
            ServiceRowAction::DshEditLogin => {
                self.services_pending_return = Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                self.open_login();
            }
            ServiceRowAction::DshLocalConnect => {
                self.services_pending_return = Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                self.open_login();
                self.submit_local_dsh_login();
            }
            ServiceRowAction::DshWebLogin => {
                self.services_pending_return = Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                self.start_account_web_login();
            }
            ServiceRowAction::DshReconnect => {
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.spawn_dsh_account_refresh();
                    self.toast(ToastLevel::Info, "在线 DSH 已连接，正在刷新会话与账号状态…");
                } else if let Some(account) = self.dsh_account.clone() {
                    self.spawn_dsh_connect(account, false);
                    self.toast(ToastLevel::Info, "正在重新连接在线 DSH…");
                } else {
                    self.services_pending_return = Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                    self.open_login();
                }
            }
            ServiceRowAction::DshLogout => {
                self.logout_dsh();
                self.services_level = ServicesLevel::Service;
                self.overlay = Some(OverlayKind::Services);
                self.services_manual_refresh();
            }
            ServiceRowAction::DshRefresh => {
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.spawn_dsh_account_refresh();
                }
                self.services_manual_refresh();
            }
            ServiceRowAction::DshNewSession => {
                if self.backend == BackendKind::Dsh {
                    self.new_session();
                    return;
                }
                let _ = self.new_dsh_session();
                self.overlay = Some(OverlayKind::Services);
                self.services_level = ServicesLevel::Service;
                self.refresh_services_state();
            }
            ServiceRowAction::DshAccountCheck => {
                self.spawn_deepseek_account_check(false);
                self.toast(ToastLevel::Info, "正在检测 DeepSeek 账号访问与可路由模型…");
            }
            ServiceRowAction::OpenModel(model) => {
                self.services_model = Some(*model);
                self.services_level = ServicesLevel::Model;
                self.services_model_selected = 0;
                self.services_model_scroll = 0;
                self.permissions_editor = None;
                self.refresh_services_state();
            }
        }
    }

    fn handle_services_model_key(&mut self, key: KeyEvent) {
        self.refresh_services_state();
        let Some(model) = self.services_model.clone() else {
            self.services_level = ServicesLevel::Service;
            return;
        };
        let rows = self.model_panel_rows(&model);
        let selectable: Vec<usize> =
            rows.iter().enumerate().filter_map(|(i, r)| r.action.selectable().then_some(i)).collect();
        if selectable.is_empty() {
            self.leave_services_model();
            return;
        }
        self.services_model_selected = self.clamp_to_selectable(self.services_model_selected, &selectable);
        let current_action =
            rows.get(self.services_model_selected).map(|r| r.action.clone()).unwrap_or(ModelRowAction::Hint);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => self.leave_services_model(),
            KeyCode::Up | KeyCode::Char('k') => {
                self.services_model_selected =
                    self.move_selectable(self.services_model_selected, -1, &selectable);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.services_model_selected =
                    self.move_selectable(self.services_model_selected, 1, &selectable);
            }
            KeyCode::PageUp => {
                self.services_model_selected =
                    self.move_selectable(self.services_model_selected, -6, &selectable);
            }
            KeyCode::PageDown => {
                self.services_model_selected =
                    self.move_selectable(self.services_model_selected, 6, &selectable);
            }
            KeyCode::Home => self.services_model_selected = selectable[0],
            KeyCode::End => self.services_model_selected = *selectable.last().unwrap(),
            KeyCode::Left => match &current_action {
                ModelRowAction::Param(row) => {
                    self.services_adjust_model_param(&model, *row, -1, ctrl);
                }
                ModelRowAction::Permission(row) if *row <= 5 => {
                    self.services_permission_row(&model, *row, -1, false);
                }
                ModelRowAction::Permission(6) => {
                    self.services_permission_row(&model, 6, 0, true);
                }
                ModelRowAction::DshEffort => self.services_cycle_dsh_effort(&model, -1),
                _ => {}
            },
            KeyCode::Right => match &current_action {
                ModelRowAction::Param(row) => {
                    self.services_adjust_model_param(&model, *row, 1, ctrl);
                }
                ModelRowAction::Permission(row) if *row <= 5 => {
                    self.services_permission_row(&model, *row, 1, false);
                }
                ModelRowAction::Permission(6) => {
                    self.services_permission_row(&model, 6, 0, true);
                }
                ModelRowAction::DshEffort => self.services_cycle_dsh_effort(&model, 1),
                _ => {}
            },
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.execute_model_row_action(&model, current_action, ctrl);
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                if model.local {
                    if !self.open_local_model_picker_for_model(model.clone(), true) {
                        // toast already emitted by helper
                    }
                } else {
                    self.toast(ToastLevel::Info, "仅本地模型支持从硬盘/本地服务模型更换模型");
                }
            }
            KeyCode::Char('h') | KeyCode::Char('H') => self.open_history_overlay(),
            KeyCode::Char('n') | KeyCode::Char('N') => self.toggle_local_network_from_ui(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_model_usage_and_balance(&model);
                self.services_manual_refresh();
            }
            KeyCode::Char('d') | KeyCode::Char('D') if model.backend != BackendKind::Dsh => {
                if self.remove_model_params_override(&model.key) {
                    self.persist_config();
                    self.toast(
                        ToastLevel::Success,
                        format!("模型 {} 已恢复继承全局 [params] 默认参数", model.name),
                    );
                } else {
                    self.toast(
                        ToastLevel::Info,
                        format!("模型 {} 当前已继承全局 [params] 默认参数", model.name),
                    );
                }
            }
            _ => {}
        }
    }

    fn leave_services_model(&mut self) {
        self.services_level = ServicesLevel::Service;
        self.services_model = None;
        self.services_model_selected = 0;
        self.services_model_scroll = 0;
        self.permissions_editor = None;
        self.refresh_services_state();
    }

    fn execute_model_row_action(&mut self, model: &DetectedModel, action: ModelRowAction, big: bool) {
        match action {
            ModelRowAction::Header | ModelRowAction::Hint => {}
            ModelRowAction::Activate => self.services_activate_model(model),
            ModelRowAction::StartService => {
                self.services_local_service_action_for_model(model, LocalServiceAction::Start);
            }
            ModelRowAction::StopService => {
                self.services_local_service_action_for_model(model, LocalServiceAction::Stop);
            }
            ModelRowAction::RestartService => {
                self.services_local_service_action_for_model(model, LocalServiceAction::Restart);
            }
            ModelRowAction::RefreshService => match &model.backend {
                BackendKind::Dsh => {
                    if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                        self.spawn_refresh_dsh_sessions();
                        self.spawn_dsh_account_refresh();
                        self.toast(ToastLevel::Info, "正在刷新在线 DSH 会话、账号与余额…");
                    } else if let Some(account) = self.dsh_account.clone() {
                        self.spawn_dsh_connect(account, false);
                        self.toast(ToastLevel::Info, "正在重新连接在线 DSH…");
                    } else {
                        self.services_pending_return =
                            Some(ServicesPendingReturn::Service(ServiceTarget::Dsh));
                        self.open_login();
                    }
                }
                BackendKind::Provider(id) => {
                    self.spawn_providers_discover();
                    self.refresh_provider_balance(id);
                    self.toast(ToastLevel::Info, format!("正在探测在线提供方 {id} 与余额…"));
                }
                BackendKind::Strata => {
                    self.spawn_strata_probe();
                    self.toast(ToastLevel::Info, "正在检测本地 Strata 服务…");
                }
            },
            ModelRowAction::Param(row) => self.services_adjust_model_param(model, row, 1, big),
            ModelRowAction::DshEffort => self.services_cycle_dsh_effort(model, 1),
            ModelRowAction::Permission(row) => {
                if row == 6 {
                    self.services_permission_row(model, 6, 0, true);
                } else {
                    self.services_permission_row(model, row, 1, false);
                }
            }
            ModelRowAction::History => self.open_history_overlay(),
            ModelRowAction::RefreshUsage => self.refresh_model_usage_and_balance(model),
            ModelRowAction::ChangeModel => {
                if model.local {
                    let _ = self.open_local_model_picker_for_model(model.clone(), true);
                } else {
                    self.toast(ToastLevel::Info, "仅本地模型支持更换模型");
                }
            }
        }
    }

    fn services_local_service_action_for_model(&mut self, model: &DetectedModel, action: LocalServiceAction) {
        let service_id = match &model.backend {
            BackendKind::Strata => "strata".to_string(),
            BackendKind::Provider(id) => {
                if !model.local {
                    self.toast(ToastLevel::Info, "在线模型不提供本地进程启停；请使用刷新/重连");
                    return;
                }
                id.clone()
            }
            BackendKind::Dsh => {
                self.toast(ToastLevel::Info, "在线 DSH 使用连接/重连操作");
                return;
            }
        };
        if self.local_services.iter().any(|s| s.id == service_id) {
            self.select_local_service_by_id(&service_id);
            self.open_local_service_action(action);
            self.refresh_services_state();
        } else {
            self.toast(ToastLevel::Warn, format!("未找到本地服务 {service_id}：按 R 刷新"));
        }
    }

    fn refresh_model_usage_and_balance(&mut self, model: &DetectedModel) {
        match &model.backend {
            BackendKind::Strata => self.spawn_strata_probe(),
            BackendKind::Provider(id) => {
                if !model.local {
                    self.refresh_provider_balance(id);
                    self.spawn_providers_discover();
                } else {
                    self.spawn_providers_discover();
                }
            }
            BackendKind::Dsh => {
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.spawn_dsh_account_refresh();
                } else {
                    self.toast(ToastLevel::Warn, "尚未连接在线 DSH：请先在服务设置中连接/登录");
                }
            }
        }
        self.refresh_services_state();
        self.toast(ToastLevel::Info, format!("已刷新模型 {} 的用量与余额", model.name));
    }

    fn services_adjust_model_param(&mut self, model: &DetectedModel, row: usize, delta: i32, big: bool) {
        if model.backend == BackendKind::Dsh {
            self.toast(
                ToastLevel::Info,
                "在线 DSH 的采样/输出参数由服务端管理；可调整推理强度/思考档位与权限",
            );
            return;
        }
        let key = model.key.clone();
        let p = self.model_params_for_key_mut(&key);
        let dir = if delta == 0 { 1 } else { delta };
        if row == 7 {
            p.auto = !p.auto;
        } else {
            match row {
                0 => {
                    let step = if big { 0.5 } else { 0.1 };
                    p.temperature = ((p.temperature + dir as f32 * step) * 100.0).round() / 100.0;
                    p.auto = false;
                }
                1 => {
                    let step = if big { 0.2 } else { 0.05 };
                    p.top_p = ((p.top_p + dir as f32 * step) * 100.0).round() / 100.0;
                    p.auto = false;
                }
                2 => {
                    let step = if big { 1024 } else { 128 };
                    p.max_tokens = (p.max_tokens as i64 + dir as i64 * step).clamp(64, 65_536) as u32;
                    p.auto = false;
                }
                3 => {
                    let step = if big { 8192 } else { 1024 };
                    p.context_budget =
                        (p.context_budget as i64 + dir as i64 * step).clamp(1024, 524_288) as u32;
                    p.auto = false;
                }
                4 => {
                    let step = if big { 8 } else { 1 };
                    p.top_k = (p.top_k as i32 + dir * step).clamp(0, 64) as u32;
                    p.auto = false;
                }
                5 => {
                    let efforts = ModelParams::EFFORTS;
                    let idx = efforts.iter().position(|e| *e == p.reasoning_effort).unwrap_or(0) as i32;
                    let next = (idx + dir).rem_euclid(efforts.len() as i32) as usize;
                    p.reasoning_effort = efforts[next].to_string();
                    p.auto = false;
                }
                6 => {
                    let step = if big { 2048 } else { 256 };
                    p.reasoning_budget =
                        (p.reasoning_budget as i64 + dir as i64 * step).clamp(0, 65_536) as u32;
                    p.auto = false;
                }
                _ => return,
            }
        }
        p.clamp();
        let auto = p.auto;
        self.persist_config();
        if row == 7 {
            self.toast(
                ToastLevel::Success,
                format!("模型 {} 自动参数标记：{}", model.name, if auto { "开启" } else { "关闭（手动）" }),
            );
        }
        self.refresh_services_state();
    }

    fn services_cycle_dsh_effort(&mut self, model: &DetectedModel, delta: isize) {
        if !model.active {
            self.toast(ToastLevel::Info, "请先切换/激活该在线 DSH 模型后再调整推理强度");
            return;
        }
        let (efforts, current) = self.service_dsh_efforts(model);
        if efforts.is_empty() {
            self.toast(ToastLevel::Info, "当前 DSH 模型没有可选思考档位（连接后会自动读取模型目录）");
            return;
        }
        let cur = efforts.iter().position(|e| e == &current).unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(efforts.len() as isize) as usize;
        let chosen = efforts[next].clone();
        let mut selection =
            model.dsh_selection.clone().or_else(|| self.dsh_selected_model.clone()).or_else(|| {
                model.provider_id.as_ref().map(|p| DshModelSelection {
                    provider: p.clone(),
                    model: model.model_id.clone(),
                    reasoning_effort: None,
                })
            });
        let Some(selection) = selection.as_mut() else {
            self.toast(ToastLevel::Warn, "无法确定 DSH 模型选择");
            return;
        };
        selection.reasoning_effort = Some(chosen.clone());
        let selection = selection.clone();
        self.dsh_selected_model = Some(selection.clone());
        self.config.dsh.model = selection.to_config_string();
        self.persist_config();
        if self.backend == BackendKind::Dsh
            && self.dsh_client.is_some()
            && self.dsh_active_session.is_some()
            && matches!(self.dsh_status, DshConnStatus::Connected)
        {
            self.spawn_select_dsh_model(selection);
            self.toast(ToastLevel::Info, format!("正在切换 DSH 会话推理强度：{chosen}…"));
        } else {
            self.toast(ToastLevel::Success, format!("DSH 推理强度已保存：{chosen}"));
        }
        if let Some(m) = self.services_model.as_mut() {
            if let Some(sel) = m.dsh_selection.as_mut() {
                sel.reasoning_effort = Some(chosen);
            } else {
                m.dsh_selection = Some(DshModelSelection {
                    provider: model.provider_id.clone().unwrap_or_default(),
                    model: model.model_id.clone(),
                    reasoning_effort: Some(chosen),
                });
            }
        }
        self.refresh_services_state();
    }

    fn services_permission_row(
        &mut self,
        model: &DetectedModel,
        row: usize,
        delta: i32,
        edit_workspace: bool,
    ) {
        self.permission_models = vec![model.clone()];
        self.permissions_model_selected = 0;
        if edit_workspace && row == 6 {
            self.start_permission_workspace_edit();
        } else {
            self.adjust_permission_row(row, delta);
            self.services_sync_permission_snapshot(model);
        }
    }

    fn services_sync_permission_snapshot(&mut self, model: &DetectedModel) {
        self.services_model = Some(model.clone());
        self.refresh_services_state();
    }

    fn services_activate_model(&mut self, model: &DetectedModel) {
        let keep_overlay = self.overlay;
        match &model.backend {
            BackendKind::Strata => {
                let target_backend = BackendKind::Strata;
                let target_key = crate::app::multi_model::endpoint_key(&target_backend, &model.model_id);
                let switched = self.active_model_key() != target_key;
                if switched {
                    let target =
                        self.connected_models().into_iter().find(|m| m.key == target_key).unwrap_or_else(
                            || ConnectedModel {
                                key: target_key.clone(),
                                backend: target_backend.clone(),
                                model: model.model_id.clone(),
                                label: "本地 Strata".to_string(),
                                connected: self.strata_status.reachable,
                                running: self.model_is_running(&target_key),
                                dsh_selection: None,
                                project_path: self.workspace_project_path(&target_key, &target_backend),
                            },
                        );
                    self.switch_to_model(&target);
                }
                self.overlay = keep_overlay;
                self.selected_local_model = Some(model.model_id.clone());
                self.local_model_override = true;
                self.config.strata.model = model.model_id.clone();
                if self.backend == BackendKind::Strata {
                    self.local_session.model = model.model_id.clone();
                    if self.local_session.has_conversation() {
                        self.local_session.touch();
                        self.save_local_session();
                    }
                }
                self.persist_config();
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                self.services_sync_model_snapshot();
                self.toast(
                    ToastLevel::Success,
                    if switched {
                        format!("已切换到本地 Strata 模型：{}", model.name)
                    } else {
                        format!("本地 Strata 模型已激活：{}", model.name)
                    },
                );
            }
            BackendKind::Provider(provider_id) => {
                let target_backend = BackendKind::Provider(provider_id.clone());
                let target_key = crate::app::multi_model::endpoint_key(&target_backend, &model.model_id);
                let switched = self.active_model_key() != target_key;
                let is_local = model.local;
                if let Some(p) = self.config.providers.iter_mut().find(|p| &p.id == provider_id) {
                    if !p.models.iter().any(|m| m == &model.model_id) {
                        p.models.push(model.model_id.clone());
                    }
                    p.default_model = model.model_id.clone();
                }
                self.provider_choices.insert(provider_id.clone(), model.model_id.clone());
                if switched {
                    let provider = self.find_provider(provider_id);
                    let label = provider.map(|p| p.name().to_string()).unwrap_or_else(|| provider_id.clone());
                    let target =
                        self.connected_models().into_iter().find(|m| m.key == target_key).unwrap_or_else(
                            || ConnectedModel {
                                key: target_key.clone(),
                                backend: target_backend.clone(),
                                model: model.model_id.clone(),
                                label,
                                connected: provider.is_some_and(|p| p.reachable),
                                running: self.model_is_running(&target_key),
                                dsh_selection: None,
                                project_path: self.workspace_project_path(&target_key, &target_backend),
                            },
                        );
                    self.switch_to_model(&target);
                }
                self.overlay = keep_overlay;
                if !switched && self.backend == BackendKind::Provider(provider_id.clone()) {
                    self.local_session.model = model.model_id.clone();
                    if self.local_session.has_conversation() {
                        self.local_session.touch();
                        self.save_local_session();
                    }
                }
                self.persist_config();
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                self.services_sync_model_snapshot();
                self.toast(
                    ToastLevel::Success,
                    format!("{}模型已切换：{}", if is_local { "本地" } else { "在线" }, model.name),
                );
            }
            BackendKind::Dsh => {
                let selection = model.dsh_selection.clone().or_else(|| {
                    model.provider_id.as_ref().map(|p| DshModelSelection {
                        provider: p.clone(),
                        model: model.model_id.clone(),
                        reasoning_effort: None,
                    })
                });
                let Some(selection) = selection else {
                    self.toast(ToastLevel::Warn, "无法确定 DSH 模型选择");
                    return;
                };
                if self.backend != BackendKind::Dsh && !self.switch_backend_internal(BackendKind::Dsh) {
                    return;
                }
                self.overlay = keep_overlay;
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
                self.services_sync_model_snapshot();
            }
        }
    }
}

impl App {
    // ── 在线提供方连接配置编辑 ───────────────────────────────────────

    pub(crate) fn open_online_provider_editor(&mut self, id: &str) {
        let Some(cfg) = self
            .config
            .providers
            .iter()
            .find(|p| p.id == id && p.kind == ProviderKind::Online)
            .cloned()
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|p| p.id() == id && p.config.kind == ProviderKind::Online)
                    .map(|p| p.config.clone())
            })
        else {
            self.toast(ToastLevel::Warn, format!("未找到在线服务 {id}"));
            return;
        };
        let mk = |label: &'static str, hint: &'static str, value: &str| {
            let mut editor = InputEditor::new(Vec::new());
            editor.set_text(value.to_string());
            LocalServiceFormField { label, hint, editor }
        };
        let fields = vec![
            mk("名称", "服务显示名称", &cfg.name),
            mk("Base URL", "OpenAI 兼容服务地址（/v1 可省略自动补全）", &cfg.base_url),
            mk("API Key", "留空保持不变（当前已保存值不会显示）；输入新值覆盖（AES-256-GCM 加密保存）", ""),
            mk("API Key 环境变量", "可选：环境变量名（如 DEEPSEEK_API_KEY）", &cfg.api_key_env),
            mk("模型列表", "逗号/空格分隔；留空则由服务 /v1/models 自动获取", &cfg.models.join(", ")),
            mk("默认模型", "默认选择的模型", &cfg.default_model),
            mk(
                "余额查询地址",
                "可选自定义余额查询接口；DeepSeek 官方地址自动使用 /user/balance",
                &cfg.balance_url,
            ),
        ];
        self.online_provider_editor = Some(OnlineProviderEditorForm {
            provider_id: cfg.id.clone(),
            title: cfg.effective_name(),
            fields,
            focus: 1,
            error: None,
        });
        self.overlay = Some(OverlayKind::OnlineProviderConfig);
    }

    pub(crate) fn handle_online_provider_editor_key(&mut self, key: KeyEvent) {
        let Some(form) = self.online_provider_editor.as_mut() else {
            self.return_to_online_provider_service("");
            return;
        };
        match key.code {
            KeyCode::Esc => {
                let id = form.provider_id.clone();
                self.online_provider_editor = None;
                self.return_to_online_provider_service(&id);
            }
            KeyCode::Tab | KeyCode::Down => {
                form.focus = (form.focus + 1) % form.fields.len();
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.focus = (form.focus + form.fields.len().saturating_sub(1)) % form.fields.len();
            }
            KeyCode::Enter => self.save_online_provider_editor(),
            _ => {
                if let Some(field) = form.fields.get_mut(form.focus) {
                    let _ = edit_buffer(&mut field.editor, key, false);
                }
            }
        }
    }

    fn return_to_online_provider_service(&mut self, id: &str) {
        let target = if id.is_empty() {
            self.services_service
                .clone()
                .or_else(|| {
                    self.online_service_entries().first().map(|e| ServiceTarget::OnlineProvider(e.id.clone()))
                })
                .unwrap_or(ServiceTarget::Dsh)
        } else {
            ServiceTarget::OnlineProvider(id.to_string())
        };
        self.services_tab = ServicesTab::Online;
        self.services_level = ServicesLevel::Service;
        self.services_service = Some(target);
        self.services_service_selected = 0;
        self.services_service_scroll = 0;
        self.overlay = Some(OverlayKind::Services);
        self.refresh_services_state();
    }

    pub(crate) fn save_online_provider_editor(&mut self) {
        let Some(form) = self.online_provider_editor.take() else { return };
        let values: Vec<String> = form.fields.iter().map(|f| f.editor.text.trim().to_string()).collect();
        let [name, base_url, api_key, api_key_env, models, default_model, balance_url] = values.as_slice()
        else {
            return;
        };
        let Some(idx) = self
            .config
            .providers
            .iter()
            .position(|p| p.id == form.provider_id && p.kind == ProviderKind::Online)
        else {
            self.toast(ToastLevel::Warn, format!("在线服务 {} 不在 config.toml 中", form.provider_id));
            return;
        };
        let mut cfg = self.config.providers[idx].clone();
        cfg.name = if name.is_empty() { cfg.id.clone() } else { name.clone() };
        cfg.base_url = base_url.clone();
        if !api_key.is_empty() {
            cfg.api_key = api_key.clone();
        }
        cfg.api_key_env = api_key_env.clone();
        cfg.models = models
            .split(|c: char| c == ',' || c == '，' || c.is_whitespace())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        if !default_model.is_empty() {
            cfg.default_model = default_model.clone();
        } else if !cfg.models.is_empty() {
            cfg.default_model = cfg.models[0].clone();
        }
        if !cfg.default_model.is_empty() && !cfg.models.is_empty() && !cfg.models.contains(&cfg.default_model)
        {
            cfg.models.insert(0, cfg.default_model.clone());
        }
        cfg.balance_url = balance_url.clone();
        if let Some(err) = cfg.validate() {
            self.online_provider_editor = Some(OnlineProviderEditorForm {
                provider_id: form.provider_id,
                title: form.title,
                fields: form.fields,
                focus: 1,
                error: Some(err),
            });
            self.overlay = Some(OverlayKind::OnlineProviderConfig);
            return;
        }
        self.config.providers[idx] = cfg.clone();
        if let Some(state) = self.providers.iter_mut().find(|p| p.id() == cfg.id) {
            state.config = cfg.clone();
            state.api_key_configured = !cfg.resolved_api_key().is_empty();
        }
        if !cfg.default_model.is_empty() {
            self.provider_choices.insert(cfg.id.clone(), cfg.default_model.clone());
        }
        self.persist_config();
        self.spawn_providers_discover();
        self.refresh_provider_balance(&cfg.id);
        self.toast(
            ToastLevel::Success,
            format!("已保存在线服务 {} 连接配置（自动探测更新中）", cfg.effective_name()),
        );
        self.return_to_online_provider_service(&cfg.id);
    }

    // ── 本地服务在线模型查找与下载 ──────────────────────────────────

    pub(crate) fn open_service_model_search(&mut self, service_id: &str) {
        let Some(svc) = self.local_services.iter().find(|s| s.id == service_id).cloned() else {
            self.toast(ToastLevel::Warn, "未找到本地服务，无法查找在线模型");
            return;
        };
        self.services_service = Some(ServiceTarget::Local(service_id.to_string()));
        let mut query = InputEditor::new(Vec::new());
        query.set_text(String::new());
        let download = self.effective_download_command(service_id);
        self.service_search = Some(ServiceModelSearchState {
            service_id: service_id.to_string(),
            service_name: svc.name.clone(),
            query,
            results: Vec::new(),
            selected: 0,
            scroll: 0,
            focus_results: false,
            searching: false,
            status: if download.trim().is_empty() {
                "未配置下载命令：请先在服务配置中填写 download_command（支持 {model} 占位符）".to_string()
            } else {
                format!("输入模型名称/关键词按 Enter 搜索在线模型（HuggingFace GGUF）；下载命令：{download}")
            },
            error: None,
            seq: 0,
        });
        self.overlay = Some(OverlayKind::ServiceModelSearch);
    }

    fn return_from_service_search(&mut self) {
        let target = self.services_service.clone();
        self.service_search = None;
        self.services_level = ServicesLevel::Service;
        if let Some(target) = target {
            self.services_service = Some(target.clone());
            self.services_tab = target.tab();
            self.sync_services_selection_to_service();
        }
        self.overlay = Some(OverlayKind::Services);
        self.refresh_services_state();
    }

    pub(crate) fn handle_service_model_search_key(&mut self, key: KeyEvent) {
        let Some(search) = self.service_search.as_mut() else {
            self.return_from_service_search();
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl && matches!(key.code, KeyCode::Char('d') | KeyCode::Char('D')) {
            let model = search.query.text.trim().to_string();
            if model.is_empty() {
                search.error = Some("请输入要直接下载的模型名称".to_string());
            } else {
                let service_id = search.service_id.clone();
                search.error = None;
                self.open_service_model_download(&service_id, &model);
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.return_from_service_search();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if !search.results.is_empty() || search.focus_results {
                    search.focus_results = !search.focus_results;
                }
            }
            KeyCode::Enter => {
                if search.focus_results {
                    if let Some(model) = search.results.get(search.selected).cloned() {
                        let service_id = search.service_id.clone();
                        self.open_service_model_download(&service_id, &model);
                    }
                } else {
                    self.start_service_model_search();
                }
            }
            KeyCode::Up | KeyCode::Char('k') if search.focus_results => {
                search.selected = search.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') if search.focus_results => {
                search.selected = (search.selected + 1).min(search.results.len().saturating_sub(1));
            }
            KeyCode::PageUp if search.focus_results => {
                search.selected = search.selected.saturating_sub(8);
            }
            KeyCode::PageDown if search.focus_results => {
                search.selected = (search.selected + 8).min(search.results.len().saturating_sub(1));
            }
            KeyCode::Home if search.focus_results => search.selected = 0,
            KeyCode::End if search.focus_results => {
                search.selected = search.results.len().saturating_sub(1);
            }
            KeyCode::Char('r') | KeyCode::Char('R') if search.focus_results => {
                self.start_service_model_search();
            }
            _ => {
                if !search.focus_results {
                    let _ = edit_buffer(&mut search.query, key, false);
                    if !alt {
                        search.error = None;
                    }
                }
            }
        }
    }

    pub(crate) fn start_service_model_search(&mut self) {
        let Some(search) = self.service_search.as_mut() else { return };
        let query = search.query.text.trim().to_string();
        if query.is_empty() {
            search.error = Some(
                "请输入模型名称或搜索关键词（Tab 到结果后 Enter 下载；Ctrl+D 直接下载输入名称）".to_string(),
            );
            return;
        }
        search.seq = search.seq.saturating_add(1);
        let seq = search.seq;
        search.searching = true;
        search.error = None;
        search.results.clear();
        search.selected = 0;
        search.scroll = 0;
        search.status = format!("正在搜索在线模型：{query} …");
        let http = self.http.clone();
        let tx = self.tx.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            search.searching = false;
            search.error = Some("当前运行时无法执行在线搜索".to_string());
            return;
        };
        handle.spawn(async move {
            let result = search_huggingface_models(&http, &query).await;
            let _ = tx.send(AppEvent::ServiceModelSearchResults { seq, result });
        });
    }

    pub(crate) fn handle_service_model_search_results(
        &mut self,
        seq: u64,
        result: Result<Vec<String>, String>,
    ) {
        let Some(search) = self.service_search.as_mut() else { return };
        if seq != search.seq {
            return;
        }
        search.searching = false;
        match result {
            Ok(results) => {
                search.selected = 0;
                search.scroll = 0;
                search.results = results;
                search.focus_results = !search.results.is_empty();
                search.status = if search.results.is_empty() {
                    "未找到匹配的在线模型；可按 Ctrl+D 直接下载输入名称（如 ollama 模型名）".to_string()
                } else {
                    format!(
                        "找到 {} 个在线模型：Tab 切换搜索/结果，↑↓ 选择，Enter 下载，R 重搜，Esc 返回服务",
                        search.results.len()
                    )
                };
                search.error = None;
            }
            Err(err) => {
                search.searching = false;
                search.error = Some(err);
                search.status = "在线搜索失败；可按 Ctrl+D 直接下载输入名称或检查网络后 R 重试".to_string();
            }
        }
    }

    // ── 认证/配置弹层返回服务设置 ───────────────────────────────────

    pub(crate) fn services_return_from_pending(&mut self) -> bool {
        let Some(ret) = self.services_pending_return.take() else { return false };
        match ret {
            ServicesPendingReturn::Service(target) => self.open_services_overlay_at(target),
            ServicesPendingReturn::OnlineList => self.open_services_online_list(),
        }
        true
    }

    pub(crate) fn services_after_quick_key_provider(&mut self, id: &str) {
        if matches!(self.services_pending_return, Some(ServicesPendingReturn::OnlineList)) {
            self.services_pending_return =
                Some(ServicesPendingReturn::Service(ServiceTarget::OnlineProvider(id.to_string())));
        }
    }

    pub(crate) fn open_services_online_list(&mut self) {
        self.open_services_overlay_inner(None);
        self.services_tab = ServicesTab::Online;
        self.services_level = ServicesLevel::List;
        self.services_service = None;
        self.services_selected = self.initial_services_selection(ServicesTab::Online);
        self.services_scroll = 0;
        self.overlay = Some(OverlayKind::Services);
    }
}

async fn search_huggingface_models(client: &Client, query: &str) -> Result<Vec<String>, String> {
    let encoded = percent_encode_query(query);
    let url = format!(
        "https://huggingface.co/api/models?search={encoded}&filter=gguf&limit=20&sort=downloads&direction=-1"
    );
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(12))
        .header("User-Agent", "rmat/0.31")
        .send()
        .await
        .map_err(|e| format!("在线模型搜索请求失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "在线模型搜索返回 HTTP {}：{}",
            status.as_u16(),
            truncate_display(text.trim(), 120)
        ));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("解析在线模型搜索结果失败：{e}"))?;
    let mut out = Vec::new();
    if let Some(arr) = value.as_array() {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                let id = id.trim();
                if !id.is_empty() && !out.iter().any(|x: &String| x == id) {
                    out.push(id.to_string());
                }
            }
        }
    }
    Ok(out)
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::new();
    for b in input.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}
