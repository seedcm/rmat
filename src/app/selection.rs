//! 思考/工具窗格选择、详情弹层与可配置窗格聚焦快捷键。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;

fn shortcut_matches(key: &KeyEvent, spec: &str) -> bool {
    let parts: Vec<&str> = spec.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
    let Some(key_part) = parts.last().map(|s| s.to_ascii_lowercase()) else {
        return false;
    };
    let mut need_alt = false;
    let mut need_ctrl = false;
    let mut need_shift = false;
    for part in &parts[..parts.len() - 1] {
        match part.to_ascii_lowercase().as_str() {
            "alt" | "option" | "opt" => need_alt = true,
            "ctrl" | "control" => need_ctrl = true,
            "shift" => need_shift = true,
            _ => {}
        }
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    if ctrl != need_ctrl || alt != need_alt || shift != need_shift {
        return false;
    }
    match key.code {
        KeyCode::Char(c) => {
            if key_part == "space" {
                c == ' '
            } else if key_part.chars().count() == 1 {
                c.to_ascii_lowercase().to_string() == key_part
            } else {
                false
            }
        }
        KeyCode::Up => key_part == "up",
        KeyCode::Down => key_part == "down",
        KeyCode::Left => key_part == "left",
        KeyCode::Right => key_part == "right",
        KeyCode::Home => key_part == "home",
        KeyCode::End => key_part == "end",
        KeyCode::PageUp => key_part == "pageup" || key_part == "pgup",
        KeyCode::PageDown => key_part == "pagedown" || key_part == "pgdn",
        KeyCode::Enter => key_part == "enter",
        KeyCode::Esc => key_part == "esc",
        KeyCode::Tab => key_part == "tab",
        KeyCode::F(n) => key_part == format!("f{n}"),
        _ => false,
    }
}

impl App {
    pub(crate) fn thinking_item_ids(&self) -> Vec<String> {
        self.active_messages()
            .iter()
            .filter(|m| {
                m.role == Role::Assistant
                    && (m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty()) || m.pending)
            })
            .map(|m| m.id.clone())
            .collect()
    }

    pub(crate) fn tool_item_count(&self) -> usize {
        self.active_messages().iter().map(|m| m.tool_calls.len()).sum()
    }

    pub(crate) fn focus_pane(&mut self, focus: PaneFocus) {
        if focus == PaneFocus::Thinking && !self.show_reasoning {
            self.show_reasoning = true;
        }
        self.pane_focus = focus;
        match focus {
            PaneFocus::Thinking => {
                let count = self.thinking_item_ids().len();
                if count > 0 {
                    self.thinking_selected = self.thinking_selected.min(count - 1);
                    self.think_scroll_to_selection = true;
                }
            }
            PaneFocus::Tools => {
                let count = self.tool_item_count();
                if count > 0 {
                    self.tool_selected = self.tool_selected.min(count - 1);
                    self.tool_scroll_to_selection = true;
                }
            }
            _ => {}
        }
    }

    pub(crate) fn configured_pane_shortcut(&self, key: &KeyEvent) -> Option<PaneFocus> {
        let defaults = PaneShortcutsConfig::default();
        let cfg = &self.config.ui.pane_shortcuts;
        let entries = [
            (
                if cfg.results.trim().is_empty() { defaults.results.as_str() } else { cfg.results.as_str() },
                PaneFocus::Results,
            ),
            (
                if cfg.thinking.trim().is_empty() {
                    defaults.thinking.as_str()
                } else {
                    cfg.thinking.as_str()
                },
                PaneFocus::Thinking,
            ),
            (
                if cfg.tools.trim().is_empty() { defaults.tools.as_str() } else { cfg.tools.as_str() },
                PaneFocus::Tools,
            ),
            (
                if cfg.terminal.trim().is_empty() {
                    defaults.terminal.as_str()
                } else {
                    cfg.terminal.as_str()
                },
                PaneFocus::Terminal,
            ),
        ];
        entries.into_iter().find_map(|(spec, focus)| shortcut_matches(key, spec).then_some(focus))
    }

    pub(crate) fn move_thinking_selection(&mut self, delta: isize) {
        let count = self.thinking_item_ids().len();
        if count == 0 {
            self.thinking_selected = 0;
            self.toast(ToastLevel::Info, "当前没有思考项");
            return;
        }
        let current = self.thinking_selected.min(count - 1) as isize;
        let next = (current + delta).clamp(0, count as isize - 1) as usize;
        self.thinking_selected = next;
        self.think_scroll_to_selection = true;
    }

    pub(crate) fn move_tool_selection(&mut self, delta: isize) {
        let count = self.tool_item_count();
        if count == 0 {
            self.tool_selected = 0;
            self.toast(ToastLevel::Info, "当前没有工具调用项");
            return;
        }
        let current = self.tool_selected.min(count - 1) as isize;
        let next = (current + delta).clamp(0, count as isize - 1) as usize;
        self.tool_selected = next;
        self.tool_scroll_to_selection = true;
    }

    pub(crate) fn open_thinking_detail(&mut self) {
        let count = self.thinking_item_ids().len();
        if count == 0 {
            self.toast(ToastLevel::Info, "当前没有思考项可查看");
            return;
        }
        self.thinking_selected = self.thinking_selected.min(count - 1);
        self.thinking_detail_index = Some(self.thinking_selected);
        self.detail_scroll = 0;
        self.overlay = Some(OverlayKind::ThinkingDetail);
    }

    pub(crate) fn open_tool_detail(&mut self) {
        let count = self.tool_item_count();
        if count == 0 {
            self.toast(ToastLevel::Info, "当前没有工具调用项可查看");
            return;
        }
        self.tool_selected = self.tool_selected.min(count - 1);
        self.tool_detail_index = Some(self.tool_selected);
        self.detail_scroll = 0;
        self.overlay = Some(OverlayKind::ToolDetail);
    }

    pub(crate) fn handle_detail_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
                self.thinking_detail_index = None;
                self.tool_detail_index = None;
                self.detail_scroll = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.detail_scroll = self.detail_scroll.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.detail_scroll = self.detail_scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                self.detail_scroll = self.detail_scroll.saturating_sub(8);
            }
            KeyCode::PageDown => {
                self.detail_scroll = self.detail_scroll.saturating_add(8);
            }
            KeyCode::Home => self.detail_scroll = 0,
            KeyCode::End => self.detail_scroll = 1_000_000,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-selection-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(paths, Config::default(), tx);
        (app, root)
    }

    #[test]
    fn alt_digit_shortcuts_focus_windows_and_support_custom_config() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let press = |app: &mut App, code, mods| {
            app.handle_editor_key(KeyEvent::new(code, mods));
        };
        press(&mut app, KeyCode::Char('1'), KeyModifiers::ALT);
        assert_eq!(app.pane_focus, PaneFocus::Results);
        press(&mut app, KeyCode::Char('2'), KeyModifiers::ALT);
        assert_eq!(app.pane_focus, PaneFocus::Thinking);
        press(&mut app, KeyCode::Char('3'), KeyModifiers::ALT);
        assert_eq!(app.pane_focus, PaneFocus::Tools);
        press(&mut app, KeyCode::Char('4'), KeyModifiers::ALT);
        assert_eq!(app.pane_focus, PaneFocus::Terminal);
        assert_eq!(app.config.ui.pane_shortcuts.results, "alt+1");
        assert_eq!(app.config.ui.pane_shortcuts.thinking, "alt+2");
        assert_eq!(app.config.ui.pane_shortcuts.tools, "alt+3");
        assert_eq!(app.config.ui.pane_shortcuts.terminal, "alt+4");
        // 思考窗格隐藏时 Alt+2 会重新显示并聚焦
        app.show_reasoning = false;
        app.pane_focus = PaneFocus::Input;
        press(&mut app, KeyCode::Char('2'), KeyModifiers::ALT);
        assert!(app.show_reasoning);
        assert_eq!(app.pane_focus, PaneFocus::Thinking);
        // 自定义快捷键
        app.config.ui.pane_shortcuts.results = "alt+9".into();
        app.pane_focus = PaneFocus::Input;
        press(&mut app, KeyCode::Char('1'), KeyModifiers::ALT);
        assert_eq!(app.pane_focus, PaneFocus::Input);
        press(&mut app, KeyCode::Char('9'), KeyModifiers::ALT);
        assert_eq!(app.pane_focus, PaneFocus::Results);
        // Shift+数字不再移动焦点到任何窗口
        for ch in ['1', '2', '3', '4'] {
            press(&mut app, KeyCode::Char(ch), KeyModifiers::SHIFT);
            assert_eq!(app.pane_focus, PaneFocus::Results);
        }
        // 输入框焦点：↑↓ 只移动已输入多段内容光标，不切换历史，也不滚动窗格
        app.pane_focus = PaneFocus::Input;
        app.editor.history = vec!["old history".into()];
        app.editor.set_text("第一段\n第二段");
        app.editor.cursor = app.editor.char_count();
        app.scroll = 0;
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.editor.text, "第一段\n第二段");
        assert_eq!(app.editor.cursor, 3);
        assert_eq!(app.scroll, 0);
        press(&mut app, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.editor.cursor, app.editor.char_count());
        app.editor.clear();
        press(&mut app, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.editor.text, "");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod history_panel_tests {
    use super::*;

    fn test_app() -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-history-panel-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        (App::new(paths, Config::default(), tx), root)
    }

    fn write_scope_history(app: &App, entries: &[&str]) {
        use std::collections::BTreeMap;
        let key = app.input_history_scope_key();
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        map.insert(key, entries.iter().map(|s| s.to_string()).collect());
        let text = serde_json::to_string_pretty(&map).unwrap();
        std::fs::write(app.input_history_store_path(), text).unwrap();
    }

    #[test]
    fn alt_up_down_valid_history_panels_and_background_reload() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        // 模拟后台写入当前模型+会话的历史文件（包含有效斜杠命令、无效斜杠命令与普通消息）
        write_scope_history(&app, &["/help", "/unknown", "你好 RMAT", "/queue"]);
        // 修改时间确保与启动时不同
        app.history_file_mtime = None;
        app.strata_last_probe = Some(Instant::now());
        app.on_tick();
        assert_eq!(app.editor.history.len(), 4);
        assert_eq!(app.history_input_records(), vec!["你好 RMAT"]);
        assert_eq!(app.valid_history_commands(), vec!["/help", "/queue"]);

        // Alt+↑：仅历史输入记录（不包含斜杠命令）；Enter 复制到输入框但不执行
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        assert_eq!(app.input_history_entries, vec!["你好 RMAT"]);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.editor.text, "你好 RMAT");
        assert!(app.local_session.messages.is_empty(), "Alt+↑ 只复制到输入框不发送");
        assert_eq!(app.pane_focus, PaneFocus::Input);

        // Alt+↓：仅历史有效命令（不包含普通需求文本），按执行顺序
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::RecentCommands));
        assert_eq!(app.recent_commands_entries, vec!["/help", "/queue"]);
        assert_eq!(app.recent_commands_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(app.recent_commands_selected, 0);
        // Enter 执行选中的 /help：打开帮助弹层，输入框清空
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::Help));
        assert_eq!(app.editor.text, "");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);

        // 再次外部更新当前范围历史文件，后台 tick 自动加载
        write_scope_history(&app, &["/help", "新命令"]);
        app.history_file_mtime = None;
        app.strata_last_probe = Some(Instant::now());
        app.on_tick();
        assert_eq!(app.editor.history, vec!["/help", "新命令"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn input_history_follows_model_and_session_switching() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let active_model = app.active_model_id_for_history();
        app.push_history("/help");
        app.push_history("会话一输入");
        assert_eq!(app.editor.history, vec!["/help", "会话一输入"]);
        assert!(app.input_history_store_path().exists());
        app.handle_editor_key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::InputHistory));
        assert_eq!(app.input_history_entries, vec!["会话一输入"]);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_editor_key(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::RecentCommands));
        assert_eq!(app.recent_commands_entries, vec!["/help"]);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        // 保存旧会话，再新建会话：输入历史/命令切换到新会话范围
        let old_id = app.local_session.id.clone();
        app.local_session.messages.push(Message::user("会话一问题"));
        app.save_local_session();
        app.new_local_session();
        assert_ne!(app.local_session.id, old_id);
        assert!(app.editor.history.is_empty());
        assert!(app.valid_history_commands().is_empty());
        app.push_history("/queue");
        app.push_history("会话二输入");
        assert_eq!(app.editor.history, vec!["/queue", "会话二输入"]);
        assert_eq!(app.valid_history_commands(), vec!["/queue"]);

        // 切回旧会话：旧会话输入历史/命令恢复
        app.load_local_session(&old_id);
        assert_eq!(app.local_session.id, old_id);
        assert_eq!(app.editor.history, vec!["/help", "会话一输入"]);
        assert_eq!(app.history_input_records(), vec!["会话一输入"]);
        assert_eq!(app.valid_history_commands(), vec!["/help"]);

        // 切换模型（同一会话 id）：输入历史按模型隔离
        app.selected_local_model = Some("other-model".into());
        app.local_model_override = true;
        app.local_session.model = "other-model".into();
        app.refresh_history_entries_following_current();
        assert!(app.editor.history.is_empty());
        app.push_history("其他模型输入");
        assert_eq!(app.editor.history, vec!["其他模型输入"]);
        app.selected_local_model = Some(active_model.clone());
        app.local_model_override = true;
        app.local_session.model = active_model;
        app.refresh_history_entries_following_current();
        assert_eq!(app.editor.history, vec!["/help", "会话一输入"]);

        // DSH：新会话占位范围 → 首次创建会话后历史随 session id 迁移；再切换会话/模型互不串
        app.backend = BackendKind::Dsh;
        app.dsh_active_session = None;
        app.refresh_history_entries_following_current();
        assert!(app.input_history_scope_key().ends_with("::new"));
        assert!(app.editor.history.is_empty());
        app.push_history("/context");
        app.push_history("DSH 输入");
        app.active_dsh_turn_seq = 1;
        app.handle_event(AppEvent::DshSessionCreated { turn_seq: 1, session_id: "sid-h1".into() });
        assert!(app.input_history_scope_key().ends_with("::sid-h1"));
        assert_eq!(app.editor.history, vec!["/context", "DSH 输入"]);
        assert_eq!(app.valid_history_commands(), vec!["/context"]);
        // 切到新会话占位：空历史；切回 sid-h1 恢复
        app.dsh_active_session = None;
        app.refresh_history_entries_following_current();
        assert!(app.editor.history.is_empty());
        app.dsh_active_session = Some("sid-h1".into());
        app.refresh_history_entries_following_current();
        assert_eq!(app.editor.history, vec!["/context", "DSH 输入"]);
        // 切换 DSH 模型：独立的输入历史范围
        app.dsh_selected_model =
            Some(DshModelSelection { provider: "demo".into(), model: "m1".into(), reasoning_effort: None });
        app.refresh_history_entries_following_current();
        assert!(app.editor.history.is_empty());
        app.dsh_selected_model = None;
        app.refresh_history_entries_following_current();
        assert_eq!(app.editor.history, vec!["/context", "DSH 输入"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
