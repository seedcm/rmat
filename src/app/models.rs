//! 多模型并行运行、模型连接/活动状态与实时 token 统计。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::dsh::{DshModelSelection, DshTurnUpdate};
use crate::hardware::estimate_tokens;

struct ParallelTarget {
    label: String,
    backend: BackendKind,
    model: String,
    spec: ParallelSpec,
}

enum ParallelSpec {
    OpenAi(OpenAiEndpoint),
    Dsh {
        client: Arc<DshClient>,
        selected_model: Option<DshModelSelection>,
        permission_preset: String,
        cwd: Option<String>,
        poll_interval: Duration,
        wait_timeout: Duration,
    },
}

fn fmt_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

impl App {
    pub(crate) fn execute_parallel_command(&mut self, args: &str) {
        let trimmed = args.trim();
        if trimmed.is_empty() || matches!(trimmed, "status" | "list" | "ls") {
            let report = self.model_status_report();
            self.push_system_notice(report);
            self.toast(ToastLevel::Info, "多模型状态已写入当前会话");
            return;
        }
        if matches!(trimmed, "clear" | "clean") {
            let before = self.model_runs.len();
            self.model_runs.retain(|run| run.status == ModelRunStatus::Running);
            let removed = before - self.model_runs.len();
            self.toast(ToastLevel::Info, format!("已清理 {removed} 条已完成/失败的并行运行记录"));
            return;
        }
        if matches!(trimmed, "stop" | "cancel") {
            self.cancel_parallel_runs();
            return;
        }
        if matches!(trimmed, "help" | "-h" | "--help") {
            let text = "多模型并行命令：\n/parallel <任务>：同时向所有已连接模型（本地 Strata、已连接自定义提供方、在线 DSH）发送任务，后台并行运行并实时显示状态/token，完成后结果写入当前会话；\n/parallel 或 /parallel status：查看全部模型连接/运行状态与实时 token；\n/parallel clear：清理已完成运行记录；\n/parallel stop：取消所有后台并行运行。";
            self.push_system_notice(text.to_string());
            self.toast(ToastLevel::Info, "并行运行帮助已写入当前会话");
            return;
        }
        self.start_parallel_runs(trimmed);
    }

    fn collect_parallel_targets(&mut self) -> (Vec<ParallelTarget>, Vec<String>) {
        let mut targets: Vec<ParallelTarget> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();

        // 本地 Strata（已连接/运行中）
        let strata_connected =
            self.strata_status.reachable || matches!(self.strata_lifecycle, StrataLifecycle::Running);
        let strata_model = self.effective_local_model();
        if strata_connected && !strata_model.trim().is_empty() {
            let endpoint = OpenAiEndpoint {
                base_url: self.strata.effective_base_url.clone(),
                api_key: self.config.strata_api_key(),
                model: strata_model.clone(),
                timeout_secs: self.config.strata.request_timeout_secs,
                label: "本地 Strata".to_string(),
                flavor: EndpointFlavor::Strata,
                params: self.request_params_strata(),
            };
            targets.push(ParallelTarget {
                label: "本地 Strata".to_string(),
                backend: BackendKind::Strata,
                model: strata_model,
                spec: ParallelSpec::OpenAi(endpoint),
            });
        } else {
            skipped.push("本地 Strata（未连接/未运行）".to_string());
        }

        // 已连接的启用自定义提供方
        let providers = self.providers.clone();
        for provider in &providers {
            if !provider.config.enabled {
                continue;
            }
            let name = provider.name();
            if !provider.reachable {
                skipped.push(format!("提供方 {name}（未连接）"));
                continue;
            }
            let chosen = self.provider_choices.get(provider.id()).map(String::as_str);
            let Some(model) = provider.effective_model(chosen) else {
                skipped.push(format!("提供方 {name}（无可用模型）"));
                continue;
            };
            let base_url = match normalize_v1_base(&provider.config.base_url) {
                Ok(url) => url,
                Err(err) => {
                    skipped.push(format!("提供方 {name}（地址无效：{err}）"));
                    continue;
                }
            };
            let endpoint = OpenAiEndpoint {
                base_url,
                api_key: provider.api_key(),
                model: model.clone(),
                timeout_secs: self.config.strata.request_timeout_secs,
                label: name.clone(),
                flavor: EndpointFlavor::OpenAiCompatible,
                params: self.request_params_generic(),
            };
            targets.push(ParallelTarget {
                label: name,
                backend: BackendKind::Provider(provider.id().to_string()),
                model,
                spec: ParallelSpec::OpenAi(endpoint),
            });
        }

        // 在线 DSH（已连接）：后台创建独立会话运行，避免干扰当前主会话
        let current_perms = self.current_permissions().clone();
        let dsh_connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        if dsh_connected {
            if let Some(client) = self.dsh_client.clone() {
                let selected_model = self.dsh_selected_model.clone();
                let model =
                    selected_model.as_ref().map(|m| m.display()).unwrap_or_else(|| "默认模型".to_string());
                let cwd = if !self.dsh_prj_dir.trim().is_empty() {
                    Some(self.dsh_prj_dir.trim().to_string())
                } else if !self.dsh_project_path.trim().is_empty() {
                    Some(self.dsh_project_path.trim().to_string())
                } else if !current_perms.workspace.trim().is_empty() {
                    Some(current_perms.workspace.trim().to_string())
                } else if !self.config.dsh.default_cwd.trim().is_empty() {
                    Some(self.config.dsh.default_cwd.trim().to_string())
                } else {
                    None
                };
                targets.push(ParallelTarget {
                    label: "在线 DSH".to_string(),
                    backend: BackendKind::Dsh,
                    model,
                    spec: ParallelSpec::Dsh {
                        client,
                        selected_model,
                        permission_preset: current_perms.dsh_preset.trim().to_string(),
                        cwd,
                        poll_interval: Duration::from_millis(
                            self.config.dsh.poll_interval_ms.clamp(100, 5000),
                        ),
                        wait_timeout: Duration::from_secs(self.config.dsh.wait_timeout_secs.clamp(30, 7200)),
                    },
                });
            }
        } else {
            skipped.push("在线 DSH（未连接）".to_string());
        }
        (targets, skipped)
    }

    pub(crate) fn start_parallel_runs(&mut self, prompt: &str) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() {
            self.toast(ToastLevel::Warn, "用法：/parallel <任务>");
            return;
        }
        let (targets, skipped) = self.collect_parallel_targets();
        if targets.is_empty() {
            self.toast(
                ToastLevel::Warn,
                "没有已连接可用的模型：请先连接本地 Strata / 自定义提供方 / 在线 DSH",
            );
            return;
        }
        let mut started_labels = Vec::new();
        for target in targets {
            self.model_run_seq = self.model_run_seq.saturating_add(1);
            let run_id = self.model_run_seq;
            started_labels.push(format!("{} · {}", target.label, target.model));
            let model_key = if matches!(target.backend, BackendKind::Dsh) {
                super::multi_model::endpoint_key(&target.backend, &self.canonical_dsh_model_key())
            } else {
                super::multi_model::endpoint_key(&target.backend, &target.model)
            };
            let selection = match &target.spec {
                ParallelSpec::Dsh { selected_model, .. } => selected_model.clone(),
                _ => None,
            };
            let (assistant_id, _) = self.prepare_parallel_model_run(
                &target.backend,
                &target.model,
                &target.label,
                selection.as_ref(),
                &prompt,
            );
            let run = ModelRun {
                id: run_id,
                model_key,
                assistant_id,
                backend: target.backend.clone(),
                label: target.label.clone(),
                model: target.model.clone(),
                prompt: prompt.clone(),
                status: ModelRunStatus::Running,
                content: String::new(),
                reasoning: String::new(),
                prompt_tokens: None,
                completion_tokens: None,
                total_tokens: None,
                tok_per_sec: None,
                started_at: Instant::now(),
                elapsed_ms: 0,
                error: None,
                finished_at: None,
            };
            self.model_runs.push(run);
            let tx = self.tx.clone();
            let http = self.http.clone();
            let task_prompt = prompt.clone();
            let handle = match target.spec {
                ParallelSpec::OpenAi(endpoint) => {
                    let label = target.label.clone();
                    tokio::spawn(async move {
                        let messages = vec![
                            json!({
                                "role": "system",
                                "content": format!(
                                    "你正在参与 RMAT 多模型并行任务（{} · {}）。请直接、完整地回答用户任务，不要调用工具；回答将作为并行结果返回给用户。",
                                    label, endpoint.model
                                )
                            }),
                            json!({"role": "user", "content": task_prompt}),
                        ];
                        let stream_tx = tx.clone();
                        let result = stream_chat_messages(&http, &endpoint, &messages, None, move |item| {
                            let _ = stream_tx.send(AppEvent::ModelRunStream { run_id, item });
                        })
                        .await;
                        let _ = tx.send(AppEvent::ModelRunDone { run_id, result });
                    })
                }
                ParallelSpec::Dsh {
                    client,
                    selected_model,
                    permission_preset,
                    cwd,
                    poll_interval,
                    wait_timeout,
                } => {
                    let tx2 = tx.clone();
                    tokio::spawn(async move {
                        let result: Result<ChatOutcome, String> = async {
                            let created = client
                                .create_session(cwd.as_deref())
                                .await
                                .map_err(|e| format!("创建 DSH 并行会话失败：{e}"))?;
                            let sid = created.session_id;
                            let _ =
                                tx2.send(AppEvent::ModelRunDshSession { run_id, session_id: sid.clone() });
                            if !permission_preset.is_empty() {
                                client
                                    .set_permission_preset(&sid, &permission_preset)
                                    .await
                                    .map_err(|e| format!("设置 DSH 权限预设失败：{e}"))?;
                            }
                            if let Some(sel) = selected_model.as_ref() {
                                client
                                    .select_model(&sid, sel)
                                    .await
                                    .map_err(|e| format!("选择 DSH 模型失败：{e}"))?;
                            }
                            let final_outcome: Arc<Mutex<Option<ChatOutcome>>> = Arc::new(Mutex::new(None));
                            let final_cb = final_outcome.clone();
                            let update_tx = tx2.clone();
                            let started = Instant::now();
                            client
                                .run_prompt_turn(
                                    &sid,
                                    &task_prompt,
                                    poll_interval,
                                    wait_timeout,
                                    move |update: DshTurnUpdate| {
                                        if let Some(msg) =
                                            update.messages.iter().rev().find(|m| m.role == Role::Assistant)
                                        {
                                            let usage = ChatUsage {
                                                prompt_tokens: msg
                                                    .stats
                                                    .as_ref()
                                                    .and_then(|s| s.prompt_tokens),
                                                completion_tokens: msg
                                                    .stats
                                                    .as_ref()
                                                    .and_then(|s| s.completion_tokens),
                                                total_tokens: msg.stats.as_ref().map(|s| s.total()),
                                            };
                                            let _ = update_tx.send(AppEvent::ModelRunUpdate {
                                                run_id,
                                                content: msg.content.clone(),
                                                reasoning: msg.reasoning.clone().unwrap_or_default(),
                                                prompt_tokens: usage.prompt_tokens,
                                                completion_tokens: usage.completion_tokens,
                                                total_tokens: usage.total_tokens,
                                            });
                                            if update.finished {
                                                let mut guard =
                                                    final_cb.lock().unwrap_or_else(|e| e.into_inner());
                                                *guard = Some(ChatOutcome {
                                                    content: msg.content.clone(),
                                                    reasoning: msg.reasoning.clone().unwrap_or_default(),
                                                    usage,
                                                    finish_reason: None,
                                                    elapsed_ms: started.elapsed().as_millis() as u64,
                                                    tool_calls: Vec::new(),
                                                });
                                            }
                                        } else if update.finished {
                                            let mut guard =
                                                final_cb.lock().unwrap_or_else(|e| e.into_inner());
                                            *guard = Some(ChatOutcome {
                                                elapsed_ms: started.elapsed().as_millis() as u64,
                                                ..Default::default()
                                            });
                                        }
                                    },
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                            let outcome = final_outcome
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .take()
                                .unwrap_or_default();
                            Ok(outcome)
                        }
                        .await;
                        let _ = tx2.send(AppEvent::ModelRunDone { run_id, result });
                    })
                }
            };
            self.model_run_tasks.insert(run_id, handle);
        }
        self.prune_model_runs();
        let skipped_note =
            if skipped.is_empty() { String::new() } else { format!("；跳过：{}", skipped.join("、")) };
        self.toast(
            ToastLevel::Info,
            format!(
                "已启动 {} 个模型并行任务：{}{}",
                started_labels.len(),
                started_labels.join("、"),
                skipped_note
            ),
        );
    }

    fn prune_model_runs(&mut self) {
        let running = self.model_runs.iter().filter(|r| r.status == ModelRunStatus::Running).count();
        let max_finished = 6usize;
        let mut finished_to_keep = max_finished;
        let mut keep: Vec<bool> = vec![true; self.model_runs.len()];
        for (idx, run) in self.model_runs.iter().enumerate().rev() {
            if run.status == ModelRunStatus::Running {
                continue;
            }
            if finished_to_keep == 0 {
                keep[idx] = false;
            } else {
                finished_to_keep -= 1;
            }
        }
        let _ = running;
        let mut idx = 0usize;
        self.model_runs.retain(|_| {
            let k = keep.get(idx).copied().unwrap_or(true);
            idx += 1;
            k
        });
    }

    pub(crate) fn cancel_parallel_runs(&mut self) {
        let n = self.model_run_tasks.len();
        for (_, handle) in self.model_run_tasks.drain() {
            handle.abort();
        }
        let now = now_millis();
        for run in &mut self.model_runs {
            if run.status == ModelRunStatus::Running {
                run.status = ModelRunStatus::Failed;
                run.error = Some("已取消".to_string());
                run.finished_at = Some(now);
                run.elapsed_ms = run.started_at.elapsed().as_millis() as u64;
            }
        }
        self.toast(ToastLevel::Info, format!("已取消 {n} 个后台并行模型任务"));
    }

    pub(crate) fn handle_model_run_stream(&mut self, run_id: u64, item: ChatStreamItem) {
        let Some((model_key, assistant_id, backend)) = self
            .model_runs
            .iter()
            .find(|r| r.id == run_id)
            .map(|r| (r.model_key.clone(), r.assistant_id.clone(), r.backend.clone()))
        else {
            return;
        };
        if !assistant_id.is_empty() {
            self.model_space_run_stream(run_id, &model_key, &assistant_id, &item);
        }
        let Some(run) = self.model_runs.iter_mut().find(|r| r.id == run_id) else {
            return;
        };
        let _ = backend;
        match item {
            ChatStreamItem::Content(text) => run.content.push_str(&text),
            ChatStreamItem::Reasoning(text) => run.reasoning.push_str(&text),
            ChatStreamItem::Usage { prompt_tokens, completion_tokens, total_tokens } => {
                if prompt_tokens.is_some() {
                    run.prompt_tokens = prompt_tokens;
                }
                if completion_tokens.is_some() {
                    run.completion_tokens = completion_tokens;
                }
                if total_tokens.is_some() {
                    run.total_tokens = total_tokens;
                }
            }
        }
    }

    pub(crate) fn handle_model_run_update(
        &mut self,
        run_id: u64,
        content: String,
        reasoning: String,
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
        total_tokens: Option<u64>,
    ) {
        if let Some(run) = self.model_runs.iter_mut().find(|r| r.id == run_id) {
            run.content = content.clone();
            run.reasoning = reasoning.clone();
            if prompt_tokens.is_some() {
                run.prompt_tokens = prompt_tokens;
            }
            if completion_tokens.is_some() {
                run.completion_tokens = completion_tokens;
            }
            if total_tokens.is_some() {
                run.total_tokens = total_tokens;
            }
        }
        if let Some((model_key, assistant_id)) = self
            .model_runs
            .iter()
            .find(|r| r.id == run_id)
            .map(|r| (r.model_key.clone(), r.assistant_id.clone()))
            && !assistant_id.is_empty()
        {
            let update = super::multi_model::ModelSpaceRunUpdate {
                content: &content,
                reasoning: &reasoning,
                prompt_tokens,
                completion_tokens,
                total_tokens,
            };
            self.model_space_run_update(run_id, &model_key, &assistant_id, &update);
        }
    }

    pub(crate) fn handle_model_run_done(&mut self, run_id: u64, result: Result<ChatOutcome, String>) {
        self.model_run_tasks.remove(&run_id);
        let now = now_millis();
        let Some(idx) = self.model_runs.iter().position(|r| r.id == run_id) else {
            return;
        };
        let elapsed_ms = self.model_runs[idx].started_at.elapsed().as_millis() as u64;
        let run_model_key = self.model_runs[idx].model_key.clone();
        let run_assistant_id = self.model_runs[idx].assistant_id.clone();
        let run_backend = self.model_runs[idx].backend.clone();
        let (status, content, label, model, error, _usage) = match result {
            Ok(outcome) => {
                let content = if outcome.content.trim().is_empty() && outcome.reasoning.trim().is_empty() {
                    "（模型没有返回内容）".to_string()
                } else {
                    outcome.content.trim().to_string()
                };
                let usage = outcome.usage.clone();
                self.model_runs[idx].content = content.clone();
                self.model_runs[idx].reasoning = outcome.reasoning.clone();
                self.model_runs[idx].prompt_tokens = usage.prompt_tokens;
                self.model_runs[idx].completion_tokens = usage.completion_tokens;
                self.model_runs[idx].total_tokens =
                    usage.total_tokens.or_else(|| match (usage.prompt_tokens, usage.completion_tokens) {
                        (Some(p), Some(c)) => Some(p + c),
                        _ => None,
                    });
                let secs = elapsed_ms as f64 / 1000.0;
                self.model_runs[idx].tok_per_sec = usage
                    .completion_tokens
                    .map(|c| if secs > 0.0 { c as f64 / secs } else { 0.0 })
                    .filter(|v| *v > 0.0);
                (
                    ModelRunStatus::Completed,
                    content,
                    self.model_runs[idx].label.clone(),
                    self.model_runs[idx].model.clone(),
                    None,
                    usage,
                )
            }
            Err(err) => {
                self.model_runs[idx].error = Some(err.clone());
                (
                    ModelRunStatus::Failed,
                    String::new(),
                    self.model_runs[idx].label.clone(),
                    self.model_runs[idx].model.clone(),
                    Some(err),
                    ChatUsage::default(),
                )
            }
        };
        let run = &mut self.model_runs[idx];
        run.status = status;
        run.elapsed_ms = elapsed_ms;
        run.finished_at = Some(now);
        let tokens = run
            .total_tokens
            .or_else(|| match (run.prompt_tokens, run.completion_tokens) {
                (Some(p), Some(c)) => Some(p + c),
                _ => run.completion_tokens,
            })
            .unwrap_or_else(|| estimate_tokens(&run.content) as u64);
        let elapsed_text = fmt_duration_ms(elapsed_ms);
        let model_text = if model.trim().is_empty() { label.clone() } else { format!("{label} · {model}") };
        let recorded_content = if error.is_none() { Some(content.clone()) } else { None };
        let recorded_error = error.clone();
        let message = if let Some(err) = error.as_deref() {
            format!("【并行模型 {model_text} 失败 · {elapsed_text}】{err}")
        } else {
            let tps =
                self.model_runs[idx].tok_per_sec.map(|v| format!(" · {v:.1} tok/s")).unwrap_or_default();
            let body = if content.chars().count() > 6000 {
                let mut out: String = content.chars().take(6000).collect();
                out.push_str("\n…（并行结果过长已截断）");
                out
            } else {
                content.clone()
            };
            format!(
                "【并行模型 {model_text} 完成 · {elapsed_text} · {} tok{}】\n{}",
                human_tokens(tokens),
                tps,
                body
            )
        };
        let completed = status == ModelRunStatus::Completed;
        let mut recorded = false;
        if !run_assistant_id.is_empty() {
            let usage = _usage;
            let outcome = super::multi_model::ModelSpaceRunOutcome {
                content: recorded_content,
                reasoning: Some(self.model_runs[idx].reasoning.clone()),
                usage,
                error: recorded_error,
                elapsed_ms,
            };
            recorded = self.model_space_run_finish(&run_model_key, &run_assistant_id, &run_backend, outcome);
        }
        self.prune_model_runs();
        if !recorded {
            self.push_system_notice(message);
        }
        self.toast(
            if completed { ToastLevel::Success } else { ToastLevel::Warn },
            format!("并行模型 {model_text} 已返回（记录已写入对应模型会话）"),
        );
    }

    pub fn model_status_entries(&self) -> Vec<ModelStatusEntry> {
        let mut entries: Vec<ModelStatusEntry> = Vec::new();
        let now = now_millis();
        let context = self.context_usage();
        let active_elapsed = self.active_request_submitted_at.map(|t| (now.saturating_sub(t)).max(0) as u64);
        let task_preview =
            self.current_request_text.as_deref().map(|t| t.replace('\n', " ")).unwrap_or_default();

        let primary_tokens = |messages: &[Message], generating: bool| -> (String, Option<f64>) {
            let Some(msg) = messages.iter().rev().find(|m| m.role == Role::Assistant) else {
                return (String::new(), None);
            };
            let est = estimate_tokens(&msg.content) + estimate_tokens(msg.reasoning.as_deref().unwrap_or(""));
            let (completion, estimated) = match msg.stats.as_ref().and_then(|s| s.completion_tokens) {
                Some(c) => (c as usize, false),
                None => (est, true),
            };
            if !generating && msg.stats.as_ref().and_then(|s| s.total_tokens).is_none() {
                return (String::new(), None);
            }
            let total = msg.stats.as_ref().map(|s| s.total()).unwrap_or(completion as u64);
            let prompt = msg.stats.as_ref().and_then(|s| s.prompt_tokens);
            let token_text = if estimated {
                format!("tok ≈{} out", human_tokens(completion as u64))
            } else {
                match prompt {
                    Some(_p) => format!(
                        "tok {} out / Σ{}",
                        human_tokens(completion as u64),
                        human_tokens(total.max(completion as u64))
                    ),
                    None => format!("tok Σ{}", human_tokens(total.max(completion as u64))),
                }
            };
            let tps = if generating && active_elapsed.unwrap_or(0) > 10 {
                let secs = active_elapsed.unwrap_or(0) as f64 / 1000.0;
                Some(completion as f64 / secs)
            } else {
                msg.stats.as_ref().and_then(|s| s.tok_per_sec)
            };
            (
                if generating {
                    token_text
                } else {
                    format!("上次 Σ{} tok", human_tokens(total.max(completion as u64)))
                },
                tps,
            )
        };

        // 本地 Strata
        {
            let connected =
                self.strata_status.reachable || matches!(self.strata_lifecycle, StrataLifecycle::Running);
            let busy = self.local_generating && matches!(self.backend, BackendKind::Strata);
            let state = if busy {
                "运行中".to_string()
            } else {
                match self.strata_lifecycle {
                    StrataLifecycle::Running => "已连接".to_string(),
                    StrataLifecycle::Starting => "启动中".to_string(),
                    StrataLifecycle::Stopping => "停止中".to_string(),
                    StrataLifecycle::Verifying => "校验中".to_string(),
                    StrataLifecycle::Unknown => "检测中".to_string(),
                    StrataLifecycle::Stopped if connected => "已连接".to_string(),
                    StrataLifecycle::Stopped => "未运行".to_string(),
                }
            };
            let model = self.effective_local_model();
            let (mut token_text, tps) =
                primary_tokens(&self.local_session.messages, busy && self.local_generating);
            let mut detail_parts: Vec<String> = Vec::new();
            if busy {
                if !task_preview.is_empty() {
                    detail_parts.push(format!("任务 \"{task_preview}\""));
                }
                if !token_text.is_empty() {
                    detail_parts.push(token_text.clone());
                }
                if let Some(tps) = tps {
                    detail_parts.push(format!("{tps:.1} tok/s"));
                }
                if let Some(info) = self.local_progress_active() {
                    detail_parts.push(info.compact());
                } else if let Some(ms) = active_elapsed {
                    detail_parts.push(fmt_duration_ms(ms));
                }
                detail_parts.push(format!(
                    "ctx {}/{}",
                    human_tokens(context.used as u64),
                    human_tokens(context.configured as u64)
                ));
            } else {
                token_text.clear();
                if !connected && let Some(err) = self.strata_status.error.as_deref() {
                    detail_parts.push(err.to_string());
                }
                detail_parts.push(format!(
                    "ctx {}/{}",
                    human_tokens(context.used as u64),
                    human_tokens(context.configured as u64)
                ));
            }
            entries.push(ModelStatusEntry {
                label: "本地 Strata".to_string(),
                model,
                state,
                detail: detail_parts.join(" · "),
                tone: if busy {
                    ModelStatusTone::Busy
                } else if connected {
                    ModelStatusTone::Connected
                } else {
                    ModelStatusTone::Muted
                },
                busy,
                connected,
            });
        }

        // 在线 DSH
        {
            let connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
            let busy = self.dsh_polling;
            let state = if busy {
                "运行中".to_string()
            } else {
                match &self.dsh_status {
                    DshConnStatus::Connected => "已连接".to_string(),
                    DshConnStatus::Connecting => "连接中".to_string(),
                    DshConnStatus::Error(_) => "连接失败".to_string(),
                    DshConnStatus::Disconnected => {
                        if self.dsh_account.is_some() {
                            "未连接".to_string()
                        } else {
                            "未登录".to_string()
                        }
                    }
                }
            };
            let model = self
                .dsh_selected_model
                .as_ref()
                .map(|m| m.display())
                .unwrap_or_else(|| "默认模型".to_string());
            let (mut token_text, tps) = primary_tokens(&self.dsh_messages, busy);
            let mut detail = Vec::new();
            if busy {
                if !task_preview.is_empty() {
                    detail.push(format!("任务 \"{task_preview}\""));
                }
                if !token_text.is_empty() {
                    detail.push(token_text.clone());
                }
                if let Some(tps) = tps {
                    detail.push(format!("{tps:.1} tok/s"));
                }
                if let Some(info) = self.dsh_progress_active() {
                    detail.push(info.compact());
                } else if let Some(ms) = active_elapsed {
                    detail.push(fmt_duration_ms(ms));
                }
            } else if let DshConnStatus::Error(err) = &self.dsh_status {
                detail.push(err.to_string());
            } else if !connected {
                detail.push("登录后自动连接".to_string());
            }
            token_text.clear();
            entries.push(ModelStatusEntry {
                label: "在线 DSH".to_string(),
                model,
                state,
                detail: detail.join(" · "),
                tone: if busy {
                    ModelStatusTone::Busy
                } else if connected {
                    ModelStatusTone::Connected
                } else if matches!(self.dsh_status, DshConnStatus::Error(_)) {
                    ModelStatusTone::Error
                } else {
                    ModelStatusTone::Muted
                },
                busy,
                connected,
            });
        }

        // 自定义提供方
        for provider in &self.providers {
            if !provider.config.enabled {
                continue;
            }
            let name = provider.name();
            let provider_backend = BackendKind::Provider(provider.id().to_string());
            let busy = self.local_generating && self.backend == provider_backend;
            let connected = provider.reachable;
            let model = provider
                .effective_model(self.provider_choices.get(provider.id()).map(String::as_str))
                .unwrap_or_else(|| "-".to_string());
            let state = if busy {
                "运行中".to_string()
            } else if connected {
                "已连接".to_string()
            } else if self.providers_probing {
                "探测中".to_string()
            } else {
                "未连接".to_string()
            };
            let (mut token_text, tps) = primary_tokens(&self.local_session.messages, busy);
            let mut detail = Vec::new();
            if busy {
                if !task_preview.is_empty() {
                    detail.push(format!("任务 \"{task_preview}\""));
                }
                if !token_text.is_empty() {
                    detail.push(token_text.clone());
                }
                if let Some(tps) = tps {
                    detail.push(format!("{tps:.1} tok/s"));
                }
                if let Some(info) = self.local_progress_active() {
                    detail.push(info.compact());
                } else if let Some(ms) = active_elapsed {
                    detail.push(fmt_duration_ms(ms));
                }
                detail.push(format!(
                    "ctx {}/{}",
                    human_tokens(context.used as u64),
                    human_tokens(context.configured as u64)
                ));
            } else if !connected && let Some(err) = provider.error.as_deref() {
                detail.push(err.to_string());
            }
            token_text.clear();
            entries.push(ModelStatusEntry {
                label: name,
                model,
                state,
                detail: detail.join(" · "),
                tone: if busy {
                    ModelStatusTone::Busy
                } else if connected {
                    ModelStatusTone::Connected
                } else if provider.error.as_deref().is_some() {
                    ModelStatusTone::Error
                } else {
                    ModelStatusTone::Muted
                },
                busy,
                connected,
            });
        }

        // 后台并行运行
        for run in &self.model_runs {
            let elapsed = if run.status == ModelRunStatus::Running {
                run.started_at.elapsed().as_millis() as u64
            } else {
                run.elapsed_ms
            };
            let completion = run
                .completion_tokens
                .unwrap_or_else(|| (estimate_tokens(&run.content) + estimate_tokens(&run.reasoning)) as u64);
            let estimated = run.completion_tokens.is_none();
            let total =
                run.total_tokens.unwrap_or_else(|| run.prompt_tokens.unwrap_or(0).saturating_add(completion));
            let tps = run.tok_per_sec.or_else(|| {
                if run.status == ModelRunStatus::Running && elapsed > 100 {
                    Some(completion as f64 / (elapsed as f64 / 1000.0))
                } else {
                    None
                }
            });
            let task = run.prompt.replace('\n', " ");
            let mut detail = vec![format!("任务 \"{task}\"")];
            detail.push(if estimated {
                format!("tok ≈{completion} out")
            } else if let Some(p) = run.prompt_tokens {
                format!("tok in {p}/out {completion} (Σ{total})")
            } else {
                format!("tok out {completion} (Σ{total})")
            });
            if let Some(tps) = tps {
                detail.push(format!("{tps:.1} tok/s"));
            }
            if let Some(info) = self.model_run_progress(run) {
                detail.push(info.compact());
            } else {
                detail.push(fmt_duration_ms(elapsed));
            }
            if let Some(err) = run.error.as_deref() {
                detail.push(err.to_string());
            }
            entries.push(ModelStatusEntry {
                label: format!("并行 · {}", run.label),
                model: run.model.clone(),
                state: match run.status {
                    ModelRunStatus::Running => "运行中".to_string(),
                    ModelRunStatus::Completed => "完成".to_string(),
                    ModelRunStatus::Failed => "失败".to_string(),
                },
                detail: detail.join(" · "),
                tone: match run.status {
                    ModelRunStatus::Running => ModelStatusTone::Busy,
                    ModelRunStatus::Completed => ModelStatusTone::Done,
                    ModelRunStatus::Failed => ModelStatusTone::Error,
                },
                busy: run.status == ModelRunStatus::Running,
                connected: false,
            });
        }

        entries.sort_by_key(|e| {
            if e.busy {
                0
            } else if e.connected {
                1
            } else if e.tone == ModelStatusTone::Done {
                2
            } else if e.tone == ModelStatusTone::Error {
                3
            } else {
                4
            }
        });
        entries
    }

    pub fn model_status_report(&self) -> String {
        let entries = self.model_status_entries();
        let connected = entries.iter().filter(|e| e.connected).count();
        let running = entries.iter().filter(|e| e.busy).count();
        let mut lines = vec![format!(
            "多模型运行状态：已连接 {} 个 · 运行中 {} 个（共 {} 行）",
            connected,
            running,
            entries.len()
        )];
        for entry in &entries {
            let icon = match entry.tone {
                ModelStatusTone::Busy => "…",
                ModelStatusTone::Connected => "●",
                ModelStatusTone::Done => "✔",
                ModelStatusTone::Error => "✖",
                ModelStatusTone::Idle | ModelStatusTone::Muted => "○",
            };
            lines.push(format!(
                "• {icon} {} · {} [{}] {}{}",
                entry.label,
                entry.model,
                entry.state,
                entry.detail,
                if entry.busy { " · 执行中" } else { "" }
            ));
        }
        lines.push("提示：/parallel <任务> 同时向所有已连接模型发起并行运行；/parallel status 查看状态；/parallel clear 清理记录；/parallel stop 取消后台运行。".to_string());
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-models-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(paths, Config::default(), tx);
        (app, root)
    }

    #[test]
    fn model_status_shows_primary_running_and_live_parallel_tokens() {
        let (mut app, root) = test_app();
        let entries = app.model_status_entries();
        assert!(entries.iter().any(|e| e.label == "本地 Strata"));
        assert!(entries.iter().any(|e| e.label == "在线 DSH"));

        // 主会话本地生成中：状态行显示任务、实时 token 估算与 ctx
        app.backend = BackendKind::Strata;
        app.local_generating = true;
        app.current_request_text = Some("生成测试报告".to_string());
        app.active_request_submitted_at = Some(now_millis() - 1200);
        app.local_session.messages.push(Message::user("生成测试报告"));
        let mut assistant = Message::assistant_pending("demo");
        assistant.content = "这是一段正在流式输出的内容".repeat(4);
        assistant.pending = true;
        app.local_session.messages.push(assistant);
        let entries = app.model_status_entries();
        let strata = entries.iter().find(|e| e.label == "本地 Strata").unwrap();
        assert!(strata.busy);
        assert!(strata.state.contains("运行中"));
        assert!(strata.detail.contains("任务"));
        assert!(strata.detail.contains("tok"));
        assert!(strata.detail.contains("ctx"));
        assert_eq!(entries[0].label, "本地 Strata", "运行中的模型应排在前面");

        // 后台并行运行：流式内容与用量实时更新，完成后写入当前会话
        app.model_runs.push(ModelRun {
            id: 1,
            model_key: "provider:p::mock-a".into(),
            assistant_id: String::new(),
            backend: BackendKind::Provider("p".into()),
            label: "模型 A".into(),
            model: "mock-a".into(),
            prompt: "并行任务".into(),
            status: ModelRunStatus::Running,
            content: String::new(),
            reasoning: String::new(),
            prompt_tokens: None,
            completion_tokens: None,
            total_tokens: None,
            tok_per_sec: None,
            started_at: Instant::now(),
            elapsed_ms: 0,
            error: None,
            finished_at: None,
        });
        app.handle_model_run_stream(1, ChatStreamItem::Content("流式输出".repeat(5)));
        std::thread::sleep(Duration::from_millis(150));
        let entries = app.model_status_entries();
        let run = entries.iter().find(|e| e.label.contains("并行")).unwrap();
        assert!(run.busy);
        assert!(run.detail.contains("tok ≈"));
        assert!(run.detail.contains("tok/s"));
        app.handle_model_run_stream(
            1,
            ChatStreamItem::Usage {
                prompt_tokens: Some(10),
                completion_tokens: Some(20),
                total_tokens: Some(30),
            },
        );
        app.handle_model_run_done(
            1,
            Ok(ChatOutcome {
                content: "并行最终结果".into(),
                usage: ChatUsage {
                    prompt_tokens: Some(10),
                    completion_tokens: Some(20),
                    total_tokens: Some(30),
                },
                ..Default::default()
            }),
        );
        let run = app.model_runs.iter().find(|r| r.id == 1).unwrap();
        assert_eq!(run.status, ModelRunStatus::Completed);
        assert_eq!(run.total_tokens, Some(30));
        assert!(app.local_session.messages.iter().any(|m| {
            m.role == Role::System && m.content.contains("并行模型") && m.content.contains("并行最终结果")
        }));

        // 状态写入会话与清理已完成运行
        app.execute_parallel_command("status");
        assert!(
            app.local_session
                .messages
                .iter()
                .any(|m| { m.role == Role::System && m.content.contains("多模型运行状态") })
        );
        app.execute_parallel_command("clear");
        assert!(app.model_runs.is_empty());

        // 没有已连接模型时 /parallel 不创建运行
        app.local_generating = false;
        app.start_parallel_runs("无连接测试");
        assert!(app.model_runs.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
