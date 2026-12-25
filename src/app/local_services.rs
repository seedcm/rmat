//! F4 本地模型服务管理（检测/配置/启动/停止/重启）与 F6 本地硬盘模型实时监测/更换模型。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::app::keys::edit_buffer;
use crate::config::write_private_atomic;
use crate::input::InputEditor;
use crossterm::event::KeyCode;

#[derive(Debug, Clone)]
pub struct LocalServiceEntry {
    pub id: String,
    pub name: String,
    pub backend: BackendKind,
    pub is_strata: bool,
    pub base_url: String,
    pub running: bool,
    pub available: bool,
    pub state: String,
    pub models: Vec<String>,
    pub current_model: String,
    pub start_command: String,
    pub stop_command: String,
    pub restart_command: String,
    pub model_dir: String,
    pub configured: bool,
    pub enabled: bool,
    pub active_backend: bool,
    pub pid: Option<u32>,
    pub cli_name: String,
    pub cli_available: bool,
    pub source_label: String,
}

impl LocalServiceEntry {
    pub fn class_label(&self) -> &'static str {
        "本地服务"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDiskModel {
    pub name: String,
    pub format: String,
    pub source: String,
    pub path: String,
    pub size_bytes: u64,
    pub available: bool,
}

#[derive(Debug, Clone)]
pub struct LocalModelCandidate {
    pub name: String,
    pub source: String,
    pub detail: String,
    pub available: bool,
    pub is_disk: bool,
}

pub struct LocalServiceFormField {
    pub label: &'static str,
    pub hint: &'static str,
    pub editor: InputEditor,
}

pub struct LocalServiceEditorForm {
    pub service_id: String,
    pub is_strata: bool,
    pub name: String,
    pub fields: Vec<LocalServiceFormField>,
    pub focus: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalServiceAction {
    Start,
    Stop,
    Restart,
    Verify,
}

impl LocalServiceAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "启动",
            Self::Stop => "停止",
            Self::Restart => "重启",
            Self::Verify => "检测",
        }
    }
}

pub(crate) fn load_local_service_pids(paths: &Paths) -> HashMap<String, u32> {
    let path = paths.data_dir.join("local_service_pids.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<HashMap<String, u32>>(&text).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, pid)| *pid > 0)
        .collect()
}

fn save_local_service_pids(paths: &Paths, pids: &HashMap<String, u32>) {
    let path = paths.data_dir.join("local_service_pids.json");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = serde_json::to_string_pretty(pids).unwrap_or_else(|_| "{}".to_string());
    let _ = write_private_atomic(&path, text.as_bytes(), 0o600);
}

fn command_program(command: &str) -> String {
    command.split_whitespace().next().unwrap_or("").trim_matches(|c| c == '"' || c == '\'').to_string()
}

pub(crate) fn executable_in_path(program: &str) -> bool {
    let program = program.trim();
    if program.is_empty() {
        return false;
    }
    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file();
    }
    let Some(paths) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file()
    })
}

fn default_service_commands(id: &str, base_url: &str) -> (String, String, String) {
    let lower = id.to_ascii_lowercase();
    if lower.contains("ollama") || base_url.contains(":11434") {
        return ("ollama serve".to_string(), String::new(), String::new());
    }
    if lower.contains("lmstudio") || lower.contains("lm-studio") || base_url.contains(":1234") {
        return ("lms server start".to_string(), "lms server stop".to_string(), String::new());
    }
    (String::new(), String::new(), String::new())
}

fn provider_error_short(state: &ProviderState) -> String {
    if state.reachable {
        "运行中".to_string()
    } else if let Some(err) = &state.error {
        truncate_display(err, 46)
    } else {
        "未运行/不可达".to_string()
    }
}

impl App {
    /// 重新检查系统已配置/已发现/预置的本地模型服务（Strata + 配置/自动探测的本地提供方 + 系统预置）。
    pub(crate) fn refresh_local_services(&mut self) {
        let selected_id = self.local_services.get(self.local_service_selected).map(|s| s.id.clone());
        let mut entries: Vec<LocalServiceEntry> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        // Strata
        let strata_lifecycle = self.strata_lifecycle.label().to_string();
        let strata_running =
            self.strata_status.reachable || matches!(self.strata_lifecycle, StrataLifecycle::Running);
        let strata_cli = self.config.strata.command.trim().to_string();
        let strata_available = executable_in_path(&command_program(&strata_cli));
        let (def_start, def_stop, def_restart) =
            default_service_commands("strata", &self.strata.effective_base_url);
        entries.push(LocalServiceEntry {
            id: "strata".to_string(),
            name: "本地 Strata".to_string(),
            backend: BackendKind::Strata,
            is_strata: true,
            base_url: self.strata.effective_base_url.clone(),
            running: strata_running,
            available: self.strata_status.reachable,
            state: if self.strata_status.reachable { "运行中".to_string() } else { strata_lifecycle },
            models: self.local_model_options(),
            current_model: self.effective_local_model(),
            start_command: if self.config.strata.start_command.trim().is_empty() {
                def_start
            } else {
                self.config.strata.start_command.trim().to_string()
            },
            stop_command: if self.config.strata.stop_command.trim().is_empty() {
                def_stop
            } else {
                self.config.strata.stop_command.trim().to_string()
            },
            restart_command: if self.config.strata.restart_command.trim().is_empty() {
                def_restart
            } else {
                self.config.strata.restart_command.trim().to_string()
            },
            model_dir: self.config.strata.model_dir.trim().to_string(),
            configured: !self.config.strata.base_url.trim().is_empty()
                || !self.config.strata.profile.trim().is_empty(),
            enabled: true,
            active_backend: self.backend == BackendKind::Strata,
            pid: self.local_service_pids.get("strata").copied(),
            cli_name: strata_cli,
            cli_available: strata_available,
            source_label: "内置本地服务".to_string(),
        });
        seen.insert("strata".to_string());

        let mut provider_ids: Vec<(String, Option<ProviderConfig>, Option<ProviderState>)> = Vec::new();
        for cfg in self.config.providers.iter().filter(|p| p.kind == ProviderKind::Local) {
            provider_ids.push((
                cfg.id.clone(),
                Some(cfg.clone()),
                self.providers.iter().find(|p| p.id() == cfg.id).cloned(),
            ));
        }
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Local) {
            if !seen.contains(p.id()) && !provider_ids.iter().any(|(id, _, _)| id == p.id()) {
                provider_ids.push((p.id().to_string(), None, Some(p.clone())));
            }
        }
        for preset in crate::providers::local_presets() {
            if !seen.contains(&preset.id) && !provider_ids.iter().any(|(id, _, _)| id == &preset.id) {
                provider_ids.push((preset.id.clone(), None, None));
            }
        }
        for (id, cfg_opt, state_opt) in provider_ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            let preset = crate::providers::local_presets().into_iter().find(|p| p.id == id);
            let base_config =
                cfg_opt.clone().or_else(|| state_opt.as_ref().map(|s| s.config.clone())).or(preset);
            let Some(base_config) = base_config else { continue };
            let base_url = base_config.base_url.clone();
            let (def_start, def_stop, def_restart) = default_service_commands(&id, &base_url);
            let reachable = state_opt.as_ref().is_some_and(|s| s.reachable);
            let models: Vec<String> = state_opt
                .as_ref()
                .map(|s| s.model_ids())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| base_config.models.clone());
            let current_model = state_opt
                .as_ref()
                .and_then(|s| self.effective_provider_model(s))
                .or_else(|| self.provider_choices.get(&id).cloned())
                .or_else(|| {
                    (!base_config.default_model.trim().is_empty()).then(|| base_config.default_model.clone())
                })
                .or_else(|| models.first().cloned())
                .unwrap_or_default();
            let cli_name = if !base_config.start_command.trim().is_empty() {
                command_program(&base_config.start_command)
            } else {
                command_program(&def_start)
            };
            let configured =
                self.config.providers.iter().any(|p| p.id == id && p.kind == ProviderKind::Local);
            let source_label = if configured {
                "已配置".to_string()
            } else if state_opt.is_some() {
                "自动发现".to_string()
            } else {
                "系统预置（未运行）".to_string()
            };
            let state = if let Some(state) = &state_opt {
                if state.reachable { "运行中".to_string() } else { provider_error_short(state) }
            } else {
                "未运行/未检测".to_string()
            };
            entries.push(LocalServiceEntry {
                id: id.clone(),
                name: base_config.effective_name(),
                backend: BackendKind::Provider(id.clone()),
                is_strata: false,
                base_url,
                running: reachable,
                available: reachable,
                state,
                models,
                current_model,
                start_command: if base_config.start_command.trim().is_empty() {
                    def_start
                } else {
                    base_config.start_command.trim().to_string()
                },
                stop_command: if base_config.stop_command.trim().is_empty() {
                    def_stop
                } else {
                    base_config.stop_command.trim().to_string()
                },
                restart_command: if base_config.restart_command.trim().is_empty() {
                    def_restart
                } else {
                    base_config.restart_command.trim().to_string()
                },
                model_dir: base_config.model_dir.trim().to_string(),
                configured,
                enabled: base_config.enabled,
                active_backend: self.backend == BackendKind::Provider(id.clone()),
                pid: self.local_service_pids.get(&id).copied(),
                cli_name,
                cli_available: false,
                source_label,
            });
        }
        // fix cli_available based on effective start command
        for e in &mut entries {
            if !e.is_strata {
                let program = command_program(&e.start_command);
                e.cli_available = if program.is_empty() { false } else { executable_in_path(&program) };
            }
        }
        self.local_services = entries;
        if let Some(id) = selected_id
            && let Some(pos) = self.local_services.iter().position(|s| s.id == id)
        {
            self.local_service_selected = pos;
        }
        if self.local_service_selected >= self.local_services.len() {
            self.local_service_selected = self.local_services.len().saturating_sub(1);
        }
    }

    pub(crate) fn selected_local_service(&self) -> Option<LocalServiceEntry> {
        self.local_services.get(self.local_service_selected).cloned()
    }

    pub(crate) fn open_local_service_action(&mut self, action: LocalServiceAction) {
        let Some(service) = self.selected_local_service() else {
            self.toast(ToastLevel::Warn, "尚未检测到本地模型服务：按 R 重新检查");
            return;
        };
        // Strata: no custom command + non-Verify -> 使用内置 strata runtime 操作
        let strata_custom = match action {
            LocalServiceAction::Start => service.start_command.clone(),
            LocalServiceAction::Stop => service.stop_command.clone(),
            LocalServiceAction::Restart => service.restart_command.clone(),
            LocalServiceAction::Verify => String::new(),
        };
        if service.is_strata && strata_custom.trim().is_empty() {
            let (op, msg) = match action {
                LocalServiceAction::Start => (StrataOp::Start, "正在启动本地 Strata 运行时…"),
                LocalServiceAction::Stop => (StrataOp::Stop, "正在停止本地 Strata 运行时…"),
                LocalServiceAction::Restart => (StrataOp::Restart, "正在重启本地 Strata 运行时…"),
                LocalServiceAction::Verify => (StrataOp::Verify, "正在检测本地 Strata API 与生成…"),
            };
            self.local_service_op_msg = Some((msg.to_string(), false));
            self.start_strata_op(op);
            return;
        }
        if action == LocalServiceAction::Verify {
            if service.is_strata {
                self.start_strata_op(StrataOp::Verify);
            } else if let Some(provider) = service.backend.provider_id().map(ToString::to_string) {
                self.spawn_providers_discover();
                if self.find_provider(&provider).is_some() {
                    self.refresh_provider_balance(&provider);
                }
                self.toast(ToastLevel::Info, format!("正在检测本地服务 {} 与模型列表…", service.name));
            } else {
                self.spawn_providers_discover();
            }
            self.refresh_local_services();
            return;
        }
        let start_cmd = service.start_command.trim().to_string();
        let stop_cmd = service.stop_command.trim().to_string();
        let restart_cmd = service.restart_command.trim().to_string();
        let pid = self.local_service_pids.get(&service.id).copied();
        match action {
            LocalServiceAction::Start if start_cmd.is_empty() => {
                self.toast(
                    ToastLevel::Error,
                    format!(
                        "本地服务 {} 未配置启动命令：按 E 配置启动命令（如 ollama serve / lms server start）",
                        service.name
                    ),
                );
                return;
            }
            LocalServiceAction::Stop if stop_cmd.is_empty() && pid.is_none() => {
                self.toast(
                    ToastLevel::Error,
                    format!(
                        "本地服务 {} 未配置停止命令且未找到由 RMAT 启动的进程：按 E 配置停止命令",
                        service.name
                    ),
                );
                return;
            }
            LocalServiceAction::Restart
                if restart_cmd.is_empty()
                    && (start_cmd.is_empty() || (stop_cmd.is_empty() && pid.is_none())) =>
            {
                self.toast(
                    ToastLevel::Error,
                    format!(
                        "本地服务 {} 无法重启：请配置启动命令以及停止命令（或由 RMAT 启动），或直接配置重启命令",
                        service.name
                    ),
                );
                return;
            }
            _ => {}
        }
        let log_path = self.paths.data_dir.join("logs").join(format!("local_service_{}.log", service.id));
        let tx = self.tx.clone();
        let id = service.id.clone();
        let name = service.name.clone();
        self.local_service_op_msg = Some((format!("正在{}本地服务 {}…", action.label(), name), false));
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let result =
                    run_local_service_command(action, start_cmd, stop_cmd, restart_cmd, pid, &log_path).await;
                let _ = tx.send(AppEvent::LocalServiceOpDone {
                    service_id: id,
                    action: action.label().to_string(),
                    result,
                });
            });
        } else {
            self.local_service_op_msg = Some(("当前运行时无法执行服务命令".into(), true));
        }
    }

    pub(crate) fn handle_local_service_op_done(
        &mut self,
        service_id: String,
        action: String,
        result: Result<Option<u32>, String>,
    ) {
        match result {
            Ok(pid_opt) => {
                if let Some(pid) = pid_opt {
                    self.local_service_pids.insert(service_id.clone(), pid);
                } else {
                    self.local_service_pids.remove(&service_id);
                }
                save_local_service_pids(&self.paths, &self.local_service_pids);
                let msg = format!("本地服务 {service_id} {action}命令已执行");
                self.local_service_op_msg = Some((msg.clone(), false));
                self.toast(ToastLevel::Success, msg);
                self.spawn_providers_discover();
                if service_id == "strata" {
                    self.spawn_strata_probe();
                }
                self.refresh_local_services();
                if self.overlay == Some(OverlayKind::Console) {
                    self.refresh_console_models();
                }
                if self.overlay == Some(OverlayKind::Models) {
                    self.refresh_picker_after_services_change();
                }
                if self.overlay == Some(OverlayKind::Services) {
                    self.refresh_services_state();
                }
            }
            Err(err) => {
                self.local_service_op_msg = Some((format!("{service_id} {action}失败：{err}"), true));
                self.toast(ToastLevel::Error, format!("本地服务 {service_id} {action}失败：{err}"));
                self.refresh_local_services();
            }
        }
    }

    pub(crate) fn refresh_picker_after_services_change(&mut self) {
        let selected = self.picker_entries.get(self.picker_selected).and_then(|e| e.selection.clone());
        self.picker_entries = self.build_picker_entries();
        if let Some(sel) = selected {
            if let Some(pos) = self
                .picker_entries
                .iter()
                .position(|e| e.selection.as_ref().is_some_and(|s| selection_same(s, &sel)))
            {
                self.picker_selected = pos;
            } else {
                self.picker_selected = self
                    .picker_entries
                    .iter()
                    .position(|e| !e.header && e.current)
                    .or_else(|| self.picker_entries.iter().position(|e| !e.header))
                    .unwrap_or(0);
            }
        }
        if self.picker_selected >= self.picker_entries.len() {
            self.picker_selected = self.picker_entries.len().saturating_sub(1);
        }
        self.refresh_local_services();
    }

    // ── 本地服务配置编辑 ─────────────────────────────────────────────

    fn finish_local_service_editor_return(&mut self) {
        if self.local_service_editor_return_to_services {
            self.local_service_editor_return_to_services = false;
            self.overlay = Some(OverlayKind::Services);
        } else {
            self.overlay = Some(OverlayKind::Models);
        }
    }

    pub(crate) fn open_local_service_editor(&mut self) {
        let Some(service) = self.selected_local_service() else {
            self.toast(ToastLevel::Warn, "尚未检测到本地模型服务：按 R 重新检查");
            return;
        };
        let (name, fields): (String, Vec<LocalServiceFormField>) = if service.is_strata {
            let cfg = &self.config.strata;
            let mk = |label: &'static str, hint: &'static str, value: &str| {
                let mut editor = InputEditor::new(Vec::new());
                editor.set_text(value.to_string());
                LocalServiceFormField { label, hint, editor }
            };
            (
                service.name.clone(),
                vec![
                    mk("Profile", "strata profile 名称（留空自动选择）", &cfg.profile),
                    mk(
                        "Base URL",
                        "本地服务地址（留空自动探测，如 http://127.0.0.1:18080/v1）",
                        &cfg.base_url,
                    ),
                    mk("模型", "当前使用的模型（留空使用服务端第一个模型）", &cfg.model),
                    mk("启动命令", "自定义启动命令；留空使用内置 strata runtime start", &cfg.start_command),
                    mk("停止命令", "自定义停止命令；留空使用内置 strata runtime stop", &cfg.stop_command),
                    mk(
                        "重启命令",
                        "自定义重启命令；留空使用内置 strata runtime restart",
                        &cfg.restart_command,
                    ),
                    mk("模型目录", "额外扫描的本地模型目录（实时监测；可留空）", &cfg.model_dir),
                    mk(
                        "下载命令",
                        "在线模型查找/下载命令模板，支持 {model} 占位符（如 ollama pull {model}）",
                        &cfg.download_command,
                    ),
                ],
            )
        } else {
            let cfg = self
                .config
                .providers
                .iter()
                .find(|p| p.id == service.id && p.kind == ProviderKind::Local)
                .cloned()
                .or_else(|| crate::providers::local_presets().into_iter().find(|p| p.id == service.id))
                .unwrap_or_else(|| ProviderConfig {
                    id: service.id.clone(),
                    name: service.name.clone(),
                    kind: ProviderKind::Local,
                    base_url: service.base_url.clone(),
                    enabled: true,
                    ..Default::default()
                });
            let models =
                if !cfg.models.is_empty() { cfg.models.join(", ") } else { service.models.join(", ") };
            let start = if cfg.start_command.trim().is_empty() {
                service.start_command.clone()
            } else {
                cfg.start_command.clone()
            };
            let stop = if cfg.stop_command.trim().is_empty() {
                service.stop_command.clone()
            } else {
                cfg.stop_command.clone()
            };
            let restart = if cfg.restart_command.trim().is_empty() {
                service.restart_command.clone()
            } else {
                cfg.restart_command.clone()
            };
            let mk = |label: &'static str, hint: &'static str, value: &str| {
                let mut editor = InputEditor::new(Vec::new());
                editor.set_text(value.to_string());
                LocalServiceFormField { label, hint, editor }
            };
            (
                service.name.clone(),
                vec![
                    mk("名称", "服务显示名称", &cfg.name),
                    mk("Base URL", "OpenAI 兼容地址（/v1 可省略自动补全）", &cfg.base_url),
                    mk("模型列表", "逗号/空格分隔（留空则由服务 /models 自动探测）", &models),
                    mk("启动命令", "启动命令（如 ollama serve / lms server start；空则无法启动）", &start),
                    mk("停止命令", "停止命令（如 lms server stop；空则停止由 RMAT 启动记录的进程）", &stop),
                    mk("重启命令", "重启命令（留空则自动执行停止 + 启动）", &restart),
                    mk("模型目录", "额外扫描的本地模型目录（实时监测；可留空）", &cfg.model_dir),
                    mk(
                        "下载命令",
                        "在线模型查找/下载命令模板，支持 {model} 占位符（如 ollama pull {model} / lms get {model}）",
                        &cfg.download_command,
                    ),
                ],
            )
        };
        self.local_service_editor = Some(LocalServiceEditorForm {
            service_id: service.id.clone(),
            is_strata: service.is_strata,
            name,
            fields,
            focus: 0,
            error: None,
        });
        self.overlay = Some(OverlayKind::LocalServiceConfig);
    }

    pub(crate) fn handle_local_service_editor_key(&mut self, key: crossterm::event::KeyEvent) {
        let Some(form) = self.local_service_editor.as_mut() else {
            self.finish_local_service_editor_return();
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.local_service_editor = None;
                self.finish_local_service_editor_return();
            }
            KeyCode::Tab | KeyCode::Down => {
                form.focus = (form.focus + 1) % form.fields.len();
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.focus = (form.focus + form.fields.len().saturating_sub(1)) % form.fields.len();
            }
            KeyCode::Enter => self.save_local_service_editor(),
            _ => {
                if let Some(field) = form.fields.get_mut(form.focus) {
                    let _ = edit_buffer(&mut field.editor, key, false);
                }
            }
        }
    }

    pub(crate) fn save_local_service_editor(&mut self) {
        let Some(form) = self.local_service_editor.take() else { return };
        let values: Vec<String> = form.fields.iter().map(|f| f.editor.text.trim().to_string()).collect();
        if form.is_strata {
            let [profile, base_url, model, start, stop, restart, model_dir, download] = values.as_slice()
            else {
                return;
            };
            self.config.strata.profile = profile.clone();
            self.config.strata.base_url = base_url.clone();
            self.config.strata.model = model.clone();
            self.config.strata.start_command = start.clone();
            self.config.strata.stop_command = stop.clone();
            self.config.strata.restart_command = restart.clone();
            self.config.strata.model_dir = model_dir.clone();
            self.config.strata.download_command = download.clone();
            if model.is_empty() {
                self.selected_local_model = None;
                self.local_model_override = false;
            } else {
                self.selected_local_model = Some(model.clone());
                self.local_model_override = true;
                if self.backend == BackendKind::Strata {
                    self.local_session.model = model.clone();
                }
            }
            self.persist_config();
            self.spawn_strata_init();
            self.refresh_local_services();
            self.finish_local_service_editor_return();
            self.local_service_op_msg = Some(("已保存本地 Strata 服务配置".to_string(), false));
            self.toast(ToastLevel::Success, "已保存本地 Strata 服务配置（自动探测更新中）");
            return;
        }
        let [name, base_url, models, start, stop, restart, model_dir, download] = values.as_slice() else {
            return;
        };
        let parsed_models: Vec<String> = models
            .split(|c: char| c == ',' || c == '，' || c.is_whitespace())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        let existing_idx = self
            .config
            .providers
            .iter()
            .position(|p| p.id == form.service_id && p.kind == ProviderKind::Local);
        let mut cfg = existing_idx
            .and_then(|i| self.config.providers.get(i).cloned())
            .or_else(|| crate::providers::local_presets().into_iter().find(|p| p.id == form.service_id))
            .or_else(|| self.providers.iter().find(|p| p.id() == form.service_id).map(|p| p.config.clone()))
            .unwrap_or_else(|| ProviderConfig {
                id: form.service_id.clone(),
                kind: ProviderKind::Local,
                enabled: true,
                ..Default::default()
            });
        cfg.name = if name.trim().is_empty() { cfg.id.clone() } else { name.clone() };
        cfg.base_url = base_url.clone();
        cfg.models = parsed_models.clone();
        if !parsed_models.is_empty() && !parsed_models.iter().any(|m| m == &cfg.default_model) {
            cfg.default_model = parsed_models[0].clone();
        }
        if cfg.default_model.trim().is_empty()
            && let Some(first) = parsed_models.first()
        {
            cfg.default_model = first.clone();
        }
        cfg.start_command = start.clone();
        cfg.stop_command = stop.clone();
        cfg.restart_command = restart.clone();
        cfg.model_dir = model_dir.clone();
        cfg.download_command = download.clone();
        cfg.kind = ProviderKind::Local;
        cfg.enabled = true;
        if let Some(err) = cfg.validate() {
            self.local_service_editor = Some(LocalServiceEditorForm {
                service_id: form.service_id,
                is_strata: false,
                name: form.name,
                fields: form.fields,
                focus: 1,
                error: Some(err),
            });
            self.overlay = Some(OverlayKind::LocalServiceConfig);
            return;
        }
        if let Some(idx) = existing_idx {
            self.config.providers[idx] = cfg.clone();
        } else {
            self.config.providers.push(cfg.clone());
        }
        if let Some(state) = self.providers.iter_mut().find(|p| p.id() == cfg.id) {
            state.config = cfg.clone();
            for model in &cfg.models {
                if !state.models.iter().any(|m| &m.id == model) {
                    state.models.push(crate::openai::OpenAiModel { id: model.clone(), context_length: None });
                }
            }
        }
        self.provider_choices.insert(cfg.id.clone(), cfg.default_model.clone());
        if let BackendKind::Provider(id) = &self.backend
            && id == &cfg.id
            && !self.local_session.has_conversation()
        {
            self.local_session.model = cfg.default_model.clone();
        }
        self.persist_config();
        self.spawn_providers_discover();
        self.refresh_local_services();
        self.refresh_picker_after_services_change();
        self.finish_local_service_editor_return();
        self.local_service_op_msg = Some((format!("已保存本地服务 {} 配置", cfg.name), false));
        self.toast(ToastLevel::Success, format!("已保存本地服务 {} 配置（自动探测更新中）", cfg.name));
    }

    // ── F6 实时硬盘本地模型监测 ────────────────────────────────────────

    pub(crate) fn local_model_scan_dirs(&self) -> Vec<(PathBuf, String)> {
        let mut dirs: Vec<(PathBuf, String)> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut push = |path: PathBuf, label: String| {
            if path.as_os_str().is_empty() || !seen.insert(path.clone()) {
                return;
            }
            dirs.push((path, label));
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if let Some(ollama_env) = std::env::var_os("OLLAMA_MODELS") {
            push(PathBuf::from(ollama_env), "Ollama".to_string());
        }
        if let Some(home) = &home {
            push(home.join(".ollama/models"), "Ollama".to_string());
            push(home.join(".lmstudio/models"), "LM Studio".to_string());
            push(home.join(".cache/lm-studio/models"), "LM Studio".to_string());
            push(home.join(".local/share/lm-studio/models"), "LM Studio".to_string());
            push(home.join(".cache/huggingface/hub"), "HuggingFace".to_string());
            push(home.join(".cache/llama.cpp"), "llama.cpp".to_string());
            push(home.join(".local/share/llama.cpp"), "llama.cpp".to_string());
            push(home.join("llama.cpp/models"), "llama.cpp".to_string());
            push(home.join(".cache/strata"), "Strata".to_string());
            push(home.join(".local/share/strata"), "Strata".to_string());
            push(home.join(".strata/models"), "Strata".to_string());
            push(home.join("models"), "模型目录".to_string());
            push(home.join(".models"), "模型目录".to_string());
        }
        if let Ok(extra) = std::env::var("RMAT_MODEL_DIRS") {
            for part in extra.split(':').map(str::trim).filter(|s| !s.is_empty()) {
                push(expand_home(part), "自定义路径".to_string());
            }
        }
        if !self.config.strata.model_dir.trim().is_empty() {
            push(expand_home(self.config.strata.model_dir.trim()), "Strata".to_string());
        }
        for p in self.config.providers.iter().filter(|p| p.kind == ProviderKind::Local) {
            if !p.model_dir.trim().is_empty() {
                push(expand_home(p.model_dir.trim()), format!("本地服务 · {}", p.effective_name()));
            }
        }
        dirs
    }

    pub(crate) fn spawn_local_disk_scan(&mut self) {
        if self.local_disk_models_scanning {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        self.local_disk_models_scanning = true;
        self.local_disk_models_scan_seq = self.local_disk_models_scan_seq.saturating_add(1);
        let seq = self.local_disk_models_scan_seq;
        let dirs = self.local_model_scan_dirs();
        let tx = self.tx.clone();
        handle.spawn_blocking(move || {
            let result = scan_local_model_dirs(dirs);
            let _ = tx.send(AppEvent::LocalDiskModelsScanned { seq, result });
        });
    }

    pub(crate) fn handle_local_disk_models_scanned(
        &mut self,
        seq: u64,
        result: Result<Vec<LocalDiskModel>, String>,
    ) {
        if seq != self.local_disk_models_scan_seq {
            return;
        }
        self.local_disk_models_scanning = false;
        self.local_disk_models_last_scan = Some(Instant::now());
        match result {
            Ok(models) => {
                self.local_disk_models = models;
                self.local_disk_models_error = None;
            }
            Err(err) => {
                self.local_disk_models_error = Some(err);
            }
        }
        if matches!(
            self.overlay,
            Some(OverlayKind::LocalModelPicker) | Some(OverlayKind::Console) | Some(OverlayKind::Services)
        ) {
            self.rebuild_local_model_candidates();
        }
        if self.overlay == Some(OverlayKind::Services) {
            self.services_sync_model_snapshot();
        }
    }

    pub(crate) fn rebuild_local_model_candidates(&mut self) {
        let selected_name =
            self.local_model_candidates.get(self.local_model_picker_selected).map(|c| c.name.clone());
        self.local_model_candidates = self.build_local_model_candidates();
        if let Some(name) = selected_name
            && let Some(pos) = self.local_model_candidates.iter().position(|c| c.name == name)
        {
            self.local_model_picker_selected = pos;
        } else if self.local_model_picker_selected >= self.local_model_candidates.len() {
            self.local_model_picker_selected = self.local_model_candidates.len().saturating_sub(1);
        }
    }

    pub(crate) fn build_local_model_candidates(&self) -> Vec<LocalModelCandidate> {
        let mut out: Vec<LocalModelCandidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut add = |c: LocalModelCandidate| {
            let key = c.name.trim().to_ascii_lowercase();
            if key.is_empty() || seen.contains(&key) {
                return;
            }
            seen.insert(key);
            out.push(c);
        };
        for d in &self.local_disk_models {
            add(LocalModelCandidate {
                name: d.name.clone(),
                source: format!("硬盘 · {}", d.source),
                detail: format!(
                    "{} · {} · {} · {}",
                    d.format,
                    format_bytes(d.size_bytes),
                    if d.available { "可用" } else { "不可用" },
                    d.path
                ),
                available: d.available,
                is_disk: true,
            });
        }
        for m in self.detected_models().into_iter().filter(|m| m.local) {
            add(LocalModelCandidate {
                name: m.model_id.clone(),
                source: format!("本地模型 · {}", m.backend_label()),
                detail: format!(
                    "{} · {} · {}",
                    if m.active { "当前激活" } else { "未激活" },
                    if m.available { "可用" } else { "未连接" },
                    m.detail
                ),
                available: m.available,
                is_disk: false,
            });
        }
        for service in &self.local_services {
            for name in &service.models {
                add(LocalModelCandidate {
                    name: name.clone(),
                    source: format!("本地服务 · {}", service.name),
                    detail: format!(
                        "服务{} · 当前模型 {}",
                        if service.running { "运行中" } else { "未运行" },
                        service.current_model
                    ),
                    available: service.available,
                    is_disk: false,
                });
            }
        }
        out
    }

    pub(crate) fn open_local_model_picker(&mut self) {
        let Some(target) = self.console_selected_model() else {
            self.toast(ToastLevel::Warn, "控制台尚未检测到模型");
            return;
        };
        if !self.open_local_model_picker_for_model(target, false) {
            self.toast(ToastLevel::Warn, "请先在控制台模型列表中选择本地模型，再按 M 更换模型");
        }
    }

    pub(crate) fn open_local_model_picker_for_model(
        &mut self,
        target: DetectedModel,
        return_to_services: bool,
    ) -> bool {
        if !target.local {
            self.toast(ToastLevel::Warn, "仅本地模型支持从硬盘/本地服务模型更换模型");
            return false;
        }
        self.local_model_candidates = self.build_local_model_candidates();
        if self.local_model_candidates.is_empty() {
            self.toast(ToastLevel::Warn, "尚未监测到可用本地模型：请稍候（硬盘扫描中）或按 R 重新扫描");
            return false;
        }
        self.local_model_picker_selected =
            self.local_model_candidates.iter().position(|c| c.name == target.model_id).unwrap_or(0);
        self.local_model_picker_scroll = 0;
        self.local_model_picker_target = Some(target);
        self.local_model_picker_return_to_services = return_to_services;
        self.overlay = Some(OverlayKind::LocalModelPicker);
        if !self.local_disk_models_scanning {
            self.spawn_local_disk_scan();
        }
        true
    }

    fn finish_local_model_picker_return(&mut self) {
        self.local_model_picker_target = None;
        if self.local_model_picker_return_to_services {
            self.local_model_picker_return_to_services = false;
            self.services_sync_model_snapshot();
            self.refresh_local_services();
            self.overlay = Some(OverlayKind::Services);
        } else {
            self.overlay = Some(OverlayKind::Console);
        }
    }

    pub(crate) fn handle_local_model_picker_key(&mut self, key: crossterm::event::KeyEvent) {
        let len = self.local_model_candidates.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.finish_local_model_picker_return();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.local_model_picker_selected = self.local_model_picker_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.local_model_picker_selected = (self.local_model_picker_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => {
                self.local_model_picker_selected = self.local_model_picker_selected.saturating_sub(8);
            }
            KeyCode::PageDown => {
                self.local_model_picker_selected = (self.local_model_picker_selected + 8).min(len - 1);
            }
            KeyCode::Home => self.local_model_picker_selected = 0,
            KeyCode::End => self.local_model_picker_selected = len - 1,
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.spawn_local_disk_scan();
                self.rebuild_local_model_candidates();
                self.toast(ToastLevel::Info, "正在重新扫描本地硬盘模型…");
            }
            KeyCode::Enter => self.apply_local_model_change(),
            _ => {}
        }
    }

    pub(crate) fn apply_local_model_change(&mut self) {
        let Some(target) = self.local_model_picker_target.clone() else {
            return;
        };
        let Some(candidate) = self.local_model_candidates.get(self.local_model_picker_selected).cloned()
        else {
            return;
        };
        let new_model = candidate.name.clone();
        if new_model.trim().is_empty() {
            return;
        }
        match &target.backend {
            BackendKind::Strata => {
                self.selected_local_model = Some(new_model.clone());
                self.local_model_override = true;
                self.config.strata.model = new_model.clone();
                if self.backend == BackendKind::Strata {
                    self.local_session.model = new_model.clone();
                    if self.local_session.has_conversation() {
                        self.local_session.touch();
                        self.save_local_session();
                    }
                }
                self.persist_config();
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                self.toast(
                    ToastLevel::Success,
                    format!("本地 Strata 模型已更换为：{new_model}（{}）", candidate.source),
                );
            }
            BackendKind::Provider(id) => {
                let provider_id = id.clone();
                let Some(existing_idx) = self
                    .config
                    .providers
                    .iter()
                    .position(|p| p.id == provider_id && p.kind == ProviderKind::Local)
                else {
                    self.toast(
                        ToastLevel::Warn,
                        format!("本地服务 {provider_id} 未在配置中：请先在服务设置中配置该服务"),
                    );
                    return;
                };
                let mut cfg = self.config.providers[existing_idx].clone();
                if !cfg.models.iter().any(|m| m == &new_model) {
                    cfg.models.push(new_model.clone());
                }
                cfg.default_model = new_model.clone();
                self.config.providers[existing_idx] = cfg.clone();
                self.provider_choices.insert(provider_id.clone(), new_model.clone());
                if let Some(state) = self.providers.iter_mut().find(|p| p.id() == provider_id) {
                    state.config = cfg.clone();
                    if !state.models.iter().any(|m| m.id == new_model) {
                        state
                            .models
                            .push(crate::openai::OpenAiModel { id: new_model.clone(), context_length: None });
                    }
                }
                if self.backend == BackendKind::Provider(provider_id.clone()) {
                    self.local_session.model = new_model.clone();
                    if self.local_session.has_conversation() {
                        self.local_session.touch();
                        self.save_local_session();
                    }
                }
                self.persist_config();
                self.refresh_history_entries_following_current();
                self.save_workspace_state();
                self.toast(
                    ToastLevel::Success,
                    format!(
                        "本地模型 {} 已更换为：{new_model}（{}）",
                        cfg.effective_name(),
                        candidate.source
                    ),
                );
            }
            _ => {
                self.toast(ToastLevel::Warn, "仅本地模型支持更换模型");
                return;
            }
        }
        self.refresh_console_models();
        self.refresh_local_services();
        self.rebuild_local_model_candidates();
        if self.local_model_picker_return_to_services {
            let backend = target.backend.clone();
            let chosen = match &backend {
                BackendKind::Strata => Some(self.effective_local_model()),
                BackendKind::Provider(id) => self.provider_choices.get(id).cloned(),
                BackendKind::Dsh => None,
            };
            if let Some(chosen) = chosen
                && let Some(found) =
                    self.detected_models().into_iter().find(|m| m.backend == backend && m.model_id == chosen)
            {
                self.services_model = Some(found);
            }
        }
        self.finish_local_model_picker_return();
    }

    // ── 在线模型查找与下载（本地服务设置内）────────────────────────────

    pub(crate) fn effective_download_command(&self, service_id: &str) -> String {
        if service_id == "strata" {
            return self.config.strata.download_command.trim().to_string();
        }
        if let Some(cfg) = self.config.providers.iter().find(|p| p.id == service_id)
            && !cfg.download_command.trim().is_empty()
        {
            return cfg.download_command.trim().to_string();
        }
        let lower = service_id.to_ascii_lowercase();
        if lower.contains("ollama") {
            "ollama pull {model}".to_string()
        } else if lower.contains("lmstudio") || lower.contains("lm-studio") {
            "lms get {model}".to_string()
        } else {
            String::new()
        }
    }

    pub(crate) fn open_service_model_download(&mut self, service_id: &str, model: &str) {
        let model = model.trim();
        if model.is_empty() {
            self.toast(ToastLevel::Warn, "请先选择或输入要下载的模型名称");
            return;
        }
        let template = self.effective_download_command(service_id);
        if template.is_empty() {
            self.toast(
                ToastLevel::Error,
                "该本地服务未配置下载命令：请在服务设置中配置 download_command（如 ollama pull {model}）",
            );
            return;
        }
        let command = if template.contains("{model}") {
            template.replace("{model}", &shell_quote(model))
        } else {
            format!("{template} {}", shell_quote(model))
        };
        let log_path =
            self.paths.data_dir.join("logs").join(format!("local_service_{service_id}_download.log"));
        let tx = self.tx.clone();
        let id = service_id.to_string();
        let model_text = model.to_string();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.toast(ToastLevel::Warn, "当前运行时无法执行模型下载");
            return;
        };
        self.toast(ToastLevel::Info, format!("正在后台下载本地模型 {model}…（日志 data/logs）"));
        handle.spawn(async move {
            let result = start_service_detached(&command, &log_path).await.map(Some);
            let _ = tx.send(AppEvent::LocalServiceDownloadDone { service_id: id, model: model_text, result });
        });
    }

    pub(crate) fn handle_local_service_download_done(
        &mut self,
        service_id: String,
        model: String,
        result: Result<Option<u32>, String>,
    ) {
        match result {
            Ok(pid) => {
                self.local_service_op_msg = Some((
                    format!("本地服务 {service_id} 已启动下载模型 {model}（PID {}）", pid.unwrap_or(0)),
                    false,
                ));
                self.toast(
                    ToastLevel::Success,
                    format!("本地服务 {service_id} 已启动下载模型 {model}（后台执行，完成后重新扫描）"),
                );
            }
            Err(err) => {
                self.local_service_op_msg =
                    Some((format!("本地服务 {service_id} 下载 {model} 失败：{err}"), true));
                self.toast(ToastLevel::Error, format!("本地服务 {service_id} 下载 {model} 失败：{err}"));
            }
        }
        self.spawn_local_disk_scan();
        self.spawn_providers_discover();
        if service_id == "strata" {
            self.spawn_strata_probe();
        }
        self.refresh_local_services();
    }
}

impl BackendKind {
    pub(crate) fn service_id(&self) -> Option<&str> {
        match self {
            BackendKind::Strata => Some("strata"),
            BackendKind::Provider(id) => Some(id.as_str()),
            BackendKind::Dsh => None,
        }
    }
}

fn selection_same(a: &PickerSelection, b: &PickerSelection) -> bool {
    match (a, b) {
        (PickerSelection::Local { model: x }, PickerSelection::Local { model: y }) => x == y,
        (PickerSelection::Dsh { selection: x }, PickerSelection::Dsh { selection: y }) => {
            x.provider == y.provider && x.model == y.model
        }
        (
            PickerSelection::Provider { provider_id: xp, model: xm },
            PickerSelection::Provider { provider_id: yp, model: ym },
        ) => xp == yp && xm == ym,
        _ => false,
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

async fn start_service_detached(command: &str, log_path: &Path) -> Result<u32, String> {
    if command.trim().is_empty() {
        return Err("未配置启动命令".to_string());
    }
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建日志目录失败：{e}"))?;
    }
    let log = log_path.to_string_lossy().to_string();
    // 后台脱离当前进程运行，并返回后台进程 PID（日志写入 data/logs）。
    let script = format!("nohup sh -c {} >> {} 2>&1 & echo $!", shell_quote(command), shell_quote(&log));
    let output = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(script)
        .output()
        .await
        .map_err(|e| format!("执行启动命令失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("启动命令失败：{}", truncate_display(stderr.trim(), 120)));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .trim()
        .lines()
        .last()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .ok_or_else(|| "启动命令已执行但未返回 PID（仅支持支持后台启动的命令）".to_string())
}

async fn stop_service_process(stop_command: &str, pid: Option<u32>) -> Result<(), String> {
    if !stop_command.trim().is_empty() {
        let fut = tokio::process::Command::new("sh").arg("-c").arg(stop_command).output();
        let output = match tokio::time::timeout(Duration::from_secs(20), fut).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => return Err(format!("执行停止命令失败：{e}")),
            Err(_) => return Err("停止命令超时（20 秒）".to_string()),
        };
        if !output.status.success() {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stderr),
                String::from_utf8_lossy(&output.stdout)
            );
            return Err(format!("停止命令失败：{}", truncate_display(text.trim(), 120)));
        }
        return Ok(());
    }
    if let Some(pid) = pid {
        let status = tokio::process::Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .status()
            .await
            .map_err(|e| format!("停止进程失败：{e}"))?;
        if !status.success() {
            return Err(format!("停止进程 PID {pid} 失败（进程可能已退出）"));
        }
        return Ok(());
    }
    Err("未配置停止命令且未找到由 RMAT 启动记录的进程 PID：按 E 配置停止命令".to_string())
}

async fn run_local_service_command(
    action: LocalServiceAction,
    start: String,
    stop: String,
    restart: String,
    pid: Option<u32>,
    log_path: &Path,
) -> Result<Option<u32>, String> {
    match action {
        LocalServiceAction::Start => start_service_detached(&start, log_path).await.map(Some),
        LocalServiceAction::Stop => {
            stop_service_process(&stop, pid).await?;
            Ok(None)
        }
        LocalServiceAction::Restart => {
            if !restart.trim().is_empty() {
                start_service_detached(&restart, log_path).await.map(Some)
            } else {
                stop_service_process(&stop, pid).await?;
                tokio::time::sleep(Duration::from_millis(500)).await;
                start_service_detached(&start, log_path).await.map(Some)
            }
        }
        LocalServiceAction::Verify => Ok(None),
    }
}

fn expand_home(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if raw == "~" {
        return std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("~"));
    }
    PathBuf::from(raw)
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

const MODEL_EXTENSIONS: &[&str] = &["gguf", "ggml", "safetensors", "bin", "pt", "pth", "onnx", "awq", "gptq"];

fn scan_local_model_dirs(dirs: Vec<(PathBuf, String)>) -> Result<Vec<LocalDiskModel>, String> {
    let mut out: Vec<LocalDiskModel> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    for (root, label) in dirs {
        if !root.exists() {
            continue;
        }
        let root_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let is_ollama = root_name == "models"
            && root.join("manifests").is_dir()
            && (root.to_string_lossy().contains(".ollama") || root.to_string_lossy().contains("ollama"));
        if is_ollama || (label == "Ollama" && root.join("manifests").is_dir()) {
            scan_ollama_root(&root, &label, &mut out, &mut seen_paths);
            continue;
        }
        let is_hf = root_name == "hub" && root.to_string_lossy().to_ascii_lowercase().contains("huggingface");
        if is_hf {
            scan_huggingface_root(&root, &label, &mut out, &mut seen_paths);
            continue;
        }
        if label == "HuggingFace" {
            scan_huggingface_root(&root, &label, &mut out, &mut seen_paths);
            continue;
        }
        scan_generic_root(&root, &label, &mut out, &mut seen_paths);
    }
    out.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.name.cmp(&b.name)));
    out.truncate(800);
    Ok(out)
}

fn scan_ollama_root(root: &Path, label: &str, out: &mut Vec<LocalDiskModel>, seen: &mut HashSet<String>) {
    let manifests = root.join("manifests");
    let blobs = root.join("blobs");
    let mut stack = vec![(manifests.clone(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 7 || visited > 3000 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 3000 {
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_dir() {
                stack.push((path, depth + 1));
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&manifests) else { continue };
            let comps: Vec<&str> = rel.iter().filter_map(|c| c.to_str()).collect();
            if comps.len() < 3 {
                continue;
            }
            let tag = comps[comps.len() - 1];
            let model = comps[comps.len() - 2];
            let registry = comps[0];
            let namespace = if comps.len() >= 4 { Some(comps[comps.len() - 3]) } else { None };
            let name = match namespace {
                Some(ns) if ns != "library" && registry.contains("ollama.ai") => {
                    format!("{ns}/{model}:{tag}")
                }
                _ => format!("{model}:{tag}"),
            };
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            let mut size = 0u64;
            let mut valid = false;
            for key in ["layers", "config"] {
                let Some(arr) = value.get(key) else { continue };
                let digests: Vec<&str> = if let Some(arr) = arr.as_array() {
                    arr.iter().filter_map(|v| v.get("digest").and_then(|d| d.as_str())).collect()
                } else if let Some(d) = arr.get("digest").and_then(|d| d.as_str()) {
                    vec![d]
                } else {
                    Vec::new()
                };
                for digest in digests {
                    let blob_name = digest.replace(':', "-");
                    let blob = blobs.join(&blob_name);
                    if let Ok(meta) = std::fs::metadata(&blob)
                        && meta.is_file()
                        && meta.len() > 0
                        && File::open(&blob).is_ok()
                    {
                        valid = true;
                        size = size.saturating_add(meta.len());
                    }
                }
            }
            if !valid {
                continue;
            }
            let path_str = path.to_string_lossy().to_string();
            if !seen.insert(path_str.clone()) {
                continue;
            }
            out.push(LocalDiskModel {
                name,
                format: "OLLAMA".to_string(),
                source: if label.is_empty() { "Ollama".to_string() } else { label.to_string() },
                path: path_str,
                size_bytes: size,
                available: true,
            });
        }
    }
}

fn scan_huggingface_root(
    root: &Path,
    label: &str,
    out: &mut Vec<LocalDiskModel>,
    seen: &mut HashSet<String>,
) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
        let Some(model_name) = name.strip_prefix("models--") else { continue };
        let model_name = model_name.replace("--", "/");
        // 检查 snapshots 下是否存在 config.json 或权重文件
        let snapshots = path.join("snapshots");
        let mut valid = false;
        let mut size = 0u64;
        let mut stack = vec![(snapshots, 0usize)];
        let mut visited = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            if depth > 4 || visited > 500 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                visited += 1;
                if visited > 500 {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
                if meta.file_type().is_dir() {
                    stack.push((p, depth + 1));
                    continue;
                }
                if !meta.is_file() || meta.len() == 0 {
                    continue;
                }
                let file_name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
                if (file_name == "config.json" || MODEL_EXTENSIONS.contains(&ext.as_str()))
                    && File::open(&p).is_ok()
                {
                    valid = true;
                    size = size.saturating_add(meta.len());
                }
            }
        }
        if !valid {
            continue;
        }
        let path_str = path.to_string_lossy().to_string();
        if !seen.insert(path_str.clone()) {
            continue;
        }
        out.push(LocalDiskModel {
            name: model_name,
            format: "HF".to_string(),
            source: if label.is_empty() { "HuggingFace".to_string() } else { label.to_string() },
            path: path_str,
            size_bytes: size,
            available: true,
        });
    }
}

fn scan_generic_root(root: &Path, label: &str, out: &mut Vec<LocalDiskModel>, seen: &mut HashSet<String>) {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 7 || visited > 5000 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 5000 {
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_dir() {
                stack.push((path, depth + 1));
                continue;
            }
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            if !MODEL_EXTENSIONS.contains(&ext.as_str()) {
                continue;
            }
            if File::open(&path).is_err() {
                continue;
            }
            let path_str = path.to_string_lossy().to_string();
            if !seen.insert(path_str.clone()) {
                continue;
            }
            let rel = path.strip_prefix(root).ok();
            let name = rel
                .map(|r| {
                    let s = r.to_string_lossy().replace('\\', "/");
                    let suffix = format!(".{ext}");
                    s.strip_suffix(&suffix).unwrap_or(&s).to_string()
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string());
            out.push(LocalDiskModel {
                name,
                format: ext.to_ascii_uppercase(),
                source: if label.is_empty() { "模型目录".to_string() } else { label.to_string() },
                path: path_str,
                size_bytes: meta.len(),
                available: true,
            });
        }
    }
}
