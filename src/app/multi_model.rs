//! 多模型工作区：每个模型端点拥有独立项目、会话与记录；已激活模型可随时切换，
//! 后台生成任务继续把流式结果写回所属模型工作区。

use std::collections::HashSet;

use super::*;
use crate::config::ModelWorkspaceState;

#[derive(Default)]
pub struct ModelRuntime {
    pub local_generating: bool,
    pub local_task: Option<JoinHandle<()>>,
    pub local_tool_turn: Option<LocalToolTurn>,
    pub active_local_seq: u64,
    pub dsh_polling: bool,
    pub dsh_task: Option<JoinHandle<()>>,
    pub dsh_run_state: DshRunState,
    pub active_dsh_turn_seq: u64,
    pub current_request_text: Option<String>,
    pub active_request_submitted_at: Option<i64>,
}

#[derive(Default)]
pub struct ModelWorkspace {
    pub key: String,
    pub backend: BackendKind,
    pub model: String,
    pub label: String,
    pub local_session: Option<Session>,
    pub dsh_active_session: Option<String>,
    pub dsh_title: Option<String>,
    pub dsh_messages: Vec<Message>,
    pub dsh_project_path: String,
    pub dsh_prj_dir: String,
    pub dsh_ud_dir: String,
    pub dsh_selected_model: Option<DshModelSelection>,
    pub runtime: ModelRuntime,
}

#[derive(Debug, Clone)]
pub struct ConnectedModel {
    pub key: String,
    pub backend: BackendKind,
    pub model: String,
    pub label: String,
    pub connected: bool,
    pub running: bool,
    pub dsh_selection: Option<DshModelSelection>,
    pub project_path: String,
}

impl ConnectedModel {
    pub fn display_name(&self) -> String {
        if self.model.trim().is_empty() || self.model == "默认模型" {
            self.label.clone()
        } else {
            format!("{} · {}", self.label, self.model)
        }
    }
}

pub(crate) struct ModelSpaceRunUpdate<'a> {
    pub content: &'a str,
    pub reasoning: &'a str,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

pub(crate) struct ModelSpaceRunOutcome {
    pub content: Option<String>,
    pub reasoning: Option<String>,
    pub usage: ChatUsage,
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

pub(crate) fn endpoint_key(backend: &BackendKind, model: &str) -> String {
    let model = model.trim();
    match backend {
        BackendKind::Strata => format!("strata::{model}"),
        BackendKind::Dsh => format!("dsh::{model}"),
        BackendKind::Provider(id) => format!("provider:{id}::{model}"),
    }
}

impl App {
    pub(crate) fn active_local_seq_value(&self) -> u64 {
        if self.active_local_seq != 0 {
            self.active_local_seq
        } else if let Some(turn) = self.local_tool_turn.as_ref() {
            turn.seq
        } else {
            self.local_seq
        }
    }

    pub(crate) fn canonical_dsh_model_key(&self) -> String {
        if let Some(sel) = &self.dsh_selected_model {
            let text = sel.to_config_string();
            if !text.trim().is_empty() {
                return text;
            }
        }
        let cfg = self.config.dsh.model.trim();
        if !cfg.is_empty() { cfg.to_string() } else { "default".to_string() }
    }

    pub fn active_model_key(&self) -> String {
        let model = match &self.backend {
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
        };
        endpoint_key(&self.backend, &model)
    }

    fn active_project_for_model(&self, backend: &BackendKind) -> String {
        match backend {
            BackendKind::Dsh => self.dsh_project_path.trim().to_string(),
            _ => self.local_session.project_path.trim().to_string(),
        }
    }

    pub(crate) fn workspace_project_path(&self, key: &str, backend: &BackendKind) -> String {
        let active_key = self.active_model_key();
        if key == active_key {
            return self.active_project_for_model(backend);
        }
        if let Some(link) = self.model_workspace_links.get(key) {
            return match backend {
                BackendKind::Dsh => link.dsh_project_path.clone(),
                _ => link.local_project_path.clone(),
            };
        }
        if let Some(space) = self.model_spaces.get(key) {
            return match backend {
                BackendKind::Dsh => space.dsh_project_path.clone(),
                _ => space.local_session.as_ref().map(|s| s.project_path.clone()).unwrap_or_default(),
            };
        }
        String::new()
    }

    pub(crate) fn model_is_running(&self, key: &str) -> bool {
        if self.model_runs.iter().any(|run| run.model_key == key && run.status == ModelRunStatus::Running) {
            return true;
        }
        let active_key = self.active_model_key();
        if key == active_key {
            match &self.backend {
                BackendKind::Dsh => return self.dsh_polling,
                _ => return self.local_generating,
            }
        }
        self.model_spaces
            .get(key)
            .is_some_and(|space| space.runtime.local_generating || space.runtime.dsh_polling)
    }

    /// 所有可用/已连接的模型端点（本地 Strata、在线 DSH、已启用自定义提供方）。
    pub fn connected_models(&self) -> Vec<ConnectedModel> {
        let mut out: Vec<ConnectedModel> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut push = |entry: ConnectedModel| {
            if seen.insert(entry.key.clone()) {
                out.push(entry);
            }
        };

        let strata_connected =
            self.strata_status.reachable || matches!(self.strata_lifecycle, StrataLifecycle::Running);
        let strata_known = self.backend == BackendKind::Strata
            || self.model_spaces.keys().any(|k| k.starts_with("strata::"))
            || self.model_workspace_links.keys().any(|k| k.starts_with("strata::"));
        if strata_connected || strata_known {
            let model = self.effective_local_model();
            let key = endpoint_key(&BackendKind::Strata, &model);
            let running = self.model_is_running(&key);
            let project_path = self.workspace_project_path(&key, &BackendKind::Strata);
            push(ConnectedModel {
                key,
                backend: BackendKind::Strata,
                model,
                label: "本地 Strata".to_string(),
                connected: strata_connected,
                running,
                dsh_selection: None,
                project_path,
            });
        }

        let dsh_connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        let dsh_known = self.backend == BackendKind::Dsh
            || self.model_spaces.keys().any(|k| k.starts_with("dsh::"))
            || self.model_workspace_links.keys().any(|k| k.starts_with("dsh::"));
        if dsh_connected || dsh_known {
            let model_key = self.canonical_dsh_model_key();
            let key = endpoint_key(&BackendKind::Dsh, &model_key);
            let running = self.model_is_running(&key);
            let project_path = self.workspace_project_path(&key, &BackendKind::Dsh);
            let display_model = if model_key == "default" { "默认模型".to_string() } else { model_key };
            push(ConnectedModel {
                key,
                backend: BackendKind::Dsh,
                model: display_model,
                label: "在线 DSH".to_string(),
                connected: dsh_connected,
                running,
                dsh_selection: self.dsh_selected_model.clone(),
                project_path,
            });
        }

        for provider in &self.providers {
            if !provider.config.enabled {
                continue;
            }
            let backend = BackendKind::Provider(provider.id().to_string());
            let active_provider = self.backend == backend;
            let prefix = format!("provider:{}::", provider.id());
            let known = self.model_spaces.keys().any(|k| k.starts_with(&prefix))
                || self.model_workspace_links.keys().any(|k| k.starts_with(&prefix));
            if !provider.reachable && !active_provider && !known {
                continue;
            }
            let Some(model) = self.effective_provider_model(provider) else {
                continue;
            };
            let key = endpoint_key(&backend, &model);
            let running = self.model_is_running(&key);
            let project_path = self.workspace_project_path(&key, &backend);
            push(ConnectedModel {
                key,
                backend,
                model,
                label: provider.name(),
                connected: provider.reachable,
                running,
                dsh_selection: None,
                project_path,
            });
        }

        drop(push);
        // 已保存但暂时离线/切换模型的已运行工作区也保留在列表中，便于回看记录。
        let mut extras: Vec<(String, ModelWorkspaceState)> =
            self.model_workspace_links.iter().map(|(key, link)| (key.clone(), link.clone())).collect();
        extras.sort_by(|a, b| a.0.cmp(&b.0));
        for (key, link) in extras {
            if !seen.insert(key.clone()) {
                continue;
            }
            let Some(backend) = BackendKind::parse(&link.backend) else { continue };
            let running = self.model_is_running(&key);
            let project_path = self.workspace_project_path(&key, &backend);
            out.push(ConnectedModel {
                key,
                backend,
                model: link.model.clone(),
                label: if link.label.trim().is_empty() { "模型".to_string() } else { link.label.clone() },
                connected: false,
                running,
                dsh_selection: None,
                project_path,
            });
        }
        out
    }

    pub(crate) fn active_workspace_link(&self) -> ModelWorkspaceState {
        let key = self.active_model_key();
        let backend = self.backend.key();
        let model = match &self.backend {
            BackendKind::Dsh => self.canonical_dsh_model_key(),
            _ => self.active_model_label(),
        };
        let label = self.backend_display_name();
        match &self.backend {
            BackendKind::Dsh => ModelWorkspaceState {
                key,
                backend,
                model,
                label,
                local_session_id: String::new(),
                local_project_path: String::new(),
                dsh_session_id: self.dsh_active_session.clone().unwrap_or_default(),
                dsh_title: self.dsh_title.clone().unwrap_or_default(),
                dsh_project_path: self.dsh_project_path.trim().to_string(),
                dsh_model: self.dsh_selected_model.as_ref().map(|m| m.to_config_string()).unwrap_or_default(),
                local_prj_dir: String::new(),
                local_ud_dir: String::new(),
                dsh_prj_dir: self.dsh_prj_dir.trim().to_string(),
                dsh_ud_dir: self.dsh_ud_dir.trim().to_string(),
            },
            _ => ModelWorkspaceState {
                key,
                backend,
                model,
                label,
                local_session_id: self.local_session.id.clone(),
                local_project_path: self.local_session.project_path.trim().to_string(),
                dsh_session_id: String::new(),
                dsh_title: String::new(),
                dsh_project_path: String::new(),
                dsh_model: String::new(),
                local_prj_dir: self.local_session.prj_dir.trim().to_string(),
                local_ud_dir: self.local_session.ud_dir.trim().to_string(),
                dsh_prj_dir: String::new(),
                dsh_ud_dir: String::new(),
            },
        }
    }

    pub(crate) fn workspace_link_from_space(space: &ModelWorkspace) -> ModelWorkspaceState {
        ModelWorkspaceState {
            key: space.key.clone(),
            backend: space.backend.key(),
            model: space.model.clone(),
            label: space.label.clone(),
            local_session_id: space.local_session.as_ref().map(|s| s.id.clone()).unwrap_or_default(),
            local_project_path: space
                .local_session
                .as_ref()
                .map(|s| s.project_path.trim().to_string())
                .unwrap_or_default(),
            dsh_session_id: space.dsh_active_session.clone().unwrap_or_default(),
            dsh_title: space.dsh_title.clone().unwrap_or_default(),
            dsh_project_path: space.dsh_project_path.trim().to_string(),
            dsh_model: space.dsh_selected_model.as_ref().map(|m| m.to_config_string()).unwrap_or_default(),
            local_prj_dir: space
                .local_session
                .as_ref()
                .map(|s| s.prj_dir.trim().to_string())
                .unwrap_or_default(),
            local_ud_dir: space
                .local_session
                .as_ref()
                .map(|s| s.ud_dir.trim().to_string())
                .unwrap_or_default(),
            dsh_prj_dir: space.dsh_prj_dir.trim().to_string(),
            dsh_ud_dir: space.dsh_ud_dir.trim().to_string(),
        }
    }

    pub(crate) fn refresh_model_workspace_links(&mut self) {
        for space in self.model_spaces.values() {
            let link = Self::workspace_link_from_space(space);
            self.model_workspace_links.insert(link.key.clone(), link);
        }
        let active = self.active_workspace_link();
        self.model_workspace_links.insert(active.key.clone(), active);
    }

    /// 把当前激活模型的项目/会话/运行时任务停放到工作区表，并重置活动运行时字段。
    pub(crate) fn save_active_model_space(&mut self) {
        let key = self.active_model_key();
        let backend = self.backend.clone();
        let model = match &backend {
            BackendKind::Dsh => self.canonical_dsh_model_key(),
            _ => self.active_model_label(),
        };
        let label = self.backend_display_name();
        let mut space =
            ModelWorkspace { key: key.clone(), backend: backend.clone(), model, label, ..Default::default() };
        match &backend {
            BackendKind::Dsh => {
                if self.dsh_active_session.is_some() && !self.dsh_messages.is_empty() {
                    self.save_dsh_cache();
                }
                space.dsh_active_session = self.dsh_active_session.clone();
                space.dsh_title = self.dsh_title.clone();
                space.dsh_messages = self.dsh_messages.clone();
                space.dsh_project_path = self.dsh_project_path.clone();
                space.dsh_prj_dir = self.dsh_prj_dir.clone();
                space.dsh_ud_dir = self.dsh_ud_dir.clone();
                space.dsh_selected_model = self.dsh_selected_model.clone();
            }
            _ => {
                if self.local_session.has_conversation() || self.local_generating {
                    self.local_session.touch();
                    let _ = self.store.save(&self.local_session);
                }
                space.local_session = Some(self.local_session.clone());
            }
        }
        space.runtime = ModelRuntime {
            local_generating: self.local_generating,
            local_task: self.local_task.take(),
            local_tool_turn: self.local_tool_turn.take(),
            active_local_seq: self.active_local_seq,
            dsh_polling: self.dsh_polling,
            dsh_task: self.dsh_task.take(),
            dsh_run_state: std::mem::take(&mut self.dsh_run_state),
            active_dsh_turn_seq: self.active_dsh_turn_seq,
            current_request_text: self.current_request_text.take(),
            active_request_submitted_at: self.active_request_submitted_at.take(),
        };
        // 活动运行时槽位等待载入目标模型；后台任务通过事件继续更新所属工作区。
        self.local_generating = false;
        self.local_task = None;
        self.local_tool_turn = None;
        self.active_local_seq = 0;
        self.dsh_polling = false;
        self.dsh_task = None;
        self.dsh_run_state = DshRunState::default();
        self.active_dsh_turn_seq = 0;
        self.current_request_text = None;
        self.active_request_submitted_at = None;

        let link = Self::workspace_link_from_space(&space);
        self.model_workspace_links.insert(key.clone(), link);
        self.model_spaces.insert(key, space);
        self.refresh_model_workspace_links();
    }

    fn build_workspace_for_target(&self, target: &ConnectedModel) -> ModelWorkspace {
        let link = self.model_workspace_links.get(&target.key).cloned().unwrap_or_default();
        let target_workspace = self.config.permissions_for_model(&target.key).workspace.trim().to_string();
        let mut space = ModelWorkspace {
            key: target.key.clone(),
            backend: target.backend.clone(),
            model: target.model.clone(),
            label: target.label.clone(),
            dsh_prj_dir: link.dsh_prj_dir.clone(),
            dsh_ud_dir: link.dsh_ud_dir.clone(),
            ..Default::default()
        };
        match &target.backend {
            BackendKind::Dsh => {
                let sid = link.dsh_session_id.trim().to_string();
                let cached =
                    if sid.is_empty() {
                        None
                    } else {
                        self.store.load(&sid).ok().flatten().or_else(|| {
                            self.store.load_from_project(&sid, &link.dsh_project_path).ok().flatten()
                        })
                    };
                if let Some(session) = cached {
                    if !session.messages.is_empty() {
                        space.dsh_messages = session.messages;
                    }
                    if !session.title.trim().is_empty() {
                        space.dsh_title = Some(session.title);
                    }
                    if !session.project_path.trim().is_empty() {
                        space.dsh_project_path = session.project_path;
                    }
                }
                if !sid.is_empty() {
                    space.dsh_active_session = Some(sid);
                }
                if space.dsh_title.is_none() && !link.dsh_title.trim().is_empty() {
                    space.dsh_title = Some(link.dsh_title.clone());
                }
                if space.dsh_project_path.trim().is_empty() {
                    if !link.dsh_project_path.trim().is_empty() {
                        space.dsh_project_path = link.dsh_project_path.clone();
                    } else if !self.dsh_project_path.trim().is_empty() {
                        space.dsh_project_path = self.dsh_project_path.clone();
                    } else if !target_workspace.is_empty() {
                        space.dsh_project_path = target_workspace.clone();
                    } else {
                        space.dsh_project_path = self.config.dsh.default_cwd.trim().to_string();
                    }
                }
                space.dsh_selected_model =
                    target.dsh_selection.clone().or_else(|| self.dsh_selected_model.clone());
            }
            _ => {
                let mut session = if !link.local_session_id.trim().is_empty() {
                    self.store.load(&link.local_session_id).ok().flatten().or_else(|| {
                        self.store
                            .load_from_project(&link.local_session_id, &link.local_project_path)
                            .ok()
                            .flatten()
                    })
                } else {
                    None
                }
                .unwrap_or_else(|| Session::new(target.backend.key(), target.model.clone()));
                session.backend = target.backend.key();
                session.model = target.model.clone();
                if session.project_path.trim().is_empty() {
                    if !link.local_project_path.trim().is_empty() {
                        session.project_path = link.local_project_path;
                    } else {
                        session.project_path = self.current_project_path();
                    }
                }
                space.local_session = Some(session);
            }
        }
        space
    }

    /// 切换活动模型：保存当前模型工作区，并载入目标模型的项目、会话与记录。
    pub(crate) fn switch_to_model(&mut self, target: &ConnectedModel) {
        if target.key == self.active_model_key() {
            self.toast(ToastLevel::Info, format!("已是当前模型：{}", target.display_name()));
            return;
        }
        self.save_active_model_space();
        let mut space =
            self.model_spaces.remove(&target.key).unwrap_or_else(|| self.build_workspace_for_target(target));
        // 更新模型选择状态
        self.backend = target.backend.clone();
        match &target.backend {
            BackendKind::Strata => {
                self.selected_local_model = Some(target.model.clone());
                self.local_model_override = true;
            }
            BackendKind::Provider(id) => {
                self.provider_choices.insert(id.clone(), target.model.clone());
            }
            BackendKind::Dsh => {
                self.dsh_selected_model =
                    space.dsh_selected_model.clone().or_else(|| target.dsh_selection.clone());
            }
        }
        let runtime = std::mem::take(&mut space.runtime);
        match &target.backend {
            BackendKind::Dsh => {
                self.dsh_active_session = space.dsh_active_session.take();
                self.dsh_title = space.dsh_title.take();
                self.dsh_messages = std::mem::take(&mut space.dsh_messages);
                self.dsh_project_path = space.dsh_project_path.clone();
                self.dsh_prj_dir = space.dsh_prj_dir.clone();
                self.dsh_ud_dir = space.dsh_ud_dir.clone();
                self.dsh_loading_session = false;
                self.dsh_polling = runtime.dsh_polling;
                self.dsh_task = runtime.dsh_task;
                self.dsh_run_state = runtime.dsh_run_state;
                self.active_dsh_turn_seq = runtime.active_dsh_turn_seq;
                self.local_generating = false;
                self.local_task = None;
                self.local_tool_turn = None;
                self.active_local_seq = 0;
            }
            _ => {
                let mut session = space
                    .local_session
                    .take()
                    .unwrap_or_else(|| Session::new(target.backend.key(), target.model.clone()));
                session.backend = target.backend.key();
                session.model = target.model.clone();
                self.local_session = session;
                self.local_generating = runtime.local_generating;
                self.local_task = runtime.local_task;
                self.local_tool_turn = runtime.local_tool_turn;
                self.active_local_seq = runtime.active_local_seq;
                self.dsh_polling = false;
                self.dsh_task = None;
                self.dsh_run_state = DshRunState::default();
                self.active_dsh_turn_seq = 0;
            }
        }
        self.current_request_text = runtime.current_request_text;
        self.active_request_submitted_at = runtime.active_request_submitted_at;
        self.pane_focus = PaneFocus::Input;
        self.overlay = None;
        self.scroll = 0;
        self.think_scroll = 0;
        self.tool_scroll = 0;
        self.reset_thinking_view();
        self.sync_terminal_cwd();
        self.refresh_local_sessions();
        self.refresh_model_workspace_links();
        self.history_project_filter = None;
        self.refresh_history_entries_following_current();
        self.save_workspace_state();
        self.toast(ToastLevel::Info, format!("已切换模型：{}", target.display_name()));
    }

    pub(crate) fn cycle_connected_model(&mut self, reverse: bool) {
        let models = self.connected_models();
        if models.len() <= 1 {
            self.toast(ToastLevel::Info, "仅有一个可用模型；可连接更多提供方后切换");
            return;
        }
        let current = self.active_model_key();
        let idx = models.iter().position(|m| m.key == current).unwrap_or(0);
        let next = if reverse { (idx + models.len() - 1) % models.len() } else { (idx + 1) % models.len() };
        let target = models[next].clone();
        self.switch_to_model(&target);
    }

    // ───────────── 后台模型事件路由（切换模型后继续更新原模型工作区） ─────────────

    pub(crate) fn route_background_local_stream(
        &mut self,
        session_id: &str,
        assistant_id: &str,
        item: ChatStreamItem,
    ) {
        let Some(space) = self.model_spaces.values_mut().find(|space| {
            space.runtime.local_generating && space.local_session.as_ref().is_some_and(|s| s.id == session_id)
        }) else {
            return;
        };
        let Some(session) = space.local_session.as_mut() else { return };
        let Some(msg) = session.messages.iter_mut().find(|m| m.id == assistant_id) else {
            return;
        };
        match item {
            ChatStreamItem::Content(text) => msg.content.push_str(&text),
            ChatStreamItem::Reasoning(text) => {
                msg.reasoning.get_or_insert_with(String::new).push_str(&text);
            }
            ChatStreamItem::Usage { prompt_tokens, completion_tokens, total_tokens } => {
                let stats = msg.stats.get_or_insert_with(MessageStats::default);
                stats.prompt_tokens = prompt_tokens;
                stats.completion_tokens = completion_tokens;
                stats.total_tokens = total_tokens;
            }
        }
    }

    pub(crate) fn handle_background_local_done(
        &mut self,
        session_id: &str,
        assistant_id: &str,
        result: Result<ChatOutcome, String>,
    ) -> bool {
        let key = self
            .model_spaces
            .iter()
            .find(|(_, space)| {
                space.runtime.local_generating
                    && space.local_session.as_ref().is_some_and(|s| s.id == session_id)
            })
            .map(|(key, _)| key.clone());
        let Some(key) = key else { return false };
        let Some(space) = self.model_spaces.get_mut(&key) else { return false };
        let label = space.label.clone();
        let model = space.model.clone();
        let submitted = space.runtime.active_request_submitted_at;
        let mut stored_session: Option<Session> = None;
        let mut failed = false;
        let mut skipped_tools = false;
        if let Some(session) = space.local_session.as_mut() {
            if let Some(msg) = session.messages.iter_mut().find(|m| m.id == assistant_id) {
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
                        if !outcome.content.trim().is_empty() {
                            msg.content = outcome.content.clone();
                        }
                        if !outcome.reasoning.trim().is_empty() {
                            msg.reasoning = Some(outcome.reasoning.clone());
                        }
                        msg.stats = Some(MessageStats {
                            prompt_tokens: outcome.usage.prompt_tokens,
                            completion_tokens: outcome.usage.completion_tokens,
                            total_tokens: total,
                            cache_read_tokens: None,
                            cache_write_tokens: None,
                            tok_per_sec: tps,
                            elapsed_ms: Some(outcome.elapsed_ms),
                        });
                        if !outcome.tool_calls.is_empty() {
                            skipped_tools = true;
                            msg.error = Some(
                                "模型在后台运行时返回了工具调用；后台不执行交互式工具，请切换回该模型重新发送"
                                    .to_string(),
                            );
                        } else if msg.content.trim().is_empty()
                            && msg.reasoning.as_deref().unwrap_or("").trim().is_empty()
                        {
                            msg.content = "（模型没有返回内容）".to_string();
                        }
                    }
                    Err(err) => {
                        failed = true;
                        msg.error = Some(err);
                    }
                }
            }
            let _ = record_request_elapsed(&mut session.messages, submitted, now_millis());
            session.touch();
            stored_session = Some(session.clone());
        }
        space.runtime.local_generating = false;
        space.runtime.local_task = None;
        space.runtime.local_tool_turn = None;
        space.runtime.active_local_seq = 0;
        space.runtime.current_request_text = None;
        space.runtime.active_request_submitted_at = None;
        if let Some(session) = stored_session {
            let _ = self.store.save(&session);
        }
        self.refresh_model_workspace_links();
        self.save_workspace_state();
        let level = if failed || skipped_tools { ToastLevel::Warn } else { ToastLevel::Success };
        self.toast(
            level,
            format!(
                "后台模型 {label} · {model} {}（切换模型可查看记录）",
                if failed {
                    "请求失败"
                } else if skipped_tools {
                    "已完成（工具调用未在后台执行）"
                } else {
                    "已完成"
                }
            ),
        );
        if !failed {
            self.play_completion_sound();
        }
        true
    }

    fn save_space_dsh_cache(&mut self, key: &str) {
        let Some(space) = self.model_spaces.get(key) else { return };
        let Some(active) = space.dsh_active_session.clone() else { return };
        if space.dsh_messages.is_empty() {
            return;
        }
        let has_content = space.dsh_messages.iter().any(|m| matches!(m.role, Role::User | Role::Assistant));
        if !has_content {
            return;
        }
        let title = space
            .dsh_title
            .as_deref()
            .map(plain_title)
            .filter(|t| !t.trim().is_empty() && t != "未命名会话")
            .unwrap_or_else(|| title_for_messages(&space.dsh_messages));
        let model = space
            .dsh_selected_model
            .as_ref()
            .map(|m| m.to_config_string())
            .unwrap_or_else(|| space.model.clone());
        let existing = self.store.load(&active).ok().flatten();
        let session = Session::dsh_cache(
            &active,
            &title,
            &model,
            &space.dsh_project_path,
            space.dsh_messages.clone(),
            existing.as_ref(),
        );
        if self.store.save(&session).is_ok() {
            if let Some(space) = self.model_spaces.get_mut(key) {
                space.dsh_title = Some(title);
            }
            let link = self.model_spaces.get(key).map(Self::workspace_link_from_space);
            if let Some(link) = link {
                self.model_workspace_links.insert(link.key.clone(), link);
            }
        }
    }

    pub(crate) fn handle_background_dsh_session_created(
        &mut self,
        turn_seq: u64,
        session_id: String,
    ) -> bool {
        let Some(space) = self
            .model_spaces
            .values_mut()
            .find(|space| space.runtime.dsh_polling && space.runtime.active_dsh_turn_seq == turn_seq)
        else {
            return false;
        };
        space.dsh_active_session = Some(session_id);
        space.dsh_title = None;
        space.runtime.dsh_run_state = DshRunState::default();
        let link = Self::workspace_link_from_space(space);
        self.model_workspace_links.insert(link.key.clone(), link);
        true
    }

    pub(crate) fn handle_background_dsh_update(
        &mut self,
        turn_seq: u64,
        session_id: &str,
        update: DshTurnUpdate,
    ) -> bool {
        let Some(space) = self.model_spaces.values_mut().find(|space| {
            space.runtime.dsh_polling
                && (space.runtime.active_dsh_turn_seq == turn_seq
                    || space.dsh_active_session.as_deref() == Some(session_id))
        }) else {
            return false;
        };
        let mut next_messages = update.messages;
        carry_user_request_timing(&space.dsh_messages, &mut next_messages);
        space.dsh_messages = next_messages;
        if let Some(start) = space.runtime.active_request_submitted_at
            && let Some(user) = space.dsh_messages.iter_mut().rev().find(|m| m.role == Role::User)
        {
            user.created_at = start;
        }
        space.runtime.dsh_run_state = update.state;
        if update.finished {
            space.runtime.dsh_polling = false;
        }
        true
    }

    pub(crate) fn handle_background_dsh_finished(
        &mut self,
        turn_seq: u64,
        session_id: &str,
        result: Result<(), String>,
        sessions: Option<Result<Vec<DshSessionSummary>, String>>,
    ) -> bool {
        let key = self
            .model_spaces
            .iter()
            .find(|(_, space)| {
                space.runtime.dsh_polling
                    && (space.runtime.active_dsh_turn_seq == turn_seq
                        || space.dsh_active_session.as_deref() == Some(session_id))
            })
            .map(|(key, _)| key.clone());
        let Some(key) = key else { return false };
        let label = {
            let space = self.model_spaces.get_mut(&key).expect("space exists");
            space.runtime.dsh_polling = false;
            space.runtime.dsh_task = None;
            if let Err(error) = &result {
                space.dsh_messages.push(Message::system(format!("DSH 回合失败：{error}")));
            }
            if let Some(Ok(list)) = sessions {
                self.dsh_sessions = list;
                if let Some(active) = &space.dsh_active_session
                    && let Some(found) = self.dsh_sessions.iter().find(|s| &s.id == active)
                {
                    let generic = space
                        .dsh_title
                        .as_deref()
                        .map(str::trim)
                        .is_none_or(|v| v.is_empty() || v == "新会话" || v == "未命名会话");
                    if generic {
                        space.dsh_title = Some(found.title.clone());
                    }
                }
            }
            let submitted = space.runtime.active_request_submitted_at.take();
            let _ = record_request_elapsed(&mut space.dsh_messages, submitted, now_millis());
            space.runtime.current_request_text = None;
            format!("{} · {}", space.label, space.model)
        };
        self.save_space_dsh_cache(&key);
        self.refresh_model_workspace_links();
        self.save_workspace_state();
        let failed = result.is_err();
        self.toast(
            if failed { ToastLevel::Warn } else { ToastLevel::Success },
            format!(
                "后台模型 {label} {}（切换模型可查看记录）",
                if failed { "DSH 回合失败" } else { "已完成" }
            ),
        );
        if !failed {
            self.play_completion_sound();
        }
        true
    }

    // ───────────── /parallel 并行任务写入各模型自己的工作区/会话 ─────────────

    pub(crate) fn prepare_parallel_model_run(
        &mut self,
        backend: &BackendKind,
        model: &str,
        label: &str,
        selection: Option<&DshModelSelection>,
        prompt: &str,
    ) -> (String, String) {
        let key = endpoint_key(backend, model);
        let assistant = Message::assistant_pending(model.to_string());
        let assistant_id = assistant.id.clone();
        let mut user = Message::user(prompt.to_string());
        user.created_at = now_millis();
        if key == self.active_model_key() {
            match backend {
                BackendKind::Dsh => {
                    self.dsh_messages.push(user);
                    self.dsh_messages.push(assistant);
                    if let Some(sel) = selection {
                        self.dsh_selected_model = Some(sel.clone());
                    }
                    self.save_dsh_cache();
                }
                _ => {
                    self.local_session.backend = backend.key();
                    if self.local_session.model.trim().is_empty() {
                        self.local_session.model = model.to_string();
                    }
                    self.local_session.messages.push(user);
                    self.local_session.messages.push(assistant);
                    self.save_local_session();
                }
            }
            self.refresh_model_workspace_links();
            return (assistant_id, key);
        }
        if !self.model_spaces.contains_key(&key) {
            let target = ConnectedModel {
                key: key.clone(),
                backend: backend.clone(),
                model: model.to_string(),
                label: label.to_string(),
                connected: true,
                running: true,
                dsh_selection: selection.cloned(),
                project_path: String::new(),
            };
            let space = self.build_workspace_for_target(&target);
            self.model_spaces.insert(key.clone(), space);
        }
        let mut save_session: Option<Session> = None;
        if let Some(space) = self.model_spaces.get_mut(&key) {
            match backend {
                BackendKind::Dsh => {
                    if let Some(sel) = selection {
                        space.dsh_selected_model = Some(sel.clone());
                    }
                    space.dsh_messages.push(user);
                    space.dsh_messages.push(assistant);
                }
                _ => {
                    let session = space
                        .local_session
                        .get_or_insert_with(|| Session::new(backend.key(), model.to_string()));
                    session.backend = backend.key();
                    session.model = model.to_string();
                    session.messages.push(user);
                    session.messages.push(assistant);
                    save_session = Some(session.clone());
                }
            }
        }
        if let Some(session) = save_session {
            let _ = self.store.save(&session);
        }
        self.refresh_model_workspace_links();
        (assistant_id, key)
    }

    fn find_model_space_message_mut<'a>(
        &'a mut self,
        key: &str,
        assistant_id: &str,
        backend: &BackendKind,
    ) -> Option<&'a mut Message> {
        if key == self.active_model_key() {
            match backend {
                BackendKind::Dsh => {
                    return self.dsh_messages.iter_mut().find(|m| m.id == assistant_id);
                }
                _ => return self.local_session.messages.iter_mut().find(|m| m.id == assistant_id),
            }
        }
        let space = self.model_spaces.get_mut(key)?;
        match backend {
            BackendKind::Dsh => space.dsh_messages.iter_mut().find(|m| m.id == assistant_id),
            _ => space.local_session.as_mut()?.messages.iter_mut().find(|m| m.id == assistant_id),
        }
    }

    pub(crate) fn model_space_run_stream(
        &mut self,
        run_id: u64,
        model_key: &str,
        assistant_id: &str,
        item: &ChatStreamItem,
    ) {
        let backend = self
            .model_runs
            .iter()
            .find(|r| r.id == run_id)
            .map(|r| r.backend.clone())
            .unwrap_or(BackendKind::Strata);
        let Some(msg) = self.find_model_space_message_mut(model_key, assistant_id, &backend) else {
            return;
        };
        match item {
            ChatStreamItem::Content(text) => msg.content.push_str(text),
            ChatStreamItem::Reasoning(text) => {
                msg.reasoning.get_or_insert_with(String::new).push_str(text);
            }
            ChatStreamItem::Usage { prompt_tokens, completion_tokens, total_tokens } => {
                let stats = msg.stats.get_or_insert_with(MessageStats::default);
                stats.prompt_tokens = *prompt_tokens;
                stats.completion_tokens = *completion_tokens;
                stats.total_tokens = *total_tokens;
            }
        }
        if model_key == self.active_model_key() {
            let _ = backend;
        }
    }

    pub(crate) fn model_space_run_update(
        &mut self,
        run_id: u64,
        model_key: &str,
        assistant_id: &str,
        update: &ModelSpaceRunUpdate<'_>,
    ) {
        let backend = self
            .model_runs
            .iter()
            .find(|r| r.id == run_id)
            .map(|r| r.backend.clone())
            .unwrap_or(BackendKind::Strata);
        let Some(msg) = self.find_model_space_message_mut(model_key, assistant_id, &backend) else {
            return;
        };
        msg.content = update.content.to_string();
        msg.reasoning = Some(update.reasoning.to_string());
        if update.prompt_tokens.is_some()
            || update.completion_tokens.is_some()
            || update.total_tokens.is_some()
        {
            let stats = msg.stats.get_or_insert_with(MessageStats::default);
            if update.prompt_tokens.is_some() {
                stats.prompt_tokens = update.prompt_tokens;
            }
            if update.completion_tokens.is_some() {
                stats.completion_tokens = update.completion_tokens;
            }
            if update.total_tokens.is_some() {
                stats.total_tokens = update.total_tokens;
            }
        }
    }

    pub(crate) fn model_space_run_finish(
        &mut self,
        model_key: &str,
        assistant_id: &str,
        backend: &BackendKind,
        outcome: ModelSpaceRunOutcome,
    ) -> bool {
        let active = model_key == self.active_model_key();
        let ModelSpaceRunOutcome { content, reasoning, usage, error, elapsed_ms } = outcome;
        let mut save_local: Option<Session> = None;
        let mut save_dsh_key: Option<String> = None;
        {
            let Some(msg) = self.find_model_space_message_mut(model_key, assistant_id, backend) else {
                return false;
            };
            msg.pending = false;
            if let Some(err) = error {
                msg.error = Some(err);
            } else {
                if let Some(content) = content {
                    msg.content = content;
                }
                if let Some(reasoning) = reasoning {
                    msg.reasoning = Some(reasoning);
                }
                msg.error = None;
            }
            let secs = elapsed_ms as f64 / 1000.0;
            let tps = usage
                .completion_tokens
                .map(|c| if secs > 0.0 { c as f64 / secs } else { 0.0 })
                .filter(|v| *v > 0.0);
            let total = usage.total_tokens.or_else(|| match (usage.prompt_tokens, usage.completion_tokens) {
                (Some(p), Some(c)) => Some(p + c),
                _ => None,
            });
            msg.stats = Some(MessageStats {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                total_tokens: total,
                cache_read_tokens: None,
                cache_write_tokens: None,
                tok_per_sec: tps,
                elapsed_ms: Some(elapsed_ms),
            });
        }
        if active {
            match backend {
                BackendKind::Dsh => {
                    self.save_dsh_cache();
                }
                _ => {
                    self.local_session.touch();
                    let _ = self.store.save(&self.local_session);
                }
            }
        } else {
            if let Some(space) = self.model_spaces.get_mut(model_key) {
                match backend {
                    BackendKind::Dsh => {
                        space.runtime.current_request_text = None;
                        space.runtime.active_request_submitted_at = None;
                        save_dsh_key = Some(model_key.to_string());
                    }
                    _ => {
                        if let Some(session) = space.local_session.as_mut() {
                            session.touch();
                            save_local = Some(session.clone());
                        }
                    }
                }
            }
            if let Some(session) = save_local {
                let _ = self.store.save(&session);
            }
            if let Some(key) = save_dsh_key {
                self.save_space_dsh_cache(&key);
            }
            self.refresh_model_workspace_links();
        }
        self.save_workspace_state();
        true
    }

    pub(crate) fn handle_model_run_dsh_session(&mut self, run_id: u64, session_id: String) {
        let Some(run) = self.model_runs.iter().find(|r| r.id == run_id) else { return };
        let key = run.model_key.clone();
        if key == self.active_model_key() {
            self.dsh_active_session = Some(session_id);
            self.dsh_title = None;
        } else if let Some(space) = self.model_spaces.get_mut(&key) {
            space.dsh_active_session = Some(session_id);
            space.dsh_title = None;
        }
        self.refresh_model_workspace_links();
        self.save_workspace_state();
    }
}
