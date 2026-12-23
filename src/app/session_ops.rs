//! 会话重命名与聊天记录导出（用户指定保存路径）。

use super::*;

impl App {
    fn rename_allowed(&mut self) -> bool {
        match &self.backend {
            BackendKind::Dsh => {
                if self.dsh_active_session.is_none() {
                    self.toast(ToastLevel::Warn, "当前还没有 DSH 会话可重命名（发送消息后创建）");
                    return false;
                }
                true
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                if !self.local_session.has_conversation() {
                    self.toast(ToastLevel::Warn, "当前会话还没有内容可重命名");
                    return false;
                }
                true
            }
        }
    }

    pub(crate) fn open_rename_overlay(&mut self) {
        if !self.rename_allowed() {
            return;
        }
        let title = self.active_title();
        self.rename_editor = InputEditor::new(Vec::new());
        self.rename_editor.set_text(title);
        self.overlay = Some(OverlayKind::Rename);
    }

    /// `/rename 新名称` 的直接重命名入口。
    pub(crate) fn rename_with_title(&mut self, title: &str) {
        if !self.rename_allowed() {
            return;
        }
        self.rename_editor = InputEditor::new(Vec::new());
        self.rename_editor.set_text(title.trim().to_string());
        self.submit_rename();
    }

    pub(crate) fn submit_rename(&mut self) {
        let raw = self.rename_editor.take();
        let title: String = raw.replace(['\r', '\n'], " ").trim().chars().take(80).collect();
        if title.trim().is_empty() {
            self.toast(ToastLevel::Warn, "会话名称不能为空");
            self.rename_editor.set_text(raw);
            return;
        }
        self.overlay = None;
        match &self.backend {
            BackendKind::Dsh => {
                let Some(sid) = self.dsh_active_session.clone() else { return };
                let previous = self.dsh_title.clone().unwrap_or_else(|| "未命名会话".to_string());
                self.dsh_title = Some(title.clone());
                self.save_dsh_cache();
                let connected =
                    self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
                if connected && let Some(client) = self.dsh_client.clone() {
                    let tx = self.tx.clone();
                    let new_title = title.clone();
                    let prev = previous.clone();
                    tokio::spawn(async move {
                        let result = client.rename(&sid, &new_title).await.map_err(|e| e.to_string());
                        let _ = tx.send(AppEvent::DshRenameDone { result, title: new_title, previous: prev });
                    });
                    self.toast(
                        ToastLevel::Info,
                        format!("正在重命名 DSH 会话：{}", truncate_display(&title, 32)),
                    );
                } else {
                    self.toast(ToastLevel::Info, "已更新本地缓存中的会话标题（离线状态，未同步远端）");
                }
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                self.local_session.title = title.clone();
                self.local_session.touch();
                self.save_local_session();
                self.toast(ToastLevel::Success, format!("会话已重命名：{}", truncate_display(&title, 36)));
            }
        }
    }

    pub(crate) fn open_save_overlay(&mut self) {
        let has_content = self.active_messages().iter().any(|m| {
            !m.pending
                && (!m.content.trim().is_empty()
                    || m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
                    || !m.tool_calls.is_empty())
        });
        if !has_content {
            self.toast(ToastLevel::Warn, "当前会话还没有可保存的聊天内容");
            return;
        }
        let now = now_millis();
        let project = self.current_project_path();
        let project_opt = (!project.is_empty()).then_some(project.as_str());
        let default = match export::resolve_export_path_in_project("", &self.active_title(), now, project_opt)
        {
            Ok(path) => path.to_string_lossy().to_string(),
            Err(e) => {
                self.toast(ToastLevel::Error, e);
                return;
            }
        };
        let mut path = InputEditor::new(Vec::new());
        path.set_text(default);
        self.save_state = Some(SaveState { path, focus: 0, include_reasoning: true, include_tools: true });
        self.overlay = Some(OverlayKind::Save);
    }

    pub(crate) fn submit_save_overlay(&mut self) {
        let Some(state) = self.save_state.take() else {
            self.overlay = None;
            return;
        };
        let raw: String = state.path.text.replace(['\r', '\n'], "").trim().to_string();
        let options =
            ExportOptions { include_reasoning: state.include_reasoning, include_tools: state.include_tools };
        self.overlay = None;
        self.spawn_export(raw, options);
    }

    pub(crate) fn execute_save_command(&mut self, args: &str) {
        let raw = args.trim();
        if raw.is_empty() {
            self.open_save_overlay();
        } else {
            self.spawn_export(raw.to_string(), ExportOptions::full());
        }
    }

    /// 导出当前会话内容到指定路径（空路径使用默认目录）。DSH 在线时先从远端拉取更完整的消息。
    pub(crate) fn spawn_export(&mut self, raw_path: String, options: ExportOptions) {
        let has_content = self.active_messages().iter().any(|m| {
            !m.pending
                && (!m.content.trim().is_empty()
                    || m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
                    || !m.tool_calls.is_empty())
        });
        if !has_content {
            self.toast(ToastLevel::Warn, "当前会话还没有可保存的聊天内容");
            return;
        }
        let title = self.active_title();
        let backend_label = self.backend_display_name();
        let model = self.active_model_label();
        let session_id = self.active_session_label();
        let now = now_millis();
        let project = self.current_project_path();
        let project_opt = (!project.is_empty()).then_some(project.as_str());
        let path = match export::resolve_export_path_in_project(&raw_path, &title, now, project_opt) {
            Ok(path) => path,
            Err(e) => {
                self.toast(ToastLevel::Error, e);
                return;
            }
        };
        let path_for_task = path.clone();
        let tx = self.tx.clone();
        match self.backend.clone() {
            BackendKind::Dsh => {
                let cached = self.dsh_messages.clone();
                let fetch = if matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.dsh_client.clone().zip(self.dsh_active_session.clone())
                } else {
                    None
                };
                tokio::spawn(async move {
                    let mut messages = cached;
                    if let Some((client, sid)) = fetch
                        && let Ok(loaded) = client.load_session(&sid, 200).await
                        && !loaded.messages.is_empty()
                    {
                        messages = loaded.messages;
                    }
                    let result = export::export_chat_to_path(
                        &path_for_task,
                        &title,
                        &backend_label,
                        &model,
                        &session_id,
                        &messages,
                        &options,
                        now,
                    );
                    let _ = tx.send(AppEvent::Exported(result));
                });
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                let messages = self.active_messages().to_vec();
                tokio::spawn(async move {
                    let result = export::export_chat_to_path(
                        &path_for_task,
                        &title,
                        &backend_label,
                        &model,
                        &session_id,
                        &messages,
                        &options,
                        now,
                    );
                    let _ = tx.send(AppEvent::Exported(result));
                });
            }
        }
        self.toast(
            ToastLevel::Info,
            format!("正在保存聊天记录到：{}", truncate_display(&path.to_string_lossy(), 56)),
        );
    }
}
