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
        let root = std::env::temp_dir().join(format!("mt-selection-test-{}", uuid::Uuid::new_v4()));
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
