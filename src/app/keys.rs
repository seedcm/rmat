//! 键盘与粘贴处理：全局键、输入编辑、六个原有弹层以及参数/用量/后端/历史弹层。

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::*;

impl App {
    pub fn handle_key(&mut self, key: KeyEvent) {
        self.idle_ticks = 0;
        if key.kind == KeyEventKind::Release {
            self.handle_voice_key_release(&key);
            return;
        }
        // 录音期间开启按键释放报告后，终端会把按住方向键产生的自动重复编码为 Repeat；
        // 忽略 Repeat，避免 Alt+← 的重复事件被误当成“再按一次停止”而提前结束录音。
        if key.kind == KeyEventKind::Repeat {
            return;
        }
        // 模型切换：Ctrl+Tab / Ctrl+Shift+Tab、Alt+. / Alt+,（以及 Alt+]）随时切换活动模型。
        let ctrl_tab = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Tab);
        let alt_model_next = key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('.') | KeyCode::Char(']'));
        let alt_model_prev = key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char(','));
        if ctrl_tab {
            self.cycle_connected_model(key.modifiers.contains(KeyModifiers::SHIFT));
            return;
        }
        if alt_model_next || alt_model_prev {
            self.cycle_connected_model(alt_model_prev);
            return;
        }
        // 模型完成提示音开关（Alt+N）
        let alt_notify = key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('n') | KeyCode::Char('N'));
        if alt_notify {
            self.toggle_notification_sound();
            return;
        }
        // 单功能快捷键作为开关：对应面板已打开时再按同一快捷键或面板快捷键切换/关闭。
        if let Some(target) = self.overlay_shortcut_target(&key)
            && let Some(overlay) = self.overlay
        {
            let same = self.overlay_matches_shortcut(overlay, target);
            self.close_overlay_by_toggle();
            if same {
                return;
            }
        }
        // 明确按键（F1–F12）按当前配置的动作执行；空绑定（默认 F7–F11）直接忽略，不落入其它面板。
        if matches!(key.code, KeyCode::F(1..=12))
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::SHIFT)
        {
            let action = self.function_key_action(&key).unwrap_or_default();
            if action.is_empty() {
                return;
            }
            if self.overlay.is_none() {
                self.execute_system_action(&action);
                return;
            }
        }
        if let Some(overlay) = self.overlay {
            match overlay {
                OverlayKind::Help => self.handle_help_key(key),
                OverlayKind::Login => self.handle_login_key(key),
                OverlayKind::DeepSeekKey => self.handle_deepseek_key_key(key),
                OverlayKind::AccountAuth => self.handle_account_auth_key(key),
                OverlayKind::NetworkAuth => self.handle_network_auth_key(key),
                OverlayKind::Strata => self.handle_strata_overlay_key(key),
                OverlayKind::Sessions => self.handle_history_key(key),
                OverlayKind::Models => self.handle_models_key(key),
                OverlayKind::Dsh => self.handle_dsh_overlay_key(key),
                OverlayKind::Params => self.handle_params_key(key),
                OverlayKind::Usage => self.handle_usage_key(key),
                OverlayKind::Backends => self.handle_backends_key(key),
                OverlayKind::Permissions => self.handle_permissions_key(key),
                OverlayKind::Queue => self.handle_queue_key(key),
                OverlayKind::Confirm => self.handle_confirm_key(key),
                OverlayKind::HistoryDelete => self.handle_history_delete_key(key),
                OverlayKind::Quit => self.handle_quit_key(key),
                OverlayKind::Rename => self.handle_rename_key(key),
                OverlayKind::Save => self.handle_save_key(key),
                OverlayKind::Projects => self.handle_projects_key(key),
                OverlayKind::Rounds => self.handle_rounds_key(key),
                OverlayKind::InputHistory => self.handle_input_history_key(key),
                OverlayKind::Commands => self.handle_commands_key(key),
                OverlayKind::ThinkingDetail | OverlayKind::ToolDetail => self.handle_detail_key(key),
                OverlayKind::QueueQuick => self.handle_queue_picker_key(key),
                OverlayKind::RecentCommands => self.handle_recent_commands_key(key),
                OverlayKind::UploadPicker => self.handle_upload_picker_key(key),
                OverlayKind::StagedAttachments => self.handle_staged_attachments_key(key),
                OverlayKind::AttachPath => self.handle_attach_path_key(key),
                OverlayKind::Console => self.handle_console_key(key),
                OverlayKind::SystemSettings => self.handle_system_settings_key(key),
                OverlayKind::LocalServiceConfig => self.handle_local_service_editor_key(key),
                OverlayKind::LocalModelPicker => self.handle_local_model_picker_key(key),
                OverlayKind::Services => self.handle_services_key(key),
                OverlayKind::OnlineProviderConfig => self.handle_online_provider_editor_key(key),
                OverlayKind::ServiceModelSearch => self.handle_service_model_search_key(key),
                OverlayKind::NewSessionSetup => self.handle_new_session_setup_key(key),
            }
            return;
        }
        if let Some(action) = self.function_key_action(&key) {
            if !action.is_empty() {
                self.execute_system_action(&action);
            }
            return;
        }
        self.handle_editor_key(key);
    }

    fn overlay_shortcut_target(&self, key: &KeyEvent) -> Option<OverlayShortcut> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let plain = !ctrl && !alt && !shift;
        match key.code {
            KeyCode::F(n) if plain && (1..=12).contains(&n) => {
                let action = self.config.ui.shortcuts.key_action((n - 1) as usize);
                self.overlay_shortcut_for_action(action)
            }
            KeyCode::Char('?') if plain => Some(OverlayShortcut::Help),
            KeyCode::Char('`') if alt && !ctrl && !shift => Some(OverlayShortcut::QueueQuick),
            KeyCode::Char('h') if alt && !ctrl && !shift => Some(OverlayShortcut::Rounds),
            KeyCode::Char('H') if alt && !ctrl && !shift => Some(OverlayShortcut::Rounds),
            KeyCode::Up if (alt || shift) && !ctrl && !(alt && shift) => Some(OverlayShortcut::InputHistory),
            KeyCode::Down if alt && !ctrl && !shift => Some(OverlayShortcut::RecentCommands),
            KeyCode::Down if shift && !ctrl && !alt => Some(OverlayShortcut::Commands),
            KeyCode::Right if alt && !ctrl && !shift => Some(OverlayShortcut::Upload),
            KeyCode::Char('u') | KeyCode::Char('U')
                if alt && !ctrl && !shift && self.pane_focus == PaneFocus::Input =>
            {
                Some(OverlayShortcut::StagedAttachments)
            }
            _ => None,
        }
    }

    fn overlay_matches_shortcut(&self, overlay: OverlayKind, target: OverlayShortcut) -> bool {
        match target {
            OverlayShortcut::Help => overlay == OverlayKind::Help,
            OverlayShortcut::Backends => overlay == OverlayKind::Backends,
            OverlayShortcut::Sessions => overlay == OverlayKind::Sessions && !self.history_all_projects,
            OverlayShortcut::ModelSessions => overlay == OverlayKind::Sessions && self.history_all_projects,
            OverlayShortcut::Strata => overlay == OverlayKind::Strata,
            OverlayShortcut::Models => overlay == OverlayKind::Models,
            OverlayShortcut::Dsh => matches!(overlay, OverlayKind::Dsh | OverlayKind::Login),
            OverlayShortcut::Params => overlay == OverlayKind::Params,
            OverlayShortcut::Usage => overlay == OverlayKind::Usage,
            OverlayShortcut::Permissions => overlay == OverlayKind::Permissions,
            OverlayShortcut::Queue => overlay == OverlayKind::Queue,
            OverlayShortcut::QueueQuick => overlay == OverlayKind::QueueQuick,
            OverlayShortcut::Rounds => overlay == OverlayKind::Rounds,
            OverlayShortcut::InputHistory => overlay == OverlayKind::InputHistory,
            OverlayShortcut::RecentCommands => overlay == OverlayKind::RecentCommands,
            OverlayShortcut::Commands => overlay == OverlayKind::Commands,
            OverlayShortcut::Upload => matches!(overlay, OverlayKind::UploadPicker | OverlayKind::AttachPath),
            OverlayShortcut::StagedAttachments => overlay == OverlayKind::StagedAttachments,
            OverlayShortcut::Console => overlay == OverlayKind::Console,
            OverlayShortcut::SystemSettings => overlay == OverlayKind::SystemSettings,
            OverlayShortcut::Services => overlay == OverlayKind::Services,
        }
    }

    fn close_overlay_by_toggle(&mut self) {
        if matches!(self.overlay, Some(OverlayKind::AccountAuth)) {
            if let Some(task) = self.account_auth_task.take() {
                task.abort();
            }
            self.account_auth_seq = self.account_auth_seq.saturating_add(1);
            self.account_auth_url.clear();
            self.account_auth_status.clear();
            self.account_auth_error = None;
        }
        if matches!(self.overlay, Some(OverlayKind::DeepSeekKey)) {
            self.deepseek_key_submitting = false;
            self.deepseek_key_error = None;
            self.deepseek_key_field.clear();
        }
        if matches!(self.overlay, Some(OverlayKind::NetworkAuth)) {
            self.abort_network_auth_state();
            self.network_auth_return = None;
        }
        if matches!(self.overlay, Some(OverlayKind::HistoryDelete)) {
            self.history_delete = None;
        }
        if matches!(self.overlay, Some(OverlayKind::AttachPath)) {
            self.attach_path_kind = None;
            self.attach_path_editor.clear();
        }
        if matches!(
            self.overlay,
            Some(OverlayKind::Login)
                | Some(OverlayKind::DeepSeekKey)
                | Some(OverlayKind::AccountAuth)
                | Some(OverlayKind::Services)
        ) {
            self.services_pending_return = None;
        }
        self.overlay = None;
    }

    pub fn handle_paste(&mut self, text: &str) {
        self.idle_ticks = 0;
        match self.overlay {
            Some(OverlayKind::Login) => {
                if !self.login_form.submitting
                    && let Some(field) = self.login_form.fields.get_mut(self.login_form.focus)
                {
                    field.insert_str(text);
                }
                return;
            }
            Some(OverlayKind::StagedAttachments) => return,
            Some(OverlayKind::DeepSeekKey) => {
                self.handle_deepseek_key_paste(text);
                return;
            }
            Some(OverlayKind::NetworkAuth) => {
                if !self.network_auth_submitting {
                    self.network_auth_editor.insert_str(&text.replace(['\r', '\n'], ""));
                    self.network_auth_error = None;
                }
                return;
            }
            Some(OverlayKind::Rename) => {
                self.rename_editor.insert_str(&text.replace(['\r', '\n'], " "));
                return;
            }
            Some(OverlayKind::NewSessionSetup) => {
                self.paste_new_session_setup(text);
                return;
            }
            Some(OverlayKind::Permissions) if self.permissions_editor.is_some() => {
                if let Some(ed) = self.permissions_editor.as_mut() {
                    ed.insert_str(&text.replace(['\r', '\n'], " "));
                }
                return;
            }
            Some(OverlayKind::Queue) if self.queue_editor.is_some() => {
                if let Some(state) = self.queue_editor.as_mut() {
                    state.editor.insert_str(text);
                }
                return;
            }
            Some(OverlayKind::Confirm) if self.confirm_mode == ConfirmMode::Supplement => {
                self.confirm_editor.insert_str(text);
                return;
            }
            Some(OverlayKind::AttachPath) => {
                self.attach_path_editor.insert_str(text);
                return;
            }
            Some(OverlayKind::Save) => {
                if let Some(state) = self.save_state.as_mut()
                    && state.focus == 0
                {
                    state.path.insert_str(&text.replace(['\r', '\n'], " "));
                }
                return;
            }
            Some(OverlayKind::Projects) if self.projects_editor.is_some() => {
                if let Some(ed) = self.projects_editor.as_mut() {
                    ed.insert_str(&text.replace(['\r', '\n'], " "));
                }
                return;
            }
            Some(_) => return,
            None => {}
        }
        if self.pane_focus == PaneFocus::Terminal {
            self.ensure_terminal_started();
            if self.terminal.exited.is_none() {
                let data = self.terminal.paste_bytes(text);
                self.terminal.send_bytes(&data);
            }
            return;
        }
        self.pane_focus = PaneFocus::Input;
        self.reset_input_scroll();
        self.editor.insert_str(text);
        self.menu_selected = 0;
    }

    pub(crate) fn handle_editor_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        const PANE_SCROLL_STEP: usize = 3;
        // Alt+Enter：切换输入框全屏 / 复原（不插入换行）。
        if alt && !ctrl && !shift && key.code == KeyCode::Enter {
            self.toggle_input_fullscreen();
            return;
        }
        let fullscreen_input_scroll = self.input_fullscreen
            && self.pane_focus == PaneFocus::Input
            && !ctrl
            && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown);
        if !fullscreen_input_scroll {
            self.reset_input_scroll();
        }
        // Alt+`：打开排队需求快捷面板（展示全部排队项，Enter 选择取消/插队/后排）
        if alt && !ctrl && matches!(key.code, KeyCode::Char('`')) {
            self.open_queue_picker_overlay();
            return;
        }
        // 可配置的窗格聚焦快捷键（默认 Alt+1 执行结果 / Alt+2 思考 / Alt+3 工具 / Alt+4 系统命令行）
        if let Some(focus) = self.configured_pane_shortcut(&key) {
            if self.pane_focus == focus {
                // 再按一次关闭/收起当前窗口焦点并回到输入框（Alt+4 可再次展开系统命令行）。
                self.focus_pane(PaneFocus::Input);
            } else {
                self.focus_pane(focus);
            }
            return;
        }
        // 输入框快捷键（焦点在输入框）：
        // Alt+↑ 历史有效用户输入记录（复制到输入框）；Alt+↓ 最近有效命令（直接执行）；
        // Alt+← 语音输入（开始/停止录音并转写）；Alt+→ 上传文件/图像/音频。
        if alt && !ctrl && !shift && self.pane_focus == PaneFocus::Input {
            match key.code {
                KeyCode::Up => {
                    self.open_input_history_overlay();
                    return;
                }
                KeyCode::Down => {
                    self.open_recent_commands_overlay();
                    return;
                }
                KeyCode::Left => {
                    self.start_voice_recording();
                    return;
                }
                KeyCode::Right => {
                    self.open_upload_picker_overlay();
                    return;
                }
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    self.open_staged_attachments_overlay();
                    return;
                }
                _ => {}
            }
        }
        // Shift+↑/↓ 功能不变（历史输入/所有命令列表）；Shift+←/→ 功能已取消。
        if shift && !ctrl && !alt {
            match key.code {
                KeyCode::Left | KeyCode::Right => return,
                KeyCode::Up => {
                    self.open_input_history_overlay();
                    return;
                }
                KeyCode::Down => {
                    self.open_commands_overlay();
                    return;
                }
                _ => {}
            }
        }
        // 已取消 Ctrl/Alt + 方向键快捷键（系统终端内仍透传给 Shell，如 Ctrl+←/→ 按词移动）
        if (ctrl || alt)
            && matches!(key.code, KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down)
            && self.pane_focus != PaneFocus::Terminal
        {
            return;
        }
        // 语音录制/转写中按 Esc 取消并恢复录音前输入
        if key.code == KeyCode::Esc
            && self.pane_focus == PaneFocus::Input
            && (self.voice.recording || self.voice.processing)
        {
            self.cancel_voice_recording();
            return;
        }
        // 焦点在窗格时按 Esc 回到输入框（不取消生成/不清空输入）；系统终端 Esc 透传给 Shell
        if key.code == KeyCode::Esc
            && self.pane_focus != PaneFocus::Input
            && self.pane_focus != PaneFocus::Terminal
        {
            self.pane_focus = PaneFocus::Input;
            return;
        }
        if alt && !ctrl {
            match key.code {
                KeyCode::Char(c) if c.eq_ignore_ascii_case(&'h') => {
                    self.open_rounds_overlay();
                    return;
                }
                KeyCode::Char(c) if c.eq_ignore_ascii_case(&'t') => {
                    self.toggle_thinking_fold();
                    return;
                }
                _ => {}
            }
        }
        if alt && !ctrl && !self.queue.is_empty() {
            match key.code {
                KeyCode::Char(c) if c.eq_ignore_ascii_case(&'e') => {
                    self.queue_open_edit_selected();
                    return;
                }
                KeyCode::Char(c) if c.eq_ignore_ascii_case(&'d') => {
                    self.queue_delete_selected();
                    return;
                }
                _ => {}
            }
        }
        // 窗格按键：思考/工具窗口 ↑↓ 移动选择光标、Enter 查看详情；结果/系统命令行 ↑↓ 滚动。
        if !ctrl && !alt && !shift {
            match self.pane_focus {
                PaneFocus::Thinking => match key.code {
                    KeyCode::Up => {
                        self.move_thinking_selection(-1);
                        return;
                    }
                    KeyCode::Down => {
                        self.move_thinking_selection(1);
                        return;
                    }
                    KeyCode::Enter => {
                        self.open_thinking_detail();
                        return;
                    }
                    KeyCode::PageUp => {
                        self.scroll_focused_pane(true, 10);
                        return;
                    }
                    KeyCode::PageDown => {
                        self.scroll_focused_pane(false, 10);
                        return;
                    }
                    _ => {}
                },
                PaneFocus::Tools => match key.code {
                    KeyCode::Up => {
                        self.move_tool_selection(-1);
                        return;
                    }
                    KeyCode::Down => {
                        self.move_tool_selection(1);
                        return;
                    }
                    KeyCode::Enter => {
                        self.open_tool_detail();
                        return;
                    }
                    KeyCode::PageUp => {
                        self.scroll_focused_pane(true, 10);
                        return;
                    }
                    KeyCode::PageDown => {
                        self.scroll_focused_pane(false, 10);
                        return;
                    }
                    _ => {}
                },
                PaneFocus::Results => match key.code {
                    KeyCode::Up => {
                        self.scroll_focused_pane(true, PANE_SCROLL_STEP);
                        return;
                    }
                    KeyCode::Down => {
                        self.scroll_focused_pane(false, PANE_SCROLL_STEP);
                        return;
                    }
                    _ => {}
                },
                PaneFocus::Terminal => {}
                PaneFocus::Input => {}
            }
        }
        // 中文/日文/韩文等 IME 提交的非 ASCII 字符：无论终端是否附加 Ctrl/Alt 修饰都直接作为文本插入，
        // 避免输入法在 raw mode 下被当作组合快捷键丢弃。
        if let KeyCode::Char(c) = key.code
            && !c.is_ascii()
        {
            if self.pane_focus == PaneFocus::Terminal {
                self.handle_terminal_key(key);
            } else {
                self.pane_focus = PaneFocus::Input;
                self.editor.insert_char(c);
                self.menu_selected = 0;
            }
            return;
        }
        // 焦点在系统终端：所有按键交给 PTY 中的真实 Shell。
        if self.pane_focus == PaneFocus::Terminal {
            self.handle_terminal_key(key);
            return;
        }
        // 输入编辑键：焦点回到输入框
        if !ctrl
            && !alt
            && !shift
            && matches!(
                key.code,
                KeyCode::Char(_)
                    | KeyCode::Enter
                    | KeyCode::Tab
                    | KeyCode::Backspace
                    | KeyCode::Delete
                    | KeyCode::Left
                    | KeyCode::Right
            )
        {
            self.pane_focus = PaneFocus::Input;
        }
        match key.code {
            KeyCode::Enter => {
                if shift {
                    self.editor.insert_newline();
                    self.menu_selected = 0;
                } else if !alt {
                    self.handle_enter();
                }
            }
            KeyCode::Char('j') if ctrl => {
                self.editor.insert_newline();
                self.menu_selected = 0;
            }
            KeyCode::Char('c') if ctrl => self.handle_ctrl_c(),
            KeyCode::Char('q') if ctrl => {
                self.toast(ToastLevel::Info, "退出快捷键已禁用：请在命令行输入 /quit 退出 RMAT");
            }
            KeyCode::Char('n') if ctrl => self.new_session(),
            KeyCode::Char('d') if ctrl => {
                if self.editor.is_empty() {
                    self.toast(ToastLevel::Info, "退出快捷键已禁用：请在命令行输入 /quit 退出 RMAT");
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
            KeyCode::Left => self.editor.move_left(),
            KeyCode::Right => self.editor.move_right(),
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
                if self.input_fullscreen && self.pane_focus == PaneFocus::Input && !ctrl {
                    self.scroll_input_view(true, 8);
                } else if ctrl {
                    self.think_scroll = self.think_scroll.saturating_add(10).min(1_000_000);
                } else {
                    self.scroll_up(10);
                }
            }
            KeyCode::PageDown => {
                if self.input_fullscreen && self.pane_focus == PaneFocus::Input && !ctrl {
                    self.scroll_input_view(false, 8);
                } else if ctrl {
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
        if raw.trim().is_empty() {
            return;
        }
        // 模型思考/执行期间，或队列尚未清空时：新需求追加到队列尾部，按顺序自动执行。
        if self.active_generating() || !self.queue.is_empty() {
            let raw = self.editor.take();
            self.push_history(&raw);
            self.menu_selected = 0;
            let attachments = std::mem::take(&mut self.pending_attachments);
            self.enqueue_request_with_attachments(raw.trim().to_string(), attachments);
            return;
        }
        let raw = self.editor.take();
        self.push_history(&raw);
        self.menu_selected = 0;
        self.scroll = 0;
        self.think_scroll = 0;
        self.tool_scroll = 0;
        let text = raw.trim().to_string();
        let sent = match &self.backend {
            BackendKind::Dsh => self.send_dsh(text),
            BackendKind::Strata | BackendKind::Provider(_) => self.send_openai_like(text),
        };
        if !sent {
            // 发送失败（如 DSH 未登录/提供方不可用）时恢复输入，避免用户内容丢失。
            self.editor.set_text(raw);
            self.menu_selected = 0;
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
        // 命令菜单可见时，↑↓ 用于上下选择命令；否则移动多行输入光标。
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() {
            if self.menu_selected > 0 {
                self.menu_selected -= 1;
            } else {
                self.menu_selected = matches.len().saturating_sub(1);
            }
            return;
        }
        if !self.editor.is_empty() {
            self.editor.move_up();
        }
    }

    pub(crate) fn handle_editor_down(&mut self) {
        let matches = command_matches(&self.editor.text);
        if !matches.is_empty() {
            if self.menu_selected + 1 < matches.len() {
                self.menu_selected += 1;
            } else {
                self.menu_selected = 0;
            }
            return;
        }
        if !self.editor.is_empty() {
            self.editor.move_down();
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
            return;
        }
        if !self.editor.is_empty() {
            self.editor.clear();
            self.menu_selected = 0;
            return;
        }
        self.toast(ToastLevel::Info, "Ctrl+C 不再退出 RMAT：请在命令行输入 /quit 退出");
    }

    // ───────────────────────────── 退出确认弹层 ─────────────────────────────

    pub(crate) fn handle_quit_key(&mut self, key: KeyEvent) {
        if self.quit_waiting {
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.quit_confirm_choice(2),
            KeyCode::Char('c') if ctrl => self.quit_confirm_choice(2),
            KeyCode::Up | KeyCode::Char('k') => {
                self.quit_selected = (self.quit_selected + 2) % 3;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.quit_selected = (self.quit_selected + 1) % 3;
            }
            KeyCode::Char('1') => self.quit_confirm_choice(0),
            KeyCode::Char('2') => self.quit_confirm_choice(1),
            KeyCode::Char('3') => self.quit_confirm_choice(2),
            KeyCode::Enter => self.quit_confirm_choice(self.quit_selected),
            _ => {}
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
                    self.login_form.error = None;
                    if !self.services_return_from_pending() {
                        self.overlay = None;
                    }
                }
            }
            KeyCode::Char('c') if ctrl => {
                if !self.login_form.submitting {
                    self.login_form.error = None;
                    if !self.services_return_from_pending() {
                        self.overlay = None;
                    }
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
            KeyCode::Char('l') if ctrl => self.submit_local_dsh_login(),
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
            KeyCode::Char('p') | KeyCode::Char('P') => self.open_project_overlay(),
            KeyCode::Char('x') => self.request_delete_selected_history(),
            KeyCode::Char('X') => self.request_delete_project_from_history(),
            _ => {}
        }
    }

    pub(crate) fn handle_projects_key(&mut self, key: KeyEvent) {
        if self.projects_editor.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.projects_editor = None;
                }
                KeyCode::Enter => self.save_project_edit(),
                _ => {
                    if let Some(ed) = self.projects_editor.as_mut() {
                        let _ = edit_buffer(ed, key, false);
                    }
                }
            }
            return;
        }
        let len = self.project_entries.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.projects_editor = None;
                self.overlay = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.projects_selected = self.projects_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.projects_selected = (self.projects_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => self.projects_selected = self.projects_selected.saturating_sub(8),
            KeyCode::PageDown => self.projects_selected = (self.projects_selected + 8).min(len - 1),
            KeyCode::Home => self.projects_selected = 0,
            KeyCode::End => self.projects_selected = len - 1,
            KeyCode::Enter => self.open_selected_project_sessions(),
            KeyCode::Char('e') | KeyCode::Char('E') => self.open_project_edit(),
            KeyCode::Char('s') | KeyCode::Char('S') => self.apply_selected_project_as_current(),
            KeyCode::Char('x') | KeyCode::Char('X') => self.request_delete_project_selected(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_local_sessions();
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.spawn_refresh_dsh_sessions();
                }
                self.refresh_projects_view();
                self.toast(ToastLevel::Info, "正在刷新项目会话列表…");
            }
            _ => {}
        }
    }

    pub(crate) fn scroll_focused_pane(&mut self, up: bool, step: usize) {
        match self.pane_focus {
            PaneFocus::Results => {
                if up {
                    self.scroll_up(step);
                } else {
                    self.scroll_down(step);
                }
            }
            PaneFocus::Thinking => {
                if up {
                    self.think_scroll = self.think_scroll.saturating_add(step).min(1_000_000);
                } else {
                    self.think_scroll = self.think_scroll.saturating_sub(step);
                }
            }
            PaneFocus::Tools => {
                if up {
                    self.tool_scroll = self.tool_scroll.saturating_add(step).min(self.tool_scroll_max);
                } else {
                    self.tool_scroll = self.tool_scroll.saturating_sub(step);
                }
            }
            PaneFocus::Terminal => {
                self.terminal.scroll_by(up, step);
            }
            PaneFocus::Input => {}
        }
    }

    fn is_valid_history_command(text: &str) -> bool {
        let trimmed = text.trim();
        let Some(rest) = trimmed.strip_prefix('/') else {
            return false;
        };
        let name = rest.split_whitespace().next().unwrap_or("");
        !name.is_empty() && find_command(name).is_some()
    }

    fn is_history_input_record(text: &str) -> bool {
        let trimmed = text.trim();
        !trimmed.is_empty() && !trimmed.starts_with('/')
    }

    /// 历史输入记录：仅用户输入文本（普通消息/多行输入），不包含任何斜杠命令。
    pub(crate) fn history_input_records(&self) -> Vec<String> {
        self.editor.history.iter().filter(|text| Self::is_history_input_record(text)).cloned().collect()
    }

    /// 历史有效命令：仅以 / 开头且已注册的有效斜杠命令，不包含历史需求文本。
    pub(crate) fn valid_history_commands(&self) -> Vec<String> {
        self.editor.history.iter().filter(|text| Self::is_valid_history_command(text)).cloned().collect()
    }

    pub(crate) fn open_recent_commands_overlay(&mut self) {
        self.refresh_input_history_from_disk();
        let entries = self.valid_history_commands();
        if entries.is_empty() {
            self.toast(ToastLevel::Info, "暂无历史有效命令");
            return;
        }
        self.recent_commands_selected = entries.len() - 1;
        self.recent_commands_entries = entries;
        self.overlay = Some(OverlayKind::RecentCommands);
        self.pane_focus = PaneFocus::Input;
    }

    pub(crate) fn handle_recent_commands_key(&mut self, key: KeyEvent) {
        let len = self.recent_commands_entries.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
                self.pane_focus = PaneFocus::Input;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.recent_commands_selected = self.recent_commands_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.recent_commands_selected = (self.recent_commands_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => {
                self.recent_commands_selected = self.recent_commands_selected.saturating_sub(8);
            }
            KeyCode::PageDown => {
                self.recent_commands_selected = (self.recent_commands_selected + 8).min(len - 1);
            }
            KeyCode::Home => self.recent_commands_selected = 0,
            KeyCode::End => self.recent_commands_selected = len - 1,
            KeyCode::Enter => {
                let Some(cmd) = self.recent_commands_entries.get(self.recent_commands_selected).cloned()
                else {
                    return;
                };
                self.overlay = None;
                self.pane_focus = PaneFocus::Input;
                self.editor.set_text(cmd);
                self.reset_input_scroll();
                self.menu_selected = 0;
                self.handle_enter();
            }
            _ => {}
        }
    }

    pub(crate) fn open_staged_attachments_overlay(&mut self) {
        self.staged_selected = 0;
        self.pane_focus = PaneFocus::Input;
        self.overlay = Some(OverlayKind::StagedAttachments);
    }

    pub(crate) fn handle_staged_attachments_key(&mut self, key: KeyEvent) {
        let len = self.pending_attachments.len();
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                self.overlay = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if len > 0 {
                    self.staged_selected =
                        if self.staged_selected == 0 { len - 1 } else { self.staged_selected - 1 };
                }
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                if len > 0 {
                    self.staged_selected = (self.staged_selected + 1) % len;
                }
            }
            KeyCode::Home => self.staged_selected = 0,
            KeyCode::End => {
                if len > 0 {
                    self.staged_selected = len - 1;
                }
            }
            KeyCode::Delete
            | KeyCode::Backspace
            | KeyCode::Char('x')
            | KeyCode::Char('X')
            | KeyCode::Char('d')
            | KeyCode::Char('D') => self.remove_selected_staged_attachment(),
            KeyCode::Char('c') | KeyCode::Char('C') => self.clear_staged_attachments(),
            _ => {}
        }
    }

    pub(crate) fn remove_selected_staged_attachment(&mut self) {
        if self.pending_attachments.is_empty() {
            self.toast(ToastLevel::Info, "暂存附件列表为空：没有可删除的附件");
            return;
        }
        let idx = self.staged_selected.min(self.pending_attachments.len() - 1);
        let removed = self.pending_attachments.remove(idx);
        if self.pending_attachments.is_empty() {
            self.staged_selected = 0;
        } else if self.staged_selected >= self.pending_attachments.len() {
            self.staged_selected = self.pending_attachments.len() - 1;
        }
        self.toast(
            ToastLevel::Success,
            format!(
                "已移除暂存附件：{}（剩余 {} 个；Alt+U 可再次查看）",
                removed.name,
                self.pending_attachments.len()
            ),
        );
    }

    pub(crate) fn clear_staged_attachments(&mut self) {
        if self.pending_attachments.is_empty() {
            self.toast(ToastLevel::Info, "暂存附件列表已为空");
            return;
        }
        let count = self.pending_attachments.len();
        self.pending_attachments.clear();
        self.staged_selected = 0;
        self.toast(ToastLevel::Info, format!("已清空 {count} 个暂存附件"));
    }

    pub(crate) fn open_upload_picker_overlay(&mut self) {
        self.upload_picker_selected = 0;
        self.pane_focus = PaneFocus::Input;
        self.overlay = Some(OverlayKind::UploadPicker);
    }

    pub(crate) fn open_attach_path_overlay(&mut self, kind: AttachmentKind) {
        self.attach_path_kind = Some(kind);
        self.attach_path_editor = InputEditor::new(Vec::new());
        self.pane_focus = PaneFocus::Input;
        self.overlay = Some(OverlayKind::AttachPath);
    }

    pub(crate) fn handle_upload_picker_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.upload_picker_selected = (self.upload_picker_selected + 2) % 3;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.upload_picker_selected = (self.upload_picker_selected + 1) % 3;
            }
            KeyCode::Char('1') => self.open_attach_path_overlay(AttachmentKind::File),
            KeyCode::Char('2') => self.open_attach_path_overlay(AttachmentKind::Image),
            KeyCode::Char('3') => self.open_attach_path_overlay(AttachmentKind::Audio),
            KeyCode::Enter => {
                let kind = match self.upload_picker_selected {
                    0 => AttachmentKind::File,
                    1 => AttachmentKind::Image,
                    _ => AttachmentKind::Audio,
                };
                self.open_attach_path_overlay(kind);
            }
            _ => {}
        }
    }

    pub(crate) fn handle_attach_path_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
                self.attach_path_kind = None;
                self.attach_path_editor.clear();
            }
            KeyCode::Enter if !shift && !alt => self.submit_attach_paths(),
            KeyCode::Enter => {
                self.attach_path_editor.insert_newline();
            }
            KeyCode::Backspace => {
                self.attach_path_editor.backspace();
            }
            KeyCode::Delete => {
                self.attach_path_editor.delete();
            }
            KeyCode::Left => {
                self.attach_path_editor.move_left();
            }
            KeyCode::Right => {
                self.attach_path_editor.move_right();
            }
            KeyCode::Home => {
                self.attach_path_editor.home();
            }
            KeyCode::End => {
                self.attach_path_editor.end();
            }
            KeyCode::Up => {
                self.attach_path_editor.move_up();
            }
            KeyCode::Down => {
                self.attach_path_editor.move_down();
            }
            KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
                'u' => {
                    self.attach_path_editor.kill_to_start();
                }
                'k' => {
                    self.attach_path_editor.kill_to_end();
                }
                'w' => {
                    self.attach_path_editor.delete_word_back();
                }
                'a' => {
                    self.attach_path_editor.home();
                }
                'e' => {
                    self.attach_path_editor.end();
                }
                'c' => {
                    self.attach_path_editor.clear();
                }
                _ => {}
            },
            KeyCode::Char(c) if !alt => {
                self.attach_path_editor.insert_char(c);
            }
            _ => {}
        }
    }

    pub(crate) fn open_input_history_overlay(&mut self) {
        self.refresh_input_history_from_disk();
        let entries = self.history_input_records();
        if entries.is_empty() {
            self.toast(ToastLevel::Info, "暂无历史输入记录（不包含斜杠命令）");
            return;
        }
        self.input_history_entries = entries;
        self.input_history_selected = 0;
        self.input_history_scroll = 0;
        self.input_history_preview_scroll = 0;
        self.overlay = Some(OverlayKind::InputHistory);
        self.pane_focus = PaneFocus::Input;
    }

    fn history_entry_at(&self, display_index: usize) -> Option<&str> {
        let len = self.input_history_entries.len();
        if display_index >= len {
            return None;
        }
        self.input_history_entries.get(len - 1 - display_index).map(String::as_str)
    }

    pub(crate) fn handle_input_history_key(&mut self, key: KeyEvent) {
        let len = self.input_history_entries.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
                self.pane_focus = PaneFocus::Input;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.input_history_selected = self.input_history_selected.saturating_sub(1);
                self.input_history_preview_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.input_history_selected = (self.input_history_selected + 1).min(len - 1);
                self.input_history_preview_scroll = 0;
            }
            KeyCode::PageUp => {
                self.input_history_preview_scroll = self.input_history_preview_scroll.saturating_sub(8);
            }
            KeyCode::PageDown => {
                self.input_history_preview_scroll = self.input_history_preview_scroll.saturating_add(8);
            }
            KeyCode::Home => {
                self.input_history_selected = 0;
                self.input_history_preview_scroll = 0;
            }
            KeyCode::End => {
                self.input_history_selected = len - 1;
                self.input_history_preview_scroll = 0;
            }
            KeyCode::Enter => {
                if let Some(text) =
                    self.history_entry_at(self.input_history_selected).map(ToString::to_string)
                {
                    self.editor.set_text(text);
                    self.reset_input_scroll();
                    self.menu_selected = 0;
                    self.overlay = None;
                    self.pane_focus = PaneFocus::Input;
                    self.toast(ToastLevel::Info, "已把选中的历史命令写入输入框");
                }
            }
            _ => {}
        }
    }

    pub(crate) fn open_commands_overlay(&mut self) {
        self.commands_selected = 0;
        self.commands_scroll = 0;
        self.overlay = Some(OverlayKind::Commands);
    }

    pub(crate) fn handle_commands_key(&mut self, key: KeyEvent) {
        let len = COMMANDS.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
                self.pane_focus = PaneFocus::Input;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.commands_selected = self.commands_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.commands_selected = (self.commands_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => self.commands_selected = self.commands_selected.saturating_sub(8),
            KeyCode::PageDown => self.commands_selected = (self.commands_selected + 8).min(len - 1),
            KeyCode::Home => self.commands_selected = 0,
            KeyCode::End => self.commands_selected = len - 1,
            KeyCode::Enter => {
                if let Some(cmd) = COMMANDS.get(self.commands_selected) {
                    let name = cmd.name;
                    self.overlay = None;
                    self.editor.clear();
                    self.menu_selected = 0;
                    self.pane_focus = PaneFocus::Input;
                    self.push_history(&format!("/{name}"));
                    self.execute_command(name, "");
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_rounds_key(&mut self, key: KeyEvent) {
        let len = self.rounds_entries.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.rounds_selected = self.rounds_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.rounds_selected = (self.rounds_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => self.rounds_selected = self.rounds_selected.saturating_sub(6),
            KeyCode::PageDown => self.rounds_selected = (self.rounds_selected + 6).min(len - 1),
            KeyCode::Home => self.rounds_selected = 0,
            KeyCode::End => self.rounds_selected = len - 1,
            KeyCode::Enter => self.apply_rounds_selection(),
            _ => {}
        }
    }

    pub(crate) fn handle_models_key(&mut self, key: KeyEvent) {
        if self.picker_focus_services {
            let len = self.local_services.len().max(1);
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
                KeyCode::Tab | KeyCode::BackTab => {
                    self.picker_focus_services = false;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.local_service_selected = self.local_service_selected.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.local_service_selected = (self.local_service_selected + 1).min(len - 1);
                }
                KeyCode::PageUp => {
                    self.local_service_selected = self.local_service_selected.saturating_sub(5);
                }
                KeyCode::PageDown => {
                    self.local_service_selected = (self.local_service_selected + 5).min(len - 1);
                }
                KeyCode::Home => self.local_service_selected = 0,
                KeyCode::End => self.local_service_selected = len - 1,
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.open_local_service_action(LocalServiceAction::Start);
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    self.open_local_service_action(LocalServiceAction::Stop);
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    self.open_local_service_action(LocalServiceAction::Restart);
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    self.open_local_service_action(LocalServiceAction::Verify);
                }
                KeyCode::Char('e') | KeyCode::Char('E') => self.open_local_service_editor(),
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.refresh_local_services();
                    self.spawn_providers_discover();
                    if !self.strata_probing && !self.strata_busy {
                        self.spawn_strata_probe();
                    }
                    self.refresh_picker_after_services_change();
                    self.toast(ToastLevel::Info, "正在检查系统已配置/检测到的本地模型服务…");
                }
                KeyCode::Enter => {
                    let running = self.selected_local_service().is_some_and(|s| s.running);
                    if running {
                        self.open_local_service_action(LocalServiceAction::Stop);
                    } else {
                        self.open_local_service_action(LocalServiceAction::Start);
                    }
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => self.picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => self.picker_move(1),
            KeyCode::PageUp => self.picker_move(-8),
            KeyCode::PageDown => self.picker_move(8),
            KeyCode::Left | KeyCode::Char('h') => self.picker_cycle_effort(-1),
            KeyCode::Right | KeyCode::Char('l') => self.picker_cycle_effort(1),
            KeyCode::Tab | KeyCode::BackTab => self.picker_focus_services = true,
            KeyCode::Enter => self.apply_picker_selection(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_local_services();
                self.spawn_providers_discover();
                self.refresh_picker_after_services_change();
                self.toast(ToastLevel::Info, "正在刷新本地服务与全部模型…");
            }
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
                if self.backend == BackendKind::Dsh {
                    self.new_session();
                } else {
                    self.overlay = None;
                    self.new_dsh_session();
                }
            }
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
            KeyCode::Left | KeyCode::Char('h') if self.params_selected <= 6 => {
                self.adjust_param_row(self.params_selected, -1, false);
            }
            KeyCode::Right | KeyCode::Char('l') if self.params_selected <= 6 => {
                self.adjust_param_row(self.params_selected, 1, false);
            }
            KeyCode::PageUp if self.params_selected <= 6 => {
                self.adjust_param_row(self.params_selected, -1, true);
            }
            KeyCode::PageDown if self.params_selected <= 6 => {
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
            (2, false) => p.max_tokens = 64,
            (2, true) => p.max_tokens = 65_536,
            (3, false) => p.context_budget = 1024,
            (3, true) => p.context_budget = 524_288,
            (4, false) => p.top_k = 0,
            (4, true) => p.top_k = 64,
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
        let len = self.usage_models.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.usage_selected = self.usage_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.usage_selected = (self.usage_selected + 1).min(len - 1);
            }
            KeyCode::PageUp => self.usage_selected = self.usage_selected.saturating_sub(6),
            KeyCode::PageDown => self.usage_selected = (self.usage_selected + 6).min(len - 1),
            KeyCode::Home => self.usage_selected = 0,
            KeyCode::End => self.usage_selected = len - 1,
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_usage_models();
                self.refresh_usage_data();
                self.refresh_usage_snapshot();
                self.toast(ToastLevel::Info, "已刷新全部本地/在线模型用量与余额快照…");
            }
            _ => {}
        }
    }

    pub(crate) fn handle_backends_key(&mut self, key: KeyEvent) {
        let selectable = |entries: &[BackendEntry], from: usize, delta: isize| -> usize {
            if entries.is_empty() {
                return 0;
            }
            let mut idx = from.min(entries.len() - 1) as isize;
            let step = if delta < 0 { -1 } else { 1 };
            let mut remaining = delta.abs().max(1);
            while remaining > 0 {
                let mut next = idx + step;
                let mut found = None;
                while next >= 0 && (next as usize) < entries.len() {
                    if !entries[next as usize].header {
                        found = Some(next);
                        break;
                    }
                    next += step;
                }
                match found {
                    Some(n) => {
                        idx = n;
                        remaining -= 1;
                    }
                    None => break,
                }
            }
            idx.max(0) as usize
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.backend_selected = selectable(&self.backend_entries, self.backend_selected, -1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.backend_selected = selectable(&self.backend_entries, self.backend_selected, 1);
            }
            KeyCode::PageUp => {
                self.backend_selected = selectable(&self.backend_entries, self.backend_selected, -5);
            }
            KeyCode::PageDown => {
                self.backend_selected = selectable(&self.backend_entries, self.backend_selected, 5);
            }
            KeyCode::Home => {
                self.backend_selected = self.backend_entries.iter().position(|e| !e.header).unwrap_or(0);
            }
            KeyCode::End => {
                self.backend_selected = self.backend_entries.iter().rposition(|e| !e.header).unwrap_or(0);
            }
            KeyCode::Enter => {
                let Some(entry) = self.backend_entries.get(self.backend_selected).cloned() else {
                    return;
                };
                if entry.header {
                    return;
                }
                match entry.action {
                    BackendAction::DeepSeekApiKey => {
                        self.overlay = None;
                        self.open_deepseek_key_setup();
                    }
                    BackendAction::DeepSeekAccount => {
                        self.start_account_web_login();
                    }
                    BackendAction::Switch => {
                        self.overlay = None;
                        let _ = self.switch_backend_internal(entry.kind);
                    }
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.overlay = None;
                self.open_deepseek_key_setup();
            }
            KeyCode::Char('w') | KeyCode::Char('W') => {
                self.start_account_web_login();
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.spawn_strata_probe();
                self.spawn_providers_discover();
                self.rebuild_backend_entries();
                self.toast(ToastLevel::Info, "正在重新探测本地 Strata 与在线/本地模型提供方…");
            }
            _ => {}
        }
    }

    // ───────────────────────────── 权限弹层 ─────────────────────────────

    pub(crate) fn handle_permissions_key(&mut self, key: KeyEvent) {
        if self.permissions_editor.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.permissions_editor = None;
                }
                KeyCode::Enter => {
                    self.save_permission_workspace_edit();
                }
                _ => {
                    if let Some(ed) = self.permissions_editor.as_mut() {
                        let _ = edit_buffer(ed, key, false);
                    }
                }
            }
            return;
        }
        let rows = perm::PERMISSION_ROWS;
        let model_len = self.permission_models.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.permissions_editor = None;
                self.overlay = None;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.permissions_focus_list = !self.permissions_focus_list;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.permissions_focus_list {
                    self.permissions_model_selected = self.permissions_model_selected.saturating_sub(1);
                    self.permissions_selected = 0;
                } else {
                    self.permissions_selected = self.permissions_selected.saturating_sub(1);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.permissions_focus_list {
                    self.permissions_model_selected =
                        (self.permissions_model_selected + 1).min(model_len - 1);
                    self.permissions_selected = 0;
                } else {
                    self.permissions_selected = (self.permissions_selected + 1).min(rows - 1);
                }
            }
            KeyCode::PageUp => {
                if self.permissions_focus_list {
                    self.permissions_model_selected = self.permissions_model_selected.saturating_sub(6);
                } else {
                    self.permissions_selected = self.permissions_selected.saturating_sub(4);
                }
            }
            KeyCode::PageDown => {
                if self.permissions_focus_list {
                    self.permissions_model_selected =
                        (self.permissions_model_selected + 6).min(model_len - 1);
                } else {
                    self.permissions_selected = (self.permissions_selected + 4).min(rows - 1);
                }
            }
            KeyCode::Home => {
                if self.permissions_focus_list {
                    self.permissions_model_selected = 0;
                } else {
                    self.permissions_selected = 0;
                }
            }
            KeyCode::End => {
                if self.permissions_focus_list {
                    self.permissions_model_selected = model_len - 1;
                } else {
                    self.permissions_selected = rows - 1;
                }
            }
            KeyCode::Enter if self.permissions_focus_list => {
                self.permissions_focus_list = false;
                self.permissions_selected = 0;
            }
            KeyCode::Right if self.permissions_focus_list => {
                self.permissions_focus_list = false;
                self.permissions_selected = 0;
            }
            KeyCode::Left | KeyCode::Char('h')
                if !self.permissions_focus_list && self.permissions_selected <= 5 =>
            {
                self.adjust_permission_row(self.permissions_selected, -1);
            }
            KeyCode::Right | KeyCode::Char('l')
                if !self.permissions_focus_list && self.permissions_selected <= 5 =>
            {
                self.adjust_permission_row(self.permissions_selected, 1);
            }
            KeyCode::Enter | KeyCode::Char(' ') if !self.permissions_focus_list => {
                if self.permissions_selected == 6 {
                    self.start_permission_workspace_edit();
                } else {
                    self.adjust_permission_row(self.permissions_selected, 1);
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => self.toggle_local_network_from_ui(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_permission_models();
                if self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected) {
                    if self.dsh_permission_catalog.is_none() {
                        self.spawn_fetch_permission_catalog();
                    }
                    self.spawn_refresh_dsh_sessions();
                    self.toast(ToastLevel::Info, "正在刷新全部模型列表与 DSH 权限目录…");
                } else {
                    self.toast(ToastLevel::Info, "正在刷新全部检测到的模型列表…");
                }
            }
            _ => {}
        }
    }

    // ───────────────────────────── 队列弹层 ─────────────────────────────

    pub(crate) fn handle_queue_key(&mut self, key: KeyEvent) {
        if self.queue_editor.is_some() {
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            let alt = key.modifiers.contains(KeyModifiers::ALT);
            match key.code {
                KeyCode::Esc => self.queue_cancel_edit(),
                KeyCode::Enter if shift || alt => {
                    if let Some(state) = self.queue_editor.as_mut() {
                        state.editor.insert_newline();
                    }
                }
                KeyCode::Enter => self.queue_save_edit(),
                KeyCode::Up | KeyCode::Down => {}
                _ => {
                    if let Some(state) = self.queue_editor.as_mut() {
                        let _ = edit_buffer(&mut state.editor, key, true);
                    }
                }
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.queue_editor = None;
                self.overlay = None;
            }
            KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) => self.queue_move_selected(-1),
            KeyCode::Down if key.modifiers.contains(KeyModifiers::SHIFT) => self.queue_move_selected(1),
            KeyCode::Up | KeyCode::Char('k') => self.queue_select_delta(-1),
            KeyCode::Down | KeyCode::Char('j') => self.queue_select_delta(1),
            KeyCode::PageUp => self.queue_select_delta(-5),
            KeyCode::PageDown => self.queue_select_delta(5),
            KeyCode::Home => self.queue_selected = 0,
            KeyCode::End => {
                if !self.queue.is_empty() {
                    self.queue_selected = self.queue.len() - 1;
                }
            }
            KeyCode::Char('K') => self.queue_move_selected(-1),
            KeyCode::Char('J') => self.queue_move_selected(1),
            KeyCode::Enter | KeyCode::Char('e') | KeyCode::Char('E') => {
                self.queue_start_edit_selected();
            }
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('d') | KeyCode::Char('D') => {
                self.queue_delete_selected();
                if self.queue.is_empty() {
                    self.overlay = None;
                    self.queue_editor = None;
                }
            }
            KeyCode::Char('p') | KeyCode::Char('P') => self.queue_toggle_pause(),
            KeyCode::Char('r') | KeyCode::Char('R') => self.queue_resume_now(),
            _ => {}
        }
    }

    // ───────────────────────────── 审批确认弹层 ─────────────────────────────

    pub(crate) fn handle_confirm_key(&mut self, key: KeyEvent) {
        if self.confirm_mode == ConfirmMode::Supplement {
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            let alt = key.modifiers.contains(KeyModifiers::ALT);
            match key.code {
                KeyCode::Esc => {
                    self.confirm_mode = ConfirmMode::Menu;
                    self.confirm_editor.clear();
                    self.confirm_selected = 2;
                }
                KeyCode::Enter if shift || alt => {
                    self.confirm_editor.insert_newline();
                }
                KeyCode::Enter => self.submit_approval_supplement(),
                KeyCode::Up | KeyCode::Down => {}
                _ => {
                    let _ = edit_buffer(&mut self.confirm_editor, key, true);
                }
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.resolve_front_approval(false),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.resolve_front_approval(false)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.confirm_selected = (self.confirm_selected + 2) % 3;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.confirm_selected = (self.confirm_selected + 1) % 3;
            }
            KeyCode::Char('1') | KeyCode::Char('y') | KeyCode::Char('Y') => self.resolve_front_approval(true),
            KeyCode::Char('2') | KeyCode::Char('n') | KeyCode::Char('N') => {
                self.resolve_front_approval(false)
            }
            KeyCode::Char('3') => {
                self.confirm_selected = 2;
                self.confirm_mode = ConfirmMode::Supplement;
                self.confirm_editor = InputEditor::new(Vec::new());
            }
            KeyCode::Enter => match self.confirm_selected {
                0 => self.resolve_front_approval(true),
                1 => self.resolve_front_approval(false),
                _ => {
                    self.confirm_mode = ConfirmMode::Supplement;
                    self.confirm_editor = InputEditor::new(Vec::new());
                }
            },
            _ => {}
        }
    }

    // ───────────────────────────── 重命名弹层 ─────────────────────────────

    pub(crate) fn handle_rename_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
            }
            KeyCode::Enter => {
                if !key.modifiers.contains(KeyModifiers::SHIFT) && !key.modifiers.contains(KeyModifiers::ALT)
                {
                    self.submit_rename();
                }
            }
            _ => {
                let _ = edit_buffer(&mut self.rename_editor, key, false);
            }
        }
    }

    // ───────────────────────────── 保存聊天记录弹层 ─────────────────────────────

    pub(crate) fn handle_save_key(&mut self, key: KeyEvent) {
        let Some(focus) = self.save_state.as_ref().map(|s| s.focus) else {
            self.overlay = None;
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.save_state = None;
                self.overlay = None;
            }
            KeyCode::Char('s') | KeyCode::Char('S') if ctrl => self.submit_save_overlay(),
            KeyCode::Tab | KeyCode::Down => {
                if let Some(state) = self.save_state.as_mut() {
                    state.focus = (state.focus + 1) % 4;
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(state) = self.save_state.as_mut() {
                    state.focus = (state.focus + 3) % 4;
                }
            }
            KeyCode::Enter => match focus {
                1 => {
                    if let Some(state) = self.save_state.as_mut() {
                        state.include_reasoning = !state.include_reasoning;
                    }
                }
                2 => {
                    if let Some(state) = self.save_state.as_mut() {
                        state.include_tools = !state.include_tools;
                    }
                }
                _ => self.submit_save_overlay(),
            },
            KeyCode::Char(' ') if focus == 1 => {
                if let Some(state) = self.save_state.as_mut() {
                    state.include_reasoning = !state.include_reasoning;
                }
            }
            KeyCode::Char(' ') if focus == 2 => {
                if let Some(state) = self.save_state.as_mut() {
                    state.include_tools = !state.include_tools;
                }
            }
            _ => {
                if focus == 0
                    && let Some(state) = self.save_state.as_mut()
                {
                    let _ = edit_buffer(&mut state.path, key, false);
                }
            }
        }
    }
}

/// 输入缓冲区通用编辑（不处理 Enter/Esc 与上下选择等弹层语义）。
pub(crate) fn edit_buffer(editor: &mut InputEditor, key: KeyEvent, allow_newline: bool) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char('j') if ctrl && allow_newline => {
            editor.insert_newline();
            true
        }
        KeyCode::Char('a') if ctrl => {
            editor.home();
            true
        }
        KeyCode::Char('e') if ctrl => {
            editor.end();
            true
        }
        KeyCode::Char('u') if ctrl => {
            editor.kill_to_start();
            true
        }
        KeyCode::Char('k') if ctrl => {
            editor.kill_to_end();
            true
        }
        KeyCode::Char('w') if ctrl => {
            editor.delete_word_back();
            true
        }
        KeyCode::Char('h') if ctrl => {
            editor.backspace();
            true
        }
        KeyCode::Char(c) if !ctrl && !alt => {
            editor.insert_char(c);
            true
        }
        KeyCode::Backspace => {
            editor.backspace();
            true
        }
        KeyCode::Delete => {
            editor.delete();
            true
        }
        KeyCode::Left => {
            editor.move_left();
            true
        }
        KeyCode::Right => {
            editor.move_right();
            true
        }
        KeyCode::Home => {
            editor.home();
            true
        }
        KeyCode::End => {
            editor.end();
            true
        }
        _ => false,
    }
}
