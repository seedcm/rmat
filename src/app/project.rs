//! 会话项目地址（project_path）：设置当前会话项目、按项目查看与选择会话。

use super::*;

/// 规整用户输入的项目路径：展开 ~ 与相对当前目录，词法折叠 ./..，
/// 解析真实绝对路径（含软链接），去掉首尾空白、引号与末尾斜杠。
pub fn normalize_project_path(raw: &str) -> String {
    real_project_path(raw, false).unwrap_or_default()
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
    ///
    /// 严格按项目地址保存该项目的所有会话与文件：
    /// - 项目目录/.rmat/sessions 用于保存会话；导出路径也限制在项目目录内；
    /// - 本地会话切换项目时会把会话文件迁移到新项目目录并删除旧副本；
    /// - DSH 已有会话的远端工作目录创建后不可变；切换项目地址时保留旧会话历史并切换到新的
    ///   项目地址，下一次发送会在新项目地址创建新的 DSH 会话；运行中禁止切换。
    pub fn set_current_project_path(&mut self, raw: &str) {
        // 存储与展示系统真实绝对路径（展开 ~/相对路径、折叠 ..、解析软链接），
        // 保证界面显示的路径与硬盘上的实际目录完全一致。
        let path = match real_project_path(raw, true) {
            Ok(path) => path,
            Err(e) => {
                self.toast(ToastLevel::Error, format!("项目地址不可用：{e}"));
                return;
            }
        };
        if !path.is_empty()
            && let Err(e) = self.store.ensure_project(&path)
        {
            self.toast(ToastLevel::Error, format!("项目地址不可用：{e}"));
            return;
        }
        match &self.backend {
            BackendKind::Dsh => {
                if self.dsh_polling || self.dsh_loading_session {
                    self.toast(ToastLevel::Warn, "DSH 正在运行或载入会话：请等待完成/取消后再修改项目地址");
                    return;
                }
                let old_path = real_project_path(&self.dsh_project_path, false)
                    .unwrap_or_else(|_| normalize_project_path(&self.dsh_project_path));
                if path == old_path {
                    self.toast(
                        ToastLevel::Info,
                        if path.is_empty() {
                            "当前会话项目地址已是未设置".to_string()
                        } else {
                            format!("当前会话项目地址未变化：{}", truncate_display(&path, 42))
                        },
                    );
                    return;
                }
                let had_active = self.dsh_active_session.is_some();
                if had_active {
                    // 先把旧会话缓存严格保存到旧项目目录，再清空活动会话。
                    self.save_dsh_cache();
                    self.dsh_active_session = None;
                    self.dsh_title = None;
                    self.dsh_messages.clear();
                    self.dsh_run_state = DshRunState::default();
                    self.scroll = 0;
                    self.think_scroll = 0;
                    self.reset_thinking_view();
                    self.sync_input_history_scope();
                }
                self.dsh_project_path = path.clone();
                if path.is_empty() {
                    self.toast(
                        ToastLevel::Info,
                        if had_active {
                            "已清除项目地址：原 DSH 会话已保存在历史；下一次发送将按默认工作区创建新 DSH 会话"
                        } else {
                            "已清除项目地址；新 DSH 会话将使用权限工作区/服务端默认目录"
                        },
                    );
                } else if had_active {
                    self.toast(
                        ToastLevel::Success,
                        format!(
                            "已切换到项目地址：{}；原 DSH 会话已保留在历史，下一次发送将在新项目目录创建 DSH 会话",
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
                } else {
                    self.save_workspace_state();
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
        self.save_workspace_state();
        self.sync_terminal_cwd();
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
