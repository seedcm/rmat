//! 文件/图片/音频附件上传、上下文用量估算与上下文压缩（/attach、/context、/compact）。

use std::path::{Path, PathBuf};

use base64::Engine as _;

use super::*;
use crate::hardware::estimate_tokens;

const MAX_PENDING_ATTACHMENTS: usize = 8;
const MAX_ATTACHMENT_BYTES: u64 = 12 * 1024 * 1024;
const MAX_INLINE_TEXT_CHARS: usize = 200_000;
const COMPACT_MIN_KEEP: usize = 2;
const COMPACT_MAX_KEEP: usize = 40;
const COMPACT_MAX_SUMMARY_CHARS: usize = 6000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsage {
    pub used: usize,
    pub configured: usize,
}

impl ContextUsage {
    pub fn percent(self) -> usize {
        if self.configured == 0 {
            0
        } else {
            ((self.used as f64 / self.configured as f64) * 100.0).round() as usize
        }
    }

    pub fn remaining(self) -> usize {
        self.configured.saturating_sub(self.used)
    }
}

fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    if trimmed == "~" {
        home
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(trimmed)
    }
}

fn collapse_text(text: &str, max_chars: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_display(&flat, max_chars)
}

fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "rst"
            | "rs"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "json"
            | "jsonl"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "java"
            | "go"
            | "rb"
            | "php"
            | "sql"
            | "csv"
            | "tsv"
            | "log"
            | "ini"
            | "conf"
            | "cfg"
            | "env"
            | "lock"
            | "gitignore"
            | "dockerfile"
            | "makefile"
            | "cmake"
            | "gradle"
            | "lua"
            | "vue"
            | "svelte"
            | "xaml"
            | "tex"
    )
}

fn guess_mime(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "json" | "jsonl" => "application/json",
        "md" | "markdown" => "text/markdown",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        _ => "text/plain",
    }
}

fn load_attachment(path: &Path) -> Result<Attachment, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取文件 {}：{e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("不是普通文件：{}", path.display()));
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "文件过大（{} 字节，上限 {} MiB）：{}",
            meta.len(),
            MAX_ATTACHMENT_BYTES / 1024 / 1024,
            path.display()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败 {}：{e}", path.display()))?;
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name =
        path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "attachment".to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let (kind, mime, text) = match ext.as_str() {
        "png" => (AttachmentKind::Image, "image/png".to_string(), None),
        "jpg" | "jpeg" => (AttachmentKind::Image, "image/jpeg".to_string(), None),
        "gif" => (AttachmentKind::Image, "image/gif".to_string(), None),
        "webp" => (AttachmentKind::Image, "image/webp".to_string(), None),
        "bmp" => (AttachmentKind::Image, "image/bmp".to_string(), None),
        "mp3" => (AttachmentKind::Audio, "audio/mpeg".to_string(), None),
        "wav" => (AttachmentKind::Audio, "audio/wav".to_string(), None),
        "ogg" | "oga" => (AttachmentKind::Audio, "audio/ogg".to_string(), None),
        "flac" => (AttachmentKind::Audio, "audio/flac".to_string(), None),
        "m4a" => (AttachmentKind::Audio, "audio/mp4".to_string(), None),
        "aac" => (AttachmentKind::Audio, "audio/aac".to_string(), None),
        _ if is_text_ext(&ext) || (!bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok()) => {
            let raw = String::from_utf8_lossy(&bytes);
            let count = raw.chars().count();
            let text = if count > MAX_INLINE_TEXT_CHARS {
                let mut out: String = raw.chars().take(MAX_INLINE_TEXT_CHARS).collect();
                out.push_str(&format!("\n…（文本附件内容过长已截断，共 {count} 字符）"));
                out
            } else {
                raw.to_string()
            };
            let mime = guess_mime(&ext).to_string();
            (AttachmentKind::File, mime, Some(text))
        }
        _ => (AttachmentKind::File, "application/octet-stream".to_string(), None),
    };
    let data_base64 =
        if text.is_some() { String::new() } else { base64::engine::general_purpose::STANDARD.encode(&bytes) };
    Ok(Attachment {
        id: uuid::Uuid::new_v4().to_string(),
        kind,
        name,
        mime,
        size_bytes: meta.len(),
        path: Some(canonical.to_string_lossy().to_string()),
        data_base64,
        text,
    })
}

fn message_tokens(m: &Message) -> usize {
    let mut total = estimate_tokens(&m.content) + 6;
    for att in &m.attachments {
        total += att.estimated_tokens();
    }
    for tc in &m.tool_calls {
        total += estimate_tokens(&tc.name)
            + estimate_tokens(tc.summary.as_str())
            + estimate_tokens(tc.args.as_deref().unwrap_or(""))
            + estimate_tokens(tc.output.as_deref().unwrap_or(""))
            + 6;
    }
    total
}

fn build_api_value(m: &Message) -> Option<Value> {
    match m.role {
        Role::System => {
            if m.content.starts_with("【上下文压缩摘要】") {
                Some(json!({"role": "system", "content": m.content}))
            } else {
                None
            }
        }
        Role::Assistant => {
            if m.pending || m.content.trim().is_empty() {
                None
            } else {
                Some(json!({"role": "assistant", "content": m.content}))
            }
        }
        Role::User => {
            if m.content.trim().is_empty() && m.attachments.is_empty() {
                None
            } else if m.attachments.is_empty() {
                Some(json!({"role": "user", "content": m.content}))
            } else {
                let mut parts: Vec<Value> = Vec::new();
                if !m.content.trim().is_empty() {
                    parts.push(json!({"type": "text", "text": m.content}));
                }
                for att in &m.attachments {
                    parts.push(json!({
                        "type": "text",
                        "text": format!("[附件 {}：{}（{}，{} 字节）]", att.kind.label(), att.name, att.mime, att.size_bytes)
                    }));
                    parts.extend(att.content_parts());
                }
                Some(json!({"role": "user", "content": parts}))
            }
        }
    }
}

fn attachment_kind_label(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::File => "文件",
        AttachmentKind::Image => "图像",
        AttachmentKind::Audio => "音频",
    }
}

impl App {
    pub(crate) fn load_attachment_for_staging(
        &self,
        raw_path: &str,
        expected: AttachmentKind,
    ) -> Result<Attachment, String> {
        let raw = raw_path.trim();
        if raw.is_empty() {
            return Err("路径不能为空".to_string());
        }
        let expanded = expand_home(raw);
        let path = if expanded.is_absolute() { expanded } else { self.local_project_root().join(expanded) };
        let att = load_attachment(&path)?;
        if att.kind != expected {
            return Err(format!(
                "类型不匹配：选择的是{}，但 {} 被识别为{}（文件名：{}）",
                attachment_kind_label(expected),
                path.display(),
                attachment_kind_label(att.kind),
                att.name
            ));
        }
        Ok(att)
    }

    pub(crate) fn submit_attach_paths(&mut self) {
        let kind = self.attach_path_kind.unwrap_or(AttachmentKind::File);
        let label = attachment_kind_label(kind);
        let raw = self.attach_path_editor.text.clone();
        let paths: Vec<&str> = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if paths.is_empty() {
            self.toast(
                ToastLevel::Warn,
                format!("请输入{label}的路径和文件名（支持多行，每行一个路径/文件名）"),
            );
            return;
        }
        let mut added = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for raw_path in paths {
            if self.pending_attachments.len() >= MAX_PENDING_ATTACHMENTS {
                errors.push(format!("最多附加 {MAX_PENDING_ATTACHMENTS} 个文件；请先发送或 /attach clear"));
                break;
            }
            match self.load_attachment_for_staging(raw_path, kind) {
                Ok(att) => {
                    self.pending_attachments.push(att);
                    added += 1;
                }
                Err(err) => errors.push(err),
            }
        }
        if added > 0 {
            self.overlay = None;
            self.attach_path_kind = None;
            self.attach_path_editor.clear();
            let mut msg = format!(
                "已添加 {added} 个{label}到暂存区（共 {} 个，下一条消息上传；Alt+U 查看/删除）",
                self.pending_attachments.len()
            );
            if let Some(first) = errors.first() {
                msg.push_str(&format!("；部分失败：{}", truncate_display(first, 60)));
            }
            self.toast(if errors.is_empty() { ToastLevel::Success } else { ToastLevel::Warn }, msg);
        } else if let Some(first) = errors.first() {
            self.toast(ToastLevel::Error, truncate_display(first, 120));
        }
    }

    pub fn context_usage(&self) -> ContextUsage {
        let configured = match &self.backend {
            BackendKind::Strata => self.effective_context_budget(self.strata_status.context_length),
            BackendKind::Provider(id) => {
                let model = self.local_session.model.clone();
                let model_ctx = self
                    .find_provider(id)
                    .and_then(|p| p.models.iter().find(|m| m.id == model).and_then(|m| m.context_length));
                self.effective_context_budget(model_ctx)
            }
            BackendKind::Dsh => (self.active_model_params().context_budget as usize).max(1024),
        };
        let mut used = 0usize;
        if !matches!(self.backend, BackendKind::Dsh) {
            let root = self.local_project_root();
            let mut system_prompt = local_tool_system_prompt(&root, self.agent_mode);
            system_prompt.push_str(&super::network::local_network_prompt(self.network_enabled));
            used += estimate_tokens(&system_prompt);
            let tools = self.local_tools_with_mcp();
            if let Ok(json) = serde_json::to_string(&tools) {
                used += estimate_tokens(&json);
            }
        }
        for msg in self.active_messages() {
            if msg.role == Role::System && !msg.content.starts_with("【上下文压缩摘要】") {
                continue;
            }
            used += message_tokens(msg);
        }
        ContextUsage { used, configured }
    }

    pub(crate) fn build_local_api_messages(&self, prompt_budget: usize, system_prompt: &str) -> Vec<Value> {
        let all: Vec<(&Message, Value, usize)> = self
            .local_session
            .messages
            .iter()
            .filter_map(|m| {
                let value = build_api_value(m)?;
                let cost = message_tokens(m);
                Some((m, value, cost))
            })
            .collect();
        let mut selected: Vec<Value> = Vec::new();
        let mut used = 0usize;
        for (_, value, cost) in all.iter().rev() {
            if !selected.is_empty() && used.saturating_add(*cost) > prompt_budget {
                break;
            }
            used = used.saturating_add(*cost);
            selected.push(value.clone());
            if used >= prompt_budget {
                break;
            }
        }
        selected.reverse();
        let mut out = Vec::with_capacity(selected.len() + 1);
        out.push(json!({"role": "system", "content": system_prompt}));
        out.extend(selected);
        out
    }

    pub(crate) fn execute_attach_command(&mut self, args: &str) {
        let tokens = super::agent::shell_words(args);
        let sub = tokens.first().map(String::as_str).unwrap_or("list");
        match sub {
            "" | "list" | "ls" => {
                if self.pending_attachments.is_empty() {
                    let usage = "待发送附件：无。用法：/attach <文件路径>（支持图片 png/jpg/gif/webp/bmp、音频 mp3/wav/ogg/flac/m4a/aac、文本/代码文件与其他二进制文件；可多次附加）；/attach remove <序号>；/attach clear。附加后随下一条消息上传给模型。";
                    self.toast(ToastLevel::Info, truncate_display(usage, 120));
                    self.push_system_notice(usage.to_string());
                } else {
                    let mut text = format!("待发送附件（{} 个）：\n", self.pending_attachments.len());
                    for (idx, att) in self.pending_attachments.iter().enumerate() {
                        text.push_str(&format!(
                            "{}. {} — {}\n",
                            idx + 1,
                            att.summary(),
                            att.path.as_deref().unwrap_or("")
                        ));
                    }
                    text.push_str("下一条消息发送时上传；/attach remove <序号> 移除，/attach clear 清空。");
                    self.push_system_notice(text);
                    self.toast(ToastLevel::Info, "附件列表已写入当前会话");
                }
            }
            "clear" => {
                let n = self.pending_attachments.len();
                self.pending_attachments.clear();
                self.toast(ToastLevel::Info, format!("已清空 {n} 个待发送附件"));
            }
            "remove" | "rm" => {
                let Some(raw) = tokens.get(1) else {
                    self.toast(ToastLevel::Warn, "用法：/attach remove <序号>");
                    return;
                };
                let Ok(index) = raw.parse::<usize>() else {
                    self.toast(ToastLevel::Warn, "附件序号必须是数字");
                    return;
                };
                if index == 0 || index > self.pending_attachments.len() {
                    self.toast(ToastLevel::Warn, format!("附件序号超出范围：{index}"));
                    return;
                }
                let att = self.pending_attachments.remove(index - 1);
                self.toast(ToastLevel::Info, format!("已移除附件：{}", att.name));
            }
            "help" | "-h" | "--help" => {
                let usage = "附件命令：/attach <文件路径> 添加；/attach 不带参数查看待发送附件；/attach remove <序号>；/attach clear。支持图片、音频、文本/代码与其他文件（单文件上限 12 MiB，最多 8 个）；文本文件会内联为上下文，图片以 image_url、mp3/wav 音频以 input_audio、其他二进制以 file 多模态内容发送给本地模型。";
                self.push_system_notice(usage.to_string());
                self.toast(ToastLevel::Info, "附件用法已写入当前会话");
            }
            _ => {
                if self.pending_attachments.len() >= MAX_PENDING_ATTACHMENTS {
                    self.toast(
                        ToastLevel::Warn,
                        format!("最多附加 {MAX_PENDING_ATTACHMENTS} 个文件；请先发送或 /attach clear"),
                    );
                    return;
                }
                let raw_path = tokens.join(" ");
                let expanded = expand_home(&raw_path);
                let path =
                    if expanded.is_absolute() { expanded } else { self.local_project_root().join(expanded) };
                match load_attachment(&path) {
                    Ok(att) => {
                        let summary = att.summary();
                        self.pending_attachments.push(att);
                        self.toast(
                            ToastLevel::Success,
                            format!(
                                "已附加：{}（待发送 {} 个，下一条消息上传）",
                                truncate_display(&summary, 70),
                                self.pending_attachments.len()
                            ),
                        );
                    }
                    Err(err) => self.toast(ToastLevel::Error, err),
                }
            }
        }
    }

    pub(crate) fn execute_context_command(&mut self) {
        let usage = self.context_usage();
        let pct = usage.percent();
        let messages = self.active_messages().len();
        let attachments: usize = self.active_messages().iter().map(|m| m.attachments.len()).sum();
        let prompt_budget = self.prompt_budget(usage.configured);
        let auto = self.config.context.auto_compact;
        let threshold = self.config.context.auto_compact_threshold.clamp(30, 95);
        let keep = self.config.context.keep_messages.clamp(2, 40);
        let threshold_tokens = prompt_budget.saturating_mul(threshold as usize) / 100;
        let mut lines = vec![
            "上下文用量（实时估算）".to_string(),
            format!("• 已使用：{}（{} tokens）", human_tokens(usage.used as u64), usage.used),
            format!(
                "• 当前设定：{}（{} tokens）——当前模型有效 context_budget = {}，max_tokens = {}（可在 F2 服务设置 → 模型设置按模型独立设置）",
                human_tokens(usage.configured as u64),
                usage.configured,
                self.active_model_params().context_budget,
                self.active_model_params().max_tokens
            ),
            format!(
                "• 使用率：{}%；剩余约 {} tokens；请求提示预算约 {} tokens",
                pct,
                human_tokens(usage.remaining() as u64),
                human_tokens(prompt_budget as u64)
            ),
            format!(
                "• 当前会话消息：{} 条；附件：{} 个；待发送附件：{} 个",
                messages,
                attachments,
                self.pending_attachments.len()
            ),
            format!(
                "• 自动压缩：{}（提示预算 {}% 触发线 ≈ {} tokens；默认保留最近 {} 条；[context]）",
                if auto { "开启" } else { "关闭" },
                threshold,
                human_tokens(threshold_tokens as u64),
                keep
            ),
            "• 手动压缩：/compact [保留条数]（/compress）；自动压缩开关/阈值：/autocompact on|off|threshold N|keep N|status"
                .to_string(),
        ];
        if pct >= 90 {
            if auto && !matches!(self.backend, BackendKind::Dsh) {
                lines.push(
                    "⚠ 上下文接近或超过设定上限：自动压缩已开启，下次本地请求/完成后会按阈值压缩；也可立即 /compact 或 /new 新建会话。"
                        .to_string(),
                );
            } else {
                lines.push("⚠ 上下文接近或超过设定上限：建议立即 /compact 或 /new 新建会话。".to_string());
            }
        } else if pct >= 70 {
            lines.push("提示：上下文已使用超过 70%，可考虑 /compact 压缩。".to_string());
        }
        let text = lines.join("\n");
        self.push_system_notice(text);
        self.toast(
            ToastLevel::Info,
            format!(
                "上下文：已用 {} / 设定 {}（{}%）",
                human_tokens(usage.used as u64),
                human_tokens(usage.configured as u64),
                pct
            ),
        );
    }

    pub(crate) fn execute_autocompact_command(&mut self, args: &str) {
        let tokens = super::agent::shell_words(args);
        let sub = tokens.first().map(String::as_str).unwrap_or("status");
        match sub {
            "" | "status" => {
                let usage = self.context_usage();
                let prompt_budget = self.prompt_budget(usage.configured);
                let threshold = self.config.context.auto_compact_threshold.clamp(30, 95);
                let keep = self.config.context.keep_messages.clamp(2, 40);
                let threshold_tokens = prompt_budget.saturating_mul(threshold as usize) / 100;
                let on = self.config.context.auto_compact;
                let trigger = if !on {
                    "自动压缩已关闭".to_string()
                } else if matches!(self.backend, BackendKind::Dsh) {
                    "DSH 后端由远端管理上下文；自动压缩仅用于本地模型".to_string()
                } else if usage.used >= threshold_tokens {
                    "已达到阈值：下次本地请求前或当前回合完成后会自动压缩".to_string()
                } else {
                    "未达到阈值".to_string()
                };
                let text = format!(
                    "自动上下文压缩（本地模型）\n• 状态：{}；触发阈值：{}%（提示预算 {} tokens 的 {}% ≈ {} tokens）\n• 保留消息：默认最近 {} 条（自动压缩后仍超过阈值时会保留最近 2 条再压缩一次）；手动 /compact [N] 可指定本次保留条数（{}-{}）\n• 当前上下文：已用 {} / 设定 {}（{}%），提示预算约 {} tokens；{}\n• 配置：[context] auto_compact / auto_compact_threshold / keep_messages\n• 命令：/compact [保留条数]（/compress）；/autocompact on|off|toggle|threshold <30-95>|keep <2-40>|status",
                    if on { "开启" } else { "关闭" },
                    threshold,
                    human_tokens(prompt_budget as u64),
                    threshold,
                    human_tokens(threshold_tokens as u64),
                    keep,
                    COMPACT_MIN_KEEP,
                    COMPACT_MAX_KEEP,
                    human_tokens(usage.used as u64),
                    human_tokens(usage.configured as u64),
                    usage.percent(),
                    human_tokens(prompt_budget as u64),
                    trigger
                );
                self.push_system_notice(text);
                self.toast(
                    ToastLevel::Info,
                    format!(
                        "自动压缩：{} · 阈值 {}% · 保留 {} 条",
                        if on { "开启" } else { "关闭" },
                        threshold,
                        keep
                    ),
                );
            }
            "on" | "enable" => {
                self.config.context.auto_compact = true;
                self.context_normalize();
                self.persist_config();
                self.toast(
                    ToastLevel::Success,
                    format!(
                        "自动压缩已开启：本地上下文达到提示预算 {}% 时自动压缩（保留最近 {} 条）",
                        self.config.context.auto_compact_threshold, self.config.context.keep_messages
                    ),
                );
            }
            "off" | "disable" => {
                self.config.context.auto_compact = false;
                self.context_normalize();
                self.persist_config();
                self.toast(ToastLevel::Info, "自动压缩已关闭；仍可用 /compact 手动压缩上下文");
            }
            "toggle" => {
                self.config.context.auto_compact = !self.config.context.auto_compact;
                self.context_normalize();
                self.persist_config();
                self.toast(
                    ToastLevel::Info,
                    format!("自动压缩已{}", if self.config.context.auto_compact { "开启" } else { "关闭" }),
                );
            }
            "threshold" => {
                let Some(raw) = tokens.get(1) else {
                    self.toast(ToastLevel::Warn, "用法：/autocompact threshold <30-95>");
                    return;
                };
                match raw.parse::<u8>() {
                    Ok(value) if (30..=95).contains(&value) => {
                        self.config.context.auto_compact_threshold = value;
                        self.context_normalize();
                        self.persist_config();
                        self.toast(ToastLevel::Success, format!("自动压缩阈值已设为提示预算的 {value}%"));
                    }
                    _ => self.toast(ToastLevel::Warn, "阈值需为 30–95 的整数（占提示预算百分比）"),
                }
            }
            "keep" => {
                let Some(raw) = tokens.get(1) else {
                    self.toast(ToastLevel::Warn, "用法：/autocompact keep <2-40>");
                    return;
                };
                match raw.parse::<usize>() {
                    Ok(value) if (COMPACT_MIN_KEEP..=COMPACT_MAX_KEEP).contains(&value) => {
                        self.config.context.keep_messages = value;
                        self.context_normalize();
                        self.persist_config();
                        self.toast(ToastLevel::Success, format!("自动压缩默认保留最近 {value} 条消息"));
                    }
                    _ => self.toast(ToastLevel::Warn, "保留条数需为 2–40 的整数"),
                }
            }
            _ => self.toast(
                ToastLevel::Warn,
                "用法：/autocompact [on|off|toggle|threshold <30-95>|keep <2-40>|status]",
            ),
        }
    }

    fn context_normalize(&mut self) {
        self.config.context.normalize();
    }

    pub(crate) fn compact_context(&mut self, args: &str) {
        let raw = args.trim();
        if raw.eq_ignore_ascii_case("status") {
            self.execute_autocompact_command("status");
            return;
        }
        if let Some(rest) = raw.strip_prefix("auto")
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            self.execute_autocompact_command(rest.trim());
            return;
        }
        let keep = if raw.is_empty() {
            self.config.context.keep_messages
        } else {
            let value = raw.strip_prefix("keep=").unwrap_or(raw).trim();
            match value.parse::<usize>() {
                Ok(n) if (COMPACT_MIN_KEEP..=COMPACT_MAX_KEEP).contains(&n) => n,
                _ => {
                    self.toast(
                        ToastLevel::Warn,
                        format!(
                            "用法：/compact [保留最近消息数 {COMPACT_MIN_KEEP}-{COMPACT_MAX_KEEP}]（也可 /compact auto on|off|threshold N）"
                        ),
                    );
                    return;
                }
            }
        };
        if self.any_generating() || !self.queue.is_empty() {
            self.toast(ToastLevel::Warn, "当前请求或排队请求未完成：请等待完成或取消后再压缩上下文");
            return;
        }
        let keep = keep.clamp(COMPACT_MIN_KEEP, COMPACT_MAX_KEEP);
        let is_dsh = matches!(self.backend, BackendKind::Dsh);
        let len = if is_dsh { self.dsh_messages.len() } else { self.local_session.messages.len() };
        if len <= keep {
            self.toast(
                ToastLevel::Info,
                format!("消息较少（{len} 条），无需压缩上下文（保留最近 {keep} 条）"),
            );
            return;
        }
        let Some(outcome) = self.compact_messages_inner(keep, COMPACT_MAX_SUMMARY_CHARS) else {
            self.toast(ToastLevel::Info, "当前没有可压缩的较早消息");
            return;
        };
        if outcome.is_dsh {
            self.toast(
                ToastLevel::Success,
                format!(
                    "已压缩本地显示/缓存上下文：约 {} → {} tokens（DSH 服务端上下文仍由远端管理）",
                    human_tokens(outcome.before_tokens as u64),
                    human_tokens(outcome.after_tokens as u64)
                ),
            );
        } else {
            self.toast(
                ToastLevel::Success,
                format!(
                    "上下文已压缩：约 {} → {} tokens（保留最近 {} 条消息 + 摘要）",
                    human_tokens(outcome.before_tokens as u64),
                    human_tokens(outcome.after_tokens as u64),
                    outcome.recent
                ),
            );
        }
    }

    fn compact_messages_inner(&mut self, keep: usize, max_summary_chars: usize) -> Option<CompactOutcome> {
        let is_dsh = matches!(self.backend, BackendKind::Dsh);
        let messages = if is_dsh { self.dsh_messages.clone() } else { self.local_session.messages.clone() };
        let keep = keep.clamp(COMPACT_MIN_KEEP, COMPACT_MAX_KEEP).min(messages.len());
        if messages.len() <= keep {
            return None;
        }
        let before_tokens = self.context_usage().used;
        let split = messages.len() - keep;
        let older = &messages[..split];
        let recent = messages[split..].to_vec();
        let older_tokens: usize = older.iter().map(message_tokens).sum();
        let all_message_tokens: usize = messages.iter().map(message_tokens).sum();
        let mut summary_lines: Vec<String> = Vec::new();
        summary_lines.push(format!(
            "【上下文压缩摘要】已压缩 {} 条早期消息（约 {} tokens），保留最近 {} 条消息。摘要为 RMAT 自动提取，请结合最近消息继续任务。",
            older.len(),
            human_tokens(all_message_tokens as u64),
            recent.len()
        ));
        for msg in older {
            match msg.role {
                Role::User => {
                    let demand = collapse_text(&msg.content, 220);
                    if !demand.is_empty() {
                        let mut line = format!("- 用户需求：{demand}");
                        if !msg.attachments.is_empty() {
                            let names: Vec<String> = msg
                                .attachments
                                .iter()
                                .map(|a| format!("{} {}", a.kind.label(), a.name))
                                .collect();
                            line.push_str(&format!("（附件：{}）", names.join("、")));
                        }
                        summary_lines.push(line);
                    }
                }
                Role::Assistant => {
                    let content = collapse_text(&msg.content, 240);
                    if !content.is_empty() {
                        summary_lines.push(format!("- 助手结论：{content}"));
                    }
                    for tc in &msg.tool_calls {
                        let args = collapse_text(tc.args.as_deref().unwrap_or(""), 80);
                        let out_text = collapse_text(tc.output.as_deref().unwrap_or(""), 100);
                        let status = if tc.is_error { "失败" } else { "完成" };
                        summary_lines.push(format!(
                            "- 工具 {}（{}）{}{}{}",
                            tc.name,
                            status,
                            if tc.summary.is_empty() {
                                String::new()
                            } else {
                                format!(" {}", collapse_text(&tc.summary, 60))
                            },
                            if args.is_empty() { String::new() } else { format!(" 参数 {args}") },
                            if out_text.is_empty() { String::new() } else { format!(" → {out_text}") },
                        ));
                    }
                }
                Role::System => {
                    if msg.content.starts_with("【上下文压缩摘要】") {
                        summary_lines.push(collapse_text(&msg.content, 600));
                    }
                }
            }
        }
        let header = summary_lines.first().cloned().unwrap_or_default();
        let mut body_lines = summary_lines[1..].to_vec();
        let mut total_chars = header.chars().count();
        let mut kept_lines: Vec<String> = Vec::new();
        for line in body_lines.drain(..).rev() {
            let cost = line.chars().count() + 1;
            if total_chars + cost > max_summary_chars && !kept_lines.is_empty() {
                break;
            }
            total_chars += cost;
            kept_lines.push(line);
        }
        kept_lines.reverse();
        let total_body = summary_lines.len().saturating_sub(1);
        // 保证压缩后的摘要确实比被压缩的早期消息更小；必要时丢弃更早的摘要条目。
        let summary = loop {
            let mut built = header.clone();
            if kept_lines.len() < total_body {
                built.push_str("\n…（更早的摘要条目已省略）");
            }
            for line in &kept_lines {
                built.push('\n');
                built.push_str(line);
            }
            if estimate_tokens(&built) < older_tokens || kept_lines.is_empty() {
                break built;
            }
            kept_lines.remove(0);
        };
        let mut summary_msg = Message::system(summary);
        summary_msg.created_at = now_millis();
        let mut next_messages = Vec::with_capacity(recent.len() + 1);
        next_messages.push(summary_msg);
        next_messages.extend(recent.iter().cloned());
        if is_dsh {
            self.dsh_messages = next_messages;
            self.save_dsh_cache();
        } else {
            self.local_session.messages = next_messages;
            self.local_session.touch();
            self.save_local_session();
        }
        self.scroll = 0;
        self.think_scroll = 0;
        self.tool_scroll = 0;
        let after_tokens = self.context_usage().used;
        Some(CompactOutcome { recent: recent.len(), before_tokens, after_tokens, is_dsh })
    }

    /// 本地模型上下文达到阈值时自动压缩较早消息（保留最近消息 + 摘要）。
    /// 在本地请求构建前和回合正常完成后调用；DSH 后端由远端管理上下文，不自动压缩。
    pub(crate) fn maybe_auto_compact_local(&mut self, prompt_budget: usize) -> bool {
        if !self.config.context.auto_compact || matches!(self.backend, BackendKind::Dsh) {
            return false;
        }
        let threshold_pct = self.config.context.auto_compact_threshold.clamp(30, 95) as usize;
        let threshold_tokens = prompt_budget.saturating_mul(threshold_pct) / 100;
        if threshold_tokens == 0 {
            return false;
        }
        let before = self.context_usage().used;
        if before < threshold_tokens {
            return false;
        }
        let keep_cfg = self.config.context.keep_messages.clamp(COMPACT_MIN_KEEP, COMPACT_MAX_KEEP);
        let mut compacted = false;
        let mut recent_last = 0usize;
        for attempt in 0..2 {
            if self.context_usage().used < threshold_tokens {
                break;
            }
            let len = self.local_session.messages.len();
            if len <= COMPACT_MIN_KEEP {
                break;
            }
            let keep = if attempt == 0 {
                if len > keep_cfg { keep_cfg } else { COMPACT_MIN_KEEP }
            } else {
                COMPACT_MIN_KEEP
            };
            if len <= keep {
                break;
            }
            let Some(outcome) = self.compact_messages_inner(keep, COMPACT_MAX_SUMMARY_CHARS) else {
                break;
            };
            compacted = true;
            recent_last = outcome.recent;
        }
        if !compacted {
            return false;
        }
        let after = self.context_usage().used;
        self.toast(
            ToastLevel::Success,
            format!(
                "自动压缩上下文：约 {} → {} tokens（保留最近 {} 条 + 摘要）",
                human_tokens(before as u64),
                human_tokens(after as u64),
                recent_last
            ),
        );
        self.push_system_notice(format!(
            "【自动压缩】本地上下文达到 {}% 提示预算阈值（约 {} tokens），已自动压缩较早消息：约 {} → {} tokens，保留最近 {} 条消息 + 摘要。可随时 /compact 手动压缩，/autocompact 调整自动压缩。",
            threshold_pct,
            human_tokens(threshold_tokens as u64),
            human_tokens(before as u64),
            human_tokens(after as u64),
            recent_last
        ));
        true
    }
}

struct CompactOutcome {
    recent: usize,
    before_tokens: usize,
    after_tokens: usize,
    is_dsh: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-context-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(paths, Config::default(), tx);
        (app, root)
    }

    #[test]
    fn attach_text_image_audio_and_build_multimodal_messages() {
        let (mut app, root) = test_app();
        let project = root.join("proj");
        app.set_current_project_path(project.to_str().unwrap());
        std::fs::write(project.join("note.txt"), "hello attachment").unwrap();
        std::fs::write(project.join("pic.png"), [0x89u8, b'P', b'N', b'G', 1, 2, 3]).unwrap();
        std::fs::write(project.join("sound.wav"), b"RIFF....WAVE").unwrap();
        app.execute_command("attach", "note.txt");
        app.execute_command("attach", "pic.png");
        app.execute_command("attach", "sound.wav");
        assert_eq!(app.pending_attachments.len(), 3);
        assert_eq!(app.pending_attachments[0].kind, AttachmentKind::File);
        assert_eq!(app.pending_attachments[0].text.as_deref(), Some("hello attachment"));
        assert_eq!(app.pending_attachments[1].kind, AttachmentKind::Image);
        assert_eq!(app.pending_attachments[1].mime, "image/png");
        assert!(!app.pending_attachments[1].data_base64.is_empty());
        assert_eq!(app.pending_attachments[2].kind, AttachmentKind::Audio);
        assert_eq!(app.pending_attachments[2].mime, "audio/wav");
        let parts = app.pending_attachments[1].content_parts();
        assert_eq!(parts[0]["type"], "image_url");
        assert!(parts[0]["image_url"]["url"].as_str().unwrap().starts_with("data:image/png;base64,"));
        let audio_parts = app.pending_attachments[2].content_parts();
        assert_eq!(audio_parts[0]["type"], "input_audio");
        assert_eq!(audio_parts[0]["input_audio"]["format"], "wav");
        let text_parts = app.pending_attachments[0].content_parts();
        assert!(text_parts[0]["text"].as_str().unwrap().contains("hello attachment"));

        let mut user = Message::user("请看附件");
        user.attachments = std::mem::take(&mut app.pending_attachments);
        app.local_session.messages.push(user);
        let api = app.build_local_api_messages(4096, "system prompt");
        let last = api.last().unwrap();
        assert_eq!(last["role"], "user");
        let content = last["content"].as_array().unwrap();
        assert!(content.iter().any(|p| p["type"] == "image_url"));
        assert!(content.iter().any(|p| p["type"] == "input_audio"));
        assert!(
            content
                .iter()
                .any(|p| p["type"] == "text" && p["text"].as_str().unwrap().contains("hello attachment"))
        );

        // remove / clear 命令
        app.pending_attachments.push(Attachment {
            id: "x".into(),
            kind: AttachmentKind::File,
            name: "x.txt".into(),
            mime: "text/plain".into(),
            size_bytes: 1,
            path: None,
            data_base64: String::new(),
            text: Some("x".into()),
        });
        app.execute_command("attach", "remove 1");
        assert!(app.pending_attachments.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn auto_compact_triggers_threshold_and_commands_configure() {
        let (mut app, root) = test_app();
        let project = root.join("proj");
        app.set_current_project_path(project.to_str().unwrap());
        app.config.params.context_budget = 1024;
        app.config.params.max_tokens = 64;
        app.config.context.auto_compact = true;
        app.config.context.auto_compact_threshold = 30;
        app.config.context.keep_messages = 4;
        for i in 0..8 {
            app.local_session
                .messages
                .push(Message::user(format!("需求 {i} {}", "请创建项目并写入文件 ".repeat(5))));
            app.local_session
                .messages
                .push(Message::assistant(format!("回答 {i} {}", "已经完成并验证 ".repeat(5))));
        }
        let prompt_budget = app.prompt_budget(app.context_usage().configured);
        let before_len = app.local_session.messages.len();
        assert!(app.maybe_auto_compact_local(prompt_budget));
        assert_eq!(app.local_session.messages[0].role, Role::System);
        assert!(app.local_session.messages[0].content.starts_with("【上下文压缩摘要】"));
        assert!(app.local_session.messages.len() < before_len);
        let notice = app.local_session.messages.last().unwrap();
        assert!(notice.content.starts_with("【自动压缩】"));
        // 自动压缩关闭后不再触发；命令可切换开关/阈值/保留条数并持久化
        app.config.context.auto_compact = false;
        app.local_session.messages.push(Message::user("继续 ".repeat(80)));
        assert!(!app.maybe_auto_compact_local(prompt_budget));
        app.execute_command("autocompact", "on");
        assert!(app.config.context.auto_compact);
        app.execute_command("autocompact", "threshold 65");
        assert_eq!(app.config.context.auto_compact_threshold, 65);
        app.execute_command("autocompact", "keep 5");
        assert_eq!(app.config.context.keep_messages, 5);
        let saved = std::fs::read_to_string(app.paths.config_file()).unwrap();
        assert!(saved.contains("auto_compact = true"), "{saved}");
        assert!(saved.contains("auto_compact_threshold = 65"), "{saved}");
        assert!(saved.contains("keep_messages = 5"), "{saved}");
        app.execute_command("autocompact", "off");
        assert!(!app.config.context.auto_compact);
        // 手动 /compact N 单次覆盖保留条数
        for i in 0..6 {
            app.local_session
                .messages
                .push(Message::user(format!("手动压缩前需求 {i} {}", "上下文 ".repeat(10))));
            app.local_session
                .messages
                .push(Message::assistant(format!("手动压缩前回答 {i} {}", "结论 ".repeat(10))));
        }
        app.execute_command("compact", "2");
        assert_eq!(app.local_session.messages[0].role, Role::System);
        assert!(app.local_session.messages[0].content.starts_with("【上下文压缩摘要】"));
        assert_eq!(app.local_session.messages.len(), 3);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn context_usage_and_compact_keep_summary_and_recent_messages() {
        let (mut app, root) = test_app();
        let project = root.join("proj");
        app.set_current_project_path(project.to_str().unwrap());
        let usage = app.context_usage();
        assert!(usage.configured >= 1024);
        assert_eq!(usage.configured, app.effective_context_budget(None));
        for i in 0..8 {
            app.local_session
                .messages
                .push(Message::user(format!("需求 {i} {}", "请创建项目并写入文件 ".repeat(4))));
            app.local_session
                .messages
                .push(Message::assistant(format!("回答 {i} {}", "已经完成并验证 ".repeat(4))));
        }
        let before = app.context_usage();
        assert!(before.used > 0);
        app.push_system_notice("测试提示不应进入模型上下文".to_string());
        // /compact 压缩较早消息，保留最近 6 条并生成摘要
        app.execute_command("compact", "");
        assert_eq!(app.local_session.messages.len(), 7);
        assert_eq!(app.local_session.messages[0].role, Role::System);
        assert!(app.local_session.messages[0].content.starts_with("【上下文压缩摘要】"));
        assert!(app.local_session.messages[0].content.contains("需求"));
        let after = app.context_usage();
        assert!(after.used < before.used, "压缩后上下文应减少: {} -> {}", before.used, after.used);
        let api = app.build_local_api_messages(4096, "system prompt");
        assert_eq!(api[0]["role"], "system");
        assert!(api.iter().any(|m| m["role"] == "system"
            && m["content"].as_str().is_some_and(|c| c.starts_with("【上下文压缩摘要】"))));
        assert!(
            api.iter().any(|m| m["role"] == "assistant" && m["content"].as_str().unwrap().contains("回答 7"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn staged_attachments_panel_alt_u_lists_deletes_and_clears() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let att = |id: &str, kind: AttachmentKind, name: &str| Attachment {
            id: id.to_string(),
            kind,
            name: name.to_string(),
            mime: "text/plain".to_string(),
            size_bytes: 12,
            path: Some(format!("/tmp/{name}")),
            data_base64: String::new(),
            text: Some("hello".to_string()),
        };
        app.pending_attachments.push(att("a", AttachmentKind::File, "a.txt"));
        app.pending_attachments.push(att("b", AttachmentKind::Image, "b.png"));
        app.pending_attachments.push(att("c", AttachmentKind::Audio, "c.wav"));
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::StagedAttachments));
        assert_eq!(app.staged_selected, 0);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.staged_selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        assert_eq!(app.pending_attachments.len(), 2);
        assert!(app.pending_attachments.iter().all(|a| a.name != "b.png"));
        assert_eq!(app.overlay, Some(OverlayKind::StagedAttachments));
        // Alt+U 作为开关再次按下关闭面板
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::ALT));
        assert_eq!(app.overlay, None);
        app.handle_key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::StagedAttachments));
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(app.pending_attachments.is_empty());
        assert_eq!(app.overlay, Some(OverlayKind::StagedAttachments));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn upload_picker_stages_multiple_typed_attachments() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (mut app, root) = test_app();
        let project = root.join("proj");
        app.set_current_project_path(project.to_str().unwrap());
        std::fs::write(project.join("a.txt"), "alpha").unwrap();
        std::fs::write(project.join("b.txt"), "beta").unwrap();
        std::fs::write(project.join("pic.png"), [0x89u8, b'P', b'N', b'G', 1, 2]).unwrap();
        std::fs::write(project.join("sound.wav"), b"RIFF....WAVE").unwrap();

        // Alt+→ 打开上传类型选择面板；Enter 进入路径输入面板
        app.handle_editor_key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        assert_eq!(app.overlay, Some(OverlayKind::UploadPicker));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::AttachPath));
        assert_eq!(app.attach_path_kind, Some(AttachmentKind::File));
        // 多行路径一次添加多个文件
        app.attach_path_editor.set_text("a.txt\nb.txt");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.pending_attachments.len(), 2);
        assert!(app.pending_attachments.iter().all(|a| a.kind == AttachmentKind::File));
        assert_eq!(app.pending_attachments[0].text.as_deref(), Some("alpha"));
        assert_eq!(app.pending_attachments[1].text.as_deref(), Some("beta"));

        // 图像：Alt+→、↓ 选择图像、Enter、输入路径、Enter
        app.handle_editor_key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.attach_path_kind, Some(AttachmentKind::Image));
        app.attach_path_editor.set_text("pic.png");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.pending_attachments.len(), 3);
        assert_eq!(app.pending_attachments[2].kind, AttachmentKind::Image);

        // 音频：Alt+→、3 快速选择音频、Enter、输入路径、Enter
        app.handle_editor_key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert_eq!(app.attach_path_kind, Some(AttachmentKind::Audio));
        app.attach_path_editor.set_text("sound.wav");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);
        assert_eq!(app.pending_attachments.len(), 4);
        assert_eq!(app.pending_attachments[3].kind, AttachmentKind::Audio);

        // 类型不匹配：文件类型面板输入图像路径，应保留面板并提示
        app.handle_editor_key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.attach_path_editor.set_text("pic.png");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Some(OverlayKind::AttachPath));
        assert_eq!(app.pending_attachments.len(), 4);
        // Esc 取消路径面板
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, None);

        // 提交需求时暂存区附件一起进入用户消息并清空暂存区
        app.editor.set_text("请看附件");
        app.handle_enter();
        assert!(app.pending_attachments.is_empty());
        let user = app.local_session.messages.iter().rev().find(|m| m.role == Role::User).unwrap();
        assert_eq!(user.attachments.len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }
}
