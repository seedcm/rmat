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
        if self.overlay == Some(OverlayKind::DeepSeekKey) && !self.services_return_from_pending() {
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
            ..Default::default()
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
        self.services_after_quick_key_provider(&id);
        let _ = self.services_return_from_pending();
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
        let pending_verify = self.dsh_switch_after_connect && self.account_auth_task.is_none();
        self.abort_account_auth();
        if pending_verify {
            // 用户在检测阶段关闭弹层：连接/检测继续，但成功后不再强制切换或重开弹层。
            self.dsh_switch_after_connect = false;
        }
        self.account_auth_url.clear();
        self.account_auth_status.clear();
        self.account_auth_error = None;
        if self.overlay == Some(OverlayKind::AccountAuth) && !self.services_return_from_pending() {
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
        self.deepseek_account_check = DeepSeekAccountCheckState::Unknown;
        self.dsh_switch_after_connect = false;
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
            "请在浏览器中登录 DeepSeek 账号（支持用户名/密码、验证码）；授权成功后自动检测账号访问与模型运行能力…"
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
                // 保留认证弹层显示检测进度；只有访问与模型可用性检测通过后才视为已登录并切换。
                self.account_auth_url.clear();
                self.account_auth_status =
                    "DeepSeek 账号授权完成，正在连接本机 DSH 并检测账号访问与模型运行能力…".to_string();
                self.account_auth_error = None;
                self.deepseek_account_check = DeepSeekAccountCheckState::Checking;
                self.dsh_switch_after_connect = true;
                self.toast(ToastLevel::Info, "DeepSeek 账号授权完成，正在检测访问与运行能力…");
                self.spawn_dsh_connect(account, false);
            }
            Err(error) => {
                self.account_auth_status = "登录未完成".to_string();
                self.account_auth_error = Some(error);
            }
        }
    }

    pub(crate) fn spawn_deepseek_account_check(&mut self, switch_after: bool) {
        let Some(client) = self.dsh_client.clone() else {
            self.deepseek_account_check = DeepSeekAccountCheckState::Unknown;
            return;
        };
        let seq = self.dsh_connect_seq;
        let tx = self.tx.clone();
        self.deepseek_account_check = DeepSeekAccountCheckState::Checking;
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.deepseek_account_check = DeepSeekAccountCheckState::Unknown;
            return;
        };
        handle.spawn(async move {
            let result = check_deepseek_account_access(client).await;
            let _ = tx.send(AppEvent::DeepSeekAccountChecked { seq, switch_after, result });
        });
    }

    pub(crate) fn handle_deepseek_account_checked(
        &mut self,
        seq: u64,
        switch_after: bool,
        result: DeepSeekAccountCheckResult,
    ) {
        if seq != self.dsh_connect_seq {
            return;
        }
        match result {
            DeepSeekAccountCheckResult::Verified(access) => {
                let access = *access;
                let mut info = access.account_info.clone();
                if info.profile_name.is_none() {
                    info.profile_name = access.profile_name.clone();
                }
                if info.contact.is_none() {
                    info.contact = access.contact.clone();
                }
                info.signed_in = true;
                self.dsh_account_info = info;
                self.dsh_catalog = Some(access.catalog.clone());
                self.deepseek_account_check = DeepSeekAccountCheckState::LoggedIn {
                    profile: access.profile_name.clone(),
                    contact: access.contact.clone(),
                    model: access.model_label.clone(),
                };
                let identity =
                    self.deepseek_account_check.identity().unwrap_or_else(|| "DeepSeek 账号".to_string());
                if switch_after {
                    self.dsh_switch_after_connect = false;
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                    self.think_scroll = 0;
                    self.dsh_selected_model = Some(access.model.clone());
                    if !self.services_return_from_pending() {
                        self.overlay = None;
                    }
                    self.account_auth_url.clear();
                    self.account_auth_status.clear();
                    self.account_auth_error = None;
                    self.toast(
                        ToastLevel::Success,
                        format!(
                            "DeepSeek 账号已登录：{identity} · 模型 {}（访问与运行检测通过）",
                            access.model_label
                        ),
                    );
                    self.refresh_history_entries_following_current();
                    self.save_workspace_state();
                } else if self.dsh_selected_model.is_none() {
                    self.dsh_selected_model = Some(access.model.clone());
                }
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
            }
            DeepSeekAccountCheckResult::NotSignedIn => {
                self.deepseek_account_check = DeepSeekAccountCheckState::Unknown;
                if switch_after {
                    self.fail_deepseek_account_login("授权已完成，但未检测到有效的 DeepSeek 账号登录状态");
                }
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
            }
            DeepSeekAccountCheckResult::Failed(reason) => {
                self.deepseek_account_check = DeepSeekAccountCheckState::Failed(reason.clone());
                if switch_after {
                    self.fail_deepseek_account_login(&format!(
                        "账号授权已完成，但访问/运行检测未通过：{reason}"
                    ));
                } else {
                    self.toast(ToastLevel::Warn, format!("DeepSeek 账号访问检测未通过：{reason}"));
                }
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
            }
        }
    }

    fn fail_deepseek_account_login(&mut self, message: &str) {
        self.dsh_switch_after_connect = false;
        self.account_auth_url.clear();
        self.account_auth_status = "DeepSeek 账号访问/运行检测未通过".to_string();
        self.account_auth_error = Some(message.to_string());
        self.overlay = Some(OverlayKind::AccountAuth);
        self.toast(ToastLevel::Error, format!("DeepSeek 账号登录检测未通过：{message}"));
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

async fn check_deepseek_account_access(client: Arc<DshClient>) -> DeepSeekAccountCheckResult {
    let state = match client.account_state().await {
        Ok(state) => state,
        Err(e) => {
            let msg = e.to_string();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("404") || lower.contains("405") || lower.contains("not found") {
                return DeepSeekAccountCheckResult::NotSignedIn;
            }
            return DeepSeekAccountCheckResult::Failed(format!("检测 DeepSeek 账号状态失败：{msg}"));
        }
    };
    if state.get("status").and_then(Value::as_str) != Some("credential-stored") {
        return DeepSeekAccountCheckResult::NotSignedIn;
    }
    let (profile_name, contact) = match client.account_profile().await {
        Ok(Some(profile)) => {
            if profile.get("status").and_then(Value::as_str) != Some("ready") {
                let status = profile.get("status").and_then(Value::as_str).unwrap_or("unknown");
                return DeepSeekAccountCheckResult::Failed(format!(
                    "DeepSeek 账号凭据已保存，但账号资料不可用（status={status}）"
                ));
            }
            let value = profile.get("value");
            (
                value.and_then(|v| v.get("name")).and_then(Value::as_str).map(ToString::to_string),
                value.and_then(|v| v.get("contact")).and_then(Value::as_str).map(ToString::to_string),
            )
        }
        Ok(None) => {
            return DeepSeekAccountCheckResult::Failed(
                "DeepSeek 账号凭据不可用或已过期（无法读取账号资料）".to_string(),
            );
        }
        Err(e) => {
            return DeepSeekAccountCheckResult::Failed(format!("访问 DeepSeek 账号资料失败：{e}"));
        }
    };
    let mut info = client.account_info().await;
    info.signed_in = true;
    if info.profile_name.is_none() {
        info.profile_name = profile_name.clone();
    }
    if info.contact.is_none() {
        info.contact = contact.clone();
    }
    let catalog = match client.model_catalog().await {
        Ok(catalog) => catalog,
        Err(e) => {
            return DeepSeekAccountCheckResult::Failed(format!("读取 DSH 模型目录失败：{e}"));
        }
    };
    match crate::dsh::select_deepseek_account_model(&catalog) {
        Ok((model, model_label)) => DeepSeekAccountCheckResult::Verified(Box::new(DeepSeekAccountAccess {
            profile_name,
            contact,
            account_info: info,
            catalog,
            model,
            model_label,
        })),
        Err(err) => DeepSeekAccountCheckResult::Failed(err),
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
        let entries = &app.backend_entries;
        assert!(entries[0].header && entries[0].title.contains("本地后端"));
        let local_header = entries.iter().position(|e| e.header && e.title.contains("本地后端")).unwrap();
        let online_header = entries.iter().position(|e| e.header && e.title.contains("在线后端")).unwrap();
        let quick_header =
            entries.iter().position(|e| e.header && e.title.contains("在线 DeepSeek")).unwrap();
        let strata = entries.iter().position(|e| !e.header && e.kind == BackendKind::Strata).unwrap();
        let dsh = entries.iter().position(|e| !e.header && e.kind == BackendKind::Dsh).unwrap();
        let api = entries.iter().position(|e| e.action == BackendAction::DeepSeekApiKey).unwrap();
        let account = entries.iter().position(|e| e.action == BackendAction::DeepSeekAccount).unwrap();
        assert!(local_header < strata && strata < online_header);
        assert!(online_header < dsh && dsh < quick_header);
        assert!(quick_header < api && api < account);
        assert_eq!(entries.iter().filter(|e| e.action == BackendAction::DeepSeekApiKey).count(), 1);
        assert_eq!(entries.iter().filter(|e| e.action == BackendAction::DeepSeekAccount).count(), 1);
        // 导航跳过分类标题
        let first = entries.iter().position(|e| !e.header).unwrap();
        app.backend_selected = first;
        app.handle_backends_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.backend_selected, first);
        app.handle_backends_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(!app.backend_entries[app.backend_selected].header);
        assert!(app.backend_selected > first);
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
    #[test]
    fn deepseek_account_check_gates_logged_in_state_and_switching() {
        let helper = || {
            let root = std::env::temp_dir().join(format!("rmat-account-check-{}", uuid::Uuid::new_v4()));
            let paths = Paths::for_test(&root);
            paths.ensure().unwrap();
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            (App::new(paths, Config::default(), tx), root)
        };
        let catalog = DshModelCatalog {
            default: DshModelSelection {
                provider: "deepseek-account".into(),
                model: "deepseek-chat".into(),
                reasoning_effort: Some("high".into()),
            },
            routable_providers: vec!["deepseek-account".into()],
            groups: vec![DshModelGroup {
                id: "deepseek-account".into(),
                name: "DeepSeek 账号".into(),
                models: vec![DshModel {
                    id: "deepseek-chat".into(),
                    name: "DeepSeek Chat".into(),
                    description: None,
                    efforts: Vec::new(),
                    default_effort: Some("high".into()),
                }],
            }],
            failures: Vec::new(),
        };
        let selection = DshModelSelection {
            provider: "deepseek-account".into(),
            model: "deepseek-chat".into(),
            reasoning_effort: Some("high".into()),
        };
        let access = DeepSeekAccountAccess {
            profile_name: Some("测试用户".into()),
            contact: Some("tester@example.com".into()),
            account_info: DshAccountInfo {
                signed_in: true,
                profile_name: Some("测试用户".into()),
                contact: Some("tester@example.com".into()),
                ..Default::default()
            },
            catalog: catalog.clone(),
            model: selection.clone(),
            model_label: "DeepSeek 账号 / DeepSeek Chat".into(),
        };

        // 只有验证通过才显示已登录、切换到 DSH 并选择账号模型
        let (mut app, root) = helper();
        assert!(!app.deepseek_account_check.is_logged_in());
        let seq = app.dsh_connect_seq;
        app.handle_event(AppEvent::DeepSeekAccountChecked {
            seq,
            switch_after: true,
            result: DeepSeekAccountCheckResult::Verified(Box::new(access)),
        });
        assert!(app.deepseek_account_check.is_logged_in());
        assert!(app.deepseek_account_check.identity().unwrap().contains("测试用户"));
        assert_eq!(app.backend, BackendKind::Dsh);
        assert_eq!(app.overlay, None);
        assert_eq!(app.dsh_selected_model.as_ref().unwrap().provider, "deepseek-account");
        assert!(app.dsh_account_info.signed_in);
        app.rebuild_backend_entries();
        let quick = app.backend_entries.iter().find(|e| e.action == BackendAction::DeepSeekAccount).unwrap();
        assert!(quick.title.contains("已登录"), "{}", quick.title);
        assert!(quick.detail.contains("已登录"), "{}", quick.detail);
        assert!(quick.detail.contains("访问与运行检测通过"), "{}", quick.detail);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);

        // 验证失败：不显示已登录、不切换，保持/重新打开发授权面板并显示原因
        let (mut app2, root2) = helper();
        app2.dsh_switch_after_connect = true;
        let seq = app2.dsh_connect_seq;
        app2.handle_event(AppEvent::DeepSeekAccountChecked {
            seq,
            switch_after: true,
            result: DeepSeekAccountCheckResult::Failed("账号凭据已过期".into()),
        });
        assert!(!app2.deepseek_account_check.is_logged_in());
        assert!(matches!(app2.deepseek_account_check, DeepSeekAccountCheckState::Failed(_)));
        assert_ne!(app2.backend, BackendKind::Dsh);
        assert_eq!(app2.overlay, Some(OverlayKind::AccountAuth));
        assert!(app2.account_auth_error.as_deref().unwrap().contains("账号凭据已过期"));
        app2.rebuild_backend_entries();
        let quick = app2.backend_entries.iter().find(|e| e.action == BackendAction::DeepSeekAccount).unwrap();
        assert!(!quick.title.contains("已登录"), "{}", quick.title);
        assert!(!quick.detail.contains("已登录"), "{}", quick.detail);
        assert!(quick.detail.contains("未登录"), "{}", quick.detail);
        app2.shutdown();
        let _ = std::fs::remove_dir_all(&root2);

        // 未检测到登录状态（非授权切换流程）：不显示已登录
        let (mut app3, root3) = helper();
        let seq = app3.dsh_connect_seq;
        app3.handle_event(AppEvent::DeepSeekAccountChecked {
            seq,
            switch_after: false,
            result: DeepSeekAccountCheckResult::NotSignedIn,
        });
        assert!(!app3.deepseek_account_check.is_logged_in());
        assert!(matches!(app3.deepseek_account_check, DeepSeekAccountCheckState::Unknown));
        app3.shutdown();
        let _ = std::fs::remove_dir_all(&root3);
    }
}
