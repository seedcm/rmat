//! 弹层绘制：帮助、在线 DSH 登录、Strata 控制台、会话、模型与 DSH 连接面板。

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::span_width;
use crate::app::{App, COMMANDS, DshConnStatus, LoginField, PickerEntry};
use crate::config::{is_loopback_url, parse_login_target};
use crate::strata::StrataLifecycle;
use crate::theme::Palette;
use crate::util::{spinner_frame, truncate_display, wrap_line};

struct Modal {
    inner: Rect,
}

fn draw_modal(frame: &mut Frame, p: &Palette, width: u16, height: u16, title: &str, accent: Color) -> Modal {
    let full = frame.area();
    let max_w = full.width.saturating_sub(4).max(24).min(full.width);
    let max_h = full.height.saturating_sub(2).max(6).min(full.height);
    let w = width.min(max_w).max(24).min(full.width);
    let h = height.min(max_h).max(6).min(full.height);
    let area = Rect::new(
        full.x + (full.width.saturating_sub(w)) / 2,
        full.y + (full.height.saturating_sub(h)) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(p.panel).fg(p.text))
        .title(Line::from(Span::styled(
            format!(" {title} "),
            Style::default().fg(accent).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let padded = Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), inner.height);
    Modal { inner: padded }
}

fn render_window(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>, p: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let window: Vec<Line<'static>> = lines.into_iter().take(area.height as usize).collect();
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.panel)), area);
}

fn key_badge(key: &str, p: &Palette) -> Span<'static> {
    Span::styled(format!(" {key} "), Style::default().fg(p.bg).bg(p.border).add_modifier(Modifier::BOLD))
}

fn footer_keys(keys: &[(&str, &str)], p: &Palette) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (i, (k, desc)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ", Style::default().fg(p.muted).bg(p.panel)));
        }
        spans.push(key_badge(k, p));
        spans.push(Span::styled(format!(" {desc}"), Style::default().fg(p.muted).bg(p.panel)));
    }
    Line::from(spans)
}

fn kv(label: &str, value: impl Into<String>, p: &Palette) -> Line<'static> {
    let value = value.into();
    Line::from(vec![
        Span::styled(
            format!("{label:<12}"),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        Span::styled(value, Style::default().fg(p.text).bg(p.panel)),
    ])
}

fn wrapped_line(
    text: &str,
    width: usize,
    first_prefix: &'static str,
    rest_prefix: &'static str,
    style: Style,
    prefix_style: Style,
) -> Vec<Line<'static>> {
    let content_w = width.saturating_sub(UnicodeWidthStr::width(first_prefix)).max(8);
    let mut out = Vec::new();
    let mut first = true;
    for raw in text.split('\n') {
        for part in wrap_line(raw, content_w) {
            let prefix = if first { first_prefix } else { rest_prefix };
            out.push(Line::from(vec![Span::styled(prefix, prefix_style), Span::styled(part, style)]));
            first = false;
        }
    }
    out
}

// ───────────────────────────── 帮助 ─────────────────────────────

pub(super) fn draw_help(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 96, 36, "帮助 · 快捷键与命令", p.accent);
    let inner = modal.inner;
    if inner.height < 3 || inner.width < 20 {
        return;
    }
    let content_h = inner.height.saturating_sub(1) as usize;
    let lines = help_lines(p, inner.width as usize);
    let max_scroll = lines.len().saturating_sub(content_h);
    let scroll = app.help_scroll.min(max_scroll);
    app.help_scroll = scroll;
    let window: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(content_h).collect();
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.panel)), content_rect);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(Paragraph::new(footer_keys(&[("↑↓", "滚动"), ("Esc", "关闭")], p)), footer_rect);
}

fn help_section(lines: &mut Vec<Line<'static>>, title: &str, p: &Palette) {
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("▸ {title}"),
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
}

fn help_pair(lines: &mut Vec<Line<'static>>, key: &str, desc: &str, p: &Palette) {
    let key_w = 24usize;
    let shown = truncate_display(key, key_w);
    let pad = key_w.saturating_sub(UnicodeWidthStr::width(shown.as_str()));
    lines.push(Line::from(vec![
        Span::styled(
            format!("  {shown}{}", " ".repeat(pad)),
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        Span::styled(desc.to_string(), Style::default().fg(p.text).bg(p.panel)),
    ]));
}

fn help_lines(p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        "MT (AI-TUI) · 本地优先的终端 AI 工作台：本地 Strata + 在线 DSH",
        Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
    )));

    help_section(&mut lines, "输入与发送", p);
    help_pair(&mut lines, "Enter", "发送消息；在命令菜单中执行选中命令", p);
    help_pair(&mut lines, "Shift+Enter / Ctrl+J", "插入换行（Alt+Enter 亦可）", p);
    help_pair(&mut lines, "Tab", "补全 / 命令；↑↓ 在命令菜单或输入历史中移动", p);
    help_pair(&mut lines, "Esc", "取消当前生成 → 关闭弹层 → 清空输入（按序优先）", p);
    help_pair(&mut lines, "Ctrl+C", "生成中=取消；有输入=清空；空输入连按两次=退出", p);
    help_pair(&mut lines, "Ctrl+Q / Ctrl+D", "立即退出 MT（Ctrl+D 仅在空闲空输入时）", p);
    help_pair(&mut lines, "Ctrl+U / K / W", "删除到行首 / 行尾 / 前一个词", p);
    help_pair(&mut lines, "Ctrl+A / E · Home / End", "行首 / 行尾（逻辑行）", p);
    help_pair(&mut lines, "Ctrl+← / Ctrl+→", "按词移动光标", p);
    help_pair(&mut lines, "PgUp / PgDn · Ctrl+End", "滚动对话区；Ctrl+End 回到底部跟随", p);

    help_section(&mut lines, "功能键", p);
    help_pair(&mut lines, "F1 或 ?", "打开本帮助", p);
    help_pair(&mut lines, "F2", "切换后端：本地 Strata ⇄ 在线 DSH", p);
    help_pair(&mut lines, "F3", "会话列表（本地历史 / 远端 DSH 会话）", p);
    help_pair(&mut lines, "F4", "Strata 本地控制台（S 启动 / X 停止 / R 重启 / V 校验）", p);
    help_pair(&mut lines, "F5", "模型选择器", p);
    help_pair(&mut lines, "F6", "在线 DSH 连接面板（未登录时打开登录表单）", p);
    help_pair(&mut lines, "Ctrl+B / O / L / P", "侧栏 / 思考过程 / 重绘屏幕 / 命令菜单", p);

    help_section(&mut lines, "斜杠命令", p);
    for cmd in COMMANDS {
        let usage = truncate_display(cmd.usage, 18);
        let pad = 20usize.saturating_sub(UnicodeWidthStr::width(usage.as_str()));
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {usage}{}", " ".repeat(pad)),
                Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
            ),
            Span::styled(cmd.desc.to_string(), Style::default().fg(p.text).bg(p.panel)),
        ]));
    }

    help_section(&mut lines, "在线 DSH 如何登录", p);
    for text in [
        "• 地址：DSH Web 的根地址（如 https://dsh.example.com，或先在本机部署 dsh web）。",
        "• 用户名 / 密码：填写后作为 HTTP Basic Auth 随每个请求发送，用于反向代理保护的在线部署；可留空。",
        "• API 令牌：DSH Web 的访问令牌（dsh web 启动日志中 ?token= 后的值，或 DSH_WEB_TOKEN）。",
        "• 登录时 MT 先请求 /connect?token=… 换取绑定主机的 API Cookie，再调用 /api/session/* 验证令牌与会话列表。",
        "• 凭据只保存在本机 ~/.config/mt/dsh_account.toml（权限 0600），界面与日志不会显示明文。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }
    lines.push(Line::from(""));
    lines
}

// ───────────────────────────── 登录 ─────────────────────────────

pub(super) fn draw_login(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 90, 26, "登录在线 DSH", p.purple);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut y = inner.y;
    let end_y = inner.y + content_h as u16;
    let mut cursor_pos: Option<(u16, u16)> = None;

    let intro = "连接在线的 DeepSeek Harness（DSH Web）：API 令牌通过 /connect 交换会话 Cookie；如果部署在 Nginx/Caddy 后启用了 HTTP Basic Auth，请一并填写用户名与密码。";
    for line in wrap_line(intro, width) {
        if y >= end_y {
            break;
        }
        frame.render_widget(
            Paragraph::new(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }
    y = y.saturating_add(1);

    let tick = app.tick;
    let submitting = app.login_form.submitting;
    let focus = app.login_form.focus;
    for (idx, field) in app.login_form.fields.iter().enumerate() {
        if y + 3 > end_y {
            break;
        }
        let focused = idx == focus && !submitting;
        let border = if focused { p.accent } else { p.border };
        let title_color = if focused { p.accent } else { p.muted };
        let box_rect = Rect::new(inner.x, y, inner.width, 3);
        let title =
            if focused { format!(" {} · 编辑中 ", field.label) } else { format!(" {} ", field.label) };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border))
            .style(Style::default().bg(if focused { p.panel_alt } else { p.bg }))
            .title(Span::styled(
                title,
                Style::default()
                    .fg(title_color)
                    .bg(if focused { p.panel_alt } else { p.bg })
                    .add_modifier(Modifier::BOLD),
            ));
        let box_inner = block.inner(box_rect);
        frame.render_widget(block, box_rect);
        let display = field.display_value();
        let text_rect = Rect::new(box_inner.x + 1, box_inner.y, box_inner.width.saturating_sub(2), 1);
        if display.is_empty() {
            let hint = truncate_display(field.hint, text_rect.width as usize);
            frame.render_widget(
                Paragraph::new(Span::styled(
                    hint,
                    Style::default().fg(p.muted).bg(if focused { p.panel_alt } else { p.bg }),
                )),
                text_rect,
            );
        } else {
            let shown = truncate_display(&display, text_rect.width as usize);
            frame.render_widget(
                Paragraph::new(Span::styled(
                    shown,
                    Style::default().fg(p.text).bg(if focused { p.panel_alt } else { p.bg }),
                )),
                text_rect,
            );
        }
        if focused {
            let col = display_prefix_width(field);
            let cx = text_rect.x + (col as u16).min(text_rect.width.saturating_sub(1));
            cursor_pos = Some((cx, box_inner.y));
        }
        y += 3;
    }
    y = y.saturating_add(1);

    // 当前字段提示 / 提交状态
    if submitting {
        if y < end_y {
            let line = Line::from(Span::styled(
                format!("{} 正在验证令牌并读取会话与模型目录，请稍候…", spinner_frame(tick)),
                Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
            ));
            frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
        }
        y += 1;
    } else if let Some(field) = app.login_form.fields.get(focus) {
        if y < end_y {
            let line = Line::from(vec![
                Span::styled(
                    "提示 ",
                    Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate_display(field.hint, width.saturating_sub(6)),
                    Style::default().fg(p.muted).bg(p.panel),
                ),
            ]);
            frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
        }
        y += 1;
    }

    // 非本机明文 HTTP 警告
    let raw_url = app.login_form.fields.first().map(|f| f.value.clone()).unwrap_or_default();
    if let Ok((normalized, _)) = parse_login_target(&raw_url, "x")
        && normalized.starts_with("http://")
        && !is_loopback_url(&normalized)
    {
        for line in wrapped_line(
            "⚠ 正在使用明文 HTTP 连接非本机地址：密码与令牌会在网络中以明文传输，强烈建议改用 HTTPS。",
            width,
            "",
            "",
            Style::default().fg(p.accent2).bg(p.panel),
            Style::default(),
        ) {
            if y < end_y {
                frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            }
            y += 1;
        }
    }

    // 错误信息（最多占 2 行）
    if let Some(err) = &app.login_form.error {
        let style = Style::default().fg(p.red).bg(p.panel);
        let prefix_style = Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD);
        for line in wrapped_line(err, width, "✖ ", "  ", style, prefix_style).into_iter().take(2) {
            if y < end_y {
                frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            }
            y += 1;
        }
    }

    // 底部操作栏
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if submitting {
        Line::from(Span::styled(
            "请稍候；连接成功后会自动保存凭据并切换到在线 DSH。",
            Style::default().fg(p.muted).bg(p.panel),
        ))
    } else {
        Line::from(vec![
            Span::styled(
                " Enter 登录并验证 ",
                Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  Tab/↑↓ 切换字段 · Ctrl+U 清空 · Esc 取消",
                Style::default().fg(p.muted).bg(p.panel),
            ),
        ])
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);

    if let Some((cx, cy)) = cursor_pos {
        let max_x = inner.x + inner.width.saturating_sub(1);
        let max_y = inner.y + content_h.saturating_sub(1) as u16;
        frame.set_cursor_position(Position::new(cx.min(max_x), cy.min(max_y)));
    }
}

fn display_prefix_width(field: &LoginField) -> usize {
    if field.secret {
        field.cursor
    } else {
        field.value.chars().take(field.cursor).map(|c| c.width().unwrap_or(0)).sum()
    }
}

// ───────────────────────────── Strata 控制台 ─────────────────────────────

pub(super) fn draw_strata(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 96, 28, "Strata 本地控制台", p.accent);
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    let (status_span, status_color) = match app.strata_lifecycle {
        StrataLifecycle::Running => (
            Span::styled("● 运行中", Style::default().fg(p.green).bg(p.panel).add_modifier(Modifier::BOLD)),
            p.green,
        ),
        StrataLifecycle::Starting => (
            Span::styled("◌ 启动中…", Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD)),
            p.accent,
        ),
        StrataLifecycle::Stopping => (
            Span::styled("◌ 停止中…", Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD)),
            p.accent,
        ),
        StrataLifecycle::Verifying => (
            Span::styled("◌ 校验中…", Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD)),
            p.accent,
        ),
        StrataLifecycle::Unknown => (
            Span::styled("◌ 检测中…", Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::BOLD)),
            p.muted,
        ),
        StrataLifecycle::Stopped => (
            Span::styled("○ 未运行", Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD)),
            p.accent2,
        ),
    };
    let _ = status_color;
    lines.push(Line::from(vec![
        status_span,
        Span::styled(
            "   本地推理服务：完全在本机运行，模型与数据不离开这台电脑".to_string(),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    if app.strata_busy {
        lines.push(Line::from(Span::styled(
            format!(
                "{} {}",
                spinner_frame(app.tick),
                app.strata_op_msg.as_ref().map(|(m, _)| m.as_str()).unwrap_or("正在执行操作…")
            ),
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
    }
    lines.push(Line::from(""));

    let cli = if app.strata.cli_installed {
        format!(
            "已安装 · {}",
            app.strata.cli_version.clone().unwrap_or_else(|| app.config.strata.command.clone())
        )
    } else {
        format!("未找到命令 `{}`", app.config.strata.command)
    };
    lines.push(kv("Strata CLI", cli, p));
    let profile = match (&app.strata.profile, app.strata.profiles.len()) {
        (Some(pf), n) if n > 0 => format!("{pf}（共 {n} 个已保存 profile）"),
        (Some(pf), _) => pf.clone(),
        (None, _) => "未发现（先运行 strata launch 保存 profile）".to_string(),
    };
    lines.push(kv("Profile", profile, p));
    let source = if app.strata.configured_base_url.is_some() {
        "配置 [strata].base_url"
    } else if app.strata.auto_base_url.is_some() {
        "由 profile 启动规划自动探测"
    } else {
        "默认地址"
    };
    lines.push(kv("服务地址", format!("{}（{source}）", app.strata.effective_base_url), p));
    let model = app.effective_local_model();
    let ctx = app.local_model_context(&model).or(app.strata_status.context_length);
    lines.push(kv(
        "模型",
        match (app.strata_status.reachable, ctx) {
            (true, Some(ctx)) => format!("{model} · 上下文 {ctx} tokens"),
            (true, None) => model.clone(),
            (false, _) => format!("{model}（服务未运行）"),
        },
        p,
    ));
    if let Some(plan) = &app.strata.plan_model
        && plan != &model
    {
        lines.push(kv("Profile 模型", plan.clone(), p));
    }
    if app.strata_status.reachable {
        if let Some(engine) = &app.strata_status.engine {
            lines.push(kv("推理引擎", engine.clone(), p));
        }
        let mut machine = String::new();
        if let Some(gpu) = &app.strata_status.gpu {
            machine.push_str(gpu);
        }
        if let (Some(used), Some(total)) = (app.strata_status.vram_used_mib, app.strata_status.vram_total_mib)
        {
            if !machine.is_empty() {
                machine.push_str(" · ");
            }
            machine.push_str(&format!("显存 {:.0}/{:.0} MiB", used, total));
        }
        if machine.is_empty() {
            machine.push_str("遥测不可用");
        }
        lines.push(kv("GPU", machine, p));
        if let (Some(used), Some(total)) = (app.strata_status.ram_used_gib, app.strata_status.ram_total_gib) {
            lines.push(kv("内存", format!("{used:.1} / {total:.1} GiB"), p));
        }
        let mut activity = Vec::new();
        if let Some(up) = app.strata_status.uptime_s {
            activity.push(format!("已运行 {}", format_duration(up)));
        }
        if let Some(serving) = app.strata_status.serving {
            activity.push(format!("并发槽 {serving}"));
        }
        if let Some(reqs) = app.strata_status.requests {
            activity.push(format!("请求 {reqs} 次"));
        }
        if !activity.is_empty() {
            lines.push(kv("服务", activity.join(" · "), p));
        }
        if let Some(model) = &app.strata_status.active_model
            && model != &model_effective(app)
        {
            lines.push(kv("服务端模型", model.clone(), p));
        }
    }
    let (op_text, op_err) = match &app.strata_op_msg {
        Some((msg, err)) => (msg.clone(), *err),
        None => ("—".to_string(), false),
    };
    lines.push(kv("最近操作", op_text, p));
    // 覆盖最近操作行的颜色（最后一行追加样式不安全，重建）
    if op_err && let Some(last) = lines.last_mut() {
        *last = Line::from(vec![
            Span::styled(
                format!("{:<12}", "最近操作"),
                Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                truncate_display(
                    app.strata_op_msg.as_ref().map(|(m, _)| m.as_str()).unwrap_or(""),
                    width.saturating_sub(13),
                ),
                Style::default().fg(p.red).bg(p.panel),
            ),
        ]);
    }
    lines.push(Line::from(""));

    if !app.strata.cli_installed {
        lines.extend(wrapped_line(
            &format!("未找到 `{}` 命令：请安装 Strata Terminal / Desktop 并将它加入 PATH，或在 config.toml 设置 [strata].command。仅使用已有本地服务时可直接填写 [strata].base_url。", app.config.strata.command),
            width, "⚠ ", "  ", Style::default().fg(p.accent2).bg(p.panel), Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    } else if !app.strata.has_profile() {
        lines.extend(wrapped_line(
            "未发现已保存的 Strata profile：请先在终端运行 `strata launch` 完成一次模型引导并保存 preset/profile，或手动写入 [strata].profile。",
            width, "! ", "  ", Style::default().fg(p.accent2).bg(p.panel), Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(note) = &app.strata.note {
        for line in wrap_line(&format!("探测备注：{note}"), width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }
    if let Some(err) = &app.strata_status.error
        && !app.strata_status.reachable
    {
        for line in wrapped_line(
            err,
            width,
            "✖ ",
            "  ",
            Style::default().fg(p.muted).bg(p.panel),
            Style::default().fg(p.red).bg(p.panel),
        ) {
            lines.push(line);
        }
    }
    lines.push(Line::from(Span::styled(
        "S 启动会运行 `strata runtime start --profile <name>`（后台常驻，首次加载模型可能需 1–2 分钟）；X 停止；R 重启；V 校验 API 与一次生成；P 立即刷新探测。",
        Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
    )));

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);

    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if app.strata_busy {
        footer_keys(&[("Esc", "关闭面板（操作继续）"), (".", "请稍候…")], p)
    } else {
        footer_keys(
            &[("S", "启动"), ("X", "停止"), ("R", "重启"), ("V", "校验"), ("P", "刷新"), ("Esc", "关闭")],
            p,
        )
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

fn model_effective(app: &App) -> String {
    app.effective_local_model()
}

fn format_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{} 小时 {} 分", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{} 分 {} 秒", secs / 60, secs % 60)
    } else {
        format!("{secs} 秒")
    }
}

/// 对超宽的行做单色折行（保留原行的继承样式）。
fn wrap_fit_lines(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for line in lines {
        let total: usize = line.spans.iter().map(span_width).sum();
        if total <= width {
            out.push(line);
            continue;
        }
        let raw: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        let style = line.spans.first().map(|s| s.style).unwrap_or_default();
        for part in wrap_line(&raw, width) {
            out.push(Line::from(Span::styled(part, style)));
        }
    }
    out
}

// ───────────────────────────── 会话列表 ─────────────────────────────

pub(super) fn draw_sessions(frame: &mut Frame, app: &mut App, p: &Palette) {
    let title = match app.backend {
        crate::config::BackendKind::Strata => "会话 · 本地 Strata",
        crate::config::BackendKind::Dsh => "会话 · 在线 DSH",
    };
    let has_entries = !app.session_entries.is_empty();
    let wanted_h = if has_entries {
        let rows: usize = app.session_entries.iter().map(|e| if e.is_new { 1 } else { 2 }).sum();
        (rows as u16 + 3).clamp(10, 28)
    } else {
        10
    };
    let modal = draw_modal(frame, p, 90, wanted_h, title, p.accent);
    let inner = modal.inner;
    if inner.height < 3 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if app.session_entries.is_empty() {
        let mut lines = Vec::new();
        let msg = match app.backend {
            crate::config::BackendKind::Strata => {
                "还没有已保存的本地会话。发送第一条消息后会自动出现在这里。"
            }
            crate::config::BackendKind::Dsh => match &app.dsh_status {
                DshConnStatus::Connected => "远端没有可见的会话。发送第一条消息时将创建新会话。",
                DshConnStatus::Connecting => "正在连接在线 DSH，请稍候…",
                DshConnStatus::Disconnected => "尚未登录在线 DSH。请先关闭本窗口，输入 /login 或按 F6 登录。",
                DshConnStatus::Error(_) => {
                    "在线 DSH 连接失败。请先关闭本窗口，按 F6 打开连接面板后按 R 重试或 L 重新登录。"
                }
            },
        };
        lines.extend(wrapped_line(
            msg,
            width,
            "",
            "",
            Style::default().fg(p.muted).bg(p.panel),
            Style::default(),
        ));
        render_window(frame, content_rect, lines, p);
        frame.render_widget(Paragraph::new(footer_keys(&[("Esc", "关闭")], p)), footer_rect);
        return;
    }

    // 每个条目生成 1–2 行；为新会话条目与普通条目分别计算高度。
    let entry_heights: Vec<usize> =
        app.session_entries.iter().map(|e| if e.is_new { 1 } else { 2 }).collect();
    let mut start = app.session_scroll.min(app.session_entries.len().saturating_sub(1));
    // 调整起始条目，保证选中条目完整可见
    for _ in 0..app.session_entries.len() {
        let sel = app.session_selected.min(app.session_entries.len() - 1);
        if sel < start {
            start = sel;
            continue;
        }
        let rows_to_sel_end: usize = entry_heights[start..=sel].iter().sum();
        if rows_to_sel_end > content_h {
            start += 1;
            continue;
        }
        break;
    }
    app.session_scroll = start;

    let mut lines: Vec<Line<'static>> = Vec::new();
    for (idx, entry) in app.session_entries.iter().enumerate().skip(start) {
        let selected = idx == app.session_selected.min(app.session_entries.len() - 1);
        let base_bg = if selected { p.panel_alt } else { p.panel };
        let row_bg = if selected { p.accent } else { p.panel };
        let _ = row_bg;
        let marker_style = Style::default()
            .fg(if selected { p.accent } else { p.border })
            .bg(base_bg)
            .add_modifier(Modifier::BOLD);
        let title_style = if selected {
            Style::default().fg(p.text).bg(base_bg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text).bg(base_bg)
        };
        let detail_style = Style::default().fg(p.muted).bg(base_bg);
        if entry.is_new {
            let mut spans = vec![
                Span::styled(if selected { "▸ " } else { "  " }, marker_style),
                Span::styled(truncate_display(&entry.title, width.saturating_sub(6)), title_style),
            ];
            if !entry.detail.is_empty() {
                let used: usize = spans.iter().map(span_width).sum();
                if used + 3 < width {
                    spans.push(Span::styled(
                        format!("  {}", truncate_display(&entry.detail, width - used - 3)),
                        detail_style,
                    ));
                }
            }
            let used: usize = spans.iter().map(span_width).sum();
            if used < width {
                spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(base_bg)));
            }
            lines.push(Line::from(spans));
        } else {
            let mut first = vec![
                Span::styled(if selected { "▸ " } else { "  " }, marker_style),
                Span::styled(
                    if entry.current { "● " } else { "  " },
                    Style::default().fg(p.green).bg(base_bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(truncate_display(&entry.title, width.saturating_sub(5)), title_style),
            ];
            let used1: usize = first.iter().map(span_width).sum();
            if used1 < width {
                first.push(Span::styled(" ".repeat(width - used1), Style::default().bg(base_bg)));
            }
            lines.push(Line::from(first));
            let mut second = vec![
                Span::styled("    ", Style::default().bg(base_bg)),
                Span::styled(truncate_display(&entry.detail, width.saturating_sub(5)), detail_style),
            ];
            let used2: usize = second.iter().map(span_width).sum();
            if used2 < width {
                second.push(Span::styled(" ".repeat(width - used2), Style::default().bg(base_bg)));
            }
            lines.push(Line::from(second));
        }
    }
    render_window(frame, content_rect, lines, p);
    let footer = match app.backend {
        crate::config::BackendKind::Strata => {
            footer_keys(&[("↑↓", "选择"), ("Enter", "打开/新建"), ("N", "新建"), ("Esc", "关闭")], p)
        }
        crate::config::BackendKind::Dsh => {
            if matches!(app.dsh_status, DshConnStatus::Connected) {
                footer_keys(
                    &[("↑↓", "选择"), ("Enter", "打开/新建"), ("N", "新建"), ("R", "刷新"), ("Esc", "关闭")],
                    p,
                )
            } else {
                footer_keys(&[("Esc", "关闭")], p)
            }
        }
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 模型选择 ─────────────────────────────

fn picker_total_rows(entries: &[PickerEntry]) -> usize {
    let mut total = 0usize;
    for (idx, e) in entries.iter().enumerate() {
        if e.header {
            if idx > 0 {
                total += 1;
            }
            total += 1;
        } else {
            total += 2;
        }
    }
    total
}

pub(super) fn draw_models(frame: &mut Frame, app: &mut App, p: &Palette) {
    let title = match app.backend {
        crate::config::BackendKind::Strata => "选择模型 · 本地 Strata",
        crate::config::BackendKind::Dsh => "选择模型 · 在线 DSH",
    };
    let rows_total = picker_total_rows(&app.picker_entries);
    let wanted_h = if rows_total == 0 { 8 } else { (rows_total as u16 + 3).clamp(8, 30) };
    let modal = draw_modal(frame, p, 94, wanted_h, title, p.accent);
    let inner = modal.inner;
    if inner.height < 3 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if app.picker_entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("没有可用模型。", Style::default().fg(p.muted).bg(p.panel))),
            content_rect,
        );
        frame.render_widget(Paragraph::new(footer_keys(&[("Esc", "关闭")], p)), footer_rect);
        return;
    }

    let entries: Vec<PickerEntry> = app.picker_entries.clone();
    let row_off: Vec<usize> = entries.iter().map(|e| if e.header { 1 } else { 2 }).collect();
    let mut start = app.picker_scroll.min(entries.len().saturating_sub(1));
    for _ in 0..entries.len() {
        let sel = app.picker_selected.min(entries.len() - 1);
        if sel < start {
            start = sel;
            continue;
        }
        let rows: usize = row_off[start..=sel].iter().sum();
        if rows > content_h {
            start += 1;
            continue;
        }
        break;
    }
    app.picker_scroll = start;

    let mut lines: Vec<Line<'static>> = Vec::new();
    for (idx, entry) in entries.iter().enumerate().skip(start) {
        if entry.header {
            if !lines.is_empty() {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(vec![
                Span::styled("─ ", Style::default().fg(p.border).bg(p.panel)),
                Span::styled(
                    truncate_display(&entry.title, width.saturating_sub(4)),
                    Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                ),
            ]));
            continue;
        }
        let selected = idx == app.picker_selected.min(entries.len() - 1);
        let base_bg = if selected { p.panel_alt } else { p.panel };
        let marker = if selected { "▸ " } else { "  " };
        let marker_style = Style::default()
            .fg(if selected { p.accent } else { p.border })
            .bg(base_bg)
            .add_modifier(Modifier::BOLD);
        let title_style = if selected {
            Style::default().fg(p.text).bg(base_bg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text).bg(base_bg)
        };
        let mut first = vec![
            Span::styled(marker, marker_style),
            Span::styled(truncate_display(&entry.title, width.saturating_sub(12)), title_style),
        ];
        if entry.current {
            first.push(Span::styled(
                "  ● 当前",
                Style::default().fg(p.green).bg(base_bg).add_modifier(Modifier::BOLD),
            ));
        }
        let used1: usize = first.iter().map(span_width).sum();
        if used1 < width {
            first.push(Span::styled(" ".repeat(width - used1), Style::default().bg(base_bg)));
        }
        lines.push(Line::from(first));
        let mut second = vec![
            Span::styled("    ", Style::default().bg(base_bg)),
            Span::styled(
                truncate_display(&entry.detail, width.saturating_sub(5)),
                Style::default().fg(p.muted).bg(base_bg),
            ),
        ];
        let used2: usize = second.iter().map(span_width).sum();
        if used2 < width {
            second.push(Span::styled(" ".repeat(width - used2), Style::default().bg(base_bg)));
        }
        lines.push(Line::from(second));
    }
    render_window(frame, content_rect, lines, p);
    frame.render_widget(
        Paragraph::new(footer_keys(&[("↑↓", "选择"), ("Enter", "确认"), ("Esc", "取消")], p)),
        footer_rect,
    );
}

// ───────────────────────────── 在线 DSH 面板 ─────────────────────────────

pub(super) fn draw_dsh(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 90, 25, "在线 DSH 连接面板", p.purple);
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    let status_span = match &app.dsh_status {
        DshConnStatus::Connected => {
            Span::styled("● 已连接", Style::default().fg(p.green).bg(p.panel).add_modifier(Modifier::BOLD))
        }
        DshConnStatus::Connecting => Span::styled(
            format!("{} 连接中…", spinner_frame(app.tick)),
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        DshConnStatus::Disconnected => {
            Span::styled("○ 未登录", Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::BOLD))
        }
        DshConnStatus::Error(_) => {
            Span::styled("● 连接失败", Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD))
        }
    };
    lines.push(Line::from(vec![
        status_span,
        Span::styled("   DeepSeek Harness Web · Remote API", Style::default().fg(p.muted).bg(p.panel)),
    ]));
    if let DshConnStatus::Error(e) = &app.dsh_status {
        lines.extend(wrapped_line(
            e,
            width,
            "✖ ",
            "  ",
            Style::default().fg(p.red).bg(p.panel),
            Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    } else if matches!(app.dsh_status, DshConnStatus::Connecting) {
        lines.push(Line::from(Span::styled(
            "正在握手 /connect 并验证令牌、读取会话列表与模型目录…",
            Style::default().fg(p.accent).bg(p.panel),
        )));
    }
    lines.push(Line::from(""));

    let (url, username, token_masked) = match &app.dsh_account {
        Some(a) => (
            a.display_url(),
            if a.username.is_empty() {
                "未启用（无 Basic Auth）".to_string()
            } else {
                format!("{}（HTTP Basic Auth）", a.username)
            },
            a.masked_token(),
        ),
        None => (
            if app.config.dsh.url.trim().is_empty() {
                "未配置".to_string()
            } else {
                app.config.dsh.url.trim().to_string()
            },
            "—".to_string(),
            "—".to_string(),
        ),
    };
    lines.push(kv("地址", url, p));
    lines.push(kv("用户名", username, p));
    lines.push(kv("API 令牌", token_masked, p));
    let model =
        app.dsh_selected_model.as_ref().map(|m| m.display()).unwrap_or_else(|| "—（尚未选择）".to_string());
    let catalog_info = match &app.dsh_catalog {
        Some(c) => format!("{} 个模型 · {} 个提供方", c.model_count(), c.groups.len()),
        None => "尚未载入".to_string(),
    };
    lines.push(kv("当前模型", model, p));
    lines.push(kv("模型目录", catalog_info, p));
    lines.push(kv("远端会话", format!("{} 个", app.dsh_sessions.len()), p));
    let active = match (&app.dsh_active_session, &app.dsh_title) {
        (Some(id), Some(title)) => format!("{title}（{}）", crate::model::short_id(id)),
        (Some(id), None) => crate::model::short_id(id),
        (None, _) => "尚未创建（发送首条消息时创建）".to_string(),
    };
    lines.push(kv("当前会话", active, p));
    let run_info = format!(
        "{} · cursor {} · 队列 {}{}",
        if app.dsh_run_state.running { "回合运行中" } else { "空闲" },
        app.dsh_run_state.cursor,
        app.dsh_run_state.queue_len,
        if app.dsh_loading_session { " · 正在载入会话…" } else { "" }
    );
    lines.push(kv("运行状态", run_info, p));
    if !app.dsh_run_state.pending_input.is_empty() {
        lines.extend(wrapped_line(
            "DSH 正在等待审批/输入：请在 DSH Web 中处理，或回到对话按 Esc 取消本次回合（MT 会调用 session/cancel）。",
            width, "⚠ ", "  ", Style::default().fg(p.accent2).bg(p.panel), Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(c) = &app.dsh_catalog {
        for failure in &c.failures {
            for line in wrap_line(&format!("模型目录警告：{failure}"), width) {
                lines.push(Line::from(Span::styled(line, Style::default().fg(p.accent2).bg(p.panel))));
            }
        }
    }
    lines.push(Line::from(""));
    lines.extend(wrapped_line(
        "连接方式：GET /connect?token=<API 令牌> 换取签名 API Cookie；后续请求发往 /api/session/* Remote。若在线部署在反向代理后启用了 HTTP Basic Auth，MT 会在每个请求附带用户名/密码。审批、问卷等交互式卡片目前仍需在 DSH Web 中处理。",
        width, "ⓘ ", "  ", Style::default().fg(p.muted).bg(p.panel), Style::default().fg(p.muted).bg(p.panel),
    ));
    if app.dsh_account.is_none() {
        lines.push(Line::from(Span::styled(
            "尚未登录：按 L 打开登录表单，填写服务器地址、用户名/密码（可选）与 API 令牌。",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = footer_keys(
        &[
            ("R", "重新连接"),
            ("L", "登录/切换账号"),
            ("O", "退出登录"),
            ("S", "刷新会话"),
            ("N", "新建会话"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}
