//! Однострочные поля ввода; для паролей значение заменяется маской `•`.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Span,
    widgets::Paragraph,
};
use tui_input::Input;

pub const LABEL_WIDTH: u16 = 14;
const MASK: char = '•';

/// Поле без подписи. Курсор ставится, только если поле в фокусе.
pub fn render_input(frame: &mut Frame, area: Rect, input: &Input, focused: bool, masked: bool) {
    let width = area.width.max(1) as usize;
    let scroll = input.visual_scroll(width.saturating_sub(1));
    let text: String = if masked {
        std::iter::repeat_n(MASK, input.value().chars().count()).collect()
    } else {
        input.value().to_owned()
    };
    let style = if focused {
        Style::new().fg(Color::White).bg(Color::Rgb(40, 44, 52))
    } else {
        Style::new().fg(Color::Gray)
    };
    let scroll = u16::try_from(scroll).unwrap_or(u16::MAX);
    frame.render_widget(Paragraph::new(text).style(style).scroll((0, scroll)), area);
    if focused {
        let offset = input.visual_cursor().saturating_sub(scroll as usize);
        let x = area.x
            + u16::try_from(offset)
                .unwrap_or(u16::MAX)
                .min(area.width.saturating_sub(1));
        frame.set_cursor_position((x, area.y));
    }
}

/// Строка формы: подпись слева, поле справа.
pub fn render_field(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    input: &Input,
    focused: bool,
    masked: bool,
) {
    let [label_area, input_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)]).areas(area);
    let label_style = if focused {
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(Color::Gray)
    };
    frame.render_widget(Paragraph::new(Span::styled(label, label_style)), label_area);
    render_input(frame, input_area, input, focused, masked);
}
