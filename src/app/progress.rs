//! 运行中过程的进度与预计剩余时间（ETA）估算。
//! 覆盖主模型生成、DSH 回合、后台停放模型、并行模型任务、工具调用与语音转写。

use super::*;
use crate::hardware::estimate_tokens;

#[derive(Debug, Clone)]
pub struct ProgressInfo {
    pub label: String,
    pub stage: String,
    pub elapsed_ms: u64,
    pub progress: Option<f64>,
    pub eta_ms: Option<u64>,
    pub tokens: Option<u64>,
    pub target_tokens: Option<u64>,
    pub tok_per_sec: Option<f64>,
}

fn fmt_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{}ms", ms)
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if ms < 3_600_000 {
        format!("{}m{:02}s", ms / 60_000, (ms % 60_000) / 1000)
    } else {
        format!("{}h{:02}m{:02}s", ms / 3_600_000, (ms % 3_600_000) / 60_000, (ms % 60_000) / 1000)
    }
}

impl ProgressInfo {
    pub fn percent(&self) -> Option<u32> {
        self.progress.map(|p| (p.clamp(0.0, 1.0) * 100.0).round() as u32)
    }

    pub fn bar(&self, width: usize) -> String {
        let w = width.max(3);
        match self.progress {
            Some(p) => {
                let filled = ((p.clamp(0.0, 1.0) * w as f64).round() as usize).min(w);
                format!("{}{}", "█".repeat(filled), "░".repeat(w - filled))
            }
            None => "░".repeat(w),
        }
    }

    fn eta_part(&self) -> Option<String> {
        self.eta_ms.map(
            |eta| {
                if eta < 800 { "预计 <1s".to_string() } else { format!("预计 ~{}", fmt_ms(eta)) }
            },
        )
    }

    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(pct) = self.percent() {
            parts.push(format!("进度 {pct}%"));
        }
        if self.stage != "生成中" && self.stage != "思考/生成中" {
            parts.push(self.stage.clone());
        }
        parts.push(format!("已用 {}", fmt_ms(self.elapsed_ms)));
        if let Some(eta) = self.eta_part() {
            parts.push(eta);
        }
        if let Some(tps) = self.tok_per_sec.filter(|v| *v > 0.05) {
            parts.push(format!("{tps:.1} tok/s"));
        }
        if let (Some(tokens), Some(target)) = (self.tokens, self.target_tokens)
            && target > 0
            && tokens > 0
        {
            parts.push(format!("{tokens}/{target} tok"));
        }
        parts.join(" · ")
    }

    /// 用于状态面板/模型列表的紧凑文本（进度 · 阶段 · 已用 · 预计）。
    pub fn compact(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(pct) = self.percent() {
            parts.push(format!("进度 {pct}%"));
        }
        if self.stage != "生成中" && self.stage != "思考/生成中" {
            parts.push(self.stage.clone());
        }
        parts.push(format!("已用 {}", fmt_ms(self.elapsed_ms)));
        if let Some(eta) = self.eta_part() {
            parts.push(eta);
        }
        parts.join(" · ")
    }
}

fn avg_completion_tokens(messages: &[Message]) -> Option<u64> {
    let vals: Vec<u64> = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant && !m.pending)
        .filter_map(|m| {
            let v = m.stats.as_ref().and_then(|s| s.completion_tokens).unwrap_or_else(|| {
                (estimate_tokens(&m.content) + estimate_tokens(m.reasoning.as_deref().unwrap_or(""))) as u64
            });
            (v >= 8).then_some(v)
        })
        .take(8)
        .collect();
    if vals.is_empty() { None } else { Some(vals.iter().sum::<u64>() / vals.len() as u64) }
}

fn avg_turn_elapsed_ms(messages: &[Message]) -> Option<u64> {
    let vals: Vec<u64> = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant && !m.pending)
        .filter_map(|m| {
            m.stats.as_ref().and_then(|s| s.elapsed_ms).or(m.total_elapsed_ms).filter(|ms| *ms >= 150)
        })
        .take(8)
        .collect();
    if vals.is_empty() { None } else { Some(vals.iter().sum::<u64>() / vals.len() as u64) }
}

fn avg_tool_duration_ms(messages: &[Message]) -> Option<u64> {
    let mut total = 0u64;
    let mut count = 0u64;
    for msg in messages.iter().rev() {
        for tc in &msg.tool_calls {
            if let (Some(start), Some(end)) = (tc.started_at, tc.finished_at)
                && end >= start
            {
                total += (end - start) as u64;
                count += 1;
            }
        }
        if count >= 8 {
            break;
        }
    }
    (count > 0).then(|| (total / count).max(100))
}

fn elapsed_from(submitted_at: Option<i64>, fallback_created_at: Option<i64>) -> u64 {
    let start = submitted_at.or(fallback_created_at);
    start.map(|t| (now_millis().saturating_sub(t)).max(0) as u64).unwrap_or(0)
}

fn token_progress(completion: u64, target: u64, tps: Option<f64>) -> (Option<f64>, Option<u64>, String) {
    if completion == 0 {
        return (Some(0.02), None, "生成中".to_string());
    }
    if completion >= target {
        return (Some(0.95), Some(1200), "生成中 · 接近完成".to_string());
    }
    let frac = (completion as f64 / target as f64).clamp(0.02, 0.95);
    let eta = tps
        .filter(|t| *t > 0.05)
        .map(|t| (((target - completion) as f64 / t).max(0.8) * 1000.0).round() as u64);
    (Some(frac), eta, "生成中".to_string())
}

fn pending_assistant(messages: &[Message]) -> Option<&Message> {
    messages
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant && m.pending)
        .or_else(|| messages.iter().rev().find(|m| m.role == Role::Assistant))
}

fn active_local_progress(
    messages: &[Message],
    generating: bool,
    submitted_at: Option<i64>,
    max_tokens: u32,
    label: &str,
) -> Option<ProgressInfo> {
    if !generating {
        return None;
    }
    let pending = pending_assistant(messages);
    let elapsed_ms = elapsed_from(submitted_at, pending.map(|m| m.created_at));
    let completion = pending
        .map(|m| {
            m.stats.as_ref().and_then(|s| s.completion_tokens).unwrap_or_else(|| {
                (estimate_tokens(&m.content) + estimate_tokens(m.reasoning.as_deref().unwrap_or(""))) as u64
            })
        })
        .unwrap_or(0);
    let target = avg_completion_tokens(messages)
        .filter(|v| *v >= 32)
        .unwrap_or_else(|| (max_tokens as u64).clamp(96, 512));
    let tps = pending.and_then(|m| m.stats.as_ref().and_then(|s| s.tok_per_sec)).or_else(|| {
        if elapsed_ms >= 200 && completion > 0 {
            Some(completion as f64 / (elapsed_ms as f64 / 1000.0))
        } else {
            None
        }
    });
    let (progress, eta_ms, stage) = token_progress(completion, target, tps);
    Some(ProgressInfo {
        label: label.to_string(),
        stage,
        elapsed_ms,
        progress,
        eta_ms,
        tokens: Some(completion),
        target_tokens: Some(target),
        tok_per_sec: tps,
    })
}

fn active_dsh_progress(
    messages: &[Message],
    polling: bool,
    submitted_at: Option<i64>,
    waiting_approval: bool,
    run_state: &DshRunState,
    label: &str,
) -> Option<ProgressInfo> {
    if !polling {
        return None;
    }
    let pending = pending_assistant(messages);
    let elapsed_ms = elapsed_from(submitted_at, pending.map(|m| m.created_at));
    let tokens = pending
        .map(|m| (estimate_tokens(&m.content) + estimate_tokens(m.reasoning.as_deref().unwrap_or(""))) as u64)
        .filter(|v| *v > 0);
    let tps = if elapsed_ms >= 300 { tokens.map(|t| t as f64 / (elapsed_ms as f64 / 1000.0)) } else { None };
    let tool_calls: Vec<&ToolCallInfo> = pending.map(|m| m.tool_calls.iter().collect()).unwrap_or_default();
    let total_tools = tool_calls.len();
    let done_tools = tool_calls
        .iter()
        .filter(|tc| matches!(tc.status, Some(ToolCallStatus::Completed) | Some(ToolCallStatus::Failed)))
        .count();
    let waiting_approval = waiting_approval
        || !run_state.pending_input.is_empty()
        || tool_calls.iter().any(|tc| tc.status == Some(ToolCallStatus::WaitingApproval));
    let stage;
    let progress;
    let eta_ms;
    if waiting_approval {
        stage = "等待审批/输入".to_string();
        progress = None;
        eta_ms = None;
    } else if let Some(running) = tool_calls.iter().find(|tc| tc.status == Some(ToolCallStatus::Running)) {
        stage = if total_tools > 1 {
            format!("调用工具 {}/{}", (done_tools + 1).min(total_tools), total_tools)
        } else {
            "调用工具".to_string()
        };
        progress = if total_tools > 0 {
            Some(((done_tools as f64 + 0.5) / total_tools as f64).clamp(0.05, 0.95))
        } else {
            None
        };
        let tool_avg = avg_tool_duration_ms(messages);
        let elapsed_tool =
            running.started_at.map(|start| now_millis().saturating_sub(start).max(0) as u64).unwrap_or(0);
        eta_ms = tool_avg.map(|avg| avg.saturating_sub(elapsed_tool).max(300));
    } else if let Some(avg) = avg_turn_elapsed_ms(messages) {
        if elapsed_ms < avg {
            progress = Some((elapsed_ms as f64 / avg as f64).clamp(0.05, 0.95));
            eta_ms = Some(avg - elapsed_ms);
            stage = "思考/生成中".to_string();
        } else {
            progress = Some(0.95);
            eta_ms = Some(1200);
            stage = "思考/生成中 · 接近完成".to_string();
        }
    } else {
        progress = None;
        eta_ms = None;
        stage = "思考/生成中".to_string();
    }
    Some(ProgressInfo {
        label: label.to_string(),
        stage,
        elapsed_ms,
        progress,
        eta_ms,
        tokens,
        target_tokens: None,
        tok_per_sec: tps,
    })
}

fn model_run_progress_value(run: &ModelRun, max_tokens: u32) -> Option<ProgressInfo> {
    if run.status != ModelRunStatus::Running {
        return None;
    }
    let elapsed_ms = run.started_at.elapsed().as_millis() as u64;
    let completion = run
        .completion_tokens
        .unwrap_or_else(|| (estimate_tokens(&run.content) + estimate_tokens(&run.reasoning)) as u64);
    let target = (max_tokens as u64).clamp(96, 512);
    let tps = run.tok_per_sec.or_else(|| {
        if elapsed_ms >= 200 && completion > 0 {
            Some(completion as f64 / (elapsed_ms as f64 / 1000.0))
        } else {
            None
        }
    });
    let (progress, eta_ms, stage) = token_progress(completion, target, tps);
    Some(ProgressInfo {
        label: format!("并行 · {}", run.label),
        stage,
        elapsed_ms,
        progress,
        eta_ms,
        tokens: Some(completion),
        target_tokens: Some(target),
        tok_per_sec: tps,
    })
}

impl App {
    pub fn local_progress_active(&self) -> Option<ProgressInfo> {
        let label = format!("{} · {}", self.backend_display_name(), self.active_model_label());
        active_local_progress(
            &self.local_session.messages,
            self.local_generating,
            self.active_request_submitted_at,
            self.config.params.max_tokens,
            &label,
        )
    }

    pub fn dsh_progress_active(&self) -> Option<ProgressInfo> {
        active_dsh_progress(
            &self.dsh_messages,
            self.dsh_polling,
            self.active_request_submitted_at,
            !self.approval_queue.is_empty(),
            &self.dsh_run_state,
            "在线 DSH",
        )
    }

    pub fn active_progress(&self) -> Option<ProgressInfo> {
        match &self.backend {
            BackendKind::Dsh => self.dsh_progress_active(),
            _ => self.local_progress_active(),
        }
    }

    pub fn active_progress_short(&self) -> Option<String> {
        self.active_progress().map(|p| p.compact())
    }

    pub fn model_run_progress(&self, run: &ModelRun) -> Option<ProgressInfo> {
        model_run_progress_value(run, self.config.params.max_tokens)
    }

    pub fn message_progress(&self, assistant_id: &str) -> Option<ProgressInfo> {
        if !self.active_generating() {
            return None;
        }
        if !self.active_messages().iter().any(|m| m.id == assistant_id && m.pending) {
            return None;
        }
        self.active_progress()
    }

    pub fn model_progress_for_key(&self, key: &str) -> Option<ProgressInfo> {
        let max_tokens = self.config.params.max_tokens;
        let active_key = self.active_model_key();
        if key == active_key
            && let Some(info) = self.active_progress()
        {
            return Some(info);
        }
        if let Some(run) =
            self.model_runs.iter().find(|r| r.model_key == key && r.status == ModelRunStatus::Running)
        {
            return model_run_progress_value(run, max_tokens);
        }
        if let Some(space) = self.model_spaces.get(key) {
            if space.runtime.local_generating {
                return active_local_progress(
                    space.local_session.as_ref().map(|s| s.messages.as_slice()).unwrap_or(&[]),
                    true,
                    space.runtime.active_request_submitted_at,
                    max_tokens,
                    &format!("后台 · {} · {}", space.label, space.model),
                );
            }
            if space.runtime.dsh_polling {
                return active_dsh_progress(
                    &space.dsh_messages,
                    true,
                    space.runtime.active_request_submitted_at,
                    false,
                    &space.runtime.dsh_run_state,
                    "后台 · 在线 DSH",
                );
            }
        }
        None
    }

    /// 所有当前正在执行/运行的过程进度摘要（用于状态/调试/汇总）。
    pub fn active_progress_entries(&self) -> Vec<ProgressInfo> {
        let mut out: Vec<ProgressInfo> = Vec::new();
        if let Some(info) = self.active_progress() {
            out.push(info);
        }
        for space in self.model_spaces.values() {
            if space.runtime.local_generating {
                if let Some(info) = active_local_progress(
                    space.local_session.as_ref().map(|s| s.messages.as_slice()).unwrap_or(&[]),
                    true,
                    space.runtime.active_request_submitted_at,
                    self.config.params.max_tokens,
                    &format!("后台 · {} · {}", space.label, space.model),
                ) {
                    out.push(info);
                }
            } else if space.runtime.dsh_polling
                && let Some(info) = active_dsh_progress(
                    &space.dsh_messages,
                    true,
                    space.runtime.active_request_submitted_at,
                    false,
                    &space.runtime.dsh_run_state,
                    "后台 · 在线 DSH",
                )
            {
                out.push(info);
            }
        }
        for run in &self.model_runs {
            if let Some(info) = model_run_progress_value(run, self.config.params.max_tokens) {
                out.push(info);
            }
        }
        if self.voice.processing {
            let started = self.voice.processing_started_at.unwrap_or(self.voice.started_at);
            out.push(ProgressInfo {
                label: "语音转写".to_string(),
                stage: "转写中".to_string(),
                elapsed_ms: started.elapsed().as_millis() as u64,
                progress: None,
                eta_ms: None,
                tokens: None,
                target_tokens: None,
                tok_per_sec: None,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, content: &str, pending: bool) -> Message {
        let mut m = Message::user(content);
        m.role = role;
        m.pending = pending;
        m
    }

    #[test]
    fn local_progress_uses_history_average_and_streaming_tokens() {
        let mut messages = vec![message(Role::User, "历史问题", false)];
        let mut done = message(Role::Assistant, "历史回答", false);
        done.stats = Some(MessageStats {
            completion_tokens: Some(100),
            total_tokens: Some(130),
            elapsed_ms: Some(2000),
            ..Default::default()
        });
        messages.push(done);
        let mut pending = message(Role::Assistant, "当前正在输出部分内容", true);
        pending.created_at = now_millis() - 1200;
        pending.stats =
            Some(MessageStats { completion_tokens: Some(40), elapsed_ms: None, ..Default::default() });
        messages.push(pending);
        let info = active_local_progress(&messages, true, None, 2048, "demo").unwrap();
        assert!(info.percent().unwrap() > 0);
        assert!(info.eta_ms.is_some(), "应有预计剩余时间");
        assert!(info.summary().contains("进度"));
        assert!(info.summary().contains("预计"));
        assert!(info.bar(8).contains('█'));
        assert!(active_local_progress(&messages, false, None, 2048, "demo").is_none());
    }

    #[test]
    fn dsh_progress_handles_average_and_tool_stages() {
        let submitted = now_millis() - 2000;
        let mut messages = vec![message(Role::User, "问题", false)];
        let mut done = message(Role::Assistant, "回答", false);
        done.stats = Some(MessageStats { elapsed_ms: Some(4000), ..Default::default() });
        messages.push(done);
        let mut pending = message(Role::Assistant, "正在处理", true);
        let mut tc = ToolCallInfo {
            name: "write_file".into(),
            summary: "写入".into(),
            is_error: false,
            call_id: Some("c1".into()),
            status: Some(ToolCallStatus::Running),
            args: None,
            full_args: None,
            output: None,
            full_output: None,
            started_at: Some(now_millis() - 1000),
            finished_at: None,
        };
        pending.tool_calls.push(tc.clone());
        messages.push(pending);
        let state = DshRunState { running: true, ..Default::default() };
        let info = active_dsh_progress(&messages, true, Some(submitted), false, &state, "DSH").unwrap();
        assert!(info.stage.contains("调用工具"));
        assert!(info.progress.is_some());
        // 等待审批时显示等待且不给虚假 ETA
        let info = active_dsh_progress(&messages, true, Some(submitted), true, &state, "DSH").unwrap();
        assert_eq!(info.stage, "等待审批/输入");
        assert!(info.eta_ms.is_none());
        // 无工具调用时按历史平均时长估算
        tc.status = Some(ToolCallStatus::Completed);
        let mut pending2 = message(Role::Assistant, "继续思考", true);
        pending2.tool_calls.push(tc);
        messages.pop();
        messages.push(pending2);
        let info =
            active_dsh_progress(&messages, true, Some(now_millis() - 1000), false, &state, "DSH").unwrap();
        assert!(info.eta_ms.is_some());
    }

    #[test]
    fn model_run_progress_reports_tokens_and_eta() {
        let mut run = ModelRun {
            id: 1,
            model_key: "provider:p::m".into(),
            assistant_id: String::new(),
            backend: BackendKind::Provider("p".into()),
            label: "P".into(),
            model: "m".into(),
            prompt: "任务".into(),
            status: ModelRunStatus::Running,
            content: "流式内容".repeat(10),
            reasoning: String::new(),
            prompt_tokens: Some(10),
            completion_tokens: Some(30),
            total_tokens: Some(40),
            tok_per_sec: Some(15.0),
            started_at: Instant::now() - Duration::from_millis(900),
            elapsed_ms: 900,
            error: None,
            finished_at: None,
        };
        let info = model_run_progress_value(&run, 512).unwrap();
        assert!(info.percent().is_some());
        assert!(info.eta_ms.is_some());
        assert!(info.compact().contains("已用"));
        run.status = ModelRunStatus::Completed;
        assert!(model_run_progress_value(&run, 512).is_none());
    }
}
