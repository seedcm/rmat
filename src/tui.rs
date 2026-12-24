//! 终端初始化、Crossterm 事件循环与清理。

use std::io::{self, Stdout};
use std::time::Duration;

use anyhow::Result;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, EventStream,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use futures_util::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::MissedTickBehavior;

use crate::app::{App, AppEvent};
use crate::config::{Config, Paths};
use crate::ui;

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

pub async fn run(paths: Paths, config: Config) -> Result<()> {
    paths.ensure()?;
    let (tx, mut rx) = unbounded_channel::<AppEvent>();
    let mut app = App::new(paths, config, tx);
    app.startup();

    let mut stdout = io::stdout();
    enable_raw_mode()?;
    // 注意：不启用 Kitty 键盘增强协议（CSI u）。部分终端（如 foot + 中文输入法）在键盘增强
    // 模式下会把 IME 提交文本编码为扩展序列/仅释放事件，导致中文无法输入；保持 legacy UTF-8
    // 输入通道可确保中文输入法提交的字符正常到达。鼠标捕获与 bracketed paste 一并开启。
    if let Err(e) = execute!(stdout, EnterAlternateScreen, EnableBracketedPaste, EnableMouseCapture, Hide) {
        let _ = disable_raw_mode();
        return Err(e.into());
    }
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            cleanup_terminal_partial();
            return Err(e.into());
        }
    };

    let result = async {
        terminal.clear()?;
        event_loop(&mut terminal, &mut app, &mut rx).await
    }
    .await;

    app.shutdown();
    let _ = restore_terminal(&mut terminal);
    result
}

fn cleanup_terminal_partial() {
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen, Show);
    let _ = disable_raw_mode();
}

fn restore_terminal(terminal: &mut TuiTerminal) -> Result<()> {
    let _ = execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );
    disable_raw_mode()?;
    terminal.show_cursor()?;
    Ok(())
}

async fn event_loop(
    terminal: &mut TuiTerminal,
    app: &mut App,
    rx: &mut UnboundedReceiver<AppEvent>,
) -> Result<()> {
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(120));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut key_release_mode = false;

    loop {
        // 仅在语音录音期间临时启用按键释放事件（Kitty REPORT_EVENT_TYPES），用于“松开 Alt 结束采集”；
        // 其余时间保持 legacy UTF-8 输入通道，兼容中文输入法。
        let want_release_mode = app.voice.recording;
        if want_release_mode != key_release_mode {
            let mut out = io::stdout();
            if want_release_mode {
                let _ =
                    execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::REPORT_EVENT_TYPES));
            } else {
                let _ = execute!(out, PopKeyboardEnhancementFlags);
            }
            key_release_mode = want_release_mode;
        }
        if app.needs_clear {
            terminal.clear()?;
            app.needs_clear = false;
        }
        terminal.draw(|frame| ui::draw(frame, app))?;
        if app.should_quit {
            break;
        }

        tokio::select! {
            maybe_event = events.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) => app.handle_key(key),
                    Some(Ok(Event::Paste(text))) => app.handle_paste(&text),
                    Some(Ok(Event::Mouse(mouse))) => app.handle_mouse(mouse),
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => break,
                }
                while let Ok(ev) = rx.try_recv() {
                    app.handle_event(ev);
                }
            }
            maybe_app = rx.recv() => {
                match maybe_app {
                    Some(ev) => app.handle_event(ev),
                    None => break,
                }
                while let Ok(ev) = rx.try_recv() {
                    app.handle_event(ev);
                }
            }
            _ = tick.tick() => {
                app.on_tick();
                while let Ok(ev) = rx.try_recv() {
                    app.handle_event(ev);
                }
            }
        }
    }
    if key_release_mode {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    Ok(())
}
