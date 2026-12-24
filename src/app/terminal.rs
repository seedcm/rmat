//! 右下角真实系统终端：基于 PTY 运行当前用户登录 Shell，支持全部系统命令、
//! 原生 Tab 补全、中文输入、交互式程序和持久 Shell 状态。

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::*;

const SCROLLBACK_LEN: usize = 4000;

fn terminal_default_cwd(project_path: &str) -> PathBuf {
    resolve_project_path(project_path)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && Path::new(s).exists())
            .unwrap_or_else(|| {
                for candidate in ["/bin/bash", "/bin/zsh", "/bin/sh"] {
                    if Path::new(candidate).exists() {
                        return candidate.to_string();
                    }
                }
                "sh".to_string()
            })
    }
}

fn shell_quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn pty_size(rows: u16, cols: u16) -> PtySize {
    PtySize { rows: rows.max(2), cols: cols.max(10), pixel_width: 0, pixel_height: 0 }
}

/// 右下角系统终端窗格（PTY + vt100 解析；聚焦时惰性启动）。
pub struct TerminalPane {
    pub started: bool,
    pub exited: Option<Option<u32>>,
    pub scroll: usize,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    pushed_error: Option<String>,
    parser: Option<vt100::Parser>,
    writer: Option<Box<dyn Write + Send>>,
    master: Option<Box<dyn MasterPty + Send>>,
    child: Option<Box<dyn portable_pty::Child + Send + Sync>>,
}

impl Drop for TerminalPane {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
        }
        self.writer.take();
        self.master.take();
    }
}

impl TerminalPane {
    pub fn new(project_path: &str) -> Self {
        Self {
            started: false,
            exited: None,
            scroll: 0,
            cwd: terminal_default_cwd(project_path),
            cols: 80,
            rows: 24,
            pushed_error: None,
            parser: None,
            writer: None,
            master: None,
            child: None,
        }
    }

    pub fn title_shell(&self) -> String {
        Path::new(&default_shell()).file_name().and_then(|n| n.to_str()).unwrap_or("shell").to_string()
    }

    /// 启动当前系统登录 Shell（PTY）。返回是否启动成功。
    pub fn start(&mut self, tx: UnboundedSender<AppEvent>) -> bool {
        if self.started && self.exited.is_none() {
            return true;
        }
        self.shutdown_process();
        let pty_system = native_pty_system();
        let pair = match pty_system.openpty(pty_size(self.rows, self.cols)) {
            Ok(pair) => pair,
            Err(err) => {
                self.exited = Some(Some(1));
                self.pushed_error = Some(format!("启动系统终端失败：{err}"));
                return false;
            }
        };
        let shell = default_shell();
        let mut cmd = CommandBuilder::new(&shell);
        #[cfg(not(windows))]
        cmd.arg("-l");
        if self.cwd.is_dir() {
            cmd.cwd(&self.cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = match pair.slave.spawn_command(cmd) {
            Ok(child) => child,
            Err(err) => {
                self.exited = Some(Some(1));
                self.pushed_error = Some(format!("启动系统终端失败（{shell}）：{err}"));
                return false;
            }
        };
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(err) => {
                self.exited = Some(Some(1));
                self.pushed_error = Some(format!("读取系统终端失败：{err}"));
                return false;
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(err) => {
                self.exited = Some(Some(1));
                self.pushed_error = Some(format!("写入系统终端失败：{err}"));
                return false;
            }
        };
        drop(pair.slave);
        let rows = NonZeroU16::new(self.rows.max(2)).unwrap_or(NonZeroU16::MIN);
        let cols = NonZeroU16::new(self.cols.max(10)).unwrap_or(NonZeroU16::MIN);
        self.parser = Some(vt100::Parser::new(rows, cols, SCROLLBACK_LEN));
        self.writer = Some(writer);
        self.master = Some(pair.master);
        self.child = Some(child);
        self.started = true;
        self.exited = None;
        self.scroll = 0;
        self.pushed_error = None;

        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(AppEvent::TerminalBytes { data: buf[..n].to_vec() }).is_err() {
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = tx.send(AppEvent::TerminalExit);
        });
        true
    }

    fn shutdown_process(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
        }
        self.writer.take();
        self.master.take();
        self.parser = None;
        self.started = false;
        self.scroll = 0;
    }

    pub fn shutdown(&mut self) {
        self.shutdown_process();
        self.exited = None;
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(2);
        let cols = cols.max(10);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        if let Some(parser) = self.parser.as_mut() {
            let r = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
            let c = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
            parser.set_size(r, c);
            let old_scroll = self.scroll;
            let screen = parser.screen_mut();
            let max = screen.scrollback_len();
            let new_scroll = old_scroll.min(max);
            screen.set_scrollback(new_scroll);
            self.scroll = new_scroll;
        }
        if let Some(master) = self.master.as_ref() {
            let _ = master.resize(pty_size(rows, cols));
        }
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Some(writer) = self.writer.as_mut() else {
            return;
        };
        if writer.write_all(bytes).is_err() || writer.flush().is_err() {
            self.exited = Some(self.exited.flatten().or(Some(1)));
        }
    }

    pub fn process(&mut self, bytes: &[u8]) {
        let scroll = self.scroll;
        let Some(parser) = self.parser.as_mut() else {
            return;
        };
        parser.process(bytes);
        let screen = parser.screen_mut();
        let new_scroll = if scroll > 0 { scroll.min(screen.scrollback_len()) } else { 0 };
        screen.set_scrollback(new_scroll);
        self.scroll = new_scroll;
        let responses = if let Some(parser) = self.parser.as_ref() {
            let (row, col) = parser.screen().cursor_position();
            terminal_query_responses(
                bytes,
                row.saturating_add(1),
                col.saturating_add(1),
                self.rows,
                self.cols,
            )
        } else {
            Vec::new()
        };
        for response in responses {
            self.send_bytes(&response);
        }
    }

    pub fn screen(&self) -> Option<&vt100::Screen> {
        self.parser.as_ref().map(|parser| parser.screen())
    }

    fn screen_mut(&mut self) -> Option<&mut vt100::Screen> {
        self.parser.as_mut().map(|parser| parser.screen_mut())
    }

    pub fn screen_contents(&self) -> String {
        self.screen().map(|screen| screen.contents()).unwrap_or_default()
    }

    pub fn scroll_by(&mut self, up: bool, step: usize) {
        let old_scroll = self.scroll;
        let Some(parser) = self.parser.as_mut() else {
            return;
        };
        let screen = parser.screen_mut();
        let max = screen.scrollback_len();
        let new_scroll =
            if up { old_scroll.saturating_add(step).min(max) } else { old_scroll.saturating_sub(step) };
        screen.set_scrollback(new_scroll);
        self.scroll = new_scroll;
    }

    pub fn reset_scroll(&mut self) {
        self.scroll = 0;
        if let Some(screen) = self.screen_mut() {
            screen.set_scrollback(0);
        }
    }

    pub fn alternate_screen(&self) -> bool {
        self.screen().is_some_and(|screen| screen.alternate_screen())
    }

    pub fn application_cursor(&self) -> bool {
        self.screen().is_some_and(|screen| screen.application_cursor())
    }

    pub fn bracketed_paste(&self) -> bool {
        self.screen().is_some_and(|screen| screen.bracketed_paste())
    }

    pub fn poll_exit(&mut self) -> Option<u32> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => Some(status.exit_code()),
            _ => None,
        }
    }

    pub fn mark_exited(&mut self) {
        if self.exited.is_none() {
            let code = self.poll_exit();
            self.exited = Some(code);
        }
    }

    pub fn set_cwd(&mut self, next: PathBuf) {
        if next == self.cwd {
            return;
        }
        self.cwd = next;
        if self.started && self.exited.is_none() {
            let cmd = format!("cd -- {}\r", shell_quote(&self.cwd.to_string_lossy()));
            self.send_bytes(cmd.as_bytes());
            self.reset_scroll();
        }
    }

    pub fn apply_exit_status(&mut self) {
        self.mark_exited();
    }

    pub fn key_bytes(&self, key: &KeyEvent) -> Vec<u8> {
        encode_terminal_key(key, self.application_cursor())
    }

    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        if self.bracketed_paste() {
            let mut out = Vec::new();
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(normalized.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            out
        } else {
            normalized.replace('\n', "\r").into_bytes()
        }
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// 终端查询响应：让 PTY 中的程序（crossterm/ratatui 应用、rtop、vim 等）能读到
/// 光标位置/设备状态/窗口尺寸等回复，避免等待查询响应超时或 I/O 错误。
fn terminal_query_responses(bytes: &[u8], row: u16, col: u16, rows: u16, cols: u16) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if contains_bytes(bytes, b"\x1b[6n") {
        out.push(format!("\x1b[{row};{col}R").into_bytes());
    }
    if contains_bytes(bytes, b"\x1b[?6n") {
        out.push(format!("\x1b[?{row};{col}R").into_bytes());
    }
    if contains_bytes(bytes, b"\x1b[5n") {
        out.push(b"\x1b[0n".to_vec());
    }
    if contains_bytes(bytes, b"\x1b[c") || contains_bytes(bytes, b"\x1b[0c") {
        out.push(b"\x1b[?1;2c".to_vec());
    }
    if contains_bytes(bytes, b"\x1b[>c") || contains_bytes(bytes, b"\x1b[>0c") {
        out.push(b"\x1b[>0;1;0c".to_vec());
    }
    if contains_bytes(bytes, b"\x1b[18t") {
        out.push(format!("\x1b[8;{rows};{cols}t").into_bytes());
    }
    if contains_bytes(bytes, b"\x1b[?u") {
        out.push(b"\x1b[?0u".to_vec());
    }
    if contains_bytes(bytes, b"\x1b[>q") {
        out.push(b"\x1bP>|RMAT\x1b\\".to_vec());
    }
    out
}

fn encode_terminal_key(key: &KeyEvent, app_cursor: bool) -> Vec<u8> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    if ctrl && let KeyCode::Char(c) = key.code {
        let lower = c.to_ascii_lowercase();
        let byte = match lower {
            'a'..='z' => Some(lower as u8 - b'a' + 1),
            '@' | ' ' => Some(0),
            '[' => Some(27),
            '\\' => Some(28),
            ']' => Some(29),
            '^' => Some(30),
            '_' => Some(31),
            '?' => Some(127),
            _ => None,
        };
        if let Some(byte) = byte {
            return vec![byte];
        }
    }
    let mut out = Vec::new();
    let cursor_prefix = if app_cursor { b"\x1bO" } else { b"\x1b[" };
    let mut push_cursor = |letter: u8| {
        if alt {
            out.extend_from_slice(b"\x1b[1;3");
            out.push(letter);
        } else if app_cursor {
            out.extend_from_slice(cursor_prefix);
            out.push(letter);
        } else {
            out.extend_from_slice(b"\x1b[");
            out.push(letter);
        }
    };
    match key.code {
        KeyCode::Char(c) => {
            if alt {
                out.push(0x1b);
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Backspace => out.push(0x7f),
        KeyCode::Tab => {
            if shift || alt {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Delete => out.extend_from_slice(b"\x1b[3~"),
        KeyCode::Insert => out.extend_from_slice(b"\x1b[2~"),
        KeyCode::Up => push_cursor(b'A'),
        KeyCode::Down => push_cursor(b'B'),
        KeyCode::Right => push_cursor(b'C'),
        KeyCode::Left => push_cursor(b'D'),
        KeyCode::Home => {
            if app_cursor {
                out.extend_from_slice(b"\x1bOH");
            } else {
                out.extend_from_slice(b"\x1b[H");
            }
        }
        KeyCode::End => {
            if app_cursor {
                out.extend_from_slice(b"\x1bOF");
            } else {
                out.extend_from_slice(b"\x1b[F");
            }
        }
        KeyCode::PageUp => out.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => out.extend_from_slice(b"\x1b[6~"),
        KeyCode::F(n) => {
            let seq = match n {
                1 => b"\x1bOP".as_slice(),
                2 => b"\x1bOQ".as_slice(),
                3 => b"\x1bOR".as_slice(),
                4 => b"\x1bOS".as_slice(),
                5 => b"\x1b[15~".as_slice(),
                6 => b"\x1b[17~".as_slice(),
                7 => b"\x1b[18~".as_slice(),
                8 => b"\x1b[19~".as_slice(),
                9 => b"\x1b[20~".as_slice(),
                10 => b"\x1b[21~".as_slice(),
                11 => b"\x1b[23~".as_slice(),
                12 => b"\x1b[24~".as_slice(),
                _ => b"".as_slice(),
            };
            out.extend_from_slice(seq);
        }
        _ => {}
    }
    out
}

impl App {
    pub(crate) fn sync_terminal_cwd(&mut self) {
        let project = self.current_project_path();
        let next = terminal_default_cwd(&project);
        self.terminal.set_cwd(next);
    }

    pub(crate) fn ensure_terminal_started(&mut self) {
        if self.terminal.started && self.terminal.exited.is_none() {
            return;
        }
        if self.terminal.started && self.terminal.exited.is_some() {
            // 退出后不自动重启（等待用户在终端窗格按 Enter 或重新聚焦）；直接返回。
            return;
        }
        let tx = self.tx.clone();
        if !self.terminal.start(tx)
            && let Some(err) = self.terminal.pushed_error.take()
        {
            self.toast(ToastLevel::Warn, err);
        }
    }

    pub(crate) fn restart_terminal(&mut self) {
        let tx = self.tx.clone();
        if !self.terminal.start(tx)
            && let Some(err) = self.terminal.pushed_error.take()
        {
            self.toast(ToastLevel::Warn, err);
        }
    }

    pub(crate) fn handle_terminal_bytes(&mut self, data: &[u8]) {
        self.terminal.process(data);
    }

    pub(crate) fn handle_terminal_exit(&mut self) {
        self.terminal.mark_exited();
    }

    pub(crate) fn handle_terminal_key(&mut self, key: KeyEvent) {
        if !self.terminal.started {
            self.ensure_terminal_started();
            return;
        }
        if self.terminal.exited.is_some() {
            if key.code == KeyCode::Enter {
                self.restart_terminal();
            }
            return;
        }
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::PageUp if !alt && !self.terminal.alternate_screen() => {
                self.terminal.scroll_by(true, 10);
                return;
            }
            KeyCode::PageDown if !alt && !self.terminal.alternate_screen() => {
                self.terminal.scroll_by(false, 10);
                return;
            }
            _ => {}
        }
        let bytes = self.terminal.key_bytes(&key);
        self.terminal.send_bytes(&bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn pump_until(
        pane: &mut TerminalPane,
        rx: &mut UnboundedReceiver<AppEvent>,
        needle: &str,
        timeout: Duration,
    ) -> bool {
        let start = Instant::now();
        loop {
            while let Ok(event) = rx.try_recv() {
                match event {
                    AppEvent::TerminalBytes { data } => pane.process(&data),
                    AppEvent::TerminalExit => pane.mark_exited(),
                    _ => {}
                }
            }
            if !needle.is_empty() && pane.screen_contents().contains(needle) {
                return true;
            }
            if start.elapsed() >= timeout {
                return needle.is_empty();
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    fn answers_terminal_cursor_and_device_queries() {
        assert_eq!(terminal_query_responses(b"\x1b[6n", 4, 9, 24, 80), vec![b"\x1b[4;9R".to_vec()]);
        assert_eq!(terminal_query_responses(b"\x1b[?6n", 2, 3, 24, 80), vec![b"\x1b[?2;3R".to_vec()]);
        assert_eq!(terminal_query_responses(b"\x1b[5n", 1, 1, 24, 80), vec![b"\x1b[0n".to_vec()]);
        assert_eq!(terminal_query_responses(b"\x1b[c", 1, 1, 24, 80), vec![b"\x1b[?1;2c".to_vec()]);
        assert_eq!(terminal_query_responses(b"\x1b[18t", 1, 1, 30, 120), vec![b"\x1b[8;30;120t".to_vec()]);
        assert!(terminal_query_responses(b"hello", 1, 1, 24, 80).is_empty());
    }

    #[test]
    fn pty_shell_supports_commands_persistent_state_chinese_and_exit() {
        let root = std::env::temp_dir().join(format!("rmat-pty-test-{}", uuid::Uuid::new_v4()));
        let proj = root.join("proj");
        std::fs::create_dir_all(proj.join("subdir")).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut pane = TerminalPane::new(proj.to_str().unwrap());
        pane.resize(24, 120);
        assert!(pane.start(tx), "启动 PTY shell 失败：{:?}", pane.pushed_error);
        pane.send_bytes(b"echo RMAT-$((40+2))\r");
        assert!(
            pump_until(&mut pane, &mut rx, "RMAT-42", Duration::from_secs(6)),
            "screen: {}",
            pane.screen_contents()
        );
        // 验证 Shell 状态持久（cd 在后续命令中仍然生效）与原生交互式 Shell 执行
        pane.send_bytes(b"cd subdir\r");
        pane.send_bytes(b"echo STATE_$(basename \"$PWD\")\r");
        assert!(
            pump_until(&mut pane, &mut rx, "STATE_subdir", Duration::from_secs(6)),
            "screen: {}",
            pane.screen_contents()
        );
        // 中文 UTF-8 输入与输出
        pane.send_bytes("echo 中文-$((1+1))\r".as_bytes());
        assert!(
            pump_until(&mut pane, &mut rx, "中文-2", Duration::from_secs(6)),
            "screen: {}",
            pane.screen_contents()
        );
        pane.send_bytes(b"exit\r");
        let start = Instant::now();
        let mut exited = false;
        while !exited && start.elapsed() < Duration::from_secs(6) {
            while let Ok(event) = rx.try_recv() {
                match event {
                    AppEvent::TerminalBytes { data } => pane.process(&data),
                    AppEvent::TerminalExit => {
                        exited = true;
                        pane.mark_exited();
                    }
                    _ => {}
                }
            }
            if !exited {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        assert!(exited, "Shell 退出后应收到 TerminalExit 事件");
        drop(pane);
        let _ = std::fs::remove_dir_all(&root);
    }
}
