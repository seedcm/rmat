//! 输入框全屏、视口滚动与鼠标滚动条状态。

use super::*;

impl App {
    pub(crate) fn toggle_input_fullscreen(&mut self) {
        self.input_fullscreen = !self.input_fullscreen;
        self.reset_input_scroll();
        self.input_scrollbar_drag = false;
        if self.input_fullscreen {
            self.pane_focus = PaneFocus::Input;
            self.toast(ToastLevel::Info, "输入框已全屏（Alt+Enter 恢复；滚轮/PgUp/PgDn 或拖动滚动条滚动）");
        } else {
            self.toast(ToastLevel::Info, "输入框已复原（Alt+Enter 可再次全屏）");
        }
    }

    pub(crate) fn reset_input_scroll(&mut self) {
        self.input_scroll = 0;
        self.input_scroll_manual = false;
    }

    /// 滚动输入框文本视口（不移动光标）；up=true 向较早内容滚动。
    pub(crate) fn scroll_input_view(&mut self, up: bool, step: usize) {
        let total = self.input_total_rows.max(1);
        let visible = self.input_visible_rows.max(1);
        let max_scroll = total.saturating_sub(visible);
        if max_scroll == 0 {
            return;
        }
        let current = if self.input_scroll_manual {
            self.input_scroll.min(max_scroll)
        } else {
            self.input_view_top.min(max_scroll)
        };
        let next = if up {
            current.saturating_sub(step.max(1))
        } else {
            current.saturating_add(step.max(1)).min(max_scroll)
        };
        self.input_scroll = next;
        self.input_scroll_manual = true;
        // 视口立即更新，便于连续滚轮事件在下一帧前继续累加。
        self.input_view_top = next;
    }

    /// 鼠标点击/拖动输入框右侧滚动条：按轨道位置映射到文本顶部行。
    pub(crate) fn update_input_scroll_from_mouse(&mut self, row: u16) {
        let rect = self.ui_rects.input;
        let total = self.input_total_rows.max(1);
        let visible = self.input_visible_rows.max(1);
        let max_scroll = total.saturating_sub(visible);
        if max_scroll == 0 || rect.height < 3 {
            return;
        }
        let inner_h = rect.height.saturating_sub(2) as usize;
        if inner_h == 0 {
            return;
        }
        let track_top = rect.y.saturating_add(1);
        let track_bottom = rect.y.saturating_add(rect.height.saturating_sub(2));
        let row = row.clamp(track_top, track_bottom);
        let rel = row.saturating_sub(track_top) as usize;
        let target = if inner_h <= 1 {
            0
        } else {
            (rel * max_scroll + (inner_h.saturating_sub(1)) / 2) / (inner_h - 1)
        };
        self.input_scroll = target.min(max_scroll);
        self.input_scroll_manual = true;
        self.input_view_top = self.input_scroll;
    }

    pub(crate) fn input_scrollbar_at(&self, col: u16, row: u16) -> bool {
        let rect = self.ui_rects.input;
        if rect.width < 3 || rect.height < 3 {
            return false;
        }
        if self.input_total_rows <= self.input_visible_rows {
            return false;
        }
        let track_x = rect.x.saturating_add(rect.width.saturating_sub(1));
        col == track_x
            && row >= rect.y.saturating_add(1)
            && row <= rect.y.saturating_add(rect.height.saturating_sub(2))
    }
}
