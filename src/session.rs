//! 历史会话持久化（本地 Strata、自定义模型提供方，以及在线 DSH 的本地缓存）与输入历史。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::{now_millis, write_private_atomic};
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

#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
}

impl SessionStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 80
            && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }

    fn path_for(&self, id: &str) -> Option<PathBuf> {
        Self::valid_id(id).then(|| self.dir.join(format!("{id}.json")))
    }

    pub fn load(&self, id: &str) -> Result<Option<Session>> {
        let Some(path) = self.path_for(id) else { return Ok(None) };
        match fs::read_to_string(&path) {
            Ok(text) => {
                let mut session: Session = serde_json::from_str(&text)
                    .with_context(|| format!("解析会话失败：{}", path.display()))?;
                if session.id.is_empty() {
                    session.id = id.to_string();
                }
                Ok(Some(session))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("读取会话失败：{}", path.display())),
        }
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let Some(path) = self.path_for(&session.id) else {
            anyhow::bail!("非法会话 ID：{}", session.id);
        };
        let text = serde_json::to_string_pretty(session)?;
        write_private_atomic(&path, text.as_bytes(), 0o600)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        if let Some(path) = self.path_for(id) {
            match fs::remove_file(path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    /// 读出所有包含对话的会话（完整消息），按更新时间倒序。
    pub fn list_sessions(&self) -> Vec<Session> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(&self.dir) else { return out };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let Ok(session) = serde_json::from_str::<Session>(&text) else { continue };
            if !session.has_conversation() {
                continue;
            }
            out.push(session);
        }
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
    let Ok(mut items) = serde_json::from_str::<Vec<String>>(&text) else { return Vec::new() };
    if items.len() > 200 {
        let start = items.len() - 200;
        items.drain(0..start);
    }
    items
}

pub fn save_history(path: &Path, history: &[String]) -> Result<()> {
    let mut items: Vec<String> = history.to_vec();
    if items.len() > 200 {
        let start = items.len() - 200;
        items.drain(0..start);
    }
    let text = serde_json::to_string_pretty(&items)?;
    write_private_atomic(path, text.as_bytes(), 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_store_roundtrip_and_title() {
        let root = std::env::temp_dir().join(format!("mt-session-test-{}", uuid::Uuid::new_v4()));
        let store = SessionStore::new(root.join("sessions"));
        let mut s = Session::new("strata", "qwen4");
        s.project_path = "/tmp/demo-project".to_string();
        assert!(!s.has_conversation());
        s.messages.push(Message::user("帮我看看 Rust 项目里的测试情况如何"));
        s.messages.push(Message::assistant("好的"));
        s.refresh_title();
        assert_eq!(s.title, "帮我看看 Rust 项目里的测试情况如何");
        s.touch();
        store.save(&s).unwrap();
        let loaded = store.load(&s.id).unwrap().unwrap();
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(loaded.project_path, "/tmp/demo-project");
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, s.id);
        assert_eq!(list[0].project_path, "/tmp/demo-project");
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
    fn history_is_capped_at_200() {
        let root = std::env::temp_dir().join(format!("mt-history-test-{}", uuid::Uuid::new_v4()));
        let file = root.join("history.json");
        let items: Vec<String> = (0..250).map(|i| format!("prompt {i}")).collect();
        save_history(&file, &items).unwrap();
        let loaded = load_history(&file);
        assert_eq!(loaded.len(), 200);
        assert_eq!(loaded.first().unwrap(), "prompt 50");
        assert_eq!(loaded.last().unwrap(), "prompt 249");
        let _ = fs::remove_dir_all(&root);
    }
}
