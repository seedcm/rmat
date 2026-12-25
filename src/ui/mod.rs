//! TUI 渲染：主布局、侧栏、头部、对话流水、输入框、状态栏与命令菜单。
//! 弹层绘制位于 `overlays` 子模块。

mod overlays;

use std::collections::HashMap;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{
    App, ConnectedModel, DshConnStatus, ModelStatusEntry, ModelStatusTone, OverlayKind, PaneFocus,
    ToastLevel, UiRects,
};
use crate::config::{BackendKind, format_clock_secs, format_duration_ms, format_timestamp_secs, now_millis};
use crate::model::{Message, MessageStats, RequestTiming, Role, TokenTotals, ToolCallStatus, request_timing};
use crate::strata::StrataLifecycle;
use crate::sysmon;
use crate::theme::Palette;
use crate::util::{
    display_fit, human_tokens, plain_title, set_marquee_phase, spinner_frame, truncate_path, wrap_line,
};

/// 约 1.2s 无按键/鼠标/粘贴操作后，主界面（无弹层时）截断文本自动向左滚动显示完整内容；
/// 弹层打开期间保持静态截断，避免设置面板/详情信息抖动。
const MARQUEE_IDLE_TICKS: u64 = 10;

pub(crate) fn marquee_phase_for(app: &App) -> Option<u64> {
    (app.config.ui.marquee_enabled && app.overlay.is_none() && app.idle_ticks >= MARQUEE_IDLE_TICKS)
        .then(|| app.idle_ticks - MARQUEE_IDLE_TICKS)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    set_marquee_phase(marquee_phase_for(app));
    draw_inner(frame, app);
    set_marquee_phase(None);
}

fn draw_inner(frame: &mut Frame, app: &mut App) {
    let p = app.theme.palette();
    let area = frame.area();
    frame.render_widget(Block::default().style(Style::default().bg(p.bg).fg(p.text)), area);

    if area.width < 46 || area.height < 12 {
        draw_too_small(frame, area, &p, app);
        return;
    }

    if app.input_fullscreen && app.overlay.is_none() {
        draw_fullscreen_input(frame, area, app, &p);
        return;
    }

    let show_sidebar = app.show_sidebar && area.width >= 112 && area.height >= 24;
    let sidebar_w: u16 = if show_sidebar { 28 } else { 0 };
    let main_x = area.x + sidebar_w;
    let main_w = area.width.saturating_sub(sidebar_w);
    let main = Rect::new(main_x, area.y, main_w, area.height);

    if show_sidebar {
        let side = Rect::new(area.x, area.y, sidebar_w, area.height);
        draw_sidebar(frame, side, app, &p);
    }

    if main_w >= 78 && main.height > 8 {
        draw_wide_main(frame, main, app, &p);
    } else {
        draw_compact_main(frame, main, app, &p);
    }
    draw_active_overlay(frame, app, &p);
}

fn draw_active_overlay(frame: &mut Frame, app: &mut App, p: &Palette) {
    match app.overlay {
        Some(OverlayKind::Help) => overlays::draw_help(frame, app, p),
        Some(OverlayKind::Login) => overlays::draw_login(frame, app, p),
        Some(OverlayKind::DeepSeekKey) => overlays::draw_deepseek_key(frame, app, p),
        Some(OverlayKind::AccountAuth) => overlays::draw_account_auth(frame, app, p),
        Some(OverlayKind::NetworkAuth) => overlays::draw_network_auth(frame, app, p),
        Some(OverlayKind::Strata) => overlays::draw_strata(frame, app, p),
        Some(OverlayKind::Sessions) => overlays::draw_sessions(frame, app, p),
        Some(OverlayKind::Models) => overlays::draw_models(frame, app, p),
        Some(OverlayKind::Dsh) => overlays::draw_dsh(frame, app, p),
        Some(OverlayKind::Params) => overlays::draw_params(frame, app, p),
        Some(OverlayKind::Usage) => overlays::draw_usage(frame, app, p),
        Some(OverlayKind::Backends) => overlays::draw_backends(frame, app, p),
        Some(OverlayKind::Permissions) => overlays::draw_permissions(frame, app, p),
        Some(OverlayKind::Queue) => overlays::draw_queue(frame, app, p),
        Some(OverlayKind::Confirm) => overlays::draw_confirm(frame, app, p),
        Some(OverlayKind::HistoryDelete) => overlays::draw_history_delete(frame, app, p),
        Some(OverlayKind::Quit) => overlays::draw_quit(frame, app, p),
        Some(OverlayKind::Rename) => overlays::draw_rename(frame, app, p),
        Some(OverlayKind::Save) => overlays::draw_save(frame, app, p),
        Some(OverlayKind::Projects) => overlays::draw_projects(frame, app, p),
        Some(OverlayKind::Rounds) => overlays::draw_rounds(frame, app, p),
        Some(OverlayKind::InputHistory) => overlays::draw_input_history(frame, app, p),
        Some(OverlayKind::Commands) => overlays::draw_commands(frame, app, p),
        Some(OverlayKind::ThinkingDetail) => overlays::draw_thinking_detail(frame, app, p),
        Some(OverlayKind::ToolDetail) => overlays::draw_tool_detail(frame, app, p),
        Some(OverlayKind::QueueQuick) => overlays::draw_queue_picker(frame, app, p),
        Some(OverlayKind::RecentCommands) => overlays::draw_recent_commands(frame, app, p),
        Some(OverlayKind::UploadPicker) => overlays::draw_upload_picker(frame, app, p),
        Some(OverlayKind::AttachPath) => overlays::draw_attach_path(frame, app, p),
        Some(OverlayKind::StagedAttachments) => overlays::draw_staged_attachments(frame, app, p),
        Some(OverlayKind::Console) => overlays::draw_console(frame, app, p),
        Some(OverlayKind::SystemSettings) => overlays::draw_system_settings(frame, app, p),
        Some(OverlayKind::LocalServiceConfig) => overlays::draw_local_service_config(frame, app, p),
        Some(OverlayKind::LocalModelPicker) => overlays::draw_local_model_picker(frame, app, p),
        Some(OverlayKind::Services) => overlays::draw_services(frame, app, p),
        Some(OverlayKind::OnlineProviderConfig) => overlays::draw_online_provider_config(frame, app, p),
        Some(OverlayKind::ServiceModelSearch) => overlays::draw_service_model_search(frame, app, p),
        Some(OverlayKind::NewSessionSetup) => overlays::draw_new_session_setup(frame, app, p),
        None => {}
    }
}

fn draw_wide_main(frame: &mut Frame, main: Rect, app: &mut App, p: &Palette) {
    let header_h = 3u16;
    let status_h = 1u16;
    let total_w = main.width;
    let left_w = ((((total_w as u32) * 55) / 100).max(46).min(total_w.saturating_sub(30) as u32)) as u16;
    let right_w = total_w.saturating_sub(left_w);
    let input_inner_w = left_w.saturating_sub(4).max(8) as usize;
    let input_layout = layout_input(
        &app.editor.text,
        app.editor.cursor,
        input_inner_w,
        6,
        app.input_scroll_manual.then_some(app.input_scroll),
    );
    let input_h = input_layout.visible_rows as u16 + 2;
    let header_area = Rect::new(main.x, main.y, main.width, header_h);
    let status_area = main.y.saturating_add(main.height.saturating_sub(status_h));
    let status_rect = Rect::new(main.x, status_area, main.width, status_h);
    let full_body_h = main.height.saturating_sub(header_h + status_h);
    // 模型状态面板：显示在主界面顶部（头部下方、执行过程与结果/思考过程上方）。
    let model_entries = app.model_status_entries();
    let max_model_rows = if main.height >= 44 {
        4
    } else if main.height >= 32 {
        3
    } else {
        2
    };
    let connected_models = app.connected_models();
    let top_rows = model_entries.len().max(connected_models.len().max(1)).clamp(1, max_model_rows) as u16;
    let panel_h = (top_rows + 2).min(full_body_h.saturating_sub(8)).max(3).min(full_body_h);
    let top_y = main.y + header_h;
    // 顶部一行：左侧模型状态，右侧模型列表（两者同高、上下齐平）；模型列表为空时模型状态占满整行。
    let (panel_area, models_area) = if connected_models.is_empty() {
        (Rect::new(main.x, top_y, main.width, panel_h), None)
    } else {
        let max_models_w = main.width.saturating_sub(40).max(30);
        let models_w = (((main.width as u32 * 34) / 100) as u16).clamp(30, max_models_w);
        let status_w = main.width.saturating_sub(models_w);
        (
            Rect::new(main.x, top_y, status_w, panel_h),
            Some(Rect::new(main.x + status_w, top_y, models_w, panel_h)),
        )
    };
    let body_h = full_body_h.saturating_sub(panel_h);
    let body = Rect::new(main.x, top_y + panel_h, main.width, body_h);
    let left_col = Rect::new(body.x, body.y, left_w, body.height);
    let right_col = Rect::new(body.x + left_w, body.y, right_w, body.height);
    let left_content = left_col;

    // 左列内容区：焦点在「执行过程与结果」时纵向展开占满内容区（隐藏排队区/输入框），失焦后恢复默认布局。
    let expand_results = app.pane_focus == PaneFocus::Results;
    let (results_area, queue_area, input_area) = if expand_results {
        (left_content, None, Rect::default())
    } else {
        let raw_queue_h = queue_panel_height(app);
        let queue_h = if raw_queue_h > 0 {
            raw_queue_h.min(left_content.height.saturating_sub(input_h + 3))
        } else {
            0
        };
        let mut constraints = vec![Constraint::Min(3)];
        if queue_h > 0 {
            constraints.push(Constraint::Length(queue_h));
        }
        constraints.push(Constraint::Length(input_h));
        let left_chunks =
            Layout::default().direction(Direction::Vertical).constraints(constraints).split(left_content);
        let results = left_chunks[0];
        let queue = (queue_h > 0).then(|| left_chunks[1]);
        let input = left_chunks[1 + usize::from(queue_h > 0)];
        (results, queue, input)
    };
    app.ui_rects =
        UiRects { results: results_area, input: input_area, queue: queue_area, ..UiRects::default() };

    draw_header(frame, header_area, app, p);
    draw_model_status_panel(frame, panel_area, app, p, &model_entries);
    if let Some(area) = models_area {
        draw_connected_models_pane(frame, area, app, p, &connected_models);
    }
    let messages = app.active_messages().to_vec();
    draw_results_pane(frame, results_area, &messages, app, p);
    if let Some(area) = queue_area {
        draw_queue_panel(frame, area, app, p);
    }
    if !expand_results {
        draw_input(frame, input_area, app, p, &input_layout);
    }
    // 右列：思考过程 + 模型调用工具 + 系统命令行（终端默认高度与左侧输入框对齐）
    draw_right_column(frame, right_col, &messages, app, p, input_h);
    draw_status_bar(frame, status_rect, app, p);
    if app.overlay.is_none() && app.pane_focus == PaneFocus::Input {
        draw_command_popup(frame, body, input_area, app, p);
    }
}

fn draw_connected_models_pane(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    p: &Palette,
    models: &[ConnectedModel],
) {
    if area.width == 0 || area.height < 2 {
        return;
    }
    let connected = models.iter().filter(|m| m.connected).count();
    let running = models.iter().filter(|m| m.running).count();
    let active_key = app.active_model_key();
    let title = format!(" 模型列表 · 已连接 {connected} · 运行中 {running} · Alt+. / Alt+, 切换 ");
    let border = if running > 0 { p.accent2 } else { p.border };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.panel).fg(p.text))
        .title(Span::styled(
            display_fit(&title, area.width.saturating_sub(2) as usize),
            Style::default().fg(border).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let slots = inner.height as usize;
    let overflow = models.len() > slots && slots >= 2;
    let take_n = if overflow { slots - 1 } else { slots };
    let mut lines: Vec<Line<'static>> = Vec::new();
    for model in models.iter().take(take_n) {
        let is_active = model.key == active_key;
        let marker = if is_active { "▶" } else { " " };
        let (icon, icon_color) = if model.running {
            (spinner_frame(app.tick).to_string(), p.accent)
        } else if model.connected {
            ("●".to_string(), p.green)
        } else {
            ("○".to_string(), p.muted)
        };
        let status = if model.running {
            "运行中"
        } else if model.connected {
            "已连接"
        } else {
            "未连接"
        };
        let project = if model.project_path.trim().is_empty() {
            String::new()
        } else {
            let name = std::path::Path::new(model.project_path.trim())
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| model.project_path.clone());
            format!(" · 项目 {name}")
        };
        let progress_text = if model.running {
            app.model_progress_for_key(&model.key)
                .map(|info| format!(" · {}", info.compact()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let text = format!(
            " {marker} {icon} {} · {} [{}]{}{}",
            model.label, model.model, status, project, progress_text
        );
        let text = display_fit(&text, width);
        let style = if is_active {
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD)
        } else if model.running {
            Style::default().fg(p.accent).bg(p.panel)
        } else if model.connected {
            Style::default().fg(p.text).bg(p.panel)
        } else {
            Style::default().fg(p.muted).bg(p.panel)
        };
        lines.push(Line::from(Span::styled(text, style)));
        let _ = icon_color;
    }
    if overflow {
        lines.push(Line::from(Span::styled(
            display_fit(
                &format!("… 其余 {} 个模型（Alt+. / Alt+, 可循环切换）", models.len() - take_n),
                width,
            ),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), inner);
}

fn draw_model_status_panel(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    p: &Palette,
    entries: &[ModelStatusEntry],
) {
    if area.width == 0 || area.height < 2 {
        return;
    }
    let connected = entries.iter().filter(|e| e.connected).count();
    let busy = entries.iter().filter(|e| e.busy).count();
    let title = format!(" 模型状态 · 已连接 {connected} · 运行中 {busy} ");
    let border = if busy > 0 { p.accent2 } else { p.border };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.panel).fg(p.text))
        .title(Span::styled(
            display_fit(&title, area.width.saturating_sub(2) as usize),
            Style::default().fg(border).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let slots = inner.height as usize;
    let overflow = entries.len() > slots && slots >= 2;
    let take_n = if overflow { slots - 1 } else { slots };
    let mut lines: Vec<Line<'static>> = Vec::new();
    for entry in entries.iter().take(take_n) {
        let (icon, icon_color) = match entry.tone {
            ModelStatusTone::Busy => (spinner_frame(app.tick).to_string(), p.accent),
            ModelStatusTone::Connected => ("●".to_string(), p.green),
            ModelStatusTone::Done => ("✔".to_string(), p.green),
            ModelStatusTone::Error => ("✖".to_string(), p.red),
            ModelStatusTone::Idle => ("○".to_string(), p.accent),
            ModelStatusTone::Muted => ("○".to_string(), p.muted),
        };
        let detail = if entry.detail.is_empty() { String::new() } else { format!("  {}", entry.detail) };
        let rest = format!(" {} · {}  [{}]{}", entry.label, entry.model, entry.state, detail);
        let rest = display_fit(&rest, width.saturating_sub(2));
        let fg = if entry.busy {
            p.accent
        } else if entry.tone == ModelStatusTone::Error {
            p.red
        } else if entry.tone == ModelStatusTone::Muted {
            p.muted
        } else {
            p.text
        };
        lines.push(Line::from(vec![
            Span::styled(icon, Style::default().fg(icon_color).bg(p.panel)),
            Span::styled(rest, Style::default().fg(fg).bg(p.panel)),
        ]));
    }
    if overflow {
        let rest = entries.len().saturating_sub(take_n);
        lines.push(Line::from(Span::styled(
            display_fit(&format!("… 其余 {rest} 个模型/运行（/parallel status 查看）"), width),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), inner);
}

fn draw_compact_main(frame: &mut Frame, main: Rect, app: &mut App, p: &Palette) {
    let input_inner_w = main.width.saturating_sub(4).max(8) as usize;
    let input_layout = layout_input(
        &app.editor.text,
        app.editor.cursor,
        input_inner_w,
        6,
        app.input_scroll_manual.then_some(app.input_scroll),
    );
    let input_h = input_layout.visible_rows as u16 + 2;
    let header_h: u16 = 3;
    let status_h: u16 = 1;
    let queue_h = queue_panel_height(app);
    let mut constraints = vec![Constraint::Length(header_h), Constraint::Min(3)];
    if queue_h > 0 {
        constraints.push(Constraint::Length(queue_h));
    }
    constraints.push(Constraint::Length(input_h));
    constraints.push(Constraint::Length(status_h));
    let chunks = Layout::default().direction(Direction::Vertical).constraints(constraints).split(main);
    let header_area = chunks[0];
    let transcript_area = chunks[1];
    let queue_idx = usize::from(queue_h > 0);
    let queue_area = (queue_h > 0).then(|| chunks[2]);
    let input_area = chunks[2 + queue_idx];
    let status_area = chunks[3 + queue_idx];
    app.ui_rects =
        UiRects { results: transcript_area, input: input_area, queue: queue_area, ..UiRects::default() };
    draw_header(frame, header_area, app, p);
    draw_transcript(frame, transcript_area, app, p);
    if let Some(area) = queue_area {
        draw_queue_panel(frame, area, app, p);
    }
    draw_input(frame, input_area, app, p, &input_layout);
    draw_status_bar(frame, status_area, app, p);
    if app.overlay.is_none() && app.pane_focus == PaneFocus::Input {
        draw_command_popup(frame, transcript_area, input_area, app, p);
    }
}

fn draw_results_pane(frame: &mut Frame, rect: Rect, messages: &[Message], app: &mut App, p: &Palette) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let inner_w = rect.width.saturating_sub(2).max(8) as usize;
    let lines = build_transcript(messages, inner_w, app, p, TranscriptMode::ProcessOnly);
    let tokens = TokenTotals::from_messages(messages).total_tokens;
    let focused = app.pane_focus == PaneFocus::Results;
    let mut scroll = app.scroll;
    render_scroll_pane(
        frame,
        rect,
        "执行过程与结果",
        p.accent,
        lines,
        &mut scroll,
        "暂无执行过程或结果",
        tokens,
        focused,
        p,
    );
    app.scroll = scroll;
}

fn draw_right_column(
    frame: &mut Frame,
    rect: Rect,
    messages: &[Message],
    app: &mut App,
    p: &Palette,
    terminal_default_h: u16,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let tool_views = collect_tool_views(messages, app);
    // 焦点窗口纵向展开占满右列；取消激活（焦点移走）恢复默认分栏大小。
    match app.pane_focus {
        PaneFocus::Terminal => {
            app.ui_rects.thinking = Rect::default();
            app.ui_rects.tools = Rect::default();
            app.ui_rects.terminal = rect;
            frame.render_widget(Clear, rect);
            draw_terminal_pane(frame, rect, app, p, true);
            return;
        }
        PaneFocus::Thinking if app.show_reasoning => {
            app.ui_rects.thinking = rect;
            app.ui_rects.tools = Rect::default();
            app.ui_rects.terminal = Rect::default();
            frame.render_widget(Clear, rect);
            draw_thinking_pane(frame, rect, messages, app, p);
            return;
        }
        PaneFocus::Tools => {
            app.ui_rects.thinking = Rect::default();
            app.ui_rects.tools = rect;
            app.ui_rects.terminal = Rect::default();
            frame.render_widget(Clear, rect);
            draw_tools_pane(frame, rect, &tool_views, app, p);
            return;
        }
        _ => {}
    }
    let terminal_h = terminal_default_h.max(3).min(rect.height.saturating_sub(6).max(3));
    let remaining = rect.height.saturating_sub(terminal_h).max(4);
    let desired_tools_h = if tool_views.is_empty() {
        4
    } else {
        (tool_views.len().saturating_mul(2) + 2).min(u16::MAX as usize) as u16
    };
    let min_thinking_h = 4u16.min(remaining / 2);
    let max_tools_h = remaining.saturating_sub(min_thinking_h).max(3);
    let tools_h = desired_tools_h.min(max_tools_h).min(remaining.saturating_sub(2).max(2)).max(2);
    let thinking_h = remaining.saturating_sub(tools_h).max(2);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(thinking_h),
            Constraint::Length(tools_h),
            Constraint::Length(terminal_h),
        ])
        .split(rect);
    let thinking_rect = chunks[0];
    let tools_rect = chunks[1];
    let terminal_rect = chunks[2];
    app.ui_rects.thinking = thinking_rect;
    app.ui_rects.tools = tools_rect;
    app.ui_rects.terminal = terminal_rect;

    draw_thinking_pane(frame, thinking_rect, messages, app, p);
    draw_tools_pane(frame, tools_rect, &tool_views, app, p);
    draw_terminal_pane(frame, terminal_rect, app, p, false);
}

fn draw_thinking_pane(frame: &mut Frame, rect: Rect, messages: &[Message], app: &mut App, p: &Palette) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let show_reasoning = app.show_reasoning;
    let inner_w = rect.width.saturating_sub(2).max(8) as usize;
    let (mut lines, highlight_start, selected_start) = build_thinking_transcript(messages, inner_w, app, p);
    if !show_reasoning {
        lines.clear();
    }
    while lines.last().is_some_and(|l| l.spans.iter().all(|s| s.content.trim().is_empty())) {
        lines.pop();
    }
    if app.think_scroll_to_focus {
        if show_reasoning && let Some(line_idx) = highlight_start {
            let visible_h = rect.height.saturating_sub(2) as usize;
            let max_scroll = lines.len().saturating_sub(visible_h);
            let top = line_idx.min(max_scroll);
            app.think_scroll = max_scroll.saturating_sub(top);
        }
        app.think_scroll_to_focus = false;
    }
    if app.think_scroll_to_selection {
        if show_reasoning && let Some(line_idx) = selected_start {
            let visible_h = rect.height.saturating_sub(2) as usize;
            let max_scroll = lines.len().saturating_sub(visible_h);
            let top = line_idx.min(max_scroll);
            app.think_scroll = max_scroll.saturating_sub(top);
        }
        app.think_scroll_to_selection = false;
    }
    let mut scroll = app.think_scroll;
    let placeholder = if show_reasoning {
        "暂无思考过程（模型未返回思考内容）"
    } else {
        "思考过程窗格已隐藏（Ctrl+O 显示）"
    };
    let thinking_tokens = if show_reasoning { thinking_tokens(messages) } else { 0 };
    let thinking_focused = show_reasoning && app.pane_focus == PaneFocus::Thinking;
    let thinking_title = if show_reasoning {
        match app.active_progress() {
            Some(info) => format!("思考过程 · {}", info.compact()),
            None => "思考过程".to_string(),
        }
    } else {
        "思考过程（已隐藏）".to_string()
    };
    render_scroll_pane(
        frame,
        rect,
        &thinking_title,
        if show_reasoning { p.purple } else { p.border },
        lines,
        &mut scroll,
        placeholder,
        thinking_tokens,
        thinking_focused,
        p,
    );
    app.think_scroll = scroll;
}

fn vt_color(color: vt100::Color, default: Color) -> Color {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(idx) => match idx {
            0 => Color::Black,
            1 => Color::Red,
            2 => Color::Green,
            3 => Color::Yellow,
            4 => Color::Blue,
            5 => Color::Magenta,
            6 => Color::Cyan,
            7 => Color::Gray,
            8 => Color::DarkGray,
            9 => Color::LightRed,
            10 => Color::LightGreen,
            11 => Color::LightYellow,
            12 => Color::LightBlue,
            13 => Color::LightMagenta,
            14 => Color::LightCyan,
            15 => Color::White,
            other => Color::Indexed(other),
        },
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn draw_terminal_pane(frame: &mut Frame, rect: Rect, app: &mut App, p: &Palette, expanded: bool) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let focused = expanded || app.pane_focus == PaneFocus::Terminal;
    if focused && !app.terminal.started {
        app.ensure_terminal_started();
    }
    let border = if focused { p.accent2 } else { p.border };
    let shell = app.terminal.title_shell();
    let cwd = display_fit(&app.terminal.cwd.display().to_string(), rect.width.saturating_sub(26) as usize);
    let marker = if focused { "▶ " } else { "" };
    let title = if !app.terminal.started {
        format!(" {marker}系统命令行 · 系统终端（聚焦启动） ")
    } else if let Some(code) = app.terminal.exited {
        let code_text = code.map(|c| format!("[{c}]")).unwrap_or_default();
        format!(" {marker}系统命令行 · {shell} · 已退出{code_text}（Enter 重启） ")
    } else {
        format!(" {marker}系统命令行 · {shell} · {cwd} ")
    };
    let title = display_fit(&title, rect.width.saturating_sub(2) as usize);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.bg).fg(p.text))
        .title(Span::styled(title, Style::default().fg(border).bg(p.bg).add_modifier(Modifier::BOLD)));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if !app.terminal.started || app.terminal.screen().is_none() {
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                " 系统终端尚未启动",
                Style::default().fg(p.accent2).bg(p.bg).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                " 聚焦本窗口（Alt+4 / Shift+←→ / 点击）或直接输入即可启动当前系统登录 Shell 终端",
                Style::default().fg(p.muted).bg(p.bg),
            )),
            Line::from(Span::styled(
                " 支持全部系统命令、原生 Tab 补全、中文输入、交互式程序（vim/htop/ssh 等）与持久 Shell 状态",
                Style::default().fg(p.muted).bg(p.bg),
            )),
        ];
        frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.bg)), inner);
        return;
    }
    app.terminal.resize(inner.height, inner.width);
    let cursor_visible = focused && app.terminal.exited.is_none() && app.terminal.scroll == 0;
    let mut rendered: Vec<Line<'static>> = Vec::with_capacity(inner.height as usize);
    if let Some(screen) = app.terminal.screen() {
        let (cur_row, cur_col) = screen.cursor_position();
        let show_cursor = cursor_visible && !screen.hide_cursor();
        for row in 0..inner.height {
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut current = String::new();
            let mut current_style = Style::default().fg(p.text).bg(p.bg);
            let mut have_style = false;
            for col in 0..inner.width {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let symbol = if cell.contents().is_empty() { " " } else { cell.contents() };
                let mut fg = vt_color(cell.fgcolor(), p.text);
                let mut bg = vt_color(cell.bgcolor(), p.bg);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let mut style = Style::default().fg(fg).bg(bg);
                if cell.bold() {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if cell.dim() {
                    style = style.add_modifier(Modifier::DIM);
                }
                if cell.italic() {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                if cell.underline() {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
                if show_cursor && row == cur_row && col == cur_col {
                    style = Style::default().fg(p.bg).bg(p.accent2).add_modifier(Modifier::BOLD);
                }
                if !have_style {
                    current_style = style;
                    have_style = true;
                } else if style != current_style {
                    spans.push(Span::styled(std::mem::take(&mut current), current_style));
                    current_style = style;
                }
                current.push_str(symbol);
            }
            if !current.is_empty() {
                spans.push(Span::styled(current, current_style));
            }
            if spans.is_empty() {
                spans.push(Span::styled(" ".repeat(inner.width as usize), Style::default().bg(p.bg)));
            }
            rendered.push(Line::from(spans));
        }
    }
    frame.render_widget(Paragraph::new(Text::from(rendered)).style(Style::default().bg(p.bg)), inner);
}

fn draw_too_small(frame: &mut Frame, area: Rect, p: &Palette, app: &App) {
    let lines = vec![
        Line::from(Span::styled(
            "◆ RMAT · RUST-MY-AI-TUI",
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            format!("终端窗口过小（当前 {}×{}）", area.width, area.height),
            Style::default().fg(p.accent2),
        )),
        Line::from(Span::styled(
            "请调整到至少 46 列 × 12 行；推荐 110×32 以上以显示侧栏。",
            Style::default().fg(p.muted),
        )),
        Line::from(""),
        Line::from(Span::styled("输入 /quit 退出", Style::default().fg(p.muted))),
    ];
    let _ = app;
    let inner =
        Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(2));
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

// ───────────────────────────── 侧栏 ─────────────────────────────

fn dot(label: &str, color: Color) -> Span<'static> {
    Span::styled(format!("● {label}"), Style::default().fg(color).add_modifier(Modifier::BOLD))
}

fn draw_sidebar(frame: &mut Frame, area: Rect, app: &App, p: &Palette) {
    let block = Block::default()
        .borders(Borders::RIGHT)
        .border_style(Style::default().fg(p.border))
        .style(Style::default().bg(p.panel).fg(p.text));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let x = area.x + 1;
    let w = area.width.saturating_sub(2) as usize;
    if w < 8 || inner.height < 8 {
        return;
    }
    let mut lines: Vec<Line<'static>> = Vec::new();

    // 品牌区
    if area.height >= 40 {
        for raw in ["██▀▀ █▄ ▄█ ▄█▀█▄ ▀█▀", "██▄▄ █ ▀ █ █▀▀▀█  █ ", "██ █ █   █ █   █  █ "]
        {
            lines.push(Line::from(Span::styled(
                raw,
                Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
            )));
        }
        lines.push(Line::from(Span::styled(
            format!("  RUST-MY-AI-TUI v{}", env!("CARGO_PKG_VERSION")),
            Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(vec![
            Span::styled("◆ RMAT", Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
            Span::styled(" · RUST-MY-AI-TUI", Style::default().fg(p.muted)),
        ]));
    }
    lines.push(Line::from(""));

    // 实时系统硬件监视（Logo 下方）
    lines.push(Line::from(Span::styled(
        "系统监控 · 实时",
        Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
    )));
    lines.extend(monitor_lines(app, p, w));
    if area.height >= 34 {
        let project = app.current_project_path();
        let line = if project.is_empty() {
            Line::from(Span::styled("项目 · 未设置", Style::default().fg(p.muted)))
        } else {
            Line::from(vec![
                Span::styled("项目 · ", Style::default().fg(p.muted)),
                Span::styled(
                    truncate_path(&project, w.saturating_sub(7)),
                    Style::default().fg(p.accent2).add_modifier(Modifier::BOLD),
                ),
            ])
        };
        lines.push(line);
    }
    lines.push(Line::from(""));

    // 后端卡片
    let en = app.is_english();
    let services_key = app.shortcut_key_label("service_settings");
    lines.push(Line::from(Span::styled(
        if en {
            format!("Backend · {services_key} services")
        } else {
            format!("后端 · {services_key} 服务设置")
        },
        Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
    )));
    lines.extend(backend_card_lines(app, p, w));
    lines.push(Line::from(""));

    // 会话列表
    let local_lines = sidebar_sessions(app, p, w);
    lines.push(Line::from(Span::styled(
        if en {
            format!("Sessions ({})", sidebar_session_count(app))
        } else {
            format!("会话（{}）", sidebar_session_count(app))
        },
        Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
    )));
    let used = lines.len();
    // 底部：1 行分隔线 + 6 行快捷键（F1..F12，按当前快捷键配置动态显示）
    let footer_height = 7usize;
    let footer_top = area.y + area.height.saturating_sub(footer_height as u16);
    let avail_sessions =
        (inner.height as usize).saturating_sub(used).saturating_sub(footer_height + 1).max(1);
    lines.extend(local_lines.into_iter().take(avail_sessions));

    // 底部提示：统一的两列固定宽度网格（键帽 4 列、标签 7 列，F1..F12 按配置动态显示并纵向对齐）
    let actions: Vec<&str> = (0..12).map(|i| app.config.ui.shortcuts.key_action(i)).collect();
    let label = |idx: usize| sidebar_shortcut_label(actions[idx], en);
    let footer = vec![
        Line::from(Span::styled("─".repeat(w), Style::default().fg(p.border))),
        sidebar_footer_row("F1", label(0), "F2", label(1), p),
        sidebar_footer_row("F3", label(2), "F4", label(3), p),
        sidebar_footer_row("F5", label(4), "F6", label(5), p),
        sidebar_footer_row("F7", label(6), "F8", label(7), p),
        sidebar_footer_row("F9", label(8), "F10", label(9), p),
        sidebar_footer_row("F11", label(10), "F12", label(11), p),
    ];
    for (offset, line) in lines.into_iter().enumerate() {
        let y = inner.y + offset as u16;
        if y >= footer_top {
            break;
        }
        frame.render_widget(Paragraph::new(line), Rect::new(x, y, w as u16, 1));
    }
    // 底部提示贴底
    let bottom = area.y + area.height;
    for (offset, line) in footer.into_iter().enumerate() {
        let fy = footer_top + offset as u16;
        if fy >= bottom {
            break;
        }
        frame.render_widget(Paragraph::new(line), Rect::new(x, fy, w as u16, 1));
    }
}

fn sidebar_footer_key(key: &'static str, p: &Palette) -> Span<'static> {
    let raw = if key.len() >= 3 { format!("{key} ") } else { format!(" {key} ") };
    Span::styled(raw, Style::default().fg(p.bg).bg(p.border).add_modifier(Modifier::BOLD))
}

fn sidebar_shortcut_label(action: &str, en: bool) -> &'static str {
    match action {
        "help" => {
            if en {
                "Help"
            } else {
                "帮助"
            }
        }
        "service_settings" => {
            if en {
                "Services"
            } else {
                "服务设置"
            }
        }
        "model_sessions" => {
            if en {
                "Sessions"
            } else {
                "模型会话"
            }
        }
        "history" => {
            if en {
                "History"
            } else {
                "历史"
            }
        }
        "usage" => {
            if en {
                "Usage"
            } else {
                "用量"
            }
        }
        "models" => {
            if en {
                "Models"
            } else {
                "模型"
            }
        }
        "permissions" => {
            if en {
                "Perms"
            } else {
                "权限"
            }
        }
        "console" => {
            if en {
                "Console"
            } else {
                "控制台"
            }
        }
        "system_settings" => {
            if en {
                "Config"
            } else {
                "设置"
            }
        }
        "queue" => {
            if en {
                "Queue"
            } else {
                "队列"
            }
        }
        "backends" => {
            if en {
                "Backend"
            } else {
                "后端"
            }
        }
        "strata" => {
            if en {
                "Strata"
            } else {
                "本地"
            }
        }
        "dsh" => {
            if en {
                "DSH"
            } else {
                "在线"
            }
        }
        "params" => {
            if en {
                "Params"
            } else {
                "参数"
            }
        }
        "" => {
            if en {
                "Empty"
            } else {
                "空"
            }
        }
        _ => "?",
    }
}

fn sidebar_footer_label(label: &'static str, p: &Palette) -> Span<'static> {
    let width = UnicodeWidthStr::width(label);
    let padded = if width < 8 { format!("{label}{}", " ".repeat(8 - width)) } else { label.to_string() };
    Span::styled(padded, Style::default().fg(p.muted))
}

fn sidebar_footer_row(
    k1: &'static str,
    l1: &'static str,
    k2: &'static str,
    l2: &'static str,
    p: &Palette,
) -> Line<'static> {
    Line::from(vec![
        sidebar_footer_key(k1, p),
        Span::raw(" "),
        sidebar_footer_label(l1, p),
        sidebar_footer_key(k2, p),
        Span::raw(" "),
        sidebar_footer_label(l2, p),
    ])
}

fn sidebar_session_count(app: &App) -> usize {
    match &app.backend {
        BackendKind::Dsh => app.dsh_sessions.len() + usize::from(app.dsh_active_session.is_none()),
        _ => {
            let key = app.backend.key();
            app.local_sessions.iter().filter(|m| m.backend == key).count()
                + usize::from(!app.local_session.has_conversation())
        }
    }
}

fn sidebar_sessions(app: &App, p: &Palette, w: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    match &app.backend {
        BackendKind::Strata | BackendKind::Provider(_) => {
            let key = app.backend.key();
            if !app.local_session.has_conversation() {
                out.push(Line::from(vec![
                    Span::styled("▸ ", Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                    Span::styled("新会话", Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                ]));
            }
            let mut shown = 0usize;
            for meta in app.local_sessions.iter().filter(|m| m.backend == key) {
                shown += 1;
                let active = meta.id == app.local_session.id && app.local_session.has_conversation();
                let marker = if active { "▸ " } else { "  " };
                let style = if active {
                    Style::default().fg(p.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.text)
                };
                let title = display_fit(&plain_title(&meta.title), w.saturating_sub(2));
                out.push(Line::from(vec![
                    Span::styled(marker, Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(title, style),
                ]));
            }
            if shown == 0 && !app.local_session.has_conversation() {
                out.push(Line::from(Span::styled("  还没有历史会话", Style::default().fg(p.muted))));
            }
        }
        BackendKind::Dsh => {
            if !matches!(app.dsh_status, DshConnStatus::Connected) {
                out.push(Line::from(Span::styled(
                    format!("  {}", display_fit(&app.dsh_status.label(), w.saturating_sub(2))),
                    Style::default().fg(p.muted),
                )));
                out.push(Line::from(Span::styled(
                    "  按 F2 服务设置 → 在线服务连接/登录控制台",
                    Style::default().fg(p.muted),
                )));
                return out;
            }
            if app.dsh_active_session.is_none() {
                out.push(Line::from(vec![
                    Span::styled("▸ ", Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                    Span::styled("新会话", Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                ]));
            }
            for s in &app.dsh_sessions {
                let active = app.dsh_active_session.as_deref() == Some(s.id.as_str());
                let marker = if active { "▸ " } else { "  " };
                let style = if active {
                    Style::default().fg(p.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.text)
                };
                let suffix = if s.running { " ◌" } else { "" };
                let title = display_fit(&format!("{}{}", plain_title(&s.title), suffix), w.saturating_sub(2));
                out.push(Line::from(vec![
                    Span::styled(marker, Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(title, style),
                ]));
            }
            if app.dsh_sessions.is_empty() {
                out.push(Line::from(Span::styled("  还没有远端会话", Style::default().fg(p.muted))));
            }
        }
    }
    out
}

fn backend_card_lines(app: &App, p: &Palette, w: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    // 本地 Strata 卡片
    {
        let active = app.backend == BackendKind::Strata;
        let border = if active { p.accent } else { p.border };
        let title_style =
            Style::default().fg(if active { p.accent } else { p.muted }).add_modifier(Modifier::BOLD);
        out.push(Line::from(Span::styled(
            format!("╭─ 本地 Strata {}", "─".repeat(w.saturating_sub(16).max(1))),
            Style::default().fg(border),
        )));
        let (status_span, status_color) = match app.strata_lifecycle {
            StrataLifecycle::Running => (dot("运行中", p.green), p.green),
            StrataLifecycle::Starting => (Span::styled("◌ 启动中…", Style::default().fg(p.accent)), p.accent),
            StrataLifecycle::Stopping => (Span::styled("◌ 停止中…", Style::default().fg(p.accent)), p.accent),
            StrataLifecycle::Verifying => {
                (Span::styled("◌ 校验中…", Style::default().fg(p.accent)), p.accent)
            }
            StrataLifecycle::Unknown => (Span::styled("◌ 检测中…", Style::default().fg(p.muted)), p.muted),
            StrataLifecycle::Stopped => (dot("未运行", p.accent2), p.accent2),
        };
        let _ = (status_color, title_style);
        let line1 = vec![
            Span::raw("│ "),
            status_span,
            Span::styled(format!("  {}", if active { "当前" } else { " " }), Style::default().fg(p.muted)),
        ];
        out.push(compose_inside(line1, Line::from(Span::styled("│", Style::default().fg(border))), w));
        let model = display_fit(&app.effective_local_model(), w.saturating_sub(5));
        let line2 = if app.strata_status.reachable {
            vec![
                Span::raw("│ "),
                Span::styled(model, Style::default().fg(p.text).add_modifier(Modifier::BOLD)),
            ]
        } else if app.strata.has_profile() {
            vec![
                Span::raw("│ "),
                Span::styled(
                    display_fit(
                        &format!("profile: {}", app.strata.profile.clone().unwrap_or_default()),
                        w.saturating_sub(4),
                    ),
                    Style::default().fg(p.muted),
                ),
            ]
        } else {
            vec![Span::raw("│ "), Span::styled("未发现 Strata profile", Style::default().fg(p.muted))]
        };
        out.push(compose_inside(line2, Line::from(Span::styled("│", Style::default().fg(border))), w));
        out.push(Line::from(Span::styled(
            format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
            Style::default().fg(border),
        )));
    }
    out.push(Line::from(""));
    // 在线 DSH 卡片
    {
        let active = app.backend == BackendKind::Dsh;
        let border = if active { p.purple } else { p.border };
        out.push(Line::from(Span::styled(
            format!("╭─ 在线 DSH {}", "─".repeat(w.saturating_sub(14).max(1))),
            Style::default().fg(border),
        )));
        let status_span = match &app.dsh_status {
            DshConnStatus::Connected => dot("已连接", p.green),
            DshConnStatus::Connecting => Span::styled("◌ 连接中…", Style::default().fg(p.accent)),
            DshConnStatus::Disconnected => Span::styled("○ 未登录", Style::default().fg(p.muted)),
            DshConnStatus::Error(_) => dot("连接失败", p.red),
        };
        let line1 = vec![
            Span::raw("│ "),
            status_span,
            Span::styled(format!("  {}", if active { "当前" } else { " " }), Style::default().fg(p.muted)),
        ];
        out.push(compose_inside(line1, Line::from(Span::styled("│", Style::default().fg(border))), w));
        let line2 = match (&app.dsh_account, &app.dsh_status) {
            (Some(acct), DshConnStatus::Connected) => {
                let (text, color) = match &app.deepseek_account_check {
                    crate::app::DeepSeekAccountCheckState::LoggedIn { .. } => {
                        let who = app
                            .deepseek_account_check
                            .identity()
                            .unwrap_or_else(|| "DeepSeek 账号".to_string());
                        (format!("已登录 · {who}"), p.green)
                    }
                    crate::app::DeepSeekAccountCheckState::Checking => {
                        ("正在检测账号登录…".to_string(), p.accent)
                    }
                    crate::app::DeepSeekAccountCheckState::Failed(_) => ("账号检测未通过".to_string(), p.red),
                    crate::app::DeepSeekAccountCheckState::Unknown => {
                        let who = if acct.username.is_empty() {
                            String::new()
                        } else {
                            format!("{}@", acct.username)
                        };
                        (format!("{who}{}", crate::config::display_authority(&acct.url)), p.text)
                    }
                };
                let text = display_fit(&text, w.saturating_sub(4));
                vec![Span::raw("│ "), Span::styled(text, Style::default().fg(color))]
            }
            (Some(acct), _) => {
                let text = display_fit(&crate::config::display_authority(&acct.url), w.saturating_sub(4));
                vec![Span::raw("│ "), Span::styled(text, Style::default().fg(p.muted))]
            }
            (None, _) => {
                vec![Span::raw("│ "), Span::styled("未登录 · F2 服务设置登录", Style::default().fg(p.muted))]
            }
        };
        out.push(compose_inside(line2, Line::from(Span::styled("│", Style::default().fg(border))), w));
        out.push(Line::from(Span::styled(
            format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
            Style::default().fg(border),
        )));
    }
    // 当前激活的自定义提供方卡片（或提示还有 N 个提供方）
    if let BackendKind::Provider(id) = &app.backend {
        out.push(Line::from(""));
        let border = p.accent2;
        let provider = app.find_provider(id);
        let title = provider.map(|p| p.name()).unwrap_or_else(|| format!("提供方 {id}"));
        let label = format!("╭─ {} ", display_fit(&title, w.saturating_sub(5)));
        let fill = w.saturating_sub(UnicodeWidthStr::width(label.as_str()));
        out.push(Line::from(Span::styled(
            format!("{label}{}╮", "─".repeat(fill.saturating_sub(1))),
            Style::default().fg(border),
        )));
        let (status, color) = match provider {
            Some(pr) if pr.reachable => (format!("{} · 可用", pr.config.kind.label()), p.green),
            Some(pr) => (format!("{} · 不可达", pr.config.kind.label()), p.red),
            None => ("未找到".to_string(), p.red),
        };
        let line1 = vec![
            Span::raw("│ "),
            Span::styled(format!("● {status}"), Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled("  当前", Style::default().fg(p.muted)),
        ];
        out.push(compose_inside(line1, Line::from(Span::styled("│", Style::default().fg(border))), w));
        let model = display_fit(&app.active_model_label(), w.saturating_sub(4));
        let line2 = vec![
            Span::raw("│ "),
            Span::styled(model, Style::default().fg(p.text).add_modifier(Modifier::BOLD)),
        ];
        out.push(compose_inside(line2, Line::from(Span::styled("│", Style::default().fg(border))), w));
        out.push(Line::from(Span::styled(
            format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
            Style::default().fg(border),
        )));
    } else if !app.providers.is_empty() {
        out.push(Line::from(Span::styled(
            format!("  另有 {} 个模型提供方 · F2 服务设置", app.providers.len()),
            Style::default().fg(p.muted),
        )));
    }
    out
}

fn compose_inside(mut left: Vec<Span<'static>>, right: Line<'static>, width: usize) -> Line<'static> {
    let lw: usize = left.iter().map(span_width).sum();
    let rw: usize = right.spans.iter().map(span_width).sum();
    if lw + rw < width {
        left.push(Span::raw(" ".repeat(width - lw - rw)));
        left.extend(right.spans);
        Line::from(left)
    } else {
        Line::from(left)
    }
}

pub(super) fn span_width(span: &Span<'_>) -> usize {
    UnicodeWidthStr::width(span.content.as_ref())
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    spans.iter().map(span_width).sum()
}

fn fit_line(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let lw = spans_width(&left);
    let rw = spans_width(&right);
    let mut spans = left;
    if lw + rw < width {
        spans.push(Span::raw(" ".repeat(width - lw - rw)));
        spans.extend(right);
    } else if lw < width && rw > 0 {
        spans.push(Span::raw(" "));
        let budget = width.saturating_sub(lw + 1);
        spans.extend(truncate_spans(right, budget));
    }
    Line::from(spans)
}

fn truncate_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut used = 0usize;
    let mut out = Vec::new();
    for span in spans {
        let sw = span_width(&span);
        if used + sw <= width {
            used += sw;
            out.push(span);
        } else {
            let budget = width.saturating_sub(used);
            if budget > 0 {
                let text = display_fit(span.content.as_ref(), budget);
                let style = span.style;
                out.push(Span::styled(text, style));
            }
            break;
        }
    }
    out
}

// ───────────────────────────── 头部 ─────────────────────────────

fn draw_header(frame: &mut Frame, area: Rect, app: &App, p: &Palette) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(p.border))
        .style(Style::default().bg(p.panel).fg(p.text));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let inner = Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), inner.height);
    let width = inner.width as usize;

    let badge = match &app.backend {
        BackendKind::Strata => Span::styled(
            " ◆ 本地 Strata ",
            Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD),
        ),
        BackendKind::Dsh => {
            Span::styled(" ◆ 在线 DSH ", Style::default().fg(p.bg).bg(p.purple).add_modifier(Modifier::BOLD))
        }
        BackendKind::Provider(_) => Span::styled(
            format!(" ◆ {} ", app.backend_display_name()),
            Style::default().fg(p.bg).bg(p.accent2).add_modifier(Modifier::BOLD),
        ),
    };
    let model = app.active_model_label();
    let title = app.active_title();
    let left = vec![
        badge,
        Span::styled(format!(" {model}"), Style::default().fg(p.text).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  ·  {title}"), Style::default().fg(p.muted)),
    ];

    let mut right: Vec<Span<'static>> = Vec::new();
    if app.scroll > 0 {
        right.push(Span::styled(format!("↥ 结果 {} 行  ", app.scroll), Style::default().fg(p.accent2)));
    }
    if app.think_scroll > 0 {
        right.push(Span::styled(format!("↥ 思考 {} 行  ", app.think_scroll), Style::default().fg(p.purple)));
    }
    if app.active_generating() {
        right.push(Span::styled(
            format!("{} 生成中  ", spinner_frame(app.tick)),
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
        ));
    }
    match &app.backend {
        BackendKind::Strata => {
            let status_span = match app.strata_lifecycle {
                StrataLifecycle::Running => dot("已连接", p.green),
                StrataLifecycle::Starting => Span::styled("◌ 启动中…", Style::default().fg(p.accent)),
                StrataLifecycle::Stopping => Span::styled("◌ 停止中…", Style::default().fg(p.accent)),
                StrataLifecycle::Verifying => Span::styled("◌ 校验中…", Style::default().fg(p.accent)),
                StrataLifecycle::Unknown => Span::styled("◌ 检测中…", Style::default().fg(p.muted)),
                StrataLifecycle::Stopped => dot("未运行", p.accent2),
            };
            right.push(status_span);
            if let Some(tps) = app.last_tps {
                right.push(Span::styled(format!("  {:.1} tok/s", tps), Style::default().fg(p.muted)));
            }
        }
        BackendKind::Dsh => {
            match &app.dsh_status {
                DshConnStatus::Connected => right.push(dot("已连接", p.green)),
                DshConnStatus::Connecting => {
                    right.push(Span::styled("◌ 连接中…", Style::default().fg(p.accent)))
                }
                DshConnStatus::Disconnected => {
                    right.push(Span::styled("○ 未登录", Style::default().fg(p.muted)))
                }
                DshConnStatus::Error(_) => right.push(dot("连接失败", p.red)),
            }
            if app.dsh_run_state.running {
                right.push(Span::styled("  回合运行中", Style::default().fg(p.accent)));
            } else if app.dsh_loading_session {
                right.push(Span::styled("  载入中…", Style::default().fg(p.accent)));
            }
        }
        BackendKind::Provider(id) => match app.find_provider(id) {
            Some(provider) if provider.reachable => {
                right.push(dot(&format!("{} · 可用", provider.config.kind.label()), p.green))
            }
            Some(provider) => right.push(dot(&format!("{} · 不可达", provider.config.kind.label()), p.red)),
            None => right.push(dot("提供方未找到", p.red)),
        },
    }
    let usage = app.context_usage();
    let pct = usage.percent();
    let ctx_color = if pct >= 90 {
        p.red
    } else if pct >= 70 {
        p.accent2
    } else {
        p.muted
    };
    right.push(Span::styled(
        format!(
            "  ctx {}/{} ({}%)",
            human_tokens(usage.used as u64),
            human_tokens(usage.configured as u64),
            pct
        ),
        Style::default().fg(ctx_color),
    ));
    if let Some((text, ok)) = app.header_balance_status() {
        right
            .push(Span::styled(format!("  {text}"), Style::default().fg(if ok { p.green } else { p.muted })));
    }
    if !app.queue.is_empty() {
        right.push(Span::styled(
            format!("  排队 {} 项{}", app.queue.len(), if app.queue_paused { "（暂停）" } else { "" }),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    }
    let totals = app.session_token_totals();
    if totals.total_tokens > 0 {
        right.push(Span::styled(
            format!("  Σ {} tok", human_tokens(totals.total_tokens)),
            Style::default().fg(p.muted),
        ));
        if let Some(rate) = totals.cache_hit_rate()
            && totals.cache_read_tokens > 0
        {
            right.push(Span::styled(format!(" · 缓存 {:.0}%", rate * 100.0), Style::default().fg(p.muted)));
        }
    }
    // 优先保留右侧状态/ctx/余额，左侧模型与会话标题按剩余宽度自适应截断。
    let right_w = spans_width(&right);
    let left_budget = width.saturating_sub(right_w.saturating_add(1));
    let left = truncate_spans(left, left_budget);
    let line = fit_line(left, right, width);
    frame.render_widget(Paragraph::new(line), inner);
}

// ───────────────────────────── 对话区 ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptMode {
    /// 窄屏单栏：执行过程、结果与思考过程合并显示。
    Combined,
    /// 左栏：只显示执行过程与结果。
    ProcessOnly,
}

fn draw_transcript(frame: &mut Frame, area: Rect, app: &mut App, p: &Palette) {
    if area.width < 6 || area.height == 0 {
        return;
    }
    let inner = Rect::new(area.x + 1, area.y, area.width.saturating_sub(2), area.height);
    let messages: Vec<Message> = app.active_messages().to_vec();

    if messages.is_empty() && app.backend == BackendKind::Dsh && app.dsh_loading_session {
        let line = Line::from(Span::styled(
            format!("{} 正在载入 DSH 会话…", spinner_frame(app.tick)),
            Style::default().fg(p.accent),
        ));
        frame.render_widget(Paragraph::new(line), Rect::new(inner.x, inner.y + 1, inner.width, 1));
        return;
    }
    if messages.is_empty() {
        draw_welcome(frame, inner, app, p);
        return;
    }

    // 聊天窗口左右分栏：左侧只显示执行过程和结果，右侧显示思考过程。
    if inner.width >= 78 {
        draw_split_transcript(frame, inner, &messages, app, p);
        return;
    }

    // 窄终端退化：单栏合并显示，保证内容仍可读。
    let mut lines = build_transcript(&messages, inner.width as usize, app, p, TranscriptMode::Combined);
    while lines.last().is_some_and(|l| l.spans.iter().all(|s| s.content.trim().is_empty())) {
        lines.pop();
    }
    let total = lines.len();
    let h = inner.height as usize;
    let max_scroll = total.saturating_sub(h);
    if app.scroll > max_scroll {
        app.scroll = max_scroll;
    }
    let top = max_scroll.saturating_sub(app.scroll);
    let window: Vec<Line<'static>> = lines.into_iter().skip(top).take(h).collect();
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.bg)), inner);
}

fn draw_split_transcript(frame: &mut Frame, area: Rect, messages: &[Message], app: &mut App, p: &Palette) {
    let total_w = area.width;
    let left_w = ((((total_w as u32) * 55) / 100).max(46).min(total_w.saturating_sub(30) as u32)) as u16;
    let right_w = total_w.saturating_sub(left_w);
    let left_rect = Rect::new(area.x, area.y, left_w, area.height);
    let right_rect = Rect::new(area.x + left_w, area.y, right_w, area.height);
    let left_inner_w = left_w.saturating_sub(2).max(8) as usize;
    let right_inner_w = right_w.saturating_sub(2).max(8) as usize;

    let left_lines = build_transcript(messages, left_inner_w, app, p, TranscriptMode::ProcessOnly);
    let left_tokens = TokenTotals::from_messages(messages).total_tokens;
    let left_focused = app.pane_focus == PaneFocus::Results;
    let mut left_scroll = app.scroll;
    render_scroll_pane(
        frame,
        left_rect,
        "执行过程与结果",
        p.accent,
        left_lines,
        &mut left_scroll,
        "暂无执行过程或结果",
        left_tokens,
        left_focused,
        p,
    );
    app.scroll = left_scroll;

    // 右栏上下分栏：上方思考过程（自动折叠/历史定位），下方模型调用工具。
    let tool_views = collect_tool_views(messages, app);
    // 宽度保持与思考窗格一致；高度按实际内容自适应（每个工具 2 行 + 上下边框），
    // 仅受右栏可用高度约束（为思考窗格保留最小显示空间）。
    let desired_tools_h = if tool_views.is_empty() {
        4
    } else {
        (tool_views.len().saturating_mul(2) + 2).min(u16::MAX as usize) as u16
    };
    let min_thinking_h = 6u16.min(area.height / 2);
    let max_tools_h = area.height.saturating_sub(min_thinking_h).max(3);
    let tools_h = desired_tools_h.min(max_tools_h).min(area.height.saturating_sub(2).max(2)).max(2);
    let thinking_h = area.height.saturating_sub(tools_h).max(2);
    let tools_h = area.height.saturating_sub(thinking_h);
    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(thinking_h), Constraint::Length(tools_h)])
        .split(right_rect);
    let thinking_rect = right_chunks[0];
    let tools_rect = right_chunks[1];

    let show_reasoning = app.show_reasoning;
    let (mut right_lines, highlight_start, _) = build_thinking_transcript(messages, right_inner_w, app, p);
    if !show_reasoning {
        right_lines.clear();
    }
    while right_lines.last().is_some_and(|l| l.spans.iter().all(|s| s.content.trim().is_empty())) {
        right_lines.pop();
    }
    if app.think_scroll_to_focus {
        if show_reasoning && let Some(line_idx) = highlight_start {
            let visible_h = thinking_rect.height.saturating_sub(2) as usize;
            let total = right_lines.len();
            let max_scroll = total.saturating_sub(visible_h);
            let top = line_idx.min(max_scroll);
            app.think_scroll = max_scroll.saturating_sub(top);
        }
        app.think_scroll_to_focus = false;
    }
    let mut right_scroll = app.think_scroll;
    let placeholder = if show_reasoning {
        "暂无思考过程（模型未返回思考内容）"
    } else {
        "思考过程窗格已隐藏（Ctrl+O 显示）"
    };
    let thinking_tokens = if show_reasoning { thinking_tokens(messages) } else { 0 };
    let thinking_focused = show_reasoning && app.pane_focus == PaneFocus::Thinking;
    render_scroll_pane(
        frame,
        thinking_rect,
        if show_reasoning { "思考过程" } else { "思考过程（已隐藏）" },
        if show_reasoning { p.purple } else { p.border },
        right_lines,
        &mut right_scroll,
        placeholder,
        thinking_tokens,
        thinking_focused,
        p,
    );
    app.think_scroll = right_scroll;

    draw_tools_pane(frame, tools_rect, &tool_views, app, p);
}

#[allow(clippy::too_many_arguments)]
fn render_scroll_pane(
    frame: &mut Frame,
    rect: Rect,
    base_title: &str,
    base_border: Color,
    mut lines: Vec<Line<'static>>,
    scroll: &mut usize,
    placeholder: &str,
    tokens: u64,
    focused: bool,
    p: &Palette,
) {
    while lines.last().is_some_and(|l| l.spans.iter().all(|s| s.content.trim().is_empty())) {
        lines.pop();
    }
    let (total, chars) = content_line_stats(&lines);
    let border = if focused { base_border } else { p.border };
    let marker = if focused { "▶ " } else { "" };
    let title = format!(" {marker}{base_title} · 行 {total} · 字 {chars} · {tokens} tok ");
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.bg).fg(p.text))
        .title(Span::styled(title, Style::default().fg(border).bg(p.bg).add_modifier(Modifier::BOLD)));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if lines.is_empty() {
        let line = Line::from(Span::styled(
            display_fit(placeholder, inner.width.saturating_sub(2) as usize),
            Style::default().fg(p.muted).bg(p.bg).add_modifier(Modifier::ITALIC),
        ));
        let y = inner.y + (inner.height / 3).min(inner.height.saturating_sub(1));
        frame
            .render_widget(Paragraph::new(line), Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1));
        return;
    }
    let h = inner.height as usize;
    let max_scroll = total.saturating_sub(h);
    if *scroll > max_scroll {
        *scroll = max_scroll;
    }
    let top = max_scroll.saturating_sub(*scroll);
    let window: Vec<Line<'static>> = lines.iter().skip(top).take(h).cloned().collect();
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.bg)), inner);
    draw_scrollbar(frame, rect, top, total, h, border, p);
}

fn content_line_stats(lines: &[Line<'_>]) -> (usize, usize) {
    let chars = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.chars().filter(|c| !c.is_whitespace()).count())
                .sum::<usize>()
        })
        .sum();
    (lines.len(), chars)
}

fn thinking_tokens(messages: &[Message]) -> u64 {
    messages
        .iter()
        .filter(|m| m.role == Role::Assistant && m.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty()))
        .filter_map(|m| m.stats.as_ref())
        .map(|stats| stats.completion_tokens.or(stats.total_tokens).unwrap_or(0))
        .sum()
}

#[allow(clippy::too_many_arguments)]
fn draw_scrollbar(
    frame: &mut Frame,
    rect: Rect,
    top: usize,
    total: usize,
    visible: usize,
    color: Color,
    p: &Palette,
) {
    draw_scrollbar_bg(frame, rect, top, total, visible, color, p, p.bg);
}

#[allow(clippy::too_many_arguments)]
fn draw_scrollbar_bg(
    frame: &mut Frame,
    rect: Rect,
    top: usize,
    total: usize,
    visible: usize,
    color: Color,
    p: &Palette,
    bg: Color,
) {
    if rect.width < 2 || rect.height < 3 || total == 0 || visible == 0 {
        return;
    }
    let inner_h = rect.height.saturating_sub(2) as usize;
    if inner_h == 0 {
        return;
    }
    let track_x = rect.x + rect.width - 1;
    let max_scroll = total.saturating_sub(visible);
    let thumb_len = if max_scroll == 0 { inner_h } else { ((inner_h * visible) / total).clamp(1, inner_h) };
    let thumb_top =
        top.saturating_mul(inner_h.saturating_sub(thumb_len)).checked_div(max_scroll).unwrap_or(0);
    let thumb_color = if max_scroll == 0 { p.border } else { color };
    for i in 0..inner_h {
        let y = rect.y + 1 + i as u16;
        let (ch, style) = if i >= thumb_top && i < thumb_top + thumb_len {
            ("█", Style::default().fg(thumb_color).bg(bg))
        } else {
            ("│", Style::default().fg(p.border).bg(bg))
        };
        frame.render_widget(Paragraph::new(Span::styled(ch, style)), Rect::new(track_x, y, 1, 1));
    }
}

fn build_transcript(
    messages: &[Message],
    width: usize,
    app: &App,
    p: &Palette,
    mode: TranscriptMode,
) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut first = true;
    for (idx, msg) in messages.iter().enumerate() {
        let visible = match mode {
            TranscriptMode::Combined => match msg.role {
                Role::User | Role::System => !msg.content.trim().is_empty(),
                Role::Assistant => msg.has_visible_content() || msg.pending,
            },
            TranscriptMode::ProcessOnly => match msg.role {
                Role::User | Role::System => !msg.content.trim().is_empty(),
                Role::Assistant => {
                    !msg.content.trim().is_empty()
                        || !msg.tool_calls.is_empty()
                        || msg.error.is_some()
                        || msg.pending
                }
            },
        };
        if !visible {
            continue;
        }
        if !first {
            out.push(Line::from(""));
        }
        first = false;
        match mode {
            TranscriptMode::ProcessOnly => match msg.role {
                Role::User => {
                    build_user_message(&mut out, msg, width, p, request_timing_for(messages, idx, app))
                }
                Role::Assistant => build_assistant_message(&mut out, msg, width, app, p, false),
                Role::System => build_system_message(&mut out, msg, width, p),
            },
            TranscriptMode::Combined => match msg.role {
                Role::User => {
                    build_user_message(&mut out, msg, width, p, request_timing_for(messages, idx, app))
                }
                Role::Assistant => build_assistant_message(&mut out, msg, width, app, p, true),
                Role::System => build_system_message(&mut out, msg, width, p),
            },
        }
    }
    out
}

#[derive(Debug, Clone)]
struct ToolView {
    name: String,
    summary: String,
    args: Option<String>,
    output: Option<String>,
    state: ToolUiState,
    elapsed_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolUiState {
    Running,
    WaitingApproval,
    Completed,
    Failed,
    Interrupted,
}

impl ToolUiState {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "执行中",
            Self::WaitingApproval => "等待审批",
            Self::Completed => "已完成",
            Self::Failed => "失败",
            Self::Interrupted => "未完成",
        }
    }

    fn progress(self) -> f32 {
        match self {
            Self::Running => 0.65,
            Self::WaitingApproval => 0.35,
            Self::Completed | Self::Failed => 1.0,
            Self::Interrupted => 0.65,
        }
    }
}

fn collect_tool_views(messages: &[Message], app: &App) -> Vec<ToolView> {
    let now = now_millis();
    let active = app.active_generating();
    let mut out = Vec::new();
    for msg in messages {
        for tc in &msg.tool_calls {
            let waiting = tc.status == Some(ToolCallStatus::Running)
                && app.approval_queue.iter().any(|a| match &a.call_id {
                    Some(cid) => tc.call_id.as_deref() == Some(cid.as_str()),
                    None => a.tool_name == tc.name,
                });
            let state = match tc.status {
                Some(ToolCallStatus::Completed) => {
                    if tc.is_error {
                        ToolUiState::Failed
                    } else {
                        ToolUiState::Completed
                    }
                }
                Some(ToolCallStatus::Failed) => ToolUiState::Failed,
                Some(ToolCallStatus::WaitingApproval) => ToolUiState::WaitingApproval,
                Some(ToolCallStatus::Running) => {
                    if waiting {
                        ToolUiState::WaitingApproval
                    } else if active {
                        ToolUiState::Running
                    } else {
                        ToolUiState::Interrupted
                    }
                }
                None => {
                    if tc.is_error {
                        ToolUiState::Failed
                    } else {
                        ToolUiState::Completed
                    }
                }
            };
            let started = tc.started_at;
            let finished = match state {
                ToolUiState::Completed | ToolUiState::Failed | ToolUiState::Interrupted => {
                    tc.finished_at.or(started)
                }
                ToolUiState::Running | ToolUiState::WaitingApproval => None,
            };
            let end = finished.or_else(|| {
                matches!(state, ToolUiState::Running | ToolUiState::WaitingApproval).then_some(now)
            });
            let elapsed_ms = match (started, end) {
                (Some(s), Some(e)) if e >= s => Some(e - s),
                _ => None,
            };
            out.push(ToolView {
                name: tc.name.clone(),
                summary: tc.summary.clone(),
                args: tc.args.clone(),
                output: tc.output.clone(),
                state,
                elapsed_ms,
            });
        }
    }
    out
}

fn format_elapsed_ms(ms: i64) -> String {
    if ms < 1000 {
        format!("{}ms", ms.max(0))
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

fn tools_title(views: &[ToolView]) -> String {
    let total = views.len();
    if total == 0 {
        return " 模型调用工具 ".to_string();
    }
    let running = views.iter().filter(|v| v.state == ToolUiState::Running).count();
    let waiting = views.iter().filter(|v| v.state == ToolUiState::WaitingApproval).count();
    let completed = views.iter().filter(|v| v.state == ToolUiState::Completed).count();
    let failed = views.iter().filter(|v| v.state == ToolUiState::Failed).count();
    let interrupted = views.iter().filter(|v| v.state == ToolUiState::Interrupted).count();
    let active = running + waiting;
    let mut s = format!(" 模型调用工具 · {total} 个");
    if active > 0 {
        if waiting > 0 {
            s.push_str(&format!(" · {active} 进行中（{waiting} 待审批）"));
        } else {
            s.push_str(&format!(" · {active} 进行中"));
        }
    } else if failed > 0 {
        s.push_str(&format!(" · {completed} 完成 / {failed} 失败"));
    } else if interrupted > 0 {
        s.push_str(&format!(" · {interrupted} 未完成"));
    } else {
        s.push_str(" · 全部完成");
    }
    s.push(' ');
    s
}

fn build_tool_lines(
    views: &[ToolView],
    width: usize,
    tick: u64,
    p: &Palette,
    selected: Option<usize>,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let bar_w = 5usize;
    let completed_elapsed: Vec<i64> = views
        .iter()
        .filter(|v| matches!(v.state, ToolUiState::Completed | ToolUiState::Failed))
        .filter_map(|v| v.elapsed_ms)
        .filter(|ms| *ms > 0)
        .collect();
    let avg_completed = if completed_elapsed.is_empty() {
        None
    } else {
        Some(completed_elapsed.iter().sum::<i64>() / completed_elapsed.len() as i64)
    };
    for (view_idx, v) in views.iter().enumerate() {
        let (icon, color) = match v.state {
            ToolUiState::Running => (spinner_frame(tick).to_string(), p.accent),
            ToolUiState::WaitingApproval => (spinner_frame(tick).to_string(), p.accent2),
            ToolUiState::Completed => ("✔".to_string(), p.green),
            ToolUiState::Failed => ("✖".to_string(), p.red),
            ToolUiState::Interrupted => ("⚠".to_string(), p.accent2),
        };
        let mut pct_f = v.state.progress();
        let mut eta_text = String::new();
        if v.state == ToolUiState::Running
            && let (Some(elapsed), Some(avg)) = (v.elapsed_ms, avg_completed)
            && avg > 0
        {
            if elapsed < avg {
                pct_f = (elapsed as f32 / avg as f32).clamp(0.05, 0.95);
                eta_text = format!(" · 预计 ~{}", format_elapsed_ms(avg - elapsed));
            } else {
                pct_f = 0.95;
                eta_text = " · 即将完成".to_string();
            }
        }
        let pct = (pct_f * 100.0).round() as u32;
        let filled = ((pct_f * bar_w as f32).round() as usize).min(bar_w);
        let elapsed = v.elapsed_ms.filter(|ms| !(v.state == ToolUiState::Interrupted && *ms == 0));
        let elapsed_text = elapsed.map(format_elapsed_ms).map(|s| format!(" {s}")).unwrap_or_default();
        let state_w = UnicodeWidthStr::width(v.state.label());
        let elapsed_w = UnicodeWidthStr::width(elapsed_text.as_str());
        let fixed = 3 + 1 + state_w + 1 + bar_w + 1 + 4 + elapsed_w + 1;
        let name_budget = width.saturating_sub(fixed).max(4);
        let name_shown = display_fit(&v.name, name_budget);
        let is_selected = selected == Some(view_idx);
        let mut spans = vec![
            Span::styled(
                if is_selected { "▶" } else { " " },
                Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(icon, Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled(" ", Style::default()),
            Span::styled(
                name_shown,
                Style::default().fg(if is_selected { p.accent } else { color }).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ", Style::default()),
            Span::styled(v.state.label(), Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled(" ", Style::default()),
            Span::styled("█".repeat(filled), Style::default().fg(color)),
            Span::styled("░".repeat(bar_w - filled), Style::default().fg(p.border)),
            Span::styled(format!(" {pct:>3}%"), Style::default().fg(p.muted)),
            Span::styled(elapsed_text, Style::default().fg(p.muted)),
        ];
        let used: usize = spans.iter().map(|s| UnicodeWidthStr::width(s.content.as_ref())).sum();
        if used < width {
            spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(p.bg)));
        }
        lines.push(Line::from(spans));

        let summary = v.summary.trim();
        let output = v.output.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let args = v.args.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let primary = args.filter(|a| !a.is_empty()).or_else(|| (!summary.is_empty()).then_some(summary));
        let detail = match v.state {
            ToolUiState::WaitingApproval => {
                format!("等待确认：{}", primary.or(output).unwrap_or("等待审批…"))
            }
            ToolUiState::Running => {
                format!("执行：{}", primary.or(output).unwrap_or("正在执行，等待工具返回…"))
            }
            ToolUiState::Interrupted => format!("未完成：{}", primary.unwrap_or("回合已结束")),
            ToolUiState::Completed => match (primary, output) {
                (Some(base), Some(out)) => format!("{base} → {out}"),
                (None, Some(out)) => format!("结果：{out}"),
                (Some(base), None) => format!("参数：{base}"),
                (None, None) => "已完成（无输出）".to_string(),
            },
            ToolUiState::Failed => match output {
                Some(out) => match primary {
                    Some(base) => format!("{base} → {out}"),
                    None => format!("错误：{out}"),
                },
                None => format!("失败：{}", primary.unwrap_or("工具调用失败")),
            },
        };
        let detail = if eta_text.is_empty() { detail } else { format!("{detail}{eta_text}") };
        let detail = display_fit(&detail, width.saturating_sub(5).max(8));
        let detail_color = if v.state == ToolUiState::Failed { p.red } else { p.muted };
        lines.push(Line::from(vec![
            Span::styled(
                "   ↳ ",
                Style::default().fg(if v.state == ToolUiState::Failed { p.red } else { p.border }),
            ),
            Span::styled(detail, Style::default().fg(detail_color)),
        ]));
    }
    lines
}

fn draw_tools_pane(frame: &mut Frame, rect: Rect, views: &[ToolView], app: &mut App, p: &Palette) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let active = views.iter().any(|v| matches!(v.state, ToolUiState::Running | ToolUiState::WaitingApproval));
    let focused = app.pane_focus == PaneFocus::Tools;
    let border = if active || focused { p.accent2 } else { p.border };
    let base_title = tools_title(views);
    let title = if focused { format!("▶{base_title}") } else { base_title };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.bg).fg(p.text))
        .title(Span::styled(title, Style::default().fg(border).bg(p.bg).add_modifier(Modifier::BOLD)));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let selected =
        if focused && !views.is_empty() { Some(app.tool_selected.min(views.len() - 1)) } else { None };
    let lines = if views.is_empty() {
        let text = if app.active_generating() {
            "当前模型未调用工具（调用后会在此显示名称、执行过程与进度）"
        } else {
            "暂无工具调用"
        };
        vec![Line::from(Span::styled(
            display_fit(text, width.saturating_sub(1)),
            Style::default().fg(p.muted).add_modifier(Modifier::ITALIC),
        ))]
    } else {
        build_tool_lines(views, width, app.tick, p, selected)
    };
    let h = inner.height as usize;
    let total = lines.len();
    let max_scroll = total.saturating_sub(h);
    if app.tool_scroll_to_selection {
        if let Some(sel) = selected {
            let line_idx = sel.saturating_mul(2).min(total.saturating_sub(1));
            let top_sel = line_idx.min(max_scroll);
            app.tool_scroll = max_scroll.saturating_sub(top_sel);
        }
        app.tool_scroll_to_selection = false;
    }
    if app.tool_scroll > max_scroll {
        app.tool_scroll = max_scroll;
    }
    app.tool_scroll_max = max_scroll;
    let top = max_scroll.saturating_sub(app.tool_scroll);
    let window: Vec<Line<'static>> = lines.into_iter().skip(top).take(h).collect();
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.bg)), inner);
    if !views.is_empty() {
        draw_scrollbar(frame, rect, top, total, h, border, p);
    }
}

#[derive(Clone)]
struct ThinkingCard<'a> {
    msg: &'a Message,
    demand: String,
    demand_time: i64,
    timing: Option<RequestTiming>,
    step: usize,
    total: usize,
    active: bool,
    expanded: bool,
    highlighted: bool,
    selected: bool,
}

fn finish_thinking_line(mut spans: Vec<Span<'static>>, width: usize, bg: Color) -> Line<'static> {
    let used: usize = spans.iter().map(|s| UnicodeWidthStr::width(s.content.as_ref())).sum();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(bg)));
    }
    Line::from(spans)
}

/// 构建右侧思考过程：每个思考项一张卡片；完成后折叠只显示对应需求，高亮项展开显示思考内容。
fn build_thinking_transcript(
    messages: &[Message],
    width: usize,
    app: &App,
    p: &Palette,
) -> (Vec<Line<'static>>, Option<usize>, Option<usize>) {
    let mut last_user: Option<&Message> = None;
    let mut last_user_index: Option<usize> = None;
    let mut raw: Vec<(&Message, Option<&Message>, Option<usize>)> = Vec::new();
    for (msg_index, msg) in messages.iter().enumerate() {
        match msg.role {
            Role::User => {
                if !msg.content.trim().is_empty() {
                    last_user = Some(msg);
                    last_user_index = Some(msg_index);
                }
            }
            Role::Assistant => {
                let has_reasoning = msg.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty());
                if has_reasoning || msg.pending {
                    raw.push((msg, last_user, last_user_index));
                }
            }
            Role::System => {}
        }
    }
    if raw.is_empty() {
        return (Vec::new(), None, None);
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (msg, user, _) in &raw {
        let key = user.map(|u| u.id.clone()).unwrap_or_else(|| format!("__msg_{}", msg.id));
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut cards: Vec<ThinkingCard<'_>> = Vec::new();
    for (msg, user, user_index) in raw {
        let key = user.map(|u| u.id.clone()).unwrap_or_else(|| format!("__msg_{}", msg.id));
        let total = *counts.get(&key).unwrap_or(&1);
        let step = {
            let e = seen.entry(key).or_insert(0);
            *e += 1;
            *e
        };
        let demand = user
            .map(|u| u.content.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "（未关联到需求）".to_string());
        let timing = user_index.and_then(|ui| {
            request_timing(messages, ui, app.active_request_submitted_at, app.any_generating(), now_millis())
        });
        let demand_time = timing
            .map(|t| t.submitted_at)
            .or_else(|| user.map(|u| u.created_at))
            .filter(|t| *t > 0)
            .unwrap_or(msg.created_at);
        let active = msg.pending;
        let expanded = active || app.expanded_thinking.contains(&msg.id);
        let highlighted = app.highlight_thinking.as_deref() == Some(msg.id.as_str());
        cards.push(ThinkingCard {
            msg,
            demand,
            demand_time,
            timing,
            step,
            total,
            active,
            expanded,
            highlighted,
            selected: false,
        });
    }
    let selected_idx = (app.pane_focus == PaneFocus::Thinking && !cards.is_empty())
        .then(|| app.thinking_selected.min(cards.len() - 1));
    for (idx, card) in cards.iter_mut().enumerate() {
        card.selected = selected_idx == Some(idx);
    }

    let mut out: Vec<Line<'static>> = Vec::new();
    let mut highlight_start: Option<usize> = None;
    let mut selected_start: Option<usize> = None;
    for card in &cards {
        if !out.is_empty() {
            out.push(Line::from(""));
        }
        let card_start = out.len();
        if card.highlighted && highlight_start.is_none() {
            highlight_start = Some(card_start);
        }
        if card.selected && selected_start.is_none() {
            selected_start = Some(card_start);
        }
        let card_bg = if card.highlighted || card.selected { p.panel_alt } else { p.bg };
        let head_color = if card.highlighted || card.selected || card.active { p.accent } else { p.purple };
        let head_style = Style::default().fg(head_color).bg(card_bg).add_modifier(Modifier::BOLD);
        let (status_text, status_color) = if card.active {
            (format!("  {} 思考中", spinner_frame(app.tick)), p.accent)
        } else if card.expanded {
            (
                if card.highlighted {
                    "  ★ 高亮·展开".to_string()
                } else {
                    "  ▾ 已展开".to_string()
                },
                p.accent2,
            )
        } else if card.highlighted {
            ("  ★ 高亮·折叠".to_string(), p.accent2)
        } else {
            ("  ▸ 已折叠".to_string(), p.muted)
        };
        let marker = if card.selected {
            "❯ "
        } else if card.highlighted {
            "▶ "
        } else {
            "◆ "
        };
        let mut head: Vec<Span<'static>> = vec![
            Span::styled(marker, head_style),
            Span::styled(
                if card.total > 1 {
                    format!("需求·{}/{}", card.step, card.total)
                } else {
                    "需求".to_string()
                },
                head_style,
            ),
            Span::styled(
                status_text,
                Style::default().fg(status_color).bg(card_bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", format_clock_secs(card.demand_time)),
                Style::default().fg(p.muted).bg(card_bg),
            ),
        ];
        if let Some(timing) = card.timing
            && let Some(ms) = timing.elapsed_ms
        {
            head.push(Span::styled(
                format!("  · 总耗时 {}{}", format_duration_ms(ms), if timing.running { "…" } else { "" }),
                Style::default()
                    .fg(if timing.running { p.accent } else { p.green })
                    .bg(card_bg)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if let Some(model) = &card.msg.model
            && !model.trim().is_empty()
        {
            head.push(Span::styled(
                format!("  {}", display_fit(model, width.saturating_sub(36).max(12))),
                Style::default().fg(p.muted).bg(card_bg),
            ));
        }
        if card.selected {
            head.push(Span::styled(
                "  ◀ 选中".to_string(),
                Style::default().fg(p.accent).bg(card_bg).add_modifier(Modifier::BOLD),
            ));
        }
        out.push(finish_thinking_line(head, width, card_bg));

        let demand_w = width.saturating_sub(4).max(8);
        for (i, part) in wrap_line(&card.demand, demand_w).into_iter().enumerate() {
            let prefix = if i == 0 { "  ▸ " } else { "    " };
            let mut spans = vec![
                Span::styled(
                    prefix,
                    Style::default()
                        .fg(if card.highlighted { p.accent } else { p.purple })
                        .bg(card_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(part, Style::default().fg(p.text).bg(card_bg).add_modifier(Modifier::BOLD)),
            ];
            let used: usize = spans.iter().map(|s| UnicodeWidthStr::width(s.content.as_ref())).sum();
            if used < width {
                spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(card_bg)));
            }
            out.push(Line::from(spans));
        }

        if card.expanded {
            let reasoning = card.msg.reasoning.as_deref().unwrap_or("").trim();
            if reasoning.is_empty() {
                if card.active {
                    let mut spans = vec![
                        Span::styled("  ", Style::default().bg(card_bg)),
                        Span::styled(
                            format!("{} 正在思考…", spinner_frame(app.tick)),
                            Style::default().fg(p.muted).bg(card_bg).add_modifier(Modifier::ITALIC),
                        ),
                    ];
                    let used: usize = spans.iter().map(|s| UnicodeWidthStr::width(s.content.as_ref())).sum();
                    if used < width {
                        spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(card_bg)));
                    }
                    out.push(Line::from(spans));
                }
            } else {
                let content_w = width.saturating_sub(4).max(8);
                for raw_line in reasoning.split('\n') {
                    if raw_line.trim().is_empty() {
                        continue;
                    }
                    for part in wrap_line(raw_line, content_w) {
                        let mut spans = vec![
                            Span::styled("  │ ", Style::default().fg(p.purple).bg(card_bg)),
                            Span::styled(
                                part,
                                Style::default().fg(p.text).bg(card_bg).add_modifier(Modifier::ITALIC),
                            ),
                        ];
                        let used: usize =
                            spans.iter().map(|s| UnicodeWidthStr::width(s.content.as_ref())).sum();
                        if used < width {
                            spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(card_bg)));
                        }
                        out.push(Line::from(spans));
                    }
                }
            }
        }
    }
    (out, highlight_start, selected_start)
}

fn request_timing_for(messages: &[Message], idx: usize, app: &App) -> Option<RequestTiming> {
    request_timing(messages, idx, app.active_request_submitted_at, app.any_generating(), now_millis())
}

fn build_user_message(
    out: &mut Vec<Line<'static>>,
    msg: &Message,
    width: usize,
    p: &Palette,
    timing: Option<RequestTiming>,
) {
    let badge = Span::styled(" 你 ", Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD));
    let mut head = vec![badge];
    if let Some(timing) = timing {
        head.push(Span::styled(
            format!("  提交于 {}", format_timestamp_secs(timing.submitted_at)),
            Style::default().fg(p.muted),
        ));
        if let Some(ms) = timing.elapsed_ms {
            let color = if timing.running { p.accent } else { p.green };
            head.push(Span::styled(
                format!(
                    "  ·  总耗时 {}{}",
                    format_duration_ms(ms),
                    if timing.running { "（进行中）" } else { "" }
                ),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        } else {
            head.push(Span::styled("  ·  总耗时 —", Style::default().fg(p.muted)));
        }
    } else {
        head.push(Span::styled(
            format!("  {}", format_timestamp_secs(msg.created_at)),
            Style::default().fg(p.muted),
        ));
    }
    if msg.pending {
        head.push(Span::styled("  · 发送中", Style::default().fg(p.accent)));
    }
    out.push(Line::from(head));
    let base = Style::default().fg(p.text).bg(p.bg);
    let prefix_style = Style::default().fg(p.accent).bg(p.bg).add_modifier(Modifier::BOLD);
    let prefix = "▌ ";
    if !msg.content.is_empty() {
        push_markdown(out, &msg.content, width, prefix, prefix_style, base, p);
    }
    for att in &msg.attachments {
        for part in wrap_line(&format!("📎 {}", att.summary()), width.saturating_sub(2)) {
            out.push(Line::from(Span::styled(format!("  {part}"), Style::default().fg(p.accent2).bg(p.bg))));
        }
    }
}

fn build_assistant_message(
    out: &mut Vec<Line<'static>>,
    msg: &Message,
    width: usize,
    app: &App,
    p: &Palette,
    include_reasoning: bool,
) {
    let badge = Span::styled(" ✦ RMAT ", Style::default().fg(p.bg).bg(p.purple).add_modifier(Modifier::BOLD));
    let mut head: Vec<Span<'static>> = vec![badge];
    if let Some(model) = &msg.model
        && !model.trim().is_empty()
    {
        head.push(Span::styled(
            format!("  {}", display_fit(model, width.saturating_sub(40).max(12))),
            Style::default().fg(p.muted),
        ));
    }
    if msg.pending {
        head.push(Span::styled(
            format!("  {} 生成中…", spinner_frame(app.tick)),
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(stats) = &msg.stats
        && let Some(text) = format_stats(stats)
    {
        head.push(Span::styled(format!("  {text}"), Style::default().fg(p.muted)));
    }
    out.push(Line::from(head));
    if msg.pending
        && let Some(info) = app.message_progress(&msg.id)
    {
        out.push(Line::from(vec![
            Span::styled(
                format!("  [{}] ", info.bar(8)),
                Style::default().fg(p.accent).bg(p.bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(info.summary(), Style::default().fg(p.muted).bg(p.bg)),
        ]));
    }

    // 思考过程：仅在单栏合并模式下与结果放在一起；左右分栏时显示在右侧窗格。
    if include_reasoning {
        if app.show_reasoning {
            if let Some(reasoning) = &msg.reasoning
                && !reasoning.trim().is_empty()
            {
                // 思考完成后自动折叠：仅正在生成的思考或手动/历史定位展开的思考项显示内容。
                let expanded = msg.pending || app.expanded_thinking.contains(&msg.id);
                if expanded {
                    out.push(Line::from(Span::styled(
                        "  ⋯ 思考过程",
                        Style::default().fg(p.muted).add_modifier(Modifier::ITALIC),
                    )));
                    let style = Style::default().fg(p.muted).bg(p.bg).add_modifier(Modifier::ITALIC);
                    let prefix_style = Style::default().fg(p.border).bg(p.bg);
                    let content_w = width.saturating_sub(2).max(8);
                    for raw in reasoning.split('\n') {
                        for part in wrap_line(raw, content_w) {
                            out.push(Line::from(vec![
                                Span::styled("│ ", prefix_style),
                                Span::styled(part, style),
                            ]));
                        }
                    }
                }
            }
        } else if msg.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty()) {
            out.push(Line::from(Span::styled(
                "  ⋯ 思考过程已隐藏（Ctrl+O 显示）",
                Style::default().fg(p.muted),
            )));
        }
    }

    // 工具调用
    for tool in &msg.tool_calls {
        let icon_color = if tool.is_error { p.red } else { p.accent2 };
        let mut spans = vec![
            Span::styled("  ⚙ ", Style::default().fg(icon_color).add_modifier(Modifier::BOLD)),
            Span::styled(tool.name.clone(), Style::default().fg(icon_color).add_modifier(Modifier::BOLD)),
        ];
        if !tool.summary.is_empty() {
            let remaining = width.saturating_sub(5 + UnicodeWidthStr::width(tool.name.as_str()));
            spans.push(Span::styled(
                format!("  {}", display_fit(&tool.summary, remaining.max(8))),
                Style::default().fg(p.muted),
            ));
        }
        out.push(Line::from(spans));
    }

    // 正文
    let base = Style::default().fg(p.text).bg(p.bg);
    let prefix_style = Style::default().fg(p.purple).bg(p.bg).add_modifier(Modifier::BOLD);
    if !msg.content.is_empty() {
        push_markdown(out, &msg.content, width, "  ", prefix_style, base, p);
    } else if msg.pending
        && msg.tool_calls.is_empty()
        && (!include_reasoning || msg.reasoning.as_deref().unwrap_or("").trim().is_empty())
    {
        let label = if include_reasoning { "正在思考…" } else { "正在执行…" };
        out.push(Line::from(Span::styled(
            format!("  {} {label}", spinner_frame(app.tick)),
            Style::default().fg(p.muted).add_modifier(Modifier::ITALIC),
        )));
    }

    if let Some(err) = &msg.error {
        let color = if err.contains("取消") { p.accent2 } else { p.red };
        let text_w = width.saturating_sub(4).max(8);
        for (i, part) in wrap_line(err, text_w).into_iter().enumerate() {
            let prefix = if i == 0 { "  ⚠ " } else { "    " };
            out.push(Line::from(vec![
                Span::styled(prefix, Style::default().fg(color).add_modifier(Modifier::BOLD)),
                Span::styled(part, Style::default().fg(color)),
            ]));
        }
    }
}

fn format_stats(stats: &MessageStats) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(t) = stats.total_tokens {
        parts.push(format!("{} tok", human_tokens(t)));
    } else if let Some(t) = stats.completion_tokens {
        parts.push(format!("{} tok", human_tokens(t)));
    }
    if let (Some(cache), Some(prompt)) = (stats.cache_read_tokens, stats.prompt_tokens)
        && cache > 0
        && prompt > 0
    {
        parts.push(format!("缓存 {:.0}%", cache as f64 / prompt as f64 * 100.0));
    }
    if let Some(tps) = stats.tok_per_sec {
        parts.push(format!("{tps:.1} tok/s"));
    }
    if let Some(ms) = stats.elapsed_ms
        && ms >= 100
    {
        parts.push(format!("{:.1}s", ms as f64 / 1000.0));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn build_system_message(out: &mut Vec<Line<'static>>, msg: &Message, width: usize, p: &Palette) {
    let base = Style::default().fg(p.muted).bg(p.bg);
    let prefix_style = Style::default().fg(p.accent2).bg(p.bg).add_modifier(Modifier::BOLD);
    let content_w = width.saturating_sub(2).max(8);
    let mut first = true;
    for raw in msg.content.split('\n') {
        if raw.trim().is_empty() {
            out.push(Line::from(""));
            continue;
        }
        for part in wrap_line(raw, content_w) {
            let prefix = if first { "ⓘ " } else { "  " };
            out.push(Line::from(vec![Span::styled(prefix, prefix_style), Span::styled(part, base)]));
            first = false;
        }
    }
}

/// 轻量 Markdown 渲染：标题、列表、引用、代码块、行内 **粗体** 与 `代码`。
fn push_markdown(
    out: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    prefix: &'static str,
    prefix_style: Style,
    base_style: Style,
    p: &Palette,
) {
    let prefix_w = UnicodeWidthStr::width(prefix);
    let content_w = width.saturating_sub(prefix_w).max(8);
    let mut in_code = false;
    for raw in text.split('\n') {
        let line_trim = raw.trim_start();
        if line_trim.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            let code_base = Style::default().fg(p.code).bg(p.code_bg);
            if raw.trim().is_empty() {
                out.push(Line::from(vec![
                    Span::styled(prefix.to_string(), Style::default().bg(p.code_bg)),
                    Span::styled("│ ".to_string(), Style::default().fg(p.muted).bg(p.code_bg)),
                    Span::styled(" ".to_string(), code_base),
                ]));
                continue;
            }
            let code_lines = wrap_line(raw, content_w.saturating_sub(2));
            for cl in code_lines {
                out.push(Line::from(vec![
                    Span::styled(prefix.to_string(), Style::default().bg(p.code_bg)),
                    Span::styled("│ ".to_string(), Style::default().fg(p.muted).bg(p.code_bg)),
                    Span::styled(cl, code_base),
                ]));
            }
            continue;
        }
        if raw.trim().is_empty() {
            out.push(Line::from(Span::styled(prefix.to_string(), prefix_style)));
            continue;
        }
        let indent = raw.len() - line_trim.len();
        let indent_spaces = " ".repeat(indent.min(6));
        let (line_prefix_owned, processed, line_style): (String, String, Style) = if let Some(rest) =
            strip_heading(line_trim)
        {
            (prefix.to_string(), rest.to_string(), base_style.fg(p.accent2).add_modifier(Modifier::BOLD))
        } else if let Some(rest) = line_trim.strip_prefix("> ") {
            (format!("{prefix}┃ "), rest.to_string(), base_style.fg(p.muted).add_modifier(Modifier::ITALIC))
        } else if line_trim == "---" || line_trim == "***" {
            (prefix.to_string(), "─".repeat(content_w.min(24)), base_style.fg(p.border))
        } else if let Some(rest) = line_trim
            .strip_prefix("- ")
            .or_else(|| line_trim.strip_prefix("* "))
            .or_else(|| line_trim.strip_prefix("+ "))
        {
            (prefix.to_string(), format!("{indent_spaces}• {rest}"), base_style)
        } else {
            (prefix.to_string(), format!("{indent_spaces}{line_trim}"), base_style)
        };
        let lp_w = UnicodeWidthStr::width(line_prefix_owned.as_str());
        let wrap_w = width.saturating_sub(lp_w).max(8);
        let quoted = line_prefix_owned.contains('┃');
        let lp_style = if quoted { Style::default().fg(p.border).bg(p.bg) } else { prefix_style };
        for (i, part) in wrap_line(&processed, wrap_w).into_iter().enumerate() {
            let lp = if quoted && i > 0 { format!("{}  ", prefix) } else { line_prefix_owned.clone() };
            let lp_style_use = if quoted && i > 0 { prefix_style } else { lp_style };
            let mut spans = vec![Span::styled(lp, lp_style_use)];
            if processed.starts_with('─') && processed.chars().all(|c| c == '─') {
                spans.push(Span::styled(part, line_style));
            } else {
                spans.extend(parse_inline(&part, line_style, p));
            }
            out.push(Line::from(spans));
        }
    }
}

fn strip_heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if let Some(stripped) = rest.strip_prefix(' ') {
            return Some(stripped.trim());
        }
    }
    None
}

pub(super) fn parse_inline(text: &str, base: Style, p: &Palette) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    let flush = |plain: &mut String, spans: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            spans.push(Span::styled(std::mem::take(plain), base));
        }
    };
    while !rest.is_empty() {
        let bold_pos = rest.find("**");
        let code_pos = rest.find('`');
        let next = match (bold_pos, code_pos) {
            (None, None) => None,
            (Some(b), None) => Some((b, 0)),
            (None, Some(c)) => Some((c, 1)),
            (Some(b), Some(c)) => Some(if b <= c { (b, 0) } else { (c, 1) }),
        };
        let Some((pos, kind)) = next else {
            plain.push_str(rest);
            break;
        };
        if pos > 0 {
            plain.push_str(&rest[..pos]);
            rest = &rest[pos..];
        }
        if kind == 0 {
            if let Some(end) = rest[2..].find("**")
                && end > 0
            {
                flush(&mut plain, &mut spans);
                let bold_text = &rest[2..2 + end];
                spans.push(Span::styled(bold_text.to_string(), base.add_modifier(Modifier::BOLD)));
                rest = &rest[2 + end + 2..];
                continue;
            }
            plain.push_str("**");
            rest = &rest[2..];
        } else if let Some(end) = rest[1..].find('`') {
            flush(&mut plain, &mut spans);
            let code_text = &rest[1..1 + end];
            spans.push(Span::styled(code_text.to_string(), base.fg(p.code).bg(p.code_bg)));
            rest = &rest[1 + end + 1..];
        } else {
            plain.push('`');
            rest = &rest[1..];
        }
    }
    flush(&mut plain, &mut spans);
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

// ───────────────────────────── 欢迎页 ─────────────────────────────

fn draw_welcome(frame: &mut Frame, area: Rect, app: &App, p: &Palette) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(p.border))
        .style(Style::default().bg(p.panel).fg(p.text));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 10 || inner.height < 3 {
        return;
    }
    let width = inner.width.saturating_sub(4) as usize;
    let x = inner.x + 2;
    let mut lines: Vec<Line<'static>> = Vec::new();

    let title_style = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
    lines.push(Line::from(vec![
        Span::styled("◆ RMAT", title_style),
        Span::styled("  ·  RUST-MY-AI-TUI", Style::default().fg(p.accent2).add_modifier(Modifier::BOLD)),
        Span::styled("   本地优先的终端 AI 工作台", Style::default().fg(p.muted)),
    ]));
    lines.push(Line::from(""));

    // 本地 Strata 卡片
    let strata_dot =
        if app.strata_status.reachable { dot("运行中", p.green) } else { dot("未运行", p.accent2) };
    let mut l1 = vec![
        Span::styled(" 本地 Strata ", Style::default().fg(p.panel).bg(p.accent).add_modifier(Modifier::BOLD)),
        Span::raw(" "),
        strata_dot,
    ];
    l1.push(Span::styled(format!("   {}", app.strata.effective_base_url), Style::default().fg(p.muted)));
    lines.push(Line::from(l1));
    let model_line = format!(
        "   模型 {}  ·  profile {}  ·  {}",
        app.effective_local_model(),
        app.strata.profile.clone().unwrap_or_else(|| "未发现".to_string()),
        if app.strata.cli_installed { "strata CLI 已就绪" } else { "strata CLI 未找到" }
    );
    lines.push(Line::from(Span::styled(
        format!("   {}", display_fit(&model_line, width.saturating_sub(4))),
        Style::default().fg(p.text),
    )));
    let strata_hint = if app.strata_status.reachable {
        "   本地模型已就绪：直接在下方输入消息即可开始完全本地的对话。".to_string()
    } else {
        "   按 F2 服务设置 → 本地服务选择 Strata 并启动运行时；首次加载模型可能需要一两分钟。".to_string()
    };
    lines.push(Line::from(Span::styled(display_fit(&strata_hint, width), Style::default().fg(p.muted))));
    lines.push(Line::from(""));

    // 在线 DSH 卡片
    let dsh_status_span = match &app.dsh_status {
        DshConnStatus::Connected => dot("已连接", p.green),
        DshConnStatus::Connecting => Span::styled("◌ 连接中…", Style::default().fg(p.accent)),
        DshConnStatus::Disconnected => Span::styled("○ 未登录", Style::default().fg(p.muted)),
        DshConnStatus::Error(_) => dot("连接失败", p.red),
    };
    lines.push(Line::from(vec![
        Span::styled(" 在线 DSH ", Style::default().fg(p.panel).bg(p.purple).add_modifier(Modifier::BOLD)),
        Span::raw(" "),
        dsh_status_span,
    ]));
    if let Some(acct) = &app.dsh_account {
        let auth = if acct.username.is_empty() {
            "无 Basic Auth".to_string()
        } else {
            format!("Basic Auth 用户 {}", acct.username)
        };
        lines.push(Line::from(Span::styled(
            format!(
                "   {}  ·  {}  ·  {auth}",
                acct.display_url(),
                app.dsh_selected_model
                    .as_ref()
                    .map(|m| m.display())
                    .unwrap_or_else(|| "默认模型".to_string())
            ),
            Style::default().fg(p.text),
        )));
        if let DshConnStatus::Error(e) = &app.dsh_status {
            for part in wrap_line(&format!("   连接失败：{e}"), width) {
                lines.push(Line::from(Span::styled(part, Style::default().fg(p.red))));
            }
            lines.push(Line::from(Span::styled(
                "   在 F2 服务设置 → 在线服务中选择在线 DSH 后连接/登录/网页登录 DeepSeek 账号。",
                Style::default().fg(p.muted),
            )));
        } else if matches!(app.dsh_status, DshConnStatus::Connected) {
            lines.push(Line::from(Span::styled(
                format!(
                    "   远端会话 {} 个：按 F2 服务设置 → 模型 → 历史会话选择或恢复（仅当前激活模型与当前项目），输入消息将创建/续写 DSH 会话。",
                    app.dsh_sessions.len()
                ),
                Style::default().fg(p.muted),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "   正在握手 /connect 并读取会话与模型目录…",
                Style::default().fg(p.muted),
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "   连接在线 DSH Web：输入 /login，或在 F2 服务设置 → 在线服务 → 在线 DSH 中连接/登录，填写服务器地址、用户名/密码（HTTP Basic Auth）与 API 令牌。",
            Style::default().fg(p.text),
        )));
    }
    lines.push(Line::from(""));

    // 自定义模型提供方 / 当前提供方
    if let BackendKind::Provider(id) = &app.backend {
        let name = app.backend_display_name();
        let detail = match app.find_provider(id) {
            Some(provider) => format!(
                "{} · {} · 当前模型 {}",
                provider.config.kind.label(),
                provider.status_line(),
                app.active_model_label()
            ),
            None => "提供方未找到".to_string(),
        };
        lines.push(Line::from(vec![
            Span::styled(
                " 模型提供方 ",
                Style::default().fg(p.panel).bg(p.accent2).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {name}"), Style::default().fg(p.text).add_modifier(Modifier::BOLD)),
        ]));
        lines.push(Line::from(Span::styled(
            format!("   {}", display_fit(&detail, width.saturating_sub(4))),
            Style::default().fg(p.muted),
        )));
    } else if !app.providers.is_empty() {
        let names: Vec<String> =
            app.providers.iter().map(|p| format!("{}（{}）", p.name(), p.config.kind.label())).collect();
        let text = format!(
            "   {} 个自定义模型提供方：{}；按 F2 服务设置切换",
            app.providers.len(),
            names.join("、")
        );
        lines.push(Line::from(Span::styled(
            display_fit(&format!(" 模型提供方 {text}"), width.saturating_sub(4)),
            Style::default().fg(p.accent2),
        )));
    }

    // 硬件与模型参数
    let hw_text = if app.hardware_ready {
        app.hardware.summary()
    } else {
        "正在检测本机硬件（GPU / 内存 / CPU）…".to_string()
    };
    lines.push(Line::from(vec![
        Span::styled(" 硬件与参数 ", Style::default().fg(p.panel).bg(p.green).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!("  {}", if app.config.params.auto { "自动调参" } else { "手动参数" }),
            Style::default().fg(p.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  · F2 服务设置 → 模型设置（按模型独立）", Style::default().fg(p.muted)),
    ]));
    lines.push(Line::from(Span::styled(
        format!("   {}", display_fit(&hw_text, width.saturating_sub(4))),
        Style::default().fg(p.muted),
    )));
    lines.push(Line::from(Span::styled(
        format!("   {}", display_fit(&app.config.params.summary(), width.saturating_sub(4))),
        Style::default().fg(p.text),
    )));
    lines.push(Line::from(vec![
        Span::styled(" 权限控制 ", Style::default().fg(p.panel).bg(p.purple).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!(
                "  {}  · F2 服务设置 → 模型权限（按模型独立，支持全部检测到的模型）",
                crate::permissions::summary(app.current_permissions())
            ),
            Style::default().fg(p.muted),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        "   在线 DSH 工具审批会弹出确认菜单（确认 / 拒绝 / 补充要求后重试）；模型权限在 F2 服务设置 → 模型 → 权限按模型设置（全部本地/在线模型，实时生效）。",
        Style::default().fg(p.muted),
    )));
    lines.push(Line::from(""));

    lines.push(Line::from(vec![
        Span::styled(" 快速开始 ", Style::default().fg(p.panel).bg(p.accent2).add_modifier(Modifier::BOLD)),
        Span::styled(
            "  Enter 发送 / 生成中自动排队 · Ctrl+N 新会话 · Shift+Enter / Ctrl+J 换行 · Alt+Enter 全屏/复原 · 输入 / 打开命令菜单",
            Style::default().fg(p.text),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        "   F2 服务设置（本地/在线服务 → 服务配置 → 模型设置/参数/权限/用量）· F3 模型会话（当前模型全部项目会话，可切换）· F4–F11 空 · F12 系统设置 · ? 全部快捷键",
        Style::default().fg(p.muted),
    )));
    lines.push(Line::from(Span::styled(
        "   左右分栏：左侧执行过程与结果，右侧思考过程；PgUp/PgDn 滚动左侧，Ctrl+PgUp/PgDn 滚动右侧。",
        Style::default().fg(p.muted),
    )));
    lines.push(Line::from(Span::styled(
        "   排队：输入框上方固定显示带编号的排队需求；/queue 或 Alt+` 快捷面板管理（↑↓ 选择、K/J 排序），Alt+E 编辑，Alt+D 删除；F12 可绑定队列快捷键。",
        Style::default().fg(p.muted),
    )));
    lines.push(Line::from(Span::styled(
        "   会话：/rename [新名称] 重命名；/save [路径] 导出聊天记录（.md/.json/.txt，可指定保存路径）。",
        Style::default().fg(p.muted),
    )));
    lines.push(Line::from(Span::styled(
        "   隐私：本地 Strata / 本地模型推理只在本机进行；在线 DSH 与在线模型仅在你主动选择后才会连接。",
        Style::default().fg(p.muted),
    )));

    // 按宽度重新折行（放不下的行退化为单色折行）并裁剪高度
    let mut final_lines: Vec<Line<'static>> = Vec::new();
    for line in lines {
        let raw_width: usize = line.spans.iter().map(span_width).sum();
        if raw_width <= width {
            final_lines.push(line);
        } else {
            let raw: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            let base_style = line.spans.first().map(|s| s.style).unwrap_or_default();
            for part in wrap_line(&raw, width) {
                final_lines.push(Line::from(Span::styled(part, base_style)));
            }
        }
    }
    let max_rows = inner.height as usize;
    if final_lines.len() > max_rows {
        final_lines.truncate(max_rows);
    }
    frame.render_widget(
        Paragraph::new(Text::from(final_lines)).style(Style::default().bg(p.panel)),
        Rect::new(x, inner.y, inner.width.saturating_sub(4), inner.height),
    );
}

// ───────────────────────────── 输入框 ─────────────────────────────

pub(super) struct InputLayout {
    pub lines: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub cursor_visible: bool,
    pub visible_rows: usize,
    pub total_rows: usize,
    pub top: usize,
    pub max_scroll: usize,
}

pub(super) fn layout_input(
    text: &str,
    cursor: usize,
    width: usize,
    max_rows: usize,
    manual_top: Option<usize>,
) -> InputLayout {
    let width = width.max(1);
    let max_rows = max_rows.max(1);
    let chars: Vec<char> = text.chars().collect();
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut cursor_pos: Option<(usize, usize)> = None;
    for (idx, &ch) in chars.iter().enumerate() {
        if idx == cursor {
            cursor_pos = Some((lines.len(), cur_w));
        }
        if ch == '\n' {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
            continue;
        }
        let cw = ch.width().unwrap_or(0);
        if cur_w + cw > width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push(ch);
        cur_w += cw;
    }
    if cursor_pos.is_none() {
        cursor_pos = Some((lines.len(), cur_w));
    }
    lines.push(cur);
    let total_rows = lines.len().max(1);
    let (crow, ccol) = cursor_pos.unwrap_or((0, 0));
    let visible_rows = total_rows.min(max_rows);
    let max_scroll = total_rows.saturating_sub(visible_rows);
    let auto_top = (crow + 1).saturating_sub(visible_rows).min(max_scroll);
    let top = manual_top.unwrap_or(auto_top).min(max_scroll);
    let cursor_visible = crow >= top && crow < top + visible_rows;
    let window_lines: Vec<String> = lines.into_iter().skip(top).take(visible_rows).collect();
    InputLayout {
        lines: window_lines,
        cursor_row: crow.saturating_sub(top),
        cursor_col: ccol,
        cursor_visible,
        visible_rows,
        total_rows,
        top,
        max_scroll,
    }
}

fn draw_input(frame: &mut Frame, area: Rect, app: &mut App, p: &Palette, layout: &InputLayout) {
    let focused = app.pane_focus == PaneFocus::Input;
    let base_border = if app.active_generating() { p.border } else { p.accent };
    let border = if focused { base_border } else { p.border };
    let title = if app.editor.is_empty() {
        if app.active_generating() {
            " 输入 · 生成中提交将自动排队 ".to_string()
        } else if !app.queue.is_empty() {
            " 输入 · Enter 追加到队列 ".to_string()
        } else {
            " 输入 ".to_string()
        }
    } else if app.active_generating() || !app.queue.is_empty() {
        format!(" 输入 · {} 字 · Enter 加入排队 ", app.editor.char_count())
    } else {
        format!(" 输入 · {} 字 ", app.editor.char_count())
    };
    let title = if app.agent_mode {
        let suffix = if app.agent_plan.is_empty() {
            " · Agent ".to_string()
        } else {
            format!(" · Agent {}步 ", app.agent_plan.len())
        };
        format!("{}{}", title.trim_end(), suffix)
    } else {
        title
    };
    let title = if app.pending_attachments.is_empty() {
        title
    } else {
        format!("{} · 附件 {} · Alt+U 列表 ", title.trim_end(), app.pending_attachments.len())
    };
    let title = if app.voice.recording {
        let secs = app.voice.started_at.elapsed().as_secs_f64();
        format!("{} · 🎙 录音中 {secs:.1}s · 松开 Alt 结束 ", title.trim_end())
    } else if app.voice.processing {
        let secs = app.voice.processing_started_at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        format!("{} · 🎙 转写中 {secs:.1}s ", title.trim_end())
    } else {
        title
    };
    let title = if focused { format!("▶{title}") } else { title };
    let title = if app.input_fullscreen {
        format!("{} · 全屏 · Alt+Enter 恢复 ", title.trim_end())
    } else {
        title
    };
    let title = if layout.max_scroll > 0 {
        format!(
            "{} · 行 {}-{}/{} ",
            title.trim_end(),
            layout.top + 1,
            layout.top + layout.visible_rows,
            layout.total_rows
        )
    } else {
        title
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.panel))
        .title(Span::styled(title, Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let text_rect = Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), inner.height);
    if app.editor.is_empty() {
        let placeholder = if app.input_fullscreen {
            if app.active_generating() || !app.queue.is_empty() {
                "全屏输入…  Enter 加入排队 · Shift+Enter 换行 · Alt+Enter 恢复 · 滚轮/PgUp/PgDn 滚动"
            } else {
                "全屏输入…  输入 / 打开命令 · Shift+Enter 换行 · Alt+Enter 恢复 · 滚轮/PgUp/PgDn 滚动"
            }
        } else if app.active_generating() || !app.queue.is_empty() {
            "给 RMAT 发消息…  回车加入排队 · Alt+↑历史 ↓命令 ←语音 →上传 · ? 帮助"
        } else {
            "给 RMAT 发消息…  输入 / 打开命令 · Alt+↑历史 ↓命令 ←语音 →上传 · ? 帮助"
        };
        let ph = display_fit(placeholder, text_rect.width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(ph, Style::default().fg(p.muted).bg(p.panel))),
            Rect::new(text_rect.x, text_rect.y, text_rect.width, 1),
        );
    } else {
        let lines: Vec<Line<'static>> = layout
            .lines
            .iter()
            .map(|l| Line::from(Span::styled(l.clone(), Style::default().fg(p.text).bg(p.panel))))
            .collect();
        frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), text_rect);
    }
    // 更新输入框视口/滚动条状态，供鼠标滚轮、点击/拖动滚动条与连续滚动使用。
    app.input_view_top = layout.top;
    app.input_total_rows = layout.total_rows;
    app.input_visible_rows = layout.visible_rows;
    if !app.input_scroll_manual {
        app.input_scroll = layout.top;
    }
    if layout.max_scroll > 0 {
        let sb_color = if focused { border } else { p.border };
        draw_scrollbar_bg(
            frame,
            area,
            layout.top,
            layout.total_rows,
            layout.visible_rows,
            sb_color,
            p,
            p.panel,
        );
    }
    // 只在没有弹层且输入框聚焦且光标位于当前视口时显示输入光标；登录弹层会自行放置光标。
    if app.overlay.is_none() && app.pane_focus == PaneFocus::Input && layout.cursor_visible {
        let cx = text_rect.x + (layout.cursor_col as u16).min(text_rect.width.saturating_sub(1));
        let cy = text_rect.y + (layout.cursor_row as u16).min(text_rect.height.saturating_sub(1));
        frame.set_cursor_position(Position::new(cx, cy));
    }
}

fn draw_fullscreen_input(frame: &mut Frame, area: Rect, app: &mut App, p: &Palette) {
    let status_h = 1u16;
    let input_h = area.height.saturating_sub(status_h);
    let input_area = Rect::new(area.x, area.y, area.width, input_h);
    let status_area = Rect::new(area.x, area.y + input_h, area.width, status_h);
    let width = area.width.saturating_sub(4).max(8) as usize;
    let max_rows = input_h.saturating_sub(2).max(1) as usize;
    let layout = layout_input(
        &app.editor.text,
        app.editor.cursor,
        width,
        max_rows,
        app.input_scroll_manual.then_some(app.input_scroll),
    );
    app.ui_rects = UiRects { input: input_area, ..UiRects::default() };
    draw_input(frame, input_area, app, p, &layout);
    draw_status_bar(frame, status_area, app, p);
    if app.pane_focus == PaneFocus::Input {
        draw_command_popup(frame, input_area, input_area, app, p);
    }
}

// ───────────────────────────── 状态栏与命令菜单 ─────────────────────────────

fn toast_color(level: ToastLevel, p: &Palette) -> Color {
    match level {
        ToastLevel::Info => p.accent,
        ToastLevel::Success => p.green,
        ToastLevel::Warn => p.accent2,
        ToastLevel::Error => p.red,
    }
}

fn status_hints(app: &App, popup_open: bool) -> Vec<Span<'static>> {
    if popup_open {
        return vec![Span::raw(" ↑↓ 选择 · Tab 补全 · Enter 执行 · Esc 关闭 ")];
    }
    if app.input_fullscreen {
        return vec![
            Span::raw(" "),
            Span::styled("Alt+Enter 恢复", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(" · 滚轮/PgUp/PgDn 滚动 · Enter 发送 · Shift+Enter 换行 · / 命令 · ? 帮助 "),
        ];
    }
    if app.active_generating() {
        return vec![
            Span::raw(" "),
            Span::styled("Esc 取消生成", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(" · 输入后 Enter 加入排队 · Alt+Enter 全屏 · F2 服务设置 · /help "),
        ];
    }
    if !app.queue.is_empty() {
        return vec![
            Span::raw(" "),
            Span::styled("Enter 追加排队", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(" · Alt+Enter 全屏 · F2 服务设置 · F12 设置 · ? 帮助 "),
        ];
    }
    vec![Span::raw(" Enter 发送 · Shift+Enter 换行 · Alt+Enter 全屏 · Esc 清空/取消 · / 命令 · ? 帮助 ")]
}

fn draw_status_bar(frame: &mut Frame, area: Rect, app: &App, p: &Palette) {
    let bg = Style::default().bg(p.panel_alt).fg(p.text);
    frame.render_widget(Block::default().style(bg), area);
    if area.width < 10 || area.height == 0 {
        return;
    }
    let width = area.width.saturating_sub(2) as usize;
    let inner = Rect::new(area.x + 1, area.y, width as u16, 1);
    let popup_open = !app.menu_matches().is_empty() && app.overlay.is_none();

    let right = vec![Span::styled(
        format!("{} {} · {} ", dot_char(app), app.backend_short_label(), app.active_model_label()),
        Style::default().fg(p.muted).bg(p.panel_alt),
    )];

    let right_w = spans_width(&right);
    let left = if let Some(toast) = &app.toast {
        let color = toast_color(toast.level, p);
        let icon = match toast.level {
            ToastLevel::Info => "ℹ",
            ToastLevel::Success => "✔",
            ToastLevel::Warn => "⚠",
            ToastLevel::Error => "✖",
        };
        vec![Span::styled(
            format!(" {icon} {} ", display_fit(&toast.text, width.saturating_sub(right_w + 4))),
            Style::default().fg(color).bg(p.panel_alt).add_modifier(Modifier::BOLD),
        )]
    } else {
        let mut spans =
            vec![Span::styled(" RMAT ", Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD))];
        for mut h in status_hints(app, popup_open) {
            h.style = if h.style == Style::default() {
                Style::default().fg(p.muted).bg(p.panel_alt)
            } else {
                h.style.fg(p.accent).bg(p.panel_alt)
            };
            spans.push(h);
        }
        spans
    };
    let line = fit_line(left, right, width);
    frame.render_widget(Paragraph::new(line).style(bg), inner);
}

fn dot_char(app: &App) -> &'static str {
    match &app.backend {
        BackendKind::Strata => {
            if app.strata_status.reachable {
                "●"
            } else {
                "○"
            }
        }
        BackendKind::Dsh => {
            if matches!(app.dsh_status, DshConnStatus::Connected) {
                "●"
            } else {
                "○"
            }
        }
        BackendKind::Provider(id) => {
            if app.find_provider(id).is_some_and(|p| p.reachable) {
                "●"
            } else {
                "○"
            }
        }
    }
}

/// 命令菜单几何：从输入框左侧向右扩展至窗口/主区最右（留 2 列边距），宽度随窗口缩放。
fn command_popup_rect(body: Rect, input: Rect, height: u16) -> Rect {
    let min_width = 20u16;
    let right_edge = body.x.saturating_add(body.width);
    let preferred_x = input.x.saturating_add(2);
    let x = preferred_x.min(right_edge.saturating_sub(min_width));
    let max_width = right_edge.saturating_sub(2).saturating_sub(x);
    let width = max_width.max(min_width).min(body.width).max(1);
    let y = input.y.saturating_sub(height).max(body.y);
    Rect::new(x, y, width, height)
}

fn draw_command_popup(frame: &mut Frame, transcript: Rect, input: Rect, app: &mut App, p: &Palette) {
    let matches = app.menu_matches();
    if matches.is_empty() {
        return;
    }
    let max_rows = 8usize;
    let selected = app.menu_selected.min(matches.len() - 1);
    app.menu_selected = selected;
    let rows = matches.len().min(max_rows);
    let height = (rows + 2) as u16;
    let rect = command_popup_rect(transcript, input, height);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(p.accent))
        .style(Style::default().bg(p.panel))
        .title(Span::styled(
            " 命令菜单 ",
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.height == 0 || inner.width < 10 {
        return;
    }
    let start = selected.saturating_sub(rows.saturating_sub(1));
    let visible = rows.min(matches.len().saturating_sub(start));
    let inner_w = inner.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (i, cmd) in matches.iter().enumerate().skip(start).take(visible) {
        let is_sel = i == selected;
        let row_style = if is_sel {
            Style::default().bg(p.accent).fg(p.bg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(p.panel).fg(p.text)
        };
        let marker = if is_sel { "▸ " } else { "  " };
        let name_w =
            matches.iter().map(|c| 1 + UnicodeWidthStr::width(c.name)).max().unwrap_or(11).max(11) + 1;
        let name = format!("/{:<width$}", cmd.name, width = name_w.saturating_sub(1));
        let name = display_fit(&name, name_w);
        let pad_name =
            format!("{name}{}", " ".repeat(name_w.saturating_sub(UnicodeWidthStr::width(name.as_str()))));
        let desc_budget = inner_w.saturating_sub(2 + name_w + 2);
        let desc = display_fit(cmd.desc, desc_budget);
        let mut spans =
            vec![Span::styled(format!("{marker}{pad_name}"), row_style), Span::styled("  ", row_style)];
        let desc_style = if is_sel { row_style } else { Style::default().bg(p.panel).fg(p.muted) };
        spans.push(Span::styled(desc, desc_style));
        // 填满整行背景
        let used: usize = spans.iter().map(span_width).sum();
        if used < inner_w {
            spans.push(Span::styled(" ".repeat(inner_w - used), row_style));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), inner);
}

// ───────────────────────────── 排队请求固定区域与系统监控 ─────────────────────────────

fn queue_panel_height(app: &App) -> u16 {
    if app.queue.is_empty() { 0 } else { app.queue.len().min(4) as u16 + 2 }
}

fn draw_queue_panel(frame: &mut Frame, area: Rect, app: &App, p: &Palette) {
    if app.queue.is_empty() || area.height < 3 || area.width < 12 {
        return;
    }
    let paused = app.queue_paused;
    let border = if paused {
        p.accent2
    } else if app.any_generating() {
        p.accent
    } else {
        p.green
    };
    let state = if paused {
        "已暂停，按 /queue 或 Alt+` 快捷面板恢复"
    } else if app.any_generating() {
        "当前完成后自动执行"
    } else {
        "即将执行"
    };
    let title = format!(
        " 排队请求 · {} 项 · 按 #1→#{} 从上到下执行 · {} · /queue 或 Alt+` 快捷面板管理 · Alt+E 编辑 ",
        app.queue.len(),
        app.queue.len(),
        state
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(p.panel_alt))
        .title(Span::styled(title, Style::default().fg(border).bg(p.panel_alt).add_modifier(Modifier::BOLD)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width < 8 {
        return;
    }
    let width = inner.width as usize;
    let visible = inner.height as usize;
    let len = app.queue.len();
    let selected = app.queue_selected.min(len - 1);
    let start = if selected >= visible { selected + 1 - visible } else { 0 };
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (offset, item) in app.queue.iter().skip(start).take(visible).enumerate() {
        let idx = start + offset;
        let is_sel = idx == selected;
        let bg = if is_sel { p.accent } else { p.panel_alt };
        let fg = if is_sel { p.bg } else { p.text };
        let marker = if is_sel { " ▸ " } else { "   " };
        let number = format!("#{:>2} ", idx + 1);
        let prefix_w = UnicodeWidthStr::width(marker) + UnicodeWidthStr::width(number.as_str());
        let now = now_millis();
        let waited = now.saturating_sub(item.created_at).max(0) as u64;
        let stats_full =
            format!("提交 {} · 等待 {}", format_clock_secs(item.created_at), format_duration_ms(waited));
        let stats_compact = format_clock_secs(item.created_at);
        let stats = if width >= prefix_w + UnicodeWidthStr::width(stats_full.as_str()) + 18 {
            stats_full
        } else if width >= prefix_w + UnicodeWidthStr::width(stats_compact.as_str()) + 12 {
            stats_compact
        } else {
            String::new()
        };
        let stats_w = UnicodeWidthStr::width(stats.as_str());
        let reserve = if stats_w > 0 { stats_w + 2 } else { 1 };
        let text_w = width.saturating_sub(prefix_w + reserve);
        let text = item.text.replace(['\r', '\n'], " ");
        let mut spans = vec![
            Span::styled(
                marker.to_string(),
                Style::default().fg(if is_sel { p.bg } else { p.accent }).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                number,
                Style::default()
                    .fg(if is_sel { p.bg } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(display_fit(&text, text_w), Style::default().fg(fg).bg(bg)),
        ];
        if !stats.is_empty() {
            let used: usize = spans.iter().map(span_width).sum();
            let gap = width.saturating_sub(used + stats_w);
            if gap > 0 {
                spans.push(Span::styled(" ".repeat(gap), Style::default().bg(bg)));
            }
            spans
                .push(Span::styled(stats, Style::default().fg(if is_sel { p.bg } else { p.accent2 }).bg(bg)));
        }
        let used: usize = spans.iter().map(span_width).sum();
        if used < width {
            spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(bg)));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel_alt)), inner);
}

fn monitor_lines(app: &App, p: &Palette, w: usize) -> Vec<Line<'static>> {
    let m = &app.metrics;
    let mut out = Vec::new();
    let cpu_val = match m.cpu_usage_pct {
        Some(pct) => format!("{:.0}% {}核", pct, m.cpu_cores.max(1)),
        None => format!("… {}核", m.cpu_cores.max(1)),
    };
    out.push(metric_row_temp("CPU", m.cpu_usage_pct, &cpu_val, m.cpu_temp_c, w, p));

    let gpu_val = match (m.gpu_util_pct, m.gpu_temp_c) {
        (Some(u), Some(t)) => format!("{:.0}% {:.0}°", u, t),
        (Some(u), None) => format!("{:.0}%", u),
        _ => "未检测".to_string(),
    };
    out.push(metric_row("GPU", m.gpu_util_pct, &gpu_val, w, p));

    let vram_total = m.vram_total_mib.or(app.hardware.vram_total_mib);
    if let Some(total) = vram_total
        && total > 0
    {
        let used = m.vram_used_mib;
        let pct = used.map(|u| (u as f32 / total as f32 * 100.0).clamp(0.0, 100.0));
        let val = match used {
            Some(u) => format!("{:.1}/{:.1}G", u as f64 / 1024.0, total as f64 / 1024.0),
            None => format!("—/{:.1}G", total as f64 / 1024.0),
        };
        out.push(metric_row("显存", pct, &val, w, p));
    }

    let ram_val = if m.ram_total_gib > 0.0 {
        format!("{:.0}% {:.0}G/{:.0}G", m.ram_usage_pct.unwrap_or(0.0), m.ram_used_gib, m.ram_total_gib)
    } else {
        "…".to_string()
    };
    out.push(metric_row("内存", m.ram_usage_pct, &ram_val, w, p));

    let disk_val = if m.disk_total_gib > 0.0 {
        format!("{}/{}", sysmon::format_gib(m.disk_used_gib), sysmon::format_gib(m.disk_total_gib))
    } else {
        "…".to_string()
    };
    out.push(metric_row_temp("磁盘", m.disk_usage_pct, &disk_val, m.disk_temp_c, w, p));
    out.push(Line::from(vec![
        Span::styled("当前时间 ", Style::default().fg(p.muted).add_modifier(Modifier::BOLD)),
        Span::styled(
            format_timestamp_secs(now_millis()),
            Style::default().fg(p.accent2).add_modifier(Modifier::BOLD),
        ),
    ]));
    out
}

fn metric_row(label: &str, pct: Option<f32>, value: &str, w: usize, p: &Palette) -> Line<'static> {
    let label_w = 4usize;
    let value_budget = 13usize;
    let bar_w = w.saturating_sub(label_w + 3 + value_budget).clamp(4, 8);
    let value_w = w.saturating_sub(label_w + 3 + bar_w);
    let label_shown = display_fit(label, label_w);
    let label_pad = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
    let ratio = pct.map(|v| (v / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    let filled = ((ratio * bar_w as f32).round() as usize).min(bar_w);
    let color = match pct {
        Some(v) if v >= 85.0 => p.red,
        Some(v) if v >= 60.0 => p.accent2,
        Some(_) => p.green,
        None => p.muted,
    };
    let bar_color = if pct.is_some() { color } else { p.border };
    let spans = vec![
        Span::styled(
            format!("{label_shown}{}", " ".repeat(label_pad)),
            Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled("█".repeat(filled), Style::default().fg(bar_color)),
        Span::styled("░".repeat(bar_w - filled), Style::default().fg(p.border)),
        Span::raw(" "),
        Span::styled(
            display_fit(value, value_w),
            Style::default().fg(if pct.is_some() { p.text } else { p.muted }),
        ),
    ];
    Line::from(spans)
}

/// 带温度读数的监控行：右侧固定对齐温度（无传感器时显示 "—"）。
fn metric_row_temp(
    label: &str,
    pct: Option<f32>,
    base: &str,
    temp: Option<f32>,
    w: usize,
    p: &Palette,
) -> Line<'static> {
    let label_w = 4usize;
    let value_budget = 13usize;
    let bar_w = w.saturating_sub(label_w + 3 + value_budget).clamp(4, 8);
    let value_w = w.saturating_sub(label_w + 3 + bar_w);
    let label_shown = display_fit(label, label_w);
    let label_pad = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
    let ratio = pct.map(|v| (v / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    let filled = ((ratio * bar_w as f32).round() as usize).min(bar_w);
    let color = match pct {
        Some(v) if v >= 85.0 => p.red,
        Some(v) if v >= 60.0 => p.accent2,
        Some(_) => p.green,
        None => p.muted,
    };
    let bar_color = if pct.is_some() { color } else { p.border };
    let temp_text = match temp {
        Some(t) => format!("{:.0}°", t),
        None => "—".to_string(),
    };
    let temp_w = UnicodeWidthStr::width(temp_text.as_str());
    let base_budget = value_w.saturating_sub(1 + temp_w);
    let base_shown = display_fit(base, base_budget);
    let base_pad = base_budget.saturating_sub(UnicodeWidthStr::width(base_shown.as_str()));
    let temp_color = match temp {
        None => p.muted,
        Some(t) if t >= 85.0 => p.red,
        Some(t) if t >= 70.0 => p.accent2,
        Some(_) => p.text,
    };
    let spans = vec![
        Span::styled(
            format!("{label_shown}{}", " ".repeat(label_pad)),
            Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled("█".repeat(filled), Style::default().fg(bar_color)),
        Span::styled("░".repeat(bar_w - filled), Style::default().fg(p.border)),
        Span::raw(" "),
        Span::styled(
            format!("{base_shown}{}", " ".repeat(base_pad)),
            Style::default().fg(if pct.is_some() { p.text } else { p.muted }),
        ),
        Span::raw(" "),
        Span::styled(temp_text, Style::default().fg(temp_color).add_modifier(Modifier::BOLD)),
    ];
    Line::from(spans)
}

#[cfg(test)]
mod footer_tests {
    use super::*;
    use crate::theme::ThemeKind;

    #[test]
    fn sidebar_footer_rows_use_fixed_aligned_columns() {
        let p = ThemeKind::Aurora.palette();
        let rows = [
            sidebar_footer_row("F1", "帮助", "F2", "服务设置", &p),
            sidebar_footer_row("F3", "模型会话", "F4", "空", &p),
            sidebar_footer_row("F5", "空", "F6", "空", &p),
            sidebar_footer_row("F7", "空", "F8", "空", &p),
            sidebar_footer_row("F9", "空", "F10", "空", &p),
            sidebar_footer_row("F11", "空", "F12", "设置", &p),
        ];
        for line in rows {
            let widths: Vec<usize> =
                line.spans.iter().map(|span| UnicodeWidthStr::width(span.content.as_ref())).collect();
            assert_eq!(widths, vec![4, 1, 8, 4, 1, 8], "F1..F12 键帽与标签需纵向对齐");
            assert_eq!(widths.iter().sum::<usize>(), 26);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_input_scrolls_and_tracks_cursor_visibility() {
        let text = (1..=20).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\n");
        let cursor = text.chars().count();
        let auto = layout_input(&text, cursor, 20, 5, None);
        assert_eq!(auto.total_rows, 20);
        assert_eq!(auto.visible_rows, 5);
        assert_eq!(auto.max_scroll, 15);
        assert_eq!(auto.top, 15);
        assert_eq!(auto.lines.first().map(String::as_str), Some("L16"));
        assert!(auto.cursor_visible);
        assert_eq!(auto.cursor_row, 4);
        let top = layout_input(&text, cursor, 20, 5, Some(0));
        assert_eq!(top.top, 0);
        assert!(!top.cursor_visible);
        assert_eq!(top.lines.first().map(String::as_str), Some("L1"));
        let clamped = layout_input(&text, cursor, 20, 5, Some(999));
        assert_eq!(clamped.top, 15);
        // 光标在首行且手动滚动到中部时，视口仍按手动位置展示
        let mid = layout_input(&text, 2, 20, 5, Some(8));
        assert_eq!(mid.top, 8);
        assert!(!mid.cursor_visible);
        assert_eq!(mid.lines.first().map(String::as_str), Some("L9"));
        // 长行软换行后总行数增加
        let wrapped = layout_input(&"a".repeat(45), 45, 20, 5, None);
        assert_eq!(wrapped.total_rows, 3);
        assert_eq!(wrapped.visible_rows, 3);
        assert!(wrapped.cursor_visible);
    }

    #[test]
    fn command_popup_expands_right_and_scales_with_window() {
        let input = Rect::new(4, 20, 80, 5);
        let narrow = command_popup_rect(Rect::new(0, 0, 120, 40), input, 10);
        assert_eq!(narrow.x, 6);
        assert_eq!(narrow.x + narrow.width, 118, "右侧仅保留 2 列边距");
        assert_eq!(narrow.width, 112);
        let wide = command_popup_rect(Rect::new(0, 0, 220, 50), input, 10);
        assert_eq!(wide.x, 6);
        assert_eq!(wide.x + wide.width, 218);
        assert_eq!(wide.width, 212);
        let with_sidebar = command_popup_rect(Rect::new(28, 0, 172, 50), Rect::new(32, 20, 80, 5), 10);
        assert_eq!(with_sidebar.x, 34);
        assert_eq!(with_sidebar.x + with_sidebar.width, 198);
        let tiny = command_popup_rect(Rect::new(0, 0, 30, 20), Rect::new(2, 10, 20, 3), 8);
        assert!(tiny.x + tiny.width <= 30);
    }
}
