//! 模型工具执行权限：工具分类、权限预设展示与范围判断。
//!
//! 权限配置同时作用于在线 DSH 工具审批与本地 Strata / 自定义提供方的本地工具执行：
//! 本地修改文件/执行命令前按 approval 策略弹窗询问、自动批准或自动拒绝，并受工具类别开关约束。

use crate::config::PermissionsConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCategory {
    Read,
    Write,
    Exec,
    Network,
    Other,
}

impl ToolCategory {
    pub fn label(self) -> &'static str {
        match self {
            ToolCategory::Read => "读取",
            ToolCategory::Write => "写入/修改文件",
            ToolCategory::Exec => "执行命令",
            ToolCategory::Network => "网络访问",
            ToolCategory::Other => "其他工具",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            ToolCategory::Read => "读",
            ToolCategory::Write => "写",
            ToolCategory::Exec => "命令",
            ToolCategory::Network => "网络",
            ToolCategory::Other => "其他",
        }
    }
}

/// 按工具名归类（启发式）：优先识别网络/命令，再识别写入与读取，其余归为其他。
pub fn classify_tool(name: &str) -> ToolCategory {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return ToolCategory::Other;
    }
    let has = |patterns: &[&str]| patterns.iter().any(|p| lower == *p || lower.contains(p));
    if has(&["web", "http", "browser", "url", "fetch", "curl", "download", "search_web", "websearch"]) {
        return ToolCategory::Network;
    }
    if has(&["bash", "shell", "exec", "run_code", "terminal", "pty", "command", "process", "container"]) {
        return ToolCategory::Exec;
    }
    if has(&["write", "edit", "patch", "replace", "create", "delete", "remove", "rename", "move", "mkdir"]) {
        return ToolCategory::Write;
    }
    if has(&["read", "glob", "grep", "list", "ls", "find", "stat", "view", "cat", "search"])
        || lower == "file"
    {
        return ToolCategory::Read;
    }
    ToolCategory::Other
}

/// 该工具类别是否在用户允许的范围内（读取始终允许，但仍会经过审批弹窗）。
pub fn category_allowed(cfg: &PermissionsConfig, category: ToolCategory) -> bool {
    match category {
        ToolCategory::Read => true,
        ToolCategory::Write => cfg.allow_write,
        ToolCategory::Exec => cfg.allow_exec,
        ToolCategory::Network => cfg.allow_network,
        ToolCategory::Other => cfg.allow_other,
    }
}

pub fn toggle_category(cfg: &mut PermissionsConfig, category: ToolCategory) -> Option<bool> {
    let slot = match category {
        ToolCategory::Write => &mut cfg.allow_write,
        ToolCategory::Exec => &mut cfg.allow_exec,
        ToolCategory::Network => &mut cfg.allow_network,
        ToolCategory::Other => &mut cfg.allow_other,
        ToolCategory::Read => return None,
    };
    *slot = !*slot;
    Some(*slot)
}

pub fn preset_label(preset: &str) -> String {
    match preset {
        "read-only" => "只读".to_string(),
        "workspace-write" => "工作区可写".to_string(),
        "danger-full-access" => "完全访问".to_string(),
        "auto" => "自动审查".to_string(),
        "custom" => "自定义".to_string(),
        "" => "未设置".to_string(),
        other => other.to_string(),
    }
}

pub fn preset_description(preset: &str) -> &'static str {
    match preset {
        "read-only" => "只读沙箱：禁止写入与执行；越界请求需确认或被拒绝。",
        "workspace-write" => "仅工作区与临时目录可写；越界写入/命令需要确认。",
        "danger-full-access" => "无沙箱限制，主机不再弹出审批（风险最高）。",
        "auto" => "由 DSH 主机自动审查高风险操作，拒绝时再询问用户。",
        "custom" => "当前会话的沙箱/审批组合与任何预设都不匹配。",
        _ => "DSH 主机提供的自定义权限预设。",
    }
}

/// 一行文字概括当前权限范围，用于欢迎页、状态与弹层。
pub fn summary(cfg: &PermissionsConfig) -> String {
    let mut allowed = Vec::new();
    if cfg.allow_write {
        allowed.push("写");
    }
    if cfg.allow_exec {
        allowed.push("命令");
    }
    if cfg.allow_network {
        allowed.push("网络");
    }
    if cfg.allow_other {
        allowed.push("其他");
    }
    let tools = if allowed.is_empty() { "无（仅读取）".to_string() } else { allowed.join("/") };
    format!("{} · 审批：{} · 允许：{}", preset_label(&cfg.dsh_preset), cfg.approval_label(), tools)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_tool_names() {
        assert_eq!(classify_tool("bash"), ToolCategory::Exec);
        assert_eq!(classify_tool("run_code"), ToolCategory::Exec);
        assert_eq!(classify_tool("shell_command"), ToolCategory::Exec);
        assert_eq!(classify_tool("write_file"), ToolCategory::Write);
        assert_eq!(classify_tool("apply_patch"), ToolCategory::Write);
        assert_eq!(classify_tool("read_file"), ToolCategory::Read);
        assert_eq!(classify_tool("glob"), ToolCategory::Read);
        assert_eq!(classify_tool("web_fetch"), ToolCategory::Network);
        assert_eq!(classify_tool("web_search"), ToolCategory::Network);
        assert_eq!(classify_tool("ask_user_question"), ToolCategory::Other);
        assert_eq!(classify_tool(""), ToolCategory::Other);
    }

    #[test]
    fn enforces_category_switches_and_labels_presets() {
        let mut cfg = PermissionsConfig::default();
        assert!(category_allowed(&cfg, ToolCategory::Exec));
        assert_eq!(toggle_category(&mut cfg, ToolCategory::Exec), Some(false));
        assert!(!category_allowed(&cfg, ToolCategory::Exec));
        // 读取始终允许，且不可关闭
        assert_eq!(toggle_category(&mut cfg, ToolCategory::Read), None);
        assert!(category_allowed(&cfg, ToolCategory::Read));
        assert!(category_allowed(&cfg, ToolCategory::Write));
        cfg.approval = "weird".into();
        cfg.normalize();
        assert_eq!(cfg.approval, "ask");
        cfg.dsh_preset = "".into();
        cfg.normalize();
        assert_eq!(cfg.dsh_preset, "workspace-write");
        assert_eq!(preset_label("read-only"), "只读");
        assert_eq!(preset_label("my-preset"), "my-preset");
        assert!(preset_description("danger-full-access").contains("无沙箱"));
        assert!(summary(&cfg).contains("工作区可写"));
    }
}
