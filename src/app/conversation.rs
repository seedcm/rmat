//! 项目对话明细：在 <项目>/.rmat/conversations/<会话ID>/ 保存 conversation.md 与逐轮
//! round-NNN-*.md 文件，包含用户需求、完整思考过程、工具调用信息与执行结果。

use std::path::PathBuf;

use super::*;
use crate::config::write_private_atomic;

fn safe_component(raw: &str, max_chars: usize, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            out.push(ch);
            last_dash = false;
        } else if ch.is_whitespace() || ch == '/' || ch == '\\' || ch == ':' {
            if !last_dash && !out.is_empty() {
                out.push('-');
                last_dash = true;
            }
        } else if !last_dash && !out.is_empty() {
            out.push('_');
            last_dash = true;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    let trimmed = out.trim_matches(['-', '_', '.']).to_string();
    if trimmed.is_empty() { fallback.to_string() } else { trimmed }
}

fn escape_md_fence(text: &str) -> String {
    text.replace("```", "` ` `")
}

/// 计算某会话的本地对话明细目录（<项目>/.rmat/conversations/<id> 或数据目录 conversations/<id>）。
pub(crate) fn conversation_detail_path(
    paths: &Paths,
    session_id: &str,
    project_path: &str,
) -> Option<PathBuf> {
    if session_id.trim().is_empty() {
        return None;
    }
    let base = if project_path.trim().is_empty() {
        paths.data_dir.join("conversations")
    } else {
        resolve_project_path(project_path)
            .map(|root| {
                crate::session::migrate_legacy_project_dir(&root);
                root.join(".rmat").join("conversations")
            })
            .unwrap_or_else(|| paths.data_dir.join("conversations"))
    };
    Some(base.join(safe_component(session_id, 72, "session")))
}

impl App {
    pub fn conversation_detail_dir(&self) -> Option<PathBuf> {
        let (session_id, project_path) = match &self.backend {
            BackendKind::Dsh => {
                let sid = self.dsh_active_session.clone()?;
                let project = self.dsh_project_path.trim().to_string();
                (sid, project)
            }
            BackendKind::Strata | BackendKind::Provider(_) => {
                (self.local_session.id.clone(), self.local_session.project_path.trim().to_string())
            }
        };
        conversation_detail_path(&self.paths, &session_id, &project_path)
    }

    pub(crate) fn execute_detail_command(&mut self) {
        match self.write_conversation_detail() {
            Ok(Some(path)) => {
                let text = format!(
                    "对话明细已保存到项目文件夹：\n{}\n\n包含 conversation.md（全部轮次汇总）与逐轮 round-NNN-*.md 文件，记录用户需求、思考过程、工具调用信息与执行结果；可直接单独查看，或用 /attach 附加单个轮次文件给模型精简提炼和优化。",
                    path.display()
                );
                self.push_system_notice(text);
                self.toast(
                    ToastLevel::Success,
                    format!("对话明细：{}", truncate_display(&path.display().to_string(), 72)),
                );
            }
            Ok(None) => self.toast(ToastLevel::Info, "当前会话暂无对话内容可写入明细文件夹"),
            Err(err) => self.toast(ToastLevel::Error, format!("写入对话明细失败：{err}")),
        }
    }

    pub fn write_conversation_detail(&self) -> std::io::Result<Option<PathBuf>> {
        let Some(dir) = self.conversation_detail_dir() else {
            return Ok(None);
        };
        let messages = self.active_messages();
        let has_conversation = messages.iter().any(|m| {
            !m.pending
                && matches!(m.role, Role::User | Role::Assistant)
                && (!m.content.trim().is_empty() || !m.attachments.is_empty() || !m.tool_calls.is_empty())
        });
        if !has_conversation {
            return Ok(None);
        }
        std::fs::create_dir_all(&dir)?;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("md") {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        let title = plain_title(&self.active_title()).trim().to_string();
        let title = if title.is_empty() { "未命名会话".to_string() } else { title };
        let now = now_millis();
        let session_id = match &self.backend {
            BackendKind::Dsh => self.dsh_active_session.clone().unwrap_or_default(),
            BackendKind::Strata | BackendKind::Provider(_) => self.local_session.id.clone(),
        };
        let project = self.current_project_path();
        let backend_name = self.backend_display_name();
        let model = self.active_model_label();
        let meta_header = format!(
            "# 对话明细：{title}\n\n- 会话 ID：{session_id}\n- 后端：{backend_name}\n- 模型：{model}\n- 项目路径：{}\n- 更新时间：{}\n- 消息数：{}\n",
            if project.trim().is_empty() { "（未设置）" } else { project.trim() },
            format_timestamp_secs(now),
            messages.len()
        );

        struct Round<'a> {
            user_index: Option<usize>,
            user: Option<&'a Message>,
            items: Vec<&'a Message>,
        }
        let mut preamble: Vec<&Message> = Vec::new();
        let mut rounds: Vec<Round<'_>> = Vec::new();
        let mut current: Option<Round<'_>> = None;
        for (idx, msg) in messages.iter().enumerate() {
            if msg.pending {
                continue;
            }
            if msg.role == Role::User {
                if let Some(round) = current.take() {
                    rounds.push(round);
                }
                current = Some(Round { user_index: Some(idx), user: Some(msg), items: Vec::new() });
            } else if let Some(round) = current.as_mut() {
                round.items.push(msg);
            } else {
                preamble.push(msg);
            }
        }
        if let Some(round) = current.take() {
            rounds.push(round);
        }
        if rounds.is_empty() {
            let items: Vec<&Message> =
                preamble.iter().copied().chain(messages.iter().filter(|m| !m.pending)).collect();
            rounds.push(Round { user_index: None, user: None, items });
            preamble.clear();
        }

        let mut round_files: Vec<(String, String)> = Vec::new();
        let mut conversation_body = String::new();
        if !preamble.is_empty() {
            conversation_body.push_str("## 前置系统提示\n\n");
            for msg in &preamble {
                conversation_body.push_str(&format!("- {}\n", msg.content.trim()));
            }
            conversation_body.push('\n');
        }
        for (idx, round) in rounds.iter().enumerate() {
            let number = idx + 1;
            let mut md = String::new();
            md.push_str(&meta_header);
            md.push_str(&format!("\n## 第 {number} 轮对话\n\n"));
            if let Some(user) = round.user {
                let elapsed = round
                    .user_index
                    .and_then(|ui| request_total_elapsed_ms(messages, ui))
                    .map(format_duration_ms)
                    .unwrap_or_else(|| "—".to_string());
                md.push_str(&format!(
                    "### 用户需求（提交于 {}，总耗时 {}）\n\n{}\n\n",
                    format_timestamp_secs(user.created_at),
                    elapsed,
                    user.content.trim()
                ));
                if !user.attachments.is_empty() {
                    md.push_str("#### 附件\n\n");
                    for att in &user.attachments {
                        md.push_str(&format!(
                            "- {}（{}，{} 字节）{}\n",
                            att.name,
                            att.mime,
                            att.size_bytes,
                            att.path.as_deref().map(|p| format!(" · 路径：{p}")).unwrap_or_default()
                        ));
                    }
                    md.push('\n');
                }
            }
            let mut assistant_no = 0usize;
            for msg in &round.items {
                match msg.role {
                    Role::Assistant => {
                        assistant_no += 1;
                        md.push_str(&format!("### 助手执行（#{assistant_no}）\n\n"));
                        let mut meta: Vec<String> = Vec::new();
                        if let Some(model) = msg.model.as_deref().filter(|m| !m.trim().is_empty()) {
                            meta.push(format!("模型：{model}"));
                        }
                        if let Some(stats) = &msg.stats {
                            let mut parts = vec![format!("总 {} tok", stats.total())];
                            if let Some(p) = stats.prompt_tokens {
                                parts.push(format!("输入 {p}"));
                            }
                            if let Some(c) = stats.completion_tokens {
                                parts.push(format!("输出 {c}"));
                            }
                            if let Some(ms) = stats.elapsed_ms {
                                parts.push(format!("耗时 {}", format_duration_ms(ms)));
                            }
                            if let Some(tps) = stats.tok_per_sec {
                                parts.push(format!("{tps:.1} tok/s"));
                            }
                            meta.push(parts.join(" · "));
                        }
                        if msg.pending {
                            meta.push("（生成中）".to_string());
                        }
                        if !meta.is_empty() {
                            md.push_str(&meta.join("\n- "));
                            md.push_str("\n\n");
                        }
                        if let Some(reasoning) = msg.reasoning.as_deref().filter(|r| !r.trim().is_empty()) {
                            md.push_str("#### 模型思考过程\n\n");
                            md.push_str(reasoning.trim());
                            md.push_str("\n\n");
                        }
                        if !msg.tool_calls.is_empty() {
                            md.push_str("#### 模型调用工具\n\n");
                            for (ti, call) in msg.tool_calls.iter().enumerate() {
                                let status = call
                                    .status
                                    .map(|s| match s {
                                        ToolCallStatus::Running => "执行中",
                                        ToolCallStatus::WaitingApproval => "等待审批",
                                        ToolCallStatus::Completed => "已完成",
                                        ToolCallStatus::Failed => "失败",
                                    })
                                    .unwrap_or(if call.is_error { "失败" } else { "完成" });
                                md.push_str(&format!(
                                    "**工具 {}：`{}`（{status}，{}{}）**\n\n",
                                    ti + 1,
                                    call.name,
                                    if call.is_error { "失败" } else { "正常" },
                                    call.call_id
                                        .as_deref()
                                        .map(|id| format!("，call_id：{id}"))
                                        .unwrap_or_default()
                                ));
                                if !call.summary.trim().is_empty() {
                                    md.push_str(&format!("- 摘要：{}\n", call.summary.trim()));
                                }
                                if let Some(started) = call.started_at {
                                    md.push_str(&format!("- 开始：{}\n", format_timestamp_secs(started)));
                                }
                                if let Some(finished) = call.finished_at {
                                    md.push_str(&format!("- 结束：{}\n", format_timestamp_secs(finished)));
                                }
                                if let (Some(s), Some(f)) = (call.started_at, call.finished_at)
                                    && f >= s
                                {
                                    md.push_str(&format!(
                                        "- 耗时：{}\n",
                                        format_duration_ms((f - s).max(0) as u64)
                                    ));
                                }
                                md.push('\n');
                                md.push_str("**参数**\n\n```text\n");
                                md.push_str(&escape_md_fence(call.args.as_deref().unwrap_or("（无）")));
                                md.push_str("\n```\n\n**结果/输出**\n\n```text\n");
                                md.push_str(&escape_md_fence(call.output.as_deref().unwrap_or("（无输出）")));
                                md.push_str("\n```\n\n");
                            }
                        }
                        if let Some(err) = msg.error.as_deref().filter(|e| !e.trim().is_empty()) {
                            md.push_str(&format!("#### 错误\n\n{err}\n\n"));
                        }
                        if !msg.content.trim().is_empty() {
                            md.push_str("#### 执行结果\n\n");
                            md.push_str(msg.content.trim());
                            md.push_str("\n\n");
                        }
                    }
                    Role::System => {
                        md.push_str("#### 系统提示\n\n");
                        md.push_str(msg.content.trim());
                        md.push_str("\n\n");
                    }
                    Role::User => {}
                }
            }
            let demand = round
                .user
                .map(|u| plain_title(&u.content))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("第{number}轮"));
            let slug = safe_component(&demand, 32, "round");
            let filename = format!("round-{number:03}-{slug}.md");
            let _ = write_private_atomic(&dir.join(&filename), md.as_bytes(), 0o600);
            round_files.push((filename.clone(), demand));
            conversation_body.push_str(&md);
            conversation_body.push_str("\n---\n\n");
        }
        let mut index = meta_header;
        index.push_str("\n## 逐轮明细文件\n\n");
        for (file, demand) in &round_files {
            index.push_str(&format!("- [{file}](./{file}) — {demand}\n"));
        }
        index.push('\n');
        index.push_str(&conversation_body);
        let _ = write_private_atomic(&dir.join("conversation.md"), index.as_bytes(), 0o600);
        Ok(Some(dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-detail-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        let project = root.join("proj");
        app.set_current_project_path(project.to_str().unwrap());
        (app, root)
    }

    #[test]
    fn writes_project_conversation_detail_folder_with_rounds_and_full_info() {
        let (mut app, root) = test_app();
        let project = root.join("proj");
        app.local_session.messages.push(Message::user("创建项目 MPLAYER"));
        let mut a = Message::assistant("已完成项目创建。");
        a.reasoning = Some("先分析需求，再逐文件写入。".repeat(5));
        a.model = Some("demo-model".into());
        a.tool_calls.push(ToolCallInfo {
            name: "write_file".into(),
            summary: "mplayer/Cargo.toml".into(),
            is_error: false,
            call_id: Some("call-1".into()),
            status: Some(ToolCallStatus::Completed),
            args: Some("{\"path\":\"mplayer/Cargo.toml\",\"content\":\"...\"}".into()),
            full_args: None,
            output: Some("已写入文件".into()),
            full_output: None,
            started_at: Some(1000),
            finished_at: Some(1200),
        });
        a.stats = Some(MessageStats {
            prompt_tokens: Some(10),
            completion_tokens: Some(20),
            total_tokens: Some(30),
            elapsed_ms: Some(500),
            ..Default::default()
        });
        app.local_session.messages.push(a);
        app.local_session.messages.push(Message::user("再加一个测试"));
        app.local_session.messages.push(Message::assistant("测试已添加。"));
        let dir = app.write_conversation_detail().unwrap().unwrap();
        assert_eq!(dir, project.join(".rmat").join("conversations").join(&app.local_session.id));
        let conversation = std::fs::read_to_string(dir.join("conversation.md")).unwrap();
        assert!(conversation.contains("创建项目 MPLAYER"));
        assert!(conversation.contains("模型思考过程"));
        assert!(conversation.contains("先分析需求"));
        assert!(conversation.contains("模型调用工具"));
        assert!(conversation.contains("write_file"));
        assert!(conversation.contains("已写入文件"));
        assert!(conversation.contains("已完成项目创建。"));
        assert!(conversation.contains("再加一个测试"));
        let rounds: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("round-"))
            .collect();
        assert_eq!(rounds.len(), 2);
        let first_name = rounds.iter().find(|n| n.starts_with("round-001")).unwrap();
        let first = std::fs::read_to_string(dir.join(first_name)).unwrap();
        assert!(first.contains("创建项目 MPLAYER"));
        assert!(first.contains("先分析需求"));
        assert!(first.contains("执行结果"));
        app.local_session.messages.truncate(1);
        app.write_conversation_detail().unwrap();
        let rounds_after: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("round-"))
            .collect();
        assert_eq!(rounds_after.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
