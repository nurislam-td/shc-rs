//! Главный цикл TUI.

mod app;
#[cfg(windows)]
mod console;
mod layout;
mod screens;
mod vim;
mod widgets;

use std::{
    io::stdout,
    time::{Duration, Instant},
};

use color_eyre::eyre::Result;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::{
        cursor::SetCursorStyle,
        event::{self, Event, KeyEventKind},
        execute,
    },
    layout::{Constraint, Layout},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
};

use self::{
    app::{Action, App, ConnectRequest, Screen},
    vim::Mode,
    widgets::password_input::render_input,
};
use crate::{ssh, storage::Db};

const POLL: Duration = Duration::from_millis(250);

pub fn run(db: Db, ssh_warning: Option<String>) -> Result<()> {
    // Ctrl+C во время подключения получают и ssh, и shc: ssh должен завершиться, а shc — вернуться
    // к списку. В самом TUI Ctrl+C приходит как обычная клавиша. `SIG_IGN` не подходит: его
    // унаследовал бы ssh.
    ctrlc::set_handler(|| {})?;
    let mut app = App::new(db)?;
    if let Some(warning) = ssh_warning {
        app.warn(warning);
    }
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app);
    restore_terminal();
    result
}

/// Возвращает терминал и форму курсора, заданную пользователем.
fn restore_terminal() {
    let _ = execute!(stdout(), SetCursorStyle::DefaultUserShape);
    ratatui::restore();
}

/// Тонкая каретка при вводе текста, блок в режиме NORMAL.
fn cursor_style(app: &App) -> SetCursorStyle {
    match &app.screen {
        Screen::ConnectionForm(s) if s.mode != Mode::Insert && app.command.is_none() => {
            SetCursorStyle::SteadyBlock
        }
        _ => SetCursorStyle::SteadyBar,
    }
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    while !app.should_quit {
        execute!(stdout(), cursor_style(app))?;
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
    restore_terminal();
    let m = &request.meta;
    println!("shc → {} ({}@{}:{})", m.name, m.username, m.host, m.port);
    println!("Ctrl+C — отменить подключение");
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
    if app.command.is_some() {
        return &[("Enter", "выполнить"), ("Esc", "отмена")];
    }
    match &app.screen {
        Screen::ProfileSelect(_) => &[
            ("j/k", "выбор"),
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
            ("Enter/c", "подключиться"),
            ("/", "поиск"),
            ("a", "добавить"),
            ("i", "изменить"),
            ("dd", "удалить"),
            ("L", "заблокировать"),
            ("q", "выход"),
        ],
        Screen::ConnectionForm(s) if s.confirm_exit => {
            &[("w", "сохранить"), ("q", "не сохранять"), ("Esc", "отмена")]
        }
        Screen::ConnectionForm(s) if s.mode == Mode::Insert => &[
            ("Tab", "поле"),
            ("←→", "тип входа"),
            ("Ctrl+S", "сохранить"),
            ("Esc", "NORMAL"),
        ],
        Screen::ConnectionForm(s) if matches!(s.mode, Mode::Visual { .. }) => &[
            ("h/l/w/b/e", "выделение"),
            ("iw", "слово"),
            ("c", "заменить"),
            ("d", "удалить"),
            ("Esc", "NORMAL"),
        ],
        Screen::ConnectionForm(_) => &[
            ("j/k", "поле"),
            ("h/l", "курсор, тип входа"),
            ("i", "ввод"),
            ("w", "сохранить"),
            ("q/Esc", "выход"),
        ],
        Screen::ConfirmDelete(_) => &[("Enter", "удалить"), ("q/Esc", "отмена")],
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

    if let Some(command) = &app.command {
        let line = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(footer)[0];
        let [prompt, input] =
            Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(line);
        frame.render_widget(Paragraph::new(" :".yellow().bold()), prompt);
        render_input(frame, input, command, true, false);
    }
}
