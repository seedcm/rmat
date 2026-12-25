//! 启动自动恢复与退出状态持久化。

use super::project::normalize_project_path;
use super::*;

pub(crate) struct RestorePlan {
    pub backend: BackendKind,
    pub pending_initial_provider: Option<String>,
    pub local_session: Session,
    pub selected_local_model: Option<String>,
    pub local_model_override: bool,
    pub dsh_active_session: Option<String>,
    pub dsh_title: Option<String>,
    pub dsh_messages: Vec<Message>,
    pub dsh_project_path: String,
    pub dsh_prj_dir: String,
    pub dsh_ud_dir: String,
}

fn initial_dsh_project(config: &Config) -> String {
    if !config.permissions.workspace.trim().is_empty() {
        config.permissions.workspace.trim().to_string()
    } else {
        config.dsh.default_cwd.trim().to_string()
    }
}

pub(crate) fn build_restore_plan(paths: &Paths, config: &Config, store: &SessionStore) -> RestorePlan {
    let ws = load_workspace_state(&paths.workspace_file());
    if let Some(w) = &ws {
        store.register_project(&w.local_project_path);
        store.register_project(&w.dsh_project_path);
    }

    let saved_backend = ws.as_ref().and_then(|w| BackendKind::parse(&w.backend)).and_then(|b| match &b {
        BackendKind::Provider(id) if !config.providers.iter().any(|p| p.id == *id && p.enabled) => None,
        _ => Some(b),
    });

    let (backend, pending_initial_provider) = match &saved_backend {
        Some(BackendKind::Provider(id)) => (BackendKind::Strata, Some(id.clone())),
        Some(BackendKind::Dsh) => (BackendKind::Dsh, None),
        Some(BackendKind::Strata) => (BackendKind::Strata, None),
        None => {
            let pending = config.general.default_backend.provider_id().map(ToString::to_string);
            let backend =
                if pending.is_some() { BackendKind::Strata } else { config.general.default_backend.clone() };
            (backend, pending)
        }
    };

    let expected_local_key = match &saved_backend {
        Some(BackendKind::Strata) => Some("strata".to_string()),
        Some(BackendKind::Provider(id)) => Some(format!("provider:{id}")),
        _ => None,
    };
    let ws_local_id =
        ws.as_ref().map(|w| w.local_session_id.trim()).filter(|s| !s.is_empty()).map(ToString::to_string);
    let ws_local_project = ws
        .as_ref()
        .map(|w| w.local_project_path.trim())
        .filter(|s| !s.is_empty())
        .map(|s| real_project_path(s, false).unwrap_or_else(|_| normalize_project_path(s)));

    let mut local_session: Option<Session> = None;
    if let Some(id) = &ws_local_id {
        let loaded = store.load(id).ok().flatten().or_else(|| {
            ws_local_project.as_deref().and_then(|p| store.load_from_project(id, p).ok().flatten())
        });
        if let Some(session) = loaded {
            let matches = match &expected_local_key {
                Some(key) => session.backend == *key,
                None => true,
            };
            if matches {
                local_session = Some(session);
            }
        }
    }
    if local_session.is_none() {
        let fallback_key = expected_local_key.clone().unwrap_or_else(|| "strata".to_string());
        let fallback = if let Some(key) = &expected_local_key {
            store.most_recent_for_backend(key)
        } else {
            store.most_recent_for_backend("strata")
        };
        local_session = Some(fallback.unwrap_or_else(|| Session::new(fallback_key, "")));
    }
    let mut local_session = local_session.unwrap_or_else(|| Session::new("strata", ""));
    if local_session.project_path.trim().is_empty()
        && let Some(project) = &ws_local_project
    {
        local_session.project_path = project.clone();
    }
    if !local_session.project_path.trim().is_empty() {
        match real_project_path(&local_session.project_path, true) {
            Ok(real) => local_session.project_path = real,
            Err(_) => local_session.project_path = normalize_project_path(&local_session.project_path),
        }
    }
    if let Some(w) = &ws {
        if local_session.prj_dir.trim().is_empty() && !w.local_prj_dir.trim().is_empty() {
            local_session.prj_dir = w.local_prj_dir.clone();
        }
        if local_session.ud_dir.trim().is_empty() && !w.local_ud_dir.trim().is_empty() {
            local_session.ud_dir = w.local_ud_dir.clone();
        }
    }
    let restored_from_store = local_session.has_conversation();

    let mut selected_local_model = None;
    let mut local_model_override = false;
    if !config.strata.model.trim().is_empty() {
        selected_local_model = Some(config.strata.model.trim().to_string());
        local_model_override = true;
    } else if restored_from_store
        && local_session.backend == "strata"
        && !local_session.model.trim().is_empty()
    {
        selected_local_model = Some(local_session.model.trim().to_string());
        local_model_override = true;
    }
    if local_session.messages.is_empty() && local_session.model.trim().is_empty() {
        local_session.model = selected_local_model.clone().unwrap_or_default();
    }

    let mut dsh_active_session =
        ws.as_ref().map(|w| w.dsh_session_id.trim()).filter(|s| !s.is_empty()).map(ToString::to_string);
    let mut dsh_project_path = ws
        .as_ref()
        .map(|w| w.dsh_project_path.trim())
        .filter(|s| !s.is_empty())
        .map(|s| real_project_path(s, false).unwrap_or_else(|_| normalize_project_path(s)))
        .unwrap_or_else(|| normalize_project_path(&initial_dsh_project(config)));
    if !dsh_project_path.is_empty() {
        match real_project_path(&dsh_project_path, true) {
            Ok(real) => dsh_project_path = real,
            Err(_) => dsh_project_path = normalize_project_path(&dsh_project_path),
        }
    }
    let mut dsh_title =
        ws.as_ref().map(|w| w.dsh_title.trim()).filter(|s| !s.is_empty()).map(ToString::to_string);
    let mut dsh_messages: Vec<Message> = Vec::new();
    let mut dsh_prj_dir = ws.as_ref().map(|w| w.dsh_prj_dir.trim().to_string()).unwrap_or_default();
    let mut dsh_ud_dir = ws.as_ref().map(|w| w.dsh_ud_dir.trim().to_string()).unwrap_or_default();
    if let Some(id) = &dsh_active_session {
        let cached = store
            .load(id)
            .ok()
            .flatten()
            .or_else(|| store.load_from_project(id, &dsh_project_path).ok().flatten());
        if let Some(cached) = cached {
            if !cached.prj_dir.trim().is_empty() {
                dsh_prj_dir = cached.prj_dir.clone();
            }
            if !cached.ud_dir.trim().is_empty() {
                dsh_ud_dir = cached.ud_dir.clone();
            }
            if !cached.messages.is_empty() {
                dsh_messages = cached.messages;
            }
            if !cached.title.trim().is_empty() {
                dsh_title = Some(cached.title);
            }
            if !cached.project_path.trim().is_empty() {
                dsh_project_path = real_project_path(&cached.project_path, false)
                    .unwrap_or_else(|_| normalize_project_path(&cached.project_path));
            }
        }
    }
    if dsh_messages.is_empty() && dsh_active_session.is_some() {
        // 没有缓存且不是当前恢复后端时，交由后续连接/历史选择处理；仍保留 id 供连接后恢复。
        if !matches!(saved_backend, Some(BackendKind::Dsh)) {
            dsh_active_session = None;
            dsh_title = None;
        }
    }

    RestorePlan {
        backend,
        pending_initial_provider,
        local_session,
        selected_local_model,
        local_model_override,
        dsh_active_session,
        dsh_title,
        dsh_messages,
        dsh_project_path,
        dsh_prj_dir,
        dsh_ud_dir,
    }
}

impl App {
    pub fn workspace_state_snapshot(&self) -> WorkspaceState {
        let mut links = self.model_workspace_links.clone();
        for space in self.model_spaces.values() {
            let link = Self::workspace_link_from_space(space);
            links.insert(link.key.clone(), link);
        }
        let active = self.active_workspace_link();
        let active_key = active.key.clone();
        links.insert(active_key.clone(), active);
        let mut model_workspaces: Vec<ModelWorkspaceState> = links.into_values().collect();
        model_workspaces.sort_by(|a, b| a.key.cmp(&b.key));
        WorkspaceState {
            backend: self.backend.key(),
            local_session_id: if self.local_session.has_conversation()
                || !self.local_session.prj_dir.trim().is_empty()
            {
                self.local_session.id.clone()
            } else {
                String::new()
            },
            local_project_path: self.local_session.project_path.trim().to_string(),
            local_prj_dir: self.local_session.prj_dir.trim().to_string(),
            local_ud_dir: self.local_session.ud_dir.trim().to_string(),
            dsh_prj_dir: self.dsh_prj_dir.trim().to_string(),
            dsh_ud_dir: self.dsh_ud_dir.trim().to_string(),
            dsh_session_id: self.dsh_active_session.clone().unwrap_or_default(),
            dsh_project_path: self.dsh_project_path.trim().to_string(),
            dsh_title: self.dsh_title.clone().unwrap_or_default(),
            updated_at: now_millis(),
            active_model_key: active_key,
            model_workspaces,
        }
    }

    /// 保存当前后台/会话/项目状态，供下次启动自动恢复。
    pub(crate) fn save_workspace_state(&self) {
        let state = self.workspace_state_snapshot();
        let _ = save_workspace_state(&self.paths.workspace_file(), &state);
        // 每次保存会话/项目/状态时同步更新项目对话明细文件夹。
        let _ = self.write_conversation_detail();
    }
}
