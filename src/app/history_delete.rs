//! 本地历史记录删除：F3 历史面板删除选中会话（x）、删除筛选/选中项目（X），
//! 项目选择器删除选中项目（x）；确认后清理对应的本地会话文件、对话明细、DSH 本地缓存、
//! 工作区引用与项目登记，不删除项目源码或 DSH 远端服务器历史。

use crossterm::event::{KeyCode, KeyEvent};

use super::*;
use crate::config::write_private_atomic;

pub(crate) fn load_deleted_remote_sessions(paths: &Paths) -> HashSet<String> {
    let path = paths.data_dir.join("deleted_remote_sessions.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .map(|ids| ids.into_iter().collect())
        .unwrap_or_default()
}

fn same_project_path(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    match (resolve_project_path(a), resolve_project_path(b)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

#[derive(Default)]
struct DeleteReport {
    sessions: usize,
    detail_dirs: usize,
    tombstones: usize,
    errors: Vec<String>,
}

impl DeleteReport {
    fn push_error(&mut self, what: &str, err: std::io::Error) {
        if err.kind() != std::io::ErrorKind::NotFound {
            self.errors.push(format!("{what}：{err}"));
        }
    }
}

impl App {
    fn request_delete_project_target(&mut self, raw_path: &str, return_to: OverlayKind) {
        let path = raw_path.trim().to_string();
        if path.is_empty() {
            self.toast(ToastLevel::Warn, "当前没有可删除的项目（项目地址为空）");
            return;
        }
        if self.project_generating(&path) {
            self.toast(ToastLevel::Warn, "该项目下仍有模型正在生成或运行：请先等待完成/取消后再删除");
            return;
        }
        let count =
            self.store.list_sessions().iter().filter(|s| same_project_path(&s.project_path, &path)).count();
        self.history_delete =
            Some(HistoryDeleteState { target: HistoryDeleteTarget::Project { path, count }, return_to });
        self.overlay = Some(OverlayKind::HistoryDelete);
    }

    pub(crate) fn request_delete_selected_history(&mut self) {
        let Some(entry) = self.history_entries.get(self.history_selected).cloned() else {
            self.toast(ToastLevel::Warn, "请先选择要删除的历史会话");
            return;
        };
        if entry.is_new {
            self.toast(ToastLevel::Warn, "「新建会话」入口不可删除：请选择一条具体历史会话");
            return;
        }
        if self.session_generating(&entry.key) {
            self.toast(ToastLevel::Warn, "该会话正在生成中，无法删除：请先等待完成或取消当前回合");
            return;
        }
        self.history_delete = Some(HistoryDeleteState {
            target: HistoryDeleteTarget::Conversation {
                id: entry.key,
                title: if entry.title.trim().is_empty() {
                    "未命名会话".to_string()
                } else {
                    entry.title
                },
                backend: entry.backend,
                project_path: entry.project_path,
                remote_only: entry.remote_only,
            },
            return_to: OverlayKind::Sessions,
        });
        self.overlay = Some(OverlayKind::HistoryDelete);
    }

    pub(crate) fn request_delete_project_from_history(&mut self) {
        let path = self.history_project_filter.clone().filter(|p| !p.trim().is_empty()).or_else(|| {
            self.history_entries
                .get(self.history_selected)
                .map(|e| e.project_path.clone())
                .filter(|p| !p.trim().is_empty())
        });
        match path {
            Some(path) => self.request_delete_project_target(&path, OverlayKind::Sessions),
            None => self.toast(
                ToastLevel::Warn,
                "当前没有关联项目：请按 P 在项目选择器中选择项目，或选中带项目地址的历史会话",
            ),
        }
    }

    pub(crate) fn request_delete_project_selected(&mut self) {
        let Some(entry) = self.project_entries.get(self.projects_selected).cloned() else {
            return;
        };
        if entry.all {
            self.toast(ToastLevel::Warn, "「全部项目」不是具体项目：请选择一个项目行后再删除");
            return;
        }
        self.request_delete_project_target(&entry.path, OverlayKind::Projects);
    }

    pub(crate) fn handle_history_delete_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => self.confirm_history_delete(),
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('n') | KeyCode::Char('N') => {
                self.cancel_history_delete()
            }
            _ => {}
        }
    }

    pub(crate) fn cancel_history_delete(&mut self) {
        let return_to =
            self.history_delete.take().map(|state| state.return_to).unwrap_or(OverlayKind::Sessions);
        match return_to {
            OverlayKind::Projects => {
                self.refresh_projects_view();
                if self.projects_selected >= self.project_entries.len() {
                    self.projects_selected = self.project_entries.len().saturating_sub(1);
                }
            }
            _ => {
                self.rebuild_history_entries();
                if self.history_selected >= self.history_entries.len() {
                    self.history_selected = self.history_entries.len().saturating_sub(1);
                }
            }
        }
        self.overlay = Some(return_to);
    }

    pub(crate) fn confirm_history_delete(&mut self) {
        let Some(state) = self.history_delete.take() else { return };
        let mut report = DeleteReport::default();
        let return_to = state.return_to;
        let target_desc;
        match &state.target {
            HistoryDeleteTarget::Conversation { id, title, backend, project_path, remote_only } => {
                target_desc = format!("会话「{title}」");
                self.delete_conversation_local(id, backend, project_path, *remote_only, &mut report);
            }
            HistoryDeleteTarget::Project { path, .. } => {
                target_desc = format!("项目 {path}");
                self.delete_project_local(path, &mut report);
            }
        }
        self.refresh_local_sessions();
        self.sync_input_history_scope();
        self.save_workspace_state();
        match return_to {
            OverlayKind::Projects => {
                self.refresh_projects_view();
                if self.projects_selected >= self.project_entries.len() {
                    self.projects_selected = self.project_entries.len().saturating_sub(1);
                }
                self.overlay = Some(OverlayKind::Projects);
            }
            _ => {
                self.rebuild_history_entries();
                if self.history_selected >= self.history_entries.len() {
                    self.history_selected = self.history_entries.len().saturating_sub(1);
                }
                self.overlay = Some(OverlayKind::Sessions);
            }
        }
        if !report.errors.is_empty() {
            self.toast(
                ToastLevel::Warn,
                format!(
                    "已删除{target_desc}的本地历史，但部分文件删除失败（{} 项）：{}",
                    report.errors.len(),
                    report.errors.join("；")
                ),
            );
            return;
        }
        let detail = match &state.target {
            HistoryDeleteTarget::Conversation { .. } => {
                let mut parts = vec!["本地会话文件、对话明细目录与工作区引用已清理".to_string()];
                if report.tombstones > 0 {
                    parts.push("远端 DSH 历史未删除，已从本地历史列表隐藏".to_string());
                }
                parts.join("；")
            }
            HistoryDeleteTarget::Project { .. } => {
                format!(
                    "已删除 {} 个会话记录、项目 .rmat 历史文件（sessions/conversations/exports）、工作区引用与项目登记；项目源码/其他文件未删除",
                    report.sessions
                )
            }
        };
        self.toast(ToastLevel::Success, format!("已删除{target_desc}，{detail}"));
    }

    fn session_generating(&self, id: &str) -> bool {
        if self.local_generating && self.local_session.id == id {
            return true;
        }
        if self.dsh_polling && self.dsh_active_session.as_deref() == Some(id) {
            return true;
        }
        self.model_spaces.values().any(|space| {
            (space.runtime.local_generating && space.local_session.as_ref().is_some_and(|s| s.id == id))
                || (space.runtime.dsh_polling && space.dsh_active_session.as_deref() == Some(id))
        })
    }

    fn project_generating(&self, path: &str) -> bool {
        if self.local_generating && same_project_path(&self.local_session.project_path, path) {
            return true;
        }
        if self.dsh_polling && same_project_path(&self.dsh_project_path, path) {
            return true;
        }
        self.model_spaces.values().any(|space| {
            (space.runtime.local_generating
                && space.local_session.as_ref().is_some_and(|s| same_project_path(&s.project_path, path)))
                || (space.runtime.dsh_polling && same_project_path(&space.dsh_project_path, path))
        })
    }

    fn remove_workspace_refs_for_session(&mut self, id: &str) {
        self.model_workspace_links.retain(|_, link| link.local_session_id != id && link.dsh_session_id != id);
        self.model_spaces.retain(|_, space| {
            !(space.local_session.as_ref().is_some_and(|s| s.id == id)
                || space.dsh_active_session.as_deref() == Some(id))
        });
    }

    fn reset_local_session_after_delete(&mut self) {
        let backend_key = if self.local_session.backend.trim().is_empty() {
            self.backend.key()
        } else {
            self.local_session.backend.clone()
        };
        let model = if self.local_session.model.trim().is_empty() {
            self.effective_local_model()
        } else {
            self.local_session.model.clone()
        };
        let project = self.local_session.project_path.clone();
        self.local_session = Session::new(backend_key, model);
        self.local_session.project_path = project;
        self.scroll = 0;
        self.think_scroll = 0;
        self.reset_thinking_view();
    }

    fn clear_dsh_active_after_delete(&mut self) {
        self.dsh_active_session = None;
        self.dsh_title = None;
        self.dsh_messages.clear();
        self.dsh_run_state = DshRunState::default();
        self.dsh_polling = false;
        self.dsh_loading_session = false;
        self.active_request_submitted_at = None;
        self.pending_cancel_timing = None;
        self.clear_pending_approvals();
        self.scroll = 0;
        self.think_scroll = 0;
        self.reset_thinking_view();
    }

    fn remember_deleted_remote(&mut self, id: &str, report: &mut DeleteReport) {
        if id.trim().is_empty() {
            return;
        }
        if self.deleted_remote_sessions.insert(id.to_string()) {
            report.tombstones += 1;
        }
        self.dsh_sessions.retain(|s| s.id != id);
        self.persist_deleted_remote_sessions();
    }

    fn persist_deleted_remote_sessions(&self) {
        let mut ids: Vec<String> = self.deleted_remote_sessions.iter().cloned().collect();
        ids.sort();
        let path = self.paths.data_dir.join("deleted_remote_sessions.json");
        if let Ok(text) = serde_json::to_string_pretty(&ids) {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = write_private_atomic(&path, text.as_bytes(), 0o600);
        }
    }

    fn delete_conversation_local(
        &mut self,
        id: &str,
        backend: &BackendKind,
        project_path: &str,
        remote_only: bool,
        report: &mut DeleteReport,
    ) {
        if let Err(err) = self.store.delete(id) {
            report.errors.push(format!("删除会话文件失败：{err}"));
        } else {
            report.sessions += 1;
        }
        if let Some(dir) = super::conversation::conversation_detail_path(&self.paths, id, project_path) {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => report.detail_dirs += 1,
                Err(err) => report.push_error("删除对话明细目录失败", err),
            }
        }
        self.remove_workspace_refs_for_session(id);
        if self.local_session.id == id {
            self.reset_local_session_after_delete();
        }
        if self.dsh_active_session.as_deref() == Some(id) {
            self.clear_dsh_active_after_delete();
        }
        if matches!(backend, BackendKind::Dsh) || remote_only || self.dsh_sessions.iter().any(|s| s.id == id)
        {
            self.remember_deleted_remote(id, report);
        }
    }

    fn delete_project_local(&mut self, raw_path: &str, report: &mut DeleteReport) {
        let Some(root) = resolve_project_path(raw_path) else {
            report.errors.push(format!("无法解析项目路径：{raw_path}"));
            return;
        };
        if root.as_os_str().is_empty() {
            report.errors.push("项目路径为空".to_string());
            return;
        }
        let root_str = root.to_string_lossy().to_string();
        let sessions = self.store.list_sessions();
        let mut deleted_ids: HashSet<String> = HashSet::new();
        let mut local_reset = false;
        let mut dsh_active_cleared = false;
        for session in sessions.iter().filter(|s| same_project_path(&s.project_path, &root_str)) {
            let id = session.id.clone();
            if let Err(err) = self.store.delete(&id) {
                report.errors.push(format!("删除会话 {} 失败：{err}", session.title));
            } else {
                report.sessions += 1;
            }
            if let Some(dir) = super::conversation::conversation_detail_path(&self.paths, &id, "") {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => report.detail_dirs += 1,
                    Err(err) => report.push_error("删除对话明细目录失败", err),
                }
            }
            self.remove_workspace_refs_for_session(&id);
            if self.local_session.id == id && !local_reset {
                self.reset_local_session_after_delete();
                local_reset = true;
            }
            if self.dsh_active_session.as_deref() == Some(id.as_str()) && !dsh_active_cleared {
                self.clear_dsh_active_after_delete();
                dsh_active_cleared = true;
            }
            if session.backend == "dsh" {
                self.remember_deleted_remote(&id, report);
            }
            deleted_ids.insert(id);
        }
        // 隐藏/记录属于该项目的远端 DSH 会话（即使本地没有缓存）。
        let remote_ids: Vec<String> = self
            .dsh_sessions
            .iter()
            .filter(|s| {
                deleted_ids.contains(&s.id)
                    || s.cwd.as_deref().is_some_and(|cwd| same_project_path(cwd, &root_str))
            })
            .map(|s| s.id.clone())
            .collect();
        for id in remote_ids {
            self.remember_deleted_remote(&id, report);
        }
        // 删除项目内所有 RMAT 本地历史/会话/对话明细/导出文件（不删除项目源码或其他文件）。
        let rmat_dir = root.join(".rmat");
        if rmat_dir.exists() {
            match std::fs::remove_dir_all(&rmat_dir) {
                Ok(()) => {}
                Err(err) => report.push_error("删除项目 .rmat 目录失败", err),
            }
        }
        // 清除仍登记的项目与全局对话目录缓存。
        self.store.unregister_project(&root_str);
        if let Some(filter) = self.history_project_filter.clone()
            && same_project_path(&filter, &root_str)
        {
            self.history_project_filter = None;
        }
        if same_project_path(&self.local_session.project_path, &root_str) {
            self.local_session.project_path.clear();
        }
        if same_project_path(&self.dsh_project_path, &root_str)
            || self.dsh_active_session.as_deref().is_some_and(|id| deleted_ids.contains(id))
        {
            if !dsh_active_cleared {
                self.clear_dsh_active_after_delete();
            }
            self.dsh_project_path.clear();
        }
        self.model_workspace_links.retain(|_, link| {
            !(same_project_path(&link.local_project_path, &root_str)
                || same_project_path(&link.dsh_project_path, &root_str)
                || deleted_ids.contains(&link.local_session_id)
                || deleted_ids.contains(&link.dsh_session_id))
        });
        self.model_spaces.retain(|_, space| {
            let local_deleted = space.local_session.as_ref().is_some_and(|s| {
                deleted_ids.contains(&s.id) || same_project_path(&s.project_path, &root_str)
            });
            let dsh_deleted = space.dsh_active_session.as_deref().is_some_and(|id| deleted_ids.contains(id))
                || same_project_path(&space.dsh_project_path, &root_str);
            !(local_deleted || dsh_deleted)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn test_app(root: &std::path::Path) -> App {
        let paths = Paths::for_test(root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(paths, Config::default(), tx)
    }

    #[test]
    fn f3_x_deletes_selected_conversation_local_files_after_confirm() {
        let root = std::env::temp_dir().join(format!("rmat-del-conv-{}", uuid::Uuid::new_v4()));
        let mut app = test_app(&root);
        let proj = root.join("proj");
        std::fs::create_dir_all(proj.join(".rmat/sessions")).unwrap();
        app.set_current_project_path(&proj.to_string_lossy());
        let active_model = app.active_model_id_for_history();
        let mut session = Session::new("strata", active_model);
        session.project_path = proj.to_string_lossy().to_string();
        session.messages.push(Message::user("hello"));
        app.store.save(&session).unwrap();
        let cdir = super::super::conversation::conversation_detail_path(
            &app.paths,
            &session.id,
            &session.project_path,
        )
        .unwrap();
        std::fs::create_dir_all(&cdir).unwrap();
        std::fs::write(cdir.join("conversation.md"), "detail").unwrap();
        let export = proj.join(".rmat/exports/other.txt");
        std::fs::create_dir_all(export.parent().unwrap()).unwrap();
        std::fs::write(&export, "keep").unwrap();
        app.refresh_local_sessions();
        app.rebuild_history_entries();
        let idx = app.history_entries.iter().position(|e| e.key == session.id).unwrap();
        app.history_selected = idx;
        app.request_delete_selected_history();
        assert_eq!(app.overlay, Some(OverlayKind::HistoryDelete));
        // Esc cancels without deleting
        app.handle_history_delete_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        assert!(app.store.list_sessions().iter().any(|s| s.id == session.id));
        // Enter confirms
        app.request_delete_selected_history();
        app.handle_history_delete_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.store.list_sessions().iter().any(|s| s.id == session.id));
        assert!(!cdir.exists());
        assert!(export.exists(), "conversation delete should not remove unrelated exports");
        assert!(!app.history_entries.iter().any(|e| e.key == session.id));
        assert_eq!(app.overlay, Some(OverlayKind::Sessions));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_x_deletes_project_rmat_and_keeps_source() {
        let root = std::env::temp_dir().join(format!("rmat-del-proj-{}", uuid::Uuid::new_v4()));
        let mut app = test_app(&root);
        let proj = root.join("proj2");
        std::fs::create_dir_all(&proj).unwrap();
        let source = proj.join("src.txt");
        std::fs::write(&source, "source").unwrap();
        let proj_str = proj.to_string_lossy().to_string();
        app.store.ensure_project(&proj_str).unwrap();
        let active_model = app.active_model_id_for_history();
        let mut session = Session::new("strata", active_model);
        session.project_path = proj_str.clone();
        session.messages.push(Message::user("hello"));
        app.store.save(&session).unwrap();
        let cdir =
            super::super::conversation::conversation_detail_path(&app.paths, &session.id, &proj_str).unwrap();
        std::fs::create_dir_all(&cdir).unwrap();
        std::fs::write(cdir.join("conversation.md"), "detail").unwrap();
        std::fs::create_dir_all(proj.join(".rmat/exports")).unwrap();
        std::fs::write(proj.join(".rmat/exports/a.md"), "export").unwrap();
        app.refresh_local_sessions();
        app.open_project_overlay();
        let idx = app.project_entries.iter().position(|e| e.path == proj_str).unwrap();
        app.projects_selected = idx;
        app.request_delete_project_selected();
        assert_eq!(app.overlay, Some(OverlayKind::HistoryDelete));
        app.handle_history_delete_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!proj.join(".rmat").exists());
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "source");
        assert!(!app.store.list_sessions().iter().any(|s| s.id == session.id));
        let registry = app.paths.data_dir.join("projects.json");
        if registry.exists() {
            let text = std::fs::read_to_string(&registry).unwrap();
            assert!(!text.contains(&proj_str), "{text}");
        }
        assert_eq!(app.overlay, Some(OverlayKind::Projects));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
