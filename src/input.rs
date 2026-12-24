//! 轻量多行输入编辑器：字符级光标、Unicode 安全编辑与历史导航。

use crate::util::{byte_index, char_len};

#[derive(Debug, Clone, Default)]
pub struct InputEditor {
    pub text: String,
    /// 光标位置（按 Unicode 标量计，0..=字符总数）。
    pub cursor: usize,
    pub history: Vec<String>,
    /// 浏览历史时的下标；None 表示正在编辑草稿。
    pub hist_pos: Option<usize>,
    draft: String,
}

impl InputEditor {
    pub fn new(history: Vec<String>) -> Self {
        Self { text: String::new(), cursor: 0, history, hist_pos: None, draft: String::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn char_count(&self) -> usize {
        char_len(&self.text)
    }

    fn byte_cursor(&self) -> usize {
        byte_index(&self.text, self.cursor)
    }

    fn reset_browse(&mut self) {
        self.hist_pos = None;
        self.draft.clear();
    }

    pub fn insert_char(&mut self, ch: char) {
        let at = self.byte_cursor();
        self.text.insert(at, ch);
        self.cursor += 1;
        self.reset_browse();
    }

    /// 插入一段文本（粘贴或补全）：规整换行、过滤控制字符、把制表符展开为空格。
    pub fn insert_str(&mut self, raw: &str) {
        let normalized: String = raw
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ")
            .chars()
            .filter_map(|c| match c {
                '\n' => Some('\n'),
                c if c.is_control() => None,
                c => Some(c),
            })
            .collect();
        if normalized.is_empty() {
            return;
        }
        let at = self.byte_cursor();
        self.text.insert_str(at, &normalized);
        self.cursor += char_len(&normalized);
        self.reset_browse();
    }

    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let start = byte_index(&self.text, self.cursor - 1);
        let end = byte_index(&self.text, self.cursor);
        self.text.replace_range(start..end, "");
        self.cursor -= 1;
        self.reset_browse();
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.cursor >= self.char_count() {
            return false;
        }
        let start = byte_index(&self.text, self.cursor);
        let end = byte_index(&self.text, self.cursor + 1);
        self.text.replace_range(start..end, "");
        self.reset_browse();
        true
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.char_count() {
            self.cursor += 1;
        }
    }

    /// 光标上移一个逻辑行，尽量保持列位置；已在首行返回 false。
    pub fn move_up(&mut self) -> bool {
        let chars: Vec<char> = self.text.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let mut line_start = 0usize;
        for (i, ch) in chars.iter().enumerate().take(cursor) {
            if *ch == '\n' {
                line_start = i + 1;
            }
        }
        if line_start == 0 {
            return false;
        }
        let col = cursor - line_start;
        let prev_end = line_start - 1;
        let prev_start = chars[..prev_end].iter().rposition(|ch| *ch == '\n').map(|i| i + 1).unwrap_or(0);
        let prev_len = prev_end - prev_start;
        self.cursor = prev_start + col.min(prev_len);
        true
    }

    /// 光标下移一个逻辑行，尽量保持列位置；已在末行返回 false。
    pub fn move_down(&mut self) -> bool {
        let chars: Vec<char> = self.text.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let Some(offset) = chars[cursor..].iter().position(|ch| *ch == '\n') else {
            return false;
        };
        let current_line_end = cursor + offset;
        let line_start = chars[..cursor].iter().rposition(|ch| *ch == '\n').map(|i| i + 1).unwrap_or(0);
        let col = cursor - line_start;
        let next_start = current_line_end + 1;
        let next_len =
            chars[next_start..].iter().position(|ch| *ch == '\n').unwrap_or(chars.len() - next_start);
        self.cursor = next_start + col.min(next_len);
        true
    }

    /// 按字符下标区间替换文本并更新光标（供系统命令行 TAB 补全使用）。
    pub fn replace_char_range(&mut self, start_char: usize, end_char: usize, replacement: &str) -> usize {
        let len = self.char_count();
        let start = start_char.min(len);
        let end = end_char.min(len).max(start);
        let byte_start = byte_index(&self.text, start);
        let byte_end = byte_index(&self.text, end);
        self.text.replace_range(byte_start..byte_end, replacement);
        self.cursor = start + char_len(replacement);
        self.reset_browse();
        self.cursor
    }

    pub fn home(&mut self) {
        // 逻辑行首（上一个换行之后）
        let before = &self.text[..self.byte_cursor()];
        self.cursor = before.rfind('\n').map(|i| char_len(&before[..=i])).unwrap_or(0);
    }

    pub fn end(&mut self) {
        // 逻辑行尾（下一个换行之前）
        let after = &self.text[self.byte_cursor()..];
        self.cursor = match after.find('\n') {
            Some(i) => self.cursor + char_len(&after[..i]),
            None => self.char_count(),
        };
    }

    pub fn move_word_left(&mut self) {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        self.cursor = i;
    }

    pub fn move_word_right(&mut self) {
        let chars: Vec<char> = self.text.chars().collect();
        let n = chars.len();
        let mut i = self.cursor;
        while i < n && chars[i].is_whitespace() {
            i += 1;
        }
        while i < n && !chars[i].is_whitespace() {
            i += 1;
        }
        self.cursor = i;
    }

    pub fn kill_to_start(&mut self) {
        let at = self.byte_cursor();
        self.text.replace_range(..at, "");
        self.cursor = 0;
        self.reset_browse();
    }

    pub fn kill_to_end(&mut self) {
        let at = self.byte_cursor();
        self.text.truncate(at);
        self.reset_browse();
    }

    pub fn delete_word_back(&mut self) {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        let start = byte_index(&self.text, i);
        let end = self.byte_cursor();
        self.text.replace_range(start..end, "");
        self.cursor = i;
        self.reset_browse();
    }

    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        self.cursor = 0;
        self.hist_pos = None;
        self.draft.clear();
        text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.char_count();
        self.hist_pos = None;
        self.draft.clear();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.hist_pos = None;
        self.draft.clear();
    }

    pub fn history_prev(&mut self) -> bool {
        if self.history.is_empty() {
            return false;
        }
        match self.hist_pos {
            None => {
                self.draft = self.text.clone();
                let idx = self.history.len() - 1;
                self.hist_pos = Some(idx);
                self.text = self.history[idx].clone();
                self.cursor = self.char_count();
                true
            }
            Some(i) if i > 0 => {
                self.hist_pos = Some(i - 1);
                self.text = self.history[i - 1].clone();
                self.cursor = self.char_count();
                true
            }
            _ => false,
        }
    }

    pub fn history_next(&mut self) -> bool {
        match self.hist_pos {
            None => false,
            Some(i) if i + 1 < self.history.len() => {
                self.hist_pos = Some(i + 1);
                self.text = self.history[i + 1].clone();
                self.cursor = self.char_count();
                true
            }
            Some(_) => {
                self.hist_pos = None;
                self.text = std::mem::take(&mut self.draft);
                self.cursor = self.char_count();
                true
            }
        }
    }

    pub fn push_history(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self.history.last().map(|s| s.as_str()) != Some(text) {
            self.history.push(text.to_string());
        }
        if self.history.len() > 200 {
            let start = self.history.len() - 200;
            self.history.drain(0..start);
        }
        self.hist_pos = None;
        self.draft.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_unicode_safely() {
        let mut ed = InputEditor::default();
        ed.insert_str("你好ab");
        assert_eq!(ed.cursor, 4);
        ed.move_left();
        ed.backspace();
        assert_eq!(ed.text, "你好b");
        assert_eq!(ed.cursor, 2);
        ed.move_left();
        ed.delete();
        assert_eq!(ed.text, "你b");
        ed.insert_char('！');
        assert_eq!(ed.text, "你！b");
        assert_eq!(ed.cursor, 2);
    }

    #[test]
    fn kill_and_word_operations() {
        let mut ed = InputEditor::default();
        ed.insert_str("hello world  again");
        ed.delete_word_back();
        assert_eq!(ed.text, "hello world  ");
        ed.kill_to_start();
        assert_eq!(ed.text, "");
        assert_eq!(ed.cursor, 0);
        ed.insert_str("line1\nline2");
        ed.home();
        assert_eq!(ed.cursor, 6);
        ed.kill_to_end();
        assert_eq!(ed.text, "line1\n");
        ed.insert_str("abc def ghi");
        ed.move_word_left();
        assert_eq!(ed.cursor, 14);
        ed.move_word_right();
        assert_eq!(ed.cursor, 17);
    }

    #[test]
    fn history_navigation_restores_draft() {
        let mut ed = InputEditor::new(vec!["first".into(), "second".into()]);
        ed.insert_str("draft");
        assert!(ed.history_prev());
        assert_eq!(ed.text, "second");
        assert!(ed.history_prev());
        assert_eq!(ed.text, "first");
        assert!(!ed.history_prev());
        assert!(ed.history_next());
        assert_eq!(ed.text, "second");
        assert!(ed.history_next());
        assert_eq!(ed.text, "draft");
        assert!(ed.hist_pos.is_none());
        ed.push_history("  ");
        assert_eq!(ed.history.len(), 2);
        ed.push_history("third");
        assert_eq!(ed.history.len(), 3);
    }

    #[test]
    fn paste_normalizes_newlines_and_control_chars() {
        let mut ed = InputEditor::default();
        ed.insert_str("a\r\nb\rc\u{0007}\td");
        assert_eq!(ed.text, "a\nb\nc    d");
        assert_eq!(ed.cursor, char_len(&ed.text));
    }

    #[test]
    fn vertical_cursor_moves_across_logical_lines() {
        let mut ed = InputEditor::default();
        ed.set_text("第一行abc\n第二行de\n末行");
        // 末行第 1 列（列 1）
        ed.cursor = ed.char_count() - 1;
        assert_eq!(ed.text.chars().nth(ed.cursor), Some('行'));
        assert!(ed.move_up());
        assert_eq!(ed.text.chars().nth(ed.cursor), Some('二')); // 第二行列 1
        assert!(ed.move_up());
        assert_eq!(ed.text.chars().nth(ed.cursor), Some('一')); // 第一行列 1
        assert!(!ed.move_up());
        assert!(ed.move_down());
        assert_eq!(ed.text.chars().nth(ed.cursor), Some('二'));
        assert!(ed.move_down());
        assert_eq!(ed.text.chars().nth(ed.cursor), Some('行'));
        assert!(!ed.move_down());
        // 列超出行长时贴齐行尾
        ed.set_text("ab\ncd");
        ed.cursor = 2; // 第一行行尾
        assert!(ed.move_down());
        assert_eq!(ed.cursor, 5); // 第二行行尾
        // 单行内容：上下键不移动光标、不改变文本
        ed.set_text("单段内容");
        ed.cursor = 2;
        assert!(!ed.move_up());
        assert!(!ed.move_down());
        assert_eq!(ed.cursor, 2);
        // 区间替换
        ed.set_text("cat 测");
        let cur = ed.replace_char_range(4, 5, "测试文件.txt ");
        assert_eq!(ed.text, "cat 测试文件.txt ");
        assert_eq!(cur, ed.char_count());
    }
}
