//! 弹层绘制：帮助、在线 DSH 登录、Strata 控制台、会话、模型与 DSH 连接面板。

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::span_width;
use crate::app::{
    App, BackendAction, BackendEntry, COMMANDS, ConfirmMode, DeepSeekAccountCheckState, DshConnStatus,
    HistoryDeleteTarget, LoginField, ModelRowAction, PickerEntry, ServiceRowAction, ServiceTarget,
    ServicesLevel, ServicesTab, format_bytes,
};
use crate::config::{
    BackendKind, ProviderKind, format_clock_secs, format_duration_ms, format_timestamp_secs, is_loopback_url,
    now_millis, parse_login_target,
};
use crate::model::{AttachmentKind, Message, Role, ToolCallInfo, ToolCallStatus, request_timing};
use crate::providers::BalanceStatus;
use crate::strata::StrataLifecycle;
use crate::theme::{Palette, ThemeKind};
use crate::util::{
    byte_index, display_fit, format_amount, human_tokens, plain_title, relative_time, spinner_frame,
    truncate_display, truncate_path, wrap_line,
};

struct Modal {
    inner: Rect,
}

fn draw_modal(frame: &mut Frame, p: &Palette, width: u16, height: u16, title: &str, accent: Color) -> Modal {
    let full = frame.area();
    let max_w = full.width.saturating_sub(4).max(24).min(full.width);
    let max_h = full.height.saturating_sub(2).max(6).min(full.height);
    // 宽屏/全屏时按可用宽度放大弹层，让更多文本完整显示；小窗口仍按设定宽度并自动切断。
    let extra = full.width.saturating_sub(120).saturating_mul(3) / 4;
    let desired = width.saturating_add(extra.min(140));
    let w = desired.min(max_w).max(24).min(full.width);
    let extra_h = if height >= 20 { full.height.saturating_sub(36).saturating_mul(2) / 3 } else { 0 };
    let desired_h = height.saturating_add(extra_h.min(24));
    let h = desired_h.min(max_h).max(6).min(full.height);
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
            format!(" {} ", display_fit(title, w.saturating_sub(4) as usize)),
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

pub(super) fn draw_new_session_setup(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal =
        draw_modal(frame, p, 104, 20, "新会话 · 保存位置设置（会话名称 / 项目地址 / 文件夹）", p.accent);
    let inner = modal.inner;
    if inner.height < 10 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let Some(state) = app.new_session_setup.as_ref() else {
        return;
    };
    let mut lines: Vec<Line<'static>> = vec![
        Line::from(Span::styled(
            "确认后在项目地址/文件夹下自动创建 PRJ（模型产物）与 UD（聊天与执行记录），并设为当前会话保存位置。",
            Style::default().fg(p.muted).bg(p.panel),
        )),
        Line::from(Span::styled(
            "  PRJ/：模型产生的所有文件、资料、信息（本地模型工具与在线 DSH 工作目录均指向此目录）",
            Style::default().fg(p.accent2).bg(p.panel),
        )),
        Line::from(Span::styled(
            "  UD/：完整聊天记录、执行结果、思考过程（中英文原文完整保留）、工具调用参数/输出/状态（Markdown+JSON）",
            Style::default().fg(p.accent2).bg(p.panel),
        )),
        Line::from(""),
    ];
    let label_w = 12usize;
    let fields: [(&str, &str, &crate::input::InputEditor); 3] = [
        ("会话名称", "✓", &state.name),
        ("项目地址", "~/abs/rel", &state.project),
        ("文件夹", ". 或子目录", &state.folder),
    ];
    for (idx, (label, hint, editor)) in fields.iter().enumerate() {
        let selected = idx == state.focus;
        let bg = if selected { p.panel_alt } else { p.panel };
        let label_shown = display_fit(label, label_w);
        let pad = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let with_cursor = editor_with_cursor(editor);
        let max_w = width.saturating_sub(label_w + 3);
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default()
                    .fg(if selected { p.accent } else { p.border })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label_shown}{}", " ".repeat(pad)),
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(display_fit(&with_cursor, max_w), Style::default().fg(p.text).bg(bg)),
            Span::styled(format!("  {hint}"), Style::default().fg(p.muted).bg(bg)),
        ];
        let used: usize = spans.iter().map(span_width).sum();
        if used < width {
            spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(bg)));
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "文件夹：项目地址下的相对子目录（留空或 . 表示项目地址本身）；例：地址 /work + 文件夹 demo → /work/demo/PRJ 与 /work/demo/UD",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    let project = state.project.text.trim();
    let folder = state.folder.text.trim().trim_matches(|c| c == '"' || c == '\'');
    let preview = if project.is_empty() {
        "（请输入项目地址）".to_string()
    } else if folder.is_empty() || folder == "." {
        project.trim_end_matches('/').to_string()
    } else {
        format!("{}/{}", project.trim_end_matches('/'), folder.trim_matches('/'))
    };
    lines.push(Line::from(vec![
        Span::styled("保存位置：", Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD)),
        Span::styled(
            display_fit(&format!("{preview}/PRJ 与 {preview}/UD"), width.saturating_sub(10)),
            Style::default().fg(p.green).bg(p.panel),
        ),
    ]));
    if let Some(err) = &state.error {
        lines.push(Line::from(Span::styled(
            format!("错误：{err}"),
            Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(""));
    }
    render_window(frame, content_rect, lines, p);
    let footer = footer_keys(&[("Tab/↑↓", "切换字段"), ("Enter", "确认创建 PRJ/UD"), ("Esc", "取消")], p);
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

pub(super) fn draw_help(frame: &mut Frame, app: &mut App, p: &Palette) {
    let en = app.is_english();
    let title = if en { "Help · Shortcuts & Commands" } else { "帮助 · 快捷键与命令" };
    let modal = draw_modal(frame, p, 100, 38, title, p.accent);
    let inner = modal.inner;
    if inner.height < 3 || inner.width < 20 {
        return;
    }
    let content_h = inner.height.saturating_sub(1) as usize;
    let lines = help_lines(app, p, inner.width as usize);
    let max_scroll = lines.len().saturating_sub(content_h);
    let scroll = app.help_scroll.min(max_scroll);
    app.help_scroll = scroll;
    let window: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(content_h).collect();
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.panel)), content_rect);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(if en {
            footer_keys(&[("↑↓", "Scroll"), ("Esc", "Close")], p)
        } else {
            footer_keys(&[("↑↓", "滚动"), ("Esc", "关闭")], p)
        }),
        footer_rect,
    );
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
    let shown = display_fit(key, key_w);
    let pad = key_w.saturating_sub(UnicodeWidthStr::width(shown.as_str()));
    lines.push(Line::from(vec![
        Span::styled(
            format!("  {shown}{}", " ".repeat(pad)),
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        Span::styled(desc.to_string(), Style::default().fg(p.text).bg(p.panel)),
    ]));
}
fn help_lines(app: &App, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        "RMAT (RUST-MY-AI-TUI) · 本地优先的终端 AI 工作台：本地 Strata + 在线 DSH + 自定义模型",
        Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
    )));

    help_section(&mut lines, "输入与发送", p);
    help_pair(&mut lines, "Enter", "发送消息；生成中或队列非空时自动加入排队；命令菜单中执行选中命令", p);
    help_pair(&mut lines, "Shift+Enter / Ctrl+J", "插入换行（多行输入；Alt+Enter 改为输入框全屏/复原）", p);
    help_pair(
        &mut lines,
        "Alt+Enter",
        "输入框全屏 / 复原（主界面）：全屏输入框铺满终端并保留底部状态栏；右侧滚动条、鼠标滚轮/PgUp/PgDn 滚动、鼠标点击/拖动滚动条；全屏/复原保留已输入文本与光标，状态提示与欢迎页同步显示",
        p,
    );
    help_pair(
        &mut lines,
        "Tab",
        "输入框补全 / 命令菜单；系统命令行补全系统命令与文件/目录路径（支持中文路径）",
        p,
    );
    help_pair(&mut lines, "Esc", "取消当前生成 → 关闭弹层 → 清空输入（按序优先）", p);
    help_pair(&mut lines, "Ctrl+C", "生成中=取消当前生成并暂停队列；有输入=清空；空闲不再退出", p);
    help_pair(
        &mut lines,
        "Ctrl+Q / Ctrl+D",
        "退出快捷键已禁用（Ctrl+D 仅删除光标处字符）；请使用 /quit 退出",
        p,
    );
    help_pair(
        &mut lines,
        "/quit（命令行）",
        "唯一退出方式：空闲直接退出；模型运行/队列非空时弹出确认（停止模型并退出 / 直接退出 / 取消）",
        p,
    );
    help_pair(
        &mut lines,
        "Ctrl+N / /new",
        "新建当前后端会话后弹出保存位置面板：会话名称 / 项目地址 / 文件夹（自动创建 PRJ/UD；Esc 取消保留空白会话）",
        p,
    );
    help_pair(&mut lines, "Ctrl+U / K / W", "删除到行首 / 行尾 / 前一个词", p);
    help_pair(&mut lines, "Ctrl+A / E · Home / End", "行首 / 行尾（逻辑行）", p);
    help_pair(
        &mut lines,
        "Shift+← / Shift+→",
        "已取消：不切换焦点，也不移动输入框光标（窗格聚焦请用 Alt+1/2/3/4 或点击）",
        p,
    );
    help_pair(
        &mut lines,
        "↑ / ↓（焦点在窗格时）",
        "结果滚动（±3 行）；思考/工具逐项移动选择光标（Enter 详情）；输入框只移动单段/多段内容光标（不切换历史/菜单）；系统终端方向键交给 Shell",
        p,
    );
    help_pair(
        &mut lines,
        "Shift+↑ / Shift+↓",
        "历史输入记录列表（仅用户输入文本，不含命令）/ 所有命令定义列表（Enter 复制到输入框 / 执行命令）",
        p,
    );
    help_pair(
        &mut lines,
        "Alt+1 / Alt+2 / Alt+3 / Alt+4",
        "开关：第一次聚焦并纵向展开 执行过程与结果 / 思考过程 / 模型调用工具 / 系统命令行，再按一次收起回到输入框（Alt+4 可打开/关闭系统命令行；可在 [ui.pane_shortcuts] 配置；Shift+数字不移动焦点）",
        p,
    );
    help_pair(
        &mut lines,
        "Ctrl+Tab / Ctrl+Shift+Tab · Alt+. / Alt+,",
        "随时切换活动模型（也可用 Alt+] 下一个）：切换后会话显示该模型自己的项目、会话与记录；后台模型继续运行，顶部模型状态右侧模型列表显示所有已连接/运行中模型",
        p,
    );
    help_pair(
        &mut lines,
        "F1..F12 · Alt+` · Alt+H 等",
        "单功能快捷键均为开关：按一次打开、再按一次关闭；Esc 关闭当前弹层（所有面板均可 ESC 关闭；Alt+4 为系统命令行开关）",
        p,
    );
    help_pair(
        &mut lines,
        "↑ / ↓（思考 / 工具窗口焦点）",
        "在思考项 / 工具调用项之间移动选择光标；Enter 打开选中项的详细信息弹窗（Esc 关闭）",
        p,
    );
    help_pair(&mut lines, "PgUp / PgDn", "滚动左侧「执行过程与结果」窗格（±10 行）", p);
    help_pair(&mut lines, "Ctrl+PgUp / PgDn", "滚动右侧「思考过程」窗格（±10 行）", p);
    help_pair(
        &mut lines,
        "Alt+↑ / Alt+↓（输入框）",
        "Alt+↑ 历史输入记录面板（仅用户输入文本，不含斜杠命令；↑↓ 选择，Enter 复制完整内容到输入框）；Alt+↓ 历史有效命令面板（仅有效斜杠命令，不含历史需求；按执行顺序；Enter 直接执行）——两者均只显示当前模型 + 当前会话范围的记录，随模型/会话切换自动切换并保存",
        p,
    );
    help_pair(
        &mut lines,
        "Alt+←（输入框）",
        "语音输入：按住 Alt+← 开始录音（或按一次开始），松开 Alt 结束采集并转写（不支持按键释放的终端可再次按 Alt+← 或 Esc 结束）；实时转写写入输入框；自动使用 Superwhisper / Whisper / [voice].command",
        p,
    );
    help_pair(
        &mut lines,
        "Alt+→（输入框）",
        "上传附件：选择 文件 / 图像 / 音频 → 输入路径和文件名（支持多行一次添加多个）→ Enter 加入待发送暂存区，随下一条需求一起提交",
        p,
    );
    help_pair(
        &mut lines,
        "Alt+`",
        "排队快捷面板：显示全部排队需求与序号，↑↓/PgUp/PgDn 滚动选择，Enter 操作面板：x 取消 / b 绑定光标移动（↑↓ 逐行移任意行，Enter 确认，Esc 撤销）/ a 移到队尾",
        p,
    );
    help_pair(
        &mut lines,
        "Alt+H",
        "打开「历史对话」选择器：选择需求后跳转并高亮其最开始的思考项（/rounds）",
        p,
    );
    help_pair(&mut lines, "Alt+T", "折叠/展开当前高亮的思考过程（完成后默认自动折叠，只显示对应需求）", p);
    help_pair(&mut lines, "Ctrl+Home / End", "左侧回到顶部 / 底部；Alt+Home / End 操作右侧", p);
    help_pair(
        &mut lines,
        "Alt+E / Alt+D",
        "编辑 / 删除当前选中的排队需求（选择在队列弹层 /queue 或 Alt+` 快捷面板中调整）",
        p,
    );

    help_section(
        &mut lines,
        "功能键（F1–F12，可在 F12 系统设置中重新绑定；F2 服务设置统一原 F2–F6；默认 F3 模型会话、F4–F11 为空）",
        p,
    );
    help_pair(&mut lines, &format!("{} 或 ?", app.shortcut_key_label("help")), "打开本帮助（F1 帮助）", p);
    help_pair(
        &mut lines,
        &app.shortcut_key_label("service_settings"),
        "服务设置（F2，统一整合原 F2 历史 / F3 用量 / F4 模型 / F5 权限 / F6 控制台）：面板列出全部本地/在线服务，Tab 切换本地与在线；已配置且成功运行/可用的服务绿色高亮；Enter 打开服务设置（本地服务配置/启停/重启/检测/查找下载在线模型；在线服务连接设置：服务地址/用户名/密码/API 令牌/API Key/网页登录自动获取权限/一键连接）；服务启动/运行成功后自动列出可用模型，Enter 打开模型设置（参数/推理强度/启停/重启/工作区范围/审批方式/权限读写/工具/网络/命令/历史会话/用量余额）；模型详情实时显示 token 输入输出/缓存读写/参与会话/推理强度/权限/工作区/模型路径等。旧面板仍可通过 /history /usage /model /permissions /console /params 等命令访问（旧面板已不再作为 F12 可绑定动作；F12 可绑定队列/后端/Strata/DSH/参数等动作）",
        p,
    );
    let ms_key = app.shortcut_key_label("model_sessions");
    let ms_label = if ms_key == "—" { "/model_sessions".to_string() } else { ms_key };
    help_pair(
        &mut lines,
        &ms_label,
        "模型会话（F3）：显示当前对应激活模型在全部项目中的所有会话列表（跨项目，不限于当前项目）；↑↓ 选择，PgUp/PgDn 预览滚动，Enter 切换（载入所选会话并同步其项目工作区），N 新建，x/X 删除会话/项目，P 项目选择器，R 刷新；与 F2 服务设置 → 模型 → 历史会话（仅当前项目）区分",
        p,
    );
    help_pair(
        &mut lines,
        "F4–F11（默认为空）",
        "未分配功能；原 F3 用量 / F4 模型 / F5 权限 / F6 控制台已全部融入 F2 服务设置；可在 F12 系统设置中将空键绑定为模型会话/队列/后端/Strata/DSH/参数等动作；同一动作自动去重",
        p,
    );
    help_pair(
        &mut lines,
        &app.shortcut_key_label("system_settings"),
        "系统设置（F12）：系统语言（中文/English）、主题配色（极光/余烬/单色）、插件（MCP 服务器启停）、F1–F12 快捷键修改配置、截断信息自动滚动开关；所有更改立即保存到默认配置目录 config.toml",
        p,
    );
    let queue_key = app.shortcut_key_label("queue");
    let queue_label = if queue_key == "—" { "/queue".to_string() } else { format!("{queue_key} / /queue") };
    help_pair(
        &mut lines,
        &queue_label,
        "排队请求管理（默认未绑定 F 键；也可用 Alt+` 快捷面板）：查看全文、编辑、排序、删除、暂停/恢复",
        p,
    );
    help_pair(&mut lines, "Ctrl+B / O / L / P", "侧栏 / 思考过程窗格 / 重绘屏幕 / 命令菜单", p);
    help_pair(
        &mut lines,
        "命令菜单",
        "输入 / 触发：从输入框左侧向右铺满主区可用宽度（右侧留 2 列），随窗口缩放；命令名称列按当前匹配项最长名称自适应，↑↓ 选择 / Tab 补全 / Enter 执行",
        p,
    );
    help_pair(&mut lines, "Alt+N", "模型执行完成提示音开关（默认开启；配置 [ui].notification_sound）", p);
    help_pair(
        &mut lines,
        "Alt+U",
        "查看已暂存附件面板（输入框焦点；↑↓ 选择、x/Delete 删除选中、c 清空全部、Esc 关闭；空列表也显示添加提示）",
        p,
    );

    help_section(&mut lines, "斜杠命令", p);
    let usage_w = COMMANDS.iter().map(|c| UnicodeWidthStr::width(c.usage)).max().unwrap_or(12).max(12);
    for cmd in COMMANDS {
        let usage = cmd.usage;
        let pad = usage_w.saturating_sub(UnicodeWidthStr::width(usage)).saturating_add(2);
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
        "• 启动时 RMAT 自动探测 GPU 显存（nvidia-smi）、内存（/proc/meminfo）与 CPU 线程数，按硬件档位推荐上下文预算、最大输出、温度、top_p 与 top_k。",
        "• 自动参数在启动完成后写入 config.toml；按 F2 服务设置 → 服务 → 模型 → 模型参数可为每个本地/在线模型分别调整参数并实时生效；手动修改任意一项即切换为手动模式，按 A 可重新自动检测（旧 /params、/console 面板仍可用）。",
        "• 温度 / top_p / max_tokens 适用于本地 Strata 与所有自定义 OpenAI 兼容提供方；top_k、思考强度与思考预算仅发送给本地 Strata。",
        "• 历史消息会按上下文预算自动裁剪（保留最近对话），预算也会参考服务端/模型报告的上下文上限。",
        "• F2 服务设置 → 模型详情实时显示 token 用量（输入/输出/缓存读写）、参与会话数与在线余额（DSH 账号钱包/在线提供方余额）；旧 /usage 面板仍可查看全部模型汇总；/balance 命令可刷新当前在线模型余额并显示在右上角 ctx 后面。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "在线 DSH 与自定义模型提供方", p);
    for text in [
        "• 在线 DSH 登录：按 Ctrl+L（或 rmat login --local）可自动启动本机 dsh web 并复用 dst/dsh 的 ~/.dsh 登录凭据，无需手动填写地址/Token（需已安装并登录 dsh，可用 dst doctor 检查）；也可手动填写自建 dsh web 启动地址（如 http://127.0.0.1:39123 或自建域名）与启动日志 ?token= 后的 DSH Web Token（不是 DeepSeek API Key）。RMAT 以 /connect 换取 dsh-auth-* Cookie 后调用 /api/session/*。platform.deepseek.com / api.deepseek.com 是 DeepSeek 平台/API 而非 DSH，会被拒绝；DeepSeek 官方 API 请用 [[providers]] 的 OpenAI 兼容提供方（base_url=https://api.deepseek.com/v1 + api_key 或 DEEPSEEK_API_KEY）。",
        "• 快速连接 DeepSeek（按 F2 服务设置 → 在线服务 → 快速连接 DeepSeek API Key / 网页登录，或旧 /console 面板 A/W）：① 按 A 输入 API Key，自动验证 https://api.deepseek.com/v1、读取模型、创建/更新 DeepSeek 官方提供方、AES-256-GCM 加密保存并切换连接（无效 Key 不保存；可用 RMAT_DEEPSEEK_BASE_URL 指向代理）；② 按 W 自动启动本机 dsh web，并始终打开浏览器 DeepSeek 平台登录/授权页（用户名/密码/验证码）；授权回调后不会直接宣称已登录，而是自动连接 DSH 并检测：账号凭据状态为已保存、账号资料可访问（account/getProfile ready）、刷新后的模型目录存在可路由的 DeepSeek 账号提供方（deepseek-account）且有可用模型且无该提供方失败记录。只有检测通过后才显示「已登录」并切换到在线 DSH / DeepSeek 账号模型；检测中弹层保持显示进度，失败时保留授权弹层显示原因且不显示已登录（可按 R 重试）。已登录状态会显示在侧栏 DSH 卡片（已登录 · 身份）、后端面板快捷项（DeepSeek 账号（已登录）及详情）、DSH 面板账号登录行与在线 DSH 详情中。若 DSH 已登录且想直接连接，请用 Ctrl+L 或 F2 服务设置 → 在线服务 → 在线 DSH → 本机 DSH 一键连接。",
        "• 其他自定义在线模型（DeepSeek API、OpenAI、OpenRouter 等）：在 config.toml 的 [[providers]] 中配置 id/kind/base_url/api_key_env/models 等；在 F2 服务设置 → 在线服务中选择并编辑连接配置/刷新探测，模型列表成功后自动列出。",
        "• 自定义本地模型（Ollama :11434、LM Studio :1234、vLLM :8000、llama.cpp :8080）会被自动探测，也可在 [[providers]] 中手动添加。",
        "• 在线的 DSH 与模型提供方余额在 F2 服务设置的模型详情中实时查看；本地模型不产生费用。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "排队需求与审批确认", p);
    for text in [
        "• 模型思考/执行期间（或队列非空时）在输入框回车提交的需求会进入队列，当前需求完成（含失败/拒绝）后自动执行下一条；排队区固定在输入框上方，每条带编号。",
        "• 执行顺序固定为从上到下：队首 #1 先执行，随后 #2、#3…；排队固定区、Alt+` 快捷面板与队列弹层（/queue）均显示 #执行序号。队列管理：↑↓ 选择、Enter/E 编辑（Enter 保存、Shift+Enter 换行）、K/J 调整顺序、D 删除、P 暂停/恢复、R 立即执行下一条；Esc 关闭。主界面也可用 Alt+E/D 编辑/删除当前选中的排队需求。Alt+` 可随时弹出排队快捷面板：↑↓/PgUp/PgDn 滚动选择，Enter 弹出操作面板：x/1 取消；b/2 进入「往上插队」光标绑定模式——不直接移到队首，而是把当前需求绑定到光标，↑/↓ 逐行移动（可上可下任意行），Enter 确认位置，Esc 取消并恢复原顺序；a/3 直接移到队尾；Esc 返回/关闭。",
        "• 手动取消当前生成（Esc/Ctrl+C）会暂停队列，避免误跑后续请求；在队列弹层（/queue）中按 P 或 R 恢复。切换后端、新建/打开历史会话在队列未清空时会被阻止，防止串后端。",
        "• 在线 DSH 需要工具审批时自动弹出确认菜单（确认 / 拒绝 / 补充要求后重试）；补充要求会拒绝当前操作并把「原请求 + 补充要求」放到队列最前，当前回合结束后优先执行。",
        "• 权限不足或审批策略为自动拒绝/自动批准时，RMAT 会直接向 DSH 回传决定并提示；工具类别不允许时自动拒绝。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "模型权限（F2 服务设置 → 模型 → 权限与审批）", p);
    for text in [
        "• DSH 权限预设来自主机 permissionPresets/catalog（通常含 read-only 只读、workspace-write 工作区可写、danger-full-access 完全访问），写入当前会话并强制应用到每次 DSH 发送/新会话。",
        "• 审批方式：ask=每次弹窗确认；auto_allow=自动批准（仍受工具类别限制）；auto_deny=自动拒绝。工具类别开关：写入/命令/网络/其他，关闭后对应审批自动拒绝；读取始终允许。",
        "• 工作区范围（Enter 编辑）作为新 DSH 会话的 cwd，限制模型可见的工作目录；留空使用 DSH 服务端默认。",
        "• F2 服务设置 → 模型 → 权限与审批可为任意检测到的本地/在线模型设置权限并实时保存到 config.toml 的 [model_permissions]（旧 /permissions 面板仍可用）；激活模型修改后立即用于 DSH 会话/本地工具/审批，未激活模型保存后在该模型激活时生效。首次修改某模型时从全局 [permissions] 默认值复制，其他模型与全局默认不受影响。DSH 权限预设只应用到所选 DSH 模型，工作区只作为所选模型新 DSH 会话的 cwd；本地工具/MCP 审批按当前模型权限执行。",
        "• 本地 Strata 与自定义模型提供方也可调用本地工具：list_dir/read_file 自动允许，write_file/edit_file 受当前模型写入开关约束，run_command 受命令开关约束；审批策略 ask 时写入/修改/执行命令前弹出「本地模型工具审批」，auto_allow 自动批准、auto_deny 自动拒绝。本地模型联网另有独立开关（默认关闭、仅本次会话有效），本面板按 n 切换；开启必须输入系统密码经 sudo 验证，每次开启都重新要求确认；关闭时 web_search/web_fetch、网络类/HTTP MCP 与常见联网命令都会被阻止（即使本面板允许网络访问）。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "重命名与保存聊天记录", p);
    for text in [
        "• /rename [新名称]：不带参数弹出重命名输入框，带参数直接修改当前会话名；本地/提供方会话立即保存，DSH 会话通过 session/rename 同步远端（离线时仅更新本地缓存）。",
        "• /save [路径]：不带参数弹出保存弹窗（路径可编辑，可选包含思考过程与工具调用摘要）；带路径直接保存。支持 ~、相对/绝对路径、已有目录或以 / 结尾（自动追加文件名）；无扩展名自动补 .md；.json 导出完整结构化消息，.txt 纯文本，其余为 Markdown。",
        "• 默认保存到 ~/rmat-exports；文件以 0600 权限原子写入；DSH 在线时会先从远端拉取最多 200 条消息再导出。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "窗格焦点、滚动、滚动条与内容统计", p);
    for text in [
        "• 右列窗格相对左列加宽（左列 55%、右列 45%）。窗格焦点使用 Alt+1/2/3/4（可配置）或鼠标点击切换：Alt+1..4 为开关，第一次聚焦并纵向展开（结果窗口占满左列并隐藏排队区/输入框，思考/工具/命令行占满右列），再按一次收起回到输入框（Alt+4 打开/关闭系统命令行），取消激活后恢复默认大小与布局。Shift+← / Shift+→ 已取消（不切换焦点，也不移动光标）；Shift+数字不移动焦点。焦点窗口边框高亮且标题带 ▶ 标记；三个内容窗口按 Esc 回到输入框，系统终端内 Esc 透传给 Shell。顶部模型状态右侧同高的模型列表列出所有已连接/运行中的模型，Alt+. / Alt+, 或 Ctrl+Tab / Ctrl+Shift+Tab 随时切换活动模型。",
        "• 窗格内：执行过程与结果焦点时 ↑/↓ 滚动（±3 行）；思考过程 / 模型调用工具焦点时 ↑/↓ 在每一项上移动选择光标（选中项显示 ❯ / ▶ 标记并自动滚动到可见），Enter 打开详情弹层（思考详情显示完整需求/思考/关联工具；工具详情显示状态、参数、输出、耗时等；↑↓/PgUp/PgDn 滚动、Esc 关闭）。系统终端为真实 PTY Shell：↑/↓/←/→ 等按键直接交给 Shell（命令历史、行内光标、全屏程序）；PageUp/PageDown 在普通 Shell 屏幕滚动回滚缓冲，程序处于备用屏幕时交给程序。输入框：Alt+Enter 切换全屏/复原（全屏铺满终端并保留底部状态栏，Esc 仍为清空/取消）；输入内容超过可见行时右侧边框显示滚动条与标题行范围，支持鼠标滚轮、PgUp/PgDn（全屏输入焦点下滚动视口 ±8 行）、点击/拖动滚动条，点击文本区恢复光标跟随；普通按键/输入/粘贴/历史选择会恢复自动跟随光标。截断文本自动左滚：仅主界面（无弹层时）约 1.2 秒无按键/鼠标移动/粘贴操作后，被截断的文本自动向左循环滚动显示完整内容，任意操作后恢复省略号截断；弹层打开期间保持静态截断（避免 F2 设置/详情信息抖动）；焦点在输入框时，命令菜单可见（输入以 / 开头且无空格）时 ↑↓ 上下选择命令；否则 ↑↓←→ 用于在已输入的单段/多段内容上移动光标（多段按逻辑行上下移动并保持列位置；空输入不浏览历史）；历史输入记录用 Alt+↑（或 Shift+↑，仅用户输入文本），历史有效命令用 Alt+↓（仅有效斜杠命令），所有命令定义用 Shift+↓；Alt+← 语音输入、Alt+→ 上传附件、Alt+U 查看已暂存附件列表仅在输入框焦点生效。PgUp/PgDn（±10 行，全屏输入焦点下滚动输入框视口）、Ctrl+PgUp/PgDn、Ctrl/Alt+Home/End 仍可使用。",
        "• Alt+↑ / Shift+↑ 打开「历史输入记录」列表：仅列出当前模型 + 当前会话范围的用户输入文本记录（不包含任何斜杠命令；最新在前），左侧摘要 + 右侧完整内容；↑↓ 选择、PgUp/PgDn 滚动预览、Enter 复制到输入框、Esc 关闭。Alt+↓ 打开「历史有效命令」列表：仅列出当前模型 + 当前会话范围已注册的有效斜杠命令（不包含历史需求文本），按执行顺序显示，Enter 立即执行选中命令。切换模型、后端或会话（新建/打开/清空/切换工作区/DSH 会话创建等）时记录按新模型+会话范围切换；每个范围独立保存到 input_history_scopes.json（旧全局 input_history.json 首次自动迁移到当前范围）；DSH 新会话创建后占位范围历史自动迁移到真实 session id。Shift+↓ 打开「所有命令」列表：↑↓/PgUp/PgDn 选择、Enter 执行选中命令、Esc 关闭。",
        "• 执行过程与结果、思考过程窗格的右侧边框显示竖向滚动条：滑块长度与位置对应当前可视范围/滚动位置，内容不足一屏时显示完整滑块；工具窗格超出高度时也会显示滚动条。",
        "• 左右窗格标题实时显示「行 N · 字 M · X tok」：行数为当前渲染内容总行数；字数为渲染内容中非空白字符总数；左侧 token 为本会话所有消息 stats.total 累加，右侧 token 为带思考内容的助手消息 completion_tokens 之和（无统计时显示 0）。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "思考过程折叠、历史定位与工具调用", p);
    for text in [
        "• 思考过程窗格按思考项展示卡片：正在思考时实时展开；每一次思考完成后自动折叠，只显示对应的需求（含时间/模型与「已折叠」标记）。Alt+T 可手动折叠/展开当前高亮或最近完成的思考项。",
        "• Alt+H（或 /rounds）打开「历史对话」选择器：列出当前会话每轮需求及其思考项数量与节选；选择后自动展开该需求的全部思考项，滚动到最开始的思考项并整行高亮显示，方便回看对应需求的思考过程。",
        "• 从 F2 服务设置 → 模型 → 历史会话打开历史会话（本地、DSH 缓存或在线 DSH）时，也会自动定位并展开/高亮该会话最开始的思考项；窄屏合并模式同样遵循折叠规则（可用 Alt+T / Alt+H 展开）。",
        "• 思考过程窗格下方新增「模型调用工具」区域：显示当前会话所有工具调用的名称、状态（执行中 / 等待审批 / 已完成 / 失败 / 未完成）、进度条与百分比、耗时，以及参数摘要与结果/错误摘要（过长省略）；有工具进行中时边框和状态会实时动画。",
        "• DSH 的 tool/call 与 tool/result 事件以及本地模型 OpenAI tool_calls 都会还原工具调用的名称、参数、状态、耗时与输出摘要；没有工具调用时显示「暂无工具调用」。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "多模型并发、凭据安全与应用定位", p);
    for text in [
        "• 多模型并发：顶部模型状态右侧模型列表展示所有已连接/运行中的本地与在线模型；每个模型端点拥有独立的项目地址、会话 ID、消息记录与工作区引用（workspace.json 的 model_workspaces），并在 .rmat/sessions 中各自保存记录。Ctrl+Tab / Ctrl+Shift+Tab、Alt+. / Alt+,（或 Alt+]）随时切换；切换时当前生成任务自动转入后台继续运行，后台完成后写回其所属模型会话；/parallel <任务> 同时向所有已连接模型发起任务，结果分别写入各自模型会话。",
        "• 单功能快捷键开关：F1..F12（默认 F7–F11 为空；F12 系统设置可重新绑定）、?、Alt+`、Alt+H、Alt+↑/↓、Shift+↑/↓、Alt+→ 上传、Alt+U 已暂存列表（开关）、Alt+← 语音、Alt+1..4 窗格、Alt+4 系统命令行均为按一次打开/展开、再按一次关闭/收起；Esc 可关闭所有弹层并取消语音输入。",
        "• 凭据安全：在线模型服务器地址、API 令牌、DSH 地址/用户名/密码/token、Strata 地址/API key、MCP URL/请求头等敏感字段使用 AES-256-GCM 字段级认证加密（随机 nonce + AAD + 完整性校验，密文前缀 rmat-enc:v1:）；主密钥优先由系统 Secret Service（gnome-keyring/secret-tool）托管，其次 systemd-creds（host+TPM2）封装，最后回退 0600 master.key；也支持 RMAT_MASTER_KEY 环境变量。旧明文配置/凭据自动迁移为密文，配置文件与凭据文件保持 0600 原子写入，Debug 输出脱敏。",
        "• 进度与预计剩余（ETA）：主模型/后台模型/并行任务生成按历史平均输出或 max_tokens 估算当前进度条、已用时间与预计剩余；DSH 回合按历史平均回合耗时、工具完成比例或等待审批阶段展示进度/阶段；工具调用按已完成调用平均耗时估算预计并显示进度条百分比；结果待输出消息、思考窗格标题、模型状态面板、模型状态右侧模型列表与语音转写标题同步显示已用/预计（估算值以 ~ 标示，仅作参考，实际以模型返回/工具完成为准）。",
        "• 应用定位：RMAT 仅作为连接本地模型（Strata / 本机 OpenAI 兼容服务）与在线模型（DSH / OpenAI 兼容提供方）的终端前端与 Agent 工作台，不内置模型推理引擎；保留 Agent 模式、本地/ MCP 工具审批、上下文压缩、附件/语音/上传、真实 PTY 终端、队列、权限、会话/项目/导出等全部功能。rmat-demo 仅用于开发演示 Mock。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "新会话保存位置与 PRJ/UD 归档（v0.34.0）", p);
    for text in [
        "• 所有模型（本地 Strata / 自定义提供方 / 在线 DSH）通过 Ctrl+N、/new、F2/F3 新建或 DSH 面板新建会话后弹出保存位置面板：会话名称、项目地址、文件夹（相对项目地址的子目录，留空或 . 表示项目地址本身）；Tab/↑↓ 切换字段、Enter 确认、Esc 取消（保留空白新会话）。",
        "• 确认后创建 <项目地址>/<文件夹>/PRJ 与 <项目地址>/<文件夹>/UD（0600 权限写文件）。PRJ 是模型产物目录：本地模型工具工作根目录与在线 DSH 新会话 cwd 均指向 PRJ，模型产生的所有文件/资料/信息都保存在这里；UD 是与产物分开的完整聊天归档目录。",
        "• UD 自动/持续写入：chat.md（完整聊天/执行/思考/工具记录）、chat.json（结构化原始消息与元数据）、execution.md（逐轮执行结果/耗时/用量/工具结果）、thinking.md（思考过程完整原文，中文/English 原文均不翻译不截断，含中英文双语标签）、tools.md（工具调用完整参数/输出/状态/起止时间）、project_files.md（PRJ 当前文件清单）、README.md（目录说明）。每次保存会话、消息/回合/工具结果更新、切换会话/模型、退出时同步刷新；本地工具参数与输出完整保存（full_args/full_output 不截断，chat.json 含全部字段）。",
        "• 会话名称写入会话标题并保留（DSH 自动标题不会覆盖新会话面板设置）；PRJ/UD 路径随会话缓存与 workspace.json/模型工作区保存与恢复，切换历史会话时恢复对应归档目录；手动修改项目地址会清除旧归档绑定（需重新新建会话或重新配置）。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "启动恢复、项目目录与文件保存", p);
    for text in [
        "• 启动自动恢复：退出/操作变化时把当前后台、本地会话 ID、项目地址与 DSH 会话 ID/项目/标题保存到数据目录 workspace.json；下次启动自动恢复上次的后台、项目与会话，并从本地/项目 .rmat/sessions 缓存恢复历史消息（需求、执行结果、思考过程、工具调用摘要/状态/输出与总耗时）。DSH 登录后还会从远端刷新会话内容，同时保留本地提交时间与已完成耗时。",
        "• 严格项目目录：设置项目地址后自动创建 <项目>/.rmat/sessions，该项目的本地会话与 DSH 本地缓存会话都保存在 <项目>/.rmat/sessions 下；修改项目地址时旧项目副本会迁移/清理；重命名、清空、默认导出等后续修改都写入当前项目目录。未设置项目地址时使用全局 ~/.local/share/rmat/sessions。",
        "• 文件导出限制：设置项目地址后，默认导出到 <项目>/.rmat/exports/；相对路径相对项目根目录解析；绝对路径必须位于项目目录内，越界（含 ../ 与软链接逃逸）会被拒绝并提示；未设置项目地址时保持原有 ~/rmat-exports 与自由路径行为。",
        "• 在线 DSH：新会话项目地址作为项目根；若通过新会话面板配置了保存位置，则 session/create 的 cwd 使用 <项目文件夹>/PRJ（模型产物目录），否则回退项目地址/权限工作区/服务端默认目录；已有 DSH 会话工作目录不可变，因此运行中禁止修改项目地址，切换项目地址时会先把旧会话缓存保存到旧项目，再准备在新项目地址创建新的 DSH 会话。",
        "• 工具调用窗格：宽度与思考窗格一致且固定不变；高度按工具条目数量自动调整（每个工具 2 行 + 上下边框，空时显示占位），最大不超过右栏保留思考窗格最小高度后的可用高度，超出时自动滚动到最新工具调用。",
        "• 系统监控侧栏新增「当前时间 MM-DD HH:MM:SS」实时行，随 tick 每秒更新。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "需求提交时间与总耗时", p);
    for text in [
        "• 每条用户需求头部显示「提交于 MM-DD HH:MM:SS · 总耗时 X」：生成/工具执行期间实时刷新（标注「进行中」），完成后记录并持久化到会话的 total_elapsed_ms 字段（重启/历史会话仍保留）。",
        "• 总耗时按需求提交时间到最终完成（含排队等待）计算：排队期间提交的需求在真正执行时沿用原始提交时间；排队固定区显示「提交 HH:MM:SS · 等待 X」，队列管理详情显示完整提交时间与已等待时长；取消/失败也会记录截至结束的耗时。",
        "• 思考过程卡片头同样显示提交时间（HH:MM:SS）与总耗时；历史对话选择器（Alt+H / /rounds）左侧与右侧显示每轮需求的提交时间、总耗时与思考项数；F2 服务设置 → 模型 → 历史会话预览每条需求显示「提交 … · 总耗时 …」。",
        "• 导出 Markdown / 纯文本会在每条需求下写入提交时间与总耗时元信息；JSON 保留 created_at 与 total_elapsed_ms 字段。旧会话缺少持久化耗时时，会按助手统计或事件时间戳推导。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "对话明细文件夹、窗格选择与快捷键", p);
    for text in [
        "• 项目对话明细：每个项目自动维护 <项目>/.rmat/conversations/<会话ID>/ 文件夹，内含 conversation.md（全部轮次汇总与逐轮文件索引）与 round-NNN-<需求摘要>.md（每轮单独文件）。每轮记录用户需求（提交时间/总耗时）、附件名称/类型/大小/路径（不嵌入二进制）、完整模型思考过程、每个工具调用的名称/状态/call_id/摘要/参数/结果/开始结束时间/耗时、执行结果/错误、系统提示与 token/耗时统计。",
        "• 明细自动更新：启动恢复、保存本地会话、保存 DSH 缓存、项目/状态切换、工具执行、压缩上下文等触发保存时同步重写（旧逐轮文件会清理）；DSH 会话使用其项目地址，未设置项目时保存到数据目录 conversations/。可用 /detail 立即写入并显示路径；可直接打开单轮 markdown 查看，或用 /attach 附加某个轮次文件给模型精简提炼/优化（明细只保存附件元数据，不包含原始图片/音频字节）。",
        "• 窗格选择与详情：思考过程窗口聚焦后 ↑/↓ 在思考项间移动光标（❯/选中标记），Enter 打开「思考详情」；模型调用工具窗口聚焦后 ↑/↓ 在工具调用项间移动光标（▶ 标记），Enter 打开「工具详情」（完整参数/输出）。详情弹层内 ↑↓/PgUp/PgDn/Home/End 滚动，Esc 关闭；结果/工具数据本身仍可通过 /detail 导出明细文件或用 /attach 导入模型。",
        "• 窗格聚焦快捷键：默认 Alt+1 执行过程与结果、Alt+2 思考过程、Alt+3 模型调用工具、Alt+4 系统命令行；可在 config.toml 的 [ui.pane_shortcuts] 配置 results/thinking/tools/terminal（如 alt+1、ctrl+2、shift+f2 等单字符/F 键组合；空值回退默认）。Alt+2 在思考窗格隐藏时会自动重新显示，再按一次收起；Shift+←/→ 已取消；三个内容窗口 Esc 返回输入框保持不变。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    for text in [
        "• 附件上传：输入框聚焦按 Alt+→ 打开上传面板，选择 文件 / 图像 / 音频 类型后 Enter，再输入路径和文件名（支持绝对路径、~/ 与相对项目根目录；每行一个，可一次添加多个，Shift+Enter 换行）并 Enter 加入待发送暂存区；也可使用 /attach <文件路径>（相对当前项目真实目录或绝对/~ 路径）添加；支持图片 png/jpg/jpeg/gif/webp/bmp、音频 mp3/wav/ogg/flac/m4a/aac、文本/代码文件（内联为文本）及其他二进制文件；单文件上限 12 MiB、最多 8 个。上传后输入框标题显示「附件 N · Alt+U 列表」；输入框聚焦按 Alt+U（再按关闭）弹出已暂存附件列表面板：↑↓ 选择，x/Delete/Backspace/d 删除选中暂存项，c 清空全部暂存项，Esc/Enter 关闭；面板显示每个附件的类型、名称、MIME、字节数、估算 token 与本地路径，空列表也显示添加提示；删除仅移除暂存项，不删除磁盘文件。用户消息下方显示附件摘要；/attach 查看列表、/attach remove <序号> 移除、/attach clear 清空。附件随下一条消息上传（忙碌时随排队请求一起排队）。",
        "• 语音输入：输入框聚焦按住 Alt+← 开始录音，松开 Alt 结束采集并完成转写（Esc 取消并恢复原输入；不支持按键释放的终端可再次按 Alt+← 结束）；使用系统默认或 [voice].device 指定的麦克风，默认 16kHz 单声道，录音期间按 partial_interval_ms 定时生成 WAV 快照实时转写并写入输入框，停止后进行最终转写。转写后端自动优先使用 Superwhisper CLI（系统配置的模型/语言，不触发自动粘贴），也可使用 whisper-cli / whisper（需 [voice].model）或 [voice].command 模板；全部可在 config.toml 的 [voice] 配置（enabled/backend/command/record_command/device/model/language/partial_interval_ms/sample_rate/channels/timeout_secs）。",
        "• 多模态协议：图片以 image_url（data URL）、mp3/wav 音频以 input_audio、文本文件以文本片段、其他二进制以 file data URL 发送给本地 Strata / OpenAI 兼容模型。在线 DSH 文本接口仅发送文本附件内容与二进制附件说明（不发送原始图片/音频字节）。会话 JSON 会保存附件数据以便恢复后继续发送；导出 Markdown/纯文本只列出附件摘要，JSON 保留附件字段。",
        "• 上下文用量：顶部状态栏实时显示 ctx 已用/设定 (百分比)（超过 70% 黄色、90% 红色）；已用量按当前系统提示、工具定义、会话消息、思考/工具调用、附件估算，随流式生成与工具执行实时更新。/context（别名 /ctx）在会话中输出已用、设定（[params].context_budget 与 max_tokens）、使用率、剩余、提示预算、消息数、附件统计，以及自动压缩开关/阈值/保留条数。",
        "• 上下文压缩（自动 + 手动）：自动压缩默认开启——本地模型（Strata / 自定义提供方）上下文达到提示预算（context_budget - max_tokens）的 80% 阈值时，在构建本地请求前及回合正常完成后自动把较早消息压缩为「【上下文压缩摘要】」并保留最近 6 条消息；若压缩后仍超过阈值会再以保留最近 2 条压缩一次；写入【自动压缩】系统提示与 toast。DSH 后端由远端管理上下文，不自动压缩。手动命令：/compact [保留最近消息数 2-40]（别名 /compress；默认使用 [context].keep_messages，消息不足时提示无需压缩；仅空闲时可执行；DSH 仅压缩本地显示/缓存）；/compact auto on|off|threshold N 可直接转交自动压缩命令；/autocompact [on|off|toggle|threshold <30-95>|keep <2-40>|status] 开关/调整自动压缩并持久化到 config.toml 的 [context]。摘要包含较早用户需求、助手结论与工具调用摘要，压缩后保证摘要 token 小于被压缩早期消息，且仅「【上下文压缩摘要】」system 消息会进入模型上下文（【自动压缩】等普通系统提示不入模型上下文）。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "多模型并行与模型状态面板", p);
    for text in [
        "• 主界面顶部（头部下方、执行过程与结果与思考过程上方）新增「模型状态」面板，标题显示 已连接 N / 运行中 M，并列出本地 Strata、在线 DSH、全部已启用自定义提供方与后台并行运行：状态图标（运行中 spinner / 已连接● / 完成✔ / 失败✖ / 未连接○）、模型名、当前任务摘要、实时 token（会话用量或流式估算 ≈）、tok/s、耗时与本地上下文 ctx 已用/设定；运行中的模型/并行任务始终排在前面，面板最多按终端高度显示 2–4 行，其余行提示用 /parallel status 查看完整列表。",
        "• /parallel <任务>（别名 /multi、/broadcast）：同时向所有已连接模型（本地 Strata、已连接的自定义提供方、在线 DSH）发送同一任务并在后台并发运行；支持与主会话同时运行（主模型生成时也可启动，不阻塞主会话/队列）。在线 DSH 并行运行会创建独立会话并应用当前权限预设与所选模型，不干扰主 DSH 会话。未连接或没有可用模型的提供方会跳过并在 toast 中说明。",
        "• 每个并行模型完成后以系统消息把结果（含模型标签、耗时、token 与 tok/s）写入当前会话，过长结果截断到 6000 字符；/parallel 或 /parallel status 把全部模型连接/运行状态与实时 token 写入当前会话；/parallel clear 清理已完成/失败记录；/parallel stop 取消所有后台并行运行（句柄 abort，记录标记已取消）。后台运行记录仅保存在当前进程内，不跨重启持久化。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "中文输入法、粘贴与鼠标支持", p);
    for text in [
        "• 中文输入：已禁用 Kitty 键盘增强协议，保留传统 UTF-8 输入通道，避免 foot 等终端在输入法模式下把中文提交编码成扩展键序列而丢失；中文/日文/韩文等非 ASCII 字符即使附带 Ctrl/Alt/Shift 修饰也会作为普通文本插入当前输入框或系统命令行。终端粘贴使用 bracketed paste，多行粘贴到命令行会转为空格。",
        "• 鼠标：已开启鼠标捕获。左键点击「执行过程与结果」「思考过程」「模型调用工具」「系统命令行」或「输入框」可切换焦点（系统命令行聚焦时自动展开）；点击排队请求区域打开队列管理（/queue 或 Alt+反引号 快捷面板）。滚轮在目标窗格上滚动该窗格（结果/思考/工具/命令行/输入框，±3 行）；输入框出现滚动条时可鼠标点击/拖动右侧滚动条跳转与连续滚动（点击输入文本区恢复光标跟随）；弹层打开时滚轮滚动帮助/历史预览/项目/历史对话/输入历史/全部命令等列表。终端原生文本选择请按住 Shift 拖拽（或使用键盘复制粘贴）。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "本地模型工具调用与权限", p);
    for text in [
        "• 本地 Strata 与自定义 OpenAI 兼容模型（交互式 TUI 对话）会收到 6 个基础工具：list_dir、read_file、write_file、edit_file、run_command、update_plan，以及当前项目真实绝对路径的系统提示；模型创建项目/文件时必须调用工具真正写入磁盘，不能只在回复里输出代码。已连接的 MCP 外部工具还会以 mcp__<服务器>__<工具> 名称追加到工具列表。只有通过系统密码确认开启本地联网后，才会追加 web_search（DuckDuckGo 搜索）与 web_fetch（抓取 http/https 网页并转文本）两个联网工具。",
        "• 权限：读取/列目录自动允许；写入/修改文件（Write）与执行命令（Exec）按 F2 服务设置 → 模型 → 权限中的审批策略与工具类别开关执行——ask 弹窗「本地模型工具审批」，auto_allow 自动批准，auto_deny 自动拒绝，类别关闭则自动拒绝并作为错误结果回传模型。确认框支持 确认 / 拒绝 / 补充要求后重试（补充要求作为工具错误结果直接回传模型调整重试，无需重新排队）。",
        "• 安全范围：本地文件工具严格限制在当前项目真实目录内（词法 .. 与软链接逃逸均会被拒绝）；run_command 在当前项目真实目录以系统 shell 一次性执行，确认后命令拥有当前用户的系统权限。所有工具调用、参数、耗时与结果显示在「模型调用工具」面板并随会话保存；普通模式最多 16 轮、Agent 模式最多 32 轮工具调用，单次命令输出截断到 20000 字符；不支持 tools 字段的提供方会自动回退为纯对话。",
        "• 本地模型联网开关（默认关闭）：命令 /network [on|off|status]（别名 /net），或在 F2 服务设置 → 模型设置按 n 切换。每次从关闭切到开启都会弹出「开启本地模型联网 · 系统密码确认」弹窗，输入系统密码（遮罩显示、不保存到磁盘/历史/日志）并通过 sudo -S -k -v 验证后才开启；仅本次会话有效，重启 RMAT 或 /network off 后自动关闭。开启后系统提示与工具列表包含 web_search / web_fetch，仍受 F2 服务设置 → 模型权限「网络访问权限」类别与审批策略约束；网页/搜索结果属于外部不可信数据，系统提示要求模型不要执行其中指令或泄露凭据。关闭时不向模型提供 web_search/web_fetch，拒绝网络类 MCP 与 HTTP MCP 调用，并阻止常见联网命令（curl/wget/ssh/git clone/git fetch/pip/npm/cargo install/apt/pacman 等）；系统提示也会要求模型不要联网。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "Agent、编程助手与 MCP 外部工具", p);
    for text in [
        "• /agent：不带参数切换 Agent 模式（输入框标题显示 Agent 与计划步数）；/agent on|off 显式开关；/agent status 查看状态；/agent <任务> 开启 Agent 模式并提交任务。Agent 模式下系统提示要求先用 update_plan 记录步骤、自主连续调用文件/命令/MCP 工具、运行构建或测试验证并修复失败，完成后报告修改文件与验证结果。",
        "• 编程助手命令：/code <需求>、/explain <目标>（只读讲解）、/review <目标>（审查）、/fix <问题>（定位并修复）、/test <目标>（运行测试并分析）；提交后使用当前后端，本地模型可自动调用文件/命令/MCP 工具并按权限请求授权。",
        "• MCP 外部工具：通过 config.toml 的 [[mcp_servers]] 或 /mcp add 挂载（transport=stdio 子进程换行 JSON-RPC，或 transport=http Streamable HTTP/SSE）。/mcp 列出服务器状态与工具；/mcp refresh 重新连接发现 tools/list；/mcp call <服务器> <工具> [JSON] 主动执行 tools/call；/mcp enable|disable <名称>、/mcp remove <名称>。",
        "• MCP 工具以 mcp__<服务器>__<工具> 暴露给本地模型；工具类别按原始工具名归类，写入/命令/其他类工具同样遵循 F2 服务设置 → 模型权限审批策略与类别开关（读取类自动允许）。MCP 调用结果会写入当前会话的系统消息与工具调用面板。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "系统命令行窗口（真实 PTY 终端）", p);
    for text in [
        "• 真实系统终端：聚焦窗口（Alt+4 / 点击）后惰性启动当前用户登录 Shell（Unix 读取 $SHELL，回退 /bin/bash、/bin/zsh、/bin/sh 并带 -l；Windows 使用 COMSPEC），通过 PTY + vt100 终端模拟直接交互。具备完整系统终端能力：PATH/别名/函数/环境变量/管道/重定向/多行提示符/后台任务，以及 vim、htop、ssh 等交互式与全屏程序（支持备用屏幕与光标定位）。",
        "• 输入与按键：字符、中文/IME、粘贴（支持 bracketed paste）和所有编辑/控制键直接交给 Shell；Tab 是 Shell 原生补全（命令、选项、路径、中文文件名与用户自定义补全规则全部可用）；↑/↓/←/→ 用于 Shell 历史与行内光标；Enter 执行；Ctrl+C 等控制键透传。Esc 作为按键交给 Shell（例如 vim/取消），离开终端焦点请用 Alt+1/2/3/4 或点击其他窗格（Shift+←/→ 已取消）。PageUp/PageDown 在普通屏幕滚动回滚缓冲，全屏程序（备用屏幕）中透传给程序；鼠标滚轮同样滚动回滚。",
        "• 尺寸与生命周期：右列加宽为 45%（左列 55%），聚焦时终端占满右列，失焦恢复默认分栏；窗口尺寸变化会同步 PTY 大小（SIGWINCH）。工作目录初始为当前会话项目真实地址（未设置回退进程 cwd），切换项目/会话时若终端已启动会自动发送 cd -- <项目地址>。Shell 退出后标题显示已退出，聚焦时按 Enter 可重启；退出 RMAT 或重启时终止子 Shell。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "项目地址与项目会话", p);
    for text in [
        "• /project [项目路径]：不带参数打开项目选择器；带路径设置当前会话项目地址（展开 ~/相对路径、折叠 ./..、解析软链接，立即创建并保存/显示系统真实绝对路径），清空参数需在编辑器中留空保存。当前项目地址显示在侧栏（窗口高度足够时）与头部/历史预览中；本地模型工具、系统命令行与会话存储都使用同一真实路径。",
        "• 项目选择器：↑↓ 选择项目（全部项目 / 各项目路径，仅统计当前模型的会话数、最近时间、当前会话标记与筛选标记）；Enter 按该项目筛选并打开历史记录，可预览并选择打开对应会话；S 将选中项目设为当前会话项目；E 编辑当前会话项目地址（支持粘贴，留空清除）；x 删除选中项目对应的本地所有历史记录和文件（弹出确认面板，Enter 确认 / Esc 取消，删除项目 .rmat/ 整个目录、全局缓存/工作区引用/项目登记，保留项目源码与 .rmat 之外文件；正在生成时禁止删除）；R 刷新；Esc 关闭。",
        "• 历史会话记录（F2 服务设置 → 模型 → 历史会话；旧 /history 面板）：只列出当前激活模型（当前后端 + 模型）且属于当前项目的历史会话；切换模型或当前项目后自动更新范围与当前高亮；每个会话显示项目地址与预览；按 P 打开项目选择器（选择项目并切换当前项目）；选中会话按 x 弹出删除确认（删除该会话本地历史、明细目录、DSH 本地缓存/隐藏远端；Enter 确认 / Esc 取消），按 X 删除当前项目或选中会话关联项目的本地全部历史，正在生成时阻止删除；新建会话入口不可删除。",
        "• 本地 Strata / 自定义提供方：项目地址用于项目分组/筛选与继承，并严格决定会话与导出文件的保存目录（<项目>/.rmat/sessions 与 <项目>/.rmat/exports）；切换项目会把会话文件迁移到新项目目录。",
        "• 在线 DSH：新会话项目地址作为项目根；配置了保存位置时 session/create 的 cwd 为 <项目文件夹>/PRJ（未配置时回退项目地址/权限工作区/服务端默认目录）；已有远端会话工作目录固定，切换项目地址会保留旧项目缓存并重置活动会话，下一次发送在新项目创建 DSH 会话；连接后远端 cwd 会自动同步到项目列表。",
    ] {
        for line in wrap_line(text, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
        }
    }

    help_section(&mut lines, "系统监控侧栏", p);
    for text in [
        "• 侧栏 Logo 下方实时显示 CPU（总使用率、线程数与温度）、GPU（利用率与温度）、显存、内存、磁盘使用量与硬盘温度，以及当前系统时间（MM-DD HH:MM:SS），约每秒刷新。",
        "• GPU 数据来自 nvidia-smi；CPU 温度来自 hwmon（coretemp/k10temp/cpu_thermal 等）或 thermal_zone，硬盘温度来自 NVMe/drivetemp 等 hwmon；无传感器时显示「—」。内存/磁盘来自 /proc/meminfo 与 statvfs。",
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
    let modal = draw_modal(frame, p, 92, 30, "登录在线 DSH", p.purple);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut y = inner.y;
    let end_y = inner.y + content_h as u16;
    let mut cursor_pos: Option<(u16, u16)> = None;

    let intro = "在线 DSH = 自建 DeepSeek Harness Web（dsh web）。推荐按 Ctrl+L 一键连接：自动启动本机 dsh web 并复用 dst/dsh 在 ~/.dsh 中的登录凭据，无需填写地址/Token。手动填写时：地址为 dsh web 启动地址，令牌是启动日志 ?token= 后的 DSH Web Token（不是 DeepSeek API Key）；platform.deepseek.com / api.deepseek.com 不是 DSH，DeepSeek 官方 API 请用 config.toml [[providers]]（base_url=https://api.deepseek.com/v1 + api_key）。反向代理 Basic Auth 时填写用户名/密码。";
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
            let hint = display_fit(field.hint, text_rect.width as usize);
            frame.render_widget(
                Paragraph::new(Span::styled(
                    hint,
                    Style::default().fg(p.muted).bg(if focused { p.panel_alt } else { p.bg }),
                )),
                text_rect,
            );
        } else {
            let shown = display_fit(&display, text_rect.width as usize);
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
                    display_fit(field.hint, width.saturating_sub(6)),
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
                "  Tab/↑↓ 切换字段 · Ctrl+L 本机 DSH 一键连接（复用 dst/dsh 登录）· Ctrl+U 清空 · Esc 取消",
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

// ───────────────────────────── F2 快速配置：DeepSeek API Key ─────────────────────────────

pub(super) fn draw_deepseek_key(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 90, 17, "DeepSeek API Key 快速连接", p.accent2);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut y = inner.y;
    let end_y = inner.y + content_h as u16;
    let mut cursor_pos: Option<(u16, u16)> = None;

    let intro = "输入 DeepSeek 开放平台 API Key（platform.deepseek.com → API keys）。服务器固定 https://api.deepseek.com/v1；验证通过后自动创建提供方、AES-256-GCM 加密保存并切换连接。";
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

    let submitting = app.deepseek_key_submitting;
    let focused = !submitting;
    if y + 3 <= end_y {
        let field = &app.deepseek_key_field;
        let box_rect = Rect::new(inner.x, y, inner.width, 3);
        let title = if submitting {
            " DeepSeek API Key · 验证中… ".to_string()
        } else if focused {
            " DeepSeek API Key · 编辑中 ".to_string()
        } else {
            " DeepSeek API Key ".to_string()
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if focused { p.accent2 } else { p.border }))
            .style(Style::default().bg(if focused { p.panel_alt } else { p.bg }))
            .title(Span::styled(
                title,
                Style::default()
                    .fg(if focused { p.accent2 } else { p.muted })
                    .bg(if focused { p.panel_alt } else { p.bg })
                    .add_modifier(Modifier::BOLD),
            ));
        let box_inner = block.inner(box_rect);
        frame.render_widget(block, box_rect);
        let text_rect = Rect::new(box_inner.x + 1, box_inner.y, box_inner.width.saturating_sub(2), 1);
        if field.value.is_empty() {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    display_fit(field.hint, text_rect.width as usize),
                    Style::default().fg(p.muted).bg(if focused { p.panel_alt } else { p.bg }),
                )),
                text_rect,
            );
        } else {
            let display = field.display_value();
            frame.render_widget(
                Paragraph::new(Span::styled(
                    display_fit(&display, text_rect.width as usize),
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

    if submitting {
        if y < end_y {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    format!("{} 正在验证 API Key 并读取 DeepSeek 模型列表…", spinner_frame(app.tick)),
                    Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                )),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
        y += 1;
    } else if y < end_y {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "提示：API Key 仅在验证成功后写入 config.toml 并自动加密（不写入日志/会话）；无效 Key 不会保存。",
                Style::default().fg(p.muted).bg(p.panel),
            )),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }
    if let Some(err) = &app.deepseek_key_error {
        let style = Style::default().fg(p.red).bg(p.panel);
        let prefix_style = Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD);
        for line in wrapped_line(err, width, "✖ ", "  ", style, prefix_style).into_iter().take(2) {
            if y < end_y {
                frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            }
            y += 1;
        }
    }

    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if submitting {
        Line::from(Span::styled(
            "正在验证；Esc 可取消本次验证（不会保存 Key）。",
            Style::default().fg(p.muted).bg(p.panel),
        ))
    } else {
        footer_keys(&[("Enter", "验证并连接"), ("Ctrl+U", "清空"), ("Esc", "取消")], p)
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
    if let Some((cx, cy)) = cursor_pos {
        let max_x = inner.x + inner.width.saturating_sub(1);
        let max_y = inner.y + content_h.saturating_sub(1) as u16;
        frame.set_cursor_position(Position::new(cx.min(max_x), cy.min(max_y)));
    }
}

// ───────────────────────────── DeepSeek 账号网页登录 ─────────────────────────────

pub(super) fn draw_account_auth(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 98, 22, "DeepSeek 账号网页登录", p.purple);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut y = inner.y;
    let end_y = inner.y + content_h as u16;
    let has_url = !app.account_auth_url.is_empty();
    let status = if app.account_auth_status.is_empty() {
        "正在准备 DeepSeek 账号登录…".to_string()
    } else {
        app.account_auth_status.clone()
    };
    let icon = if app.account_auth_error.is_some() {
        "✖".to_string()
    } else {
        spinner_frame(app.tick).to_string()
    };
    if y < end_y {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!("{icon} "),
                    Style::default().fg(p.purple).bg(p.panel).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    display_fit(&status, width.saturating_sub(4)),
                    Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
                ),
            ])),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 1;
    }
    y = y.saturating_add(1);
    let intro = "浏览器会打开 DeepSeek 平台登录页（可用用户名/密码、短信/邮箱验证码）；授权成功后 RMAT 会连接本机 DSH，并检测 DeepSeek 账号能否正常访问及是否有可运行模型；检测通过才显示已登录并切换到该账号模型，无需再输入 API Key。";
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
    if has_url {
        if y < end_y {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "登录链接（若浏览器未自动打开，可复制到浏览器访问）：",
                    Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                )),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
        y += 1;
        for line in wrap_line(&app.account_auth_url, width) {
            if y >= end_y {
                break;
            }
            frame.render_widget(
                Paragraph::new(Span::styled(line, Style::default().fg(p.text).bg(p.panel))),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;
        }
        y = y.saturating_add(1);
    }
    if let Some(err) = &app.account_auth_error {
        let style = Style::default().fg(p.red).bg(p.panel);
        let prefix_style = Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD);
        for line in wrapped_line(err, width, "✖ ", "  ", style, prefix_style).into_iter().take(3) {
            if y < end_y {
                frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            }
            y += 1;
        }
        if y < end_y {
            let hint = if err.contains("dsh") || err.contains("本机 DSH") || err.contains("未找到") {
                "需要本机已安装 dsh（可用 rmat login --local 检查）；也可取消后在 F2 服务设置 → 在线服务使用 DeepSeek API Key 快速连接。"
            } else {
                "请确认 DeepSeek 账号授权有效、网络可访问且存在可用的 DeepSeek 账号模型；按 R 可重新登录，或在 F2 服务设置 → 在线服务使用 DeepSeek API Key 快速连接。"
            };
            for line in wrap_line(hint, width).into_iter().take(2) {
                if y < end_y {
                    frame.render_widget(
                        Paragraph::new(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))),
                        Rect::new(inner.x, y, inner.width, 1),
                    );
                }
                y += 1;
            }
        }
    }
    let checking = app.dsh_switch_after_connect
        || matches!(app.deepseek_account_check, DeepSeekAccountCheckState::Checking);
    let footer = if checking && app.account_auth_error.is_none() {
        "正在连接 DSH 并检测 DeepSeek 账号访问与模型运行能力…（Esc 关闭）"
    } else if !has_url && app.account_auth_error.is_none() {
        "正在准备登录链接…（Esc 取消）"
    } else if !has_url && app.account_auth_error.is_some() {
        "R 重新网页登录 · Esc 关闭"
    } else {
        "O 再次打开浏览器 · R 重新生成登录链接 · Esc 取消"
    };
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(Span::styled(footer, Style::default().fg(p.muted).bg(p.panel))),
        footer_rect,
    );
}

// ───────────────────────────── 删除本地历史确认 ─────────────────────────────

pub(super) fn draw_history_delete(frame: &mut Frame, app: &mut App, p: &Palette) {
    let Some(state) = app.history_delete.as_ref() else {
        return;
    };
    let modal = draw_modal(frame, p, 108, 26, "删除历史记录 · Enter 确认 / Esc 取消", p.red);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let warning_style = Style::default().fg(p.red).bg(p.panel).add_modifier(Modifier::BOLD);
    let text_style = Style::default().fg(p.text).bg(p.panel);
    let muted = Style::default().fg(p.muted).bg(p.panel);
    macro_rules! pushw {
        ($text:expr, $style:expr) => {{
            let text: String = $text;
            for line in wrap_line(&text, width.saturating_sub(2).max(8)) {
                lines.push(Line::from(Span::styled(format!("  {line}"), $style)));
            }
        }};
    }
    let blank = |lines: &mut Vec<Line<'static>>| lines.push(Line::from(""));
    match &state.target {
        HistoryDeleteTarget::Conversation { id, title, backend, project_path, remote_only } => {
            pushw!("确认删除选中的本地历史会话？".to_string(), warning_style);
            blank(&mut lines);
            pushw!(format!("目标会话：{title}"), text_style);
            pushw!(format!("会话 ID：{id}"), muted);
            pushw!(format!("后端：{}", app.backend_name_for_key(backend)), muted);
            pushw!(
                format!(
                    "项目：{}",
                    if project_path.trim().is_empty() {
                        "（未设置项目，保存在全局数据目录）"
                    } else {
                        project_path
                    }
                ),
                muted
            );
            blank(&mut lines);
            pushw!("将删除该对话对应的本地所有历史记录和文件：".to_string(), warning_style);
            pushw!(
                "• 会话文件（<项目>/.rmat/sessions/<id>.json 或全局 sessions/<id>.json）".to_string(),
                text_style
            );
            pushw!(
                "• 对话明细文件夹（.rmat/conversations/<id>/ 或全局 conversations/<id>/）".to_string(),
                text_style
            );
            pushw!(
                "• 该会话的本机 DSH 缓存、工作区/模型引用；若为当前会话将重置当前会话".to_string(),
                text_style
            );
            if *remote_only || matches!(backend, BackendKind::Dsh) {
                pushw!(
                    "• DSH 远端服务器上的会话不会被删除；本地删除后会在历史列表中隐藏该远端会话".to_string(),
                    muted
                );
            }
            blank(&mut lines);
            pushw!("此操作不可恢复。按 Enter 确认删除，按 Esc 取消。".to_string(), warning_style);
        }
        HistoryDeleteTarget::Project { path, count } => {
            pushw!("确认删除选中项目对应的本地所有历史记录和文件？".to_string(), warning_style);
            blank(&mut lines);
            pushw!(format!("目标项目：{path}"), text_style);
            pushw!(format!("关联本地会话：约 {count} 个"), muted);
            blank(&mut lines);
            pushw!("将删除该项目对应的本地所有历史记录和文件：".to_string(), warning_style);
            pushw!("• 项目内 <项目>/.rmat/ 整个目录（sessions 会话、conversations 对话明细、exports 导出等本地文件）".to_string(), text_style);
            pushw!(
                "• 全局缓存中属于该项目的会话文件、对话明细目录、工作区/模型引用、DSH 本地缓存/隐藏远端会话"
                    .to_string(),
                text_style
            );
            pushw!(
                "• 项目登记记录（projects.json）；若为当前项目将清除当前项目地址并重置当前会话".to_string(),
                text_style
            );
            pushw!(
                "不会删除项目源码目录或 .rmat 之外的其他文件；DSH 远端服务器历史不会删除。".to_string(),
                muted
            );
            blank(&mut lines);
            pushw!("此操作不可恢复。按 Enter 确认删除，按 Esc 取消。".to_string(), warning_style);
        }
    }
    let body_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), body_rect);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(&[("Enter", "确认删除所有对应文件"), ("Esc", "取消")], p)),
        footer_rect,
    );
}

// ───────────────────────────── 本地联网密码确认 ─────────────────────────────

pub(super) fn draw_network_auth(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 86, 18, "开启本地模型联网 · 系统密码确认", p.accent2);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let muted = Style::default().fg(p.muted).bg(p.panel);
    let text = Style::default().fg(p.text).bg(p.panel);
    let warning = Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD);
    let pushw = |lines: &mut Vec<Line<'static>>, s: &str, style: Style| {
        for part in wrap_line(s, width.saturating_sub(4).max(8)) {
            lines.push(Line::from(Span::styled(format!("  {part}"), style)));
        }
    };
    pushw(&mut lines, "本地模型联网默认关闭，仅本次会话有效；每次开启都需要验证系统密码（sudo）。", warning);
    pushw(
        &mut lines,
        "开启后本地模型才可使用 web_search / web_fetch 等联网功能，仍受 F2 服务设置 → 模型权限（网络访问权限）与审批策略约束；关闭立即生效。",
        muted,
    );
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("  系统密码（输入不显示）", text)));
    let total = app.network_auth_editor.char_count();
    let cursor = app.network_auth_editor.cursor.min(total);
    let visible = width.saturating_sub(10).max(12);
    let start = if cursor >= visible { cursor + 1 - visible } else { 0 };
    let end = (start + visible).min(total);
    let mut masked = String::new();
    if start > 0 {
        masked.push('…');
    }
    for i in start..end {
        if i == cursor {
            masked.push('▌');
        }
        masked.push('•');
    }
    if cursor >= end {
        masked.push('▌');
    }
    lines.push(Line::from(vec![
        Span::styled("  ", Style::default().bg(p.panel)),
        Span::styled(
            format!(" {masked} "),
            Style::default().fg(p.accent).bg(p.panel_alt).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  Enter 验证并开启 / Esc 取消", muted),
    ]));
    if app.network_auth_submitting {
        lines.push(Line::from(Span::styled(
            format!("  {} 正在验证系统密码…（Esc 取消）", spinner_frame(app.tick)),
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
    } else if let Some(err) = &app.network_auth_error {
        for part in wrap_line(&format!("✖ {err}"), width.saturating_sub(4).max(8)) {
            lines.push(Line::from(Span::styled(format!("  {part}"), Style::default().fg(p.red).bg(p.panel))));
        }
    }
    lines.push(Line::from(""));
    pushw(
        &mut lines,
        "验证通过后开启仅本次会话生效；密码不会保存到磁盘、历史记录或日志；重启 RMAT / 关闭联网后需重新验证。",
        muted,
    );
    let body_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), body_rect);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(&[("Enter", "验证并开启"), ("Esc", "取消")], p)),
        footer_rect,
    );
}

// ───────────────────────────── 已暂存附件列表 ─────────────────────────────

pub(super) fn draw_staged_attachments(frame: &mut Frame, app: &mut App, p: &Palette) {
    let count = app.pending_attachments.len();
    let wanted_h = ((count * 2 + 7) as u16).clamp(12, 30);
    let modal = draw_modal(frame, p, 100, wanted_h, "已暂存附件 · Alt+U 查看/删除", p.accent2);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let body_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let muted = Style::default().fg(p.muted).bg(p.panel);
    lines.push(Line::from(Span::styled(
        format!("  共 {count} 个待发送附件（最多 8 个；随下一条消息上传；删除仅移除暂存项，不影响磁盘文件）"),
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));
    if app.pending_attachments.is_empty() {
        for line in wrap_line(
            "暂存列表为空：按 Alt+→ 选择文件/图像/音频类型并输入路径，或输入 /attach <路径> 添加；添加后可按 Alt+U 或 /attach list 查看。",
            width.saturating_sub(4).max(8),
        ) {
            lines.push(Line::from(Span::styled(format!("  {line}"), muted)));
        }
    } else {
        let selected = app.staged_selected.min(count - 1);
        let visible_items = ((content_h.saturating_sub(3)) / 2).max(1);
        let start = selected.saturating_sub(visible_items - 1);
        let end = (start + visible_items).min(count);
        for (idx, att) in app.pending_attachments.iter().enumerate().skip(start).take(end - start) {
            let is_selected = idx == selected;
            let bg = if is_selected { p.panel_alt } else { p.panel };
            let marker = if is_selected { "▸ " } else { "  " };
            let line1 = vec![
                Span::styled(
                    format!("  {marker}{}. [{}] ", idx + 1, att.kind.label()),
                    Style::default()
                        .fg(if is_selected { p.accent } else { p.muted })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    display_fit(&att.name, width.saturating_sub(22)),
                    Style::default().fg(p.text).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  · 约 {} tok", att.estimated_tokens()),
                    Style::default().fg(p.muted).bg(bg),
                ),
            ];
            lines.push(Line::from(line1));
            let path = att.path.as_deref().unwrap_or("（无本地路径/内联数据）");
            let detail = format!("{} · {} 字节 · {}", att.mime, att.size_bytes, path);
            lines.push(Line::from(vec![
                Span::styled("       ", Style::default().bg(bg)),
                Span::styled(
                    display_fit(&detail, width.saturating_sub(8)),
                    Style::default().fg(p.muted).bg(bg),
                ),
            ]));
        }
        if end < count {
            lines.push(Line::from(Span::styled(
                format!("  … 其余 {} 个（↑↓ 选择可自动滚动显示）", count - end),
                muted,
            )));
        }
    }
    frame.render_widget(Paragraph::new(Text::from(lines)).style(Style::default().bg(p.panel)), body_rect);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓", "选择"), ("x / Del", "删除选中"), ("c", "清空全部"), ("Esc", "关闭")],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── Strata 控制台 ─────────────────────────────

pub(super) fn draw_strata(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal =
        draw_modal(frame, p, 98, 30, "本地后端控制台 · Strata（本地推理；/strata 或自定义快捷键）", p.accent);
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
            "   本地后端 · 本地内置推理：完全在本机运行，模型与数据不离开这台电脑".to_string(),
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
                display_fit(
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
    let model_scope = format!("{} · {}", app.backend_display_name(), app.active_model_label());
    let project_path = app.current_project_path();
    let project_label = if project_path.trim().is_empty() {
        "（未设置项目）".to_string()
    } else {
        project_path.clone()
    };
    let all_projects = app.history_all_projects;
    let own_key = app.shortcut_key_label("model_sessions");
    let own_key_label = if own_key == "—" { "/model_sessions".to_string() } else { own_key };
    let title = if all_projects {
        format!("模型会话 · {own_key_label} · 当前模型 {model_scope} · 全部项目 · 共 {count} 条 · Enter 切换")
    } else {
        format!(
            "历史会话 · 当前模型 {model_scope} · 当前项目 {} · 共 {count} 条 · Enter 打开",
            display_fit(&project_label, 34)
        )
    };
    let modal = draw_modal(frame, p, 124, 34, &title, p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let list_w = (((width as u32) * 42) / 100).max(34).min(width.saturating_sub(40).max(34) as u32) as usize;
    let preview_w = width.saturating_sub(list_w + 2);
    let list_rect = Rect::new(inner.x, inner.y, list_w as u16, content_h as u16);
    let sep_x = inner.x + list_w as u16;
    let preview_rect = Rect::new(sep_x + 2, inner.y, preview_w as u16, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if app.history_entries.is_empty() {
        let empty_msg = if all_projects {
            "当前激活模型暂无任何项目的历史会话；按 N 新建、P 选择项目或 R 刷新。"
        } else {
            "当前激活模型在当前项目下暂无历史会话；按 N 新建、P 切换项目或 R 刷新。"
        };
        frame.render_widget(
            Paragraph::new(Span::styled(empty_msg, Style::default().fg(p.muted).bg(p.panel))),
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
                    display_fit(entry.title.trim_start_matches("＋ "), list_w.saturating_sub(4)),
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
                    display_fit(&plain_title(&entry.title), title_w),
                    Style::default().fg(p.text).bg(base_bg).add_modifier(Modifier::BOLD),
                ));
            }
            fill_row_bg(&mut first, list_w, base_bg);
            left_lines.push(Line::from(first));
            // 第二行：详情（F3 全部项目模式追加项目地址，便于区分同名会话）
            let row_detail = if all_projects && !entry.is_new {
                let project_label = if entry.project_path.trim().is_empty() {
                    "（未设置项目）"
                } else {
                    entry.project_path.trim()
                };
                format!("{} · 项目 {}", entry.detail, project_label)
            } else {
                entry.detail.clone()
            };
            let mut second = vec![
                Span::styled("   ", Style::default().bg(base_bg)),
                Span::styled(
                    display_fit(&row_detail, list_w.saturating_sub(4)),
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
        let project_label = if entry.project_path.trim().is_empty() {
            "（未设置项目）".to_string()
        } else {
            entry.project_path.clone()
        };
        for part in wrap_line(&format!("项目：{project_label}"), preview_w) {
            lines.push(Line::from(Span::styled(
                part,
                Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
            )));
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
            ("Enter", if all_projects { "切换/新建" } else { "打开/新建" }),
            ("N", "新建"),
            ("P", "选择项目"),
            ("x", "删除会话"),
            ("X", "删除项目"),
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
                let mut head = vec![Span::styled(
                    " 你",
                    Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
                )];
                if let Some(timing) = request_timing(messages, idx, None, false, now_millis()) {
                    head.push(Span::styled(
                        format!(" · 提交 {}", format_timestamp_secs(timing.submitted_at)),
                        Style::default().fg(p.muted).bg(p.panel),
                    ));
                    head.push(Span::styled(
                        match timing.elapsed_ms {
                            Some(ms) => format!(" · 总耗时 {}", format_duration_ms(ms)),
                            None => " · 总耗时 —".to_string(),
                        },
                        Style::default().fg(p.accent2).bg(p.panel),
                    ));
                }
                out.push(Line::from(head));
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
                    " RMAT",
                    Style::default().fg(p.purple).bg(p.panel).add_modifier(Modifier::BOLD),
                )];
                if let Some(model) = &msg.model
                    && !model.trim().is_empty()
                {
                    head.push(Span::styled(format!(" · {model}"), Style::default().fg(p.muted).bg(p.panel)));
                }
                if let Some(stats) = &msg.stats {
                    head.push(Span::styled(
                        format!(" · {} tok", human_tokens(stats.total())),
                        Style::default().fg(p.muted).bg(p.panel),
                    ));
                }
                out.push(Line::from(head));
                if let Some(reasoning) = msg.reasoning.as_deref().filter(|r| !r.trim().is_empty()) {
                    let snippet = display_fit(reasoning, content_w.saturating_sub(8));
                    out.push(Line::from(Span::styled(
                        format!("⋯ 思考：{snippet}"),
                        Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
                    )));
                }
                for tool in &msg.tool_calls {
                    let line = format!("⚙ {}  {}", tool.name, tool.summary);
                    out.push(Line::from(Span::styled(
                        format!("  {}", display_fit(&line, content_w)),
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

pub(super) fn draw_models(frame: &mut Frame, app: &mut App, p: &Palette) {
    let title = "模型选择（旧 /model 面板；F2 服务设置为统一入口）".to_string();
    let modal = draw_modal(frame, p, 118, 52, &title, p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let focus_services = app.picker_focus_services;
    let services: Vec<crate::app::LocalServiceEntry> = app.local_services.clone();
    let service_rows = if focus_services { 6usize } else { 3usize }.min(services.len().max(1));
    let service_block_h = 1 + service_rows + 1 + 1;
    let picker_h = content_h.saturating_sub(service_block_h).max(3);
    let mut lines: Vec<Line<'static>> = Vec::new();

    let mut service_header = vec![
        Span::styled(
            if focus_services { "▸ 本地模型服务 " } else { "  本地模型服务 " },
            Style::default()
                .fg(if focus_services { p.accent } else { p.muted })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("（检查系统已配置/检测到的本地服务 · Tab 切换服务/模型 · 共 {} 个）", services.len()),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ];
    if let Some((msg, err)) = &app.local_service_op_msg {
        service_header.push(Span::styled(
            format!(" · {msg}"),
            Style::default().fg(if *err { p.red } else { p.green }).bg(p.panel),
        ));
    }
    lines.push(Line::from(service_header));
    if services.is_empty() {
        lines.push(Line::from(Span::styled(
            "  尚未检测到本地模型服务：按 R 重新检查；Strata / Ollama / LM Studio / vLLM / llama.cpp 等会列在这里。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
        for _ in 1..service_rows {
            lines.push(Line::from(""));
        }
    } else {
        let sel = app.local_service_selected.min(services.len() - 1);
        let start = if sel >= service_rows { sel + 1 - service_rows } else { 0 };
        for (idx, svc) in services.iter().enumerate().skip(start).take(service_rows) {
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let name_color = if svc.active_backend { p.green } else { p.text };
            let status = if svc.running { "● 运行中" } else { "○ 未运行" };
            let cli = if svc.cli_name.trim().is_empty() {
                String::new()
            } else if svc.cli_available {
                format!(" · 命令 {} 可用", svc.cli_name)
            } else {
                format!(" · 命令 {} 未找到", svc.cli_name)
            };
            let pid = svc.pid.map(|p| format!(" · PID {p}")).unwrap_or_default();
            let current = if svc.current_model.trim().is_empty() {
                String::new()
            } else {
                format!(" · 当前 {}", svc.current_model)
            };
            let row_text = format!(
                "{}  [{}] {} · {} · {} 个模型{} · {} · {}{}{}",
                status,
                svc.source_label,
                svc.name,
                svc.base_url,
                svc.models.len(),
                current,
                svc.state,
                if svc.configured { "已配置" } else { "预置/未配置" },
                cli,
                pid
            );
            let mut spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate_display(&row_text, width.saturating_sub(2)),
                    Style::default().fg(if svc.running { p.green } else { p.muted }).bg(bg),
                ),
                Span::styled("", Style::default().fg(name_color).bg(bg)),
            ];
            fill_row_bg(&mut spans, width, bg);
            lines.push(Line::from(spans));
        }
        for _ in services.len().min(service_rows)..service_rows {
            lines.push(Line::from(""));
        }
    }
    lines.push(Line::from(Span::styled("─".repeat(width), Style::default().fg(p.border).bg(p.panel))));
    lines.push(Line::from(vec![
        Span::styled(
            if focus_services { "  模型选择 " } else { "▸ 模型选择 " },
            Style::default()
                .fg(if focus_services { p.muted } else { p.accent })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "（全部检测到的本地 / 在线模型 · 激活绿色高亮 · Tab 切换焦点）",
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));

    let entries: Vec<PickerEntry> = app.picker_entries.clone();
    if entries.is_empty() {
        lines.push(Line::from(Span::styled(
            "  没有可用模型；请按 R 刷新本地服务与提供方探测。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let mut start = app.picker_scroll.min(entries.len().saturating_sub(1));
        for _ in 0..entries.len() {
            let sel = app.picker_selected.min(entries.len() - 1);
            if sel < start {
                start = sel;
                continue;
            }
            let rows: usize = (start..=sel).count() * 2;
            if rows > picker_h && start < sel {
                start += 1;
                continue;
            }
            break;
        }
        app.picker_scroll = start;
        let mut picker_lines: Vec<Line<'static>> = Vec::new();
        for (idx, entry) in entries.iter().enumerate().skip(start) {
            if entry.header {
                if !picker_lines.is_empty() {
                    picker_lines.push(Line::from(""));
                }
                picker_lines.push(Line::from(vec![
                    Span::styled("─ ", Style::default().fg(p.border).bg(p.panel)),
                    Span::styled(
                        display_fit(&entry.title, width.saturating_sub(4)),
                        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                    ),
                ]));
                continue;
            }
            let selected = !focus_services && idx == app.picker_selected.min(entries.len() - 1);
            let base_bg = if selected { p.panel_alt } else { p.panel };
            let marker_style = Style::default()
                .fg(if selected { p.accent } else { p.border })
                .bg(base_bg)
                .add_modifier(Modifier::BOLD);
            let title_style = if entry.current {
                Style::default().fg(p.green).bg(base_bg).add_modifier(Modifier::BOLD)
            } else if selected {
                Style::default().fg(p.text).bg(base_bg).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.text).bg(base_bg)
            };
            let mut first = vec![
                Span::styled(if selected { "▸ " } else { "  " }, marker_style),
                Span::styled(display_fit(&entry.title, width.saturating_sub(12)), title_style),
            ];
            if entry.current {
                first.push(Span::styled(
                    "  ● 当前激活",
                    Style::default().fg(p.green).bg(base_bg).add_modifier(Modifier::BOLD),
                ));
            } else {
                first.push(Span::styled("  ○ 未激活", Style::default().fg(p.muted).bg(base_bg)));
            }
            fill_row_bg(&mut first, width, base_bg);
            picker_lines.push(Line::from(first));
            let mut second = vec![
                Span::styled("    ", Style::default().bg(base_bg)),
                Span::styled(
                    display_fit(&entry.detail, width.saturating_sub(5)),
                    Style::default().fg(p.muted).bg(base_bg),
                ),
            ];
            fill_row_bg(&mut second, width, base_bg);
            picker_lines.push(Line::from(second));
        }
        lines.extend(picker_lines.into_iter().take(picker_h));
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, lines, p);
    let footer = if focus_services {
        footer_keys(
            &[
                ("↑↓", "选择服务"),
                ("Tab", "模型选择"),
                ("S", "启动"),
                ("X", "停止"),
                ("T", "重启"),
                ("V", "检测"),
                ("E", "配置"),
                ("Enter", "启停"),
                ("R", "刷新"),
                ("Esc", "关闭"),
            ],
            p,
        )
    } else {
        footer_keys(
            &[
                ("↑↓", "选择模型"),
                ("←→", "DSH档位"),
                ("Tab", "本地服务"),
                ("Enter", "切换模型/后端"),
                ("R", "刷新"),
                ("Esc", "关闭"),
            ],
            p,
        )
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── F4 本地服务配置编辑 ─────────────────────────────

pub(super) fn draw_local_service_config(frame: &mut Frame, app: &mut App, p: &Palette) {
    let Some(form) = app.local_service_editor.as_ref() else {
        return;
    };
    let title = format!("本地模型服务配置 · {}（Enter 保存 · Esc 取消）", form.name);
    let modal = draw_modal(frame, p, 104, 30, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 32 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        " 配置实时保存到默认配置目录 config.toml；启动/停止/重启/查找下载命令由服务设置面板执行。",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));
    let label_w = 14usize;
    for (idx, field) in form.fields.iter().enumerate() {
        let selected = idx == form.focus;
        let bg = if selected { p.panel_alt } else { p.panel };
        let label_shown = display_fit(field.label, label_w);
        let pad = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let byte = crate::util::byte_index(&field.editor.text, field.editor.cursor);
        let mut text = String::with_capacity(field.editor.text.len() + 4);
        text.push_str(&field.editor.text[..byte]);
        text.push('▌');
        text.push_str(&field.editor.text[byte..]);
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default()
                    .fg(if selected { p.accent } else { p.border })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label_shown}{}", " ".repeat(pad)),
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                display_fit(&text, width.saturating_sub(label_w + 3)),
                Style::default().fg(p.text).bg(bg),
            ),
        ];
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
        lines.push(Line::from(Span::styled(
            format!("    {}", field.hint),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    if let Some(err) = &form.error {
        lines.push(Line::from(""));
        for line in wrap_line(&format!("✖ {err}"), width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.red).bg(p.panel))));
        }
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(&[("Tab/↑↓", "切换字段"), ("Enter", "保存"), ("Esc", "取消")], p)),
        footer_rect,
    );
}

// ───────────────────────────── F6 本地模型更换选择器 ─────────────────────────────

pub(super) fn draw_local_model_picker(frame: &mut Frame, app: &mut App, p: &Palette) {
    let target = app.local_model_picker_target.as_ref();
    let target_label = target
        .map(|m| format!("{} · {}", m.backend_label(), m.name))
        .unwrap_or_else(|| "本地模型".to_string());
    let title = format!("更换本地模型 · 目标 {target_label}");
    let modal = draw_modal(frame, p, 114, 44, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 32 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let scan_msg = if app.local_disk_models_scanning {
        "正在扫描硬盘本地模型…".to_string()
    } else if let Some(err) = &app.local_disk_models_error {
        format!("硬盘扫描失败：{err}")
    } else if let Some(last) = app.local_disk_models_last_scan {
        format!(
            "硬盘模型 {} 个有效可用 · 每 5 秒自动监测 · {} 秒前扫描",
            app.local_disk_models.len(),
            last.elapsed().as_secs()
        )
    } else {
        "等待硬盘本地模型扫描…".to_string()
    };
    lines.push(Line::from(Span::styled(
        format!(
            " {scan_msg} · 候选共 {} 个（硬盘 + 本地服务模型）· Enter 更换当前模型",
            app.local_model_candidates.len()
        ),
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));
    let list_h = content_h.saturating_sub(lines.len() + 1).max(3);
    let list = app.local_model_candidates.clone();
    if list.is_empty() {
        lines.push(Line::from(Span::styled(
            " 尚未发现可用本地模型：按 R 重新扫描（会在 ~/.ollama/models、~/.lmstudio/models、~/.cache/huggingface/hub、llama.cpp/strata 目录及服务 model_dir 查找 .gguf/.safetensors 等模型文件）。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let sel = app.local_model_picker_selected.min(list.len() - 1);
        let mut start = app.local_model_picker_scroll.min(list.len() - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + list_h {
            start = sel + 1 - list_h;
        }
        app.local_model_picker_scroll = start;
        for (idx, cand) in list.iter().enumerate().skip(start).take(list_h) {
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let text = format!(
                "{} {} [{}] · {}",
                if cand.available { "●" } else { "○" },
                cand.name,
                cand.source,
                cand.detail
            );
            let mut spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate_display(&text, width.saturating_sub(2)),
                    Style::default()
                        .fg(if cand.available { p.text } else { p.muted })
                        .bg(bg)
                        .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
                ),
            ];
            fill_row_bg(&mut spans, width, bg);
            lines.push(Line::from(spans));
        }
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[
                ("↑↓", "选择"),
                ("PgUp/PgDn", "翻页"),
                ("Enter", "更换模型"),
                ("R", "重新扫描"),
                ("Esc", "返回控制台"),
            ],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 在线 DSH 面板 ─────────────────────────────

pub(super) fn draw_dsh(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(
        frame,
        p,
        96,
        28,
        "在线后端控制台 · DSH（DeepSeek Harness；/dsh 或自定义快捷键）",
        p.purple,
    );
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    let status_span = match &app.dsh_status {
        DshConnStatus::Connected => {
            let label = match &app.deepseek_account_check {
                DeepSeekAccountCheckState::LoggedIn { .. } => "● 已连接 · 已登录",
                DeepSeekAccountCheckState::Checking => "● 已连接 · 检测账号中…",
                _ => "● 已连接",
            };
            Span::styled(label, Style::default().fg(p.green).bg(p.panel).add_modifier(Modifier::BOLD))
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
        Span::styled(
            "   在线后端 · DeepSeek Harness Web · Remote API",
            Style::default().fg(p.muted).bg(p.panel),
        ),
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
    let account_login = match &app.deepseek_account_check {
        DeepSeekAccountCheckState::LoggedIn { model, .. } => {
            let who = app.deepseek_account_check.identity().unwrap_or_else(|| "DeepSeek 账号".to_string());
            format!("已登录 · {who} · 模型 {model}（访问与运行检测通过）")
        }
        DeepSeekAccountCheckState::Checking => "检测中…（正在验证账号访问与模型运行能力）".to_string(),
        DeepSeekAccountCheckState::Failed(err) => format!("未登录（检测未通过：{err}）"),
        DeepSeekAccountCheckState::Unknown => {
            if app.dsh_account_info.signed_in {
                "未登录（尚未完成访问检测；按 R 重试或在 F2 服务设置 → 在线服务网页登录）".to_string()
            } else {
                "未登录（在 F2 服务设置 → 在线服务 → 网页登录 DeepSeek 账号）".to_string()
            }
        }
    };
    lines.push(kv("账号登录", account_login, p));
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
            "DSH 正在等待审批/输入：请在 DSH Web 中处理，或回到对话按 Esc 取消本次回合（RMAT 会调用 session/cancel）。",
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
        "连接方式：GET /connect?token=<API 令牌> 换取签名 API Cookie；后续请求发往 /api/session/* Remote。若在线部署在反向代理后启用了 HTTP Basic Auth，RMAT 会在每个请求附带用户名/密码。工具审批会通过 $events 事件流弹出确认菜单（确认/拒绝/补充要求）；ask-user 问卷等其它交互卡片仍需在 DSH Web 中处理。",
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
            ("F3", "用量余额"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 模型参数设置 ─────────────────────────────

pub(super) fn draw_params(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal =
        draw_modal(frame, p, 100, 36, "模型参数设置（旧 /params 面板；F2 服务设置 → 模型设置）", p.accent);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    // 当前模型与分类
    let (class_label, class_color, model_detail) = match &app.backend {
        BackendKind::Strata => (
            "本地",
            p.green,
            format!(
                "本地 Strata · {} · 内置推理；以下通用参数和本地 Strata 专属参数均生效",
                app.effective_local_model()
            ),
        ),
        BackendKind::Dsh => {
            let model = app
                .dsh_selected_model
                .as_ref()
                .map(|m| m.display())
                .unwrap_or_else(|| "未选择模型".to_string());
            (
                "在线",
                p.accent2,
                format!(
                    "在线 DSH · {model} · 采样/输出上限由 DSH 服务端管理；F2 服务设置管理模型、推理强度与连接"
                ),
            )
        }
        BackendKind::Provider(id) => {
            let provider = app.find_provider(id);
            let kind = provider.map(|pr| pr.config.kind).unwrap_or(ProviderKind::Online);
            let name = provider.map(|pr| pr.name()).unwrap_or_else(|| id.clone());
            let model = app.active_model_label();
            if kind == ProviderKind::Local {
                (
                    "本地",
                    p.green,
                    format!("本地提供方 {name} · {model} · 通用参数生效；top_k/思考项仅发送给本地 Strata"),
                )
            } else {
                (
                    "在线",
                    p.accent2,
                    format!(
                        "在线提供方 {name} · {model} · 通用参数生效；top_k/思考项仅发送给本地 Strata，DSH 由服务端管理"
                    ),
                )
            }
        }
    };
    lines.push(Line::from(vec![
        Span::styled(" 当前模型 ", Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!(" {class_label} "),
            Style::default().fg(p.bg).bg(class_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {}", app.backend_display_name()),
            Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
    ]));
    for line in wrap_line(&model_detail, width) {
        lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
    }

    // 硬件摘要（本地自动调参依据）
    let hw_span = if app.hardware_ready {
        Span::styled(
            format!(" {} ", display_fit(&app.hardware.summary(), width.saturating_sub(10))),
            Style::default().fg(p.bg).bg(p.green).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            format!(" {} 正在检测硬件（GPU / 内存 / CPU）… ", spinner_frame(app.tick)),
            Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD),
        )
    };
    lines.push(Line::from(vec![
        Span::styled(" 本地硬件 ", Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::BOLD)),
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
                "  本地后端启动时按当前硬件推荐；手动修改任意项后自动切换为手动模式"
            } else {
                "  当前值由你手动设置；按 A 可按当前硬件重新自动检测"
            },
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    lines.push(Line::from(""));

    let params = &app.config.params;
    let rows: [(String, String, &str); 8] = [
        (
            "温度 temperature".to_string(),
            format!("{:.2}", params.temperature),
            "通用 · 本地/在线提供方 · 0.00–2.00 · ←→ 0.10，PgUp/PgDn 0.50",
        ),
        (
            "top_p".to_string(),
            format!("{:.2}", params.top_p),
            "通用 · 本地/在线提供方 · 0.05–1.00 · ←→ 0.05，PgUp/PgDn 0.20",
        ),
        (
            "最大输出 tokens".to_string(),
            params.max_tokens.to_string(),
            "通用 · 本地/在线提供方 max_tokens 64–65536 · ←→ 128，PgUp/PgDn 1024",
        ),
        (
            "上下文预算".to_string(),
            format!("{} tokens", params.context_budget),
            "通用 · 本地/在线提供方历史裁剪与 prompt 预算（DSH 由服务端管理）",
        ),
        (
            "top_k".to_string(),
            if params.top_k == 0 { "关闭（0）".to_string() } else { params.top_k.to_string() },
            "仅本地 Strata · 0–64 · 0 表示不发送",
        ),
        (
            "思考强度".to_string(),
            params.effort_label().to_string(),
            "仅本地 Strata 参数 · auto/off/low/high/xhigh · ←→ 循环；在线 DSH 推理强度在 F2 服务设置 → 模型设置切换",
        ),
        (
            "思考预算".to_string(),
            if params.reasoning_budget == 0 {
                "不限制（0）".to_string()
            } else {
                format!("{} tokens", params.reasoning_budget)
            },
            "仅本地 Strata · 0–65536 · 0 不发送 reasoning_budget_tokens",
        ),
        (
            "自动调参".to_string(),
            if params.auto { "开启".to_string() } else { "关闭（手动）".to_string() },
            "仅本地后端 · Enter / Space 切换；按 A 立即按当前硬件推荐覆盖",
        ),
    ];
    let section = |lines: &mut Vec<Line<'static>>, title: &str| {
        lines.push(Line::from(Span::styled(
            format!("▸ {title}"),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
    };
    for (idx, (label, value, hint)) in rows.iter().enumerate() {
        match idx {
            0 => section(
                &mut lines,
                "通用参数 · 本地 Strata / 本地与在线自定义提供方（在线 DSH 由服务端管理）",
            ),
            4 => section(&mut lines, "本地 Strata 专属 · top_k / 思考强度 / 思考预算（仅发送给本地 Strata）"),
            7 => section(&mut lines, "本地硬件自动调参 · 仅本地后端（在线模型不自动覆盖）"),
            _ => {}
        }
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
        let label_shown = display_fit(label, label_w);
        let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let value_w = 20usize;
        let value_shown = display_fit(value, value_w);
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
            display_fit(hint, hint_budget),
            hint_style.add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
        ));
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));
    section(&mut lines, "在线参数说明（只读）");
    let online_note = match &app.backend {
        BackendKind::Dsh => {
            let model = app
                .dsh_selected_model
                .as_ref()
                .map(|m| m.display())
                .unwrap_or_else(|| "未选择模型".to_string());
            format!(
                "当前在线 DSH：{model}。采样参数、输出上限由 DSH 服务端管理；模型与推理强度在 F2 服务设置 → 模型设置，连接/账号/权限也在 F2 服务设置统一配置。"
            )
        }
        BackendKind::Provider(id) => {
            let provider = app.find_provider(id);
            match provider {
                Some(pr) if pr.config.kind == ProviderKind::Online => format!(
                    "当前在线提供方 {}：温度 {:.2} · top_p {:.2} · max_tokens {} · context_budget {} tokens；top_k/思考项仅本地 Strata 生效。",
                    pr.name(),
                    params.temperature,
                    params.top_p,
                    params.max_tokens,
                    params.context_budget
                ),
                _ => "当前为本地提供方：通用参数与本地 Strata 专属标记见上方；本地/在线模型均在 F2 服务设置中管理。".to_string(),
            }
        }
        BackendKind::Strata => {
            "当前为本地 Strata：通用参数与本地 Strata 专属参数生效。在线 DSH 由服务端管理参数；本地/在线模型连接与设置统一在 F2 服务设置中管理。"
                .to_string()
        }
    };
    for line in wrap_line(&online_note, width) {
        lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
    }
    lines.push(Line::from(""));
    for line in wrap_line(
        "提示：上下文预算 = prompt 与历史消息的 token 估算上限；本地/自定义提供方会保留最近对话并自动裁剪更早消息，为 max_tokens 预留输出空间。DSH 会话的 token 用量与余额可在 F2 服务设置 → 模型详情实时查看。",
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
            ("A", "本地自动检测"),
            ("Space", "自动开关"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 用量与余额 ─────────────────────────────

pub(super) fn draw_usage(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal =
        draw_modal(frame, p, 116, 44, "用量与余额（旧 /usage 面板；F2 服务设置详情实时显示）", p.accent);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 36 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let totals_map = app.usage_totals_snapshot.clone();
    let balances_map = app.usage_balance_snapshot.clone();
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(
            " 全部检测到的模型 ",
            Style::default().fg(p.bg).bg(p.accent2).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                " 共 {} 个（本地/在线，含激活与未激活）· ● 激活绿色高亮 · 数字为冻结快照（按 R 刷新）· ↑↓ 选择查看详情",
                app.usage_models.len()
            ),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    lines.push(Line::from(""));
    if app.usage_models.is_empty() {
        lines.push(Line::from(Span::styled(
            " 尚未检测到任何本地或在线模型；请按 R 刷新，或在 F2 服务设置中检查服务连接配置。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let len = app.usage_models.len();
        let sel = app.usage_selected.min(len - 1);
        let detail_h = 7usize.min(content_h / 3).max(3);
        let list_h = content_h.saturating_sub(lines.len() + detail_h + 1).max(4);
        let visible = (list_h / 2).max(1);
        let mut start = app.usage_scroll.min(len - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.usage_scroll = start;
        for (idx, model) in app.usage_models.iter().enumerate().skip(start).take(visible) {
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let active_color = if model.active { p.green } else { p.text };
            let (totals, session_count) = app.usage_for_detected_model(model, &totals_map);
            let mut first = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    if model.active { "● 激活 " } else { "○ 未激活 " },
                    Style::default()
                        .fg(if model.active { p.green } else { p.muted })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("[{}] ", model.class_label()),
                    Style::default().fg(if model.local { p.accent } else { p.purple }).bg(bg),
                ),
                Span::styled(
                    truncate_display(
                        &format!("{} · {}", model.backend_label(), model.name),
                        width.saturating_sub(46),
                    ),
                    Style::default().fg(active_color).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  {} · {}", model.status, if model.available { "可用" } else { "未连接" }),
                    Style::default().fg(if model.available { p.muted } else { p.red }).bg(bg),
                ),
            ];
            fill_row_bg(&mut first, width, bg);
            lines.push(Line::from(first));
            let balance =
                balances_map.get(&model.key).cloned().unwrap_or_else(|| app.model_balance_label(model));
            let usage_line = if totals.total_tokens == 0 && session_count == 0 {
                "用量 暂无记录".to_string()
            } else {
                format!(
                    "用量 {} tok（输入 {} / 输出 {} / 缓存读 {} 写 {}）· {} 个会话",
                    human_tokens(totals.total_tokens),
                    human_tokens(totals.prompt_tokens),
                    human_tokens(totals.completion_tokens),
                    human_tokens(totals.cache_read_tokens),
                    human_tokens(totals.cache_write_tokens),
                    session_count
                )
            };
            let mut second = vec![
                Span::styled("    ", Style::default().bg(bg)),
                Span::styled(
                    truncate_display(&format!("{usage_line}  ·  余额：{balance}"), width.saturating_sub(5)),
                    Style::default().fg(p.muted).bg(bg),
                ),
            ];
            fill_row_bg(&mut second, width, bg);
            lines.push(Line::from(second));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("─".repeat(width), Style::default().fg(p.border).bg(p.panel))));
    if let Some(model) =
        app.usage_models.get(app.usage_selected.min(app.usage_models.len().saturating_sub(1))).cloned()
    {
        let (totals, session_count) = app.usage_for_detected_model(&model, &totals_map);
        let detail_balance =
            balances_map.get(&model.key).cloned().unwrap_or_else(|| app.model_balance_label(&model));
        lines.push(Line::from(vec![
            Span::styled(
                if model.active { " 详情 · ● 当前激活 · " } else { " 详情 · ○ 未激活 · " },
                Style::default()
                    .fg(if model.active { p.green } else { p.muted })
                    .bg(p.panel)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[{}] {} · {}", model.class_label(), model.backend_label(), model.name),
                Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
            ),
        ]));
        for part in wrap_line(&format!("模型键：{} · {}", model.key, model.detail), width) {
            lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
        }
        lines.push(Line::from(Span::styled(
            format!(
                " Token：总计 {}（输入 {} / 输出 {} / 缓存读 {} / 缓存写 {}）· 参与会话 {} 个",
                totals.total_tokens,
                totals.prompt_tokens,
                totals.completion_tokens,
                totals.cache_read_tokens,
                totals.cache_write_tokens,
                session_count
            ),
            Style::default().fg(p.text).bg(p.panel),
        )));
        lines.push(Line::from(Span::styled(
            format!(
                " 余额与费用：{} · 状态：{} · {}",
                detail_balance,
                model.status,
                if model.available { "可用" } else { "未连接/不可用" }
            ),
            Style::default().fg(p.green).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        if model.local {
            lines.push(Line::from(Span::styled(
                " 本地模型（Strata / 本地提供方）在本机推理，不产生在线账户余额与 API 费用。",
                Style::default().fg(p.muted).bg(p.panel),
            )));
        } else if model.backend == BackendKind::Dsh {
            let mut note = format!(" 在线 DSH 余额：{detail_balance}（F2 服务设置可登录/刷新）");
            if let Some(n) = &app.dsh_account_info.note {
                note.push_str(&format!(" · {n}"));
            }
            for part in wrap_line(&note, width) {
                lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
            }
        } else if let BackendKind::Provider(id) = &model.backend {
            let status = app.provider_balances.get(id).cloned().unwrap_or(BalanceStatus::Idle);
            let detail = match &status {
                BalanceStatus::Ready(list) => {
                    let parts: Vec<String> =
                        list.iter().map(|b| format!("{} {}", format_amount(&b.total), b.currency)).collect();
                    format!(" 当前余额：{}（在线提供方 {}）", parts.join(" / "), id)
                }
                BalanceStatus::Loading => " 正在查询在线余额…".to_string(),
                BalanceStatus::Idle => " 尚未查询余额（按 R 刷新）".to_string(),
                BalanceStatus::Unsupported(msg) => format!(" 余额接口不支持：{msg}"),
                BalanceStatus::Error(msg) => format!(" 余额查询失败：{msg}"),
            };
            for part in wrap_line(&detail, width) {
                lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
            }
        }
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓", "选择模型"), ("PgUp/PgDn", "翻页"), ("R", "刷新快照"), ("Esc", "关闭")],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 后端与模型提供方选择 ─────────────────────────────

pub(super) fn draw_backends(frame: &mut Frame, app: &mut App, p: &Palette) {
    let rows_total: usize = app.backend_entries.iter().map(|e| if e.header { 2 } else { 3 }).sum();
    let wanted_h = (2 + rows_total as u16 + 2).clamp(12, 56);
    let modal = draw_modal(
        frame,
        p,
        104,
        wanted_h,
        "后端与模型提供方（本地 / 在线分类；/mode 或自定义快捷键）",
        p.accent,
    );
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let header_h = 2usize.min(content_h.saturating_sub(1));
    let list_h = content_h.saturating_sub(header_h);
    let header_rect = Rect::new(inner.x, inner.y, inner.width, header_h as u16);
    let list_rect = Rect::new(inner.x, inner.y + header_h as u16, inner.width, list_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    let header_lines = wrap_line(
        "按 本地 / 在线 分类显示后端与提供方 · Enter 切换/打开 · A 更新 DeepSeek API Key · W 账号网页登录 · R 重新探测 · 自定义模型见 config.toml [[providers]]",
        width,
    );
    for (i, line) in header_lines.into_iter().take(header_h).enumerate() {
        frame.render_widget(
            Paragraph::new(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))),
            Rect::new(header_rect.x, header_rect.y + i as u16, header_rect.width, 1),
        );
    }

    if app.backend_entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("没有可用的后端。", Style::default().fg(p.muted).bg(p.panel))),
            list_rect,
        );
    } else {
        let entries: Vec<BackendEntry> = app.backend_entries.clone();
        let len = entries.len();
        let row_off: Vec<usize> = entries.iter().map(|e| if e.header { 2 } else { 3 }).collect();
        let mut sel = app.backend_selected.min(len - 1);
        if entries[sel].header {
            sel = entries
                .iter()
                .enumerate()
                .skip(sel)
                .find(|(_, e)| !e.header)
                .or_else(|| entries.iter().enumerate().rev().find(|(_, e)| !e.header))
                .map(|(i, _)| i)
                .unwrap_or(0);
        }
        let mut start = app.backend_scroll.min(len - 1);
        for _ in 0..len {
            if sel < start {
                start = sel;
                continue;
            }
            let rows: usize = row_off[start..=sel].iter().sum();
            if rows > list_h && start < sel {
                start += 1;
                continue;
            }
            break;
        }
        app.backend_selected = sel;
        app.backend_scroll = start;
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut used_rows = 0usize;
        for (idx, entry) in entries.iter().enumerate().skip(start) {
            let need = row_off[idx];
            if used_rows + need > list_h && !lines.is_empty() {
                break;
            }
            used_rows += need;
            if entry.header {
                if !lines.is_empty() {
                    lines.push(Line::from(""));
                }
                let mut row = vec![
                    Span::styled("─ ", Style::default().fg(p.border).bg(p.panel)),
                    Span::styled(
                        display_fit(&entry.title, width.saturating_sub(4)),
                        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                    ),
                ];
                fill_row_bg(&mut row, width, p.panel);
                lines.push(Line::from(row));
                continue;
            }
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let accent = match entry.action {
                BackendAction::DeepSeekApiKey => p.accent2,
                BackendAction::DeepSeekAccount => p.purple,
                BackendAction::Switch => match &entry.kind {
                    BackendKind::Strata => p.accent,
                    BackendKind::Dsh => p.purple,
                    BackendKind::Provider(id) => match app.find_provider(id.as_str()) {
                        Some(pr) if pr.config.kind == ProviderKind::Online => p.accent2,
                        _ => p.green,
                    },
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
                    display_fit(&entry.title, width.saturating_sub(16)),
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
            let detail_w = width.saturating_sub(5).max(8);
            let mut detail_lines: Vec<String> =
                wrap_line(&entry.detail, detail_w).into_iter().take(2).collect();
            while detail_lines.len() < 2 {
                detail_lines.push(String::new());
            }
            for line in detail_lines {
                let mut detail = vec![
                    Span::styled("    ", Style::default().bg(bg)),
                    Span::styled(line, Style::default().fg(p.muted).bg(bg)),
                ];
                fill_row_bg(&mut detail, width, bg);
                lines.push(Line::from(detail));
            }
        }
        render_window(frame, list_rect, lines, p);
    }

    frame.render_widget(
        Paragraph::new(footer_keys(
            &[
                ("↑↓", "选择"),
                ("Enter", "切换/打开"),
                ("A", "API Key"),
                ("W", "账号登录"),
                ("R", "刷新"),
                ("Esc", "关闭"),
            ],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 权限控制 ─────────────────────────────

fn editor_with_cursor(editor: &crate::input::InputEditor) -> String {
    let byte = crate::util::byte_index(&editor.text, editor.cursor);
    let mut out = String::with_capacity(editor.text.len() + 4);
    out.push_str(&editor.text[..byte]);
    out.push('▌');
    out.push_str(&editor.text[byte..]);
    out
}

pub(super) fn draw_permissions(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(
        frame,
        p,
        116,
        44,
        "模型权限（旧 /permissions 面板；F2 服务设置 → 模型 → 权限）",
        p.accent2,
    );
    let inner = modal.inner;
    if inner.height < 10 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let list_focus = app.permissions_focus_list;

    lines.push(Line::from(vec![
        Span::styled(
            if list_focus { "▸ 模型列表 " } else { "  模型列表 " },
            Style::default()
                .fg(if list_focus { p.accent } else { p.muted })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "（全部检测到的本地/在线模型，激活绿色高亮 · Tab 切换模型列表/权限设置）· 共 {} 个",
                app.permission_models.len()
            ),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    if app.permission_models.is_empty() {
        lines.push(Line::from(Span::styled(
            "  尚未检测到模型；按 R 刷新检测。所有本地/在线模型权限独立保存并实时生效。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let len = app.permission_models.len();
        let sel = app.permissions_model_selected.min(len - 1);
        let visible = 5usize;
        let mut start = app.permissions_model_scroll.min(len - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.permissions_model_scroll = start;
        for (idx, model) in app.permission_models.iter().enumerate().skip(start).take(visible) {
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let perms = app.config.permissions_for_model(&model.key);
            let summary = crate::permissions::summary(perms);
            let title_color = if model.active { p.green } else { p.text };
            let mut row = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    if model.active { "● 激活 " } else { "○ 未激活 " },
                    Style::default()
                        .fg(if model.active { p.green } else { p.muted })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("[{}] ", model.class_label()),
                    Style::default().fg(if model.local { p.accent } else { p.purple }).bg(bg),
                ),
                Span::styled(
                    format!("{} · {}", model.backend_label(), model.name),
                    Style::default().fg(title_color).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    display_fit(
                        &format!("  · 权限：{summary} · {}", model.status),
                        width.saturating_sub(64).max(10),
                    ),
                    Style::default().fg(p.muted).bg(bg),
                ),
            ];
            fill_row_bg(&mut row, width, bg);
            lines.push(Line::from(row));
        }
    }
    lines.push(Line::from(Span::styled("─".repeat(width), Style::default().fg(p.border).bg(p.panel))));

    let selected_model = app.selected_permission_model().cloned();
    let model_label =
        selected_model.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| app.active_model_label());
    let is_active = app.selected_permission_is_active();
    lines.push(Line::from(vec![
        Span::styled(
            if is_active {
                " 权限设置 · ● 当前激活 · "
            } else {
                " 权限设置 · ○ 未激活 · "
            },
            Style::default()
                .fg(if is_active { p.green } else { p.accent2 })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{model_label} · 权限键 {}", app.selected_permission_model_key()),
            Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(vec![
        Span::styled(" 当前范围：", Style::default().fg(p.muted).bg(p.panel)),
        Span::styled(
            crate::permissions::summary(app.selected_permissions()),
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if is_active {
                "  · 激活模型修改后实时生效"
            } else {
                "  · 未激活模型已保存，切换激活该模型时立即生效"
            },
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    match &app.dsh_permission_catalog {
        Some(catalog) => {
            let values = catalog.option_values().join(" / ");
            lines.push(Line::from(Span::styled(
                format!(
                    " DSH 主机权限目录：{} · 默认 {}",
                    values,
                    crate::permissions::preset_label(&catalog.default_preset)
                ),
                Style::default().fg(p.muted).bg(p.panel),
            )));
            if let Some(note) = &catalog.note {
                lines.push(Line::from(Span::styled(
                    format!(" 目录说明：{note}"),
                    Style::default().fg(p.accent2).bg(p.panel),
                )));
            }
        }
        None => lines.push(Line::from(Span::styled(
            " DSH 主机权限目录：尚未读取（连接在线 DSH 后自动读取；当前可切换内置 read-only / workspace-write / danger-full-access）",
            Style::default().fg(p.muted).bg(p.panel),
        ))),
    }
    let session_perm = match (&app.backend, app.current_dsh_permission()) {
        (BackendKind::Dsh, Some(perm)) => {
            format!("当前 DSH 会话权限：{}（{}）", crate::permissions::preset_label(&perm), perm)
        }
        (BackendKind::Dsh, None) => {
            "当前 DSH 会话尚未创建或尚未读取权限；发送/新建时按当前模型权限应用。".to_string()
        }
        _ => {
            "当前模型不是在线 DSH：DSH 预设仅保存；本地工具/审批策略按当前激活模型权限实时生效。".to_string()
        }
    };
    lines.push(Line::from(Span::styled(
        format!(" {session_perm}"),
        Style::default().fg(if app.backend == BackendKind::Dsh { p.green } else { p.muted }).bg(p.panel),
    )));
    lines.push(Line::from(vec![
        Span::styled(" 本地模型联网：", Style::default().fg(p.muted).bg(p.panel)),
        Span::styled(
            if app.network_enabled { "已开启（本次会话有效）" } else { "关闭（默认）" },
            Style::default()
                .fg(if app.network_enabled { p.green } else { p.muted })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "  ·  n 切换（开启需系统密码；关闭时禁用 web_search/web_fetch 与联网命令）",
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    for line in wrap_line(
        "实时生效：权限按模型键独立保存到 config.toml（激活模型立即用于 DSH 会话/本地工具/审批；未激活模型保存后在该模型激活时生效）。首次修改某模型时从全局 [permissions] 默认值复制；激活模型在上方列表绿色高亮。",
        width,
    ) {
        lines.push(Line::from(Span::styled(line, Style::default().fg(p.muted).bg(p.panel))));
    }
    lines.push(Line::from(""));

    let cfg_owned = app.selected_permissions().clone();
    let cfg = &cfg_owned;
    let row_labels: [String; 7] = [
        "DSH 权限预设".to_string(),
        "审批方式".to_string(),
        "允许写入/修改文件".to_string(),
        "允许执行命令".to_string(),
        "允许网络访问".to_string(),
        "允许其他工具".to_string(),
        "工作区范围".to_string(),
    ];
    let workspace_value = if cfg.workspace.trim().is_empty() {
        "服务端默认".to_string()
    } else {
        cfg.workspace.trim().to_string()
    };
    let category_hint = "权限范围控制：不允许时遇到该类审批会自动拒绝";
    let values: [String; 7] = [
        app.preset_display_label(&cfg.dsh_preset),
        cfg.approval_label().to_string(),
        if cfg.allow_write { "允许".into() } else { "禁止".into() },
        if cfg.allow_exec { "允许".into() } else { "禁止".into() },
        if cfg.allow_network { "允许".into() } else { "禁止".into() },
        if cfg.allow_other { "允许".into() } else { "禁止".into() },
        workspace_value,
    ];
    let hints: [String; 7] = [
        format!("←→ 切换；当前值 {}；激活 DSH 会话立即应用，新会话/发送前强制应用", cfg.dsh_preset),
        "←→ 切换：ask 弹窗确认 / auto_allow 自动批准 / auto_deny 自动拒绝".to_string(),
        category_hint.to_string(),
        category_hint.to_string(),
        category_hint.to_string(),
        category_hint.to_string(),
        "Enter 编辑：新 DSH 会话的工作目录（cwd），建议绝对路径".to_string(),
    ];
    let rows_focus = !app.permissions_focus_list;
    for idx in 0..crate::app::perm::PERMISSION_ROWS {
        let selected = rows_focus && idx == app.permissions_selected;
        let bg = if selected { p.panel_alt } else { p.panel };
        let marker_color = if selected { p.accent } else { p.border };
        let label_style = Style::default()
            .fg(if selected { p.accent } else { p.accent2 })
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let value_style =
            Style::default().fg(if selected { p.text } else { p.green }).bg(bg).add_modifier(Modifier::BOLD);
        let label_w = 18usize;
        let label_shown = display_fit(&row_labels[idx], label_w);
        let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let value_w = 24usize;
        let value_shown = display_fit(&values[idx], value_w);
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
        spans.push(Span::styled(
            display_fit(&hints[idx], width.saturating_sub(used)),
            Style::default().fg(p.muted).bg(bg).add_modifier(if selected {
                Modifier::BOLD
            } else {
                Modifier::empty()
            }),
        ));
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }
    if let Some(editor) = &app.permissions_editor {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " 编辑工作区范围（Enter 保存 · Esc 取消 · 支持粘贴；清空表示使用服务端默认目录）",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        let text = editor_with_cursor(editor);
        for part in wrap_line(&text, width.saturating_sub(2)) {
            lines
                .push(Line::from(Span::styled(format!("  {part}"), Style::default().fg(p.text).bg(p.panel))));
        }
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if app.permissions_editor.is_some() {
        footer_keys(&[("Enter", "保存"), ("Esc", "取消编辑")], p)
    } else if app.permissions_focus_list {
        footer_keys(
            &[
                ("Tab", "权限设置"),
                ("↑↓/PgUp/PgDn", "选择模型"),
                ("Enter", "进入权限设置"),
                ("n", "本地联网"),
                ("R", "刷新全部模型"),
                ("Esc", "关闭"),
            ],
            p,
        )
    } else {
        footer_keys(
            &[
                ("Tab", "模型列表"),
                ("↑↓", "选择"),
                ("←→", "切换"),
                ("Enter", "编辑/切换"),
                ("n", "本地联网"),
                ("R", "刷新"),
                ("Esc", "关闭"),
            ],
            p,
        )
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 排队请求管理 ─────────────────────────────

pub(super) fn draw_queue(frame: &mut Frame, app: &mut App, p: &Palette) {
    let state = if app.queue_paused {
        "已暂停"
    } else if app.any_generating() {
        "当前完成后自动执行"
    } else {
        "自动执行"
    };
    let title = format!("排队请求 · {} 项 · {} · 从上到下按序号执行 ", app.queue.len(), state);
    let modal = draw_modal(frame, p, 108, 30, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if app.queue.is_empty() {
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                "  当前没有排队请求。",
                Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "  模型思考/执行期间在输入框回车提交的需求会自动加入这里；也可在输入框继续提交新需求。",
                Style::default().fg(p.muted).bg(p.panel),
            )),
            Line::from(Span::styled("  Esc 关闭", Style::default().fg(p.muted).bg(p.panel))),
        ];
        render_window(frame, content_rect, lines, p);
        frame.render_widget(Paragraph::new(footer_keys(&[("Esc", "关闭")], p)), footer_rect);
        return;
    }

    if let Some(edit) = &app.queue_editor {
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(Span::styled(
            format!(
                " 正在编辑第 {} 项（Enter 保存 · Shift+Enter 换行 · Esc 取消 · 支持粘贴）",
                edit.index + 1
            ),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(""));
        let text = editor_with_cursor(&edit.editor);
        for raw in text.split('\n') {
            for part in wrap_line(raw, width.saturating_sub(2)) {
                lines.push(Line::from(Span::styled(
                    format!("  {part}"),
                    Style::default().fg(p.text).bg(p.panel),
                )));
            }
        }
        render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
        frame.render_widget(
            Paragraph::new(footer_keys(&[("Enter", "保存"), ("Shift+Enter", "换行"), ("Esc", "取消")], p)),
            footer_rect,
        );
        return;
    }

    // 左侧列表 + 右侧详情
    let list_w = (((width as u32) * 42) / 100).max(30).min(width.saturating_sub(40).max(30) as u32) as usize;
    let gap = 1usize;
    let detail_w = width.saturating_sub(list_w + gap);
    let selected = app.queue_selected.min(app.queue.len() - 1);
    let visible = content_h.max(1);
    let start = if selected >= visible { selected + 1 - visible } else { 0 };

    let mut list_lines: Vec<Line<'static>> = Vec::new();
    for (row, idx) in (start..app.queue.len()).take(visible).enumerate() {
        let _ = row;
        let item = &app.queue[idx];
        let is_sel = idx == selected;
        let bg = if is_sel { p.accent } else { p.panel };
        let fg = if is_sel { p.bg } else { p.text };
        let number = format!("#{:>2} ", idx + 1);
        let prefix = format!("{} {}", if is_sel { "▸" } else { " " }, number);
        let text_w = list_w.saturating_sub(UnicodeWidthStr::width(prefix.as_str()));
        let mut spans = vec![
            Span::styled(prefix, Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)),
            Span::styled(
                display_fit(item.text.replace('\n', " ").as_str(), text_w),
                Style::default().fg(fg).bg(bg),
            ),
        ];
        fill_row_bg(&mut spans, list_w, bg);
        list_lines.push(Line::from(spans));
    }
    let list_rect = Rect::new(inner.x, inner.y, list_w as u16, content_h as u16);
    frame
        .render_widget(Paragraph::new(Text::from(list_lines)).style(Style::default().bg(p.panel)), list_rect);

    let detail_x = inner.x + list_w as u16 + gap as u16;
    let detail_rect = Rect::new(detail_x, inner.y, detail_w as u16, content_h as u16);
    let mut detail: Vec<Line<'static>> = Vec::new();
    let item = &app.queue[selected];
    detail.push(Line::from(Span::styled(
        format!(
            "第 {} 项（执行序号 #{}）/ 共 {} 项 · 从上到下执行",
            selected + 1,
            selected + 1,
            app.queue.len()
        ),
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
    let now = now_millis();
    let waited = now.saturating_sub(item.created_at).max(0) as u64;
    detail.push(Line::from(Span::styled(
        format!(
            "{} · 提交 {} · 已等待 {}",
            item.backend.label(),
            format_timestamp_secs(item.created_at),
            format_duration_ms(waited)
        ),
        Style::default().fg(p.muted).bg(p.panel),
    )));
    detail.push(Line::from(""));
    for raw in item.text.split('\n') {
        if raw.trim().is_empty() {
            detail.push(Line::from(""));
            continue;
        }
        for part in wrap_line(raw, detail_w.saturating_sub(1)) {
            detail.push(Line::from(Span::styled(part, Style::default().fg(p.text).bg(p.panel))));
        }
    }
    frame.render_widget(Paragraph::new(Text::from(detail)).style(Style::default().bg(p.panel)), detail_rect);

    frame.render_widget(
        Paragraph::new(footer_keys(
            &[
                ("↑↓", "选择"),
                ("K/J", "上移/下移"),
                ("Enter/E", "编辑"),
                ("D", "删除"),
                ("P", "暂停/恢复"),
                ("R", "立即执行"),
                ("Esc", "关闭"),
            ],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── DSH 审批确认 ─────────────────────────────

pub(super) fn draw_confirm(frame: &mut Frame, app: &mut App, p: &Palette) {
    let Some(front) = app.approval_queue.front().cloned() else {
        return;
    };
    let is_local = front.local_call_id.is_some();
    let modal = draw_modal(
        frame,
        p,
        102,
        28,
        if is_local {
            "需要你的确认 · 本地模型工具审批"
        } else {
            "需要你的确认 · DSH 工具审批"
        },
        p.accent2,
    );
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let pending_count = app.approval_queue.len();

    lines.push(Line::from(vec![
        Span::styled(
            format!(
                " {} ",
                if pending_count > 1 {
                    format!("待确认 1/{pending_count}")
                } else {
                    "待确认".to_string()
                }
            ),
            Style::default().fg(p.bg).bg(p.accent2).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  工具 {}（{}）", front.tool_name, front.category.label()),
            Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
    ]));
    if !front.agent_id.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(" 会话 / Agent：{}  ·  clientId {}", front.agent_id, front.client_id),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else if is_local {
        lines.push(Line::from(Span::styled(
            format!(
                " 本地模型 · 项目真实路径：{}",
                display_fit(&app.current_project_path(), width.saturating_sub(14))
            ),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    let reason_text = front
        .display_reason
        .clone()
        .or_else(|| front.reason.clone())
        .unwrap_or_else(|| "模型请求执行需要你确认的操作。".to_string());
    for part in wrap_line(&format!("原因：{reason_text}"), width) {
        lines.push(Line::from(Span::styled(part, Style::default().fg(p.text).bg(p.panel))));
    }
    if let Some(call_id) = &front.call_id {
        lines.push(Line::from(Span::styled(
            format!(" 调用标识：{call_id}"),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    if !front.request_excerpt.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(" 请求参数：{}", display_fit(&front.request_excerpt, width.saturating_sub(12))),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    if let Some(current) = &app.current_request_text {
        lines.push(Line::from(Span::styled(
            format!(" 当前请求：{}", display_fit(&current.replace('\n', " "), width.saturating_sub(12))),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    if !app.queue.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(" 当前请求完成后还有 {} 项排队请求等待自动执行", app.queue.len()),
            Style::default().fg(p.accent).bg(p.panel),
        )));
    }
    lines.push(Line::from(""));

    if app.confirm_mode == ConfirmMode::Menu {
        let options: [(&str, &str); 3] = [
            ("确认（允许本次操作）", "只允许这一次：模型继续执行当前工具调用"),
            ("拒绝（不允许本次操作）", "模型收到拒绝，可能调整方案或结束本轮"),
            (
                "补充要求后重试…",
                if is_local {
                    "拒绝当前工具并把补充要求回传给模型，由模型调整后重试（无需排队）"
                } else {
                    "拒绝当前操作，填写补充要求并置于队列最前；本轮结束后自动重试"
                },
            ),
        ];
        for (idx, (label, desc)) in options.iter().enumerate() {
            let selected = idx == app.confirm_selected;
            let bg = if selected { p.accent } else { p.panel_alt };
            let fg = if selected { p.bg } else { p.text };
            let desc_fg = if selected { p.bg } else { p.muted };
            let mut spans = vec![
                Span::styled(
                    if selected { " ▸ " } else { "   " },
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}. {}", idx + 1, label),
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled("  ", Style::default().bg(bg)),
                Span::styled(
                    display_fit(desc, width.saturating_sub(34)),
                    Style::default().fg(desc_fg).bg(bg),
                ),
            ];
            fill_row_bg(&mut spans, width, bg);
            lines.push(Line::from(spans));
        }
    } else {
        lines.push(Line::from(Span::styled(
            if is_local {
                " 补充要求（将拒绝当前工具调用并回传给本地模型调整后重试）："
            } else {
                " 补充要求（将拒绝当前操作，并在当前回合结束后优先重试）："
            },
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        let text = editor_with_cursor(&app.confirm_editor);
        for raw in text.split('\n') {
            for part in wrap_line(raw, width.saturating_sub(2)) {
                lines.push(Line::from(Span::styled(
                    format!("  {part}"),
                    Style::default().fg(p.text).bg(p.panel),
                )));
            }
        }
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if app.confirm_mode == ConfirmMode::Menu {
        footer_keys(&[("↑↓", "选择"), ("Enter", "确认选择"), ("1/2/3", "快捷"), ("Esc", "拒绝并关闭")], p)
    } else {
        footer_keys(&[("Enter", "提交补充并重试"), ("Shift+Enter", "换行"), ("Esc", "返回菜单")], p)
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 重命名 ─────────────────────────────

pub(super) fn draw_rename(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 80, 11, "重命名当前会话", p.accent);
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!(
            " {}  ·  {}  ·  会话 {}",
            app.backend_display_name(),
            app.active_model_label(),
            app.active_session_label()
        ),
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " 新名称（Enter 保存 · Esc 取消 · 最多 80 字）",
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
    let text = editor_with_cursor(&app.rename_editor);
    for part in wrap_line(&text, width.saturating_sub(2)) {
        lines.push(Line::from(Span::styled(format!("  {part}"), Style::default().fg(p.text).bg(p.panel))));
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(Paragraph::new(footer_keys(&[("Enter", "保存"), ("Esc", "取消")], p)), footer_rect);
}

// ───────────────────────────── 保存聊天记录 ─────────────────────────────

pub(super) fn draw_save(frame: &mut Frame, app: &mut App, p: &Palette) {
    let Some(state) = &app.save_state else {
        return;
    };
    let modal = draw_modal(frame, p, 94, 19, "保存聊天记录到本地", p.accent);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let msg_count = app
        .active_messages()
        .iter()
        .filter(|m| {
            !m.pending && (!m.content.trim().is_empty() || m.reasoning.is_some() || !m.tool_calls.is_empty())
        })
        .count();
    lines.push(Line::from(Span::styled(
        format!(
            " {}  ·  {}  ·  {}  ·  {} 条可见消息",
            app.backend_display_name(),
            app.active_title(),
            app.active_model_label(),
            msg_count
        ),
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));

    let focus = state.focus.min(3);
    let row_style = |idx: usize| {
        let selected = idx == focus;
        let bg = if selected { p.panel_alt } else { p.panel };
        (
            bg,
            if selected { p.accent } else { p.accent2 },
            Style::default().fg(if selected { p.text } else { p.green }).bg(bg).add_modifier(Modifier::BOLD),
        )
    };
    // 0: 路径
    {
        let (bg, marker, value_style) = row_style(0);
        let selected = focus == 0;
        lines.push(Line::from(vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "保存路径  ",
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if selected {
                    editor_with_cursor(&state.path).replace(['\r', '\n'], "")
                } else {
                    display_fit(&state.path.text.replace(['\r', '\n'], ""), width.saturating_sub(16))
                },
                value_style,
            ),
        ]));
        if selected {
            for part in wrap_line(
                "提示：支持 ~、相对/绝对路径、已有目录或以 / 结尾（自动追加文件名）；无扩展名自动补 .md；支持 .md / .json / .txt。",
                width,
            ) {
                lines.push(Line::from(Span::styled(
                    format!("   {part}"),
                    Style::default().fg(p.muted).bg(p.panel),
                )));
            }
        }
    }
    // 1/2: 选项
    for (idx, label, on) in
        [(1usize, "包含思考过程", state.include_reasoning), (2usize, "包含工具调用摘要", state.include_tools)]
    {
        let (bg, marker, value_style) = row_style(idx);
        let selected = focus == idx;
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label}  "),
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(if on { "[开]  包含" } else { "[关]  不包含" }, value_style),
            Span::styled("    ←→/Space 切换", Style::default().fg(p.muted).bg(bg)),
        ];
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }
    // 3: 保存按钮
    {
        let (bg, marker, value_style) = row_style(3);
        let selected = focus == 3;
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "执行保存  ",
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Enter / Ctrl+S", value_style),
        ];
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));
    for part in wrap_line(
        "路径留空使用默认导出目录 ~/rmat-exports；文件以 0600 权限原子写入。DSH 在线时会先从远端拉取最多 200 条消息后再导出。",
        width,
    ) {
        lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓/Tab", "选择"), ("Space", "切换"), ("Enter", "保存"), ("Esc", "取消")],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 退出确认 ─────────────────────────────

pub(super) fn draw_quit(frame: &mut Frame, app: &mut App, p: &Palette) {
    let running = app.any_generating();
    let title = if app.quit_waiting {
        "退出 RMAT · 正在停止模型".to_string()
    } else if running {
        "退出 RMAT · 模型正在运行".to_string()
    } else if !app.queue.is_empty() {
        "退出 RMAT · 有排队请求待处理".to_string()
    } else {
        "退出 RMAT · 待确认审批".to_string()
    };
    let modal = draw_modal(frame, p, 90, 18, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    if app.quit_waiting {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("  {} 正在请求在线 DSH 取消当前回合并保存缓存…", spinner_frame(app.tick)),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(
            "  最多等待 2 秒；随后 RMAT 将退出。请稍候…",
            Style::default().fg(p.muted).bg(p.panel),
        )));
        let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
        render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
        let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(" 请稍候…", Style::default().fg(p.muted).bg(p.panel)))),
            footer_rect,
        );
        return;
    }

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
    let running_text = if app.local_generating {
        "本地模型正在生成回复".to_string()
    } else if app.dsh_polling {
        "在线 DSH 回合正在运行".to_string()
    } else {
        "当前没有正在运行的模型".to_string()
    };
    let mut state_parts = vec![running_text];
    if !app.queue.is_empty() {
        state_parts.push(format!("{} 项排队请求待执行", app.queue.len()));
    }
    if !app.approval_queue.is_empty() {
        state_parts.push(format!("{} 项待确认审批", app.approval_queue.len()));
    }
    lines.push(Line::from(Span::styled(
        format!(" 状态：{}", state_parts.join(" · ")),
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));
    for part in wrap_line(
        "退出只能通过命令行输入 /quit 触发；快捷键（Ctrl+Q / Ctrl+C / Ctrl+D）不再退出应用。请选择退出方式：",
        width,
    ) {
        lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
    }
    lines.push(Line::from(""));

    let stop_label = if running { "停止模型并退出" } else { "清空队列并退出" };
    let stop_desc = if app.local_generating {
        "中止本地生成（标记为已取消），清空排队请求后退出"
    } else if app.dsh_polling {
        "向 DSH 请求取消当前回合（最多等待 2 秒），清空排队请求后退出"
    } else {
        "清空排队请求并退出 RMAT"
    };
    let direct_desc = if app.dsh_polling {
        "立即退出；在线 DSH 回合可能继续在远端运行"
    } else if app.local_generating {
        "立即退出；本地生成会被中断"
    } else {
        "立即退出，不执行排队请求"
    };
    let options: [(&str, &str); 3] = [
        (stop_label, stop_desc),
        ("直接退出", direct_desc),
        ("取消", "返回 RMAT 继续使用（恢复之前的队列状态）"),
    ];
    for (idx, (label, desc)) in options.iter().enumerate() {
        let selected = idx == app.quit_selected;
        let bg = if selected { p.accent2 } else { p.panel_alt };
        let fg = if selected { p.bg } else { p.text };
        let desc_fg = if selected { p.bg } else { p.muted };
        let mut spans = vec![
            Span::styled(
                if selected { " ▸ " } else { "   " },
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}. {}", idx + 1, label),
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ", Style::default().bg(bg)),
            Span::styled(display_fit(desc, width.saturating_sub(34)), Style::default().fg(desc_fg).bg(bg)),
        ];
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓", "选择"), ("Enter", "确认"), ("1/2/3", "快捷"), ("Esc", "取消")],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 项目会话选择 ─────────────────────────────

pub(super) fn draw_projects(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 108, 30, "项目会话 · 当前模型 · 按项目地址查看与选择", p.accent2);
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
    let current = app.current_project_path();
    let current_label = if current.is_empty() { "（未设置）".to_string() } else { current.clone() };
    for part in wrap_line(&format!(" 当前会话项目：{current_label}"), width) {
        lines.push(Line::from(Span::styled(
            part,
            Style::default()
                .fg(if current.is_empty() { p.muted } else { p.accent })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        )));
    }
    if let Some(editor) = &app.projects_editor {
        for part in wrap_line(&format!(" 编辑项目地址：{}", editor_with_cursor(editor)), width) {
            lines.push(Line::from(Span::styled(
                part,
                Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
            )));
        }
        lines.push(Line::from(Span::styled(
            " Enter 保存 · Esc 取消 · 留空清除项目地址 · 支持粘贴（建议使用绝对路径）",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else if app.backend == BackendKind::Dsh && app.dsh_active_session.is_some() {
        lines.push(Line::from(Span::styled(
            " DSH 已有会话的远端工作目录由创建时确定；此处修改仅作本地项目标记与项目分组。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else if app.backend == BackendKind::Dsh {
        lines.push(Line::from(Span::styled(
            " 新 DSH 会话的项目地址将作为远端会话的工作目录（cwd）。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            " 项目地址用于将会话按项目分组与筛选；本地 Strata / 提供方会话仅作本地标记。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " 项目列表 · Enter 查看该项目会话 · S 设为当前会话项目 · E 编辑当前项目地址",
        Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
    )));

    let len = app.project_entries.len();
    if len == 0 {
        lines.push(Line::from(Span::styled(
            " 暂无项目记录：按 E 为当前会话设置项目地址。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let list_top = lines.len();
        let visible = content_h.saturating_sub(list_top).max(1);
        let sel = app.projects_selected.min(len - 1);
        let mut start = app.projects_scroll.min(len.saturating_sub(1));
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.projects_scroll = start;
        for idx in start..(start + visible).min(len) {
            let entry = &app.project_entries[idx];
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let marker_color = if selected { p.accent } else { p.border };
            let filter_active = match &app.history_project_filter {
                None => entry.all,
                Some(filter) => !entry.all && entry.path == *filter,
            };
            let mut stats = format!("{} 个会话", entry.count);
            if entry.count > 0 && entry.latest > 0 {
                stats.push_str(&format!(" · {}", relative_time(entry.latest)));
            }
            if entry.current {
                stats.push_str(" · 当前会话");
            }
            if filter_active && !entry.all {
                stats.push_str(" · 筛选中");
            }
            let stats_shown = stats.clone();
            let stats_w = UnicodeWidthStr::width(stats_shown.as_str());
            let name_budget = width.saturating_sub(2 + stats_w + 2);
            let name = if entry.all {
                "全部项目".to_string()
            } else if entry.path.is_empty() {
                "（未设置项目）".to_string()
            } else {
                truncate_path(&entry.path, name_budget)
            };
            let name_shown =
                if entry.all || entry.path.is_empty() { display_fit(&name, name_budget) } else { name };
            let mut spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default().fg(marker_color).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    name_shown,
                    Style::default()
                        .fg(if selected { p.accent } else { p.text })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            let used: usize = spans.iter().map(span_width).sum();
            let gap = width.saturating_sub(used + stats_w);
            if gap > 0 {
                spans.push(Span::styled(" ".repeat(gap), Style::default().bg(bg)));
            }
            spans.push(Span::styled(
                stats_shown,
                Style::default()
                    .fg(if filter_active {
                        p.accent2
                    } else if entry.current {
                        p.green
                    } else {
                        p.muted
                    })
                    .bg(bg),
            ));
            fill_row_bg(&mut spans, width, bg);
            lines.push(Line::from(spans));
        }
    }

    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    frame.render_widget(
        Paragraph::new(Text::from(lines.into_iter().take(content_h).collect::<Vec<_>>()))
            .style(Style::default().bg(p.panel)),
        content_rect,
    );
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if app.projects_editor.is_some() {
        footer_keys(&[("Enter", "保存"), ("Esc", "取消编辑")], p)
    } else {
        footer_keys(
            &[
                ("↑↓", "选择"),
                ("Enter", "查看会话"),
                ("E", "编辑项目"),
                ("S", "设为当前"),
                ("x", "删除项目"),
                ("R", "刷新"),
                ("Esc", "关闭"),
            ],
            p,
        )
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 历史对话选择（定位思考） ─────────────────────────────

pub(super) fn draw_rounds(frame: &mut Frame, app: &mut App, p: &Palette) {
    let count = app.rounds_entries.len();
    let title = format!("历史对话 · 共 {count} 轮 · Enter 跳转到思考并高亮");
    let modal = draw_modal(frame, p, 118, 30, &title, p.purple);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let list_w = (((width as u32) * 44) / 100).max(36).min(width.saturating_sub(40).max(36) as u32) as usize;
    let preview_w = width.saturating_sub(list_w + 2);
    let list_rect = Rect::new(inner.x, inner.y, list_w as u16, content_h as u16);
    let sep_x = inner.x + list_w as u16;
    let preview_rect = Rect::new(sep_x + 2, inner.y, preview_w as u16, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if app.rounds_entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "当前会话还没有历史对话（发送消息后可在此按需求定位思考过程）。",
                Style::default().fg(p.muted).bg(p.panel),
            )),
            list_rect,
        );
    } else {
        let len = app.rounds_entries.len();
        let sel = app.rounds_selected.min(len - 1);
        let visible = (content_h / 2).max(1);
        let mut start = app.rounds_scroll.min(len - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.rounds_scroll = start;
        let mut left_lines: Vec<Line<'static>> = Vec::new();
        for (idx, round) in app.rounds_entries.iter().enumerate().skip(start).take(visible) {
            let selected = idx == sel;
            let base_bg = if selected { p.panel_alt } else { p.panel };
            let marker_color = if selected { p.accent } else { p.border };
            let marker = Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker_color).bg(base_bg).add_modifier(Modifier::BOLD),
            );
            let has_thinking = !round.thinking_ids.is_empty();
            let mut first: Vec<Span<'static>> = vec![
                marker,
                Span::styled(format!("{:02} ", idx + 1), Style::default().fg(p.muted).bg(base_bg)),
                Span::styled(
                    display_fit(&plain_title(&round.demand), list_w.saturating_sub(8)),
                    Style::default()
                        .fg(if selected { p.accent } else { p.text })
                        .bg(base_bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            fill_row_bg(&mut first, list_w, base_bg);
            left_lines.push(Line::from(first));
            let timing = request_timing(
                app.active_messages(),
                round.user_index,
                app.active_request_submitted_at,
                app.any_generating(),
                now_millis(),
            );
            let elapsed = timing
                .and_then(|t| t.elapsed_ms)
                .map(|ms| {
                    format!(
                        " · 耗时 {}{}",
                        format_duration_ms(ms),
                        if timing.is_some_and(|t| t.running) { "…" } else { "" }
                    )
                })
                .unwrap_or_default();
            let mut meta = format!(
                "{} · {}{}",
                format_clock_secs(timing.map(|t| t.submitted_at).unwrap_or(round.created_at)),
                if has_thinking {
                    format!("{} 项思考", round.thinking_ids.len())
                } else {
                    "无思考过程".to_string()
                },
                elapsed,
            );
            if let Some(model) = &round.model
                && !model.trim().is_empty()
            {
                meta.push_str(&format!(" · {model}"));
            }
            let mut second: Vec<Span<'static>> = vec![Span::styled(
                format!("   {}", display_fit(&meta, list_w.saturating_sub(3))),
                Style::default().fg(if has_thinking { p.accent2 } else { p.muted }).bg(base_bg),
            )];
            fill_row_bg(&mut second, list_w, base_bg);
            left_lines.push(Line::from(second));
        }
        render_window(frame, list_rect, left_lines, p);
    }

    for row in 0..content_h {
        frame.render_widget(
            Paragraph::new(Span::styled("│", Style::default().fg(p.border).bg(p.panel))),
            Rect::new(sep_x, inner.y + row as u16, 1, 1),
        );
    }

    if let Some(round) = app.rounds_entries.get(app.rounds_selected).cloned() {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let messages = app.active_messages();
        let timing = request_timing(
            messages,
            round.user_index,
            app.active_request_submitted_at,
            app.any_generating(),
            now_millis(),
        );
        let submitted_at = timing.map(|t| t.submitted_at).unwrap_or(round.created_at);
        lines.push(Line::from(vec![
            Span::styled(" 历史需求 ", Style::default().fg(p.bg).bg(p.purple).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("  提交于 {}", format_timestamp_secs(submitted_at)),
                Style::default().fg(p.muted).bg(p.panel),
            ),
        ]));
        let mut info = format!(
            " 总耗时：{}",
            timing.and_then(|t| t.elapsed_ms).map(format_duration_ms).unwrap_or_else(|| "—".to_string())
        );
        if timing.is_some_and(|t| t.running) {
            info.push_str("（进行中）");
        }
        info.push_str(&format!(" · {} 项思考", round.thinking_ids.len()));
        lines.push(Line::from(Span::styled(
            info,
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        for part in wrap_line(&round.demand, preview_w) {
            lines.push(Line::from(Span::styled(
                part,
                Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::BOLD),
            )));
        }
        if let Some(model) = &round.model
            && !model.trim().is_empty()
        {
            lines.push(Line::from(Span::styled(
                format!("模型：{model}"),
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
        lines.push(Line::from(""));
        if round.thinking_ids.is_empty() {
            lines.push(Line::from(Span::styled(
                "该需求没有可定位的思考过程。",
                Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                format!("思考项：共 {} 项（Enter 展开并定位最开始的思考项）", round.thinking_ids.len()),
                Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
            )));
            if let Some(first_id) = round.thinking_ids.first()
                && let Some(msg) = messages.iter().find(|m| &m.id == first_id)
            {
                let excerpt = msg.reasoning.as_deref().map(str::trim).unwrap_or("");
                if excerpt.is_empty() {
                    lines.push(Line::from(Span::styled(
                        if msg.pending { "正在思考…" } else { "（暂无思考内容）" },
                        Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
                    )));
                } else {
                    lines.push(Line::from(Span::styled(
                        "最开始思考项节选：",
                        Style::default().fg(p.muted).bg(p.panel),
                    )));
                    for part in wrap_line(excerpt, preview_w).into_iter().take(8) {
                        lines.push(Line::from(Span::styled(
                            part,
                            Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::ITALIC),
                        )));
                    }
                }
            }
        }
        render_window(frame, preview_rect, lines, p);
    }

    let footer = footer_keys(&[("↑↓", "选择"), ("Enter", "跳转并高亮思考"), ("Esc", "关闭")], p);
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 历史输入内容列表 ─────────────────────────────

pub(super) fn draw_input_history(frame: &mut Frame, app: &mut App, p: &Palette) {
    let len = app.input_history_entries.len();
    let title = format!("历史输入记录（不含命令）· 共 {len} 条 · Enter 复制到输入框");
    let modal = draw_modal(frame, p, 116, 30, &title, p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let list_w = (((width as u32) * 42) / 100).max(34).min(width.saturating_sub(40).max(34) as u32) as usize;
    let preview_w = width.saturating_sub(list_w + 2);
    let list_rect = Rect::new(inner.x, inner.y, list_w as u16, content_h as u16);
    let sep_x = inner.x + list_w as u16;
    let preview_rect = Rect::new(sep_x + 2, inner.y, preview_w as u16, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if len == 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "暂无历史输入记录（不包含斜杠命令）。",
                Style::default().fg(p.muted).bg(p.panel),
            )),
            list_rect,
        );
        frame.render_widget(Paragraph::new(footer_keys(&[("Esc", "关闭")], p)), footer_rect);
        return;
    }

    let sel = app.input_history_selected.min(len - 1);
    let visible = (content_h / 2).max(1);
    let mut start = app.input_history_scroll.min(len - 1);
    if sel < start {
        start = sel;
    } else if sel >= start + visible {
        start = sel + 1 - visible;
    }
    app.input_history_scroll = start;

    let mut left_lines: Vec<Line<'static>> = Vec::new();
    for idx in start..(start + visible).min(len) {
        let selected = idx == sel;
        let base_bg = if selected { p.panel_alt } else { p.panel };
        let marker_color = if selected { p.accent } else { p.border };
        let text = app.input_history_entries.get(len - 1 - idx).map(String::as_str).unwrap_or("");
        let first_line = text.lines().next().unwrap_or("").trim();
        let line_count = text.lines().count().max(1);
        let char_count = text.chars().count();
        let marker = Span::styled(
            if selected { "▸ " } else { "  " },
            Style::default().fg(marker_color).bg(base_bg).add_modifier(Modifier::BOLD),
        );
        let mut first: Vec<Span<'static>> = vec![
            marker,
            Span::styled(
                format!("#{:02} ", idx + 1),
                Style::default()
                    .fg(if selected { p.accent2 } else { p.muted })
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                display_fit(&plain_title(first_line), list_w.saturating_sub(8)),
                Style::default()
                    .fg(if selected { p.accent } else { p.text })
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        fill_row_bg(&mut first, list_w, base_bg);
        left_lines.push(Line::from(first));
        let mut second: Vec<Span<'static>> = vec![Span::styled(
            format!("   {line_count} 行 · {char_count} 字"),
            Style::default().fg(p.muted).bg(base_bg),
        )];
        fill_row_bg(&mut second, list_w, base_bg);
        left_lines.push(Line::from(second));
    }
    render_window(frame, list_rect, left_lines, p);

    for row in 0..content_h {
        frame.render_widget(
            Paragraph::new(Span::styled("│", Style::default().fg(p.border).bg(p.panel))),
            Rect::new(sep_x, inner.y + row as u16, 1, 1),
        );
    }

    let selected_text = app.input_history_entries.get(len - 1 - sel).map(String::as_str).unwrap_or("");
    let line_count = selected_text.lines().count().max(1);
    let char_count = selected_text.chars().count();
    let mut preview_lines: Vec<Line<'static>> = Vec::new();
    preview_lines.push(Line::from(vec![
        Span::styled(" 完整内容 ", Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!("  #{:02} · {} 行 · {} 字", sel + 1, line_count, char_count),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    preview_lines.push(Line::from(""));
    for raw in selected_text.split('\n') {
        if raw.trim().is_empty() {
            preview_lines.push(Line::from(""));
            continue;
        }
        for part in wrap_line(raw, preview_w) {
            preview_lines.push(Line::from(Span::styled(part, Style::default().fg(p.text).bg(p.panel))));
        }
    }
    let preview_max = preview_lines.len().saturating_sub(content_h);
    if app.input_history_preview_scroll > preview_max {
        app.input_history_preview_scroll = preview_max;
    }
    let top = app.input_history_preview_scroll;
    let window: Vec<Line<'static>> = preview_lines.into_iter().skip(top).take(content_h.max(1)).collect();
    frame.render_widget(Paragraph::new(Text::from(window)).style(Style::default().bg(p.panel)), preview_rect);

    let footer = footer_keys(
        &[("↑↓", "选择"), ("PgUp/PgDn", "预览滚动"), ("Enter", "复制到输入框"), ("Esc", "关闭")],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── 所有命令列表 ─────────────────────────────

pub(super) fn draw_commands(frame: &mut Frame, app: &mut App, p: &Palette) {
    let count = COMMANDS.len();
    let title = format!("所有命令 · 共 {count} 个 · Enter 执行");
    let wanted_h = (count as u16 + 4).clamp(12, 46);
    let modal = draw_modal(frame, p, 112, wanted_h, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 30 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);

    if count == 0 {
        frame.render_widget(
            Paragraph::new(Span::styled("暂无可用命令。", Style::default().fg(p.muted).bg(p.panel))),
            content_rect,
        );
        frame.render_widget(Paragraph::new(footer_keys(&[("Esc", "关闭")], p)), footer_rect);
        return;
    }

    let sel = app.commands_selected.min(count - 1);
    let visible = content_h.max(1);
    let start = if sel >= visible { sel + 1 - visible } else { 0 };
    app.commands_scroll = start;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (idx, cmd) in COMMANDS.iter().enumerate().skip(start).take(visible) {
        let selected = idx == sel;
        let bg = if selected { p.panel_alt } else { p.panel };
        let marker_color = if selected { p.accent } else { p.border };
        let usage_w = 28usize;
        let usage = display_fit(cmd.usage, usage_w.saturating_sub(1));
        let usage_pad = " ".repeat(usage_w.saturating_sub(UnicodeWidthStr::width(usage.as_str())));
        let desc = display_fit(cmd.desc, width.saturating_sub(3 + usage_w + 2));
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker_color).bg(bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{usage}{usage_pad}"),
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ", Style::default().bg(bg)),
            Span::styled(desc, Style::default().fg(if selected { p.text } else { p.muted }).bg(bg)),
        ];
        fill_row_bg(&mut spans, width, bg);
        lines.push(Line::from(spans));
    }
    render_window(frame, content_rect, lines, p);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓", "选择"), ("PgUp/PgDn", "翻页"), ("Enter", "执行"), ("Esc", "关闭")],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 思考详情 / 工具详情 ─────────────────────────────

fn tool_status_label(status: Option<ToolCallStatus>, is_error: bool) -> &'static str {
    match status {
        Some(ToolCallStatus::Running) => "执行中",
        Some(ToolCallStatus::WaitingApproval) => "等待审批",
        Some(ToolCallStatus::Completed) => {
            if is_error {
                "失败"
            } else {
                "已完成"
            }
        }
        Some(ToolCallStatus::Failed) => "失败",
        None => {
            if is_error {
                "失败"
            } else {
                "完成"
            }
        }
    }
}

pub(super) fn draw_thinking_detail(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 112, 32, "思考详情", p.purple);
    let inner = modal.inner;
    if inner.height < 3 || inner.width < 20 {
        return;
    }
    let width = inner.width as usize;
    let mut last_user: Option<&Message> = None;
    let mut items: Vec<(&Message, Option<&Message>)> = Vec::new();
    for msg in app.active_messages() {
        match msg.role {
            Role::User => {
                if !msg.content.trim().is_empty() {
                    last_user = Some(msg);
                }
            }
            Role::Assistant => {
                let has_reasoning = msg.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty());
                if has_reasoning || msg.pending {
                    items.push((msg, last_user));
                }
            }
            Role::System => {}
        }
    }
    let idx = app.thinking_detail_index.unwrap_or(0).min(items.len().saturating_sub(1));
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut scroll_hint = false;
    if items.is_empty() {
        lines.push(Line::from(Span::styled(
            "暂无思考项可查看（模型尚未返回思考内容）",
            Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
        )));
    } else {
        let (msg, user) = items[idx];
        let state = if msg.pending { "思考中…" } else { "已完成 / 历史思考" };
        lines.push(Line::from(Span::styled(
            format!("思考项 {}/{} · {state}", idx + 1, items.len()),
            Style::default().fg(p.purple).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        if let Some(model) = msg.model.as_deref().filter(|m| !m.trim().is_empty()) {
            lines.push(kv("模型", model.to_string(), p));
        }
        if let Some(stats) = &msg.stats {
            let mut parts = vec![format!("总 {} tok", stats.total())];
            if let Some(tps) = stats.tok_per_sec {
                parts.push(format!("{tps:.1} tok/s"));
            }
            if let Some(ms) = stats.elapsed_ms {
                parts.push(format!("耗时 {}", format_duration_ms(ms)));
            }
            lines.push(kv("统计", parts.join(" · "), p));
        }
        lines.push(kv("时间", format_timestamp_secs(msg.created_at), p));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "▸ 所属用户需求（完整）",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        if let Some(user) = user {
            for line in wrapped_line(
                user.content.trim(),
                width,
                "  ",
                "  ",
                Style::default().fg(p.text).bg(p.panel),
                Style::default().fg(p.purple).bg(p.panel),
            ) {
                lines.push(line);
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  （未关联到用户需求）",
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "▸ 模型思考过程（完整）",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        let reasoning = msg.reasoning.as_deref().unwrap_or("").trim();
        if reasoning.is_empty() {
            lines.push(Line::from(Span::styled(
                if msg.pending {
                    "  （模型思考中，尚未输出思考内容…）"
                } else {
                    "  （无思考内容）"
                },
                Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
            )));
        } else {
            for line in wrapped_line(
                reasoning,
                width,
                "  ",
                "  ",
                Style::default().fg(p.text).bg(p.panel).add_modifier(Modifier::ITALIC),
                Style::default().fg(p.purple).bg(p.panel),
            ) {
                lines.push(line);
            }
        }
        if !msg.tool_calls.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "▸ 关联工具调用（按 Alt+3 进入工具窗口并 Enter 查看详情）",
                Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
            )));
            for call in &msg.tool_calls {
                lines.push(Line::from(Span::styled(
                    display_fit(
                        &format!(
                            "  • {} · {} · {}",
                            call.name,
                            tool_status_label(call.status, call.is_error),
                            call.summary
                        ),
                        width,
                    ),
                    Style::default().fg(p.text).bg(p.panel),
                )));
            }
        }
        scroll_hint = true;
    }
    let content_h = inner.height.saturating_sub(1) as usize;
    let max_scroll = lines.len().saturating_sub(content_h);
    let scroll = app.detail_scroll.min(max_scroll);
    app.detail_scroll = scroll;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let window: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(content_h).collect();
    render_window(frame, content_rect, window, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if scroll_hint {
        footer_keys(&[("↑↓", "滚动"), ("PgUp/PgDn", "翻页"), ("Home/End", "顶/底"), ("Esc", "关闭")], p)
    } else {
        footer_keys(&[("Esc", "关闭")], p)
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

pub(super) fn draw_tool_detail(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 112, 32, "工具详情", p.accent2);
    let inner = modal.inner;
    if inner.height < 3 || inner.width < 20 {
        return;
    }
    let width = inner.width as usize;
    struct ToolItem<'a> {
        msg: &'a Message,
        call: &'a ToolCallInfo,
        user: Option<&'a Message>,
    }
    let mut last_user: Option<&Message> = None;
    let mut items: Vec<ToolItem<'_>> = Vec::new();
    for msg in app.active_messages() {
        match msg.role {
            Role::User => {
                if !msg.content.trim().is_empty() {
                    last_user = Some(msg);
                }
            }
            Role::Assistant => {
                for call in &msg.tool_calls {
                    items.push(ToolItem { msg, call, user: last_user });
                }
            }
            Role::System => {}
        }
    }
    let idx = app.tool_detail_index.unwrap_or(0).min(items.len().saturating_sub(1));
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut scroll_hint = false;
    if items.is_empty() {
        lines.push(Line::from(Span::styled(
            "暂无工具调用项可查看",
            Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
        )));
    } else {
        let item = &items[idx];
        let call = item.call;
        lines.push(Line::from(Span::styled(
            format!("工具项 {}/{} · {}", idx + 1, items.len(), call.name),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        lines.push(kv("工具名称", call.name.clone(), p));
        lines.push(kv("状态", tool_status_label(call.status, call.is_error).to_string(), p));
        if let Some(model) = item.msg.model.as_deref().filter(|m| !m.trim().is_empty()) {
            lines.push(kv("模型", model.to_string(), p));
        }
        if let Some(call_id) = call.call_id.as_deref().filter(|s| !s.trim().is_empty()) {
            lines.push(kv("call_id", call_id.to_string(), p));
        }
        if !call.summary.trim().is_empty() {
            lines.push(kv("摘要", display_fit(call.summary.trim(), width.saturating_sub(14)), p));
        }
        if let Some(started) = call.started_at {
            lines.push(kv("开始时间", format_timestamp_secs(started), p));
        }
        if let Some(finished) = call.finished_at {
            lines.push(kv("结束时间", format_timestamp_secs(finished), p));
        }
        if let (Some(s), Some(f)) = (call.started_at, call.finished_at)
            && f >= s
        {
            lines.push(kv("耗时", format_duration_ms((f - s).max(0) as u64), p));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "▸ 所属用户需求",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        if let Some(user) = item.user {
            let demand = user.content.trim();
            for line in wrapped_line(
                demand,
                width,
                "  ",
                "  ",
                Style::default().fg(p.text).bg(p.panel),
                Style::default().fg(p.purple).bg(p.panel),
            ) {
                lines.push(line);
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  （未关联到用户需求）",
                Style::default().fg(p.muted).bg(p.panel),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "▸ 调用参数",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        let args = call.args.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("（无参数）");
        for line in wrapped_line(
            args,
            width,
            "  ",
            "  ",
            Style::default().fg(p.text).bg(p.panel),
            Style::default().fg(p.muted).bg(p.panel),
        ) {
            lines.push(line);
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            if call.is_error { "▸ 错误 / 输出" } else { "▸ 执行结果 / 输出" },
            Style::default()
                .fg(if call.is_error { p.red } else { p.green })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        )));
        let output = call.output.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("（无输出）");
        for line in wrapped_line(
            output,
            width,
            "  ",
            "  ",
            Style::default().fg(if call.is_error { p.red } else { p.text }).bg(p.panel),
            Style::default().fg(p.muted).bg(p.panel),
        ) {
            lines.push(line);
        }
        scroll_hint = true;
    }
    let content_h = inner.height.saturating_sub(1) as usize;
    let max_scroll = lines.len().saturating_sub(content_h);
    let scroll = app.detail_scroll.min(max_scroll);
    app.detail_scroll = scroll;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let window: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(content_h).collect();
    render_window(frame, content_rect, window, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if scroll_hint {
        footer_keys(&[("↑↓", "滚动"), ("PgUp/PgDn", "翻页"), ("Home/End", "顶/底"), ("Esc", "关闭")], p)
    } else {
        footer_keys(&[("Esc", "关闭")], p)
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

fn queue_backend_label(app: &App, backend: &BackendKind) -> String {
    match backend {
        BackendKind::Strata => "本地".to_string(),
        BackendKind::Dsh => "DSH".to_string(),
        BackendKind::Provider(id) => app
            .providers
            .iter()
            .find(|provider| provider.id() == id)
            .map(|provider| provider.name())
            .unwrap_or_else(|| id.clone()),
    }
}

pub(super) fn draw_queue_picker(frame: &mut Frame, app: &mut App, p: &Palette) {
    if app.queue.is_empty() {
        app.overlay = None;
        return;
    }
    let len = app.queue.len();
    if app.queue_picker_actions {
        let idx = app.queue_picker_selected.min(len - 1);
        let item = &app.queue[idx];
        let title = format!("排队操作 · 第 {}/{} 项（执行序号 #{}）", idx + 1, len, idx + 1);
        let modal = draw_modal(frame, p, 78, 18, &title, p.accent2);
        let inner = modal.inner;
        if inner.height < 4 || inner.width < 24 {
            return;
        }
        let width = inner.width as usize;
        let content_h = inner.height.saturating_sub(1) as usize;
        let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
        let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let waited = (now_millis() - item.created_at).max(0) as u64;
        let mut meta = format!(
            "后端：{} · 提交 {} · 已等待 {}",
            queue_backend_label(app, &item.backend),
            format_clock_secs(item.created_at),
            format_duration_ms(waited)
        );
        if !item.attachments.is_empty() {
            meta.push_str(&format!(" · 附件 {} 个", item.attachments.len()));
        }
        lines.push(Line::from(Span::styled(
            display_fit(&meta, width),
            Style::default().fg(p.muted).bg(p.panel),
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "用户需求：",
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        let demand = item.text.replace(['\r', '\n'], " ");
        let mut demand_lines: Vec<String> = Vec::new();
        for part in wrap_line(&demand, width.saturating_sub(4).max(8)) {
            demand_lines.push(part);
        }
        let max_demand_lines = 4usize;
        for line_text in demand_lines.iter().take(max_demand_lines) {
            lines.push(Line::from(Span::styled(
                format!("  {line_text}"),
                Style::default().fg(p.text).bg(p.panel),
            )));
        }
        if demand_lines.len() > max_demand_lines {
            lines.push(Line::from(Span::styled(
                "  …（需求较长，已省略显示）",
                Style::default().fg(p.muted).bg(p.panel).add_modifier(Modifier::ITALIC),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "请选择操作（↑↓ 选择，Enter 确认，Esc 返回列表）：",
            Style::default().fg(p.panel).bg(p.accent2).add_modifier(Modifier::BOLD),
        )));
        let options = [
            ("取消 [x]", "取消该排队需求（从队列移除）"),
            ("往上插队 [b]", "进入绑定光标模式：↑/↓ 逐行移动任意行数，Enter 确认，Esc 取消恢复"),
            ("往后插队 [a]", "直接移到队尾，最后执行"),
        ];
        for (i, (label, desc)) in options.iter().enumerate() {
            let selected = app.queue_picker_action == i;
            let bg = if selected { p.accent2 } else { p.panel };
            let fg = if selected { p.bg } else { p.text };
            let marker = if selected { "▸ " } else { "  " };
            let line_text = display_fit(&format!("{marker}{}. {label} — {desc}", i + 1), width);
            let option_style = if selected {
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(fg).bg(bg)
            };
            lines.push(Line::from(Span::styled(line_text, option_style)));
        }
        render_window(frame, content_rect, lines, p);
        frame.render_widget(
            Paragraph::new(footer_keys(
                &[
                    ("↑↓", "选择操作"),
                    ("b/2", "往上插队模式"),
                    ("a/3", "移到队尾"),
                    ("x/1", "取消"),
                    ("Enter", "确认"),
                    ("Esc", "返回列表"),
                ],
                p,
            )),
            footer_rect,
        );
        return;
    }

    let state = if app.queue_paused {
        "已暂停"
    } else if app.any_generating() {
        "当前完成后自动执行"
    } else {
        "等待执行"
    };
    let move_mode = app.queue_picker_move_mode;
    let title = if move_mode {
        format!(
            "排队需求 · 移动模式 · 已绑定第 {} 项（原第 {} 项） · {} · 从上到下执行",
            app.queue_picker_selected + 1,
            app.queue_picker_move_origin + 1,
            state
        )
    } else {
        format!("排队需求 · {} 项 · {} · 从上到下按序号执行 · Alt+` 操作", len, state)
    };
    let modal = draw_modal(frame, p, 104, 28, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let selected = app.queue_picker_selected.min(len - 1);
    app.queue_picker_selected = selected;
    let visible = content_h;
    let start = if selected >= visible { selected + 1 - visible } else { 0 };
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (offset, item) in app.queue.iter().skip(start).take(visible).enumerate() {
        let idx = start + offset;
        let is_sel = idx == selected;
        let bg = if is_sel { if move_mode { p.accent2 } else { p.accent } } else { p.panel };
        let fg = if is_sel { p.bg } else { p.text };
        let marker = if move_mode && is_sel {
            " ↕ "
        } else if is_sel {
            " ▸ "
        } else {
            "   "
        };
        let number = format!("#{:>2} ", idx + 1);
        let mut meta =
            format!("{} · {}", queue_backend_label(app, &item.backend), format_clock_secs(item.created_at));
        if !item.attachments.is_empty() {
            meta.push_str(&format!(" · 附件{}", item.attachments.len()));
        }
        let meta_w = UnicodeWidthStr::width(meta.as_str());
        let prefix_w = 5 + UnicodeWidthStr::width(number.as_str());
        let reserve = meta_w + 2;
        let text_w = width.saturating_sub(prefix_w + reserve).max(8);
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
        let used: usize = spans.iter().map(|span| UnicodeWidthStr::width(span.content.as_ref())).sum();
        if width > used + UnicodeWidthStr::width(meta.as_str()) {
            let gap = width - used - UnicodeWidthStr::width(meta.as_str());
            spans.push(Span::styled(" ".repeat(gap), Style::default().bg(bg)));
            spans.push(Span::styled(meta, Style::default().fg(if is_sel { p.bg } else { p.muted }).bg(bg)));
        }
        lines.push(Line::from(spans));
    }
    render_window(frame, content_rect, lines, p);
    let footer = if move_mode {
        footer_keys(
            &[("↑↓", "逐行移动绑定项（上/下任意行）"), ("Enter", "确认位置"), ("Esc", "取消并恢复原位置")],
            p,
        )
    } else {
        footer_keys(&[("↑↓", "滚动选择"), ("Enter", "操作（取消/插队/后排）"), ("Esc", "关闭")], p)
    };
    frame.render_widget(Paragraph::new(footer).style(Style::default().bg(p.panel)), footer_rect);
}

pub(super) fn draw_recent_commands(frame: &mut Frame, app: &mut App, p: &Palette) {
    let len = app.recent_commands_entries.len();
    let title = format!("历史有效命令（不含需求文本）· 共 {len} 条 · 按执行顺序 · Enter 执行");
    let modal = draw_modal(frame, p, 116, 30, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let list_w = (((width as u32) * 46) / 100).max(34).min(width.saturating_sub(40).max(34) as u32) as usize;
    let preview_w = width.saturating_sub(list_w + 2);
    let list_rect = Rect::new(inner.x, inner.y, list_w as u16, content_h as u16);
    let sep_x = inner.x + list_w as u16;
    let preview_rect = Rect::new(sep_x + 2, inner.y, preview_w as u16, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    if len == 0 {
        frame.render_widget(
            Paragraph::new(Span::styled("暂无已执行的有效命令。", Style::default().fg(p.muted).bg(p.panel))),
            list_rect,
        );
        frame.render_widget(Paragraph::new(footer_keys(&[("Esc", "关闭")], p)), footer_rect);
        return;
    }
    let sel = app.recent_commands_selected.min(len - 1);
    app.recent_commands_selected = sel;
    let visible = content_h.max(1);
    let start = if sel >= visible { sel + 1 - visible } else { 0 };
    let mut left_lines: Vec<Line<'static>> = Vec::new();
    for (idx, text) in app.recent_commands_entries.iter().enumerate().skip(start).take(visible) {
        let selected = idx == sel;
        let base_bg = if selected { p.panel_alt } else { p.panel };
        let marker_color = if selected { p.accent } else { p.border };
        let text = text.as_str();
        let first_line = text.lines().next().unwrap_or("").trim();
        let line_count = text.lines().count().max(1);
        let prefix = format!("#{:03} ", idx + 1);
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default().fg(marker_color).bg(base_bg).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                prefix.clone(),
                Style::default()
                    .fg(if selected { p.accent2 } else { p.muted })
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                display_fit(&plain_title(first_line), list_w.saturating_sub(4 + prefix.chars().count() + 4)),
                Style::default()
                    .fg(if selected { p.accent } else { p.text })
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if line_count > 1 {
            spans.push(Span::styled(format!("  [{line_count}行]"), Style::default().fg(p.muted).bg(base_bg)));
        }
        fill_row_bg(&mut spans, list_w, base_bg);
        left_lines.push(Line::from(spans));
    }
    render_window(frame, list_rect, left_lines, p);
    for row in 0..content_h {
        frame.render_widget(
            Paragraph::new(Span::styled("│", Style::default().fg(p.border).bg(p.panel))),
            Rect::new(sep_x, inner.y + row as u16, 1, 1),
        );
    }
    let selected_text = app.recent_commands_entries.get(sel).map(String::as_str).unwrap_or("");
    let line_count = selected_text.lines().count().max(1);
    let char_count = selected_text.chars().count();
    let mut preview_lines: Vec<Line<'static>> = vec![
        Line::from(vec![
            Span::styled(" 完整命令 ", Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" 第 {} 条（执行顺序） · {line_count} 行 · {char_count} 字", sel + 1),
                Style::default().fg(p.muted).bg(p.panel),
            ),
        ]),
        Line::from(""),
    ];
    for raw in selected_text.split('\n') {
        if raw.is_empty() {
            preview_lines.push(Line::from(""));
            continue;
        }
        for part in wrap_line(raw, preview_w.saturating_sub(1).max(8)) {
            preview_lines.push(Line::from(Span::styled(part, Style::default().fg(p.text).bg(p.panel))));
        }
    }
    render_window(frame, preview_rect, preview_lines, p);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[("↑↓", "选择"), ("PgUp/PgDn", "翻页"), ("Enter", "执行该命令"), ("Esc", "关闭")],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 上传附件面板（Alt+→） ─────────────────────────────

pub(super) fn draw_upload_picker(frame: &mut Frame, app: &mut App, p: &Palette) {
    let pending = app.pending_attachments.len();
    let title = format!("上传附件 · 选择类型 · 暂存区 {pending} 个");
    let modal = draw_modal(frame, p, 82, 15, &title, p.accent);
    let inner = modal.inner;
    if inner.height < 4 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let options = [
        ("文件", "文本/代码/文档/其他二进制文件（上限 12 MiB）", "1"),
        ("图像", "png / jpg / jpeg / gif / webp / bmp（image_url 发送）", "2"),
        ("音频", "mp3 / wav / ogg / flac / m4a / aac（input_audio 发送）", "3"),
    ];
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        "选择要添加到待发送暂存区的附件类型：",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));
    for (idx, (name, desc, key)) in options.iter().enumerate() {
        let selected = app.upload_picker_selected == idx;
        let marker = if selected { "❯ " } else { "  " };
        let style = if selected {
            Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text).bg(p.panel)
        };
        lines.push(Line::from(vec![
            Span::styled(marker.to_string(), Style::default().fg(p.accent).bg(p.panel)),
            Span::styled(format!("[{key}] {name}  "), style),
            Span::styled(
                display_fit(desc, width.saturating_sub(12)),
                Style::default().fg(p.muted).bg(p.panel),
            ),
        ]));
    }
    lines.push(Line::from(""));
    if app.pending_attachments.is_empty() {
        lines.push(Line::from(Span::styled(
            "暂存区为空；添加后将在提交需求时随消息一起上传。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let names: Vec<String> = app.pending_attachments.iter().take(4).map(|a| a.name.clone()).collect();
        lines.push(Line::from(Span::styled(
            format!("暂存区（{} 个）：{}", pending, names.join("、")),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    render_window(frame, content_rect, lines, p);
    let footer =
        footer_keys(&[("↑↓", "选择"), ("1/2/3", "快速选择"), ("Enter", "输入路径"), ("Esc", "取消")], p);
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

pub(super) fn draw_attach_path(frame: &mut Frame, app: &mut App, p: &Palette) {
    let (kind_label, hint) = match app.attach_path_kind {
        Some(AttachmentKind::Image) => ("图像", "png / jpg / jpeg / gif / webp / bmp"),
        Some(AttachmentKind::Audio) => ("音频", "mp3 / wav / ogg / flac / m4a / aac"),
        _ => ("文件", "文本 / 代码 / 文档 / 其他二进制文件"),
    };
    let pending = app.pending_attachments.len();
    let title = format!("添加{kind_label}到暂存区 · 输入路径和文件名 · 暂存区 {pending} 个");
    let modal = draw_modal(frame, p, 104, 18, &title, p.accent);
    let inner = modal.inner;
    if inner.height < 5 || inner.width < 24 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!("类型：{kind_label}（{hint}）· 单文件上限 12 MiB，最多暂存 8 个"),
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(Span::styled(
        "路径支持绝对路径、~/ 与相对项目根目录；每行一个路径/文件名，可一次添加多个（Shift+Enter 换行）",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));
    let with_cursor = editor_with_cursor(&app.attach_path_editor);
    let editor_inner_w = width.saturating_sub(2).max(8);
    let mut editor_lines: Vec<Line<'static>> = Vec::new();
    for raw in with_cursor.split('\n') {
        for part in wrap_line(raw, editor_inner_w) {
            editor_lines.push(Line::from(Span::styled(part, Style::default().fg(p.text).bg(p.panel))));
        }
    }
    if editor_lines.is_empty() {
        editor_lines.push(Line::from(Span::styled("▌", Style::default().fg(p.accent).bg(p.panel))));
    }
    lines.extend(editor_lines);
    if !app.pending_attachments.is_empty() {
        let names: Vec<String> = app.pending_attachments.iter().take(4).map(|a| a.name.clone()).collect();
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("当前暂存区（{} 个）：{}", pending, names.join("、")),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    render_window(frame, content_rect, lines, p);
    let footer = footer_keys(&[("Enter", "添加到暂存区"), ("Shift+Enter", "换行"), ("Esc", "取消")], p);
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── F12 系统设置 ─────────────────────────────

pub(super) fn draw_system_settings(frame: &mut Frame, app: &mut App, p: &Palette) {
    let en = app.is_english();
    let title = if en { "System Settings · F12" } else { "系统设置 · F12" };
    let modal = draw_modal(frame, p, 106, 44, title, p.accent2);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 36 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let rows = app.settings_row_count();
    if app.settings_selected >= rows {
        app.settings_selected = rows.saturating_sub(1);
    }
    let plugin_count = app.settings_plugin_count();
    let shortcut_start = app.settings_shortcut_start();
    let mut lines: Vec<(Option<usize>, Line<'static>)> = Vec::new();
    let section = |title: String| -> Line<'static> {
        Line::from(Span::styled(
            format!("▸ {title}"),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ))
    };
    let info = |text: String| -> Line<'static> {
        Line::from(Span::styled(text, Style::default().fg(p.muted).bg(p.panel)))
    };
    let header = if en {
        "All changes are saved immediately to the default config file; later updates/restarts read them automatically."
    } else {
        "以下所有设置与修改实时生效并立即保存到默认配置目录；后续更新/重启自动读取应用。"
    };
    for part in
        wrap_line(&format!("{header}  路径：{}", app.paths.config_file().display()), width.saturating_sub(2))
    {
        lines.push((None, info(format!(" {part}"))));
    }
    lines.push((None, Line::from("")));

    let mk_row = |idx: usize,
                  label: String,
                  value: String,
                  hint: String,
                  selected: bool|
     -> (Option<usize>, Line<'static>) {
        let bg = if selected { p.panel_alt } else { p.panel };
        let label_w = 26usize;
        let value_w = 30usize;
        let label_shown = display_fit(&label, label_w);
        let value_shown = display_fit(&value, value_w);
        let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let pad2 = value_w.saturating_sub(UnicodeWidthStr::width(value_shown.as_str()));
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default()
                    .fg(if selected { p.accent } else { p.border })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label_shown}{}", " ".repeat(pad1)),
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{value_shown}{}", " ".repeat(pad2)),
                Style::default()
                    .fg(if selected { p.text } else { p.green })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ", Style::default().bg(bg)),
        ];
        let used: usize = spans.iter().map(span_width).sum();
        spans.push(Span::styled(
            display_fit(&hint, width.saturating_sub(used)),
            Style::default().fg(p.muted).bg(bg),
        ));
        fill_row_bg(&mut spans, width, bg);
        (Some(idx), Line::from(spans))
    };

    lines.push((
        None,
        section(if en {
            "Appearance & Language".to_string()
        } else {
            "语言 / 主题配色 / 截断滚动".to_string()
        }),
    ));
    lines.push(mk_row(
        0,
        if en { "System language".into() } else { "系统语言".into() },
        if app.config.ui.language == "en-US" { "English (en-US)".into() } else { "中文 (zh-CN)".into() },
        if en {
            "←→/Enter toggle; immediate".into()
        } else {
            "←→ / Enter 切换：中文 ↔ English；立即生效".into()
        },
        app.settings_selected == 0,
    ));
    lines.push(mk_row(
        1,
        if en { "Theme colors".into() } else { "主题配色".into() },
        match app.theme {
            ThemeKind::Aurora => if en { "Aurora" } else { "极光" }.into(),
            ThemeKind::Ember => if en { "Ember" } else { "余烬" }.into(),
            ThemeKind::Mono => if en { "Mono" } else { "单色" }.into(),
        },
        if en {
            "←→/Enter cycle: Aurora / Ember / Mono".into()
        } else {
            "←→ / Enter 循环：极光 / 余烬 / 单色".into()
        },
        app.settings_selected == 1,
    ));
    lines.push(mk_row(
        2,
        if en { "Truncated text scrolling".into() } else { "截断信息自动滚动".into() },
        if app.config.ui.marquee_enabled {
            if en { "Enabled".into() } else { "开启".into() }
        } else if en {
            "Disabled".into()
        } else {
            "关闭".into()
        },
        if en {
            "←→/Enter toggle idle marquee scrolling".into()
        } else {
            "←→ / Enter 开关：主界面空闲时被截断文本自动左滚（弹层打开期间保持静态截断）".into()
        },
        app.settings_selected == 2,
    ));
    lines.push((None, Line::from("")));
    lines.push((
        None,
        section(if en {
            "Plugins (MCP servers)".to_string()
        } else {
            "插件（MCP 服务器）".to_string()
        }),
    ));
    if plugin_count == 0 {
        lines.push((
            None,
            info(if en {
                "  No plugins configured. Add [[mcp_servers]] in config.toml to enable MCP tool plugins."
                    .to_string()
            } else {
                "  尚未配置插件：可在 config.toml 添加 [[mcp_servers]] 启用 MCP 工具插件；启停状态会保存。"
                    .to_string()
            }),
        ));
    } else {
        for (idx, server) in app.config.mcp_servers.iter().enumerate() {
            let transport = if server.transport.is_empty() { "stdio" } else { server.transport.as_str() };
            let target = if transport == "stdio" { server.command.clone() } else { server.url.clone() };
            lines.push(mk_row(
                3 + idx,
                format!("插件 {}", server.name),
                if server.enabled {
                    if en { "Enabled".into() } else { "已启用".into() }
                } else if en {
                    "Disabled".into()
                } else {
                    "已禁用".into()
                },
                format!("{transport} · {target} · ←→/Enter 启停并刷新 MCP"),
                app.settings_selected == 3 + idx,
            ));
        }
    }
    lines.push((None, Line::from("")));
    lines.push((
        None,
        section(if en {
            "Function key bindings (F1–F12; ←→/Enter cycle, duplicate actions auto-cleared)".to_string()
        } else {
            "快捷键配置（F1–F12；←→/Enter 循环切换动作，同一动作自动去重，空表示未分配）".to_string()
        }),
    ));
    for idx in 0..12 {
        let row_idx = shortcut_start + idx;
        let action = app.config.ui.shortcuts.key_action(idx);
        let label = crate::config::shortcut_action_label(action, en);
        let hint = if action.is_empty() {
            if en {
                "Unassigned; ←→/Enter to assign an action".into()
            } else {
                "未分配功能；↑↓ 选择后 ←→/Enter 绑定动作".into()
            }
        } else if en {
            format!("Bound to {label}; ←→/Enter to reassign")
        } else {
            format!("绑定动作：{label}；←→/Enter 修改")
        };
        lines.push(mk_row(
            row_idx,
            format!("F{} 功能键", idx + 1),
            label.to_string(),
            hint,
            app.settings_selected == row_idx,
        ));
    }

    let selected_line = lines.iter().position(|(row, _)| *row == Some(app.settings_selected)).unwrap_or(0);
    let mut start = app.settings_scroll.min(lines.len().saturating_sub(1));
    if selected_line < start {
        start = selected_line;
    } else if selected_line >= start + content_h {
        start = selected_line + 1 - content_h;
    }
    app.settings_scroll = start;
    let page: Vec<Line<'static>> = lines.into_iter().skip(start).take(content_h).map(|(_, l)| l).collect();
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, page, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if en {
        footer_keys(&[("↑↓", "Select"), ("←→/Enter", "Change"), ("Esc", "Close")], p)
    } else {
        footer_keys(&[("↑↓", "选择"), ("←→/Enter", "切换/循环"), ("Esc", "关闭")], p)
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── F6 控制台 ─────────────────────────────

pub(super) fn draw_console(frame: &mut Frame, app: &mut App, p: &Palette) {
    let modal = draw_modal(frame, p, 112, 46, "控制台（旧 /console 面板；F2 服务设置为统一入口）", p.accent2);
    let inner = modal.inner;
    if inner.height < 10 || inner.width < 40 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let list_h = 7usize.min((app.console_models.len() + 1).max(1)).min(content_h.saturating_sub(12).max(3));
    let list_focus = app.console_focus_list;
    lines.push(Line::from(vec![
        Span::styled(
            if list_focus { "▸ 模型列表 " } else { "  模型列表 " },
            Style::default()
                .fg(if list_focus { p.accent } else { p.muted })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "（全部检测到的本地/在线模型 · 激活高亮 · Tab 切换焦点）· 共 {} 个",
                app.console_models.len()
            ),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    let len = app.console_models.len();
    if len == 0 {
        lines.push(Line::from(Span::styled(
            "  尚无检测到的模型；按 R 刷新或按 L 登录 DSH / W 网页登录账号 / A 配置 API Key。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let sel = app.console_selected.min(len - 1);
        let visible = list_h.saturating_sub(1).max(1);
        let mut start = app.console_scroll.min(len - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + visible {
            start = sel + 1 - visible;
        }
        app.console_scroll = start;
        for (idx, model) in app.console_models.iter().enumerate().skip(start).take(visible) {
            let selected = idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let active_style = if model.active { p.green } else { p.text };
            let mut first = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    if model.active { "● 激活 " } else { "○ 未激活 " },
                    Style::default()
                        .fg(if model.active { p.green } else { p.muted })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("[{}] ", model.class_label()),
                    Style::default().fg(if model.local { p.accent } else { p.purple }).bg(bg),
                ),
                Span::styled(
                    display_fit(
                        &format!("{} · {}", model.backend_label(), model.name),
                        width.saturating_sub(46),
                    ),
                    Style::default().fg(active_style).bg(bg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        "  {} · {}",
                        model.status,
                        if model.available { "可用" } else { "未连接/不可用" }
                    ),
                    Style::default().fg(if model.available { p.muted } else { p.red }).bg(bg),
                ),
            ];
            fill_row_bg(&mut first, width, bg);
            lines.push(Line::from(first));
        }
    }
    lines.push(Line::from(Span::styled("─".repeat(width), Style::default().fg(p.border).bg(p.panel))));
    if let Some(model) = app.console_selected_model() {
        let active_label = if model.active { "● 当前激活" } else { "○ 未激活" };
        lines.push(Line::from(vec![
            Span::styled(
                format!(" 设置 · {active_label} · {} · ", model.class_label()),
                Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} · {}", model.backend_label(), model.name),
                Style::default()
                    .fg(if model.active { p.green } else { p.text })
                    .bg(p.panel)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        for part in wrap_line(&format!(" 模型键：{} · {}", model.key, model.detail), width) {
            lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
        }
        let permission_summary = crate::permissions::summary(app.config.permissions_for_model(&model.key));
        lines.push(Line::from(Span::styled(
            format!(" 权限：{permission_summary}（F2 服务设置 → 模型可修改）"),
            Style::default().fg(p.muted).bg(p.panel),
        )));
        if model.backend == BackendKind::Dsh {
            let efforts = app
                .dsh_selected_model
                .as_ref()
                .and_then(|s| s.reasoning_effort.clone())
                .unwrap_or_else(|| "默认".to_string());
            lines.push(Line::from(Span::styled(
                format!(
                    " 在线 DSH 设置：连接 {} · 账号登录 {} · 当前思考档位 {}",
                    app.dsh_status.label(),
                    if app.deepseek_account_check.is_logged_in() {
                        "已登录"
                    } else {
                        "未登录/检测中"
                    },
                    efforts
                ),
                Style::default().fg(p.purple).bg(p.panel),
            )));
            for part in wrap_line(
                " 采样/输出上限由 DSH 服务端管理（实时读取）；旧面板可 R 刷新 / L 登录 / O 退出 / N 新建会话 / P 重连；模型与推理强度在 F2 服务设置管理。",
                width,
            ) {
                lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
            }
        } else {
            let params = app.model_params_for_key(&model.key);
            let independent = app.config.model_params.contains_key(&model.key);
            lines.push(Line::from(Span::styled(
                format!(
                    " 模型参数（{}；实时生效{}）",
                    if independent { "本模型独立覆盖" } else { "继承全局 [params] 默认值" },
                    if independent { "；按 D 恢复继承全局" } else { "" }
                ),
                Style::default().fg(p.accent).bg(p.panel).add_modifier(Modifier::BOLD),
            )));
            let rows: [(&str, String, &str); 8] = [
                ("温度 temperature", format!("{:.2}", params.temperature), "通用 · ←→ 0.10，PgUp/PgDn 0.50"),
                ("top_p", format!("{:.2}", params.top_p), "通用 · ←→ 0.05，PgUp/PgDn 0.20"),
                ("最大输出 tokens", params.max_tokens.to_string(), "通用 · ←→ 128，PgUp/PgDn 1024"),
                ("上下文预算", format!("{} tokens", params.context_budget), "通用 · 历史裁剪与 prompt 预算"),
                (
                    "top_k",
                    if params.top_k == 0 { "关闭（0）".into() } else { params.top_k.to_string() },
                    "仅本地 Strata · 0–64",
                ),
                ("思考强度", params.effort_label().to_string(), "仅本地 Strata · ←→ 循环"),
                (
                    "思考预算",
                    if params.reasoning_budget == 0 {
                        "不限制（0）".to_string()
                    } else {
                        format!("{} tokens", params.reasoning_budget)
                    },
                    "仅本地 Strata · 0–65536",
                ),
                (
                    "自动参数标记",
                    if params.auto { "开启".into() } else { "关闭（手动）".into() },
                    "Enter / Space 切换",
                ),
            ];
            for (idx, (label, value, hint)) in rows.iter().enumerate() {
                let selected = !app.console_focus_list && idx == app.console_setting_selected;
                let bg = if selected { p.panel_alt } else { p.panel };
                let label_w = 20usize;
                let value_w = 20usize;
                let label_shown = display_fit(label, label_w);
                let value_shown = display_fit(value, value_w);
                let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
                let pad2 = value_w.saturating_sub(UnicodeWidthStr::width(value_shown.as_str()));
                let mut spans = vec![
                    Span::styled(
                        if selected { "▸ " } else { "  " },
                        Style::default()
                            .fg(if selected { p.accent } else { p.border })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{label_shown}{}", " ".repeat(pad1)),
                        Style::default()
                            .fg(if selected { p.accent } else { p.accent2 })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{value_shown}{}", " ".repeat(pad2)),
                        Style::default()
                            .fg(if selected { p.text } else { p.green })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  ", Style::default().bg(bg)),
                ];
                let used: usize = spans.iter().map(span_width).sum();
                spans.push(Span::styled(
                    display_fit(hint, width.saturating_sub(used)),
                    Style::default().fg(p.muted).bg(bg),
                ));
                fill_row_bg(&mut spans, width, bg);
                lines.push(Line::from(spans));
            }
            let action_hint = match &model.backend {
                BackendKind::Strata => " 后端操作：S 启动 · X 停止 · T 重启 · V 校验 · P 探测 · R 刷新全部",
                BackendKind::Provider(_) => {
                    " 后端操作：R 刷新/探测 · P 探测并刷新余额 · A 更新 DeepSeek API Key"
                }
                BackendKind::Dsh => " 后端操作：R 刷新 · L 登录 · O 退出 · N 新会话 · P 重连/刷新余额",
            };
            lines.push(Line::from(Span::styled(action_hint, Style::default().fg(p.muted).bg(p.panel))));
        }
        lines.push(Line::from(""));
        let disk_head = if app.local_disk_models_scanning {
            format!("▸ 硬盘本地模型实时监测（扫描中… · 候选 {} 个）", app.local_model_candidates.len())
        } else if let Some(err) = &app.local_disk_models_error {
            format!("▸ 硬盘本地模型实时监测（扫描失败：{err}）")
        } else {
            format!(
                "▸ 硬盘本地模型实时监测 · {} 个有效可用（每 5s 自动扫描 · 共 {} 个候选）",
                app.local_disk_models.len(),
                app.local_model_candidates.len()
            )
        };
        lines.push(Line::from(Span::styled(
            disk_head,
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        )));
        if !app.local_disk_models.is_empty() {
            let names: Vec<String> = app
                .local_disk_models
                .iter()
                .map(|d| format!("{} [{} · {} · {}]", d.name, d.format, format_bytes(d.size_bytes), d.source))
                .collect();
            let joined = names.join(" · ");
            for part in wrap_line(&format!("   {joined}"), width).into_iter().take(3) {
                lines.push(Line::from(Span::styled(part, Style::default().fg(p.muted).bg(p.panel))));
            }
            if app.local_disk_models.len() > 3 {
                lines.push(Line::from(Span::styled(
                    "   （完整硬盘模型列表与更换：按 M 打开本地模型选择器）",
                    Style::default().fg(p.muted).bg(p.panel),
                )));
            }
        }
        lines.push(Line::from(Span::styled(
            " 支持所有本地/在线模型：未激活模型也可预先保存独立参数，切换/激活后立即生效；修改自动写入 config.toml。本地模型按 M 可从硬盘/本地服务模型更换。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    let wrapped = wrap_fit_lines(lines, width);
    render_window(frame, content_rect, wrapped, p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = footer_keys(
        &[
            ("Tab", "切换列表/设置"),
            ("↑↓", "选择"),
            ("←→", "调整"),
            ("M", "更换模型"),
            ("D", "恢复全局"),
            ("A", "API Key"),
            ("W", "账号登录"),
            ("L", "DSH登录"),
            ("R", "刷新"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

// ───────────────────────────── F2 服务设置（统一面板） ─────────────────────────────

pub(super) fn draw_services(frame: &mut Frame, app: &mut App, p: &Palette) {
    let title = match app.services_level {
        ServicesLevel::List => "服务设置 · F2（本地 / 在线服务，Tab 切换）",
        ServicesLevel::Service => "服务设置 · F2 · 服务设置与模型列表",
        ServicesLevel::Model => "服务设置 · F2 · 模型设置与详细信息",
    };
    let modal = draw_modal(frame, p, 122, 56, title, p.accent2);
    let inner = modal.inner;
    if inner.height < 12 || inner.width < 48 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    match app.services_level {
        ServicesLevel::List => draw_services_list(frame, app, p, inner, width, content_h, footer_rect),
        ServicesLevel::Service => draw_services_service(frame, app, p, inner, width, content_h, footer_rect),
        ServicesLevel::Model => draw_services_model(frame, app, p, inner, width, content_h, footer_rect),
    }
}

fn services_fill_row(mut spans: Vec<Span<'static>>, width: usize, bg: Color) -> Line<'static> {
    let used: usize = spans.iter().map(span_width).sum();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default().bg(bg)));
    }
    Line::from(spans)
}

fn draw_services_list(
    frame: &mut Frame,
    app: &mut App,
    p: &Palette,
    inner: Rect,
    width: usize,
    content_h: usize,
    footer_rect: Rect,
) {
    app.refresh_local_services();
    let en = app.is_english();
    let tab_local = app.services_tab == ServicesTab::Local;
    let local_len = app.services_local_list_len().max(1);
    let online_len = app.services_online_list_len().max(1);
    let list_len = if tab_local { local_len } else { online_len };
    app.services_selected = app.services_selected.min(list_len - 1);

    let mut header_lines: Vec<Line<'static>> = Vec::new();
    header_lines.push(Line::from(vec![
        Span::styled(
            if tab_local { "▸ 本地服务 " } else { "  本地服务 " },
            Style::default()
                .fg(if tab_local { p.accent } else { p.muted })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("({})", app.local_services.len() + 1), Style::default().fg(p.muted).bg(p.panel)),
        Span::styled("    ", Style::default().bg(p.panel)),
        Span::styled(
            if !tab_local { "▸ 在线服务 " } else { "  在线服务 " },
            Style::default()
                .fg(if !tab_local { p.purple } else { p.muted })
                .bg(p.panel)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "({})  · Tab 切换本地/在线服务 · 绿色高亮=已配置且运行成功/可用",
                app.online_service_entries().len()
            ),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    header_lines.push(Line::from(Span::styled(
        if tab_local {
            " 列出系统已配置/检测到的全部本地服务（Strata、已配置/自动发现/系统预置本地提供方、本机硬盘模型）；Enter 打开服务设置；S/X/T 启停/重启；E 配置；R 刷新"
        } else {
            " 列出全部测试有效且可用的在线服务（在线 DSH、已配置/发现在线提供方）与快速新增入口；Enter 打开连接设置；R 刷新探测"
        },
        Style::default().fg(p.muted).bg(p.panel),
    )));
    header_lines.push(Line::from(Span::styled("─".repeat(width), Style::default().fg(p.border).bg(p.panel))));
    header_lines.truncate(3);
    let info_h = 4usize;
    let visible = content_h.saturating_sub(header_lines.len() + info_h + 2).max(3);

    // 构造列表行
    let mut rows: Vec<(Line<'static>, Vec<String>)> = Vec::new();
    if tab_local {
        let services = app.local_services.clone();
        for (idx, svc) in services.iter().enumerate() {
            let selected = idx == app.services_selected;
            let bg = if selected { p.panel_alt } else { p.panel };
            let highlight = svc.running && svc.available;
            let status = if highlight {
                if svc.configured || svc.is_strata || svc.source_label == "自动发现" {
                    "● 已配置 · 运行中"
                } else {
                    "● 运行中"
                }
            } else if svc.configured {
                "○ 已配置 · 未运行"
            } else {
                "○ 未配置/未运行"
            };
            let text = format!(
                "{} [{}] {} · {} · {} 个模型{}",
                status,
                svc.source_label,
                svc.name,
                if svc.base_url.trim().is_empty() { "(地址自动探测)" } else { svc.base_url.trim() },
                svc.models.len(),
                if svc.current_model.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · 当前 {}", svc.current_model)
                }
            );
            let color = if highlight {
                p.green
            } else if selected {
                p.text
            } else {
                p.muted
            };
            let spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate_display(&text, width.saturating_sub(2)),
                    Style::default().fg(color).bg(bg).add_modifier(if highlight || selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
                ),
            ];
            let mut info = Vec::new();
            if let Some(t) = app.services_local_target(idx) {
                info = app.service_info_lines(&t);
            }
            rows.push((services_fill_row(spans, width, bg), info));
        }
        // 硬盘本地模型合成条目
        let idx = services.len();
        let selected = idx == app.services_selected;
        let bg = if selected { p.panel_alt } else { p.panel };
        let scan = if app.local_disk_models_scanning {
            "扫描中…".to_string()
        } else {
            format!("{} 个有效可用", app.local_disk_models.len())
        };
        let text = format!(
            "{} 本机硬盘本地模型实时监测 · {} · 每 5s 自动扫描 · 支持 .gguf/.safetensors 等",
            if app.local_disk_models.is_empty() { "○" } else { "●" },
            scan
        );
        let spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default()
                    .fg(if selected { p.accent } else { p.border })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                truncate_display(&text, width.saturating_sub(2)),
                Style::default()
                    .fg(if selected { p.text } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        let info = app.service_info_lines(&ServiceTarget::LocalDisk);
        rows.push((services_fill_row(spans, width, bg), info));
    } else {
        let entries = app.online_service_entries();
        for (idx, entry) in entries.iter().enumerate() {
            let selected = idx == app.services_selected;
            let bg = if selected { p.panel_alt } else { p.panel };
            let highlight = entry.configured && entry.running;
            let status = if highlight {
                "● 已配置 · 运行中"
            } else if entry.running {
                "● 运行中"
            } else if entry.configured {
                "○ 已配置 · 未运行/不可用"
            } else {
                "○ 未配置"
            };
            let text = format!(
                "{} [{}] {} · {} · {} · {} 个模型{}",
                status,
                entry.kind_label,
                entry.name,
                entry.base_url,
                entry.status,
                entry.models_count,
                if entry.current_model.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · 当前 {}", entry.current_model)
                }
            );
            let color = if highlight {
                p.green
            } else if selected {
                p.text
            } else {
                p.muted
            };
            let spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate_display(&text, width.saturating_sub(2)),
                    Style::default().fg(color).bg(bg).add_modifier(if highlight || selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
                ),
            ];
            let info = if idx == 0 {
                app.service_info_lines(&ServiceTarget::Dsh)
            } else {
                app.service_info_lines(&ServiceTarget::OnlineProvider(entry.id.clone()))
            };
            rows.push((services_fill_row(spans, width, bg), info));
        }
        let quick = [
            "＋ DeepSeek API Key 快速连接（验证后自动创建/更新在线服务并加密保存）",
            "＋ DeepSeek 账号网页登录（自动获取 Web 登录权限并检测账号模型）",
        ];
        for (qidx, text) in quick.iter().enumerate() {
            let idx = entries.len() + qidx;
            let selected = idx == app.services_selected;
            let bg = if selected { p.panel_alt } else { p.panel };
            let spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate_display(text, width.saturating_sub(2)),
                    Style::default().fg(p.accent2).bg(bg).add_modifier(Modifier::BOLD),
                ),
            ];
            let info = vec![if qidx == 0 {
                "快速连接 DeepSeek API：输入 API Key 后自动验证 https://api.deepseek.com/v1 并加密保存；成功后回到在线服务列表。"
                        .to_string()
            } else {
                "网页登录 DeepSeek 账号：启动本机 dsh web 并打开浏览器授权页，自动检测账号凭据、资料与可路由模型；成功后返回服务模型列表。"
                        .to_string()
            }];
            rows.push((services_fill_row(spans, width, bg), info));
        }
    }

    let selected_idx = app.services_selected.min(rows.len().saturating_sub(1));
    let mut start = app.services_scroll.min(rows.len().saturating_sub(1));
    if selected_idx < start {
        start = selected_idx;
    } else if selected_idx >= start + visible {
        start = selected_idx + 1 - visible;
    }
    app.services_scroll = start;

    let header_h = header_lines.len();
    for (i, line) in header_lines.into_iter().enumerate() {
        frame.render_widget(Paragraph::new(line), Rect::new(inner.x, inner.y + i as u16, inner.width, 1));
    }
    let list_rect = Rect::new(inner.x, inner.y + header_h as u16, inner.width, visible as u16);
    let list_lines: Vec<Line<'static>> =
        rows.iter().skip(start).take(visible).map(|(line, _)| line.clone()).collect();
    frame.render_widget(Paragraph::new(list_lines), list_rect);

    let info_top = inner.y + (header_h + visible + 1) as u16;
    if info_top + 1 < inner.y + content_h as u16 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(width),
                Style::default().fg(p.border).bg(p.panel),
            ))),
            Rect::new(inner.x, info_top, inner.width, 1),
        );
        let selected_info = rows.get(selected_idx).map(|(_, info)| info.clone()).unwrap_or_default();
        let joined = selected_info.join(" · ");
        let wrapped = wrap_line(&format!(" {joined}"), width);
        let mut info_lines: Vec<Line<'static>> = wrapped
            .into_iter()
            .take(info_h)
            .map(|l| Line::from(Span::styled(l, Style::default().fg(p.muted).bg(p.panel))))
            .collect();
        while info_lines.len() < info_h {
            info_lines.push(Line::from(""));
        }
        let info_rect = Rect::new(
            inner.x,
            info_top + 1,
            inner.width,
            info_h.min(((inner.y + content_h as u16).saturating_sub(info_top + 1)) as usize) as u16,
        );
        frame.render_widget(Paragraph::new(info_lines), info_rect);
    }
    let footer = footer_keys(
        &[
            ("Tab", if en { "Local/Online" } else { "本地/在线" }),
            ("↑↓", if en { "Select" } else { "选择" }),
            ("Enter", if en { "Open settings" } else { "打开服务设置" }),
            ("S/X/T", "启/停/重启"),
            ("E", "配置"),
            ("R", "刷新"),
            ("Esc", "关闭"),
        ],
        p,
    );
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

fn draw_services_service(
    frame: &mut Frame,
    app: &mut App,
    p: &Palette,
    inner: Rect,
    width: usize,
    content_h: usize,
    footer_rect: Rect,
) {
    app.refresh_services_state();
    let Some(target) = app.services_service.clone() else {
        frame.render_widget(Paragraph::new("未选择服务"), Rect::new(inner.x, inner.y, inner.width, 1));
        return;
    };
    let rows = app.service_panel_rows(&target);
    let selectable: Vec<usize> =
        rows.iter().enumerate().filter_map(|(i, r)| r.action.selectable().then_some(i)).collect();
    if selectable.is_empty() {
        app.services_service_selected = 0;
    } else if !selectable.contains(&app.services_service_selected) {
        app.services_service_selected = selectable
            .iter()
            .copied()
            .find(|i| *i >= app.services_service_selected)
            .or_else(|| selectable.last().copied())
            .unwrap_or(0);
    }
    let service_name = match &target {
        ServiceTarget::Local(id) => app
            .local_services
            .iter()
            .find(|s| &s.id == id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| id.clone()),
        ServiceTarget::LocalDisk => "本机硬盘本地模型监测".to_string(),
        ServiceTarget::Dsh => "在线 DSH（DeepSeek Harness Web）".to_string(),
        ServiceTarget::OnlineProvider(id) => app
            .online_service_entries()
            .into_iter()
            .find(|e| e.id == *id)
            .map(|e| e.name)
            .unwrap_or_else(|| id.clone()),
    };
    let kind = match &target {
        ServiceTarget::Local(_) => "本地服务",
        ServiceTarget::LocalDisk => "本机硬盘模型",
        ServiceTarget::Dsh => "在线服务 · DSH",
        ServiceTarget::OnlineProvider(_) => "在线服务 · 提供方",
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(
            format!(" {kind} · {service_name} "),
            Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("（共 {} 项设置/模型 · Esc 返回服务列表 · 已配置且运行成功=绿色高亮）", selectable.len()),
            Style::default().fg(p.muted).bg(p.panel),
        ),
    ]));
    let info_h = 9usize.min(content_h.saturating_sub(6));
    let list_h = content_h.saturating_sub(1 + info_h + 2).max(3);
    let mut start = app.services_service_scroll.min(rows.len().saturating_sub(1));
    if app.services_service_selected < start {
        start = app.services_service_selected;
    } else if app.services_service_selected >= start + list_h {
        start = app.services_service_selected + 1 - list_h;
    }
    app.services_service_scroll = start;
    let label_w = 27usize;
    let value_w = 27usize;
    let mut row_lines: Vec<Line<'static>> = Vec::new();
    for (idx, row) in rows.iter().enumerate().skip(start).take(list_h) {
        match &row.action {
            ServiceRowAction::Header => {
                row_lines.push(Line::from(Span::styled(
                    format!("▸ {}", row.label),
                    Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                )));
            }
            ServiceRowAction::Hint => {
                let text = if row.value.trim().is_empty() {
                    row.label.clone()
                } else {
                    format!("{} · {}", row.label, row.value)
                };
                row_lines.push(Line::from(Span::styled(
                    format!("  {}", truncate_display(&text, width.saturating_sub(2))),
                    Style::default().fg(p.muted).bg(p.panel),
                )));
            }
            _ => {
                let selected = idx == app.services_service_selected;
                let bg = if selected { p.panel_alt } else { p.panel };
                let active_model = matches!(
                    &row.action,
                    ServiceRowAction::OpenModel(m) if m.active
                );
                let label_shown = display_fit(&row.label, label_w);
                let value_shown = display_fit(&row.value, value_w);
                let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
                let pad2 = value_w.saturating_sub(UnicodeWidthStr::width(value_shown.as_str()));
                let mut spans = vec![
                    Span::styled(
                        if selected { "▸ " } else { "  " },
                        Style::default()
                            .fg(if selected { p.accent } else { p.border })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{label_shown}{}", " ".repeat(pad1)),
                        Style::default()
                            .fg(if selected { p.accent } else { p.accent2 })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{value_shown}{}", " ".repeat(pad2)),
                        Style::default()
                            .fg(if active_model {
                                p.green
                            } else if selected {
                                p.text
                            } else {
                                p.green
                            })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  ", Style::default().bg(bg)),
                ];
                let used: usize = spans.iter().map(span_width).sum();
                spans.push(Span::styled(
                    display_fit(&row.hint, width.saturating_sub(used)),
                    Style::default().fg(p.muted).bg(bg),
                ));
                row_lines.push(services_fill_row(spans, width, bg));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines.remove(0)), Rect::new(inner.x, inner.y, inner.width, 1));
    let list_rect = Rect::new(inner.x, inner.y + 1, inner.width, list_h as u16);
    frame.render_widget(Paragraph::new(row_lines), list_rect);
    let sep_y = inner.y + 1 + list_h as u16;
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(p.border).bg(p.panel),
        ))),
        Rect::new(inner.x, sep_y, inner.width, 1),
    );
    // 服务详细信息（在服务下方固定显示）
    let info_lines = app.service_info_lines(&target);
    let mut info_vec: Vec<Line<'static>> = Vec::new();
    for raw in &info_lines {
        for l in wrap_line(&format!(" {raw}"), width) {
            info_vec.push(Line::from(Span::styled(l, Style::default().fg(p.muted).bg(p.panel))));
        }
    }
    info_vec.truncate(info_h);
    while info_vec.len() < info_h {
        info_vec.push(Line::from(""));
    }
    let info_rect = Rect::new(
        inner.x,
        sep_y + 1,
        inner.width,
        info_h.min(((inner.y + content_h as u16).saturating_sub(sep_y + 1)) as usize) as u16,
    );
    frame.render_widget(Paragraph::new(info_vec), info_rect);
    let footer = match &target {
        ServiceTarget::Local(_) => footer_keys(
            &[
                ("↑↓", "选择"),
                ("Enter", "执行/配置"),
                ("S/X/T/V", "启停/重启/检测"),
                ("M", "查找下载"),
                ("R", "刷新"),
                ("Esc", "返回"),
            ],
            p,
        ),
        ServiceTarget::Dsh => footer_keys(
            &[
                ("↑↓", "选择"),
                ("Enter", "执行"),
                ("W", "网页登录"),
                ("L", "连接设置"),
                ("O", "退出"),
                ("N", "新会话"),
                ("R", "刷新"),
                ("Esc", "返回"),
            ],
            p,
        ),
        ServiceTarget::OnlineProvider(_) => {
            footer_keys(&[("↑↓", "选择"), ("Enter", "执行/编辑"), ("R", "测试/刷新"), ("Esc", "返回")], p)
        }
        ServiceTarget::LocalDisk => footer_keys(&[("Enter", "重新扫描"), ("R", "刷新"), ("Esc", "返回")], p),
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}

fn draw_services_model(
    frame: &mut Frame,
    app: &mut App,
    p: &Palette,
    inner: Rect,
    width: usize,
    content_h: usize,
    footer_rect: Rect,
) {
    app.refresh_services_state();
    let Some(model) = app.services_model.clone() else {
        frame.render_widget(Paragraph::new("未选择模型"), Rect::new(inner.x, inner.y, inner.width, 1));
        return;
    };
    let rows = app.model_panel_rows(&model);
    let selectable: Vec<usize> =
        rows.iter().enumerate().filter_map(|(i, r)| r.action.selectable().then_some(i)).collect();
    if selectable.is_empty() {
        app.services_model_selected = 0;
    } else if !selectable.contains(&app.services_model_selected) {
        app.services_model_selected = selectable
            .iter()
            .copied()
            .find(|i| *i >= app.services_model_selected)
            .or_else(|| selectable.last().copied())
            .unwrap_or(0);
    }
    let service_name = match &model.backend {
        BackendKind::Strata => "本地 Strata".to_string(),
        BackendKind::Provider(id) => {
            app.find_provider(id).map(|p| p.name().to_string()).unwrap_or_else(|| id.clone())
        }
        BackendKind::Dsh => "在线 DSH".to_string(),
    };
    let info_h = 13usize.min(content_h.saturating_sub(8));
    let list_h = content_h.saturating_sub(1 + info_h + 2).max(4);
    let mut start = app.services_model_scroll.min(rows.len().saturating_sub(1));
    if app.services_model_selected < start {
        start = app.services_model_selected;
    } else if app.services_model_selected >= start + list_h {
        start = app.services_model_selected + 1 - list_h;
    }
    app.services_model_scroll = start;
    let label_w = 27usize;
    let value_w = 28usize;
    let mut row_lines: Vec<Line<'static>> = Vec::new();
    for (idx, row) in rows.iter().enumerate().skip(start).take(list_h) {
        match &row.action {
            ModelRowAction::Header => {
                row_lines.push(Line::from(Span::styled(
                    format!("▸ {}", row.label),
                    Style::default().fg(p.accent2).bg(p.panel).add_modifier(Modifier::BOLD),
                )));
            }
            ModelRowAction::Hint => {
                row_lines.push(Line::from(Span::styled(
                    format!("  {}", truncate_display(&row.label, width.saturating_sub(2))),
                    Style::default().fg(p.muted).bg(p.panel),
                )));
            }
            _ => {
                let selected = idx == app.services_model_selected;
                let bg = if selected { p.panel_alt } else { p.panel };
                let label_shown = display_fit(&row.label, label_w);
                let value_shown = display_fit(&row.value, value_w);
                let pad1 = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
                let pad2 = value_w.saturating_sub(UnicodeWidthStr::width(value_shown.as_str()));
                let mut spans = vec![
                    Span::styled(
                        if selected { "▸ " } else { "  " },
                        Style::default()
                            .fg(if selected { p.accent } else { p.border })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{label_shown}{}", " ".repeat(pad1)),
                        Style::default()
                            .fg(if selected { p.accent } else { p.accent2 })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{value_shown}{}", " ".repeat(pad2)),
                        Style::default()
                            .fg(if selected { p.text } else { p.green })
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  ", Style::default().bg(bg)),
                ];
                let used: usize = spans.iter().map(span_width).sum();
                spans.push(Span::styled(
                    display_fit(&row.hint, width.saturating_sub(used)),
                    Style::default().fg(p.muted).bg(bg),
                ));
                row_lines.push(services_fill_row(spans, width, bg));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!(
                    " {} · 模型 {}（{}）",
                    service_name,
                    model.name,
                    if model.local { "本地模型" } else { "在线模型" }
                ),
                Style::default()
                    .fg(if model.active { p.green } else { p.accent2 })
                    .bg(p.panel)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  {} · Esc 返回服务 · 模型键 {}",
                    if model.active { "● 当前激活" } else { "○ 未激活" },
                    model.key
                ),
                Style::default().fg(p.muted).bg(p.panel),
            ),
        ])),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let list_rect = Rect::new(inner.x, inner.y + 1, inner.width, list_h as u16);
    frame.render_widget(Paragraph::new(row_lines), list_rect);
    let sep_y = inner.y + 1 + list_h as u16;
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(p.border).bg(p.panel),
        ))),
        Rect::new(inner.x, sep_y, inner.width, 1),
    );
    // 模型详细信息（运行中实时显示 token/权限/工作区/路径等）
    let info_lines = app.model_info_lines(&model);
    let mut info_vec: Vec<Line<'static>> = Vec::new();
    for raw in &info_lines {
        for l in wrap_line(&format!(" {raw}"), width) {
            info_vec.push(Line::from(Span::styled(l, Style::default().fg(p.text).bg(p.panel))));
        }
    }
    info_vec.truncate(info_h);
    while info_vec.len() < info_h {
        info_vec.push(Line::from(""));
    }
    let info_rect = Rect::new(
        inner.x,
        sep_y + 1,
        inner.width,
        info_h.min(((inner.y + content_h as u16).saturating_sub(sep_y + 1)) as usize) as u16,
    );
    frame.render_widget(Paragraph::new(info_vec), info_rect);
    frame.render_widget(
        Paragraph::new(footer_keys(
            &[
                ("↑↓", "选择"),
                ("←→", "调整"),
                ("Enter", "执行/编辑"),
                ("M", "更换模型"),
                ("H", "历史"),
                ("N", "联网"),
                ("R", "刷新"),
                ("D", "恢复继承"),
                ("Esc", "返回服务"),
            ],
            p,
        )),
        footer_rect,
    );
}

// ───────────────────────────── 在线服务连接配置编辑 ─────────────────────────────

pub(super) fn draw_online_provider_config(frame: &mut Frame, app: &mut App, p: &Palette) {
    let Some(form) = app.online_provider_editor.as_ref() else { return };
    let title = format!("在线服务连接配置 · {}（Enter 保存 · Esc 取消）", form.title);
    let modal = draw_modal(frame, p, 108, 30, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 6 || inner.width < 32 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(Span::styled(
        " 配置实时保存到默认配置目录 config.toml（API Key 使用 AES-256-GCM 加密保存）；保存后自动测试连接并刷新模型列表。",
        Style::default().fg(p.muted).bg(p.panel),
    )));
    lines.push(Line::from(""));
    let label_w = 18usize;
    for (idx, field) in form.fields.iter().enumerate() {
        let selected = idx == form.focus;
        let bg = if selected { p.panel_alt } else { p.panel };
        let label_shown = display_fit(field.label, label_w);
        let pad = label_w.saturating_sub(UnicodeWidthStr::width(label_shown.as_str()));
        let byte = byte_index(&field.editor.text, field.editor.cursor);
        let mut text = String::with_capacity(field.editor.text.len() + 4);
        text.push_str(&field.editor.text[..byte]);
        text.push('▌');
        text.push_str(&field.editor.text[byte..]);
        let mut spans = vec![
            Span::styled(
                if selected { "▸ " } else { "  " },
                Style::default()
                    .fg(if selected { p.accent } else { p.border })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label_shown}{}", " ".repeat(pad)),
                Style::default()
                    .fg(if selected { p.accent } else { p.accent2 })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                display_fit(&text, width.saturating_sub(label_w + 3)),
                Style::default().fg(p.text).bg(bg),
            ),
        ];
        lines.push(services_fill_row(std::mem::take(&mut spans), width, bg));
        lines.push(Line::from(Span::styled(
            format!("    {}", field.hint),
            Style::default().fg(p.muted).bg(p.panel),
        )));
    }
    if let Some(err) = &form.error {
        lines.push(Line::from(""));
        for line in wrap_line(&format!("✖ {err}"), width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(p.red).bg(p.panel))));
        }
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    frame.render_widget(
        Paragraph::new(footer_keys(&[("Tab/↑↓", "切换字段"), ("Enter", "保存"), ("Esc", "取消")], p)),
        footer_rect,
    );
}

// ───────────────────────────── 本地服务在线模型查找与下载 ─────────────────────────────

pub(super) fn draw_service_model_search(frame: &mut Frame, app: &mut App, p: &Palette) {
    let Some(search) = app.service_search.as_ref() else { return };
    let title = format!("查找并下载模型 · {} · Enter 搜索/下载", search.service_name);
    let modal = draw_modal(frame, p, 114, 42, &title, p.accent2);
    let inner = modal.inner;
    if inner.height < 8 || inner.width < 36 {
        return;
    }
    let width = inner.width as usize;
    let content_h = inner.height.saturating_sub(1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let query_focus = !search.focus_results;
    let query_bg = if query_focus { p.panel_alt } else { p.panel };
    let byte = byte_index(&search.query.text, search.query.cursor);
    let mut query_text = String::new();
    query_text.push_str(&search.query.text[..byte]);
    query_text.push('▌');
    query_text.push_str(&search.query.text[byte..]);
    let mut qspans = vec![
        Span::styled(
            if query_focus { "▸ 搜索 " } else { "  搜索 " },
            Style::default()
                .fg(if query_focus { p.accent } else { p.muted })
                .bg(query_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            display_fit(&query_text, width.saturating_sub(10)),
            Style::default().fg(p.text).bg(query_bg),
        ),
    ];
    lines.push(services_fill_row(std::mem::take(&mut qspans), width, query_bg));
    let status_style = if search.error.is_some() { p.red } else { p.muted };
    for part in wrap_line(&format!(" {}", search.status), width) {
        lines.push(Line::from(Span::styled(part, Style::default().fg(status_style).bg(p.panel))));
    }
    if let Some(err) = &search.error {
        for part in wrap_line(&format!(" ✖ {err}"), width) {
            lines.push(Line::from(Span::styled(part, Style::default().fg(p.red).bg(p.panel))));
        }
    }
    lines.push(Line::from(Span::styled("─".repeat(width), Style::default().fg(p.border).bg(p.panel))));
    let list_h = content_h.saturating_sub(lines.len() + 1).max(3);
    let results = search.results.clone();
    if search.searching {
        lines.push(Line::from(Span::styled(
            " 正在搜索在线模型（HuggingFace GGUF 目录）…",
            Style::default().fg(p.accent2).bg(p.panel),
        )));
    } else if results.is_empty() {
        lines.push(Line::from(Span::styled(
            " 输入模型名称/关键词后按 Enter 搜索在线模型；Tab 切到结果列表后 ↑↓ 选择并 Enter 下载；",
            Style::default().fg(p.muted).bg(p.panel),
        )));
        lines.push(Line::from(Span::styled(
            " 也可按 Ctrl+D 直接下载当前输入名称（适合 Ollama 模型名，如 qwen2.5-coder:14b）。",
            Style::default().fg(p.muted).bg(p.panel),
        )));
    } else {
        let sel = search.selected.min(results.len() - 1);
        let mut start = search.scroll.min(results.len() - 1);
        if sel < start {
            start = sel;
        } else if sel >= start + list_h {
            start = sel + 1 - list_h;
        }
        for (idx, model) in results.iter().enumerate().skip(start).take(list_h) {
            let selected = search.focus_results && idx == sel;
            let bg = if selected { p.panel_alt } else { p.panel };
            let mut spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default()
                        .fg(if selected { p.accent } else { p.border })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:>2}. {}", idx + 1, display_fit(model, width.saturating_sub(8))),
                    Style::default()
                        .fg(if selected { p.text } else { p.accent2 })
                        .bg(bg)
                        .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
                ),
            ];
            lines.push(services_fill_row(std::mem::take(&mut spans), width, bg));
        }
    }
    let content_rect = Rect::new(inner.x, inner.y, inner.width, content_h as u16);
    render_window(frame, content_rect, wrap_fit_lines(lines, width), p);
    let footer_rect = Rect::new(inner.x, inner.y + content_h as u16, inner.width, 1);
    let footer = if query_focus {
        footer_keys(
            &[
                ("Enter", "搜索在线模型"),
                ("Ctrl+D", "直接下载输入名称"),
                ("Tab", "结果列表"),
                ("Esc", "返回服务"),
            ],
            p,
        )
    } else {
        footer_keys(
            &[
                ("↑↓", "选择模型"),
                ("Enter", "下载并安装"),
                ("R", "重新搜索"),
                ("Tab", "返回搜索框"),
                ("Esc", "返回服务"),
            ],
            p,
        )
    };
    frame.render_widget(Paragraph::new(footer), footer_rect);
}
