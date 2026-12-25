//! 请求队列与 DSH 审批确认：排队、自动续跑、排序/编辑/删除与审批弹窗逻辑。

use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};

use super::*;

impl App {
    pub fn any_generating(&self) -> bool {
        self.local_generating || self.dsh_polling
    }

    pub fn pipeline_busy(&self) -> bool {
        self.any_generating() || !self.queue.is_empty()
    }

    fn queue_busy_toast(&mut self, action: &str) {
        self.toast(
            ToastLevel::Warn,
            format!("当前请求或排队请求尚未完成，无法{action}：请等待完成，或在 /queue 或 Alt+` 清空队列"),
        );
    }

    /// 当前请求或排队请求占用中时，阻止切换后端/会话等破坏队列上下文的操作。
    pub(crate) fn block_if_pipeline_busy(&mut self, action: &str) -> bool {
        if self.pipeline_busy() {
            self.queue_busy_toast(action);
            true
        } else {
            false
        }
    }

    // ───────────────────────────── 排队 ─────────────────────────────

    pub(crate) fn enqueue_request(&mut self, text: String) {
        self.enqueue_request_with_attachments(text, Vec::new());
    }

    pub(crate) fn enqueue_request_with_attachments(&mut self, text: String, attachments: Vec<Attachment>) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            self.pending_attachments.splice(0..0, attachments);
            return;
        }
        self.queue_next_id = self.queue_next_id.saturating_add(1);
        let id = self.queue_next_id;
        self.queue.push(QueueItem {
            id,
            text: trimmed,
            backend: self.backend.clone(),
            created_at: now_millis(),
            attachments,
        });
        if self.queue.len() == 1 {
            self.queue_selected = 0;
        }
        let n = self.queue.len();
        self.toast(ToastLevel::Info, format!("已加入排队：第 {n} 项（共 {n} 项）"));
        if !self.any_generating() && !self.queue_paused {
            self.dispatch_next_queued();
        }
    }

    /// 取出队首请求并开始执行。返回是否成功启动。
    pub(crate) fn dispatch_next_queued(&mut self) -> bool {
        if self.queue_paused || self.any_generating() || self.queue.is_empty() {
            return false;
        }
        let front = self.queue[0].clone();
        if front.backend != self.backend {
            self.queue_paused = true;
            self.toast(ToastLevel::Warn, "排队请求所属后端已变化，队列已暂停（/queue 或 Alt+` 管理）");
            return false;
        }
        match &self.backend {
            BackendKind::Dsh => {
                if self.dsh_client.is_none() || !matches!(self.dsh_status, DshConnStatus::Connected) {
                    self.queue_paused = true;
                    self.toast(
                        ToastLevel::Warn,
                        "在线 DSH 未连接：队列已暂停，登录后在 /queue 或 Alt+` 恢复",
                    );
                    return false;
                }
                if self.dsh_loading_session {
                    self.queue_paused = true;
                    self.toast(
                        ToastLevel::Warn,
                        "DSH 会话仍在载入：队列已暂停（稍后在 /queue 或 Alt+` 恢复）",
                    );
                    return false;
                }
            }
            BackendKind::Provider(id) => {
                if self.find_provider(id).is_none() {
                    self.queue_paused = true;
                    self.toast(ToastLevel::Warn, format!("模型提供方 {id} 不可用：队列已暂停"));
                    return false;
                }
            }
            BackendKind::Strata => {}
        }
        let mut item = self.queue.remove(0);
        self.adjust_queue_selection_after_remove(0);
        self.current_request_text = Some(item.text.clone());
        self.pending_attachments = std::mem::take(&mut item.attachments);
        self.scroll = 0;
        self.think_scroll = 0;
        self.pending_submission_at = Some(item.created_at);
        let sent = match &self.backend {
            BackendKind::Dsh => self.send_dsh(item.text.clone()),
            BackendKind::Strata | BackendKind::Provider(_) => self.send_openai_like(item.text.clone()),
        };
        if !sent {
            item.attachments = std::mem::take(&mut self.pending_attachments);
            self.pending_submission_at = None;
            self.current_request_text = None;
            self.queue.insert(0, item);
            self.queue_selected = 0;
            self.queue_paused = true;
            self.toast(ToastLevel::Warn, "排队请求暂时无法执行，队列已暂停（/queue 或 Alt+` 管理）");
            return false;
        }
        // 队列变化后同步刷新队列弹层/固定区选择
        if self.queue_selected >= self.queue.len() {
            self.queue_selected = self.queue.len().saturating_sub(1);
        }
        true
    }

    /// 当前请求完成（成功/失败/拒绝）后调用：清理标记并自动执行下一条。
    pub(crate) fn on_request_finished(&mut self) {
        self.current_request_text = None;
        if self.queue.is_empty() || self.queue_paused || self.any_generating() {
            return;
        }
        self.dispatch_next_queued();
    }

    /// 用户手动取消当前请求时暂停队列（避免误把后续请求继续跑掉）。返回是否确实存在排队项。
    pub(crate) fn pause_queue_for_cancel(&mut self) -> bool {
        if self.queue.is_empty() {
            false
        } else {
            self.queue_paused = true;
            true
        }
    }

    fn adjust_queue_selection_after_remove(&mut self, removed: usize) {
        if self.queue.is_empty() {
            self.queue_selected = 0;
        } else if removed < self.queue_selected {
            self.queue_selected -= 1;
        }
        if !self.queue.is_empty() {
            self.queue_selected = self.queue_selected.min(self.queue.len() - 1);
        }
    }

    pub(crate) fn queue_select_delta(&mut self, delta: isize) {
        if self.queue.is_empty() {
            return;
        }
        let last = self.queue.len() - 1;
        let next = self.queue_selected as isize + delta;
        self.queue_selected = next.clamp(0, last as isize) as usize;
    }

    pub(crate) fn queue_move_selected(&mut self, delta: isize) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "队列为空");
            return;
        }
        let from = self.queue_selected.min(self.queue.len() - 1);
        let to = from as isize + delta;
        if to < 0 || to >= self.queue.len() as isize || delta == 0 {
            return;
        }
        let to = to as usize;
        self.queue.swap(from, to);
        self.queue_selected = to;
        self.toast(ToastLevel::Info, format!("已将排队请求移动到第 {} 项", to + 1));
    }

    pub(crate) fn queue_delete_selected(&mut self) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "队列为空");
            return;
        }
        let idx = self.queue_selected.min(self.queue.len() - 1);
        self.queue.remove(idx);
        self.queue_editor = None;
        self.adjust_queue_selection_after_remove(idx);
        if self.queue.is_empty() {
            self.queue_paused = false;
            self.toast(ToastLevel::Info, "已删除排队请求，队列已清空");
        } else {
            self.toast(ToastLevel::Info, format!("已删除第 {} 项排队请求", idx + 1));
        }
    }

    pub(crate) fn queue_toggle_pause(&mut self) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "队列为空");
            return;
        }
        self.queue_paused = !self.queue_paused;
        if self.queue_paused {
            self.toast(ToastLevel::Info, "队列已暂停（按 P 或 R 恢复）");
        } else {
            self.toast(ToastLevel::Info, "队列已恢复，将按顺序自动执行");
            if !self.any_generating() {
                self.dispatch_next_queued();
            }
        }
    }

    pub(crate) fn queue_resume_now(&mut self) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "队列为空");
            return;
        }
        self.queue_paused = false;
        if self.any_generating() {
            self.toast(ToastLevel::Info, "将在当前请求完成后依次执行排队请求");
        } else {
            self.toast(ToastLevel::Info, "已恢复队列执行");
            self.dispatch_next_queued();
        }
    }

    pub(crate) fn open_queue_overlay(&mut self) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "当前没有排队请求；模型运行时输入的消息会自动排队");
            return;
        }
        if self.queue_selected >= self.queue.len() {
            self.queue_selected = self.queue.len() - 1;
        }
        self.queue_editor = None;
        self.overlay = Some(OverlayKind::Queue);
    }

    pub(crate) fn queue_open_edit_selected(&mut self) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "队列为空");
            return;
        }
        if self.queue_selected >= self.queue.len() {
            self.queue_selected = self.queue.len() - 1;
        }
        let idx = self.queue_selected;
        let mut editor = InputEditor::new(Vec::new());
        editor.set_text(self.queue[idx].text.clone());
        self.queue_editor = Some(QueueEditState { index: idx, editor });
        self.overlay = Some(OverlayKind::Queue);
    }

    pub(crate) fn queue_start_edit_selected(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let idx = self.queue_selected.min(self.queue.len() - 1);
        let mut editor = InputEditor::new(Vec::new());
        editor.set_text(self.queue[idx].text.clone());
        self.queue_editor = Some(QueueEditState { index: idx, editor });
    }

    pub(crate) fn queue_save_edit(&mut self) {
        let Some(state) = self.queue_editor.take() else { return };
        let text = state.editor.text.trim().to_string();
        if text.is_empty() {
            self.toast(ToastLevel::Warn, "排队请求内容不能为空（继续编辑或按 Esc 取消）");
            self.queue_editor = Some(state);
            return;
        }
        if let Some(item) = self.queue.get_mut(state.index) {
            item.text = text;
            self.queue_selected = state.index.min(self.queue.len().saturating_sub(1));
            self.toast(ToastLevel::Success, format!("已更新第 {} 项排队请求", state.index + 1));
        }
    }

    pub(crate) fn queue_cancel_edit(&mut self) {
        self.queue_editor = None;
        self.toast(ToastLevel::Info, "已取消编辑排队请求");
    }

    // ───────────────────────────── DSH 转发事件 / 审批 ─────────────────────────────

    pub(crate) fn spawn_dsh_event_stream(&mut self) {
        if let Some(task) = self.dsh_forward_task.take() {
            task.abort();
        }
        self.dsh_forward_client_id = None;
        self.dsh_forward_cookie = None;
        let Some(client) = self.dsh_client.clone() else { return };
        let seq = self.dsh_connect_seq;
        let tx = self.tx.clone();
        let handle = tokio::spawn(async move {
            let (frame_tx, mut frame_rx) = tokio::sync::mpsc::unbounded_channel();
            let stream_task = tokio::spawn(crate::dsh_stream::run_event_stream(client, frame_tx));
            while let Some(frame) = frame_rx.recv().await {
                if tx.send(AppEvent::DshForward { seq, frame }).is_err() {
                    break;
                }
            }
            stream_task.abort();
        });
        self.dsh_forward_task = Some(handle);
    }

    pub(crate) fn clear_pending_approvals(&mut self) -> bool {
        // 仅清理 DSH 审批；本地模型工具审批由本地工具状态机自行清理/拒绝。
        let had_dsh = self.approval_queue.iter().any(|a| a.local_call_id.is_none());
        let had_overlay = self.overlay == Some(OverlayKind::Confirm);
        self.approval_queue.retain(|a| a.local_call_id.is_some());
        if had_dsh {
            self.confirm_mode = ConfirmMode::Menu;
            self.confirm_editor.clear();
        }
        if had_overlay {
            if self.approval_queue.is_empty() {
                self.overlay = None;
                self.confirm_mode = ConfirmMode::Menu;
                self.confirm_editor.clear();
            } else {
                self.show_next_approval();
            }
        }
        had_dsh || (had_overlay && self.approval_queue.is_empty())
    }

    pub(crate) fn show_next_approval(&mut self) {
        if self.approval_queue.is_empty() {
            if self.overlay == Some(OverlayKind::Confirm) {
                self.overlay = None;
            }
            return;
        }
        self.confirm_selected = 0;
        self.confirm_mode = ConfirmMode::Menu;
        self.confirm_editor = InputEditor::new(Vec::new());
        self.overlay = Some(OverlayKind::Confirm);
    }

    pub(crate) fn handle_approval_event(
        &mut self,
        client_id: String,
        event_id: String,
        agent_id: String,
        request: Value,
    ) {
        let tool_name = request
            .get("toolName")
            .or_else(|| request.get("tool"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("未知工具")
            .to_string();
        let category = permissions::classify_tool(&tool_name);
        let call_id = request.get("callId").and_then(Value::as_str).map(ToString::to_string);
        let reason = request.get("reason").and_then(Value::as_str).map(ToString::to_string);
        let display_reason = request
            .get("displayReason")
            .and_then(|v| {
                v.get("zh-CN").or_else(|| v.get("zh")).or_else(|| v.get("en")).and_then(Value::as_str)
            })
            .map(ToString::to_string);
        // 审批事件里 displayReason/reason/toolName/callId 已单独展示；其余字段才作为“请求参数”摘要。
        let mut extra = serde_json::Map::new();
        if let Some(obj) = request.as_object() {
            for (k, v) in obj {
                if !matches!(
                    k.as_str(),
                    "toolName" | "tool" | "callId" | "reason" | "displayReason" | "agent" | "signal"
                ) {
                    extra.insert(k.clone(), v.clone());
                }
            }
        }
        let request_excerpt = if extra.is_empty() {
            String::new()
        } else {
            crate::util::truncate_display(&Value::Object(extra).to_string(), 500)
        };

        // 1) 工具类别不允许 → 自动拒绝，不弹窗
        if !permissions::category_allowed(self.current_permissions(), category) {
            self.spawn_approval_decision(
                &client_id,
                &event_id,
                false,
                &tool_name,
                Some(format!("已按权限范围拒绝工具 {tool_name}（{}：未允许）", category.label())),
            );
            return;
        }
        // 2) 审批策略
        let approval = self.current_permissions().approval.clone();
        match approval.as_str() {
            "auto_allow" => {
                self.spawn_approval_decision(
                    &client_id,
                    &event_id,
                    true,
                    &tool_name,
                    Some(format!("已按审批策略自动批准工具 {tool_name}（{}）", category.label())),
                );
                return;
            }
            "auto_deny" => {
                self.spawn_approval_decision(
                    &client_id,
                    &event_id,
                    false,
                    &tool_name,
                    Some(format!("已按审批策略自动拒绝工具 {tool_name}（{}）", category.label())),
                );
                return;
            }
            _ => {}
        }
        // 3) 每次询问 → 入队并弹出确认菜单
        if self.approval_queue.iter().any(|a| a.event_id == event_id) {
            return;
        }
        self.approval_queue.push_back(ApprovalPrompt {
            client_id,
            event_id,
            agent_id,
            tool_name,
            call_id,
            reason,
            display_reason,
            request_excerpt,
            category,
            local_call_id: None,
        });
        self.show_next_approval();
    }

    fn spawn_approval_decision(
        &mut self,
        client_id: &str,
        event_id: &str,
        allow: bool,
        tool: &str,
        toast_text: Option<String>,
    ) {
        let Some(client) = self.dsh_client.clone() else {
            if let Some(text) = toast_text {
                self.toast(ToastLevel::Warn, text);
            }
            return;
        };
        let Some(cookie) = self.dsh_forward_cookie.clone() else {
            self.toast(ToastLevel::Warn, "DSH 审批事件流尚未就绪：无法回传决定，请稍候重试");
            return;
        };
        let outcome = if allow {
            json!({ "kind": "result", "value": "allowed-once" })
        } else {
            json!({ "kind": "result", "value": "rejected" })
        };
        let client_id = client_id.to_string();
        let event_id = event_id.to_string();
        let tool = tool.to_string();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client
                .resolve_forwarded_event(&cookie, &client_id, &event_id, outcome)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::ApprovalResolved { result, tool, allowed: allow });
        });
        if let Some(text) = toast_text {
            if allow {
                self.toast(ToastLevel::Info, text);
            } else {
                self.toast(ToastLevel::Warn, text);
            }
        }
    }

    pub(crate) fn resolve_front_approval(&mut self, allow: bool) {
        let Some(front) = self.approval_queue.pop_front() else {
            self.show_next_approval();
            return;
        };
        if let Some(call_id) = front.local_call_id.clone() {
            self.resolve_local_approval(&call_id, allow, None);
            self.show_next_approval();
            return;
        }
        self.spawn_approval_decision(
            &front.client_id,
            &front.event_id,
            allow,
            &front.tool_name,
            Some(if allow {
                format!("已确认：允许本次工具操作（{}）", front.tool_name)
            } else {
                format!("已拒绝本次工具操作（{}）", front.tool_name)
            }),
        );
        self.show_next_approval();
    }

    pub(crate) fn submit_approval_supplement(&mut self) {
        let supplement = self.confirm_editor.text.trim().to_string();
        if supplement.is_empty() {
            self.toast(ToastLevel::Warn, "请填写补充要求（Esc 返回菜单）");
            return;
        }
        let Some(front) = self.approval_queue.pop_front() else {
            self.show_next_approval();
            return;
        };
        if let Some(call_id) = front.local_call_id.clone() {
            // 本地模型：拒绝当前工具调用并把补充要求作为工具结果错误交给模型调整后重试。
            self.resolve_local_approval(&call_id, false, Some(&supplement));
            self.show_next_approval();
            self.toast(ToastLevel::Success, "已拒绝当前工具调用，并把补充要求交给模型调整后重试");
            return;
        }
        // 拒绝当前操作，让模型停止等待审批；补充要求插入队列最前，当前回合结束后优先执行。
        self.spawn_approval_decision(
            &front.client_id,
            &front.event_id,
            false,
            &front.tool_name,
            Some(format!("已拒绝工具 {}，并提交补充要求", front.tool_name)),
        );
        let original = self.current_request_text.clone().unwrap_or_default();
        let combined = if original.trim().is_empty() {
            format!("【补充要求】{supplement}")
        } else {
            format!("{}\n\n【补充要求】{supplement}", original.trim())
        };
        self.queue_next_id = self.queue_next_id.saturating_add(1);
        let id = self.queue_next_id;
        self.queue.insert(
            0,
            QueueItem {
                id,
                text: combined,
                backend: self.backend.clone(),
                created_at: now_millis(),
                attachments: Vec::new(),
            },
        );
        self.queue_selected = 0;
        self.queue_paused = false;
        self.show_next_approval();
        self.toast(ToastLevel::Success, "已提交补充要求并置于队列最前；当前回合结束后将自动执行");
    }

    pub(crate) fn cancel_pending_approval(&mut self, event_id: &str) {
        let Some(pos) = self.approval_queue.iter().position(|a| a.event_id == event_id) else {
            return;
        };
        self.approval_queue.remove(pos);
        if pos == 0 {
            self.show_next_approval();
        }
    }

    // ───────────────────────────── 退出确认（仅 /quit 命令） ─────────────────────────────

    /// 退出应用：空闲时直接退出；模型运行中、有待确认审批或队列非空时弹出确认菜单。
    pub(crate) fn request_quit(&mut self) {
        let running = self.any_generating();
        let queued = !self.queue.is_empty();
        let pending_approval = !self.approval_queue.is_empty();
        if !(running || queued || pending_approval) {
            self.should_quit = true;
            return;
        }
        self.quit_selected = 0;
        self.quit_waiting = false;
        self.quit_prev_queue_paused = self.queue_paused;
        if queued {
            // 退出确认期间暂停队列，避免当前请求结束后又自动启动下一条。
            self.queue_paused = true;
        }
        self.overlay = Some(OverlayKind::Quit);
    }

    /// 处理退出确认菜单：0=停止模型并退出（队列待执行时为清空队列并退出），1=直接退出，2=取消。
    pub(crate) fn quit_confirm_choice(&mut self, choice: usize) {
        if self.quit_waiting {
            return;
        }
        match choice {
            0 => {
                self.clear_pending_approvals();
                self.queue.clear();
                self.queue_editor = None;
                self.queue_selected = 0;
                self.queue_paused = false;
                self.overlay = None;
                if self.local_generating {
                    self.cancel_local();
                    self.should_quit = true;
                } else if self.dsh_polling {
                    self.stop_dsh_for_exit();
                } else {
                    self.should_quit = true;
                }
            }
            1 => {
                // 直接退出：不发送取消请求；本地流由 shutdown 中断，DSH 远端回合可能继续运行。
                self.should_quit = true;
            }
            _ => {
                self.overlay = None;
                self.quit_waiting = false;
                self.queue_paused = self.quit_prev_queue_paused;
                if !self.approval_queue.is_empty() {
                    self.show_next_approval();
                } else if !self.queue_paused && !self.any_generating() {
                    self.dispatch_next_queued();
                }
            }
        }
    }

    /// 选择「停止模型并退出」时中止在线 DSH 当前回合：最多等待 2 秒取消结果，然后触发退出。
    fn stop_dsh_for_exit(&mut self) {
        if let Some(task) = self.dsh_task.take() {
            task.abort();
        }
        self.dsh_turn_seq += 1;
        self.dsh_polling = false;
        self.dsh_run_state.running = false;
        self.current_request_text = None;
        let Some(client) = self.dsh_client.clone() else {
            self.should_quit = true;
            return;
        };
        let Some(sid) = self.dsh_active_session.clone() else {
            self.should_quit = true;
            return;
        };
        self.save_dsh_cache();
        self.quit_waiting = true;
        self.overlay = Some(OverlayKind::Quit);
        self.toast(ToastLevel::Info, "正在请求在线 DSH 取消当前回合并退出…");
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), client.cancel(&sid)).await;
            let _ = tx.send(AppEvent::QuitAfterStop);
        });
    }

    // ───────────────────────────── Alt+` 排队快捷面板 ─────────────────────────────

    pub(crate) fn open_queue_picker_overlay(&mut self) {
        if self.queue.is_empty() {
            self.toast(ToastLevel::Info, "当前没有排队请求；模型运行时提交的需求会自动排队");
            return;
        }
        self.queue_picker_selected = self.queue_selected.min(self.queue.len() - 1);
        self.queue_picker_actions = false;
        self.queue_picker_action = 0;
        self.overlay = Some(OverlayKind::QueueQuick);
    }

    pub(crate) fn handle_queue_picker_key(&mut self, key: KeyEvent) {
        if self.queue.is_empty() {
            self.overlay = None;
            self.queue_picker_actions = false;
            return;
        }
        let len = self.queue.len();
        self.queue_picker_selected = self.queue_picker_selected.min(len - 1);
        if self.queue_picker_move_mode {
            match key.code {
                KeyCode::Esc => {
                    let from = self.queue_picker_selected.min(self.queue.len() - 1);
                    let origin = self.queue_picker_move_origin.min(self.queue.len() - 1);
                    if from != origin {
                        let item = self.queue.remove(from);
                        self.queue.insert(origin, item);
                    }
                    self.queue_picker_selected = origin;
                    self.queue_selected = origin;
                    self.queue_picker_move_mode = false;
                    self.queue_picker_actions = false;
                    self.toast(ToastLevel::Info, "已取消移动，恢复原位置");
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.queue_picker_selected > 0 {
                        let idx = self.queue_picker_selected;
                        self.queue.swap(idx - 1, idx);
                        self.queue_picker_selected = idx - 1;
                        self.queue_selected = self.queue_picker_selected;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.queue_picker_selected + 1 < len {
                        let idx = self.queue_picker_selected;
                        self.queue.swap(idx, idx + 1);
                        self.queue_picker_selected = idx + 1;
                        self.queue_selected = self.queue_picker_selected;
                    }
                }
                KeyCode::Enter => {
                    self.queue_picker_move_mode = false;
                    self.queue_picker_actions = false;
                    self.queue_picker_action = 0;
                    let pos = self.queue_picker_selected + 1;
                    self.toast(ToastLevel::Info, format!("已确认移动：第 {pos} 项（执行序号 #{pos}）"));
                }
                _ => {}
            }
            return;
        }
        if !self.queue_picker_actions {
            match key.code {
                KeyCode::Esc => {
                    self.overlay = None;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.queue_picker_selected = self.queue_picker_selected.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.queue_picker_selected = (self.queue_picker_selected + 1).min(len - 1);
                }
                KeyCode::PageUp => {
                    self.queue_picker_selected = self.queue_picker_selected.saturating_sub(8);
                }
                KeyCode::PageDown => {
                    self.queue_picker_selected = (self.queue_picker_selected + 8).min(len - 1);
                }
                KeyCode::Home => self.queue_picker_selected = 0,
                KeyCode::End => self.queue_picker_selected = len - 1,
                KeyCode::Enter => {
                    self.queue_picker_actions = true;
                    self.queue_picker_action = 0;
                }
                _ => {}
            }
            self.queue_selected = self.queue_picker_selected.min(self.queue.len().saturating_sub(1));
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.queue_picker_actions = false;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.queue_picker_action = (self.queue_picker_action + 2) % 3;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.queue_picker_action = (self.queue_picker_action + 1) % 3;
            }
            KeyCode::Char('x') | KeyCode::Char('1') => self.apply_queue_picker_action(0),
            KeyCode::Char('b') | KeyCode::Char('2') => self.start_queue_picker_move(),
            KeyCode::Char('a') | KeyCode::Char('3') => self.apply_queue_picker_action(2),
            KeyCode::Enter => {
                if self.queue_picker_action == 1 {
                    self.start_queue_picker_move();
                } else {
                    self.apply_queue_picker_action(self.queue_picker_action);
                }
            }
            _ => {}
        }
    }

    fn apply_queue_picker_action(&mut self, action: usize) {
        if self.queue.is_empty() {
            self.overlay = None;
            self.queue_picker_actions = false;
            return;
        }
        let idx = self.queue_picker_selected.min(self.queue.len() - 1);
        match action {
            0 => {
                let removed = self.queue.remove(idx);
                let label: String = plain_title(&removed.text).chars().take(24).collect();
                self.adjust_queue_selection_after_remove(idx);
                if self.queue.is_empty() {
                    self.queue_selected = 0;
                    self.queue_picker_selected = 0;
                    self.queue_paused = false;
                    self.overlay = None;
                    self.queue_picker_actions = false;
                    self.toast(ToastLevel::Info, format!("已取消排队需求：{label}"));
                    return;
                }
                self.queue_picker_selected = idx.min(self.queue.len() - 1);
                self.queue_selected = self.queue_picker_selected;
                self.toast(ToastLevel::Info, format!("已取消排队需求：{label}"));
            }
            _ => {
                let last = self.queue.len() - 1;
                if idx < last {
                    let item = self.queue.remove(idx);
                    self.queue.push(item);
                }
                self.queue_picker_selected = self.queue.len() - 1;
                self.queue_selected = self.queue_picker_selected;
                self.toast(ToastLevel::Info, "已将该需求移到队尾（最后执行）");
            }
        }
        self.queue_picker_actions = false;
        self.queue_picker_action = 0;
    }

    /// 进入光标绑定移动模式：↑/↓ 逐行与相邻排队项交换位置，Enter 确认，Esc 取消恢复原位置。
    fn start_queue_picker_move(&mut self) {
        if self.queue.is_empty() {
            self.overlay = None;
            self.queue_picker_move_mode = false;
            return;
        }
        let idx = self.queue_picker_selected.min(self.queue.len() - 1);
        self.queue_picker_selected = idx;
        self.queue_picker_move_origin = idx;
        self.queue_picker_move_mode = true;
        self.queue_picker_actions = false;
        self.queue_picker_action = 0;
        self.toast(
            ToastLevel::Info,
            format!("已绑定第 {} 项：↑/↓ 逐行移动，Enter 确认，Esc 取消恢复", idx + 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-queue-picker-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        (App::new(paths, Config::default(), tx), root)
    }

    #[test]
    fn queue_picker_alt_backtick_actions() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        app.queue_paused = true;
        let make = |id: u64, text: &str| QueueItem {
            id,
            text: text.to_string(),
            backend: BackendKind::Strata,
            created_at: now_millis(),
            attachments: Vec::new(),
        };
        app.queue = vec![make(1, "第一项"), make(2, "第二项"), make(3, "第三项")];
        // Alt+` 打开排队列表
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::QueueQuick));
        // 选择第二项 -> Enter 打开操作面板 -> 按 b 进入光标绑定移动模式（不直接到队首）
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.queue_picker_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.queue_picker_actions);
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        assert!(app.queue_picker_move_mode);
        assert!(!app.queue_picker_actions);
        assert_eq!(app.queue_picker_move_origin, 1);
        // 初始位置不变；↑ 移动一行，↓ 移回一行，再 ↑ 到队首
        assert_eq!(app.queue_picker_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.queue_picker_selected, 0);
        assert_eq!(
            app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["第二项", "第一项", "第三项"]
        );
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.queue_picker_selected, 1);
        assert_eq!(
            app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["第一项", "第二项", "第三项"]
        );
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.queue_picker_move_mode);
        assert!(!app.queue_picker_actions);
        assert_eq!(
            app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["第二项", "第一项", "第三项"]
        );
        assert_eq!(app.queue_picker_selected, 0);
        // Esc 取消移动：恢复原位置与顺序
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.queue_picker_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.queue_picker_selected, 2);
        assert_eq!(
            app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["第二项", "第三项", "第一项"]
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.queue_picker_move_mode);
        assert_eq!(app.queue_picker_selected, 1);
        assert_eq!(
            app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["第二项", "第一项", "第三项"]
        );
        // 选择第二项 -> 往后插队（a 直接移到队尾）
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(
            app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            vec!["第二项", "第三项", "第一项"]
        );
        assert_eq!(app.queue_picker_selected, 2);
        // 取消一项
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(app.queue.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), vec!["第二项", "第三项"]);
        assert_eq!(app.queue_picker_selected, 1);
        // Esc 返回列表、再 Esc 关闭
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.queue_picker_actions);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.queue_picker_actions);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        // 空队列按 Alt+` 不打开弹层
        app.queue.clear();
        app.handle_editor_key(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::ALT));
        assert_eq!(app.overlay, None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
