//! 聊天内容导出：Markdown / JSON / 纯文本，支持用户指定保存路径或默认导出目录。

use std::path::{Component, Path, PathBuf};

use chrono::{Local, TimeZone};
use serde_json::json;

use crate::config::{
    format_duration_ms, format_timestamp, format_timestamp_secs, resolve_project_path, write_private_atomic,
};
use crate::model::{Message, Role, request_total_elapsed_ms};
use crate::util::truncate_display;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExportOptions {
    pub include_reasoning: bool,
    pub include_tools: bool,
}

impl ExportOptions {
    pub fn full() -> Self {
        Self { include_reasoning: true, include_tools: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Json,
    PlainText,
}

impl ExportFormat {
    pub fn from_path(path: &Path) -> Self {
        match path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("json") => ExportFormat::Json,
            Some("txt") | Some("text") | Some("log") => ExportFormat::PlainText,
            _ => ExportFormat::Markdown,
        }
    }
}

/// 生成文件名用的时间戳（本地时区）。
pub fn timestamp_slug(now_ms: i64) -> String {
    match Local.timestamp_millis_opt(now_ms) {
        chrono::LocalResult::Single(dt) => dt.format("%Y%m%d-%H%M%S").to_string(),
        _ => "export".to_string(),
    }
}

pub fn sanitize_filename(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r' | '\t' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '-' || c.is_whitespace());
    if cleaned.is_empty() { "chat".to_string() } else { truncate_display(cleaned, 48).trim().to_string() }
}

pub fn default_export_path(title: &str, now_ms: i64) -> String {
    let name = format!("{}-{}.md", sanitize_filename(title), timestamp_slug(now_ms));
    match std::env::var_os("HOME") {
        Some(home) => PathBuf::from(home).join("rmat-exports").join(name).to_string_lossy().to_string(),
        None => name,
    }
}

/// 解析用户输入的路径：
/// - 空 → 默认导出目录；
/// - 以 ~ 开头 → 家目录；
/// - 相对路径 → 当前工作目录；
/// - 指向已有目录或以 / 结尾 → 目录内自动生成文件名；
/// - 没有扩展名 → 自动补 .md。
pub fn resolve_export_path(raw: &str, title: &str, now_ms: i64) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::from(default_export_path(title, now_ms));
    }
    let expanded = if trimmed == "~" {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    let mut path = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(expanded)
    };
    let looks_dir = trimmed.ends_with('/') || trimmed.ends_with(std::path::MAIN_SEPARATOR) || path.is_dir();
    if looks_dir {
        path.push(format!("{}-{}.md", sanitize_filename(title), timestamp_slug(now_ms)));
        return path;
    }
    if path.extension().is_none() {
        path.set_extension("md");
    }
    path
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn ensure_export_within_project(root: &Path, target: &Path) -> Result<(), String> {
    let root_norm = lexical_normalize(root);
    let target_norm = lexical_normalize(target);
    if !target_norm.starts_with(&root_norm) {
        return Err(format!("项目地址已设置，导出文件必须保存在项目目录内：{}", root.display()));
    }
    let mut existing = target_norm.as_path();
    while !existing.exists() {
        match existing.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => existing = parent,
            _ => break,
        }
    }
    if existing.exists() {
        let root_canon = std::fs::canonicalize(&root_norm)
            .map_err(|e| format!("读取项目目录失败：{}：{e}", root_norm.display()))?;
        let existing_canon = std::fs::canonicalize(existing)
            .map_err(|e| format!("读取导出目标目录失败：{}：{e}", existing.display()))?;
        if !existing_canon.starts_with(&root_canon) {
            return Err(format!("项目地址已设置，导出文件必须保存在项目目录内：{}", root.display()));
        }
    }
    Ok(())
}

/// 按项目地址解析导出路径：
/// - 未设置项目地址：保持原有行为（默认 ~/rmat-exports，相对路径相对 cwd，可自由指定路径）；
/// - 已设置项目地址：严格限制在项目目录内；空路径 → <项目>/.rmat/exports/<标题>-<时间>.md；
///   相对路径相对项目根；绝对路径必须落在项目目录内；越界或通过软链接逃逸会被拒绝。
pub fn resolve_export_path_in_project(
    raw: &str,
    title: &str,
    now_ms: i64,
    project_path: Option<&str>,
) -> Result<PathBuf, String> {
    let project = project_path.map(str::trim).filter(|p| !p.is_empty());
    let Some(project) = project else {
        return Ok(resolve_export_path(raw, title, now_ms));
    };
    let root = resolve_project_path(project).ok_or_else(|| "项目地址为空".to_string())?;
    crate::session::migrate_legacy_project_dir(&root);
    std::fs::create_dir_all(&root).map_err(|e| format!("创建项目目录失败：{}：{e}", root.display()))?;
    let filename = format!("{}-{}.md", sanitize_filename(title), timestamp_slug(now_ms));
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(lexical_normalize(&root.join(".rmat").join("exports").join(filename)));
    }
    let expanded = if trimmed == "~" {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    let ends_dir = trimmed.ends_with('/') || trimmed.ends_with(std::path::MAIN_SEPARATOR);
    let mut target = if expanded.is_absolute() { expanded } else { root.join(expanded) };
    let looks_dir = ends_dir || target.is_dir();
    if looks_dir {
        target = target.join(filename);
    } else if target.extension().is_none() {
        target.set_extension("md");
    }
    target = lexical_normalize(&target);
    ensure_export_within_project(&root, &target)?;
    Ok(target)
}

pub fn render_markdown(
    title: &str,
    backend: &str,
    model: &str,
    session_id: &str,
    messages: &[Message],
    options: &ExportOptions,
    now_ms: i64,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", title.trim()));
    out.push_str(&format!("- 后端：{backend}\n"));
    out.push_str(&format!("- 模型：{model}\n"));
    if !session_id.is_empty() {
        out.push_str(&format!("- 会话：{session_id}\n"));
    }
    out.push_str(&format!("- 导出时间：{}\n", format_timestamp(now_ms)));
    out.push_str(&format!("- 消息数：{}\n\n---\n\n", messages.len()));
    for (idx, msg) in messages.iter().enumerate() {
        if msg.pending {
            continue;
        }
        match msg.role {
            Role::User => {
                out.push_str("## 你\n\n");
                let elapsed = request_total_elapsed_ms(messages, idx)
                    .map(format_duration_ms)
                    .unwrap_or_else(|| "—".to_string());
                out.push_str(&format!(
                    "_提交：{} · 总耗时：{}_\n\n",
                    format_timestamp_secs(msg.created_at),
                    elapsed
                ));
                out.push_str(msg.content.trim());
                if !msg.attachments.is_empty() {
                    out.push('\n');
                    for att in &msg.attachments {
                        out.push_str(&format!("- 附件：{}\n", att.summary()));
                    }
                }
                out.push_str("\n\n");
            }
            Role::Assistant => {
                out.push_str("## RMAT\n\n");
                let mut meta: Vec<String> = Vec::new();
                if let Some(m) = msg.model.as_deref().filter(|m| !m.trim().is_empty()) {
                    meta.push(format!("模型：{m}"));
                }
                if let Some(stats) = &msg.stats {
                    let total = stats.total();
                    if total > 0 {
                        let mut parts = vec![format!("{total} tok")];
                        if let Some(p) = stats.prompt_tokens {
                            parts.push(format!("输入 {p}"));
                        }
                        if let Some(c) = stats.completion_tokens {
                            parts.push(format!("输出 {c}"));
                        }
                        meta.push(parts.join(" · "));
                    }
                }
                if !meta.is_empty() {
                    out.push_str(&format!("_{}_\n\n", meta.join(" · ")));
                }
                if options.include_reasoning
                    && let Some(reasoning) = msg.reasoning.as_deref().filter(|r| !r.trim().is_empty())
                {
                    out.push_str("> **思考过程**\n");
                    for line in reasoning.lines() {
                        out.push_str(&format!("> {line}\n"));
                    }
                    out.push('\n');
                }
                if options.include_tools && !msg.tool_calls.is_empty() {
                    for call in &msg.tool_calls {
                        let err = if call.is_error { "（失败）" } else { "" };
                        out.push_str(&format!("- **工具调用** `{}`{}：{}\n", call.name, err, call.summary));
                    }
                    out.push('\n');
                }
                if let Some(err) = msg.error.as_deref().filter(|e| !e.trim().is_empty()) {
                    out.push_str(&format!("> **错误**：{err}\n\n"));
                }
                if !msg.content.trim().is_empty() {
                    out.push_str(msg.content.trim());
                    out.push_str("\n\n");
                }
            }
            Role::System => {
                out.push_str("## 提示\n\n");
                out.push_str(msg.content.trim());
                out.push_str("\n\n");
            }
        }
    }
    out
}

pub fn render_plain(
    title: &str,
    backend: &str,
    model: &str,
    messages: &[Message],
    options: &ExportOptions,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("{title}\n后端：{backend} · 模型：{model}\n"));
    out.push_str(&"=".repeat(48));
    out.push('\n');
    for (idx, msg) in messages.iter().enumerate() {
        if msg.pending {
            continue;
        }
        match msg.role {
            Role::User => {
                let elapsed = request_total_elapsed_ms(messages, idx)
                    .map(format_duration_ms)
                    .unwrap_or_else(|| "—".to_string());
                out.push_str(&format!(
                    "\n[你] (提交 {} · 总耗时 {})\n{}\n",
                    format_timestamp_secs(msg.created_at),
                    elapsed,
                    msg.content.trim()
                ));
                for att in &msg.attachments {
                    out.push_str(&format!("[附件] {}\n", att.summary()));
                }
            }
            Role::Assistant => {
                out.push_str("\n[RMAT]");
                if let Some(m) = msg.model.as_deref().filter(|m| !m.trim().is_empty()) {
                    out.push_str(&format!(" ({m})"));
                }
                out.push('\n');
                if options.include_reasoning
                    && let Some(r) = msg.reasoning.as_deref().filter(|r| !r.trim().is_empty())
                {
                    out.push_str(&format!("[思考]\n{}\n", r.trim()));
                }
                if options.include_tools {
                    for call in &msg.tool_calls {
                        out.push_str(&format!("[工具] {}：{}\n", call.name, call.summary));
                    }
                }
                if let Some(err) = msg.error.as_deref().filter(|e| !e.trim().is_empty()) {
                    out.push_str(&format!("[错误] {err}\n"));
                }
                if !msg.content.trim().is_empty() {
                    out.push_str(msg.content.trim());
                    out.push('\n');
                }
            }
            Role::System => out.push_str(&format!("\n[提示]\n{}\n", msg.content.trim())),
        }
    }
    out
}

pub fn render_json(
    title: &str,
    backend: &str,
    model: &str,
    session_id: &str,
    messages: &[Message],
    options: &ExportOptions,
    now_ms: i64,
) -> String {
    let filtered: Vec<&Message> = messages.iter().filter(|m| !m.pending).collect();
    let value = json!({
        "title": title,
        "backend": backend,
        "model": model,
        "session_id": session_id,
        "exported_at": format_timestamp(now_ms),
        "exported_at_ms": now_ms,
        "include_reasoning": options.include_reasoning,
        "include_tools": options.include_tools,
        "messages": filtered,
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
}

#[allow(clippy::too_many_arguments)]
pub fn export_chat_to_path(
    path: &Path,
    title: &str,
    backend: &str,
    model: &str,
    session_id: &str,
    messages: &[Message],
    options: &ExportOptions,
    now_ms: i64,
) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let format = ExportFormat::from_path(path);
    let content = match format {
        ExportFormat::Markdown => {
            render_markdown(title, backend, model, session_id, messages, options, now_ms)
        }
        ExportFormat::Json => render_json(title, backend, model, session_id, messages, options, now_ms),
        ExportFormat::PlainText => render_plain(title, backend, model, messages, options),
    };
    write_private_atomic(path, content.as_bytes(), 0o600).map_err(|e| format!("写入文件失败：{e}"))?;
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::now_millis;
    use crate::model::MessageStats;

    fn sample_messages() -> Vec<Message> {
        let mut a = Message::assistant("你好！\n\n这是正文。");
        a.model = Some("demo-model".into());
        a.reasoning = Some("先思考\n再回答".into());
        a.tool_calls = vec![crate::model::ToolCallInfo {
            name: "bash".into(),
            summary: "echo hi".into(),
            is_error: false,
            ..Default::default()
        }];
        a.stats = Some(MessageStats {
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            total_tokens: Some(15),
            ..Default::default()
        });
        vec![Message::user("你好"), a]
    }

    #[test]
    fn renders_markdown_json_and_plain_with_options() {
        let msgs = sample_messages();
        let opts = ExportOptions::full();
        let md = render_markdown("测试会话", "本地 Strata", "demo-model", "s1", &msgs, &opts, now_millis());
        assert!(md.starts_with("# 测试会话"));
        assert!(md.contains("## 你"));
        assert!(md.contains("提交："));
        assert!(md.contains("总耗时："));
        assert!(md.contains("## RMAT"));
        assert!(md.contains("> **思考过程**"));
        assert!(md.contains("先思考"));
        assert!(md.contains("工具调用"));
        assert!(md.contains("15 tok"));
        let md2 = render_markdown("t", "b", "m", "", &msgs, &ExportOptions::default(), 0);
        assert!(!md2.contains("思考过程"));
        assert!(!md2.contains("工具调用"));
        let plain = render_plain("t", "b", "m", &msgs, &opts);
        assert!(plain.contains("[你]"));
        assert!(plain.contains("总耗时"));
        assert!(plain.contains("[工具] bash"));
        assert!(plain.contains("先思考"));
        let json = render_json("t", "b", "m", "s1", &msgs, &opts, 1);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["title"], "t");
        assert_eq!(parsed["messages"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["messages"][1]["reasoning"], "先思考\n再回答");
    }

    #[test]
    fn resolves_user_paths_and_extensions() {
        let root = std::env::temp_dir().join(format!("rmat-export-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("chat");
        let resolved = resolve_export_path(file.to_str().unwrap(), "标题", 0);
        assert_eq!(resolved.extension().and_then(|e| e.to_str()), Some("md"));
        let json = resolve_export_path(root.join("out.json").to_str().unwrap(), "标题", 0);
        assert_eq!(ExportFormat::from_path(&json), ExportFormat::Json);
        let dir = resolve_export_path(root.to_str().unwrap(), "标题", 0);
        assert_eq!(dir.parent().unwrap(), root.as_path());
        assert!(dir.file_name().unwrap().to_string_lossy().ends_with(".md"));
        let explicit = resolve_export_path(root.join("x.txt").to_str().unwrap(), "t", 0);
        assert_eq!(ExportFormat::from_path(&explicit), ExportFormat::PlainText);
        assert_eq!(sanitize_filename("a/b:c*?\"<>|"), "a-b-c");
        assert_eq!(sanitize_filename("   "), "chat");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exports_to_disk_with_private_permissions() {
        let root = std::env::temp_dir().join(format!("rmat-export-test-{}", uuid::Uuid::new_v4()));
        let path = root.join("nested").join("chat.md");
        let msgs = sample_messages();
        let written = export_chat_to_path(
            &path,
            "导出测试",
            "在线 DSH",
            "demo/m",
            "sid",
            &msgs,
            &ExportOptions::full(),
            now_millis(),
        )
        .unwrap();
        assert_eq!(written, path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# 导出测试"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let json_path = root.join("nested").join("chat.json");
        export_chat_to_path(&json_path, "t", "b", "m", "", &msgs, &ExportOptions::default(), 0).unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&json_path).unwrap()).is_ok()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_export_paths_stay_within_project() {
        let root = std::env::temp_dir().join(format!("rmat-export-proj-test-{}", uuid::Uuid::new_v4()));
        let proj = root.join("myproj");
        std::fs::create_dir_all(&proj).unwrap();
        let p = proj.to_string_lossy().to_string();
        let default = resolve_export_path_in_project("", "标题", 0, Some(&p)).unwrap();
        assert!(default.starts_with(proj.join(".rmat").join("exports")));
        assert!(default.extension().and_then(|e| e.to_str()) == Some("md"));
        let relative = resolve_export_path_in_project("notes/chat.txt", "t", 0, Some(&p)).unwrap();
        assert_eq!(relative, proj.join("notes").join("chat.txt"));
        let inner_abs = proj.join("out.json");
        let resolved = resolve_export_path_in_project(inner_abs.to_str().unwrap(), "t", 0, Some(&p)).unwrap();
        assert_eq!(resolved, inner_abs);
        assert!(resolve_export_path_in_project("../escape.md", "t", 0, Some(&p)).is_err());
        assert!(resolve_export_path_in_project("/tmp/rmat-escape.md", "t", 0, Some(&p)).is_err());
        let dir = resolve_export_path_in_project(proj.join("outdir").to_str().unwrap(), "t", 0, Some(&p));
        assert!(dir.unwrap().starts_with(&proj));
        let _ = std::fs::remove_dir_all(&root);
    }
}
