//! 思考过程折叠、历史对话选择与定位高亮。

use super::*;

impl App {
    /// 切换会话/清空会话时重置思考折叠与定位状态。
    pub(crate) fn reset_thinking_view(&mut self) {
        self.expanded_thinking.clear();
        self.highlight_thinking = None;
        self.think_scroll_to_focus = false;
        self.pending_thinking_focus = false;
        self.tool_scroll = 0;
        self.tool_scroll_max = 0;
        self.pane_focus = PaneFocus::Input;
        self.thinking_selected = 0;
        self.tool_selected = 0;
        self.think_scroll_to_selection = false;
        self.tool_scroll_to_selection = false;
        self.detail_scroll = 0;
        self.thinking_detail_index = None;
        self.tool_detail_index = None;
        self.sync_terminal_cwd();
        self.rounds_entries.clear();
        self.rounds_selected = 0;
        self.rounds_scroll = 0;
    }

    /// 打开历史会话后：自动展开、滚动并高亮最开始的思考项。
    pub(crate) fn focus_first_thinking_on_open(&mut self) {
        let first = self
            .active_messages()
            .iter()
            .find(|m| {
                m.role == Role::Assistant && m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
            })
            .map(|m| m.id.clone());
        if let Some(id) = first {
            self.expanded_thinking.insert(id.clone());
            self.highlight_thinking = Some(id);
            self.show_reasoning = true;
            self.think_scroll_to_focus = true;
        } else {
            self.highlight_thinking = None;
        }
    }

    /// 重建当前会话的「历史对话」列表：每条用户需求 + 其后的思考项消息 ID。
    pub(crate) fn rebuild_rounds_entries(&mut self) {
        let messages = self.active_messages().to_vec();
        let mut rounds: Vec<RoundEntry> = Vec::new();
        for (msg_index, msg) in messages.iter().enumerate() {
            match msg.role {
                Role::User => {
                    let demand = msg.content.trim().to_string();
                    if demand.is_empty() {
                        continue;
                    }
                    rounds.push(RoundEntry {
                        demand,
                        created_at: msg.created_at,
                        user_index: msg_index,
                        thinking_ids: Vec::new(),
                        model: None,
                    });
                }
                Role::Assistant => {
                    if msg.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
                        && let Some(last) = rounds.last_mut()
                    {
                        last.thinking_ids.push(msg.id.clone());
                        if last.model.is_none() {
                            last.model = msg.model.clone();
                        }
                    }
                }
                Role::System => {}
            }
        }
        // 当前正在生成且尚无 reasoning 的助手消息：挂到最后一条需求下，便于定位"思考中"卡片。
        if let Some(msg) = messages.iter().rev().find(|m| m.role == Role::Assistant && m.pending)
            && msg.reasoning.as_deref().is_none_or(|r| r.trim().is_empty())
            && let Some(last) = rounds.last_mut()
            && !last.thinking_ids.contains(&msg.id)
        {
            last.thinking_ids.push(msg.id.clone());
        }
        self.rounds_entries = rounds;
        if self.rounds_selected >= self.rounds_entries.len() {
            self.rounds_selected = self.rounds_entries.len().saturating_sub(1);
        }
    }

    pub(crate) fn open_rounds_overlay(&mut self) {
        self.rebuild_rounds_entries();
        if self.rounds_entries.is_empty() {
            self.toast(ToastLevel::Info, "当前会话还没有可选择的历史对话");
            return;
        }
        let selected = self
            .highlight_thinking
            .as_ref()
            .and_then(|id| self.rounds_entries.iter().position(|r| r.thinking_ids.contains(id)))
            .unwrap_or(self.rounds_entries.len() - 1);
        self.rounds_selected = selected;
        self.rounds_scroll = 0;
        self.overlay = Some(OverlayKind::Rounds);
    }

    /// 选择历史对话：展开该需求的所有思考项，滚动到最开始的思考项并高亮。
    pub(crate) fn apply_rounds_selection(&mut self) {
        let Some(round) = self.rounds_entries.get(self.rounds_selected).cloned() else { return };
        if round.thinking_ids.is_empty() {
            self.toast(ToastLevel::Warn, "该需求没有思考过程");
            return;
        }
        for id in &round.thinking_ids {
            self.expanded_thinking.insert(id.clone());
        }
        self.highlight_thinking = Some(round.thinking_ids[0].clone());
        self.show_reasoning = true;
        self.think_scroll_to_focus = true;
        self.overlay = None;
        self.toast(
            ToastLevel::Info,
            format!("已定位历史对话的思考过程（{} 项思考）", round.thinking_ids.len()),
        );
    }

    /// Alt+T：折叠/展开当前高亮或最近一个已完成的思考过程。
    pub(crate) fn toggle_thinking_fold(&mut self) {
        let messages = self.active_messages().to_vec();
        let candidates: Vec<String> = messages
            .iter()
            .filter(|m| {
                m.role == Role::Assistant
                    && !m.pending
                    && m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
            })
            .map(|m| m.id.clone())
            .collect();
        if candidates.is_empty() {
            let streaming_reasoning = messages.iter().any(|m| {
                m.role == Role::Assistant
                    && m.pending
                    && m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty())
            });
            if streaming_reasoning {
                self.toast(ToastLevel::Info, "当前思考仍在进行中，完成后会自动折叠");
            } else {
                self.toast(ToastLevel::Info, "当前会话没有可折叠的思考过程");
            }
            return;
        }
        let target = self
            .highlight_thinking
            .clone()
            .filter(|id| candidates.contains(id))
            .unwrap_or_else(|| candidates.last().cloned().unwrap_or_default());
        if self.expanded_thinking.contains(&target) {
            self.expanded_thinking.remove(&target);
            self.toast(ToastLevel::Info, "已折叠思考过程（仅显示对应需求）");
        } else {
            self.expanded_thinking.insert(target.clone());
            self.highlight_thinking = Some(target);
            self.show_reasoning = true;
            self.think_scroll_to_focus = true;
            self.toast(ToastLevel::Info, "已展开思考过程");
        }
    }
}
