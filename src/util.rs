//! 无依赖的小工具：按显示宽度折行、截断、相对时间与 spinner。

use std::cell::Cell;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 把一行文本按终端显示宽度折行。优先在空格处断开；CJK 等无空格文本按字符断开。
pub fn wrap_line(text: &str, max_width: usize) -> Vec<String> {
    let max_width = max_width.max(1);
    let expanded = text.replace('\t', "    ");
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut last_space: Option<usize> = None;

    for ch in expanded.chars() {
        let cw = ch.width().unwrap_or(0);
        if cur_w + cw > max_width && !cur.is_empty() {
            if ch == ' ' {
                out.push(std::mem::take(&mut cur));
                cur_w = 0;
                last_space = None;
                continue;
            }
            if let Some(bi) = last_space {
                let head = cur[..bi].trim_end().to_string();
                let rest = cur[bi + 1..].to_string();
                if !head.is_empty() {
                    out.push(head);
                }
                cur = rest;
                cur_w = UnicodeWidthStr::width(cur.as_str());
                last_space = None;
            } else {
                out.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
            if cur_w + cw > max_width && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
        }
        if ch == ' ' && cur.is_empty() && !out.is_empty() {
            // 折行后的行首空格丢弃
            continue;
        }
        if ch == ' ' && !cur.is_empty() {
            last_space = Some(cur.len());
        }
        cur.push(ch);
        cur_w += cw;
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur.trim_end().to_string());
    }
    out
}

/// 把可能含换行的文本按宽度折行。
pub fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split('\n') {
        out.extend(wrap_line(raw, max_width));
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// 按显示宽度截断并追加省略号。
pub fn truncate_display(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let single = collapse_ws(text);
    if UnicodeWidthStr::width(single.as_str()) <= max_width {
        return single;
    }
    let budget = max_width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in single.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

thread_local! {
    static MARQUEE_PHASE: Cell<Option<u64>> = const { Cell::new(None) };
}

/// 由 UI 绘制入口设置当前空闲滚动相位（None 时不滚动）。
pub fn set_marquee_phase(phase: Option<u64>) {
    MARQUEE_PHASE.with(|cell| cell.set(phase));
}

/// 显示用截断：非空闲时与 truncate_display 相同；空闲滚动时对超出宽度的文本
/// 返回按显示宽度左移的窗口（保持原宽度并向左滚动显示完整内容）。
pub fn display_fit(text: &str, max_width: usize) -> String {
    let phase = MARQUEE_PHASE.with(|cell| cell.get());
    let Some(phase) = phase else {
        return truncate_display(text, max_width);
    };
    if max_width == 0 {
        return String::new();
    }
    let single = collapse_ws(text);
    let full_width = UnicodeWidthStr::width(single.as_str());
    if full_width <= max_width {
        return single;
    }
    let gap = "    ";
    let cycle_width = full_width + 4;
    let period = cycle_width + 4;
    let col_step = (phase / 3) as usize;
    let pos = col_step % period;
    let start_col = if pos >= cycle_width { 0 } else { pos };
    let doubled = format!("{single}{gap}{single}");
    let mut acc = 0usize;
    let mut start_char = 0usize;
    for (i, ch) in doubled.chars().enumerate() {
        if acc >= start_col {
            start_char = i;
            break;
        }
        acc += ch.width().unwrap_or(0);
        start_char = i + 1;
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in doubled.chars().skip(start_char) {
        let w = ch.width().unwrap_or(0);
        if used + w > max_width {
            break;
        }
        out.push(ch);
        used += w;
        if used >= max_width {
            break;
        }
    }
    if used < max_width {
        out.push_str(&" ".repeat(max_width - used));
    }
    out
}

/// 把换行与连续空白折叠为单个空格。
pub fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 截取最多 `max_chars` 个字符（按 Unicode 标量，不破坏 UTF-8）。
pub fn take_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// 字符数（非字节数）。
pub fn char_len(text: &str) -> usize {
    text.chars().count()
}

/// 将字符索引转换为字节索引；越界时返回 `text.len()`。
pub fn byte_index(text: &str, char_idx: usize) -> usize {
    text.char_indices().nth(char_idx).map(|(i, _)| i).unwrap_or(text.len())
}

/// 生成会话标题：取第一句话并截断。
pub fn title_from_text(text: &str, max_width: usize) -> String {
    let single = collapse_ws(text);
    if single.is_empty() {
        return "新会话".to_string();
    }
    truncate_display(&single, max_width.max(8))
}

pub fn relative_time(ms: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let diff = now - ms;
    if diff < 0 {
        return "刚刚".to_string();
    }
    let mins = diff / 60_000;
    if mins < 1 {
        "刚刚".to_string()
    } else if mins < 60 {
        format!("{mins} 分钟前")
    } else if mins < 60 * 24 {
        format!("{} 小时前", mins / 60)
    } else if mins < 60 * 24 * 7 {
        format!("{} 天前", mins / (60 * 24))
    } else {
        crate::config::format_timestamp(ms)
    }
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner_frame(tick: u64) -> &'static str {
    SPINNER[(tick as usize) % SPINNER.len()]
}

pub fn human_tokens(n: u64) -> String {
    if n >= 1_000_000_000_000 {
        format!("{:.2}T", n as f64 / 1_000_000_000_000.0)
    } else if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// 清理服务端/模型自动生成的标题中的 Markdown 标记，便于单行展示。
pub fn plain_title(text: &str) -> String {
    let cleaned = text.replace("**", "").replace(['`', '#'], "").replace('\n', " ");
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() { "未命名会话".to_string() } else { cleaned }
}

/// 路径的紧凑展示：超宽时保留末尾（项目名在末尾更易辨认），前面加省略号。
pub fn truncate_path(path: &str, max_width: usize) -> String {
    let path = path.trim();
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(path) <= max_width {
        return path.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let budget = max_width - 1;
    let mut tail: Vec<char> = Vec::new();
    let mut used = 0usize;
    for ch in path.chars().rev() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        used += w;
        tail.push(ch);
    }
    tail.reverse();
    format!("…{}", tail.into_iter().collect::<String>())
}

/// 金额字符串的展示规整：最多保留 4 位小数并去掉末尾多余的 0（解析失败时原样返回）。
pub fn format_amount(raw: &str) -> String {
    match raw.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => {
            let s = format!("{v:.4}");
            let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
            if s.is_empty() || s == "-0" { "0".to_string() } else { s }
        }
        _ => raw.trim().to_string(),
    }
}

/// 用系统默认浏览器打开 URL（依次尝试 RMAT_BROWSER / BROWSER / xdg-open / gio open / open）。
pub fn open_url(url: &str) {
    if std::env::var_os("RMAT_NO_BROWSER").is_some() || url.trim().is_empty() {
        return;
    }
    let mut cmds: Vec<Vec<String>> = Vec::new();
    if let Ok(browser) = std::env::var("RMAT_BROWSER") {
        let browser = browser.trim().to_string();
        if !browser.is_empty() {
            cmds.push(vec![browser]);
        }
    }
    // 优先桌面标准入口，避免某些终端环境里的 BROWSER 包装脚本只闪现/无响应。
    cmds.push(vec!["xdg-open".to_string()]);
    cmds.push(vec!["gio".to_string(), "open".to_string()]);
    if let Ok(browsers) = std::env::var("BROWSER") {
        for part in browsers.split(':').map(str::trim).filter(|s| !s.is_empty()) {
            cmds.push(vec![part.to_string()]);
        }
    }
    cmds.push(vec!["open".to_string()]);
    for cmd in cmds {
        let Some(program) = cmd.first() else { continue };
        let mut command = std::process::Command::new(program);
        command
            .args(&cmd[1..])
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if command.spawn().is_ok() {
            return;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_fit_marquees_only_when_phase_set() {
        set_marquee_phase(None);
        assert_eq!(display_fit("abcdef", 3), truncate_display("abcdef", 3));
        set_marquee_phase(Some(0));
        assert_eq!(display_fit("abcdef", 3), "abc");
        set_marquee_phase(Some(6));
        assert_eq!(display_fit("abcdef", 3), "cde");
        set_marquee_phase(Some(300));
        assert_eq!(UnicodeWidthStr::width(display_fit("abcdef", 3).as_str()), 3);
        set_marquee_phase(Some(60));
        assert!(!display_fit("中文测试内容", 5).is_empty());
        set_marquee_phase(Some(0));
        assert_eq!(display_fit("abc", 3), "abc");
        set_marquee_phase(None);
    }

    #[test]
    fn wraps_ascii_at_word_boundaries() {
        let lines = wrap_line("hello wonderful world", 12);
        assert_eq!(lines, vec!["hello", "wonderful", "world"]);
    }

    #[test]
    fn wraps_long_word_and_cjk() {
        assert_eq!(wrap_line("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        let lines = wrap_line("你好世界你好", 4);
        assert_eq!(lines, vec!["你好", "世界", "你好"]);
        assert!(lines.iter().all(|l| UnicodeWidthStr::width(l.as_str()) <= 4));
    }

    #[test]
    fn wraps_multiline_text() {
        let lines = wrap_text("a\n\nb", 10);
        assert_eq!(lines, vec!["a", "", "b"]);
    }

    #[test]
    fn truncates_by_display_width() {
        assert_eq!(truncate_display("abcdef", 4), "abc…");
        assert_eq!(truncate_display("你好世界", 4), "你…");
        assert_eq!(truncate_display("short", 10), "short");
    }

    #[test]
    fn formats_amounts_titles_and_large_tokens() {
        assert_eq!(format_amount("63.0269002000000000"), "63.0269");
        assert_eq!(format_amount("0"), "0");
        assert_eq!(format_amount("42.50"), "42.5");
        assert_eq!(format_amount("abc"), "abc");
        assert_eq!(plain_title("**你好** `世界`\n# 标题"), "你好 世界  标题");
        assert_eq!(truncate_path("/home/user/projects/demo", 25), "/home/user/projects/demo");
        assert_eq!(truncate_path("/home/user/projects/demo", 12), "…ojects/demo");
        assert_eq!(truncate_path("/abcdef", 1), "…");
        assert_eq!(truncate_path("/abcdef", 0), "");
        assert_eq!(plain_title("   "), "未命名会话");
        assert_eq!(human_tokens(6_245_071_563), "6.25B");
        assert_eq!(human_tokens(2_500_000), "2.5M");
        assert_eq!(human_tokens(999), "999");
    }

    #[test]
    fn char_indices_are_utf8_safe() {
        let s = "a你b";
        assert_eq!(byte_index(s, 2), 4);
        assert_eq!(char_len(s), 3);
        assert_eq!(take_chars(s, 2), "a你");
    }
}
