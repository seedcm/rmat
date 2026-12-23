//! 会话项目地址（project_path）：设置当前会话项目、按项目查看与选择会话。

use super::*;

/// 规整用户输入的项目路径：去空白/换行，去掉非根路径末尾的斜杠。
pub fn normalize_project_path(raw: &str) -> String {
    let mut path: String = raw.replace(['\r', '\n'], " ").trim().to_string();
    while path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path
}

impl App {
    /// 当前会话的项目地址（DSH 会话使用 dsh_project_path，其它后端使用 local_session.project_path）。
    pub fn current_project_path(&self) -> String {
        match &self.backend {
            BackendKind::Dsh => self.dsh_project_path.trim().to_string(),
            BackendKind::Strata | BackendKind::Provider(_) => {
                self.local_session.project_path.trim().to_string()
            }
        }
    }

    /// 设置当前会话项目地址（同时用于 DSH 新会话的 cwd）。
    pub fn set_current_project_path(&mut self, raw: &str) {
        let path = normalize_project_path(raw);
        match &self.backend {
            BackendKind::Dsh => {
                let active = self.dsh_active_session.is_some();
                self.dsh_project_path = path.clone();
                if active {
                    self.save_dsh_cache();
                }
                if path.is_empty() {
                    self.toast(
                        ToastLevel::Info,
                        if active {
                            "已清除当前 DSH 会话的项目地址（仅本地标记；远端工作目录不变）"
                        } else {
                            "已清除项目地址；新 DSH 会话将使用权限工作区/服务端默认目录"
                        },
                    );
                } else if active {
                    self.toast(
                        ToastLevel::Success,
                        format!(
                            "已设置当前会话项目地址：{}（仅本地标记；DSH 远端工作目录由会话创建时确定）",
                            truncate_display(&path, 42)
                        ),
                    );
                } else {
                    self.toast(
                        ToastLevel::Success,
                        format!("已设置新 DSH 会话项目地址（将作为 cwd）：{}", truncate_display(&path, 42)),
                    );
                }
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                self.local_session.project_path = path.clone();
                self.local_session.touch();
                if self.local_session.has_conversation() {
                    self.save_local_session();
                }
                if path.is_empty() {
                    self.toast(ToastLevel::Info, "已清除当前会话的项目地址");
                } else {
                    self.toast(
                        ToastLevel::Success,
                        format!("已设置当前会话项目地址：{}", truncate_display(&path, 42)),
                    );
                }
            }
        }
    }

    pub(crate) fn open_project_edit(&mut self) {
        let current = self.current_project_path();
        let mut editor = InputEditor::new(Vec::new());
        editor.set_text(current);
        self.projects_editor = Some(editor);
    }

    pub(crate) fn save_project_edit(&mut self) {
        let Some(editor) = self.projects_editor.take() else { return };
        let raw = editor.text.clone();
        self.set_current_project_path(&raw);
        self.refresh_projects_view();
        if let Some(pos) = self.project_entries.iter().position(|e| !e.all && e.current) {
            self.projects_selected = pos;
        }
    }

    pub(crate) fn open_project_overlay(&mut self) {
        if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
            self.spawn_refresh_dsh_sessions();
        }
        self.projects_editor = None;
        self.rebuild_history_entries();
        let selected = match &self.history_project_filter {
            Some(filter) => self.project_entries.iter().position(|e| !e.all && e.path == *filter),
            None => None,
        };
        self.projects_selected =
            selected.or_else(|| self.project_entries.iter().position(|e| !e.all && e.current)).unwrap_or(0);
        self.projects_scroll = 0;
        self.overlay = Some(OverlayKind::Projects);
    }

    /// 刷新项目条目与筛选视图，并尽量保持当前选中的项目行。
    pub(crate) fn refresh_projects_view(&mut self) {
        let selected_path =
            self.project_entries.get(self.projects_selected).filter(|e| !e.all).map(|e| e.path.clone());
        let had_all = self.project_entries.get(self.projects_selected).is_some_and(|e| e.all);
        self.rebuild_history_entries();
        if let Some(path) = selected_path {
            if let Some(pos) = self.project_entries.iter().position(|e| !e.all && e.path == path) {
                self.projects_selected = pos;
            }
        } else if had_all {
            self.projects_selected = 0;
        }
        if self.projects_selected >= self.project_entries.len() {
            self.projects_selected = self.project_entries.len().saturating_sub(1);
        }
    }

    /// 在项目会话选择器中打开所选项目对应的历史记录（按项目筛选，可预览并打开会话）。
    pub(crate) fn open_selected_project_sessions(&mut self) {
        let Some(entry) = self.project_entries.get(self.projects_selected).cloned() else { return };
        let filter = if entry.all { None } else { Some(entry.path) };
        self.open_history_overlay_for_project(filter);
    }

    pub(crate) fn open_history_overlay_for_project(&mut self, filter: Option<String>) {
        self.history_project_filter = filter;
        if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
            self.spawn_refresh_dsh_sessions();
        }
        self.rebuild_history_entries();
        self.history_selected = 0;
        self.history_scroll = 0;
        self.history_preview_scroll = 0;
        self.overlay = Some(OverlayKind::Sessions);
    }

    /// 将项目选择器当前行设为当前会话的项目地址。
    pub(crate) fn apply_selected_project_as_current(&mut self) {
        let Some(entry) = self.project_entries.get(self.projects_selected).cloned() else { return };
        if entry.all {
            self.toast(
                ToastLevel::Warn,
                "「全部项目」不是具体项目：请选择一个项目行，或按 E 直接编辑项目地址",
            );
            return;
        }
        self.set_current_project_path(&entry.path);
        self.refresh_projects_view();
    }
}
