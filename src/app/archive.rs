//! 新会话归档：项目文件夹下 PRJ（模型产物/工作目录）与 UD（完整聊天/执行/思考/工具记录）。

use std::path::{Component, Path, PathBuf};

use super::*;
use crate::config::{
    format_duration_ms, format_timestamp_secs, now_millis, real_project_path, write_private_atomic,
};

/// 解析并创建「项目地址/文件夹」下的 PRJ 与 UD 目录，返回真实绝对路径 (base, prj, ud)。
pub(crate) fn prepare_session_archive_dirs(
    project_raw: &str,
    folder_raw: &str,
) -> Result<(String, String, String), String> {
    let project_raw = project_raw.trim();
    if project_raw.is_empty() {
        return Err("项目地址不能为空".to_string());
    }
    let project = real_project_path(project_raw, true).map_err(|e| format!("项目地址不可用：{e}"))?;
    if project.is_empty() {
        return Err("项目地址不能为空".to_string());
    }
    let project_path = PathBuf::from(&project);
    let folder_raw = folder_raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let mut rel = PathBuf::new();
    if !folder_raw.is_empty() && folder_raw != "." {
        let folder_path = Path::new(folder_raw);
        for comp in folder_path.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(part) => rel.push(part),
                Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                    return Err("文件夹必须为项目地址下的相对子目录（留空或 . 表示项目地址本身）".to_string());
                }
            }
        }
    }
    let base = if rel.as_os_str().is_empty() { project_path } else { project_path.join(rel) };
    std::fs::create_dir_all(&base).map_err(|e| format!("创建项目文件夹失败 {}：{e}", base.display()))?;
    let prj = base.join("PRJ");
    let ud = base.join("UD");
    std::fs::create_dir_all(&prj).map_err(|e| format!("创建 PRJ 目录失败 {}：{e}", prj.display()))?;
    std::fs::create_dir_all(&ud).map_err(|e| format!("创建 UD 目录失败 {}：{e}", ud.display()))?;
    let base = std::fs::canonicalize(&base).unwrap_or(base);
    let prj = std::fs::canonicalize(&prj).unwrap_or(prj);
    let ud = std::fs::canonicalize(&ud).unwrap_or(ud);
    Ok((
        base.to_string_lossy().to_string(),
        prj.to_string_lossy().to_string(),
        ud.to_string_lossy().to_string(),
    ))
}

fn md_fence(content: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for ch in content.chars() {
        if ch == char::from(96) {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    char::from(96).to_string().repeat(longest.max(2) + 1)
}

fn md_block(out: &mut String, content: &str) {
    let fence = md_fence(content);
    out.push_str(&fence);
    out.push_str("text\n");
    out.push_str(content.trim_end_matches('\n'));
    out.push('\n');
    out.push_str(&fence);
    out.push('\n');
}

fn tool_args_text(call: &ToolCallInfo) -> Option<&str> {
    call.full_args
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| call.args.as_deref().filter(|s| !s.trim().is_empty()))
}

fn tool_output_text(call: &ToolCallInfo) -> Option<&str> {
    call.full_output
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| call.output.as_deref().filter(|s| !s.trim().is_empty()))
}

fn tool_status_label(call: &ToolCallInfo) -> &'static str {
    match call.status {
        Some(ToolCallStatus::Running) => "运行中 / Running",
        Some(ToolCallStatus::WaitingApproval) => "等待审批 / Waiting for approval",
        Some(ToolCallStatus::Completed) => "已完成 / Completed",
        Some(ToolCallStatus::Failed) => "失败 / Failed",
        None => {
            if call.is_error {
                "失败 / Failed"
            } else {
                "已完成 / Completed"
            }
        }
    }
}

fn message_role_label(role: Role) -> &'static str {
    match role {
        Role::User => "用户 / User",
        Role::Assistant => "模型 / Assistant",
        Role::System => "系统 / System",
    }
}

fn format_optional_ms(value: Option<i64>) -> String {
    value.map(format_timestamp_secs).unwrap_or_else(|| "—".to_string())
}

fn stats_line(msg: &Message) -> String {
    match &msg.stats {
        Some(stats) => {
            let mut parts = Vec::new();
            if let Some(v) = stats.prompt_tokens {
                parts.push(format!("输入/Prompt {v}"));
            }
            if let Some(v) = stats.completion_tokens {
                parts.push(format!("输出/Completion {v}"));
            }
            if let Some(v) = stats.cache_read_tokens {
                parts.push(format!("缓存读/Cache read {v}"));
            }
            if let Some(v) = stats.cache_write_tokens {
                parts.push(format!("缓存写/Cache write {v}"));
            }
            parts.push(format!("总计/Total {}", stats.total()));
            if let Some(v) = stats.elapsed_ms {
                parts.push(format!("耗时/Elapsed {}", format_duration_ms(v)));
            }
            parts.join(" · ")
        }
        None => "—".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_chat_md(
    title: &str,
    backend: &str,
    model: &str,
    session_id: &str,
    project: &str,
    prj: &str,
    ud: &str,
    messages: &[Message],
    now_ms: i64,
) -> String {
    let mut out = String::new();
    out.push_str("# 完整聊天与执行记录 / Complete Chat & Execution Archive\n\n");
    out.push_str(&format!("- 会话名称 / Session: {title}\n"));
    out.push_str(&format!("- 会话 ID / Session ID: {session_id}\n"));
    out.push_str(&format!("- 后端 / Backend: {backend}\n"));
    out.push_str(&format!("- 模型 / Model: {model}\n"));
    out.push_str(&format!("- 项目地址 / Project Address: {project}\n"));
    out.push_str(&format!("- PRJ（模型产物 / Model Artifacts）: {prj}\n"));
    out.push_str(&format!("- UD（聊天与执行记录 / Chat & Execution Records）: {ud}\n"));
    out.push_str(&format!("- 更新时间 / Updated At: {}\n", format_timestamp_secs(now_ms)));
    out.push_str(&format!("- 消息数 / Messages: {}\n\n", messages.len()));
    out.push_str("> 说明：本归档完整保留用户需求、模型回答、执行结果、思考过程（中文/English 原文均完整保存，不截断）以及工具调用参数/输出/状态/耗时；结构化原始数据见 chat.json，单独视图见 thinking.md / tools.md / execution.md / project_files.md。\n\n---\n\n");
    for (idx, msg) in messages.iter().enumerate() {
        out.push_str(&format!(
            "## {}. {} · {} · {}\n\n",
            idx + 1,
            message_role_label(msg.role),
            msg.model.as_deref().unwrap_or(model),
            format_timestamp_secs(msg.created_at)
        ));
        if msg.pending {
            out.push_str("_状态 / Status: 生成中 / pending_\n\n");
        }
        match msg.role {
            Role::User => {
                if let Some(elapsed) = msg.total_elapsed_ms {
                    out.push_str(&format!("_总耗时 / Total elapsed: {}_\n\n", format_duration_ms(elapsed)));
                }
                out.push_str("### 用户需求 / User Request\n\n");
                md_block(&mut out, &msg.content);
                if !msg.attachments.is_empty() {
                    out.push_str("### 附件 / Attachments\n\n");
                    for att in &msg.attachments {
                        out.push_str(&format!("- {}\n", att.summary()));
                    }
                    out.push('\n');
                }
            }
            Role::Assistant => {
                out.push_str(&format!("_用量 / Usage: {}_\n\n", stats_line(msg)));
                out.push_str("### 执行结果与回答 / Execution Result & Response\n\n");
                if msg.content.trim().is_empty() {
                    out.push_str("（暂无正文 / No text content）\n\n");
                } else {
                    out.push_str(msg.content.trim_end_matches('\n'));
                    out.push_str("\n\n");
                }
                out.push_str("### 思考过程 / Thinking Process\n\n");
                let reasoning = msg.reasoning.as_deref().unwrap_or("").trim();
                if reasoning.is_empty() {
                    out.push_str("（无思考过程记录 / No thinking process recorded）\n\n");
                } else {
                    md_block(&mut out, reasoning);
                    out.push('\n');
                }
                if !msg.tool_calls.is_empty() {
                    out.push_str("### 工具调用 / Tool Calls\n\n");
                    for (ti, call) in msg.tool_calls.iter().enumerate() {
                        out.push_str(&format!(
                            "#### 工具 {} / Tool {} · {} · {}\n\n",
                            ti + 1,
                            ti + 1,
                            call.name,
                            tool_status_label(call)
                        ));
                        if !call.summary.trim().is_empty() {
                            out.push_str(&format!("- 摘要 / Summary: {}\n", call.summary.trim()));
                        }
                        if let Some(id) = &call.call_id {
                            out.push_str(&format!("- 调用 ID / Call ID: {id}\n"));
                        }
                        out.push_str(&format!(
                            "- 开始 / Started: {} · 结束 / Finished: {}\n",
                            format_optional_ms(call.started_at),
                            format_optional_ms(call.finished_at)
                        ));
                        if let Some(args) = tool_args_text(call) {
                            out.push_str("\n**参数 / Arguments:**\n\n");
                            md_block(&mut out, args);
                        }
                        if let Some(output) = tool_output_text(call) {
                            out.push_str("\n**输出 / Output:**\n\n");
                            md_block(&mut out, output);
                        }
                        out.push('\n');
                    }
                }
                if let Some(err) = msg.error.as_deref().filter(|e| !e.trim().is_empty()) {
                    out.push_str("### 错误 / Error\n\n");
                    md_block(&mut out, err);
                    out.push('\n');
                }
            }
            Role::System => {
                out.push_str("### 系统提示 / System Prompt\n\n");
                md_block(&mut out, &msg.content);
            }
        }
        out.push_str("---\n\n");
    }
    out
}

fn render_thinking_md(title: &str, model: &str, messages: &[Message], now_ms: i64) -> String {
    let mut out = String::new();
    out.push_str("# 思考过程全量记录 / Thinking Process Archive\n\n");
    out.push_str(&format!("- 会话名称 / Session: {title}\n"));
    out.push_str(&format!("- 模型 / Model: {model}\n"));
    out.push_str(&format!("- 更新时间 / Updated At: {}\n\n", format_timestamp_secs(now_ms)));
    out.push_str("> 说明：完整保存每轮模型的思考过程原文；中文与 English 原文均不翻译、不截断（中英文标签仅为双语说明）。\n\n");
    let mut count = 0usize;
    for (idx, msg) in messages.iter().enumerate() {
        let Some(reasoning) = msg.reasoning.as_deref().filter(|r| !r.trim().is_empty()) else {
            continue;
        };
        count += 1;
        out.push_str(&format!(
            "## 消息 #{} · {} · {}\n\n",
            idx + 1,
            msg.model.as_deref().unwrap_or(model),
            format_timestamp_secs(msg.created_at)
        ));
        md_block(&mut out, reasoning);
        out.push('\n');
    }
    if count == 0 {
        out.push_str("（暂无思考过程记录 / No thinking process recorded）\n");
    }
    out
}

fn render_tools_md(title: &str, model: &str, messages: &[Message], now_ms: i64) -> String {
    let mut out = String::new();
    out.push_str("# 工具调用全量记录 / Tool Calls Archive\n\n");
    out.push_str(&format!("- 会话名称 / Session: {title}\n"));
    out.push_str(&format!("- 模型 / Model: {model}\n"));
    out.push_str(&format!("- 更新时间 / Updated At: {}\n\n", format_timestamp_secs(now_ms)));
    out.push_str("> 说明：按消息顺序完整记录每次工具调用名称、状态、摘要、参数、输出、错误与起止时间。\n\n");
    let mut count = 0usize;
    for (idx, msg) in messages.iter().enumerate() {
        for call in &msg.tool_calls {
            count += 1;
            out.push_str(&format!(
                "## 调用 #{} · 消息 #{} · {} · {}\n\n",
                count,
                idx + 1,
                call.name,
                tool_status_label(call)
            ));
            if !call.summary.trim().is_empty() {
                out.push_str(&format!("- 摘要 / Summary: {}\n", call.summary.trim()));
            }
            if let Some(id) = &call.call_id {
                out.push_str(&format!("- 调用 ID / Call ID: {id}\n"));
            }
            out.push_str(&format!(
                "- 开始 / Started: {} · 结束 / Finished: {}\n\n",
                format_optional_ms(call.started_at),
                format_optional_ms(call.finished_at)
            ));
            if let Some(args) = tool_args_text(call) {
                out.push_str("**参数 / Arguments:**\n\n");
                md_block(&mut out, args);
                out.push('\n');
            }
            if let Some(output) = tool_output_text(call) {
                out.push_str("**输出 / Output:**\n\n");
                md_block(&mut out, output);
                out.push('\n');
            }
            out.push_str("---\n\n");
        }
    }
    if count == 0 {
        out.push_str("（暂无工具调用记录 / No tool calls recorded）\n");
    }
    out
}

fn render_execution_md(title: &str, model: &str, messages: &[Message], now_ms: i64) -> String {
    let mut out = String::new();
    out.push_str("# 执行过程与结果 / Execution Results Archive\n\n");
    out.push_str(&format!("- 会话名称 / Session: {title}\n"));
    out.push_str(&format!("- 模型 / Model: {model}\n"));
    out.push_str(&format!("- 更新时间 / Updated At: {}\n\n", format_timestamp_secs(now_ms)));
    out.push_str("> 说明：逐轮记录用户需求、模型执行结果/正文、错误、总耗时、token 用量及每次工具调用的状态与结果摘要。\n\n");
    let mut last_user: Option<&Message> = None;
    let mut turn = 0usize;
    for msg in messages {
        match msg.role {
            Role::User => {
                turn += 1;
                last_user = Some(msg);
                out.push_str(&format!(
                    "## 第 {} 轮 · 用户需求 / Turn {} · User Request · {}\n\n",
                    turn,
                    turn,
                    format_timestamp_secs(msg.created_at)
                ));
                md_block(&mut out, &msg.content);
                out.push('\n');
            }
            Role::Assistant => {
                if turn == 0 {
                    turn = 1;
                    out.push_str(&format!(
                        "## 第 {} 轮 · 模型执行 / Turn {} · Assistant Execution\n\n",
                        turn, turn
                    ));
                }
                let elapsed = last_user.and_then(|u| u.total_elapsed_ms);
                out.push_str(&format!(
                    "### 执行结果 / Result · {}\n\n",
                    msg.model.as_deref().unwrap_or(model)
                ));
                out.push_str(&format!("- 用量 / Usage: {}\n", stats_line(msg)));
                if let Some(ms) = elapsed {
                    out.push_str(&format!("- 本轮总耗时 / Turn elapsed: {}\n", format_duration_ms(ms)));
                }
                if let Some(err) = msg.error.as_deref().filter(|e| !e.trim().is_empty()) {
                    out.push_str(&format!("- 错误 / Error: {}\n", err.trim()));
                }
                out.push('\n');
                if msg.content.trim().is_empty() {
                    out.push_str("（暂无正文 / No text content）\n\n");
                } else {
                    md_block(&mut out, &msg.content);
                    out.push('\n');
                }
                if !msg.tool_calls.is_empty() {
                    out.push_str("### 工具执行结果 / Tool Execution Results\n\n");
                    for (ti, call) in msg.tool_calls.iter().enumerate() {
                        out.push_str(&format!(
                            "{}. **{}** · {} · {}\n",
                            ti + 1,
                            call.name,
                            tool_status_label(call),
                            call.summary.trim()
                        ));
                        if let Some(output) = tool_output_text(call) {
                            md_block(&mut out, output);
                            out.push('\n');
                        }
                    }
                }
                last_user = None;
            }
            Role::System => {}
        }
    }
    if turn == 0 {
        out.push_str("（暂无执行记录 / No execution records yet）\n");
    }
    out
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, u64, Option<i64>)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() {
            collect_files(root, &path, out);
        } else if meta.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);
            out.push((rel, meta.len(), mtime));
        }
    }
}

fn render_project_files_md(title: &str, prj: &str, now_ms: i64) -> String {
    let mut out = String::new();
    out.push_str("# 模型产物与项目文件清单 / Model Artifacts & Project Files\n\n");
    out.push_str(&format!("- 会话名称 / Session: {title}\n"));
    out.push_str(&format!("- PRJ 目录 / PRJ Directory: {prj}\n"));
    out.push_str(&format!("- 更新时间 / Updated At: {}\n\n", format_timestamp_secs(now_ms)));
    out.push_str("> 说明：模型通过工具或 DSH 工作目录产生的全部文件、资料、信息保存在 PRJ 目录；以下为当前文件清单（路径 / 字节数 / 修改时间）。\n\n");
    let root = Path::new(prj);
    let mut files = Vec::new();
    if root.is_dir() {
        collect_files(root, root, &mut files);
    }
    if files.is_empty() {
        out.push_str("（PRJ 暂无文件 / No files in PRJ yet）\n");
    } else {
        out.push_str(
            "| 相对路径 / Relative Path | 字节数 / Bytes | 修改时间 / Modified |\n| --- | --- | --- |\n",
        );
        for (rel, size, mtime) in &files {
            let mtime = mtime.map(format_timestamp_secs).unwrap_or_else(|| "—".to_string());
            out.push_str(&format!("| {} | {} | {} |\n", rel.replace('|', "\\|"), size, mtime));
        }
        out.push_str(&format!("\n共 {} 个文件 / Total {} files\n", files.len(), files.len()));
    }
    out
}

fn render_readme_md(title: &str, prj: &str, ud: &str, now_ms: i64) -> String {
    format!(
        "# 会话归档目录 / Session Archive\n\n- 会话名称 / Session: {title}\n- PRJ（模型产物 / Model Artifacts）: {prj}\n- UD（聊天与执行记录 / Chat & Execution Records）: {ud}\n- 更新时间 / Updated At: {}\n\n## 目录说明 / Folder Layout\n\n- PRJ/：当前模型产生的所有文件、资料、信息；本地模型工具与在线 DSH 工作目录均指向此文件夹。 / All files, materials and information produced by the model; local tool workspace and online DSH cwd point here.\n- UD/：完整聊天记录、执行结果、思考过程、工具调用信息；与项目产物分开保存。 / Complete chat records, execution results, thinking process and tool calls; stored separately from project artifacts.\n\n## UD 文件 / UD Files\n\n- chat.md：完整聊天/执行/思考/工具记录（Markdown）。 / Complete transcript (Markdown).\n- chat.json：完整结构化会话与消息原始数据（JSON）。 / Complete structured session and raw messages (JSON).\n- execution.md：逐轮执行结果、耗时、用量与工具结果。 / Per-turn execution results, elapsed, usage and tool results.\n- thinking.md：完整思考过程原文（中文/English 原文均保留，不截断）。 / Full thinking process original text (Chinese/English preserved, untruncated).\n- tools.md：完整工具调用参数、输出、状态与起止时间。 / Full tool call arguments, output, status and timings.\n- project_files.md：PRJ 当前文件清单。 / Current file manifest of PRJ.\n",
        format_timestamp_secs(now_ms)
    )
}

impl App {
    pub(crate) fn active_prj_dir(&self) -> String {
        match &self.backend {
            BackendKind::Dsh => self.dsh_prj_dir.trim().to_string(),
            BackendKind::Strata | BackendKind::Provider(_) => self.local_session.prj_dir.trim().to_string(),
        }
    }

    pub(crate) fn active_ud_dir(&self) -> String {
        match &self.backend {
            BackendKind::Dsh => self.dsh_ud_dir.trim().to_string(),
            BackendKind::Strata | BackendKind::Provider(_) => self.local_session.ud_dir.trim().to_string(),
        }
    }

    /// 把当前会话的完整记录同步写入 UD，并刷新 PRJ 文件清单。
    pub(crate) fn sync_session_archive(&self) -> Result<(), String> {
        let ud = self.active_ud_dir();
        if ud.trim().is_empty() {
            return Ok(());
        }
        let prj = self.active_prj_dir();
        let ud_path = PathBuf::from(&ud);
        std::fs::create_dir_all(&ud_path)
            .map_err(|e| format!("创建 UD 目录失败 {}：{e}", ud_path.display()))?;
        let title = self.active_title();
        let backend = self.backend_display_name();
        let model = self.active_model_label();
        let session_id = self.active_session_label();
        let project = self.current_project_path();
        let messages = self.active_messages().to_vec();
        let now = now_millis();
        let chat_md =
            render_chat_md(&title, &backend, &model, &session_id, &project, &prj, &ud, &messages, now);
        let chat_json = serde_json::to_string_pretty(&json!({
            "title": title,
            "session_id": session_id,
            "backend": backend,
            "model": model,
            "project_path": project,
            "prj_dir": prj,
            "ud_dir": ud,
            "updated_at": format_timestamp_secs(now),
            "updated_at_ms": now,
            "message_count": messages.len(),
            "messages": serde_json::to_value(&messages).unwrap_or_else(|_| json!([])),
        }))
        .unwrap_or_else(|_| "{}".to_string());
        let execution_md = render_execution_md(&title, &model, &messages, now);
        let thinking_md = render_thinking_md(&title, &model, &messages, now);
        let tools_md = render_tools_md(&title, &model, &messages, now);
        let project_files_md = render_project_files_md(&title, &prj, now);
        let readme_md = render_readme_md(&title, &prj, &ud, now);
        let files = [
            ("chat.md", chat_md),
            ("chat.json", chat_json),
            ("execution.md", execution_md),
            ("thinking.md", thinking_md),
            ("tools.md", tools_md),
            ("project_files.md", project_files_md),
            ("README.md", readme_md),
        ];
        for (name, content) in files {
            let path = ud_path.join(name);
            write_private_atomic(&path, content.as_bytes(), 0o600)
                .map_err(|e| format!("写入归档文件 {} 失败：{e}", path.display()))?;
        }
        Ok(())
    }
}
