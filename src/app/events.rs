//! 后台事件处理：Strata、硬件、模型提供方、本地流、DSH 连接/轮询与账号余额。

use super::*;

impl App {
    pub fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::LocalServiceOpDone { service_id, action, result } => {
                self.handle_local_service_op_done(service_id, action, result);
            }
            AppEvent::LocalDiskModelsScanned { seq, result } => {
                self.handle_local_disk_models_scanned(seq, result);
            }
            AppEvent::LocalServiceDownloadDone { service_id, model, result } => {
                self.handle_local_service_download_done(service_id, model, result);
            }
            AppEvent::ServiceModelSearchResults { seq, result } => {
                self.handle_service_model_search_results(seq, result);
            }
            AppEvent::ProviderQuickChecked(state) => self.handle_provider_quick_checked(*state),
            AppEvent::NetworkAuthChecked { seq, result } => {
                self.handle_network_auth_checked(seq, result);
            }
            AppEvent::DshAccountAuthStarted { seq, authorize_url } => {
                self.handle_account_auth_started(seq, authorize_url);
            }
            AppEvent::DshAccountAuthFinished { seq, result } => {
                self.handle_account_auth_finished(seq, result);
            }
            AppEvent::DeepSeekAccountChecked { seq, switch_after, result } => {
                self.handle_deepseek_account_checked(seq, switch_after, result);
            }
            AppEvent::StrataInit { discovery, status } => {
                self.strata = discovery;
                self.apply_strata_status(status);
                self.strata_probing = false;
                // Strata 的真实地址确定后再探测提供方，避免把监听同一端口的 Strata 误判为本地模型服务。
                self.spawn_providers_discover();
                if !self.strata_status.reachable
                    && self.config.strata.auto_start
                    && !self.auto_start_attempted
                {
                    self.auto_start_attempted = true;
                    if self.strata.has_profile() && self.strata.cli_installed {
                        self.toast(ToastLevel::Info, "按配置自动启动本地 Strata 运行时…");
                        self.start_strata_op(StrataOp::Start);
                    }
                }
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
                if matches!(self.overlay, Some(OverlayKind::Models) | Some(OverlayKind::Console)) {
                    self.refresh_local_services();
                }
                self.handle_services_event_refresh();
            }
            AppEvent::StrataProbed(status) => {
                self.apply_strata_status(status);
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
                if matches!(self.overlay, Some(OverlayKind::Models) | Some(OverlayKind::Console)) {
                    self.refresh_local_services();
                    if self.overlay == Some(OverlayKind::Console) {
                        self.refresh_console_models();
                    }
                }
                self.handle_services_event_refresh();
            }
            AppEvent::StrataOpDone { op: _, result } => {
                self.strata_busy = false;
                match result {
                    Ok(msg) => {
                        self.toast(ToastLevel::Success, msg.clone());
                        self.strata_op_msg = Some((msg, false));
                    }
                    Err(err) => {
                        self.toast(ToastLevel::Error, err.clone());
                        self.strata_op_msg = Some((err, true));
                        if !self.strata_status.reachable {
                            self.strata_lifecycle = StrataLifecycle::Stopped;
                        }
                    }
                }
                self.spawn_strata_probe();
                if matches!(self.overlay, Some(OverlayKind::Models) | Some(OverlayKind::Console)) {
                    self.refresh_local_services();
                }
                self.handle_services_event_refresh();
            }
            AppEvent::HardwareDetected(info) => {
                self.apply_hardware_info(info);
            }
            AppEvent::HardwareUsage(metrics) => {
                self.metrics = metrics;
            }
            AppEvent::ProvidersDiscovered(discovery) => {
                self.handle_providers_discovered(discovery);
                self.handle_services_event_refresh();
                if matches!(self.overlay, Some(OverlayKind::Models) | Some(OverlayKind::Console)) {
                    self.refresh_local_services();
                    if self.overlay == Some(OverlayKind::Models) {
                        self.refresh_picker_after_services_change();
                    } else if self.overlay == Some(OverlayKind::Console) {
                        self.refresh_console_models();
                    }
                }
                if self.overlay == Some(OverlayKind::Backends) {
                    let current_key = self.backend_entries.get(self.backend_selected).map(|e| e.kind.clone());
                    self.rebuild_backend_entries();
                    if let Some(kind) = current_key
                        && let Some(pos) = self.backend_entries.iter().position(|e| e.kind == kind)
                    {
                        self.backend_selected = pos;
                    }
                }
            }
            AppEvent::ProviderBalance { provider_id, status } => {
                let active = matches!(&self.backend, BackendKind::Provider(id) if id == &provider_id);
                let requested = self.balance_refresh_requested && active;
                let name =
                    self.find_provider(&provider_id).map(|p| p.name()).unwrap_or_else(|| provider_id.clone());
                let toast = if requested {
                    Some(match &status {
                        BalanceStatus::Ready(_) => {
                            let (text, _) = provider_balance_summary(&status);
                            (ToastLevel::Success, format!("{name} {text}"))
                        }
                        BalanceStatus::Unsupported(note) => {
                            (ToastLevel::Info, format!("{name} 余额不可用：{note}"))
                        }
                        BalanceStatus::Error(err) => {
                            (ToastLevel::Error, format!("{name} 余额刷新失败：{err}"))
                        }
                        _ => (ToastLevel::Info, format!("{name} 余额刷新中…")),
                    })
                } else {
                    None
                };
                self.provider_balances.insert(provider_id, status);
                if self.overlay == Some(OverlayKind::Usage) {
                    self.refresh_usage_balance_snapshot();
                }
                if requested {
                    self.balance_refresh_requested = false;
                }
                if let Some((level, text)) = toast {
                    self.toast(level, text);
                }
            }
            AppEvent::LocalStream { seq, session_id, assistant_id, item } => {
                if seq != self.active_local_seq_value() || session_id != self.local_session.id {
                    self.route_background_local_stream(&session_id, &assistant_id, item);
                    return;
                }
                if let Some(msg) = self.local_session.messages.iter_mut().find(|m| m.id == assistant_id) {
                    match item {
                        ChatStreamItem::Content(c) => msg.content.push_str(&c),
                        ChatStreamItem::Reasoning(r) => {
                            msg.reasoning.get_or_insert_with(String::new).push_str(&r);
                        }
                        ChatStreamItem::Usage { prompt_tokens, completion_tokens, total_tokens } => {
                            let stats = msg.stats.get_or_insert_with(MessageStats::default);
                            stats.prompt_tokens = prompt_tokens;
                            stats.completion_tokens = completion_tokens;
                            stats.total_tokens = total_tokens;
                        }
                    }
                }
            }
            AppEvent::LocalDone { seq, session_id, assistant_id, result } => {
                self.handle_local_done(seq, session_id, assistant_id, result);
            }
            AppEvent::LocalToolDone { seq, call_id, output, is_error } => {
                if seq == self.active_local_seq_value() {
                    self.finish_local_tool_command(seq, call_id, output, is_error);
                }
            }
            AppEvent::McpDiscovered { seq, name, result } => {
                self.handle_mcp_discovered(seq, name, result);
            }
            AppEvent::McpCallDone { seq, server, tool, result } => {
                self.handle_mcp_call_done(seq, server, tool, result);
            }
            AppEvent::ModelRunStream { run_id, item } => {
                self.handle_model_run_stream(run_id, item);
            }
            AppEvent::ModelRunUpdate {
                run_id,
                content,
                reasoning,
                prompt_tokens,
                completion_tokens,
                total_tokens,
            } => {
                self.handle_model_run_update(
                    run_id,
                    content,
                    reasoning,
                    prompt_tokens,
                    completion_tokens,
                    total_tokens,
                );
            }
            AppEvent::ModelRunDone { run_id, result } => {
                self.handle_model_run_done(run_id, result);
            }
            AppEvent::ModelRunDshSession { run_id, session_id } => {
                self.handle_model_run_dsh_session(run_id, session_id);
            }
            AppEvent::DshConnected {
                seq,
                client,
                account,
                sessions,
                catalog,
                verify,
                permission_catalog,
            } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                let was_login = self.login_in_progress;
                self.login_in_progress = false;
                self.login_form.submitting = false;
                self.login_form.error = None;
                self.dsh_client = Some(client.clone());
                self.dsh_account = Some(account.clone());
                self.dsh_status = DshConnStatus::Connected;
                self.dsh_sessions = sessions;
                self.dsh_catalog = Some(catalog.clone());
                self.dsh_permission_catalog = Some(permission_catalog);
                self.dsh_account_info = DshAccountInfo::default();
                self.dsh_account_loading = false;
                if let Err(e) = save_account(&self.paths.credentials_file(), &account) {
                    self.toast(ToastLevel::Warn, format!("保存 DSH 凭据失败：{e}"));
                }
                let configured = DshModelSelection::parse_config(&self.config.dsh.model);
                let chosen = match configured {
                    Some(sel) if catalog.find(&sel.provider, &sel.model).is_some() => Some(sel),
                    _ => catalog.first_valid_selection(),
                };
                self.dsh_selected_model = chosen;
                let account_switch = self.dsh_switch_after_connect;
                self.deepseek_account_check = DeepSeekAccountCheckState::Checking;
                if account_switch {
                    // 网页授权后先检测账号访问与模型可用性；通过后才显示已登录并切换。
                    self.overlay = Some(OverlayKind::AccountAuth);
                    self.account_auth_url.clear();
                    self.account_auth_status =
                        "DSH 已连接，正在检测 DeepSeek 账号访问与模型运行能力…".to_string();
                    self.account_auth_error = None;
                }
                if was_login {
                    if !self.services_return_from_pending() {
                        self.overlay = None;
                    }
                    self.backend = BackendKind::Dsh;
                    self.scroll = 0;
                    self.think_scroll = 0;
                }
                // 重新连接后恢复之前选中的会话；不在远端列表时保留本地缓存（离线查看过的会话）。
                if let Some(active) = self.dsh_active_session.clone() {
                    if self.dsh_sessions.iter().any(|s| s.id == active) {
                        self.reset_thinking_view();
                        self.spawn_load_dsh_session(active);
                    } else if let Ok(Some(cached)) = self.store.load(&active)
                        && cached.has_conversation()
                    {
                        self.dsh_title = Some(cached.title.clone());
                        if !cached.project_path.trim().is_empty() {
                            self.dsh_project_path = cached.project_path.clone();
                        }
                        if !cached.prj_dir.trim().is_empty() {
                            self.dsh_prj_dir = cached.prj_dir.clone();
                        }
                        if !cached.ud_dir.trim().is_empty() {
                            self.dsh_ud_dir = cached.ud_dir.clone();
                        }
                        self.dsh_messages = cached.messages.clone();
                        self.dsh_run_state = DshRunState::default();
                    } else {
                        self.dsh_active_session = None;
                        self.dsh_title = None;
                        self.dsh_messages.clear();
                        self.dsh_run_state = DshRunState::default();
                    }
                }
                self.sync_input_history_scope();
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
                if self.overlay == Some(OverlayKind::Sessions) {
                    self.refresh_history_entries_following_current();
                }
                // 启动 $events 转发事件流，用于接收审批请求并弹出确认菜单。
                self.clear_pending_approvals();
                self.spawn_dsh_event_stream();
                if !account_switch {
                    self.spawn_dsh_account_refresh();
                    let source = if account.local_managed {
                        format!("本机 DSH · PID {}", account.local_pid.unwrap_or(0))
                    } else {
                        format!("在线 DSH · {}", display_authority(&account.url))
                    };
                    self.toast(
                        ToastLevel::Success,
                        format!(
                            "已连接{source}（复用 dst/dsh 登录凭据）：{} 个会话，{} 个模型",
                            verify.session_count, verify.model_count
                        ),
                    );
                }
                self.spawn_deepseek_account_check(account_switch);
            }
            AppEvent::DshConnectFailed { seq, error } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                self.handle_dsh_connect_failed(seq, error);
                if self.dsh_client.is_some()
                    && matches!(self.dsh_status, DshConnStatus::Connected)
                    && self.dsh_forward_task.is_none()
                {
                    self.spawn_dsh_event_stream();
                }
            }
            AppEvent::DshSessionsRefreshed(result) => match result {
                Ok(sessions) => {
                    self.dsh_sessions = sessions;
                    let generic_title = self.dsh_title_is_generic();
                    if let Some(active) = &self.dsh_active_session
                        && let Some(found) = self.dsh_sessions.iter().find(|s| &s.id == active)
                    {
                        if generic_title && !found.title.trim().is_empty() {
                            self.dsh_title = Some(found.title.clone());
                        }
                        if self.dsh_project_path.trim().is_empty()
                            && let Some(cwd) = found.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty())
                        {
                            self.dsh_project_path = cwd.to_string();
                        }
                        if !self.dsh_messages.is_empty() {
                            self.save_dsh_cache();
                        }
                    }
                    if self.overlay == Some(OverlayKind::Projects) {
                        self.refresh_projects_view();
                    }
                    if self.overlay == Some(OverlayKind::Sessions) && self.backend == BackendKind::Dsh
                        || self.overlay == Some(OverlayKind::Sessions)
                    {
                        let selected_key =
                            self.history_entries.get(self.history_selected).map(|e| e.key.clone());
                        self.rebuild_history_entries();
                        if let Some(key) = selected_key
                            && let Some(pos) = self.history_entries.iter().position(|e| e.key == key)
                        {
                            self.history_selected = pos;
                        }
                    }
                    if self.overlay == Some(OverlayKind::Backends) {
                        self.rebuild_backend_entries();
                    }
                }
                Err(e) => {
                    if self.dsh_client.is_some() {
                        self.toast(ToastLevel::Warn, format!("刷新 DSH 会话失败：{e}"));
                    }
                }
            },
            AppEvent::DshLoaded { loaded, title, model } => {
                if self.dsh_active_session.as_deref() != Some(loaded.session_id.as_str()) {
                    return;
                }
                self.dsh_loading_session = false;
                self.clear_pending_approvals();
                let mut next_messages = loaded.messages;
                if let Some(active) = self.dsh_active_session.clone()
                    && let Ok(Some(cached)) = self.store.load(&active)
                {
                    carry_user_request_timing(&cached.messages, &mut next_messages);
                    if self.dsh_prj_dir.trim().is_empty() && !cached.prj_dir.trim().is_empty() {
                        self.dsh_prj_dir = cached.prj_dir.clone();
                    }
                    if self.dsh_ud_dir.trim().is_empty() && !cached.ud_dir.trim().is_empty() {
                        self.dsh_ud_dir = cached.ud_dir.clone();
                    }
                }
                self.dsh_messages = next_messages;
                self.dsh_run_state = loaded.state;
                self.dsh_polling = false;
                if let Some(t) = title {
                    self.update_dsh_title_from_remote(&t);
                } else if self.dsh_title.is_none() {
                    self.dsh_title = Some(title_for_messages(&self.dsh_messages));
                }
                if let Some(sel) = model
                    && self.dsh_catalog.as_ref().is_some_and(|c| c.find(&sel.provider, &sel.model).is_some())
                {
                    self.dsh_selected_model = Some(sel);
                }
                self.scroll = 0;
                self.think_scroll = 0;
                self.save_dsh_cache();
                if self.pending_thinking_focus {
                    self.pending_thinking_focus = false;
                    self.focus_first_thinking_on_open();
                }
                self.save_workspace_state();
                self.refresh_history_entries_following_current();
            }
            AppEvent::DshLoadFailed(error) => {
                self.dsh_loading_session = false;
                self.pending_thinking_focus = false;
                self.dsh_polling = false;
                self.dsh_messages.push(Message::system(format!("载入 DSH 会话失败：{error}")));
                self.toast(ToastLevel::Error, format!("载入 DSH 会话失败：{error}"));
            }
            AppEvent::DshSessionCreated { turn_seq, session_id } => {
                if turn_seq == self.active_dsh_turn_seq {
                    let old_scope = self.input_history_scope_key();
                    let was_new = self.dsh_active_session.is_none();
                    self.dsh_active_session = Some(session_id);
                    // 保留新会话面板设置的会话名称（若存在）；未设置时才由后续内容生成。
                    if self.dsh_title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                        self.dsh_title = None;
                    }
                    self.dsh_run_state = DshRunState::default();
                    self.dsh_loading_session = false;
                    if was_new {
                        let new_scope = self.input_history_scope_key();
                        self.migrate_input_history_scope(&old_scope, &new_scope);
                    }
                    self.save_workspace_state();
                    self.refresh_history_entries_following_current();
                } else {
                    self.handle_background_dsh_session_created(turn_seq, session_id);
                }
            }
            AppEvent::DshTurnUpdate { turn_seq, session_id, update } => {
                if turn_seq != self.active_dsh_turn_seq
                    || self.dsh_active_session.as_deref() != Some(session_id.as_str())
                {
                    self.handle_background_dsh_update(turn_seq, &session_id, update);
                    return;
                }
                let had_pending = !self.dsh_run_state.pending_input.is_empty();
                let mut next_messages = update.messages;
                carry_user_request_timing(&self.dsh_messages, &mut next_messages);
                self.dsh_messages = next_messages;
                if let Some(start) = self.active_request_submitted_at
                    && let Some(user) = self.dsh_messages.iter_mut().rev().find(|m| m.role == Role::User)
                {
                    user.created_at = start;
                }
                self.dsh_run_state = update.state;
                if !had_pending && !self.dsh_run_state.pending_input.is_empty() {
                    self.toast(
                        ToastLevel::Warn,
                        "DSH 正在等待审批/输入：将弹出确认菜单（或在 DSH Web 处理），也可按 Esc 取消本次回合",
                    );
                }
                if update.finished {
                    self.dsh_polling = false;
                }
                self.save_dsh_cache();
            }
            AppEvent::DshTurnFinished { turn_seq, session_id, result, sessions } => {
                if turn_seq != self.active_dsh_turn_seq {
                    self.handle_background_dsh_finished(turn_seq, &session_id, result, sessions);
                    return;
                }
                let is_current =
                    session_id.is_empty() || self.dsh_active_session.as_deref() == Some(session_id.as_str());
                if !is_current {
                    self.handle_background_dsh_finished(turn_seq, &session_id, result, sessions);
                    return;
                }
                self.dsh_polling = false;
                self.active_dsh_turn_seq = 0;
                self.dsh_task = None;
                if let Err(error) = &result {
                    self.dsh_messages.push(Message::system(format!("DSH 回合失败：{error}")));
                    self.toast(ToastLevel::Error, format!("DSH 回合失败：{error}"));
                }
                if let Some(Ok(list)) = sessions.clone() {
                    self.dsh_sessions = list;
                    let generic_title = self.dsh_title_is_generic();
                    if let Some(active) = &self.dsh_active_session
                        && generic_title
                        && let Some(found) = self.dsh_sessions.iter().find(|s| &s.id == active)
                        && !found.title.trim().is_empty()
                    {
                        self.dsh_title = Some(found.title.clone());
                    }
                } else if let Some(Err(e)) = sessions {
                    if self.dsh_client.is_some() {
                        self.toast(ToastLevel::Warn, format!("刷新 DSH 会话失败：{e}"));
                    }
                    self.spawn_refresh_dsh_sessions();
                }
                let submitted = self.active_request_submitted_at.take();
                let _ = record_request_elapsed(&mut self.dsh_messages, submitted, now_millis());
                self.pending_cancel_timing = None;
                self.save_dsh_cache();
                self.clear_pending_approvals();
                if self.overlay == Some(OverlayKind::Sessions) {
                    let selected_key = self.history_entries.get(self.history_selected).map(|e| e.key.clone());
                    self.rebuild_history_entries();
                    if let Some(key) = selected_key
                        && let Some(pos) = self.history_entries.iter().position(|e| e.key == key)
                    {
                        self.history_selected = pos;
                    }
                }
                if self.overlay == Some(OverlayKind::Backends) {
                    self.rebuild_backend_entries();
                }
                if matches!(&result, Err(e) if e.contains("权限预设")) && !self.queue.is_empty() {
                    self.queue_paused = true;
                    self.toast(
                        ToastLevel::Warn,
                        "权限预设设置失败，排队请求已暂停；请按 F2 服务设置 → 模型 → 权限检查权限设置后在 /queue 或 Alt+` 恢复",
                    );
                }
                if result.is_ok() {
                    self.play_completion_sound();
                }
                self.on_request_finished();
            }
            AppEvent::DshSelectModelDone { result } => match result {
                Ok(sel) => {
                    if self.dsh_active_session.is_some() {
                        self.save_dsh_cache();
                    }
                    self.refresh_history_entries_following_current();
                    self.toast(ToastLevel::Success, format!("DSH 会话模型已切换：{}", sel.display()));
                }
                Err(e) => self.toast(ToastLevel::Error, format!("切换 DSH 模型失败：{e}")),
            },
            AppEvent::DshCancelDone { session_id, result } => {
                if self.dsh_active_session.as_deref() != Some(session_id.as_str()) {
                    return;
                }
                self.clear_pending_approvals();
                let timing = self.pending_cancel_timing.take();
                self.active_request_submitted_at = None;
                match result {
                    Ok(loaded) => {
                        let previous_messages = std::mem::take(&mut self.dsh_messages);
                        let mut next_messages = loaded.messages;
                        carry_user_request_timing(&previous_messages, &mut next_messages);
                        self.dsh_messages = next_messages;
                        if let Some((start, elapsed)) = timing
                            && let Some(user) =
                                self.dsh_messages.iter_mut().rev().find(|m| m.role == Role::User)
                        {
                            user.created_at = start;
                            user.total_elapsed_ms = Some(elapsed);
                        }
                        self.dsh_messages.push(Message::system("已取消当前回合"));
                        self.dsh_run_state = loaded.state;
                        self.dsh_run_state.running = false;
                        self.dsh_polling = false;
                        self.save_dsh_cache();
                    }
                    Err(e) => {
                        self.dsh_messages.push(Message::system(format!("取消 DSH 回合失败：{e}")));
                        self.toast(ToastLevel::Error, format!("取消 DSH 回合失败：{e}"));
                        self.save_dsh_cache();
                    }
                }
            }
            AppEvent::DshAccountLoaded { seq, info } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                self.dsh_account_loading = false;
                let signed_in = info.signed_in;
                self.dsh_account_info = info;
                if self.overlay == Some(OverlayKind::Usage) {
                    self.refresh_usage_balance_snapshot();
                }
                if !signed_in && !matches!(self.deepseek_account_check, DeepSeekAccountCheckState::Checking) {
                    self.deepseek_account_check = DeepSeekAccountCheckState::Unknown;
                    if self.overlay == Some(OverlayKind::Backends) {
                        self.rebuild_backend_entries();
                    }
                }
                if self.balance_refresh_requested {
                    self.balance_refresh_requested = false;
                    let (text, ok) = dsh_balance_summary(&self.dsh_account_info, false);
                    if ok {
                        self.toast(ToastLevel::Success, format!("余额已刷新：{text}"));
                    } else if let Some(note) = &self.dsh_account_info.note {
                        self.toast(ToastLevel::Info, format!("余额刷新：{note}"));
                    } else {
                        self.toast(ToastLevel::Info, format!("余额刷新：{text}"));
                    }
                }
            }
            AppEvent::DshForward { seq, frame } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                match frame {
                    DshForwardFrame::Ready { client_id, cookie, .. } => {
                        self.dsh_forward_client_id = Some(client_id);
                        self.dsh_forward_cookie = Some(cookie);
                    }
                    DshForwardFrame::Waterfall { client_id, event, event_id, agent_id, request } => {
                        if event == "approval/request" {
                            self.handle_approval_event(client_id, event_id, agent_id, request);
                        } else if let (Some(client), Some(cookie)) =
                            (self.dsh_client.clone(), self.dsh_forward_cookie.clone())
                        {
                            // 其他 waterfall（例如 ask-user 提问）交由其它已连接 answerer 处理，避免阻塞主机。
                            tokio::spawn(async move {
                                let _ = client
                                    .resolve_forwarded_event(
                                        &cookie,
                                        &client_id,
                                        &event_id,
                                        serde_json::json!({ "kind": "next" }),
                                    )
                                    .await;
                            });
                        }
                    }
                    DshForwardFrame::Cancelled { event_id } => {
                        self.cancel_pending_approval(&event_id);
                    }
                    DshForwardFrame::Disconnected { error } => {
                        self.dsh_forward_client_id = None;
                        self.dsh_forward_cookie = None;
                        if let Some(err) = error {
                            let cleared = self.clear_pending_approvals();
                            if cleared {
                                self.toast(
                                    ToastLevel::Warn,
                                    "DSH 审批事件流已断开，待确认请求已取消；正在重连…",
                                );
                            } else {
                                self.toast(
                                    ToastLevel::Warn,
                                    format!("DSH 审批事件流断开：{}（正在重连）", truncate_display(&err, 56)),
                                );
                            }
                        }
                    }
                }
            }
            AppEvent::DshPermissionApplied { seq, preset, result } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                self.dsh_permission_applying = false;
                match result {
                    Ok(()) => {
                        self.toast(
                            ToastLevel::Success,
                            format!("当前 DSH 会话权限已设置为：{}", permissions::preset_label(&preset)),
                        );
                        self.spawn_refresh_dsh_sessions();
                    }
                    Err(e) => {
                        self.toast(
                            ToastLevel::Error,
                            format!("设置当前 DSH 会话权限失败：{e}（新会话仍会按配置应用）"),
                        );
                    }
                }
            }
            AppEvent::DshPermissionCatalogLoaded { seq, result } => {
                if seq != self.dsh_connect_seq {
                    return;
                }
                match result {
                    Ok(catalog) => {
                        self.dsh_permission_catalog = Some(catalog);
                        if self.overlay == Some(OverlayKind::Permissions) {
                            self.toast(ToastLevel::Info, "已刷新 DSH 权限目录");
                        }
                    }
                    Err(e) => {
                        self.toast(ToastLevel::Warn, format!("读取 DSH 权限目录失败：{e}"));
                    }
                }
            }
            AppEvent::ApprovalResolved { result, tool, allowed } => match result {
                Ok(()) => {}
                Err(e) => {
                    self.toast(
                        ToastLevel::Error,
                        format!(
                            "回应 DSH 审批失败（{} {}）：{e}",
                            if allowed { "允许" } else { "拒绝" },
                            tool
                        ),
                    );
                }
            },
            AppEvent::DshRenameDone { result, title, previous } => match result {
                Ok(()) => {
                    self.toast(
                        ToastLevel::Success,
                        format!("DSH 会话已重命名：{}", truncate_display(&title, 36)),
                    );
                    self.spawn_refresh_dsh_sessions();
                    if self.overlay == Some(OverlayKind::Sessions) {
                        let selected_key =
                            self.history_entries.get(self.history_selected).map(|e| e.key.clone());
                        self.rebuild_history_entries();
                        if let Some(key) = selected_key
                            && let Some(pos) = self.history_entries.iter().position(|e| e.key == key)
                        {
                            self.history_selected = pos;
                        }
                    }
                }
                Err(e) => {
                    if self.dsh_title.as_deref() == Some(title.as_str()) {
                        self.dsh_title = Some(previous);
                    }
                    self.save_dsh_cache();
                    self.toast(ToastLevel::Error, format!("重命名 DSH 会话失败：{e}"));
                }
            },
            AppEvent::Exported(result) => match result {
                Ok(path) => self.toast(ToastLevel::Success, format!("聊天记录已保存：{}", path.display())),
                Err(e) => self.toast(ToastLevel::Error, format!("保存聊天记录失败：{e}")),
            },
            AppEvent::VoicePartial { seq, result } => {
                self.handle_voice_partial(seq, result);
            }
            AppEvent::VoiceDone { seq, result } => {
                self.handle_voice_done(seq, result);
            }
            AppEvent::TerminalBytes { data } => {
                self.handle_terminal_bytes(&data);
            }
            AppEvent::TerminalExit => {
                self.handle_terminal_exit();
            }
            AppEvent::QuitAfterStop => {
                self.quit_waiting = false;
                self.should_quit = true;
            }
        }
    }
}
