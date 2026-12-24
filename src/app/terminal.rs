//! 右下角系统命令行窗口：输入并执行系统命令，显示输出、滚动与错误状态。

use super::*;

fn terminal_default_cwd(project_path: &str) -> PathBuf {
    resolve_project_path(project_path)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

impl TerminalPane {
    pub fn new(project_path: &str) -> Self {
        let cwd = terminal_default_cwd(project_path);
        let mut pane = Self {
            editor: InputEditor::new(Vec::new()),
            lines: Vec::new(),
            scroll: 0,
            scroll_max: 0,
            running: false,
            cwd,
            seq: 0,
        };
        pane.push_line(
            TerminalLineKind::Info,
            format!("系统命令行已就绪 · 工作目录：{}", pane.cwd.display()),
        );
        pane.push_line(
            TerminalLineKind::Info,
            "输入命令后 Enter 执行 · Tab 补全命令/路径 · 支持中文输入 · ↑/↓ 滚动输出 · Esc 返回输入框"
                .to_string(),
        );
        pane
    }

    /// 严格按当前会话项目地址设置命令行工作目录（未设置/不可用时回退进程当前目录）。
    pub fn set_cwd(&mut self, project_path: &str) {
        let next = terminal_default_cwd(project_path);
        if next != self.cwd {
            self.cwd = next;
            self.push_line(TerminalLineKind::Info, format!("工作目录：{}", self.cwd.display()));
            self.scroll = 0;
        }
    }

    pub fn push_line(&mut self, kind: TerminalLineKind, text: impl Into<String>) {
        self.lines.push(TerminalLine { kind, text: text.into() });
        if self.lines.len() > 2000 {
            let drop_n = self.lines.len() - 1500;
            self.lines.drain(0..drop_n);
        }
    }
}

impl App {
    pub(crate) fn sync_terminal_cwd(&mut self) {
        let project = self.current_project_path();
        self.terminal.set_cwd(&project);
    }

    pub(crate) fn execute_terminal_command(&mut self) {
        if self.terminal.running {
            self.toast(ToastLevel::Info, "系统命令行正在执行上一条命令，请稍候…");
            return;
        }
        let command = self.terminal.editor.take().trim().to_string();
        if command.is_empty() {
            return;
        }
        self.terminal.editor.clear();
        self.terminal.seq = self.terminal.seq.saturating_add(1);
        let seq = self.terminal.seq;
        self.terminal.running = true;
        self.terminal.scroll = 0;
        self.terminal.push_line(TerminalLineKind::Command, format!("$ {command}"));
        let cwd = self.terminal.cwd.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let output = if cfg!(windows) {
                std::process::Command::new("cmd").arg("/C").arg(&command).current_dir(&cwd).output()
            } else {
                std::process::Command::new("sh").arg("-c").arg(&command).current_dir(&cwd).output()
            };
            match output {
                Ok(out) => {
                    let _ = tx.send(AppEvent::TerminalDone {
                        seq,
                        command,
                        exit_code: out.status.code(),
                        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
                        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
                        success: out.status.success(),
                    });
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::TerminalDone {
                        seq,
                        command,
                        exit_code: None,
                        stdout: String::new(),
                        stderr: err.to_string(),
                        success: false,
                    });
                }
            }
        });
    }

    pub(crate) fn handle_terminal_done(
        &mut self,
        seq: u64,
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
        success: bool,
    ) {
        if seq != self.terminal.seq {
            return;
        }
        self.terminal.running = false;
        for line in stdout.lines() {
            self.terminal.push_line(TerminalLineKind::Output, line.to_string());
        }
        for line in stderr.lines() {
            self.terminal.push_line(TerminalLineKind::Error, line.to_string());
        }
        let status = match exit_code {
            Some(code) => format!("[退出码 {code}]"),
            None if success => "[命令完成]".to_string(),
            None => "[命令执行失败]".to_string(),
        };
        self.terminal
            .push_line(if success { TerminalLineKind::Info } else { TerminalLineKind::Error }, status);
        self.terminal.scroll = 0;
    }
}
