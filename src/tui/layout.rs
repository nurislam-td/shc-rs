//! Команды в русской раскладке: русская буква заменяется латинской с той же клавиши.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбюЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ";
const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>";

fn latin_char(c: char) -> char {
    RUSSIAN
        .chars()
        .zip(LATIN.chars())
        .find_map(|(ru, en)| (ru == c).then_some(en))
        .unwrap_or(c)
}

/// Остальные клавиши, включая латинские буквы, не меняются.
pub fn to_latin(mut key: KeyEvent) -> KeyEvent {
    if let KeyCode::Char(c) = key.code {
        key.code = KeyCode::Char(latin_char(c));
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_match() {
        assert_eq!(RUSSIAN.chars().count(), LATIN.chars().count());
        let latin: String = "йЙсСмяЯЖ:/q1".chars().map(latin_char).collect();
        assert_eq!(latin, "qQcCvzZ::/q1");
    }
}
