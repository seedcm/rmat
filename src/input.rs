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
}
