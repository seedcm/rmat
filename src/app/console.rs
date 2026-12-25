//! F6 控制台：列出所有检测到的本地/在线模型并设置每个模型的参数与后端连接操作。

use super::*;
use crossterm::event::{KeyCode, KeyEvent};

impl App {
    pub(crate) fn open_console_overlay(&mut self) {
        self.refresh_local_services();
        self.spawn_local_disk_scan();
        if !self.providers_probing {
            self.spawn_providers_discover();
        }
        self.console_models = self.detected_models();
        self.console_selected = self
            .console_models
            .iter()
            .position(|m| m.active)
            .or_else(|| (!self.console_models.is_empty()).then_some(0))
            .unwrap_or(0);
        self.console_scroll = 0;
        self.console_focus_list = true;
        self.console_setting_selected = 0;
        self.rebuild_local_model_candidates();
        self.overlay = Some(OverlayKind::Console);
    }

    pub(crate) fn refresh_console_models(&mut self) {
        let selected_key = self.console_models.get(self.console_selected).map(|m| m.key.clone());
        self.console_models = self.detected_models();
        if let Some(key) = selected_key {
            self.console_selected = self
                .console_models
                .iter()
                .position(|m| m.key == key)
                .or_else(|| self.console_models.iter().position(|m| m.active))
                .unwrap_or(0);
        } else {
            self.console_selected = self.console_models.iter().position(|m| m.active).unwrap_or(0);
        }
        if self.console_selected >= self.console_models.len() {
            self.console_selected = self.console_models.len().saturating_sub(1);
        }
        self.rebuild_local_model_candidates();
    }

    pub(crate) fn console_selected_model(&self) -> Option<DetectedModel> {
        self.console_models.get(self.console_selected).cloned()
    }

    pub(crate) fn handle_console_key(&mut self, key: KeyEvent) {
        let model_count = self.console_models.len().max(1);
        let setting_rows = 8usize;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Tab | KeyCode::BackTab => {
                self.console_focus_list = !self.console_focus_list;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.console_focus_list {
                    self.console_selected = self.console_selected.saturating_sub(1);
                } else {
                    self.console_setting_selected = self.console_setting_selected.saturating_sub(1);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.console_focus_list {
                    self.console_selected = (self.console_selected + 1).min(model_count - 1);
                } else {
                    self.console_setting_selected = (self.console_setting_selected + 1).min(setting_rows - 1);
                }
            }
            KeyCode::PageUp => {
                if self.console_focus_list {
                    self.console_selected = self.console_selected.saturating_sub(6);
                } else {
                    self.adjust_console_setting(-1, true);
                }
            }
            KeyCode::PageDown => {
                if self.console_focus_list {
                    self.console_selected = (self.console_selected + 6).min(model_count - 1);
                } else {
                    self.adjust_console_setting(1, true);
                }
            }
            KeyCode::Home => {
                if self.console_focus_list {
                    self.console_selected = 0;
                } else {
                    self.console_setting_selected = 0;
                }
            }
            KeyCode::End => {
                if self.console_focus_list {
                    self.console_selected = model_count - 1;
                } else {
                    self.console_setting_selected = setting_rows - 1;
                }
            }
            KeyCode::Enter => {
                if self.console_focus_list {
                    self.console_focus_list = false;
                    self.console_setting_selected = 0;
                } else {
                    self.adjust_console_setting(1, false);
                }
            }
            KeyCode::Left | KeyCode::Char('h') if !self.console_focus_list => {
                self.adjust_console_setting(-1, false);
            }
            KeyCode::Right | KeyCode::Char('l') if !self.console_focus_list => {
                self.adjust_console_setting(1, false);
            }
            KeyCode::Char(' ') if !self.console_focus_list => {
                self.adjust_console_setting(1, false);
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                self.open_local_model_picker();
            }
            KeyCode::Char('d') | KeyCode::Char('D') => {
                let Some(model) = self.console_selected_model() else { return };
                if self.remove_model_params_override(&model.key) {
                    self.persist_config();
                    self.toast(ToastLevel::Success, format!("模型 {} 已恢复使用全局默认参数", model.name));
                } else {
                    self.toast(ToastLevel::Info, format!("模型 {} 当前已继承全局默认参数", model.name));
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.overlay = None;
                self.open_deepseek_key_setup();
            }
            KeyCode::Char('w') | KeyCode::Char('W') => {
                self.start_account_web_login();
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                self.open_login();
            }
            KeyCode::Char('o') | KeyCode::Char('O') => {
                self.logout_dsh();
            }
            KeyCode::Char('r') | KeyCode::Char('R') => self.refresh_console_backend(),
            KeyCode::Char('s') | KeyCode::Char('S') => self.console_start_strata(),
            KeyCode::Char('x') | KeyCode::Char('X') => self.console_stop_strata(),
            KeyCode::Char('t') | KeyCode::Char('T') => self.start_strata_op(StrataOp::Restart),
            KeyCode::Char('v') | KeyCode::Char('V') => self.console_verify_strata(),
            KeyCode::Char('p') | KeyCode::Char('P') => self.console_probe_backend(),
            KeyCode::Char('n') | KeyCode::Char('N') => {
                if self.backend == BackendKind::Dsh {
                    self.new_session();
                } else {
                    self.overlay = None;
                    self.new_dsh_session();
                }
            }
            _ => {}
        }
    }

    fn console_start_strata(&mut self) {
        if let Some(model) = self.console_selected_model()
            && model.backend == BackendKind::Strata
        {
            self.start_strata_op(StrataOp::Start);
        } else {
            self.start_strata_op(StrataOp::Start);
        }
    }

    fn console_stop_strata(&mut self) {
        self.start_strata_op(StrataOp::Stop);
    }

    fn console_verify_strata(&mut self) {
        self.start_strata_op(StrataOp::Verify);
    }

    fn console_probe_backend(&mut self) {
        match self.console_selected_model().map(|m| m.backend) {
            Some(BackendKind::Strata) => {
                self.spawn_strata_probe();
                self.toast(ToastLevel::Info, "正在探测本地 Strata 运行状态…");
            }
            Some(BackendKind::Provider(id)) => {
                self.spawn_providers_discover();
                if self.find_provider(&id).is_some_and(|p| p.config.kind == ProviderKind::Online) {
                    self.refresh_provider_balance(&id);
                }
                self.toast(ToastLevel::Info, "正在重新探测模型提供方与余额…");
            }
            Some(BackendKind::Dsh) => {
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.spawn_dsh_account_refresh();
                    self.toast(ToastLevel::Info, "正在刷新在线 DSH 会话与账号余额…");
                } else if let Some(account) = self.dsh_account.clone() {
                    self.spawn_dsh_connect(account, false);
                    self.toast(ToastLevel::Info, "正在重新连接在线 DSH…");
                } else {
                    self.toast(ToastLevel::Warn, "尚未登录在线 DSH：按 L 登录或 W 网页登录 DeepSeek 账号");
                }
            }
            _ => {}
        }
    }

    fn refresh_console_backend(&mut self) {
        self.spawn_providers_discover();
        self.spawn_strata_probe();
        if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
            self.spawn_refresh_dsh_sessions();
            self.spawn_dsh_account_refresh();
        }
        self.refresh_console_models();
        self.toast(ToastLevel::Info, "正在刷新本地/在线模型与连接状态…");
    }

    pub(crate) fn adjust_console_setting(&mut self, delta: i32, big: bool) {
        let Some(model) = self.console_selected_model() else { return };
        let row = self.console_setting_selected;
        if model.backend == BackendKind::Dsh {
            self.toast(
                ToastLevel::Info,
                "在线 DSH 模型的采样与输出参数由服务端管理；可在 F2 服务设置切换模型/推理强度与权限",
            );
            return;
        }
        if row == 7 {
            let on = {
                let params = self.model_params_for_key_mut(&model.key);
                params.auto = !params.auto;
                params.auto
            };
            self.persist_config();
            self.toast(
                ToastLevel::Success,
                format!("模型 {} 自动参数标记：{}", model.name, if on { "开启" } else { "关闭（手动）" }),
            );
            return;
        }
        let key = model.key.clone();
        let p = self.model_params_for_key_mut(&key);
        let dir = if delta == 0 { 1 } else { delta };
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
                p.context_budget = (p.context_budget as i64 + dir as i64 * step).clamp(1024, 524_288) as u32;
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
                p.reasoning_budget = (p.reasoning_budget as i64 + dir as i64 * step).clamp(0, 65_536) as u32;
                p.auto = false;
            }
            _ => return,
        }
        p.clamp();
        self.persist_config();
    }
}
