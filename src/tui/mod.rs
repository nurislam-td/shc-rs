//! Главный цикл TUI.

mod app;
#[cfg(windows)]
mod console;
mod screens;
mod widgets;

use std::time::{Duration, Instant};

use color_eyre::eyre::Result;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyEventKind},
    layout::{Constraint, Layout},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
};

use self::app::{Action, App, ConnectRequest, Screen};
use crate::{ssh, storage::Db};

const POLL: Duration = Duration::from_millis(250);

pub fn run(db: Db, ssh_warning: Option<String>) -> Result<()> {
    let mut app = App::new(db)?;
    if let Some(warning) = ssh_warning {
        app.warn(warning);
    }
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    while !app.should_quit {
        terminal.draw(|frame| view(app, frame))?;
        if event::poll(POLL)?
            // На Windows приходят и Release-события: берём только нажатия.
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.touch(Instant::now());
            if let Some(msg) = app.handle_key(key) {
                let action = app.update(msg);
                run_actions(terminal, app, action)?;
            }
        }
        app.tick(Instant::now());
    }
    Ok(())
}

fn run_actions(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    mut action: Option<Action>,
) -> Result<()> {
    while let Some(next) = action.take() {
        action = match next {
            Action::Defer(msg) => {
                terminal.draw(|frame| view(app, frame))?;
                app.update(msg)
            }
            Action::Connect(request) => {
                connect(terminal, app, *request)?;
                None
            }
        };
    }
    Ok(())
}

fn connect(terminal: &mut DefaultTerminal, app: &mut App, request: ConnectRequest) -> Result<()> {
    ratatui::restore();
    let m = &request.meta;
    println!("shc → {} ({}@{}:{})", m.name, m.username, m.host, m.port);
    #[cfg(windows)]
    let console_modes = console::Modes::save();
    let result = ssh::connect(&request.meta, request.secret.as_ref());
    #[cfg(windows)]
    console_modes.restore();
    // Секрет затирается здесь, до возврата в TUI.
    drop(request);
    // Новый `Terminal` перерисует экран целиком. `clear()` здесь не нужен: он ждёт от терминала
    // позицию курсора и возвращает ошибку, если ответа нет.
    *terminal = ratatui::init();
    app.after_connect(result, Instant::now());
    Ok(())
}

fn hints(app: &App) -> &'static [(&'static str, &'static str)] {
    match &app.screen {
        Screen::ProfileSelect(_) => &[
            ("↑↓", "выбор"),
            ("Enter", "открыть"),
            ("n", "новый профиль"),
            ("q", "выход"),
        ],
        Screen::CreateProfile(_) => &[("Tab", "поле"), ("Enter", "создать"), ("Esc", "назад")],
        Screen::Unlock(_) => &[("Enter", "открыть"), ("Esc", "к профилям")],
        Screen::ConnectionList if app.list.searching => {
            &[("Enter", "применить"), ("Esc", "сбросить"), ("↑↓", "выбор")]
        }
        Screen::ConnectionList => &[
            ("Enter", "подключиться"),
            ("/", "поиск"),
            ("a", "добавить"),
            ("e", "изменить"),
            ("d", "удалить"),
            ("L", "заблокировать"),
            ("q", "выход"),
        ],
        Screen::ConnectionForm(_) => &[
            ("Tab", "поле"),
            ("←→", "тип входа"),
            ("Enter", "сохранить"),
            ("Esc", "отмена"),
        ],
        Screen::ConfirmDelete(_) => &[("y", "удалить"), ("n", "отмена")],
    }
}

fn view(app: &App, frame: &mut Frame) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(2),
    ])
    .areas(frame.area());

    let mut title = vec![Span::styled(
        " shc ",
        Style::new().fg(Color::Black).bg(Color::Cyan).bold(),
    )];
    if let Some(session) = &app.session {
        title.push(Span::raw("  профиль: "));
        title.push(session.profile_name().to_owned().bold());
    }
    frame.render_widget(Paragraph::new(Line::from(title)), header);

    match &app.screen {
        Screen::ProfileSelect(s) => s.view(frame, body),
        Screen::CreateProfile(s) => s.view(frame, body, app.busy),
        Screen::Unlock(s) => s.view(frame, body, app.busy),
        Screen::ConnectionList => app.list.view(frame, body, &app.connections),
        Screen::ConnectionForm(s) => s.view(frame, body),
        Screen::ConfirmDelete(s) => {
            app.list.view(frame, body, &app.connections);
            s.view(frame, body);
        }
    }

    widgets::status_bar::render(frame, footer, app.status.as_ref(), hints(app));
}
