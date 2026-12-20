//! Нижняя строка: сообщение (ошибка, предупреждение, информация) и подсказки клавиш.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub kind: StatusKind,
    pub text: String,
}

/// `hints` — пары «клавиша, действие».
pub fn render(frame: &mut Frame, area: Rect, status: Option<&Status>, hints: &[(&str, &str)]) {
    let [message_area, hints_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);

    if let Some(status) = status {
        let (prefix, color) = match status.kind {
            StatusKind::Info => ("", Color::Green),
            StatusKind::Warn => ("⚠ ", Color::Yellow),
            StatusKind::Error => ("✗ ", Color::Red),
        };
        let line = Line::from(Span::styled(
            format!(" {prefix}{}", status.text),
            Style::new().fg(color),
        ));
        frame.render_widget(Paragraph::new(line), message_area);
    }

    let key_style = Style::new()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::raw(" ")];
    for (key, action) in hints {
        spans.push(Span::styled(format!(" {key} "), key_style));
        spans.push(Span::styled(
            format!(" {action}  "),
            Style::new().fg(Color::Gray),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), hints_area);
}
