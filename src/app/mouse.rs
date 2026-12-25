//! 鼠标支持：点击聚焦窗格/输入框、滚轮滚动目标窗格与弹层列表。

use super::*;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

fn hit(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

impl App {
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        self.idle_ticks = 0;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.handle_mouse_scroll(mouse.column, mouse.row, true),
            MouseEventKind::ScrollDown => self.handle_mouse_scroll(mouse.column, mouse.row, false),
            MouseEventKind::Down(MouseButton::Left) => {
                self.input_scrollbar_drag = false;
                self.handle_mouse_click(mouse.column, mouse.row);
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.input_scrollbar_drag {
                    self.update_input_scroll_from_mouse(mouse.row);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.input_scrollbar_drag = false;
            }
            _ => {}
        }
    }

    fn handle_mouse_scroll(&mut self, col: u16, row: u16, up: bool) {
        if self.overlay.is_some() {
            let step = 3usize;
            let adjust = |value: &mut usize| {
                if up {
                    *value = value.saturating_sub(step);
                } else {
                    *value = value.saturating_add(step);
                }
            };
            match self.overlay {
                Some(OverlayKind::Help) => adjust(&mut self.help_scroll),
                Some(OverlayKind::Sessions) => adjust(&mut self.history_preview_scroll),
                Some(OverlayKind::Models) => adjust(&mut self.picker_scroll),
                Some(OverlayKind::Backends) => adjust(&mut self.backend_scroll),
                Some(OverlayKind::Projects) => adjust(&mut self.projects_scroll),
                Some(OverlayKind::Rounds) => adjust(&mut self.rounds_scroll),
                Some(OverlayKind::InputHistory) => adjust(&mut self.input_history_preview_scroll),
                Some(OverlayKind::Commands) => adjust(&mut self.commands_scroll),
                _ => {}
            }
            return;
        }
        let rects = self.ui_rects;
        if hit(rects.input, col, row) {
            self.scroll_input_view(up, 3);
            return;
        }
        let step = 3usize;
        let apply = |value: &mut usize, max: Option<usize>| {
            if up {
                *value = max
                    .map(|m| value.saturating_add(step).min(m))
                    .unwrap_or_else(|| value.saturating_add(step));
            } else {
                *value = value.saturating_sub(step);
            }
        };
        if hit(rects.results, col, row) {
            apply(&mut self.scroll, None);
        } else if hit(rects.thinking, col, row) {
            apply(&mut self.think_scroll, None);
        } else if hit(rects.tools, col, row) {
            apply(&mut self.tool_scroll, Some(self.tool_scroll_max));
        } else if hit(rects.terminal, col, row) {
            self.terminal.scroll_by(up, step);
        }
    }

    fn handle_mouse_click(&mut self, col: u16, row: u16) {
        if self.overlay.is_some() {
            return;
        }
        let rects = self.ui_rects;
        if hit(rects.input, col, row) {
            self.pane_focus = PaneFocus::Input;
            if self.input_scrollbar_at(col, row) {
                self.input_scrollbar_drag = true;
                self.update_input_scroll_from_mouse(row);
            } else {
                self.reset_input_scroll();
            }
        } else if hit(rects.results, col, row) {
            self.pane_focus = PaneFocus::Results;
        } else if hit(rects.thinking, col, row) && self.show_reasoning {
            self.pane_focus = PaneFocus::Thinking;
        } else if hit(rects.tools, col, row) {
            self.pane_focus = PaneFocus::Tools;
        } else if hit(rects.terminal, col, row) {
            self.pane_focus = PaneFocus::Terminal;
        } else if let Some(queue) = rects.queue
            && hit(queue, col, row)
        {
            self.open_queue_overlay();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    #[test]
    fn mouse_click_focuses_panes_and_wheel_scrolls_under_cursor() {
        let root = std::env::temp_dir().join(format!("rmat-mouse-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        app.ui_rects = UiRects {
            results: Rect::new(0, 0, 40, 20),
            thinking: Rect::new(40, 0, 40, 10),
            tools: Rect::new(40, 10, 40, 5),
            terminal: Rect::new(40, 15, 40, 5),
            input: Rect::new(0, 20, 40, 3),
            queue: None,
        };
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.pane_focus, PaneFocus::Results);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.scroll, 3);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.scroll, 0);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 45,
            row: 17,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.pane_focus, PaneFocus::Terminal);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 22,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.pane_focus, PaneFocus::Terminal);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 22,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.pane_focus, PaneFocus::Input);
        let _ = std::fs::remove_dir_all(&root);
    }
}
