use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    widgets::{Block, Paragraph},
};
use secrecy::SecretString;
use tui_input::Input;

use super::{centered, feed};
use crate::tui::{app::Message, widgets::password_input::render_field};

const FIELDS: usize = 3;

#[derive(Debug, Default)]
pub struct CreateProfileState {
    pub name: Input,
    pub password: Input,
    pub confirm: Input,
    pub focus: usize,
}

/// Данные, забранные из формы после отправки.
pub struct NewProfile {
    pub name: String,
    pub password: SecretString,
}

impl CreateProfileState {
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Message> {
        match key.code {
            KeyCode::Tab | KeyCode::Down => self.focus = (self.focus + 1) % FIELDS,
            KeyCode::BackTab | KeyCode::Up => self.focus = (self.focus + FIELDS - 1) % FIELDS,
            KeyCode::Enter => return Some(Message::SubmitCreateProfile),
            KeyCode::Esc => return Some(Message::BackToProfiles),
            _ => feed(self.focused_mut(), key),
        }
        None
    }

    fn focused_mut(&mut self) -> &mut Input {
        match self.focus {
            0 => &mut self.name,
            1 => &mut self.password,
            _ => &mut self.confirm,
        }
    }

    /// Проверяет поля и забирает пароль через `mem::take`. При ошибке поля паролей очищаются.
    pub fn take(&mut self) -> Result<NewProfile, &'static str> {
        let name = self.name.value().trim().to_owned();
        let error = if name.is_empty() {
            Some("введите имя профиля")
        } else if self.password.value().is_empty() {
            Some("введите мастер-пароль")
        } else if self.password.value() != self.confirm.value() {
            Some("пароли не совпадают")
        } else {
            None
        };
        let password = SecretString::from(self.password.value_and_reset());
        self.confirm.reset();
        if let Some(error) = error {
            self.focus = if name.is_empty() { 0 } else { 1 };
            return Err(error);
        }
        Ok(NewProfile { name, password })
    }

    pub fn view(&self, frame: &mut Frame, area: Rect, busy: bool) {
        let area = centered(area, 60, 9);
        let block = Block::bordered()
            .title(" Новый профиль ".bold())
            .border_style(Style::new().fg(Color::Cyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let [name, pw, confirm, _, note] = Layout::vertical([Constraint::Length(1); 5])
            .areas(inner.inner(ratatui::layout::Margin::new(1, 1)));
        render_field(frame, name, "Имя", &self.name, self.focus == 0, false);
        render_field(frame, pw, "Пароль", &self.password, self.focus == 1, true);
        render_field(
            frame,
            confirm,
            "Повтор",
            &self.confirm,
            self.focus == 2,
            true,
        );

        let text = if busy {
            "Создаю профиль…".yellow()
        } else {
            "Забытый мастер-пароль восстановить нельзя".dark_gray()
        };
        frame.render_widget(Paragraph::new(text), note);
    }
}
