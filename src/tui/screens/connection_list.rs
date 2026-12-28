use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Cell, Paragraph, Row, Table, TableState},
};
use tui_input::Input;

use super::feed;
use crate::{
    tui::{app::Message, widgets::password_input::render_input},
    vault::ConnectionEntry,
};

/// Шаг Ctrl-d / Ctrl-u.
const HALF_PAGE: isize = 10;

#[derive(Debug, Default)]
pub struct ConnectionListState {
    /// Индекс в отфильтрованном списке.
    pub selected: usize,
    pub filter: Input,
    pub searching: bool,
    /// Первая клавиша `gg` или `dd`.
    pub pending: Option<char>,
}

fn matches(entry: &ConnectionEntry, query: &str) -> bool {
    let m = &entry.meta;
    [&m.name, &m.host, &m.username]
        .into_iter()
        .chain(m.tags.iter())
        .any(|field| field.to_lowercase().contains(query))
}

impl ConnectionListState {
    pub fn visible<'a>(&self, all: &'a [ConnectionEntry]) -> Vec<&'a ConnectionEntry> {
        let query = self.filter.value().trim().to_lowercase();
        all.iter().filter(|e| matches(e, &query)).collect()
    }

    pub fn selected_id(&self, all: &[ConnectionEntry]) -> Option<String> {
        self.visible(all).get(self.selected).map(|e| e.id.clone())
    }

    pub fn select_id(&mut self, all: &[ConnectionEntry], id: &str) {
        if let Some(i) = self.visible(all).iter().position(|e| e.id == id) {
            self.selected = i;
        }
    }

    pub fn clamp(&mut self, all: &[ConnectionEntry]) {
        let len = self.visible(all).len();
        self.selected = self.selected.min(len.saturating_sub(1));
    }

    pub fn handle_key(&mut self, key: KeyEvent, all: &[ConnectionEntry]) -> Option<Message> {
        if self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.filter.reset();
                    self.searching = false;
                }
                KeyCode::Enter => self.searching = false,
                KeyCode::Down => self.move_by(1, all),
                KeyCode::Up => self.move_by(-1, all),
                _ => {
                    feed(&mut self.filter, key);
                    self.selected = 0;
                }
            }
            return None;
        }

        let pending = self.pending.take();
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('d') => self.move_by(HALF_PAGE, all),
                KeyCode::Char('u') => self.move_by(-HALF_PAGE, all),
                _ => {}
            }
            return None;
        }

        let selected = || self.selected_id(all);
        match key.code {
            KeyCode::Char('g') if pending == Some('g') => self.selected = 0,
            KeyCode::Char('d') if pending == Some('d') => {
                return selected().map(Message::AskDelete);
            }
            KeyCode::Char(c @ ('g' | 'd')) => self.pending = Some(c),
            _ if pending.is_some() => {}
            KeyCode::Char('j') | KeyCode::Down => self.move_by(1, all),
            KeyCode::Char('k') | KeyCode::Up => self.move_by(-1, all),
            KeyCode::Home => self.selected = 0,
            KeyCode::Char('G') | KeyCode::End => {
                self.selected = self.visible(all).len().saturating_sub(1);
            }
            // «.» — та же клавиша, что и `/`, в русской раскладке.
            KeyCode::Char('/' | '.') => self.searching = true,
            KeyCode::Esc if !self.filter.value().is_empty() => {
                self.filter.reset();
                self.clamp(all);
            }
            KeyCode::Enter | KeyCode::Char('c') => return selected().map(Message::Connect),
            KeyCode::Char('a' | 'o') => return Some(Message::AddConnection),
            KeyCode::Char('i') => return selected().map(Message::EditConnection),
            KeyCode::Delete => return selected().map(Message::AskDelete),
            KeyCode::Char('L') => return Some(Message::Lock),
            KeyCode::Char('q') => return Some(Message::Quit),
            _ => {}
        }
        None
    }

    fn move_by(&mut self, delta: isize, all: &[ConnectionEntry]) {
        let len = self.visible(all).len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = self.selected.saturating_add_signed(delta).min(len - 1);
    }

    pub fn view(&self, frame: &mut Frame, area: Rect, all: &[ConnectionEntry]) {
        let show_filter = self.searching || !self.filter.value().is_empty();
        let [search_area, table_area] = Layout::vertical([
            Constraint::Length(if show_filter { 1 } else { 0 }),
            Constraint::Min(0),
        ])
        .areas(area);

        if show_filter {
            let [label, input] =
                Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(search_area);
            frame.render_widget(Paragraph::new("/".yellow().bold()), label);
            render_input(frame, input, &self.filter, self.searching, false);
        }

        let visible = self.visible(all);
        let block = Block::bordered()
            .title(format!(" Подключения ({}/{}) ", visible.len(), all.len()).bold())
            .border_style(Style::new().fg(Color::Cyan));

        if visible.is_empty() {
            let text = if all.is_empty() {
                "Подключений нет — нажмите a, чтобы добавить"
            } else {
                "Ничего не найдено"
            };
            frame.render_widget(
                Paragraph::new(Line::from(text).dark_gray())
                    .centered()
                    .block(block),
                table_area,
            );
            return;
        }

        let header = Row::new(["Имя", "Адрес", "Вход", "Теги"])
            .style(Style::new().add_modifier(Modifier::BOLD).fg(Color::Gray));
        let rows = visible.iter().map(|e| {
            let m = &e.meta;
            Row::new([
                Cell::from(m.name.as_str()),
                Cell::from(Line::from(vec![
                    Span::styled(m.username.as_str(), Style::new().fg(Color::Green)),
                    Span::raw("@"),
                    Span::raw(m.host.as_str()),
                    Span::styled(format!(":{}", m.port), Style::new().fg(Color::DarkGray)),
                ])),
                Cell::from(m.auth.label()),
                Cell::from(m.tags.join(", ")).style(Style::new().fg(Color::Magenta)),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Fill(2),
                Constraint::Fill(3),
                Constraint::Length(8),
                Constraint::Fill(2),
            ],
        )
        .header(header)
        .block(block)
        .column_spacing(2)
        .highlight_symbol("▶ ")
        .row_highlight_style(
            Style::new()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
        let mut state = TableState::default().with_selected(Some(self.selected));
        frame.render_stateful_widget(table, table_area, &mut state);
    }
}
