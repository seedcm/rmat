//! 新会话创建后的保存位置面板：会话名称、项目地址、文件夹；创建 PRJ/UD 并应用模型工作目录。

use super::*;
use crate::config::now_millis;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl NewSessionSetupState {
    fn field_mut(&mut self) -> &mut InputEditor {
        match self.focus {
            1 => &mut self.project,
            2 => &mut self.folder,
            _ => &mut self.name,
        }
    }
}

impl App {
    /// 新建会话后弹出保存位置面板（所有模型：Strata / 自定义提供方 / 在线 DSH）。
    pub(crate) fn open_new_session_setup(&mut self) {
        let default_name = format!("会话-{}", export::timestamp_slug(now_millis()));
        let project = {
            let current = self.current_project_path();
            if current.trim().is_empty() {
                std::env::current_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
            } else {
                current
            }
        };
        let mut name = InputEditor::new(Vec::new());
        name.set_text(default_name);
        let mut project_editor = InputEditor::new(Vec::new());
        project_editor.set_text(project);
        let folder = InputEditor::new(Vec::new());
        self.new_session_setup =
            Some(NewSessionSetupState { name, project: project_editor, folder, focus: 0, error: None });
        self.overlay = Some(OverlayKind::NewSessionSetup);
    }

    pub(crate) fn handle_new_session_setup_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.new_session_setup = None;
                self.overlay = None;
                self.toast(
                    ToastLevel::Info,
                    "已取消保存位置设置：当前仍为空白新会话，可重新 /new 或按 Ctrl+N 配置",
                );
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(state) = self.new_session_setup.as_mut() {
                    state.focus = (state.focus + 1) % 3;
                    state.error = None;
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(state) = self.new_session_setup.as_mut() {
                    state.focus = (state.focus + 2) % 3;
                    state.error = None;
                }
            }
            KeyCode::Enter => {
                if !key.modifiers.contains(KeyModifiers::SHIFT) && !key.modifiers.contains(KeyModifiers::ALT)
                {
                    self.submit_new_session_setup();
                }
            }
            _ => {
                if let Some(state) = self.new_session_setup.as_mut()
                    && crate::app::keys::edit_buffer(state.field_mut(), key, false)
                {
                    state.error = None;
                }
            }
        }
    }

    pub(crate) fn paste_new_session_setup(&mut self, text: &str) {
        let single = text.replace(['\r', '\n'], " ");
        if let Some(state) = self.new_session_setup.as_mut() {
            state.field_mut().insert_str(&single);
            state.error = None;
        }
    }

    pub(crate) fn submit_new_session_setup(&mut self) {
        let Some(state) = self.new_session_setup.as_ref() else {
            self.overlay = None;
            return;
        };
        let name: String = state.name.text.replace(['\r', '\n'], " ").trim().chars().take(120).collect();
        let project_raw = state.project.text.trim().to_string();
        let folder_raw = state.folder.text.trim().to_string();
        if name.is_empty() {
            if let Some(state) = self.new_session_setup.as_mut() {
                state.focus = 0;
                state.error = Some("会话名称不能为空".to_string());
            }
            return;
        }
        let (base, prj, ud) = match archive::prepare_session_archive_dirs(&project_raw, &folder_raw) {
            Ok(v) => v,
            Err(e) => {
                if let Some(state) = self.new_session_setup.as_mut() {
                    state.error = Some(e);
                }
                return;
            }
        };
        // 统一走项目地址设置：创建项目登记目录并同步终端 cwd；随后写入归档目录。
        self.set_current_project_path(&base);
        match self.backend.clone() {
            BackendKind::Dsh => {
                self.dsh_project_path = base.clone();
                self.dsh_title = Some(name.clone());
                self.dsh_prj_dir = prj.clone();
                self.dsh_ud_dir = ud.clone();
                self.save_workspace_state();
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                self.local_session.title = name.clone();
                self.local_session.project_path = base.clone();
                self.local_session.prj_dir = prj.clone();
                self.local_session.ud_dir = ud.clone();
                self.local_session.touch();
                self.save_local_session();
                self.refresh_history_entries_following_current();
            }
        }
        self.new_session_setup = None;
        self.overlay = None;
        let sync_err = self.sync_session_archive().err();
        match sync_err {
            Some(e) => {
                self.toast(ToastLevel::Warn, format!("归档初始化失败：{e}"));
            }
            None => {
                self.toast(
                    ToastLevel::Success,
                    format!(
                        "会话「{}」已保存到：{}（PRJ 模型产物 / UD 聊天记录）",
                        truncate_display(&name, 28),
                        truncate_display(&base, 46)
                    ),
                );
            }
        }
    }
}
