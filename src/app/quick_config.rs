//! F2 快速配置：DeepSeek API Key（自动创建加密提供方并连接）与 DeepSeek 账号网页登录（复用本机 DSH）。

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::providers::{ProviderSource, probe_provider};
use crate::util::open_url;

impl App {
    pub(crate) fn open_deepseek_key_setup(&mut self) {
        self.deepseek_key_field.clear();
        self.deepseek_key_error = None;
        self.deepseek_key_submitting = false;
        self.overlay = Some(OverlayKind::DeepSeekKey);
    }

    pub(crate) fn close_deepseek_key_setup(&mut self) {
        self.deepseek_key_submitting = false;
        self.deepseek_key_error = None;
        self.deepseek_key_field.clear();
        if self.overlay == Some(OverlayKind::DeepSeekKey) {
            self.overlay = None;
        }
    }

    fn deepseek_quick_provider_id(&self) -> String {
        if self.config.providers.iter().any(|p| p.id == "deepseek" && p.is_deepseek()) {
            return "deepseek".to_string();
        }
        if !self.config.providers.iter().any(|p| p.id == "deepseek") {
            return "deepseek".to_string();
        }
        for n in 2..1000 {
            let id = format!("deepseek-{n}");
            if !self.config.providers.iter().any(|p| p.id == id) {
                return id;
            }
        }
        "deepseek-api".to_string()
    }

    pub(crate) fn submit_deepseek_key(&mut self) {
        if self.deepseek_key_submitting {
            return;
        }
        let key = self.deepseek_key_field.value.trim().to_string();
        if key.is_empty() {
            self.deepseek_key_error = Some("请输入 DeepSeek API Key（sk-...）".to_string());
            return;
        }
        if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            self.deepseek_key_error = Some("API Key 不能包含空格、换行或控制字符".to_string());
            return;
        }
        let id = self.deepseek_quick_provider_id();
        let base_url = std::env::var("RMAT_DEEPSEEK_BASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://api.deepseek.com/v1".to_string());
        let cfg = ProviderConfig {
            id,
            name: "DeepSeek API".to_string(),
            kind: ProviderKind::Online,
            base_url,
            api_key: key,
            api_key_env: String::new(),
            models: vec!["deepseek-chat".to_string(), "deepseek-reasoner".to_string()],
            default_model: "deepseek-chat".to_string(),
            balance_url: String::new(),
            enabled: true,
        };
        if let Some(err) = cfg.validate() {
            self.deepseek_key_error = Some(err);
            return;
        }
        self.deepseek_key_submitting = true;
        self.deepseek_key_error = None;
        let http = self.http.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let state = probe_provider(&cfg, ProviderSource::Configured, &http).await;
            let _ = tx.send(AppEvent::ProviderQuickChecked(Box::new(state)));
        });
    }

    pub(crate) fn handle_provider_quick_checked(&mut self, state: ProviderState) {
        if self.overlay != Some(OverlayKind::DeepSeekKey) {
            return;
        }
        self.deepseek_key_submitting = false;
        if !state.reachable {
            let err = state.error.clone().unwrap_or_else(|| "无法连接 DeepSeek API".to_string());
            self.deepseek_key_error = Some(format!(
                "连接失败：{err}。请检查 API Key（platform.deepseek.com 创建且账号有可用权限/余额）；无效配置不会保存"
            ));
            return;
        }
        let cfg = state.config.clone();
        let id = cfg.id.clone();
        if let Some(existing) = self.config.providers.iter_mut().find(|p| p.id == id) {
            *existing = cfg;
        } else {
            self.config.providers.push(cfg);
        }
        if let Err(e) = self.config.save(&self.paths.config_file()) {
            self.deepseek_key_error = Some(format!("保存配置失败：{e}"));
            return;
        }
        let model = state.effective_model(self.provider_choices.get(&id).map(String::as_str));
        if let Some(model) = model.clone() {
            self.provider_choices.insert(id.clone(), model);
        }
        self.providers.retain(|p| p.id() != id);
        self.providers.push(state);
        self.provider_balances.remove(&id);
        self.overlay = None;
        self.deepseek_key_field.clear();
        self.deepseek_key_error = None;
        let switched = self.switch_backend_internal(BackendKind::Provider(id.clone()));
        if !switched {
            self.toast(ToastLevel::Warn, "DeepSeek API 已保存，但当前有生成任务/队列，稍后可切换后端");
        } else {
            self.toast(
                ToastLevel::Success,
                format!(
                    "DeepSeek API 已连接（{}）并切换；API Key 已用 AES-256-GCM 加密保存",
                    model.unwrap_or_else(|| id.clone())
                ),
            );
        }
        self.refresh_provider_balance(&id);
    }

    pub(crate) fn handle_deepseek_key_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if self.deepseek_key_submitting {
            if matches!(key.code, KeyCode::Esc) {
                self.close_deepseek_key_setup();
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.close_deepseek_key_setup(),
            KeyCode::Enter => self.submit_deepseek_key(),
            KeyCode::Char('u') if ctrl => {
                self.deepseek_key_field.clear();
                self.deepseek_key_error = None;
            }
            KeyCode::Backspace => self.deepseek_key_field.backspace(),
            KeyCode::Delete => self.deepseek_key_field.delete(),
            KeyCode::Left => self.deepseek_key_field.left(),
            KeyCode::Right => self.deepseek_key_field.right(),
            KeyCode::Home => self.deepseek_key_field.home(),
            KeyCode::End => self.deepseek_key_field.end(),
            KeyCode::Char(c) if !ctrl && !alt => {
                self.deepseek_key_field.insert_char(c);
                self.deepseek_key_error = None;
            }
            _ => {}
        }
    }

    pub(crate) fn handle_deepseek_key_paste(&mut self, text: &str) {
        if !self.deepseek_key_submitting {
            self.deepseek_key_field.insert_str(text);
            self.deepseek_key_error = None;
        }
    }

    pub(crate) fn abort_account_auth(&mut self) {
        if let Some(task) = self.account_auth_task.take() {
            task.abort();
        }
        self.account_auth_seq = self.account_auth_seq.saturating_add(1);
    }

    pub(crate) fn close_account_auth(&mut self) {
        self.abort_account_auth();
        self.account_auth_url.clear();
        self.account_auth_status.clear();
        self.account_auth_error = None;
        if self.overlay == Some(OverlayKind::AccountAuth) {
            self.overlay = None;
        }
    }

    pub(crate) fn start_account_web_login(&mut self) {
        self.abort_account_auth();
        self.account_auth_seq = self.account_auth_seq.saturating_add(1);
        let seq = self.account_auth_seq;
        self.overlay = Some(OverlayKind::AccountAuth);
        self.account_auth_url.clear();
        self.account_auth_status = "正在启动本机 DSH 并生成 DeepSeek 登录链接…".to_string();
        self.account_auth_error = None;
        let paths = self.paths.clone();
        let previous = self.dsh_account.clone().filter(|a| a.local_managed && a.is_configured());
        let tx = self.tx.clone();
        let task = tokio::spawn(async move {
            let connected = match crate::dsh_local::local_dsh_connect(previous.as_ref(), &paths).await {
                Ok(c) => c,
                Err(error) => {
                    let _ = tx.send(AppEvent::DshAccountAuthFinished { seq, result: Err(error) });
                    return;
                }
            };
            let account = connected.account;
            let client = connected.client;
            if let Err(e) = crate::config::save_account(&paths.credentials_file(), &account) {
                let _ = tx.send(AppEvent::DshAccountAuthFinished {
                    seq,
                    result: Err(format!("保存本机 DSH 凭据失败：{e}")),
                });
                return;
            }
            let started = match client.start_account_sign_in().await {
                Ok(view) => view,
                Err(e) => {
                    let _ = tx.send(AppEvent::DshAccountAuthFinished {
                        seq,
                        result: Err(format!("启动 DeepSeek 账号登录失败：{e}")),
                    });
                    return;
                }
            };
            let mut attempt_id = started.attempt_id;
            let mut url = started.authorize_url.unwrap_or_default();
            let mut sent_started = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
            loop {
                if !url.is_empty() && !sent_started {
                    let _ = tx.send(AppEvent::DshAccountAuthStarted { seq, authorize_url: url.clone() });
                    sent_started = true;
                }
                if tokio::time::Instant::now() >= deadline {
                    if let Some(id) = attempt_id.as_deref() {
                        let _ = client.cancel_account_sign_in(id).await;
                    }
                    let _ = tx.send(AppEvent::DshAccountAuthFinished {
                        seq,
                        result: Err("等待 DeepSeek 账号登录超时（10 分钟）；请重试".to_string()),
                    });
                    return;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                let view = match client.account_sign_in_state().await {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = tx.send(AppEvent::DshAccountAuthFinished {
                            seq,
                            result: Err(format!("查询 DeepSeek 登录状态失败：{e}")),
                        });
                        return;
                    }
                };
                if attempt_id.is_none() {
                    attempt_id = view.attempt_id.clone();
                }
                if let Some(new_url) = view.authorize_url.clone()
                    && !new_url.is_empty()
                    && new_url != url
                {
                    url = new_url;
                    if sent_started {
                        let _ = tx.send(AppEvent::DshAccountAuthStarted { seq, authorize_url: url.clone() });
                    }
                }
                let same_attempt = attempt_id.is_none() || view.attempt_id == attempt_id;
                if same_attempt {
                    match view.phase.as_deref() {
                        Some("succeeded") => {
                            let _ = tx.send(AppEvent::DshAccountAuthFinished { seq, result: Ok(account) });
                            return;
                        }
                        Some("failed") | Some("expired") | Some("cancelled") => {
                            let code = view.error_code.clone().unwrap_or_else(|| {
                                view.phase.clone().unwrap_or_else(|| "failed".to_string())
                            });
                            let message = match code.as_str() {
                                "expired" => "DeepSeek 登录链接已过期，请重新生成",
                                "no-response" => "浏览器登录未响应，请重试",
                                "network" => "连接 DeepSeek 平台网络失败，请检查网络",
                                "protocol" => "DeepSeek 登录协议错误，请重试",
                                "storage" => "DSH 保存账号凭据失败，请检查 ~/.dsh 权限",
                                "cancelled" => "登录已取消",
                                _ => "DeepSeek 账号登录失败，请重试",
                            };
                            let _ = tx.send(AppEvent::DshAccountAuthFinished {
                                seq,
                                result: Err(message.to_string()),
                            });
                            return;
                        }
                        _ => {}
                    }
                }
                if view.attempt_id.is_none() && view.signed_in {
                    let _ = tx.send(AppEvent::DshAccountAuthFinished { seq, result: Ok(account) });
                    return;
                }
            }
        });
        self.account_auth_task = Some(task);
    }

    pub(crate) fn handle_account_auth_started(&mut self, seq: u64, authorize_url: String) {
        if seq != self.account_auth_seq || self.overlay != Some(OverlayKind::AccountAuth) {
            return;
        }
        self.account_auth_url = authorize_url.clone();
        self.account_auth_status =
            "请在浏览器中登录 DeepSeek 账号（支持用户名/密码、验证码）；登录成功后自动返回并连接…"
                .to_string();
        self.account_auth_error = None;
        open_url(&authorize_url);
    }

    pub(crate) fn handle_account_auth_finished(&mut self, seq: u64, result: Result<DshAccount, String>) {
        if seq != self.account_auth_seq {
            return;
        }
        self.account_auth_task = None;
        match result {
            Ok(account) => {
                self.overlay = None;
                self.account_auth_url.clear();
                self.account_auth_status.clear();
                self.account_auth_error = None;
                self.dsh_switch_after_connect = true;
                self.toast(ToastLevel::Info, "DeepSeek 账号登录成功，正在刷新模型并连接…");
                self.spawn_dsh_connect(account, false);
            }
            Err(error) => {
                self.account_auth_status = "登录未完成".to_string();
                self.account_auth_error = Some(error);
            }
        }
    }

    pub(crate) fn handle_account_auth_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_account_auth(),
            KeyCode::Char('c') if ctrl => self.close_account_auth(),
            KeyCode::Char('o') | KeyCode::Char('O') => {
                if !self.account_auth_url.is_empty() {
                    open_url(&self.account_auth_url);
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => self.start_account_web_login(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn alt_n_toggles_notification_sound_and_persists() {
        let root = std::env::temp_dir().join(format!("rmat-sound-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths.clone(), Config::default(), tx);
        assert!(app.config.ui.notification_sound);
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::ALT));
        assert!(!app.config.ui.notification_sound);
        let saved = std::fs::read_to_string(paths.config_file()).unwrap();
        assert!(saved.contains("notification_sound = false"), "{saved}");
        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::ALT));
        assert!(app.config.ui.notification_sound);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn balance_summary_formats_provider_and_dsh_wallets() {
        use crate::providers::ProviderBalance;
        let ready = BalanceStatus::Ready(vec![ProviderBalance {
            currency: "CNY".into(),
            total: "12.30".into(),
            granted: None,
            topped_up: None,
            is_available: Some(true),
        }]);
        assert_eq!(provider_balance_summary(&ready), ("余额 12.3 CNY".to_string(), true));
        assert_eq!(provider_balance_summary(&BalanceStatus::Loading), ("余额 查询中…".to_string(), false));
        let info = DshAccountInfo {
            signed_in: true,
            normal_wallets: vec![DshWallet { currency: "CNY".into(), balance: "5.50".into() }],
            bonus_wallets: vec![DshWallet { currency: "CNY".into(), balance: "0.20".into() }],
            ..Default::default()
        };
        assert_eq!(dsh_balance_summary(&info, false), ("余额 5.5 CNY + 赠 0.2 CNY".to_string(), true));
        assert_eq!(dsh_balance_summary(&info, true), ("余额 查询中…".to_string(), false));
    }

    #[tokio::test]
    async fn f2_lists_deepseek_quick_actions_and_opens_key_form() {
        let root = std::env::temp_dir().join(format!("rmat-quick-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        app.open_backend_overlay();
        assert_eq!(app.backend_entries[0].action, BackendAction::DeepSeekApiKey);
        assert_eq!(app.backend_entries[1].action, BackendAction::DeepSeekAccount);
        app.handle_backends_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::DeepSeekKey));
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.deepseek_key_field.value, "sk");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        app.start_account_web_login();
        assert_eq!(app.overlay, Some(OverlayKind::AccountAuth));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        // 命令菜单："/" 后 Up/Down 选择命令而不是移动光标
        app.editor.set_text("/");
        app.menu_selected = 0;
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let first_down = app.menu_selected;
        assert!(first_down > 0 || command_matches("/").len() <= 1);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.menu_selected, 0);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
