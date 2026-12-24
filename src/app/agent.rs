//! Agent 模式、编程助手斜杠命令与 MCP 外部工具管理与执行。

use super::tools::{local_network_tool_schemas, local_tool_schemas};
use super::*;

pub(crate) fn sanitize_mcp_part(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

pub(crate) fn mcp_tool_full_name(server: &str, tool: &str) -> String {
    let server = sanitize_mcp_part(server);
    let tool = sanitize_mcp_part(tool);
    let mut name = format!("mcp__{server}__{tool}");
    if name.len() > 64 {
        name.truncate(64);
        while name.ends_with('_') {
            name.pop();
        }
    }
    name
}

fn split_first_word(input: &str) -> (&str, &str) {
    let trimmed = input.trim_start();
    if let Some(pos) = trimmed.find(char::is_whitespace) {
        (&trimmed[..pos], trimmed[pos..].trim_start())
    } else {
        (trimmed, "")
    }
}

pub(crate) fn shell_words(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl App {
    pub(crate) fn refresh_mcp_servers(&mut self) {
        self.mcp_servers = self.config.mcp_servers.iter().cloned().map(McpServerState::new).collect();
        self.mcp_seq = self.mcp_seq.saturating_add(1);
        let seq = self.mcp_seq;
        let root = self.local_project_root();
        let tx = self.tx.clone();
        let http = self.http.clone();
        for state in &mut self.mcp_servers {
            if !state.config.enabled {
                state.status = McpStatus::Disabled;
                continue;
            }
            state.status = McpStatus::Connecting;
            state.error = None;
            let config = state.config.clone();
            let name = config.name.clone();
            let tx = tx.clone();
            let http = http.clone();
            let root = root.clone();
            tokio::spawn(async move {
                let result = crate::mcp::discover_tools(&http, &config, &root).await;
                let _ = tx.send(AppEvent::McpDiscovered { seq, name, result });
            });
        }
    }

    pub(crate) fn handle_mcp_discovered(
        &mut self,
        seq: u64,
        name: String,
        result: Result<Vec<McpToolInfo>, String>,
    ) {
        if seq != self.mcp_seq {
            return;
        }
        let mut toast_msg: Option<(ToastLevel, String)> = None;
        if let Some(state) = self.mcp_servers.iter_mut().find(|s| s.config.name == name) {
            match result {
                Ok(tools) => {
                    let count = tools.len();
                    state.tools = tools;
                    state.status = McpStatus::Ready;
                    state.error = None;
                    toast_msg = Some((
                        ToastLevel::Success,
                        format!("MCP {} 已连接：{} 个工具", state.config.name, count),
                    ));
                }
                Err(err) => {
                    state.tools.clear();
                    state.status = McpStatus::Error;
                    state.error = Some(err.clone());
                    toast_msg = Some((
                        ToastLevel::Warn,
                        format!("MCP {} 连接失败：{}", state.config.name, truncate_display(&err, 56)),
                    ));
                }
            }
        }
        if let Some((level, msg)) = toast_msg {
            self.toast(level, msg);
        }
    }

    pub(crate) fn handle_mcp_call_done(
        &mut self,
        seq: u64,
        server: String,
        tool: String,
        result: Result<String, String>,
    ) {
        if seq != self.mcp_call_seq {
            return;
        }
        let failed = result.is_err();
        let text = match result {
            Ok(output) => format!("MCP 工具调用 {server}/{tool} 完成：\n{output}"),
            Err(err) => format!("MCP 工具调用 {server}/{tool} 失败：{err}"),
        };
        self.push_system_notice(text);
        self.toast(
            if failed { ToastLevel::Warn } else { ToastLevel::Info },
            format!("MCP 调用 {server}/{tool} 已返回"),
        );
    }

    pub(crate) fn push_system_notice(&mut self, text: String) {
        match &self.backend {
            BackendKind::Strata | BackendKind::Provider(_) => {
                self.local_session.messages.push(Message::system(text));
                if self.local_session.has_conversation() {
                    self.save_local_session();
                } else {
                    self.save_workspace_state();
                }
            }
            BackendKind::Dsh => {
                self.dsh_messages.push(Message::system(text));
                self.save_dsh_cache();
            }
        }
        self.scroll = 0;
    }

    pub(crate) fn find_mcp_tool(&self, full_name: &str) -> Option<(McpServerConfig, String)> {
        for state in &self.mcp_servers {
            for tool in &state.tools {
                if mcp_tool_full_name(&state.config.name, &tool.name) == full_name {
                    return Some((state.config.clone(), tool.name.clone()));
                }
            }
        }
        None
    }

    pub(crate) fn local_tools_with_mcp(&self) -> Vec<Value> {
        let mut tools = local_tool_schemas();
        if self.network_enabled {
            tools.extend(local_network_tool_schemas());
        }
        for state in &self.mcp_servers {
            if state.status != McpStatus::Ready {
                continue;
            }
            for tool in &state.tools {
                let full = mcp_tool_full_name(&state.config.name, &tool.name);
                let desc = if tool.description.trim().is_empty() {
                    format!("[MCP {}] {}", state.config.name, tool.name)
                } else {
                    format!("[MCP {}] {}", state.config.name, tool.description)
                };
                tools.push(json!({
                    "type": "function",
                    "function": {
                        "name": full,
                        "description": desc,
                        "parameters": tool.parameters
                    }
                }));
            }
        }
        tools
    }

    pub(crate) fn mcp_ready_tool_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for state in &self.mcp_servers {
            if state.status != McpStatus::Ready {
                continue;
            }
            for tool in &state.tools {
                out.push(format!("{}（{}）", mcp_tool_full_name(&state.config.name, &tool.name), tool.name));
            }
        }
        out
    }

    pub(crate) fn local_tool_category(&self, name: &str) -> ToolCategory {
        if name == "update_plan" {
            return ToolCategory::Read;
        }
        if let Some((_, tool)) = self.find_mcp_tool(name) {
            return permissions::classify_tool(&tool);
        }
        permissions::classify_tool(name)
    }

    pub(crate) fn max_local_tool_rounds(&self) -> usize {
        if self.agent_mode { 32 } else { super::tools::MAX_LOCAL_TOOL_ROUNDS }
    }

    pub(crate) fn spawn_local_mcp_call(&mut self, call: LocalToolCallSpec) {
        let Some((config, tool)) = self.find_mcp_tool(&call.name) else {
            return;
        };
        let arguments = match serde_json::from_str::<Value>(&call.arguments) {
            Ok(Value::Object(map)) => Value::Object(map),
            Ok(_) => {
                let seq = self.local_seq;
                let tx = self.tx.clone();
                let call_id = call.id.clone();
                let _ = tx.send(AppEvent::LocalToolDone {
                    seq,
                    call_id,
                    output: "MCP 工具参数必须是 JSON 对象".to_string(),
                    is_error: true,
                });
                return;
            }
            Err(err) => {
                let seq = self.local_seq;
                let tx = self.tx.clone();
                let call_id = call.id.clone();
                let _ = tx.send(AppEvent::LocalToolDone {
                    seq,
                    call_id,
                    output: format!("MCP 工具参数不是合法 JSON：{err}"),
                    is_error: true,
                });
                return;
            }
        };
        let tx = self.tx.clone();
        let http = self.http.clone();
        let seq = self.local_seq;
        let call_id = call.id.clone();
        let root = self.local_project_root();
        tokio::spawn(async move {
            let (output, is_error) =
                match crate::mcp::call_tool(&http, &config, &tool, arguments, &root).await {
                    Ok(text) => (text, false),
                    Err(err) => (format!("MCP 调用失败：{err}"), true),
                };
            let _ = tx.send(AppEvent::LocalToolDone { seq, call_id, output, is_error });
        });
    }

    pub(crate) fn execute_agent_command(&mut self, args: &str) {
        let arg = args.trim();
        if arg.is_empty() {
            self.agent_mode = !self.agent_mode;
            if !self.agent_mode {
                self.agent_plan.clear();
            }
            self.toast(
                ToastLevel::Info,
                format!(
                    "Agent 模式已{}（/agent <任务> 直接提交任务；/agent on|off 显式切换）",
                    if self.agent_mode { "开启" } else { "关闭" }
                ),
            );
            return;
        }
        if arg.eq_ignore_ascii_case("on") {
            self.agent_mode = true;
            self.toast(ToastLevel::Info, "Agent 模式已开启");
            return;
        }
        if arg.eq_ignore_ascii_case("off") {
            self.agent_mode = false;
            self.agent_plan.clear();
            self.toast(ToastLevel::Info, "Agent 模式已关闭");
            return;
        }
        if arg.eq_ignore_ascii_case("status") {
            self.toast(
                ToastLevel::Info,
                format!(
                    "Agent 模式：{}；计划步骤：{} 项",
                    if self.agent_mode { "开启" } else { "关闭" },
                    self.agent_plan.len()
                ),
            );
            return;
        }
        // /agent <任务>：开启 Agent 模式并提交任务。
        self.agent_mode = true;
        self.agent_plan.clear();
        self.toast(ToastLevel::Info, "Agent 模式已开启，已提交自主任务");
        self.submit_command_prompt(arg.to_string());
    }

    pub(crate) fn execute_coding_command(&mut self, name: &str, args: &str) {
        let arg = args.trim();
        if arg.is_empty() {
            let usage = match name {
                "code" => "/code <需求>",
                "explain" => "/explain <文件/代码/主题>",
                "review" => "/review <文件/目录/改动>",
                "fix" => "/fix <问题描述>",
                "test" => "/test <测试目标>",
                _ => "/code <需求>",
            };
            self.toast(ToastLevel::Warn, format!("用法：{usage}"));
            return;
        }
        let prompt = match name {
            "code" => format!(
                "【编程任务】{arg}\n请先查看当前项目现状，使用工具实际创建/修改文件，按需要执行构建或测试验证，最后用中文报告改动文件、验证结果与遗留风险。"
            ),
            "explain" => format!(
                "【代码讲解】{arg}\n请使用只读工具阅读相关代码，并用中文解释整体结构、关键流程、数据流与注意事项；不要修改文件。"
            ),
            "review" => format!(
                "【代码审查】{arg}\n请检查相关文件的正确性、边界条件、安全性、性能与可维护性，按严重程度列出问题与修复建议；如需可直接用工具修复并说明修改。"
            ),
            "fix" => format!(
                "【修复问题】{arg}\n请先复现和定位根因，使用工具修改代码并运行相关测试验证，最后说明根因、修改点与测试结果。"
            ),
            "test" => format!(
                "【测试任务】{arg}\n请检查并运行相关测试，分析失败原因；如需修复请使用工具修改代码并重新验证，最后给出测试命令与结果摘要。"
            ),
            _ => format!("【编程任务】{arg}"),
        };
        self.submit_command_prompt(prompt);
    }

    pub(crate) fn submit_command_prompt(&mut self, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.active_generating() || !self.queue.is_empty() {
            self.enqueue_request(text);
            return;
        }
        self.scroll = 0;
        self.think_scroll = 0;
        self.tool_scroll = 0;
        let sent = match &self.backend {
            BackendKind::Dsh => self.send_dsh(text),
            BackendKind::Strata | BackendKind::Provider(_) => self.send_openai_like(text),
        };
        if !sent {
            self.toast(ToastLevel::Warn, "发送失败：请检查当前后端/模型是否可用");
        }
    }

    pub(crate) fn mcp_status_report(&self) -> String {
        if self.mcp_servers.is_empty() {
            return "MCP 服务器：未配置（/mcp add <名称> stdio <命令> [参数...] 或 /mcp add <名称> http <URL>）".to_string();
        }
        let mut lines = vec![format!("MCP 服务器：{} 个", self.mcp_servers.len())];
        for state in &self.mcp_servers {
            let target = if state.config.transport == "http" {
                state.config.url.clone()
            } else {
                let mut s = state.config.command.clone();
                for a in &state.config.args {
                    s.push(' ');
                    s.push_str(a);
                }
                s.trim().to_string()
            };
            let mut line = format!(
                "• {} [{}] {}（{} 个工具）",
                state.config.name,
                state.config.transport,
                state.status.label(),
                state.tools.len()
            );
            if !target.is_empty() {
                line.push_str(&format!(" · {target}"));
            }
            if let Some(err) = &state.error {
                line.push_str(&format!(" · 错误：{}", truncate_display(err, 80)));
            }
            lines.push(line);
            for tool in &state.tools {
                let full = mcp_tool_full_name(&state.config.name, &tool.name);
                let desc = truncate_display(tool.description.trim(), 64);
                lines.push(format!("    - {full}：{desc}"));
            }
        }
        lines.join("\n")
    }

    pub(crate) fn execute_mcp_command(&mut self, args: &str) {
        let tokens = shell_words(args);
        let sub = tokens.first().map(String::as_str).unwrap_or("list");
        match sub {
            "" | "list" | "status" => {
                let text = self.mcp_status_report();
                self.push_system_notice(text);
                self.toast(ToastLevel::Info, "MCP 状态已写入当前会话");
            }
            "refresh" => {
                self.refresh_mcp_servers();
                self.toast(ToastLevel::Info, "正在刷新 MCP 服务器连接与工具列表…");
            }
            "call" => {
                // 保留 JSON 参数原文（不能使用 shell_words 去掉 JSON 引号）。
                let rest = args.trim_start().strip_prefix("call").unwrap_or("").trim_start();
                let (server, rest) = split_first_word(rest);
                let (tool, raw_json) = split_first_word(rest);
                if server.is_empty() || tool.is_empty() {
                    self.toast(ToastLevel::Warn, "用法：/mcp call <服务器名称> <工具名称> [JSON 参数]");
                    return;
                }
                let server = server.to_string();
                let tool = tool.to_string();
                let Some(config) =
                    self.mcp_servers.iter().find(|s| s.config.name == server).map(|s| s.config.clone())
                else {
                    self.toast(ToastLevel::Warn, format!("未找到 MCP 服务器：{server}"));
                    return;
                };
                let raw_json = raw_json.trim();
                let arguments: Value = if raw_json.is_empty() {
                    json!({})
                } else {
                    match serde_json::from_str(raw_json) {
                        Ok(Value::Object(map)) => Value::Object(map),
                        Ok(_) => {
                            self.toast(ToastLevel::Warn, "MCP 工具参数必须是 JSON 对象");
                            return;
                        }
                        Err(err) => {
                            self.toast(ToastLevel::Warn, format!("MCP 参数 JSON 解析失败：{err}"));
                            return;
                        }
                    }
                };
                self.mcp_call_seq = self.mcp_call_seq.saturating_add(1);
                let seq = self.mcp_call_seq;
                let tx = self.tx.clone();
                let http = self.http.clone();
                let root = self.local_project_root();
                let server_name = server.clone();
                let tool_name = tool.clone();
                tokio::spawn(async move {
                    let result = crate::mcp::call_tool(&http, &config, &tool_name, arguments, &root).await;
                    let _ =
                        tx.send(AppEvent::McpCallDone { seq, server: server_name, tool: tool_name, result });
                });
                self.toast(ToastLevel::Info, format!("正在调用 MCP 工具 {server}/{tool}…"));
            }
            "add" => {
                if tokens.len() < 4 {
                    self.toast(
                        ToastLevel::Warn,
                        "用法：/mcp add <名称> stdio <命令> [参数...] 或 /mcp add <名称> http <URL>",
                    );
                    return;
                }
                let name = tokens[1].clone();
                if self.config.mcp_servers.iter().any(|s| s.name == name) {
                    self.toast(ToastLevel::Warn, format!("MCP 服务器名称已存在：{name}"));
                    return;
                }
                let transport = tokens[2].to_ascii_lowercase();
                let mut config = McpServerConfig {
                    name: name.clone(),
                    enabled: true,
                    transport: transport.clone(),
                    ..Default::default()
                };
                if transport == "http" || transport == "streamable-http" || transport == "sse" {
                    config.transport = "http".to_string();
                    config.url = tokens[3].clone();
                } else if transport == "stdio" {
                    config.transport = "stdio".to_string();
                    config.command = tokens[3].clone();
                    config.args = tokens[4..].to_vec();
                } else {
                    self.toast(ToastLevel::Warn, "MCP 传输方式必须是 stdio 或 http");
                    return;
                }
                self.config.mcp_servers.push(config);
                self.persist_config();
                self.refresh_mcp_servers();
                self.toast(ToastLevel::Success, format!("已添加 MCP 服务器 {name}，正在连接…"));
            }
            "remove" | "rm" => {
                if tokens.len() < 2 {
                    self.toast(ToastLevel::Warn, "用法：/mcp remove <服务器名称>");
                    return;
                }
                let name = &tokens[1];
                let before = self.config.mcp_servers.len();
                self.config.mcp_servers.retain(|s| &s.name != name);
                if self.config.mcp_servers.len() == before {
                    self.toast(ToastLevel::Warn, format!("未找到 MCP 服务器：{name}"));
                    return;
                }
                self.persist_config();
                self.refresh_mcp_servers();
                self.toast(ToastLevel::Info, format!("已移除 MCP 服务器 {name}"));
            }
            "enable" | "disable" => {
                if tokens.len() < 2 {
                    self.toast(ToastLevel::Warn, format!("用法：/mcp {sub} <服务器名称>"));
                    return;
                }
                let name = &tokens[1];
                let enabled = sub == "enable";
                let Some(server) = self.config.mcp_servers.iter_mut().find(|s| &s.name == name) else {
                    self.toast(ToastLevel::Warn, format!("未找到 MCP 服务器：{name}"));
                    return;
                };
                server.enabled = enabled;
                self.persist_config();
                self.refresh_mcp_servers();
                self.toast(
                    ToastLevel::Info,
                    format!("MCP 服务器 {name} 已{}", if enabled { "启用" } else { "禁用" }),
                );
            }
            "help" | "-h" | "--help" => {
                let help = "MCP 命令：\n/mcp 或 /mcp list：查看服务器、连接状态与工具列表\n/mcp refresh：重新连接并刷新工具\n/mcp call <服务器> <工具> [JSON 参数]：主动执行外部 MCP 工具\n/mcp add <名称> stdio <命令> [参数...]\n/mcp add <名称> http <URL>\n/mcp enable|disable <名称>\n/mcp remove <名称>";
                self.push_system_notice(help.to_string());
                self.toast(ToastLevel::Info, "MCP 帮助已写入当前会话");
            }
            other => {
                self.toast(ToastLevel::Warn, format!("未知 /mcp 子命令：{other}（/mcp help 查看用法）"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rmat-agent-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(paths, Config::default(), tx);
        (app, root)
    }

    #[test]
    fn agent_commands_and_mcp_names_work() {
        let (mut app, root) = test_app();
        for name in ["agent", "code", "explain", "review", "fix", "test", "mcp"] {
            assert!(find_command(name).is_some(), "missing command {name}");
        }
        assert!(!app.agent_mode);
        app.execute_command("agent", "");
        assert!(app.agent_mode);
        app.execute_command("agent", "off");
        assert!(!app.agent_mode);
        app.execute_command("agent", "on");
        assert!(app.agent_mode);
        assert_eq!(app.max_local_tool_rounds(), 32);
        app.execute_command("agent", "off");
        assert_eq!(app.max_local_tool_rounds(), 16);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shell_words_and_mcp_names_are_safe() {
        let words = shell_words(r#"add fs stdio python3 "my server.py" --root '/tmp/a b'"#);
        assert_eq!(words, vec!["add", "fs", "stdio", "python3", "my server.py", "--root", "/tmp/a b"]);
        assert_eq!(sanitize_mcp_part("my server/fs"), "my_server_fs");
        assert_eq!(mcp_tool_full_name("fs", "read_file"), "mcp__fs__read_file");
        assert!(mcp_tool_full_name("server with spaces", "a very long tool name").len() <= 64);
    }

    #[test]
    fn disabled_mcp_servers_are_not_exposed_as_model_tools() {
        let (mut app, root) = test_app();
        app.config.mcp_servers.push(McpServerConfig {
            name: "disabled-fs".into(),
            enabled: false,
            transport: "stdio".into(),
            command: "true".into(),
            ..Default::default()
        });
        app.refresh_mcp_servers();
        assert_eq!(app.mcp_servers.len(), 1);
        assert_eq!(app.mcp_servers[0].status, McpStatus::Disabled);
        let tools = app.local_tools_with_mcp();
        assert!(
            tools
                .iter()
                .all(|t| t.pointer("/function/name").and_then(Value::as_str) != Some("mcp__disabled-fs__x"))
        );
        assert!(app.mcp_status_report().contains("disabled-fs"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
