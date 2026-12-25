//! Vim-операции над однострочным полем ввода в режиме NORMAL.

use tui_input::{Input, InputRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
}

#[derive(PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punct,
}

fn classes(input: &Input) -> Vec<Class> {
    input
        .value()
        .chars()
        .map(|c| {
            if c.is_whitespace() {
                Class::Space
            } else if c.is_alphanumeric() || c == '_' {
                Class::Word
            } else {
                Class::Punct
            }
        })
        .collect()
}

fn len(input: &Input) -> usize {
    input.value().chars().count()
}

fn set_cursor(input: &mut Input, pos: usize) {
    input.handle(InputRequest::SetCursor(pos));
}

/// В NORMAL курсор стоит на символе, а не после последнего.
pub fn clamp(input: &mut Input) {
    let last = len(input).saturating_sub(1);
    if input.cursor() > last {
        set_cursor(input, last);
    }
}

/// Конец серии символов того же класса, что и под курсором (не включая границу).
fn run_end(cls: &[Class], cur: usize) -> usize {
    (cur..cls.len())
        .find(|&i| cls[i] != cls[cur])
        .unwrap_or(cls.len())
}

/// Куда ведёт движение. Для `w` и `$` результат может быть равен длине строки.
fn target(input: &Input, motion: char) -> Option<usize> {
    let cls = classes(input);
    let n = cls.len();
    let cur = input.cursor().min(n);
    let skip_space = |from: usize| (from..n).find(|&i| cls[i] != Class::Space).unwrap_or(n);
    Some(match motion {
        'h' => cur.saturating_sub(1),
        'l' => (cur + 1).min(n),
        '0' => 0,
        '^' => skip_space(0),
        '$' => n,
        'w' => skip_space(run_end(&cls, cur)),
        'e' => match skip_space(cur + 1) {
            i if i < n => run_end(&cls, i) - 1,
            _ => n.saturating_sub(1),
        },
        'b' => {
            let mut i = cur;
            while i > 0 && cls[i - 1] == Class::Space {
                i -= 1;
            }
            while i > 1 && cls[i - 2] == cls[i - 1] {
                i -= 1;
            }
            i.saturating_sub(1)
        }
        _ => return None,
    })
}

fn delete(input: &mut Input, from: usize, to: usize) {
    set_cursor(input, from);
    for _ in from..to {
        input.handle(InputRequest::DeleteNextChar);
    }
}

/// Оператор `d`/`c` с движением; `dd` и `cc` очищают поле. `false` — движение неизвестно.
pub fn operate(input: &mut Input, op: char, motion: char) -> bool {
    let cur = input.cursor();
    let n = len(input);
    let (from, to) = if motion == op {
        (0, n)
    } else if op == 'c' && motion == 'w' {
        // Как в vim, `cw` не трогает пробелы после слова.
        (cur, run_end(&classes(input), cur))
    } else {
        let Some(t) = target(input, motion) else {
            return false;
        };
        let t = if motion == 'e' { (t + 1).min(n) } else { t };
        (cur.min(t), cur.max(t))
    };
    delete(input, from, to);
    true
}

/// Команда NORMAL из одной клавиши. Возвращает режим после неё.
pub fn normal(input: &mut Input, c: char) -> Mode {
    match c {
        'i' => return Mode::Insert,
        'a' => {
            let pos = (input.cursor() + 1).min(len(input));
            set_cursor(input, pos);
            return Mode::Insert;
        }
        'I' => {
            let pos = target(input, '^').unwrap_or(0);
            set_cursor(input, pos);
            return Mode::Insert;
        }
        'A' => {
            set_cursor(input, len(input));
            return Mode::Insert;
        }
        's' => {
            operate(input, 'c', 'l');
            return Mode::Insert;
        }
        'S' => {
            operate(input, 'c', 'c');
            return Mode::Insert;
        }
        'C' => {
            operate(input, 'c', '$');
            return Mode::Insert;
        }
        'D' => {
            operate(input, 'd', '$');
        }
        'x' => {
            operate(input, 'd', 'l');
        }
        'X' => {
            operate(input, 'd', 'h');
        }
        _ => {
            if let Some(pos) = target(input, c) {
                set_cursor(input, pos);
            }
        }
    }
    clamp(input);
    Mode::Normal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(value: &str, cursor: usize) -> Input {
        Input::new(value.into()).with_cursor(cursor)
    }

    fn moved(value: &str, cursor: usize, c: char) -> usize {
        let mut input = at(value, cursor);
        normal(&mut input, c);
        input.cursor()
    }

    fn edited(value: &str, cursor: usize, op: char, motion: char) -> String {
        let mut input = at(value, cursor);
        assert!(operate(&mut input, op, motion));
        input.value().to_owned()
    }

    #[test]
    fn motions() {
        let s = "db.example  хост";
        assert_eq!(moved(s, 0, 'w'), 2);
        assert_eq!(moved(s, 3, 'w'), 12);
        assert_eq!(moved(s, 12, 'w'), 15);
        assert_eq!(moved(s, 0, 'e'), 1);
        assert_eq!(moved(s, 9, 'e'), 15);
        assert_eq!(moved(s, 12, 'b'), 3);
        assert_eq!(moved(s, 3, 'b'), 2);
        assert_eq!(moved(s, 1, 'b'), 0);
        assert_eq!(moved(s, 0, '$'), 15);
        assert_eq!(moved(s, 15, 'l'), 15);
        assert_eq!(moved(s, 0, 'h'), 0);
        for c in "hl0^$webxXD".chars() {
            assert_eq!(moved("", 0, c), 0);
        }
    }

    #[test]
    fn operators() {
        assert_eq!(edited("foo bar", 0, 'd', 'w'), "bar");
        assert_eq!(edited("foo bar", 0, 'c', 'w'), " bar");
        assert_eq!(edited("foo bar", 0, 'd', 'e'), " bar");
        assert_eq!(edited("foo bar", 4, 'd', 'b'), "bar");
        assert_eq!(edited("foo bar", 3, 'd', '$'), "foo");
        assert_eq!(edited("foo bar", 4, 'd', '0'), "bar");
        assert_eq!(edited("foo bar", 4, 'd', 'd'), "");
        assert_eq!(edited("", 0, 'c', 'w'), "");
        assert!(!operate(&mut at("foo", 0), 'd', 'z'));
    }
}
