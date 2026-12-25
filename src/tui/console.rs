//! Режимы консоли Windows: они общие для shc и `ssh.exe`.

use crossterm_winapi::{ConsoleMode, Handle};

/// Режимы ввода и вывода, сохранённые перед запуском `ssh.exe`.
///
/// `ssh.exe` меняет их под себя, а crossterm включает обработку ANSI-кодов только один раз
/// за время работы, поэтому после `ssh` режимы нужно вернуть вручную.
pub struct Modes {
    input: Option<u32>,
    output: Option<u32>,
}

impl Modes {
    /// Режим, который не удалось прочитать, не восстанавливается.
    pub fn save() -> Self {
        Self {
            input: Handle::current_in_handle()
                .and_then(|h| ConsoleMode::from(h).mode())
                .ok(),
            output: Handle::current_out_handle()
                .and_then(|h| ConsoleMode::from(h).mode())
                .ok(),
        }
    }

    pub fn restore(&self) {
        if let (Some(mode), Ok(handle)) = (self.input, Handle::current_in_handle()) {
            let _ = ConsoleMode::from(handle).set_mode(mode);
        }
        if let (Some(mode), Ok(handle)) = (self.output, Handle::current_out_handle()) {
            let _ = ConsoleMode::from(handle).set_mode(mode);
        }
    }
}
