//! 终端初始化、Crossterm 事件循环与清理。

use std::io::{self, Stdout};
use std::time::Duration;

use anyhow::Result;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    supports_keyboard_enhancement,
};
use crossterm::{execute, queue};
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
    if let Err(e) = execute!(stdout, EnterAlternateScreen, EnableBracketedPaste, Hide) {
        let _ = disable_raw_mode();
        return Err(e.into());
    }
    let mut enhanced = false;
    if supports_keyboard_enhancement().unwrap_or(false)
        && queue!(stdout, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))
            .is_ok()
    {
        let _ = crossterm::execute!(stdout, crossterm::cursor::MoveTo(0, 0));
        enhanced = true;
    }
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            cleanup_terminal_partial(enhanced);
            return Err(e.into());
        }
    };

    let result = async {
        terminal.clear()?;
        event_loop(&mut terminal, &mut app, &mut rx).await
    }
    .await;

    app.shutdown();
    let _ = restore_terminal(&mut terminal, enhanced);
    result
}

fn cleanup_terminal_partial(enhanced: bool) {
    if enhanced {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
    let _ = disable_raw_mode();
}

fn restore_terminal(terminal: &mut TuiTerminal, enhanced: bool) -> Result<()> {
    if enhanced {
        let _ = execute!(terminal.backend_mut(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(terminal.backend_mut(), DisableBracketedPaste, LeaveAlternateScreen, Show);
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

    loop {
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
    Ok(())
}
