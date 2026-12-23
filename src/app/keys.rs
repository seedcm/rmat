//! 键盘与粘贴处理：全局键、输入编辑、六个原有弹层以及参数/用量/后端/历史弹层。

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::*;

impl App {
    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if let Some(overlay) = self.overlay {
            match overlay {
                OverlayKind::Help => self.handle_help_key(key),
                OverlayKind::Login => self.handle_login_key(key),
                OverlayKind::Strata => self.handle_strata_overlay_key(key),
                OverlayKind::Sessions => self.handle_history_key(key),
                OverlayKind::Models => self.handle_models_key(key),
                OverlayKind::Dsh => self.handle_dsh_overlay_key(key),
                OverlayKind::Params => self.handle_params_key(key),
                OverlayKind::Usage => self.handle_usage_key(key),
                OverlayKind::Backends => self.handle_backends_key(key),
            }
            return;
        }
        match key.code {
            KeyCode::F(1) => {
                self.open_help();
                return;
            }
            KeyCode::F(2) => {
                self.open_backend_overlay();
                return;
            }
            KeyCode::F(3) => {
                self.open_history_overlay();
                return;
            }
            KeyCode::F(4) => {
                self.open_strata_overlay();
                return;
            }
            KeyCode::F(5) => {
                self.open_model_picker();
                return;
            }
            KeyCode::F(6) => {
                self.open_dsh_overlay_or_login();
                return;
            }
            KeyCode::F(7) => {
                self.open_params_overlay();
                return;
            }
            KeyCode::F(8) => {
                self.open_usage_overlay();
                return;
            }
            _ => {}
        }
        self.handle_editor_key(key);
    }

    pub fn handle_paste(&mut self, text: &str) {
        if let Some(OverlayKind::Login) = self.overlay {
            if !self.login_form.submitting
                && let Some(field) = self.login_form.fields.get_mut(self.login_form.focus)
            {
                field.insert_str(text);
            }
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        self.editor.insert_str(text);
        self.menu_selected = 0;
    }

    pub(crate) fn handle_editor_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter => {
                if shift || alt {
                    self.editor.insert_newline();
                    self.menu_selected = 0;
                } else {
                    self.handle_enter();
                }
            }
            KeyCode::Char('j') if ctrl => {
                self.editor.insert_newline();
                self.menu_selected = 0;
            }
            KeyCode::Char('c') if ctrl => self.handle_ctrl_c(),
            KeyCode::Char('q') if ctrl => self.should_quit = true,
            KeyCode::Char('n') if ctrl => self.new_session(),
            KeyCode::Char('d') if ctrl => {
                if self.editor.is_empty() && !self.active_generating() {
                    self.should_quit = true;
                } else if self.editor.delete() {
                    self.menu_selected = 0;
                }
            }
            KeyCode::Char('u') if ctrl => {
                self.editor.kill_to_start();
                self.menu_selected = 0;
            }
            KeyCode::Char('k') if ctrl => {
                self.editor.kill_to_end();
                self.menu_selected = 0;
            }
            KeyCode::Char('w') if ctrl => {
                self.editor.delete_word_back();
                self.menu_selected = 0;
            }
            KeyCode::Char('a') if ctrl => self.editor.home(),
            KeyCode::Char('e') if ctrl => self.editor.end(),
            KeyCode::Char('l') if ctrl => self.needs_clear = true,
            KeyCode::Char('b') if ctrl => self.toggle_sidebar(),
            KeyCode::Char('o') if ctrl => self.toggle_reasoning(),
            KeyCode::Char('p') if ctrl => {
                self.editor.set_text("/");
                self.menu_selected = 0;
            }
            KeyCode::Char('h') if ctrl => {
                self.editor.backspace();
                self.menu_selected = 0;
            }
            KeyCode::Char(_) if ctrl || alt => {}
            KeyCode::Char(c) => {
                if c == '?' && self.editor.is_empty() {
                    self.open_help();
                } else {
                    self.editor.insert_char(c);
                    self.menu_selected = 0;
                }
            }
            KeyCode::Tab => self.handle_tab(),
            KeyCode::Backspace => {
                self.editor.backspace();
                self.menu_selected = 0;
            }
            KeyCode::Delete => {
                self.editor.delete();
                self.menu_selected = 0;
            }
            KeyCode::Left => {
                if ctrl {
                    self.editor.move_word_left();
                } else {
                    self.editor.move_left();
                }
            }
            KeyCode::Right => {
                if ctrl {
                    self.editor.move_word_right();
                } else {
                    self.editor.move_right();
                }
            }
            KeyCode::Home => {
                if ctrl {
                    self.scroll = 1_000_000;
                } else if alt {
                    self.think_scroll = 1_000_000;
                } else {
                    self.editor.home();
                }
            }
            KeyCode::End => {
                if ctrl {
                    self.scroll = 0;
                } else if alt {
                    self.think_scroll = 0;
                } else {
                    self.editor.end();
                }
            }
            KeyCode::Up => self.handle_editor_up(),
            KeyCode::Down => self.handle_editor_down(),
            KeyCode::PageUp => {
                if ctrl {
                    self.think_scroll = self.think_scroll.saturating_add(10).min(1_000_000);
                } else {
                    self.scroll_up(10);
                }
            }
            KeyCode::PageDown => {
                if ctrl {
                    self.think_scroll = self.think_scroll.saturating_sub(10);
                } else {
                    self.scroll_down(10);
                }
            }
            KeyCode::Esc => self.handle_escape(),
            _ => {}
        }
    }

    pub(crate) fn handle_enter(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() && self.editor.text.starts_with('/') {
            let idx = self.menu_selected.min(matches.len() - 1);
            let name = matches[idx].name.to_string();
            let raw = self.editor.take();
            self.push_history(&raw);
            self.menu_selected = 0;
            self.execute_command(&name, "");
            return;
        }
        let raw = self.editor.text.trim().to_string();
        if raw.is_empty() {
            return;
        }
        if let Some(rest) = raw.strip_prefix('/') {
            let (name, args) = match rest.split_once(char::is_whitespace) {
                Some((n, a)) => (n, a.trim()),
                None => (rest, ""),
            };
            if find_command(name).is_some() {
                let raw = self.editor.take();
                self.push_history(&raw);
                self.menu_selected = 0;
                self.execute_command(name, args);
                return;
            }
        }
        if self.active_generating() {
            self.toast(ToastLevel::Warn, "正在生成中：按 Esc 取消，或等待完成后再发送");
            return;
        }
        let raw = self.editor.take();
        self.push_history(&raw);
        self.menu_selected = 0;
        self.scroll = 0;
        self.think_scroll = 0;
        let text = raw.trim().to_string();
        match &self.backend {
            BackendKind::Dsh => self.send_dsh(text),
            BackendKind::Strata | BackendKind::Provider(_) => self.send_openai_like(text),
        }
    }

    pub(crate) fn handle_tab(&mut self) {
        let matches = command_matches(&self.editor.text);
        if matches.is_empty() {
            return;
        }
        let idx = self.menu_selected.min(matches.len() - 1);
        let name = matches[idx].name;
        self.editor.set_text(format!("/{name} "));
        self.menu_selected = 0;
    }

    pub(crate) fn handle_editor_up(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() {
            self.menu_selected = self.menu_selected.saturating_sub(1);
        } else if !self.editor.text.contains('\n') || self.editor.hist_pos.is_some() {
            self.editor.history_prev();
        }
    }

    pub(crate) fn handle_editor_down(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() {
            let max = matches.len().saturating_sub(1);
            self.menu_selected = (self.menu_selected + 1).min(max);
        } else if !self.editor.text.contains('\n') || self.editor.hist_pos.is_some() {
            self.editor.history_next();
        }
    }

    pub fn menu_matches(&self) -> Vec<&'static CommandSpec> {
        command_matches(&self.editor.text)
    }

    pub(crate) fn scroll_up(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_add(lines).min(1_000_000);
    }

    pub(crate) fn scroll_down(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_sub(lines);
    }

    pub(crate) fn handle_escape(&mut self) {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) if self.local_generating => {
                self.cancel_local();
                return;
            }
            BackendKind::Dsh if self.dsh_polling => {
                self.cancel_dsh();
                return;
            }
            _ => {}
        }
        if !self.editor.is_empty() {
            self.editor.clear();
            self.menu_selected = 0;
        }
    }

    pub(crate) fn handle_ctrl_c(&mut self) {
        if self.active_generating() {
            match &self.backend {
                BackendKind::Dsh => self.cancel_dsh(),
                BackendKind::Strata | BackendKind::Provider(_) => self.cancel_local(),
            }
            self.last_ctrl_c = None;
            return;
        }
        if !self.editor.is_empty() {
            self.editor.clear();
            self.menu_selected = 0;
            self.last_ctrl_c = None;
            return;
        }
        let now = Instant::now();
        if self.last_ctrl_c.is_some_and(|t| now.duration_since(t) <= Duration::from_millis(1500)) {
            self.should_quit = true;
        } else {
            self.last_ctrl_c = Some(now);
            self.toast(ToastLevel::Info, "再按一次 Ctrl+C 退出 MT（Ctrl+Q 立即退出）");
        }
    }

    // ───────────────────────────── 各弹层按键 ─────────────────────────────

    pub(crate) fn handle_help_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::F(1) => self.overlay = None,
            KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => self.help_scroll = self.help_scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.help_scroll = self.help_scroll.saturating_add(1),
            KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(8),
            KeyCode::PageDown => self.help_scroll = self.help_scroll.saturating_add(8),
            KeyCode::Home => self.help_scroll = 0,
            _ => {}
        }
    }

    pub(crate) fn handle_login_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                if !self.login_form.submitting {
                    self.overlay = None;
                    self.login_form.error = None;
                }
            }
            KeyCode::Char('c') if ctrl => {
                if !self.login_form.submitting {
                    self.overlay = None;
                    self.login_form.error = None;
                }
            }
            _ if self.login_form.submitting => {}
            KeyCode::Tab | KeyCode::Down => {
                let len = self.login_form.fields.len();
                self.login_form.focus = (self.login_form.focus + 1) % len;
            }
            KeyCode::BackTab | KeyCode::Up => {
                let len = self.login_form.fields.len();
                self.login_form.focus = (self.login_form.focus + len - 1) % len;
            }
            KeyCode::Enter => self.submit_login(),
            KeyCode::Backspace => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.backspace();
                }
            }
            KeyCode::Delete => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.delete();
                }
            }
            KeyCode::Left => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.left();
                }
            }
            KeyCode::Right => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.right();
                }
            }
            KeyCode::Home => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.home();
                }
            }
            KeyCode::End => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.end();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.clear();
                }
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                if let Some(f) = self.login_form.fields.get_mut(self.login_form.focus) {
                    f.insert_char(c);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_strata_overlay_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = None,
            KeyCode::Char('s') | KeyCode::Char('S') => self.start_strata_op(StrataOp::Start),
            KeyCode::Char('x') | KeyCode::Char('X') => self.start_strata_op(StrataOp::Stop),
            KeyCode::Char('r') | KeyCode::Char('R') => self.start_strata_op(StrataOp::Restart),
            KeyCode::Char('v') | KeyCode::Char('V') => self.start_strata_op(StrataOp::Verify),
            KeyCode::Char('p') | KeyCode::Char('P') => self.spawn_strata_probe(),
            _ => {}
        }
    }

    pub(crate) fn handle_history_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                if self.history_selected > 0 {
                    self.history_selected -= 1;
                    self.history_preview_scroll = 0;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.history_selected + 1 < self.history_entries.len() {
                    self.history_selected += 1;
                    self.history_preview_scroll = 0;
                }
            }
            KeyCode::PageUp => self.history_preview_scroll = self.history_preview_scroll.saturating_sub(8),
            KeyCode::PageDown => self.history_preview_scroll = self.history_preview_scroll.saturating_add(8),
            KeyCode::Home => self.history_preview_scroll = 0,
            KeyCode::End => self.history_preview_scroll = 1_000_000,
            KeyCode::Enter => self.apply_history_selection(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                let selected_key = self.history_entries.get(self.history_selected).map(|e| e.key.clone());
                self.refresh_local_sessions();
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.toast(ToastLevel::Info, "正在刷新历史记录与远端会话…");
                }
                self.rebuild_history_entries();
                if let Some(key) = selected_key
                    && !key.is_empty()
                    && let Some(pos) = self.history_entries.iter().position(|e| e.key == key)
                {
                    self.history_selected = pos;
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => self.new_session(),
            _ => {}
        }
    }

    pub(crate) fn handle_models_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => self.picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => self.picker_move(1),
            KeyCode::PageUp => self.picker_move(-8),
            KeyCode::PageDown => self.picker_move(8),
            KeyCode::Left | KeyCode::Char('h') => self.picker_cycle_effort(-1),
            KeyCode::Right | KeyCode::Char('l') => self.picker_cycle_effort(1),
            KeyCode::Tab => self.picker_cycle_effort(1),
            KeyCode::Enter => self.apply_picker_selection(),
            _ => {}
        }
    }

    pub(crate) fn handle_dsh_overlay_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if let Some(account) = self.dsh_account.clone() {
                    self.toast(ToastLevel::Info, "正在重新连接在线 DSH…");
                    self.spawn_dsh_connect(account, false);
                } else {
                    self.open_login();
                }
            }
            KeyCode::Char('l') | KeyCode::Char('L') => self.open_login(),
            KeyCode::Char('o') | KeyCode::Char('O') => self.logout_dsh(),
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                    self.toast(ToastLevel::Info, "正在刷新 DSH 会话…");
                } else {
                    self.toast(ToastLevel::Warn, "尚未连接在线 DSH");
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.overlay = None;
                self.new_dsh_session();
            }
            KeyCode::Char('u') | KeyCode::Char('U') => self.open_usage_overlay(),
            _ => {}
        }
    }

    pub(crate) fn handle_params_key(&mut self, key: KeyEvent) {
        const ROWS: usize = 8;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.params_selected = self.params_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.params_selected = (self.params_selected + 1).min(ROWS - 1);
            }
            KeyCode::Home if self.params_selected <= 6 => self.set_param_boundary(false),
            KeyCode::End if self.params_selected <= 6 => self.set_param_boundary(true),
            KeyCode::Char('a') | KeyCode::Char('A') => self.apply_auto_params(true),
            KeyCode::Left | KeyCode::Char('h') if self.params_selected <= 5 => {
                if self.params_selected == 5 {
                    self.adjust_param_row(5, -1, false);
                } else {
                    self.adjust_param_row(self.params_selected, -1, false);
                }
            }
            KeyCode::Right | KeyCode::Char('l') if self.params_selected <= 5 => {
                self.adjust_param_row(self.params_selected, 1, false);
            }
            KeyCode::PageUp if self.params_selected <= 6 && self.params_selected != 5 => {
                self.adjust_param_row(self.params_selected, -1, true);
            }
            KeyCode::PageDown if self.params_selected <= 6 && self.params_selected != 5 => {
                self.adjust_param_row(self.params_selected, 1, true);
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') | KeyCode::Enter
                if self.params_selected == 7 =>
            {
                if self.config.params.auto {
                    self.config.params.auto = false;
                    self.persist_config();
                    self.toast(ToastLevel::Info, "已切换为手动参数（按 A 可重新自动检测）");
                } else {
                    self.config.params.auto = true;
                    self.apply_auto_params(true);
                }
            }
            KeyCode::PageUp if self.params_selected == 7 => {
                self.config.params.auto = false;
                self.persist_config();
            }
            KeyCode::PageDown if self.params_selected == 7 => {
                self.config.params.auto = true;
                self.apply_auto_params(true);
            }
            _ => {}
        }
    }

    fn set_param_boundary(&mut self, max: bool) {
        let row = self.params_selected;
        let mut p = self.config.params.clone();
        match (row, max) {
            (0, false) => p.temperature = 0.0,
            (0, true) => p.temperature = 2.0,
            (1, false) => p.top_p = 0.05,
            (1, true) => p.top_p = 1.0,
            (2, false) => p.top_k = 0,
            (2, true) => p.top_k = 64,
            (3, false) => p.max_tokens = 64,
            (3, true) => p.max_tokens = 65_536,
            (4, false) => p.context_budget = 1024,
            (4, true) => p.context_budget = 524_288,
            (5, false) => p.reasoning_effort = "auto".to_string(),
            (5, true) => p.reasoning_effort = "xhigh".to_string(),
            (6, false) => p.reasoning_budget = 0,
            (6, true) => p.reasoning_budget = 65_536,
            _ => return,
        }
        p.auto = false;
        p.clamp();
        self.config.params = p;
        self.persist_config();
    }

    pub(crate) fn handle_usage_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_usage_data();
                self.toast(ToastLevel::Info, "正在刷新用量与余额…");
            }
            _ => {}
        }
    }

    pub(crate) fn handle_backends_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.backend_selected = self.backend_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.backend_selected + 1 < self.backend_entries.len() {
                    self.backend_selected += 1;
                }
            }
            KeyCode::PageUp => self.backend_selected = self.backend_selected.saturating_sub(5),
            KeyCode::PageDown => {
                if !self.backend_entries.is_empty() {
                    self.backend_selected = (self.backend_selected + 5).min(self.backend_entries.len() - 1);
                }
            }
            KeyCode::Enter => {
                let Some(entry) = self.backend_entries.get(self.backend_selected).cloned() else { return };
                self.overlay = None;
                let _ = self.switch_backend_internal(entry.kind);
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.spawn_strata_probe();
                self.spawn_providers_discover();
                self.rebuild_backend_entries();
                self.toast(ToastLevel::Info, "正在重新探测 Strata 与模型提供方…");
            }
            _ => {}
        }
    }
}
