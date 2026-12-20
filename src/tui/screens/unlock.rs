use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Style, Stylize},
    widgets::{Block, Paragraph},
};
use secrecy::SecretString;
use tui_input::Input;

use super::{centered, feed};
use crate::tui::{app::Message, widgets::password_input::render_field};

#[derive(Debug)]
pub struct UnlockState {
    pub profile: String,
    pub password: Input,
}

impl UnlockState {
    pub fn new(profile: String) -> Self {
        Self {
            profile,
            password: Input::default(),
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Message> {
        match key.code {
            KeyCode::Enter => Some(Message::SubmitUnlock),
            KeyCode::Esc => Some(Message::BackToProfiles),
            _ => {
                feed(&mut self.password, key);
                None
            }
        }
    }

    /// Забирает пароль из поля через `mem::take`; `None`, если поле пустое.
    pub fn take_password(&mut self) -> Option<SecretString> {
        let value = self.password.value_and_reset();
        (!value.is_empty()).then(|| SecretString::from(value))
    }

    pub fn view(&self, frame: &mut Frame, area: Rect, busy: bool) {
        let area = centered(area, 56, 7);
        let block = Block::bordered()
            .title(format!(" Профиль «{}» ", self.profile).bold())
            .border_style(Style::new().fg(Color::Cyan));
        let inner = block.inner(area).inner(Margin::new(1, 1));
        frame.render_widget(block, area);

        let [field, _, note] = Layout::vertical([Constraint::Length(1); 3]).areas(inner);
        render_field(frame, field, "Пароль", &self.password, !busy, true);
        if busy {
            frame.render_widget(Paragraph::new("Открываю…".yellow()), note);
        }
    }
}
