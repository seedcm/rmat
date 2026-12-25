//! F12 系统设置：语言、主题配色、插件（MCP）、F1–F12 快捷键、截断信息滚动开关。
//! 所有更改立即写回默认配置目录 config.toml（Config::save）。

use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub const SETTINGS_FIXED_ROWS: usize = 3;

impl App {
    pub(crate) fn is_english(&self) -> bool {
        self.config.ui.language.eq_ignore_ascii_case("en-US")
    }

    pub(crate) fn settings_plugin_count(&self) -> usize {
        self.config.mcp_servers.len()
    }

    pub(crate) fn settings_shortcut_start(&self) -> usize {
        SETTINGS_FIXED_ROWS + self.settings_plugin_count()
    }

    pub(crate) fn settings_row_count(&self) -> usize {
        SETTINGS_FIXED_ROWS + self.settings_plugin_count() + 12
    }

    pub(crate) fn open_system_settings_overlay(&mut self) {
        self.settings_selected = self.settings_selected.min(self.settings_row_count().saturating_sub(1));
        self.settings_scroll = 0;
        self.overlay = Some(OverlayKind::SystemSettings);
    }

    pub(crate) fn handle_system_settings_key(&mut self, key: KeyEvent) {
        let rows = self.settings_row_count().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
            KeyCode::Up | KeyCode::Char('k') => {
                self.settings_selected = self.settings_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.settings_selected = (self.settings_selected + 1).min(rows - 1);
            }
            KeyCode::PageUp => {
                self.settings_selected = self.settings_selected.saturating_sub(8);
            }
            KeyCode::PageDown => {
                self.settings_selected = (self.settings_selected + 8).min(rows - 1);
            }
            KeyCode::Home => self.settings_selected = 0,
            KeyCode::End => self.settings_selected = rows - 1,
            KeyCode::Left | KeyCode::Char('h') => self.adjust_system_setting(-1),
            KeyCode::Right | KeyCode::Char('l') => self.adjust_system_setting(1),
            KeyCode::Enter | KeyCode::Char(' ') => self.adjust_system_setting(1),
            _ => {}
        }
    }

    pub(crate) fn adjust_system_setting(&mut self, delta: i32) {
        let row = self.settings_selected;
        let shortcut_start = self.settings_shortcut_start();
        let dir = if delta < 0 { -1 } else { 1 };
        if row == 0 {
            let next = if self.config.ui.language == "en-US" { "zh-CN" } else { "en-US" };
            self.config.ui.language = next.to_string();
            self.persist_config();
            let text = if next == "en-US" {
                "Language: English (saved)"
            } else {
                "系统语言：中文（已保存）"
            };
            self.toast(ToastLevel::Success, text);
            return;
        }
        if row == 1 {
            self.theme = self.theme.next();
            self.persist_config();
            let en = self.is_english();
            self.toast(
                ToastLevel::Success,
                format!(
                    "{}: {}",
                    if en { "Theme" } else { "主题配色" },
                    match self.theme {
                        ThemeKind::Aurora =>
                            if en {
                                "Aurora"
                            } else {
                                "极光"
                            },
                        ThemeKind::Ember =>
                            if en {
                                "Ember"
                            } else {
                                "余烬"
                            },
                        ThemeKind::Mono =>
                            if en {
                                "Mono"
                            } else {
                                "单色"
                            },
                    }
                ),
            );
            return;
        }
        if row == 2 {
            self.config.ui.marquee_enabled = !self.config.ui.marquee_enabled;
            self.persist_config();
            let on = self.config.ui.marquee_enabled;
            self.toast(
                ToastLevel::Success,
                if self.is_english() {
                    format!("Truncated text scrolling: {}", if on { "on" } else { "off" })
                } else {
                    format!("截断信息自动滚动：{}", if on { "开启" } else { "关闭" })
                },
            );
            return;
        }
        if row < shortcut_start {
            let idx = row - SETTINGS_FIXED_ROWS;
            if let Some(server) = self.config.mcp_servers.get_mut(idx) {
                server.enabled = !server.enabled;
                let name = server.name.clone();
                let enabled = server.enabled;
                self.persist_config();
                self.refresh_mcp_servers();
                self.toast(
                    ToastLevel::Success,
                    if self.is_english() {
                        format!("Plugin {name}: {}", if enabled { "enabled" } else { "disabled" })
                    } else {
                        format!("插件 {name}：{}", if enabled { "已启用" } else { "已禁用" })
                    },
                );
            }
            return;
        }
        let shortcut_idx = row - shortcut_start;
        if shortcut_idx >= 12 {
            return;
        }
        let actions: Vec<&str> =
            crate::config::SYSTEM_SHORTCUT_ACTIONS.iter().map(|(key, _, _)| *key).collect();
        let current = self.config.ui.shortcuts.key_action(shortcut_idx).to_string();
        let pos = actions.iter().position(|a| *a == current).unwrap_or(0) as i32;
        let len = actions.len() as i32;
        let next = actions[(((pos + dir) % len + len) % len) as usize].to_string();
        if !next.is_empty() {
            // 同一功能动作只允许绑定一个按键：自动清除旧按键，避免快捷键冲突。
            for idx in 0..12 {
                if idx != shortcut_idx
                    && self.config.ui.shortcuts.key_action(idx) == next
                    && let Some(slot) = self.config.ui.shortcuts.key_action_mut(idx)
                {
                    slot.clear();
                }
            }
        }
        if let Some(slot) = self.config.ui.shortcuts.key_action_mut(shortcut_idx) {
            *slot = next.clone();
        }
        self.persist_config();
        if self.overlay.is_some_and(|o| matches!(o, OverlayKind::SystemSettings)) {
            // 若当前打开的其它弹层与该按键旧绑定一致不受影响；仅设置弹层自身保持打开。
        }
        let en = self.is_english();
        self.toast(
            ToastLevel::Success,
            format!("F{} → {}", shortcut_idx + 1, crate::config::shortcut_action_label(&next, en)),
        );
    }

    /// 将 F1–F12 配置的动作映射到内部弹层开关类型。
    pub(crate) fn overlay_shortcut_for_action(&self, action: &str) -> Option<OverlayShortcut> {
        match action {
            "help" => Some(OverlayShortcut::Help),
            "history" => Some(OverlayShortcut::Sessions),
            "usage" => Some(OverlayShortcut::Usage),
            "models" => Some(OverlayShortcut::Models),
            "permissions" => Some(OverlayShortcut::Permissions),
            "console" => Some(OverlayShortcut::Console),
            "system_settings" => Some(OverlayShortcut::SystemSettings),
            "queue" => Some(OverlayShortcut::Queue),
            "backends" => Some(OverlayShortcut::Backends),
            "strata" => Some(OverlayShortcut::Strata),
            "dsh" => Some(OverlayShortcut::Dsh),
            "params" => Some(OverlayShortcut::Params),
            "service_settings" => Some(OverlayShortcut::Services),
            "model_sessions" => Some(OverlayShortcut::ModelSessions),
            _ => None,
        }
    }

    pub(crate) fn execute_system_action(&mut self, action: &str) {
        match action {
            "help" => self.open_help(),
            "history" => self.open_history_overlay(),
            "usage" => self.open_usage_overlay(),
            "models" => self.open_model_picker(),
            "permissions" => self.open_permissions_overlay(),
            "console" => self.open_console_overlay(),
            "system_settings" => self.open_system_settings_overlay(),
            "queue" => self.open_queue_overlay(),
            "backends" => self.open_backend_overlay(),
            "strata" => self.open_strata_overlay(),
            "dsh" => self.open_dsh_overlay_or_login(),
            "params" => self.open_params_overlay(),
            "service_settings" => self.open_services_overlay(),
            "model_sessions" => self.open_model_sessions_overlay(),
            _ => {}
        }
    }

    pub(crate) fn shortcut_key_label(&self, action: &str) -> String {
        (0..12)
            .find(|idx| self.config.ui.shortcuts.key_action(*idx) == action)
            .map(|idx| format!("F{}", idx + 1))
            .unwrap_or_else(|| "—".to_string())
    }

    pub(crate) fn function_key_action(&self, key: &KeyEvent) -> Option<String> {
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::SHIFT);
        if !plain {
            return None;
        }
        let KeyCode::F(n) = key.code else { return None };
        if !(1..=12).contains(&n) {
            return None;
        }
        Some(self.config.ui.shortcuts.key_action((n - 1) as usize).to_string())
    }
}
