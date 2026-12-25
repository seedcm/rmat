//! 历史会话持久化（本地 Strata、自定义模型提供方，以及在线 DSH 的本地缓存）与输入历史。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::{now_millis, real_project_path, resolve_project_path, write_private_atomic};
use crate::model::{Message, Role, title_for_messages};
use crate::util::collapse_ws;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    #[serde(default = "default_title")]
    pub title: String,
    /// 所属后端键：`strata`、`dsh` 或 `provider:<id>`。旧数据缺省视为 `strata`。
    #[serde(default = "default_backend")]
    pub backend: String,
    /// 在线 DSH 会话的远端 ID（本地缓存时使用）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_id: Option<String>,
    #[serde(default)]
    pub model: String,
    /// 会话所属项目地址（本地路径；DSH 会话创建时作为远端 cwd，也支持本地项目分组）。
    #[serde(default)]
    pub project_path: String,
    /// 模型产物目录 PRJ（新会话保存位置设置；模型工具/DSH cwd 写入此目录）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prj_dir: String,
    /// 聊天记录归档目录 UD（完整对话/执行/思考/工具记录）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ud_dir: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub messages: Vec<Message>,
}

fn default_title() -> String {
    "新会话".to_string()
}

fn default_backend() -> String {
    "strata".to_string()
}

impl Session {
    pub fn new(backend: impl Into<String>, model: impl Into<String>) -> Self {
        let now = now_millis();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: "新会话".to_string(),
            backend: backend.into(),
            remote_id: None,
            model: model.into(),
            project_path: String::new(),
            prj_dir: String::new(),
            ud_dir: String::new(),
            created_at: now,
            updated_at: now,
            messages: Vec::new(),
        }
    }

    /// 为在线 DSH 会话创建/更新本地缓存记录（以远端 session id 作为本地 id）。
    pub fn dsh_cache(
        session_id: &str,
        title: &str,
        model: &str,
        project_path: &str,
        messages: Vec<Message>,
        existing: Option<&Session>,
    ) -> Self {
        let now = now_millis();
        let created_at = existing.map(|s| s.created_at).unwrap_or(now);
        Self {
            id: session_id.to_string(),
            title: if title.trim().is_empty() { "未命名会话".to_string() } else { title.to_string() },
            backend: "dsh".to_string(),
            remote_id: Some(session_id.to_string()),
            model: model.to_string(),
            project_path: if project_path.trim().is_empty() {
                existing.map(|s| s.project_path.clone()).unwrap_or_default()
            } else {
                project_path.trim().to_string()
            },
            created_at,
            prj_dir: existing.map(|s| s.prj_dir.clone()).unwrap_or_default(),
            ud_dir: existing.map(|s| s.ud_dir.clone()).unwrap_or_default(),
            updated_at: now,
            messages,
        }
    }

    pub fn has_conversation(&self) -> bool {
        self.messages
            .iter()
            .any(|m| matches!(m.role, Role::User | Role::Assistant) && !m.content.trim().is_empty())
            || self.messages.iter().any(|m| m.role == Role::Assistant && m.has_visible_content())
    }

    /// 在第一次用户发言后按内容更新标题。
    pub fn refresh_title(&mut self) {
        if self.title == "新会话" || self.title.is_empty() {
            let candidate = title_for_messages(&self.messages);
            if candidate != "新会话" {
                self.title = candidate;
            }
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = now_millis();
    }

    pub fn preview(&self) -> String {
        for m in self.messages.iter().rev() {
            if m.role == Role::User && !m.content.trim().is_empty() {
                return collapse_ws(&m.content);
            }
        }
        String::new()
    }
}

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub backend: String,
    pub model: String,
    pub project_path: String,
    pub updated_at: i64,
    pub message_count: usize,
    pub preview: String,
}

/// 旧版本使用 <项目>/.mt 保存会话/明细/导出；首次访问时迁移到 <项目>/.rmat。
pub fn migrate_legacy_project_dir(root: &Path) {
    let new_dir = root.join(".rmat");
    let old_dir = root.join(".mt");
    if !new_dir.exists() && old_dir.exists() {
        let _ = fs::rename(&old_dir, &new_dir);
    }
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    /// 全局会话目录：未设置项目地址的会话保存在这里。
    dir: PathBuf,
    /// 已登记的项目根目录列表（实际会话保存在 <project>/.rmat/sessions）。
    registry_file: PathBuf,
}

impl SessionStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let registry_file = dir
            .parent()
            .map(|parent| parent.join("projects.json"))
            .unwrap_or_else(|| dir.join("projects.json"));
        Self { dir, registry_file }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 80
            && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }

    fn path_in(dir: &Path, id: &str) -> Option<PathBuf> {
        Self::valid_id(id).then(|| dir.join(format!("{id}.json")))
    }

    fn known_projects(&self) -> Vec<PathBuf> {
        let Ok(text) = fs::read_to_string(&self.registry_file) else { return Vec::new() };
        let Ok(raw) = serde_json::from_str::<Vec<String>>(&text) else { return Vec::new() };
        let mut out: Vec<PathBuf> = Vec::new();
        for item in raw {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let path = PathBuf::from(trimmed);
            if !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }

    fn remember_project(&self, root: &Path) {
        if root.as_os_str().is_empty() {
            return;
        }
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let mut projects = self.known_projects();
        if projects.iter().any(|p| p == &root) {
            return;
        }
        projects.push(root);
        let list: Vec<String> = projects.iter().map(|p| p.to_string_lossy().to_string()).collect();
        if let Ok(text) = serde_json::to_string_pretty(&list) {
            let _ = write_private_atomic(&self.registry_file, text.as_bytes(), 0o600);
        }
    }

    /// 登记项目地址（供后续按项目检索会话；不创建目录）。
    pub fn register_project(&self, project_path: &str) {
        if let Ok(real) = real_project_path(project_path, false)
            && !real.is_empty()
        {
            self.remember_project(Path::new(&real));
        }
    }

    /// 取消项目登记（删除项目本地历史后不再纳入项目列表/候选扫描）。
    pub fn unregister_project(&self, project_path: &str) {
        let Some(real) = resolve_project_path(project_path) else { return };
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let target = canon(&real);
        let projects: Vec<PathBuf> =
            self.known_projects().into_iter().filter(|p| canon(p) != target).collect();
        let list: Vec<String> = projects.iter().map(|p| p.to_string_lossy().to_string()).collect();
        if let Ok(text) = serde_json::to_string_pretty(&list) {
            let _ = write_private_atomic(&self.registry_file, text.as_bytes(), 0o600);
        }
    }

    /// 严格按用户设置的项目地址创建项目目录及其 .rmat/sessions。
    pub fn ensure_project(&self, project_path: &str) -> Result<()> {
        let real = real_project_path(project_path, true).map_err(|e| anyhow::anyhow!(e))?;
        if real.is_empty() {
            return Ok(());
        }
        let root = PathBuf::from(&real);
        migrate_legacy_project_dir(&root);
        let dir = Self::project_sessions_dir(&root);
        fs::create_dir_all(&dir)
            .with_context(|| format!("创建项目目录失败：{}（请检查项目地址是否可写）", dir.display()))?;
        // 为项目创建保存每个对话详细内容的文件夹。
        let _ = fs::create_dir_all(root.join(".rmat").join("conversations"));
        self.remember_project(&root);
        Ok(())
    }

    fn project_sessions_dir(root: &Path) -> PathBuf {
        root.join(".rmat").join("sessions")
    }

    fn target_dir(&self, session: &Session) -> PathBuf {
        resolve_project_path(&session.project_path)
            .map(|root| {
                let root = fs::canonicalize(&root).unwrap_or(root);
                migrate_legacy_project_dir(&root);
                Self::project_sessions_dir(&root)
            })
            .unwrap_or_else(|| self.dir.clone())
    }

    fn candidate_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.dir.clone()];
        for root in self.known_projects() {
            let dir = Self::project_sessions_dir(&root);
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs
    }

    fn read_session_file(path: &Path, id: &str) -> Result<Option<Session>> {
        match fs::read_to_string(path) {
            Ok(text) => {
                let mut session: Session = serde_json::from_str(&text)
                    .with_context(|| format!("解析会话失败：{}", path.display()))?;
                if session.id.is_empty() {
                    session.id = id.to_string();
                }
                if !session.project_path.trim().is_empty()
                    && let Ok(real) = real_project_path(&session.project_path, false)
                {
                    session.project_path = real;
                }
                Ok(Some(session))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("读取会话失败：{}", path.display())),
        }
    }

    pub fn load(&self, id: &str) -> Result<Option<Session>> {
        if !Self::valid_id(id) {
            return Ok(None);
        }
        let mut best: Option<Session> = None;
        for dir in self.candidate_dirs() {
            let Some(path) = Self::path_in(&dir, id) else { continue };
            if let Some(session) = Self::read_session_file(&path, id)? {
                let take = best.as_ref().is_none_or(|b| session.updated_at >= b.updated_at);
                if take {
                    best = Some(session);
                }
            }
        }
        Ok(best)
    }

    /// 从指定项目目录读取会话（用于状态文件中的项目地址提示）。
    pub fn load_from_project(&self, id: &str, project_path: &str) -> Result<Option<Session>> {
        let Some(root) = resolve_project_path(project_path) else { return Ok(None) };
        migrate_legacy_project_dir(&root);
        let dir = Self::project_sessions_dir(&root);
        let Some(path) = Self::path_in(&dir, id) else { return Ok(None) };
        let mut session = Self::read_session_file(&path, id)?;
        if let Some(session) = session.as_mut() {
            if session.project_path.trim().is_empty() {
                session.project_path = root.to_string_lossy().to_string();
            }
            self.remember_project(&root);
        }
        Ok(session)
    }

    /// 保存会话：设置了项目地址的会话严格保存到 <项目>/.rmat/sessions；否则保存到全局目录。
    pub fn save(&self, session: &Session) -> Result<()> {
        let target_dir = self.target_dir(session);
        let Some(path) = Self::path_in(&target_dir, &session.id) else {
            anyhow::bail!("非法会话 ID：{}", session.id);
        };
        fs::create_dir_all(&target_dir).with_context(|| {
            format!("创建项目会话目录失败：{}（请检查项目地址是否可写）", target_dir.display())
        })?;
        let text = serde_json::to_string_pretty(session)?;
        write_private_atomic(&path, text.as_bytes(), 0o600)?;
        if let Some(root) = resolve_project_path(&session.project_path) {
            self.remember_project(&root);
        }
        // 项目变更时清理旧位置副本，确保会话只保存在当前项目地址下。
        for dir in self.candidate_dirs() {
            if dir == target_dir {
                continue;
            }
            if let Some(old_path) = Self::path_in(&dir, &session.id) {
                let _ = fs::remove_file(old_path);
            }
        }
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        if !Self::valid_id(id) {
            return Ok(());
        }
        for dir in self.candidate_dirs() {
            if let Some(path) = Self::path_in(&dir, id) {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err.into()),
                }
            }
        }
        Ok(())
    }

    /// 读出所有包含对话的会话（全局 + 所有已登记项目目录），按更新时间倒序。
    pub fn list_sessions(&self) -> Vec<Session> {
        let mut by_id: HashMap<String, Session> = HashMap::new();
        for dir in self.candidate_dirs() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            let project_root = if dir.file_name().and_then(|s| s.to_str()) == Some("sessions")
                && dir.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()) == Some(".rmat")
            {
                dir.parent().and_then(Path::parent).map(Path::to_path_buf)
            } else {
                None
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else { continue };
                let Ok(mut session) = serde_json::from_str::<Session>(&text) else { continue };
                if session.id.is_empty() {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        session.id = stem.to_string();
                    } else {
                        continue;
                    }
                }
                if session.project_path.trim().is_empty()
                    && let Some(root) = &project_root
                {
                    session.project_path = root.to_string_lossy().to_string();
                }
                if !session.has_conversation() {
                    continue;
                }
                match by_id.get(&session.id) {
                    Some(existing) if existing.updated_at >= session.updated_at => {}
                    _ => {
                        by_id.insert(session.id.clone(), session);
                    }
                }
            }
        }
        let mut out: Vec<Session> = by_id.into_values().collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        out
    }

    pub fn list(&self) -> Vec<SessionMeta> {
        self.list_sessions()
            .into_iter()
            .map(|session| {
                let preview = session.preview();
                let message_count = session.messages.len();
                SessionMeta {
                    id: session.id,
                    title: session.title,
                    backend: session.backend,
                    model: session.model,
                    project_path: session.project_path,
                    updated_at: session.updated_at,
                    message_count,
                    preview,
                }
            })
            .collect()
    }

    pub fn most_recent(&self) -> Option<Session> {
        self.list().into_iter().find_map(|meta| self.load(&meta.id).ok().flatten())
    }

    pub fn most_recent_for_backend(&self, backend_key: &str) -> Option<Session> {
        self.list_sessions().into_iter().find(|s| s.backend == backend_key)
    }

    pub fn list_for_backend(&self, backend_key: &str) -> Vec<Session> {
        self.list_sessions().into_iter().filter(|s| s.backend == backend_key).collect()
    }
}

pub fn load_history(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    serde_json::from_str::<Vec<String>>(&text).unwrap_or_default()
}

pub fn save_history(path: &Path, history: &[String]) -> Result<()> {
    let text = serde_json::to_string_pretty(history)?;
    write_private_atomic(path, text.as_bytes(), 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_store_roundtrip_and_title() {
        let root = std::env::temp_dir().join(format!("rmat-session-test-{}", uuid::Uuid::new_v4()));
        let store = SessionStore::new(root.join("sessions"));
        let mut s = Session::new("strata", "qwen4");
        let project = root.join("demo-project");
        s.project_path = project.to_string_lossy().to_string();
        assert!(!s.has_conversation());
        s.messages.push(Message::user("帮我看看 Rust 项目里的测试情况如何"));
        s.messages.push(Message::assistant("好的"));
        s.refresh_title();
        assert_eq!(s.title, "帮我看看 Rust 项目里的测试情况如何");
        s.touch();
        store.save(&s).unwrap();
        let project_file = project.join(".rmat").join("sessions").join(format!("{}.json", s.id));
        assert!(project_file.exists(), "项目会话应保存在项目目录 .rmat/sessions 下");
        assert!(!root.join("sessions").join(format!("{}.json", s.id)).exists());
        let loaded = store.load(&s.id).unwrap().unwrap();
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(loaded.project_path, s.project_path);
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, s.id);
        assert_eq!(list[0].project_path, s.project_path);
        // 修改项目地址后保存：会话迁移到新项目目录，旧项目副本删除
        let project2 = root.join("demo-project-2");
        s.project_path = project2.to_string_lossy().to_string();
        store.save(&s).unwrap();
        assert!(!project_file.exists());
        assert!(project2.join(".rmat").join("sessions").join(format!("{}.json", s.id)).exists());
        let moved = store.load_from_project(&s.id, &s.project_path).unwrap().unwrap();
        assert_eq!(moved.project_path, s.project_path);
        let cached = Session::dsh_cache(
            "remote-1",
            "远程会话",
            "demo/m",
            "/remote/project",
            vec![Message::user("hi")],
            None,
        );
        assert_eq!(cached.project_path, "/remote/project");
        let updated = Session::dsh_cache(
            "remote-1",
            "远程会话",
            "demo/m",
            "",
            vec![Message::user("hi")],
            Some(&cached),
        );
        assert_eq!(updated.project_path, "/remote/project");
        assert!(store.load("../../etc/passwd").unwrap().is_none());
        store.delete(&s.id).unwrap();
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn history_preserves_all_submitted_commands() {
        let root = std::env::temp_dir().join(format!("rmat-history-test-{}", uuid::Uuid::new_v4()));
        let file = root.join("history.json");
        let items: Vec<String> = (0..250).map(|i| format!("prompt {i}")).collect();
        save_history(&file, &items).unwrap();
        let loaded = load_history(&file);
        assert_eq!(loaded.len(), 250);
        assert_eq!(loaded.first().unwrap(), "prompt 0");
        assert_eq!(loaded.last().unwrap(), "prompt 249");
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn migrates_legacy_mt_project_directory() {
        let root = std::env::temp_dir().join(format!("rmat-migrate-test-{}", uuid::Uuid::new_v4()));
        let project = root.join("proj");
        std::fs::create_dir_all(project.join(".mt").join("sessions")).unwrap();
        std::fs::write(project.join(".mt").join("sessions").join("a.json"), "{}").unwrap();
        migrate_legacy_project_dir(&project);
        assert!(!project.join(".mt").exists());
        assert!(project.join(".rmat").join("sessions").join("a.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
