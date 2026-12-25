use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::Line,
    widgets::{Block, List, ListState, Paragraph},
};

use super::centered;
use crate::tui::app::Message;

#[derive(Debug, Default)]
pub struct ProfileSelectState {
    pub profiles: Vec<String>,
    pub selected: usize,
    /// Нажата первая `g` из `gg`.
    pub pending_g: bool,
}

impl ProfileSelectState {
    pub fn new(profiles: Vec<String>) -> Self {
        Self {
            profiles,
            selected: 0,
            pending_g: false,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Message> {
        let len = self.profiles.len();
        let pending_g = std::mem::take(&mut self.pending_g);
        match key.code {
            KeyCode::Char('g') if !pending_g => {
                self.pending_g = true;
                None
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.selected = 0;
                None
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.selected = len.saturating_sub(1);
                None
            }
            KeyCode::Char('j') | KeyCode::Down if len > 0 => {
                self.selected = (self.selected + 1).min(len - 1);
                None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                None
            }
            KeyCode::Enter => self
                .profiles
                .get(self.selected)
                .cloned()
                .map(Message::OpenProfile),
            KeyCode::Char('n') => Some(Message::NewProfile),
            KeyCode::Char('q') | KeyCode::Esc => Some(Message::Quit),
            _ => None,
        }
    }

    pub fn view(&self, frame: &mut Frame, area: Rect) {
        let height = (self.profiles.len() as u16).clamp(1, 12) + 2;
        let area = centered(area, 48, height);
        let block = Block::bordered()
            .title(" Профили ".bold())
            .border_style(Style::new().fg(Color::Cyan));

        if self.profiles.is_empty() {
            let text = Paragraph::new(Line::from("Профилей нет — нажмите n").dark_gray())
                .centered()
                .block(block);
            frame.render_widget(text, area);
            return;
        }

        let list = List::new(self.profiles.iter().map(String::as_str))
            .block(block)
            .highlight_symbol("▶ ")
            .highlight_style(Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD));
        let mut state = ListState::default().with_selected(Some(self.selected));
        frame.render_stateful_widget(list, area, &mut state);
    }
}
