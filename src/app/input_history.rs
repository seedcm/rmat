//! 输入历史记录与历史有效命令：按「模型工作区 + 会话」隔离存储（Alt+↑ / Alt+↓）。
//! 存储为 data_dir/input_history_scopes.json（{ "<model_key>::<session_id>": [..] }）。
//! 旧版全局 input_history.json 在新文件不存在时迁移到初始活动会话的 scope。

use std::collections::BTreeMap;

use super::*;
use crate::config::write_private_atomic;

impl App {
    pub(crate) fn input_history_store_path(&self) -> PathBuf {
        self.paths.data_dir.join("input_history_scopes.json")
    }

    /// 当前输入历史范围键：当前模型工作区键 + 当前会话 ID（DSH 新会话尚未创建时用 new）。
    pub(crate) fn input_history_scope_key(&self) -> String {
        let model = self.active_model_key();
        let session = match &self.backend {
            BackendKind::Dsh => self.dsh_active_session.clone().unwrap_or_else(|| "new".to_string()),
            _ => {
                if self.local_session.id.trim().is_empty() {
                    "new".to_string()
                } else {
                    self.local_session.id.clone()
                }
            }
        };
        format!("{model}::{session}")
    }

    fn read_input_history_scopes(&self) -> BTreeMap<String, Vec<String>> {
        std::fs::read_to_string(self.input_history_store_path())
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, Vec<String>>>(&text).ok())
            .unwrap_or_default()
    }

    fn write_input_history_store(&mut self) {
        let path = self.input_history_store_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = serde_json::to_string_pretty(&self.input_history_scopes).unwrap_or_default();
        let _ = write_private_atomic(&path, text.as_bytes(), 0o600);
        self.history_file_mtime = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok());
    }

    /// 启动时加载分范围输入历史；首次运行把旧版全局 input_history.json 迁移到当前会话范围。
    pub(crate) fn init_input_history_scope(&mut self) {
        let path = self.input_history_store_path();
        let existed = path.exists();
        let mut scopes = if existed { self.read_input_history_scopes() } else { BTreeMap::new() };
        let key = self.input_history_scope_key();
        if !existed {
            let legacy = load_history(&self.paths.history_file());
            if !legacy.is_empty() {
                scopes.insert(key.clone(), legacy);
            }
        }
        self.input_history_scopes = scopes;
        self.history_scope_key = key.clone();
        self.editor.history = self.input_history_scopes.get(&key).cloned().unwrap_or_default();
        self.editor.hist_pos = None;
        self.history_file_mtime = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok());
        if !existed && !self.input_history_scopes.is_empty() {
            self.write_input_history_store();
        }
    }

    /// 当前模型/会话切换时保存旧范围输入历史并载入新范围。
    pub(crate) fn sync_input_history_scope(&mut self) {
        let key = self.input_history_scope_key();
        if key == self.history_scope_key {
            return;
        }
        if self.history_scope_key.is_empty() {
            self.history_scope_key = key.clone();
            self.editor.history = self.input_history_scopes.get(&key).cloned().unwrap_or_default();
            self.editor.hist_pos = None;
            return;
        }
        self.input_history_scopes.insert(self.history_scope_key.clone(), self.editor.history.clone());
        let loaded = self.input_history_scopes.get(&key).cloned().unwrap_or_default();
        self.editor.history = loaded;
        self.editor.hist_pos = None;
        self.history_scope_key = key;
        self.write_input_history_store();
    }

    pub(crate) fn persist_current_input_history(&mut self) {
        if self.history_scope_key.is_empty() {
            self.history_scope_key = self.input_history_scope_key();
        }
        self.input_history_scopes.insert(self.history_scope_key.clone(), self.editor.history.clone());
        self.write_input_history_store();
    }

    /// DSH 新会话首次创建后，把占位范围「::new」中的输入历史迁移到真实 session id。
    pub(crate) fn migrate_input_history_scope(&mut self, old_key: &str, new_key: &str) {
        if old_key == new_key {
            return;
        }
        if self.history_scope_key == old_key {
            self.input_history_scopes.insert(old_key.to_string(), self.editor.history.clone());
        }
        let moved = self.input_history_scopes.remove(old_key).unwrap_or_default();
        if !moved.is_empty() {
            let entry = self.input_history_scopes.entry(new_key.to_string()).or_default();
            for item in moved {
                if entry.last() != Some(&item) {
                    entry.push(item);
                }
            }
        }
        if self.history_scope_key == old_key {
            self.editor.history = self.input_history_scopes.get(new_key).cloned().unwrap_or_default();
            self.editor.hist_pos = None;
            self.history_scope_key = new_key.to_string();
        }
        self.write_input_history_store();
    }

    /// 后台 tick 重读分范围输入历史文件（外部修改或新提交内容同步到当前会话）。
    pub(crate) fn refresh_input_history_from_disk(&mut self) {
        let path = self.input_history_store_path();
        let Ok(meta) = std::fs::metadata(&path) else {
            return;
        };
        let mtime = meta.modified().ok();
        if mtime.is_some() && mtime == self.history_file_mtime {
            return;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(scopes) = serde_json::from_str::<BTreeMap<String, Vec<String>>>(&text) else {
            return;
        };
        self.history_file_mtime = mtime;
        self.input_history_scopes = scopes;
        let key = if self.history_scope_key.is_empty() {
            self.input_history_scope_key()
        } else {
            self.history_scope_key.clone()
        };
        let loaded = self.input_history_scopes.get(&key).cloned().unwrap_or_default();
        if loaded != self.editor.history {
            self.editor.history = loaded;
            self.editor.hist_pos = None;
        }
    }
}
