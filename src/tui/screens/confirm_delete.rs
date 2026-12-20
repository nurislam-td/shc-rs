use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, Clear, Paragraph, Wrap},
};

use super::centered;
use crate::tui::app::Message;

#[derive(Debug)]
pub struct ConfirmDeleteState {
    pub id: String,
    pub name: String,
}

impl ConfirmDeleteState {
    pub fn handle_key(&self, key: KeyEvent) -> Option<Message> {
        match key.code {
            KeyCode::Char('y' | 'Y') => Some(Message::ConfirmDelete),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(Message::CancelDelete),
            _ => None,
        }
    }

    pub fn view(&self, frame: &mut Frame, area: Rect) {
        let area = centered(area, 50, 6);
        frame.render_widget(Clear, area);
        let text = vec![
            Line::from(vec![
                "Удалить подключение ".into(),
                self.name.clone().bold(),
                "?".into(),
            ]),
            Line::default(),
            Line::from("y — удалить   n — отмена".dark_gray()),
        ];
        let paragraph = Paragraph::new(text)
            .centered()
            .wrap(Wrap { trim: true })
            .block(
                Block::bordered()
                    .title(" Удаление ".bold())
                    .border_style(Style::new().fg(Color::Red)),
            );
        frame.render_widget(paragraph, area);
    }
}
