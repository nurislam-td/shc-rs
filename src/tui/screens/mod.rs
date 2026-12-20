//! Экраны: у каждого есть состояние, `handle_key() -> Option<Message>` и `view()`.

pub mod confirm_delete;
pub mod connection_form;
pub mod connection_list;
pub mod create_profile;
pub mod profile_select;
pub mod unlock;

use ratatui::{
    crossterm::event::{Event, KeyEvent},
    layout::{Constraint, Rect},
};
use tui_input::{Input, backend::crossterm::EventHandler};

/// Передаёт клавишу в поле ввода.
pub(crate) fn feed(input: &mut Input, key: KeyEvent) {
    input.handle_event(&Event::Key(key));
}

/// Прямоугольник заданного размера по центру `area` (обрезается по границам).
pub(crate) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    area.centered(
        Constraint::Length(width.min(area.width)),
        Constraint::Length(height.min(area.height)),
    )
}
