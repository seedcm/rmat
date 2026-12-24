//! 权限设置弹层逻辑：DSH 权限预设、审批策略、工具类别开关与工作区范围。

use super::*;

pub const PERMISSION_ROWS: usize = 7;

impl App {
    pub(crate) fn open_permissions_overlay(&mut self) {
        self.permissions_selected = self.permissions_selected.min(PERMISSION_ROWS - 1);
        self.permissions_editor = None;
        if self.dsh_client.is_some()
            && matches!(self.dsh_status, DshConnStatus::Connected)
            && self.dsh_permission_catalog.is_none()
        {
            self.spawn_fetch_permission_catalog();
        }
        self.overlay = Some(OverlayKind::Permissions);
    }

    /// 当前使用模型（active_model_key）的权限设置；不同模型彼此独立。
    pub(crate) fn current_permissions(&self) -> &PermissionsConfig {
        self.config.permissions_for_model(&self.active_model_key())
    }

    /// 修改当前模型权限；首次修改时从全局默认 [permissions] 复制一份。
    pub(crate) fn current_permissions_mut(&mut self) -> &mut PermissionsConfig {
        let key = self.active_model_key();
        self.config.permissions_for_model_mut(&key)
    }

    /// 当前可选的 DSH 权限预设（目录优先；目录缺失时使用内置三个）。
    pub fn permission_options(&self) -> Vec<String> {
        let mut options =
            self.dsh_permission_catalog.as_ref().map(|c| c.option_values()).unwrap_or_else(|| {
                PermissionsConfig::DEFAULT_PRESETS.iter().map(|s| s.to_string()).collect()
            });
        let current = self.current_permissions().dsh_preset.trim().to_string();
        if !current.is_empty() && !options.iter().any(|o| o == &current) {
            options.insert(0, current);
        }
        if options.is_empty() {
            options.push("workspace-write".to_string());
        }
        options
    }

    pub fn current_dsh_permission(&self) -> Option<String> {
        let sid = self.dsh_active_session.as_deref()?;
        self.dsh_sessions.iter().find(|s| s.id == sid).and_then(|s| s.permission.clone())
    }

    pub(crate) fn adjust_permission_row(&mut self, row: usize, delta: i32) {
        let delta = if delta == 0 { 1 } else { delta };
        match row {
            0 => {
                let options = self.permission_options();
                if options.is_empty() {
                    return;
                }
                let current = self.current_permissions().dsh_preset.trim().to_string();
                let idx = options.iter().position(|o| o == current.as_str()).unwrap_or(0);
                let len = options.len() as i32;
                let next = ((idx as i32 + delta) % len + len) % len;
                let preset = options[next as usize].clone();
                if preset == current {
                    return;
                }
                let model_label = self.active_model_label();
                self.current_permissions_mut().dsh_preset = preset.clone();
                self.persist_config();
                if matches!(self.backend, BackendKind::Dsh) {
                    self.apply_dsh_permission_preset(preset);
                } else {
                    self.toast(
                        ToastLevel::Info,
                        format!(
                            "已保存当前模型（{model_label}）的 DSH 权限预设：{}（仅当前模型生效；切换到在线 DSH 时应用）",
                            permissions::preset_label(&preset)
                        ),
                    );
                }
            }
            1 => {
                let idx = self.current_permissions().approval_index() as i32;
                let len = PermissionsConfig::APPROVALS.len() as i32;
                let next = ((idx + delta) % len + len) % len;
                self.current_permissions_mut().approval =
                    PermissionsConfig::APPROVALS[next as usize].to_string();
                self.persist_config();
                let label = self.current_permissions().approval_label().to_string();
                self.toast(ToastLevel::Info, format!("当前模型审批策略：{label}（仅当前模型生效）"));
            }
            2..=5 => {
                let Some(category) = permission_row_category(row) else { return };
                let next = {
                    let perms = self.current_permissions_mut();
                    permissions::toggle_category(perms, category)
                };
                self.persist_config();
                if let Some(enabled) = next {
                    self.toast(
                        ToastLevel::Info,
                        format!(
                            "当前模型 · {}：{}（仅当前模型生效）",
                            category.label(),
                            if enabled { "允许" } else { "禁止" }
                        ),
                    );
                }
            }
            6 => self.start_permission_workspace_edit(),
            _ => {}
        }
    }

    pub(crate) fn start_permission_workspace_edit(&mut self) {
        let mut editor = InputEditor::new(Vec::new());
        editor.set_text(self.current_permissions().workspace.clone());
        self.permissions_editor = Some(editor);
    }

    pub(crate) fn save_permission_workspace_edit(&mut self) {
        let Some(editor) = self.permissions_editor.take() else { return };
        let cleaned: String = editor.text.replace(['\r', '\n'], " ").trim().trim_end_matches('/').to_string();
        self.current_permissions_mut().workspace = cleaned.clone();
        self.persist_config();
        if cleaned.is_empty() {
            self.toast(ToastLevel::Info, "工作区范围已清空：新 DSH 会话使用服务端默认目录");
        } else {
            self.toast(
                ToastLevel::Success,
                format!("已保存工作区范围（新 DSH 会话生效）：{}", truncate_display(&cleaned, 48)),
            );
        }
        self.permissions_selected = 6;
    }

    pub(crate) fn spawn_fetch_permission_catalog(&mut self) {
        let Some(client) = self.dsh_client.clone() else { return };
        let seq = self.dsh_connect_seq;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.permission_catalog().await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshPermissionCatalogLoaded { seq, result });
        });
    }

    /// 将当前模型配置中的权限预设应用到当前 DSH 会话（通过 /permission 命令）。
    pub(crate) fn apply_dsh_permission_preset(&mut self, preset: String) {
        if !matches!(self.backend, BackendKind::Dsh) {
            self.toast(
                ToastLevel::Info,
                format!(
                    "已保存当前模型的 DSH 权限预设：{}（仅当前模型生效；切换到在线 DSH 后应用）",
                    permissions::preset_label(&preset)
                ),
            );
            return;
        }
        let connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        let Some(session_id) = self.dsh_active_session.clone().filter(|_| connected) else {
            self.toast(
                ToastLevel::Info,
                format!(
                    "DSH 权限预设已保存：{}（新会话或下次发送时生效）",
                    permissions::preset_label(&preset)
                ),
            );
            return;
        };
        let Some(client) = self.dsh_client.clone() else { return };
        self.dsh_permission_applying = true;
        self.toast(
            ToastLevel::Info,
            format!("正在为当前 DSH 会话设置权限：{}…", permissions::preset_label(&preset)),
        );
        let tx = self.tx.clone();
        let seq = self.dsh_connect_seq;
        let preset_for_task = preset.clone();
        tokio::spawn(async move {
            let result =
                client.set_permission_preset(&session_id, &preset_for_task).await.map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::DshPermissionApplied { seq, preset: preset_for_task, result });
        });
    }

    /// 权限弹层中展示的预设名称（中文别名优先）。
    pub fn preset_display_label(&self, preset: &str) -> String {
        permissions::preset_label(preset)
    }
}

pub fn permission_row_category(row: usize) -> Option<ToolCategory> {
    match row {
        2 => Some(ToolCategory::Write),
        3 => Some(ToolCategory::Exec),
        4 => Some(ToolCategory::Network),
        5 => Some(ToolCategory::Other),
        _ => None,
    }
}
