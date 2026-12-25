//! Vim-операции над однострочным полем ввода в режимах NORMAL и VISUAL.

use std::ops::Range;

use tui_input::{Input, InputRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    /// Выделение от `anchor` до курсора включительно.
    Visual {
        anchor: usize,
    },
}

/// Текстовый объект: `iw`, `iW` или подслово `i<Space>w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Object {
    Word,
    BigWord,
    /// Часть `camelCase` или `snake_case`.
    Subword,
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

/// Есть ли граница объекта между соседними символами `s[i - 1]` и `s[i]`.
fn is_boundary(s: &[char], cls: &[Class], i: usize, object: Object) -> bool {
    match object {
        Object::Word => cls[i - 1] != cls[i],
        Object::BigWord => (cls[i - 1] == Class::Space) != (cls[i] == Class::Space),
        Object::Subword => {
            let (prev, cur) = (s[i - 1], s[i]);
            cls[i - 1] != cls[i]
                || (prev == '_') != (cur == '_')
                || (!prev.is_uppercase() && cur.is_uppercase())
                // `HTTPServer` делится на `HTTP` и `Server`.
                || (prev.is_uppercase()
                    && cur.is_uppercase()
                    && s.get(i + 1).is_some_and(|c| c.is_lowercase()))
        }
    }
}

/// Диапазон объекта под курсором. `around` захватывает и разделитель: пробелы, а для подслова `_`.
pub fn object_range(input: &Input, object: Object, around: bool) -> Range<usize> {
    let s: Vec<char> = input.value().chars().collect();
    let cls = classes(input);
    let n = s.len();
    if n == 0 {
        return 0..0;
    }
    let start = |mut i: usize| {
        while i > 0 && !is_boundary(&s, &cls, i, object) {
            i -= 1;
        }
        i
    };
    let end = |i: usize| {
        (i + 1..n)
            .find(|&j| is_boundary(&s, &cls, j, object))
            .unwrap_or(n)
    };
    let is_sep = |i: usize| match object {
        Object::Subword => s[i] == '_',
        _ => cls[i] == Class::Space,
    };

    let cur = input.cursor().min(n - 1);
    let (from, to) = (start(cur), end(cur));
    if !around {
        from..to
    } else if to < n && is_sep(cur) != is_sep(to) {
        from..end(to)
    } else if from > 0 && !is_sep(cur) && is_sep(from - 1) {
        start(from - 1)..to
    } else {
        from..to
    }
}

/// Выделенные символы: в VISUAL символ под курсором входит в выделение.
pub fn selection(input: &Input, anchor: usize) -> Range<usize> {
    let cur = input.cursor();
    anchor.min(cur)..(anchor.max(cur) + 1).min(len(input))
}

/// Ставит курсор на последний символ диапазона и возвращает VISUAL с якорем в начале.
pub fn select(input: &mut Input, range: Range<usize>) -> Mode {
    set_cursor(input, range.end.saturating_sub(1));
    Mode::Visual {
        anchor: range.start,
    }
}

/// Только движение, без правки; неизвестная клавиша игнорируется.
pub fn move_cursor(input: &mut Input, motion: char) {
    if let Some(pos) = target(input, motion) {
        set_cursor(input, pos);
    }
}

pub fn delete(input: &mut Input, range: Range<usize>) {
    set_cursor(input, range.start);
    for _ in range {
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
    delete(input, from..to);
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
        _ => move_cursor(input, c),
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

    #[test]
    fn text_objects() {
        fn picked(value: &str, cursor: usize, object: Object, around: bool) -> String {
            let range = object_range(&at(value, cursor), object, around);
            value.chars().skip(range.start).take(range.len()).collect()
        }
        use Object::{BigWord, Subword, Word};

        assert_eq!(picked("foo bar", 1, Word, false), "foo");
        assert_eq!(picked("foo bar", 1, Word, true), "foo ");
        assert_eq!(picked("foo bar", 5, Word, true), " bar");
        assert_eq!(picked("foo  bar", 3, Word, false), "  ");
        assert_eq!(picked("foo  bar x", 3, Word, true), "  bar");
        assert_eq!(picked("a.b хост.имя", 6, Word, false), "хост");
        assert_eq!(picked("a.b хост.имя", 6, BigWord, false), "хост.имя");

        assert_eq!(picked("fooBarBaz", 4, Subword, false), "Bar");
        assert_eq!(picked("fooBarBaz", 1, Subword, false), "foo");
        assert_eq!(picked("HTTPServer", 2, Subword, false), "HTTP");
        assert_eq!(picked("HTTPServer", 5, Subword, false), "Server");
        assert_eq!(picked("foo_bar.baz", 5, Subword, false), "bar");
        assert_eq!(picked("foo_bar", 0, Subword, true), "foo_");
        assert_eq!(picked("foo_bar", 5, Subword, true), "_bar");
        assert_eq!(picked("fooBar", 0, Subword, true), "foo");

        for object in [Word, BigWord, Subword] {
            assert_eq!(picked("", 0, object, true), "");
        }
    }

    #[test]
    fn visual_selection() {
        assert_eq!(selection(&at("foobar", 4), 1), 1..5);
        assert_eq!(selection(&at("foobar", 1), 4), 1..5);
        assert_eq!(selection(&at("", 0), 0), 0..0);
    }
}
