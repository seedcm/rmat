//! 系统命令行 TAB 补全：命令名（PATH + shell 内建）与文件/目录路径补全。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::*;

const SHELL_BUILTINS: &[&str] = &[
    ".",
    "[",
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

fn is_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '|' | '&' | ';' | '(' | ')' | '<' | '>')
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).map(|meta| meta.is_file()).unwrap_or(false)
}

fn command_names() -> &'static Vec<String> {
    static COMMANDS: OnceLock<Vec<String>> = OnceLock::new();
    COMMANDS.get_or_init(|| {
        let mut names: HashSet<String> = SHELL_BUILTINS.iter().map(|s| (*s).to_string()).collect();
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.is_empty() || name.starts_with('.') {
                        continue;
                    }
                    let path = entry.path();
                    if is_executable(&path) {
                        names.insert(name);
                    }
                }
            }
        }
        let mut out: Vec<String> = names.into_iter().collect();
        out.sort();
        out
    })
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
}

/// 返回补全候选（目录带尾部 /，保留用户输入的前缀形式如 ~/、./、/）。
fn path_completions(prefix: &str, cwd: &Path) -> Vec<String> {
    if prefix == "~" {
        return home_dir()
            .map(|home| {
                let mut s = home.to_string_lossy().to_string();
                if !s.ends_with('/') {
                    s.push('/');
                }
                vec![s]
            })
            .unwrap_or_default();
    }
    let (display_root, fs_root, rest): (String, PathBuf, String) =
        if let Some(rest) = prefix.strip_prefix("~/") {
            let Some(home) = home_dir() else { return Vec::new() };
            ("~/".to_string(), home, rest.to_string())
        } else if let Some(rest) = prefix.strip_prefix('/') {
            ("/".to_string(), PathBuf::from("/"), rest.to_string())
        } else {
            (String::new(), cwd.to_path_buf(), prefix.to_string())
        };
    let (dir_part, file_prefix) = match rest.rfind('/') {
        Some(idx) => (&rest[..=idx], &rest[idx + 1..]),
        None => ("", rest.as_str()),
    };
    let search_dir = if dir_part.is_empty() { fs_root } else { fs_root.join(dir_part.trim_end_matches('/')) };
    let Ok(entries) = std::fs::read_dir(&search_dir) else { return Vec::new() };
    let include_hidden = file_prefix.starts_with('.');
    let mut out: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || (!include_hidden && name.starts_with('.')) {
            continue;
        }
        if !name.starts_with(file_prefix) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
            || std::fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false);
        let mut candidate = format!("{display_root}{dir_part}{name}");
        if is_dir && !candidate.ends_with('/') {
            candidate.push('/');
        }
        out.push(candidate);
    }
    out.sort();
    out.dedup();
    out
}

fn common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else { return String::new() };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in &items[1..] {
        let chars: Vec<char> = item.chars().collect();
        let mut keep = 0usize;
        while keep < prefix.len() && keep < chars.len() && prefix[keep] == chars[keep] {
            keep += 1;
        }
        prefix.truncate(keep);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

impl App {
    /// 系统命令行 TAB 补全：命令位置补全 PATH 命令 + 内建命令，参数位置补全文件/目录路径。
    /// 支持中文/Unicode 路径；多个候选时扩展公共前缀并在终端输出候选列表。
    pub(crate) fn complete_terminal_input(&mut self) {
        let chars: Vec<char> = self.terminal.editor.text.chars().collect();
        let cursor = self.terminal.editor.cursor.min(chars.len());
        let mut start = cursor;
        while start > 0 && !is_separator(chars[start - 1]) {
            start -= 1;
        }
        if start == cursor {
            return;
        }
        let raw_prefix: String = chars[start..cursor].iter().collect();
        if raw_prefix.is_empty() {
            return;
        }
        let (quote, match_prefix) = if let Some(rest) = raw_prefix.strip_prefix('\'') {
            (Some('\''), rest.to_string())
        } else if let Some(rest) = raw_prefix.strip_prefix('"') {
            (Some('"'), rest.to_string())
        } else {
            (None, raw_prefix.clone())
        };
        if match_prefix.is_empty() {
            return;
        }
        let before: String = chars[..start].iter().collect();
        let segment = before.rsplit(['|', '&', ';', '(', ')', '<', '>']).next().unwrap_or("");
        let command_position = segment.trim().is_empty();
        let use_command = command_position && !match_prefix.contains('/');
        let mut candidates: Vec<String> = if use_command {
            command_names().iter().filter(|name| name.starts_with(&match_prefix)).cloned().collect()
        } else {
            path_completions(&match_prefix, &self.terminal.cwd)
        };
        if candidates.is_empty() {
            return;
        }
        candidates.sort();
        candidates.dedup();
        let single = candidates.len() == 1;
        let completed = if single { candidates[0].clone() } else { common_prefix(&candidates) };
        let is_dir = single && completed.ends_with('/');
        if single || completed != match_prefix {
            let inner = if quote.is_some() { completed.clone() } else { completed.replace(' ', "\\ ") };
            let mut replacement = String::new();
            if let Some(q) = quote {
                replacement.push(q);
            }
            replacement.push_str(&inner);
            if single
                && !is_dir
                && let Some(q) = quote
            {
                replacement.push(q);
            }
            if single && !is_dir {
                replacement.push(' ');
            }
            self.terminal.editor.replace_char_range(start, cursor, &replacement);
            self.terminal.editor.hist_pos = None;
        }
        if candidates.len() > 1 {
            let shown: Vec<String> = candidates.iter().take(30).cloned().collect();
            let more = candidates.len().saturating_sub(shown.len());
            let suffix = if more > 0 { format!("  … +{more}") } else { String::new() };
            self.terminal.push_line(
                TerminalLineKind::Info,
                format!("补全候选（{}）：{}{}", candidates.len(), shown.join("  "), suffix),
            );
            self.terminal.scroll = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn test_app_with_cwd(dir: &Path) -> (App, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("mt-term-complete-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        app.terminal.cwd = dir.to_path_buf();
        (app, root)
    }

    #[test]
    fn tab_completes_commands_paths_and_unicode_names() {
        let work = std::env::temp_dir().join(format!("mt-term-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(work.join("测试目录")).unwrap();
        std::fs::write(work.join("alpha.txt"), "a").unwrap();
        std::fs::write(work.join("alpine.txt"), "b").unwrap();
        std::fs::write(work.join("测试文件.txt"), "c").unwrap();
        let (mut app, root) = test_app_with_cwd(&work);
        // 命令补全（内建命令唯一匹配）
        app.terminal.editor.set_text("umas");
        app.complete_terminal_input();
        assert_eq!(app.terminal.editor.text, "umask ");
        // 多候选路径：扩展公共前缀并列出候选
        app.terminal.editor.set_text("cat alp");
        app.complete_terminal_input();
        assert_eq!(app.terminal.editor.text, "cat alp");
        assert!(
            app.terminal.lines.iter().any(|l| l.text.contains("补全候选") && l.text.contains("alpha.txt"))
        );
        // 唯一路径补全：追加空格
        app.terminal.editor.set_text("cat alph");
        app.complete_terminal_input();
        assert_eq!(app.terminal.editor.text, "cat alpha.txt ");
        // 中文路径补全：扩展公共前缀
        app.terminal.editor.set_text("cat 测");
        app.complete_terminal_input();
        assert_eq!(app.terminal.editor.text, "cat 测试");
        assert!(app.terminal.lines.iter().any(|l| l.text.contains("测试文件.txt")));
        // 唯一中文文件：完整补全
        app.terminal.editor.set_text("cat 测试文");
        app.complete_terminal_input();
        assert_eq!(app.terminal.editor.text, "cat 测试文件.txt ");
        // 中文目录补全：保留尾随 /，不加空格
        app.terminal.editor.set_text("cd 测试目");
        app.complete_terminal_input();
        assert_eq!(app.terminal.editor.text, "cd 测试目录/");
        // 中文输入进入系统命令行编辑器（不进入主输入框、不改变焦点）
        app.pane_focus = PaneFocus::Terminal;
        app.terminal.editor.clear();
        app.editor.clear();
        for ch in "中文命令".chars() {
            app.handle_editor_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.terminal.editor.text, "中文命令");
        assert_eq!(app.editor.text, "");
        assert_eq!(app.pane_focus, PaneFocus::Terminal);
        let _ = std::fs::remove_dir_all(&work);
        let _ = std::fs::remove_dir_all(&root);
    }
}
