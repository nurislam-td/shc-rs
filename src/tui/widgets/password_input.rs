//! Однострочные поля ввода; для паролей значение заменяется маской `•`.

use std::ops::Range;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use tui_input::Input;

pub const LABEL_WIDTH: u16 = 14;
const MASK: char = '•';

/// Поле без подписи. Курсор ставится, только если поле в фокусе.
pub fn render_input(frame: &mut Frame, area: Rect, input: &Input, focused: bool, masked: bool) {
    render_selected(frame, area, input, focused, masked, 0..0);
}

/// То же с подсветкой выделенных символов.
fn render_selected(
    frame: &mut Frame,
    area: Rect,
    input: &Input,
    focused: bool,
    masked: bool,
    selection: Range<usize>,
) {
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
    let part = |range: Range<usize>| -> String {
        text.chars().skip(range.start).take(range.len()).collect()
    };
    let line = Line::from(vec![
        Span::raw(part(0..selection.start)),
        Span::styled(
            part(selection.clone()),
            Style::new().fg(Color::Black).bg(Color::Magenta),
        ),
        Span::raw(part(selection.end..usize::MAX)),
    ]);
    frame.render_widget(Paragraph::new(line).style(style).scroll((0, scroll)), area);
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
    render_field_selected(frame, area, label, input, focused, masked, 0..0);
}

/// Строка формы с выделением VISUAL.
pub fn render_field_selected(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    input: &Input,
    focused: bool,
    masked: bool,
    selection: Range<usize>,
) {
    let [label_area, input_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)]).areas(area);
    let label_style = if focused {
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(Color::Gray)
    };
    frame.render_widget(Paragraph::new(Span::styled(label, label_style)), label_area);
    render_selected(frame, input_area, input, focused, masked, selection);
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    /// Видимый текст и только его выделенная часть.
    fn render(value: &str, width: u16, masked: bool, selection: Range<usize>) -> (String, String) {
        let input = Input::new(value.into());
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
        terminal
            .draw(|f| render_selected(f, f.area(), &input, true, masked, selection))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        let text = cells.iter().map(|c| c.symbol()).collect();
        let selected = cells
            .iter()
            .filter(|c| c.bg == Color::Magenta)
            .map(|c| c.symbol())
            .collect();
        (text, selected)
    }

    #[test]
    fn highlights_selection() {
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(render("имя bar", 8, false, 4..7), pair("имя bar ", "bar"));
        assert_eq!(render("secret", 8, true, 1..3), pair("••••••  ", "••"));
        assert_eq!(render("foo", 4, false, 0..0), pair("foo ", ""));
        // Прокрученное поле: видна только правая часть выделения.
        assert_eq!(render("abcdef", 4, false, 0..5), pair("def ", "de"));
    }
}
