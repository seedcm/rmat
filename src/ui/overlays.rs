//! 弹层绘制：帮助、在线 DSH 登录、Strata 控制台、会话、模型与 DSH 连接面板。

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::span_width;
use crate::app::{App, COMMANDS, DshConnStatus, LoginField, PickerEntry};
use crate::config::{BackendKind, ProviderKind, is_loopback_url, parse_login_target};
use crate::model::{Message, Role};
use crate::providers::BalanceStatus;
use crate::strata::StrataLifecycle;
use crate::theme::Palette;
use crate::util::{format_amount, human_tokens, plain_title, spinner_frame, truncate_display, wrap_line};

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
        "MT (AI-TUI) · 本地优先的终端 AI 工作台：本地 Strata + 在线 DSH + 自定义模型",
        Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
    )));

    help_section(&mut lines, "输入与发送", p);
    help_pair(&mut lines, "Enter", "发送消息；在命令菜单中执行选中命令", p);
    help_pair(&mut lines, "Shift+Enter / Ctrl+J", "插入换行（Alt+Enter 亦可）", p);
    help_pair(&mut lines, "Tab", "补全 / 命令；↑↓ 在命令菜单或输入历史中移动", p);
    help_pair(&mut lines, "Esc", "取消当前生成 → 关闭弹层 → 清空输入（按序优先）", p);
    help_pair(&mut lines, "Ctrl+C", "生成中=取消；有输入=清空；空输入连按两次=退出", p);
    help_pair(&mut lines, "Ctrl+Q / Ctrl+D", "立即退出 MT（Ctrl+D 仅在空闲空输入时）", p);
    help_pair(&mut lines, "Ctrl+N", "新建当前后端的会话", p);
    help_pair(&mut lines, "Ctrl+U / K / W", "删除到行首 / 行尾 / 前一个词", p);
    help_pair(&mut lines, "Ctrl+A / E · Home / End", "行首 / 行尾（逻辑行）", p);
    help_pair(&mut lines, "Ctrl+← / Ctrl+→", "按词移动光标", p);
    help_pair(&mut lines, "PgUp / PgDn", "滚动左侧「执行过程与结果」窗格（±10 行）", p);
    help_pair(&mut lines, "Ctrl+PgUp / PgDn", "滚动右侧「思考过程」窗格（±10 行）", p);
    help_pair(&mut lines, "Ctrl+Home / End", "左侧回到顶部 / 底部；Alt+Home / End 操作右侧", p);

    help_section(&mut lines, "功能键", p);
    help_pair(&mut lines, "F1 或 ?", "打开本帮助", p);
    help_pair(&mut lines, "F2 或 /mode", "后端与模型提供方选择（Strata / DSH / 自定义在线与本地模型）", p);
    help_pair(&mut lines, "F3", "历史聊天记录：左侧列表 + 右侧内容预览，Enter 打开", p);
    help_pair(&mut lines, "F4", "Strata 本地控制台（S 启动 / X 停止 / R 重启 / V 校验 / P 刷新）", p);
    help_pair(&mut lines, "F5", "模型选择器；在线 DSH 模型可用 ←→ / Tab 切换思考档位", p);
    help_pair(&mut lines, "F6", "在线 DSH 连接面板（未登录时打开登录表单）", p);
    help_pair(&mut lines, "F7", "模型参数设置（自动按硬件推荐 / 手动调整 / A 重新自动检测）", p);
    help_pair(&mut lines, "F8", "用量与余额：本会话 token、历史累计与在线模型余额", p);
    help_pair(&mut lines, "Ctrl+B / O / L / P", "侧栏 / 思考过程窗格 / 重绘屏幕 / 命令菜单", p);

    help_section(&mut lines, "斜杠命令", p);
    for cmd in COMMANDS {
        let usage = truncate_display(cmd.usage, 24);
        let pad = 26usize.saturating_sub(UnicodeWidthStr::width(usage.as_str()));
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {usage}{}", " ".repeat(pad)),
                Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
            ),
            Span::styled(cmd.desc.to_string(), Style::default().fg(p.text).bg(p.panel)),
        ]));
    }

    help_section(&mut lines, "模型参数与用量", p);
    for text in [
        "• 启动时 MT 自动探测 GPU 显存（nvidia-smi）、内存（/proc/meminfo）与 CPU 线程数，按硬件档位推荐上下文预算、最大输出、温度、top_p 与 top_k。",
        "• 自动参数在启动完成后写入 config.toml；在 F7 参数面板中手动修改任意一项即切换为手动模式，按 A 可重新自动检测。",
        "• 温度 / top_p / max_tokens 适用于本地 Strata 与所有自定义 OpenAI 兼容提供方；top_k、思考强度与思考预算仅发送给本地 Strata。",
        "• 历史消息会按上下文预算自动裁剪（保留最近对话），预算也会参考服务端/模型报告的上下文上限。",
        "• F8 用量与余额：显示本会话 token（输入/输出/缓存）、本地历史累计，以及在线 DSH 账号（DeepSeek Platform 钱包）或在线提供方（DeepSeek /user/balance 或自定义 balance_url）的余额。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "在线 DSH 与自定义模型提供方", p);
    for text in [
        "• 在线 DSH 登录：地址 + 用户名/密码（HTTP Basic Auth，可选）+ API 令牌（DSH Web Token）。MT 以 /connect 换取 Cookie 后调用 /api/session/*。",
        "• 自定义在线模型（DeepSeek API、OpenAI、OpenRouter 等）：在 config.toml 的 [[providers]] 中配置 id/kind/base_url/api_key_env/models 等；F2 选择或按 R 重新探测。",
        "• 自定义本地模型（Ollama :11434、LM Studio :1234、vLLM :8000、llama.cpp :8080）会被自动探测，也可在 [[providers]] 中手动添加。",
        "• 在线的 DSH 与模型提供方提供 F8 余额查询；本地模型不产生费用。",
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
    let count = app.history_entries.iter().filter(|e| !e.is_new).count();
    let title = format!("历史聊天记录 · 共 {count} 条 · Enter 打开");
    let modal = draw_modal(frame, p, 124, 32, &title, p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let list_w = (((width as u32) * 42) / 100).clamp(34, 54) as usize;
    let preview_w = width.saturating_sub(list_w + 2);
    let list_rect = Rect::new(inner.x, inner.y, list_w as u16, content_h as u16);
    let sep_x = inner.x + list_w as u16;
    let preview_rect = Rect::new(sep_x + 2, inner.y, preview_w as u16, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if app.history_entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("暂无历史记录。", Style::default().fg(p.muted).bg(p.panel))),
            list_rect,
        );
    } else {
        let len = app.history_entries.len();
        let sel = app.history_selected.min(len - 1);
        let visible = (content_h / 2).max(1);
        let mut start = app.history_scroll.min(len - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.history_scroll = start;

        let mut left_lines: Vec<Line<'static>> = Vec::new();
        for (idx, entry) in app.history_entries.iter().enumerate().skip(start).take(visible) {
            let selected = idx == sel;
            let base_bg = if selected { p.panel_alt } else { p.panel };
            let marker_color = if selected { p.accent } else { p.border };
            let marker = Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker_color).bg(base_bg).add_modifier(Modifier::BOLD),
            );
            // 第一行：后端色点 + 标题
            let mut first: Vec<Span<'static>> = vec![marker];
            if entry.is_new {
                first.push(Span::styled(
                    "＋ ",
                    Style::default().fg(p.accent).bg(base_bg).add_modifier(Modifier::BOLD),
                ));
                first.push(Span::styled(
                    truncate_display(entry.title.trim_start_matches("＋ "), list_w.saturating_sub(4)),
                    Style::default()
                        .fg(if selected { p.accent } else { p.text })
                        .bg(base_bg)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                let bcolor = backend_color(&entry.backend, p);
                first.push(Span::styled("● ", Style::default().fg(bcolor).bg(base_bg)));
                if entry.current {
                    first.push(Span::styled(
                        "▸ ",
                        Style::default().fg(p.green).bg(base_bg).add_modifier(Modifier::BOLD),
                    ));
                }
                let title_w = list_w.saturating_sub(if entry.current { 7 } else { 5 });
                first.push(Span::styled(
                    truncate_display(&plain_title(&entry.title), title_w),
                    Style::default().fg(p.text).bg(base_bg).add_modifier(Modifier::BOLD),
                ));
            }
            fill_row_bg(&mut first, list_w, base_bg);
            left_lines.push(Line::from(first));
            // 第二行：详情
            let mut second = vec![
                Span::styled("   ", Style::default().bg(base_bg)),
                Span::styled(
                    truncate_display(&entry.detail, list_w.saturating_sub(4)),
                    Style::default().fg(p.muted).bg(base_bg),
                ),
            ];
            fill_row_bg(&mut second, list_w, base_bg);
            left_lines.push(Line::from(second));
        }
        render_window(frame, list_rect, left_lines, p);
    }

    // 分隔线
    for row in 0..content_h {
        frame.render_widget(
            Paragraph::new(Span::styled("│", Style::default().fg(p.border).bg(p.panel))),
            Rect::new(sep_x, inner.y + row as u16, 1, 1),
        );
    }

    // 右侧预览
    if let Some(entry) = app.history_entries.get(app.history_selected).cloned() {
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {} ", if entry.is_new { "新建会话" } else { "历史会话" }),
                Style::default().fg(p.bg).bg(backend_color(&entry.backend, p)).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", plain_title(&entry.title)),
                Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
            ),
        ]));
        for part in wrap_line(&entry.detail, preview_w) {
            lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
        }
        lines.push(Line::from(""));
        if entry.is_new {
            lines.extend(wrapped_line(
                "按 Enter 或 N 新建当前后端的会话；已有历史会保留在左侧列表中，可随时选择查看。",
                preview_w,
                "",
                "",
                Style::default().fg(p.muted).bg(p.panel),
                Style::default(),
            ));
        } else if entry.remote_only {
            if app.dsh_client.is_some() && matches!(app.dsh_status, DshConnStatus::Connected) {
                lines.extend(wrapped_line(
                    "该远端会话尚未缓存到本地。按 Enter 从在线 DSH 载入最近消息并打开。",
                    preview_w,
                    "",
                    "",
                    Style::default().fg(p.accent).bg(p.panel),
                    Style::default(),
                ));
            } else {
                lines.extend(wrapped_line(
                    "该远端会话尚未缓存到本地，当前未连接在线 DSH。登录后可按 Enter 从远端载入查看。",
                    preview_w,
                    "",
                    "",
                    Style::default().fg(p.accent2).bg(p.panel),
                    Style::default(),
                ));
            }
        } else {
            let compact = build_preview_lines(&entry.messages, preview_w, p);
            if compact.is_empty() {
                lines.push(Line::from(Span::styled(
                    "（没有可显示的文本内容）",
                    Style::default().fg(p.muted).bg(p.panel),
                )));
            } else {
                lines.extend(compact);
            }
        }
        let h = preview_rect.height as usize;
        let max_scroll = lines.len().saturating_sub(h);
        if app.history_preview_scroll > max_scroll {
            app.history_preview_scroll = max_scroll;
        }
        let top = app.history_preview_scroll.min(max_scroll);
        let window: Vec<Line<'static>> = lines.into_iter().skip(top).take(h).collect();
        frame.render_widget(
            Paragraph::new(Text::from(window)).style(Style::default().bg(p.panel)),
            preview_rect,
        );
    }

    let footer = footer_keys(
        &[
            ("↑↓", "选择"),
            ("PgUp/PgDn", "预览"),
            ("Enter", "打开/新建"),
            ("N", "新建"),
            ("R", "刷新"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

fn fill_row_bg(spans: &mut Vec<Span<'static>>, width: usize, bg: Color) {
    let used: usize = spans.iter().map(span_width).sum();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(bg)));
    }
}

fn backend_color(backend: &BackendKind, p: &Palette) -> Color {
    match backend {
        BackendKind::Strata => p.accent,
        BackendKind::Dsh => p.purple,
        BackendKind::Provider(_) => p.accent2,
    }
}

/// 预览用轻量清理：去掉代码围栏、标题 # 与行内 ** 标记。
fn preview_plain_line(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("~~~") {
        return String::new();
    }
    if trimmed.starts_with("```") {
        return String::new();
    }
    let mut line = raw.trim_start();
    if line.starts_with('#') {
        line = line.trim_start_matches('#').trim_start();
    }
    line.replace("**", "")
}

/// 历史记录右侧预览：以紧凑形式显示每轮对话（角色、正文、工具调用、思考摘要）。
fn build_preview_lines(messages: &[Message], width: usize, p: &Palette) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let content_w = width.saturating_sub(2).max(8);
    for (idx, msg) in messages.iter().enumerate() {
        if idx > 0 {
            out.push(Line::from(""));
        }
        match msg.role {
            Role::User => {
                out.push(Line::from(Span::styled(
                    " 你",
                    Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
                )));
                for raw in msg.content.split('\n') {
                    for part in wrap_line(raw, content_w) {
                        out.push(Line::from(vec![
                            Span::styled(
                                "▌ ",
                                Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(part, Style::default().fg(p.text).bg(p.panel)),
                        ]));
                    }
                }
            }
            Role::Assistant => {
                let mut head = vec![Span::styled(
                    " MT",
                    Style::default().fg(p.purple).bg(p.panel).add_modifier(Modifier::BOLD),
                )];
                if let Some(model) = &msg.model
                    && !model.trim().is_empty()
                {
                    head.push(Span::styled(
                        format!(" · {}", truncate_display(model, 28)),
                        Style::default().fg(p.muted).bg(p.panel),
                    ));
                }
                if let Some(stats) = &msg.stats {
                    head.push(Span::styled(
                        format!(" · {} tok", human_tokens(stats.total())),
                        Style::default().fg(p.muted).bg(p.panel),
                    ));
                }
                out.push(Line::from(head));
                if let Some(reasoning) = msg.reasoning.as_deref().filter(|r| !r.trim().is_empty()) {
                    let snippet = truncate_display(reasoning, content_w.saturating_sub(8));
                    out.push(Line::from(Span::styled(
                        format!("⋯ 思考：{snippet}"),
                        Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
                    )));
                }
                for tool in &msg.tool_calls {
                    let line = format!("⚙ {}  {}", tool.name, tool.summary);
                    out.push(Line::from(Span::styled(
                        format!("  {}", truncate_display(&line, content_w)),
                        Style::default().fg(p.accent2).bg(p.panel),
                    )));
                }
                if !msg.content.trim().is_empty() {
                    for raw in msg.content.split('\n') {
                        let cleaned = preview_plain_line(raw);
                        if cleaned.trim().is_empty() {
                            continue;
                        }
                        for part in wrap_line(&cleaned, content_w) {
                            out.push(Line::from(vec![
                                Span::styled("  ", Style::default().bg(p.panel)),
                                Span::styled(part, Style::default().fg(p.text).bg(p.panel)),
                            ]));
                        }
                    }
                }
                if let Some(err) = &msg.error {
                    for part in wrap_line(&format!("⚠ {err}"), content_w) {
                        out.push(Line::from(Span::styled(
                            format!("  {part}"),
                            Style::default()
                                .fg(if err.contains("取消") { p.accent2 } else { p.red })
                                .bg(p.panel),
                        )));
                    }
                }
            }
            Role::System => {
                for raw in msg.content.split('\n') {
                    for part in wrap_line(raw, content_w) {
                        out.push(Line::from(Span::styled(
                            format!("ⓘ {part}"),
                            Style::default().fg(p.muted).bg(p.panel),
                        )));
                    }
                }
            }
        }
    }
    out
}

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
    let title = match &app.backend {
        crate::config::BackendKind::Strata => "选择模型 · 本地 Strata".to_string(),
        crate::config::BackendKind::Dsh => "选择模型 · 在线 DSH".to_string(),
        crate::config::BackendKind::Provider(id) => {
            format!("选择模型 · {}", app.find_provider(id).map(|p| p.name()).unwrap_or_else(|| id.clone()))
        }
    };
    let rows_total = picker_total_rows(&app.picker_entries);
    let wanted_h = if rows_total == 0 { 8 } else { (rows_total as u16 + 3).clamp(8, 30) };
    let modal = draw_modal(frame, p, 94, wanted_h, &title, p.accent);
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
    let footer =
        footer_keys(&[("↑↓", "选择"), ("←→/Tab", "思考档位(DSH)"), ("Enter", "确认"), ("Esc", "取消")], p);
    frame.render_widget(Paragraph::new(footer), footer_rect);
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
            ("R", "重连"),
            ("L", "登录/切换"),
            ("O", "退出登录"),
            ("S", "刷新会话"),
            ("N", "新建会话"),
            ("U", "用量余额"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 模型参数设置 ─────────────────────────────

pub(super) fn draw_params(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 98, 30, "模型参数设置 · 自动/手动", p.accent);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    // 硬件摘要
    let hw_span = if app.hardware_ready {
        Span::styled(
            format!(" {} ", truncate_display(&app.hardware.summary(), width.saturating_sub(10))),
            Style::default().fg(p.bg).bg(p.green).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!(" {} 正在检测硬件（GPU / 内存 / CPU）… ", spinner_frame(app.tick)),
            Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD),
        )
    };
    lines.push(Line::from(vec![
        Span::styled(" 硬件 ", Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::BOLD)),
        hw_span,
    ]));
    if app.hardware_ready {
        for line in
            wrap_line(&format!("推荐依据：{}", crate::hardware::recommendation_reason(&app.hardware)), width)
        {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }
    let mode_span = if app.config.params.auto {
        Span::styled(" ● 自动调参 ", Style::default().fg(p.bg).bg(p.green).add_modifier(Modifier::BOLD))
    } else {
        Span::styled(" ● 手动参数 ", Style::default().fg(p.bg).bg(p.accent2).add_modifier(Modifier::BOLD))
    };
    lines.push(Line::from(vec![
        Span::raw(" "),
        mode_span,
        Span::styled(
            if app.config.params.auto {
                "  启动时按当前硬件推荐；手动修改任意项后自动切换为手动模式"
            } else {
                "  当前值由你手动设置；按 A 可按当前硬件重新自动检测"
            },
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        " 生效范围：本地 Strata 与自定义 OpenAI 兼容提供方；top_k、思考强度与思考预算仅发送给 Strata。在线 DSH 的采样由服务端管理（可在 F5 选择档位）。",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));

    let params = &app.config.params;
    let rows: [(String, String, &str); 8] = [
        (
            "温度 temperature".to_string(),
            format!("{:.2}", params.temperature),
            "0.00–2.00 · 越高越发散；←→ 0.10，PgUp/PgDn 0.50",
        ),
        ("top_p".to_string(), format!("{:.2}", params.top_p), "0.05–1.00 · 核采样；←→ 0.05，PgUp/PgDn 0.20"),
        (
            "top_k".to_string(),
            if params.top_k == 0 { "关闭（0）".to_string() } else { params.top_k.to_string() },
            "0–64 · 0 表示不发送；仅本地 Strata 生效",
        ),
        (
            "最大输出 tokens".to_string(),
            params.max_tokens.to_string(),
            "64–65536 · max_tokens；←→ 128，PgUp/PgDn 1024",
        ),
        (
            "上下文预算".to_string(),
            format!("{} tokens", params.context_budget),
            "1024–524288 · 历史裁剪与 prompt 预算；同时参考服务端上下文上限",
        ),
        (
            "思考强度".to_string(),
            params.effort_label().to_string(),
            "auto / off / low / high / xhigh · ←→ 循环；仅 Strata 发送 reasoning_effort",
        ),
        (
            "思考预算".to_string(),
            if params.reasoning_budget == 0 {
                "不限制（0）".to_string()
            } else {
                format!("{} tokens", params.reasoning_budget)
            },
            "0–65536 · 0 不发送；仅 Strata 发送 reasoning_budget_tokens",
        ),
        (
            "自动调参".to_string(),
            if params.auto { "开启".to_string() } else { "关闭（手动）".to_string() },
            "Enter / Space 切换；按 A 立即按当前硬件推荐覆盖",
        ),
    ];
    for (idx, (label, value, hint)) in rows.iter().enumerate() {
        let selected = idx == app.params_selected;
        let bg = if selected { p.panel_alt } else { p.panel };
        let marker_color = if selected { p.accent } else { p.border };
        let label_style = Style::default()
            .fg(if selected { p.accent } else { p.accent2 })
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let value_style =
            Style::default().fg(if selected { p.text } else { p.green }).bg(bg).add_modifier(Modifier::BOLD);
        let hint_style = Style::default().fg(p.muted).bg(bg);
        let label_w = 20usize;
        let label_shown = truncate_display(label, label_w);
        let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let value_w = 20usize;
        let value_shown = truncate_display(value, value_w);
        let pad2 = value_w.saturating_sub(UnicodeWidthStr::width(value_shown.as_str()));
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker_color).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{label_shown}{}", " ".repeat(pad1)), label_style),
            Span::styled(format!("{value_shown}{}", " ".repeat(pad2)), value_style),
            Span::styled("  ", Style::default().bg(bg)),
        ];
        let used: usize = spans.iter().map(span_width).sum();
        let hint_budget = width.saturating_sub(used);
        spans.push(Span::styled(
            truncate_display(hint, hint_budget),
            hint_style.add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
        ));
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));
    for line in wrap_line(
        "提示：上下文预算 = prompt 与历史消息的 token 估算上限；MT 会保留最近对话并自动裁剪更早的消息，为 max_tokens 预留输出空间。DSH 会话的 token 用量与余额可在 F8 查看。",
        width,
    ) {
        lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = footer_keys(
        &[
            ("↑↓", "选择"),
            ("←→", "调整"),
            ("PgUp/PgDn", "大步"),
            ("A", "自动检测"),
            ("Space", "自动开关"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 用量与余额 ─────────────────────────────

fn token_section(
    lines: &mut Vec<Line<'static>>,
    title: &str,
    totals: &crate::model::TokenTotals,
    p: &Palette,
) {
    lines.push(Line::from(Span::styled(
        format!("▸ {title}"),
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
    if totals.total_tokens == 0 {
        lines.push(Line::from(Span::styled(
            "   尚无可统计的 token 用量",
            Style::default().fg(p.muted).bg(p.panel),
        )));
        return;
    }
    let uncached = totals
        .prompt_tokens
        .saturating_sub(totals.cache_read_tokens)
        .saturating_sub(totals.cache_write_tokens);
    let human = if totals.total_tokens >= 1000 {
        format!("（{}）", human_tokens(totals.total_tokens))
    } else {
        String::new()
    };
    lines.push(Line::from(vec![
        Span::styled("   总计 ", Style::default().fg(p.muted).bg(p.panel)),
        Span::styled(
            format!("{} tok", totals.total_tokens),
            Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        Span::styled(human, Style::default().fg(p.muted).bg(p.panel)),
    ]));
    lines.push(Line::from(Span::styled(
        format!(
            "   输入 {} tok = 未缓存 {} + 缓存读 {} + 缓存写 {}；输出 {} tok",
            totals.prompt_tokens,
            uncached,
            totals.cache_read_tokens,
            totals.cache_write_tokens,
            totals.completion_tokens
        ),
        Style::default().fg(p.text).bg(p.panel),
    )));
    if totals.prompt_tokens > 0 && totals.cache_read_tokens > 0 {
        lines.push(Line::from(Span::styled(
            format!(
                "   缓存命中率 {:.1}%",
                totals.cache_read_tokens as f64 / totals.prompt_tokens as f64 * 100.0
            ),
            Style::default().fg(p.green).bg(p.panel),
        )));
    }
}

pub(super) fn draw_usage(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 102, 31, "用量与余额 · Token 消耗", p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    let badge_color = match &app.backend {
        BackendKind::Strata => p.accent,
        BackendKind::Dsh => p.purple,
        BackendKind::Provider(_) => p.accent2,
    };
    lines.push(Line::from(vec![
        Span::styled(
            format!(" {} ", app.backend_display_name()),
            Style::default().fg(p.bg).bg(badge_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {}  ·  {}", app.active_model_label(), app.active_title()),
            Style::default().fg(p.text).bg(p.panel),
        ),
    ]));
    lines.push(Line::from(""));

    // 1) 当前会话 token
    let session = app.session_token_totals();
    let session_title = match &app.backend {
        BackendKind::Dsh => "当前在线会话 Token 消耗（优先取 DSH 会话累计，缺省按已载入消息求和）",
        BackendKind::Strata => "当前本地会话 Token 消耗（按本机保存的消息统计）",
        BackendKind::Provider(_) => "当前提供方会话 Token 消耗（按本机保存的消息统计）",
    };
    token_section(&mut lines, session_title, &session, p);
    lines.push(Line::from(""));

    // 2) 历史累计
    let backend_key = app.backend.key();
    let cached = app.cached_backend_token_totals(&backend_key);
    let cached_count = app.local_sessions.iter().filter(|m| m.backend == backend_key).count();
    token_section(&mut lines, &format!("本地缓存历史累计（{cached_count} 个会话）"), &cached, p);
    if matches!(app.backend, BackendKind::Dsh)
        && let Some(remote) = app.dsh_remote_token_totals()
    {
        token_section(
            &mut lines,
            &format!("远端 DSH 会话累计（列表可见 {} 个会话）", app.dsh_sessions.len()),
            &remote,
            p,
        );
    }
    lines.push(Line::from(""));

    // 3) 在线余额
    lines.push(Line::from(Span::styled(
        "▸ 在线余额",
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
    match &app.backend {
        BackendKind::Strata => {
            lines.push(Line::from(Span::styled(
                "   本地 Strata 推理不产生在线费用与账户余额；如需查看在线模型余额，请用 F2 切换到在线 DSH 或在线模型提供方。",
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
        BackendKind::Dsh => {
            let mut dsh_lines = dsh_balance_lines(app, p, width);
            lines.append(&mut dsh_lines);
        }
        BackendKind::Provider(id) => {
            let mut plines = provider_balance_lines(app, id, p, width);
            lines.append(&mut plines);
        }
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(&[("R", "刷新用量与余额"), ("Esc", "关闭")], p)),
        footer_rect,
    );
}

fn dsh_balance_lines(app: &App, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    if app.dsh_client.is_none() || !matches!(app.dsh_status, DshConnStatus::Connected) {
        out.push(Line::from(Span::styled(
            "   在线 DSH 尚未连接：登录并连接后可查询 DSH 主机账号（DeepSeek Platform）的资料与余额。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
        return out;
    }
    if app.dsh_account_loading {
        out.push(Line::from(Span::styled(
            format!(
                "   {} 正在通过 DSH 查询账号资料与余额（account/getState · getProfile · getBalance）…",
                spinner_frame(app.tick)
            ),
            Style::default().fg(p.accent).bg(p.panel),
        )));
        return out;
    }
    let info = &app.dsh_account_info;
    if info.signed_in {
        let identity = match (&info.profile_name, &info.contact) {
            (Some(name), Some(contact)) => format!("{name} · {contact}"),
            (Some(name), None) => name.clone(),
            (None, Some(contact)) => format!("{contact}（未设置昵称）"),
            (None, None) => "已登录（未读取到昵称/联系方式）".to_string(),
        };
        out.push(Line::from(Span::styled(
            format!("   账号：{identity}"),
            Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        let mut any_wallet = false;
        for label in ["充值钱包", "赠送钱包"] {
            let wallets = if label == "充值钱包" { &info.normal_wallets } else { &info.bonus_wallets };
            for w in wallets {
                any_wallet = true;
                out.push(Line::from(Span::styled(
                    format!("   {label}：{} {}", format_amount(&w.balance), w.currency),
                    Style::default().fg(if label == "充值钱包" { p.green } else { p.accent2 }).bg(p.panel),
                )));
            }
        }
        if !any_wallet {
            out.push(Line::from(Span::styled(
                "   （未返回钱包余额）",
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
        if let Some(url) = &info.usage_url {
            out.push(Line::from(Span::styled(
                format!("   用量明细：{url}"),
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
        if let Some(url) = &info.topup_url {
            out.push(Line::from(Span::styled(
                format!("   充值入口：{url}"),
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
    }
    if let Some(note) = &info.note {
        for line in wrapped_line(
            note,
            width,
            "   ⚠ ",
            "     ",
            Style::default().fg(p.accent2).bg(p.panel),
            Style::default().fg(p.accent2).bg(p.panel),
        ) {
            out.push(line);
        }
    }
    if !info.signed_in && info.note.is_none() {
        out.push(Line::from(Span::styled(
            "   按 R 刷新 DSH 账号状态与余额。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    out.push(Line::from(Span::styled(
        "   余额来自在线 DSH 主机所登录的 DeepSeek 账号（DSH account/* Remote）；若 DSH 仅配置了 API Key，则无法读取账号钱包。",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    out
}

fn provider_balance_lines(app: &App, id: &str, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let Some(provider) = app.find_provider(id) else {
        out.push(Line::from(Span::styled(
            format!("   模型提供方 {id} 当前不可用。"),
            Style::default().fg(p.red).bg(p.panel),
        )));
        return out;
    };
    if provider.config.kind == ProviderKind::Local {
        out.push(Line::from(Span::styled(
            format!("   本地模型提供方 {} 不产生在线余额与费用。", provider.name()),
            Style::default().fg(p.muted).bg(p.panel),
        )));
        return out;
    }
    out.push(Line::from(Span::styled(
        format!(
            "   {} · {} · API key {}",
            provider.name(),
            provider.config.base_url,
            provider.config.masked_api_key()
        ),
        Style::default().fg(p.text).bg(p.panel),
    )));
    let source = crate::providers::balance_url_for(&provider.config);
    match source {
        Some(url) => out.push(Line::from(Span::styled(
            format!("   余额接口：{url}"),
            Style::default().fg(p.muted).bg(p.panel),
        ))),
        None => out.push(Line::from(Span::styled(
            "   未配置 balance_url；DeepSeek 官方地址（api.deepseek.com）会自动查询 /user/balance。",
            Style::default().fg(p.muted).bg(p.panel),
        ))),
    }
    match app.provider_balances.get(id) {
        Some(BalanceStatus::Loading) => out.push(Line::from(Span::styled(
            format!("   {} 正在查询在线余额…", spinner_frame(app.tick)),
            Style::default().fg(p.accent).bg(p.panel),
        ))),
        Some(BalanceStatus::Ready(wallets)) => {
            for w in wallets {
                if let Some(available) = w.is_available {
                    out.push(Line::from(Span::styled(
                        format!("   账户可用状态：{}", if available { "可用" } else { "不可用 / 余额不足" }),
                        Style::default().fg(if available { p.green } else { p.red }).bg(p.panel),
                    )));
                }
                out.push(Line::from(Span::styled(
                    format!("   总余额：{} {}", format_amount(&w.total), w.currency),
                    Style::default().fg(p.green).bg(p.panel).add_modifier(Modifier::BOLD),
                )));
                if w.granted.is_some() || w.topped_up.is_some() {
                    out.push(Line::from(Span::styled(
                        format!(
                            "   充值余额 {} · 赠送余额 {}",
                            w.topped_up.as_deref().map(format_amount).unwrap_or_else(|| "—".to_string()),
                            w.granted.as_deref().map(format_amount).unwrap_or_else(|| "—".to_string())
                        ),
                        Style::default().fg(p.muted).bg(p.panel),
                    )));
                }
            }
        }
        Some(BalanceStatus::Unsupported(msg)) => {
            for line in wrapped_line(
                msg,
                width,
                "   ⓘ ",
                "     ",
                Style::default().fg(p.muted).bg(p.panel),
                Style::default().fg(p.muted).bg(p.panel),
            ) {
                out.push(line);
            }
        }
        Some(BalanceStatus::Error(msg)) => {
            for line in wrapped_line(
                msg,
                width,
                "   ✖ ",
                "     ",
                Style::default().fg(p.red).bg(p.panel),
                Style::default().fg(p.red).bg(p.panel),
            ) {
                out.push(line);
            }
        }
        _ => out.push(Line::from(Span::styled(
            "   尚未查询余额：按 R 刷新。",
            Style::default().fg(p.muted).bg(p.panel),
        ))),
    }
    out.push(Line::from(Span::styled(
        "   余额来自提供方的官方接口；Token 消耗在本机按每次响应返回的 usage 统计。",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    out
}

// ───────────────────────────── 后端与模型提供方选择 ─────────────────────────────

pub(super) fn draw_backends(frame: &mut Frame, app: &mut App, p: &Palette) {
    let entries_len = app.backend_entries.len().max(1);
    let wanted_h = (1 + entries_len as u16 * 2 + 3).clamp(12, 32);
    let modal = draw_modal(frame, p, 104, wanted_h, "后端与模型提供方 · F2", p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let header_h = 1usize;
    let list_h = content_h.saturating_sub(header_h);
    let header_rect = Rect::new(inner.x, inner.y, inner.width, header_h as u16);
    let list_rect = Rect::new(inner.x, inner.y + header_h as u16, inner.width, list_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "选择后端 / 模型提供方 · 自定义模型见 config.toml 的 [[providers]] · 常见本地服务自动探测",
            Style::default().fg(p.muted).bg(p.panel),
        )),
        header_rect,
    );

    if app.backend_entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("没有可用的后端。", Style::default().fg(p.muted).bg(p.panel))),
            list_rect,
        );
    } else {
        let len = app.backend_entries.len();
        let sel = app.backend_selected.min(len - 1);
        let visible = (list_h / 2).max(1);
        let mut start = app.backend_scroll.min(len - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.backend_scroll = start;
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (idx, entry) in app.backend_entries.iter().enumerate().skip(start).take(visible) {
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let accent = match &entry.kind {
                BackendKind::Strata => p.accent,
                BackendKind::Dsh => p.purple,
                BackendKind::Provider(id) => match app.find_provider(id) {
                    Some(pr) if pr.config.kind == ProviderKind::Online => p.accent2,
                    _ => p.green,
                },
            };
            let mut first = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("◆ ", Style::default().fg(accent).bg(bg).add_modifier(Modifier::BOLD)),
                Span::styled(
                    truncate_display(&entry.title, width.saturating_sub(16)),
                    Style::default().fg(p.text).bg(bg).add_modifier(Modifier::BOLD),
                ),
            ];
            if entry.current {
                first.push(Span::styled(
                    "  ● 当前",
                    Style::default().fg(p.green).bg(bg).add_modifier(Modifier::BOLD),
                ));
            }
            fill_row_bg(&mut first, width, bg);
            lines.push(Line::from(first));
            let mut second = vec![
                Span::styled("    ", Style::default().bg(bg)),
                Span::styled(
                    truncate_display(&entry.detail, width.saturating_sub(5)),
                    Style::default().fg(p.muted).bg(bg),
                ),
            ];
            fill_row_bg(&mut second, width, bg);
            lines.push(Line::from(second));
        }
        render_window(frame, list_rect, lines, p);
    }

    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓", "选择"), ("Enter", "切换"), ("R", "重新探测"), ("Esc", "关闭")],
            p,
        )),
        footer_rect,
    );
}
