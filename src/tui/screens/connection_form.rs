use std::hash::{DefaultHasher, Hash, Hasher};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};
use tui_input::Input;

use super::{centered, feed};
use crate::{
    model::{AuthKind, ConnectionMeta, ConnectionSecret},
    ssh,
    tui::{
        app::Message,
        vim::{self, Mode, Object},
        widgets::password_input::{LABEL_WIDTH, render_field_selected},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthChoice {
    Password,
    KeyFile,
    Agent,
}

impl AuthChoice {
    const ALL: [AuthChoice; 3] = [AuthChoice::Password, AuthChoice::KeyFile, AuthChoice::Agent];

    fn label(self) -> &'static str {
        match self {
            AuthChoice::Password => "пароль",
            AuthChoice::KeyFile => "ключ",
            AuthChoice::Agent => "ssh-agent",
        }
    }

    fn cycle(self, forward: bool) -> Self {
        let i = Self::ALL.iter().position(|c| *c == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Host,
    Port,
    User,
    Auth,
    Password,
    KeyPath,
    Passphrase,
    Tags,
    Notes,
}

/// Незавершённая команда NORMAL или VISUAL.
#[derive(Debug, Clone, Copy)]
pub enum Pending {
    /// Первая клавиша: `g`, `d`, `c`, `Z`.
    Key(char),
    /// `i` или `a` ждёт объект; `sub` — уже нажат пробел. В VISUAL `op` нет.
    Object {
        op: Option<char>,
        around: bool,
        sub: bool,
    },
}

#[derive(Debug)]
pub struct ConnectionFormState {
    /// `None` — новое подключение.
    pub id: Option<String>,
    pub name: Input,
    pub host: Input,
    pub port: Input,
    pub user: Input,
    pub auth: AuthChoice,
    pub password: Input,
    pub key_path: Input,
    pub passphrase: Input,
    pub tags: Input,
    pub notes: Input,
    pub focus: Field,
    pub mode: Mode,
    pub pending: Option<Pending>,
    /// Открыт вопрос «сохранить изменения?».
    pub confirm_exit: bool,
    /// Отпечаток полей при открытии формы. Хеш, а не копия, чтобы не держать пароль дважды.
    initial: u64,
}

fn input(value: impl Into<String>) -> Input {
    Input::new(value.into())
}

fn default_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default()
}

impl ConnectionFormState {
    pub fn new() -> Self {
        let mut form = Self {
            id: None,
            name: Input::default(),
            host: Input::default(),
            port: input("22"),
            user: input(default_user()),
            auth: AuthChoice::Agent,
            password: Input::default(),
            key_path: input("~/.ssh/id_ed25519"),
            passphrase: Input::default(),
            tags: Input::default(),
            notes: Input::default(),
            focus: Field::Name,
            mode: Mode::Insert,
            pending: None,
            confirm_exit: false,
            initial: 0,
        };
        form.initial = form.fingerprint();
        form
    }

    pub fn edit(id: String, meta: &ConnectionMeta, secret: Option<&ConnectionSecret>) -> Self {
        let mut form = Self::new();
        form.id = Some(id);
        form.mode = Mode::Normal;
        form.name = input(meta.name.as_str());
        form.host = input(meta.host.as_str());
        form.port = input(meta.port.to_string());
        form.user = input(meta.username.as_str());
        form.tags = input(meta.tags.join(", "));
        form.notes = input(meta.notes.as_str());
        form.auth = match &meta.auth {
            AuthKind::Password => AuthChoice::Password,
            AuthKind::KeyFile { path } => {
                form.key_path = input(path.as_str());
                AuthChoice::KeyFile
            }
            AuthKind::Agent => AuthChoice::Agent,
        };
        if let Some(secret) = secret {
            if let Some(p) = &secret.password {
                form.password = input(p.as_str());
            }
            if let Some(p) = &secret.key_passphrase {
                form.passphrase = input(p.as_str());
            }
        }
        form.clamp_cursor();
        form.initial = form.fingerprint();
        form
    }

    fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.auth.hash(&mut hasher);
        for input in [
            &self.name,
            &self.host,
            &self.port,
            &self.user,
            &self.password,
            &self.key_path,
            &self.passphrase,
            &self.tags,
            &self.notes,
        ] {
            input.value().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Закрывает форму, а при несохранённых изменениях сначала спрашивает.
    pub fn request_exit(&mut self) -> Option<Message> {
        if self.fingerprint() == self.initial {
            return Some(Message::CancelForm);
        }
        self.confirm_exit = true;
        None
    }

    /// Форма сохранена, но остаётся открытой: дальше она правит запись `id`.
    pub fn mark_saved(&mut self, id: String) {
        self.id = Some(id);
        self.initial = self.fingerprint();
    }

    pub fn is_new(&self) -> bool {
        self.id.is_none()
    }

    fn fields(&self) -> Vec<Field> {
        let mut fields = vec![
            Field::Name,
            Field::Host,
            Field::Port,
            Field::User,
            Field::Auth,
        ];
        match self.auth {
            AuthChoice::Password => fields.push(Field::Password),
            AuthChoice::KeyFile => fields.extend([Field::KeyPath, Field::Passphrase]),
            AuthChoice::Agent => {}
        }
        fields.extend([Field::Tags, Field::Notes]);
        fields
    }

    fn move_focus(&mut self, forward: bool) {
        let fields = self.fields();
        let i = fields.iter().position(|f| *f == self.focus).unwrap_or(0);
        let n = fields.len();
        self.focus = fields[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }];
    }

    fn input_mut(&mut self, field: Field) -> Option<&mut Input> {
        Some(match field {
            Field::Name => &mut self.name,
            Field::Host => &mut self.host,
            Field::Port => &mut self.port,
            Field::User => &mut self.user,
            Field::Auth => return None,
            Field::Password => &mut self.password,
            Field::KeyPath => &mut self.key_path,
            Field::Passphrase => &mut self.passphrase,
            Field::Tags => &mut self.tags,
            Field::Notes => &mut self.notes,
        })
    }

    fn clamp_cursor(&mut self) {
        if let Some(input) = self.input_mut(self.focus) {
            vim::clamp(input);
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Message> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            self.pending = None;
            // Ошибка проверки может перевести фокус на другое поле, где выделение не имеет смысла.
            if let Mode::Visual { .. } = self.mode {
                self.mode = Mode::Normal;
            }
            // В вопросе о выходе сохранение, как и `w`, закрывает форму.
            return Some(if std::mem::take(&mut self.confirm_exit) {
                Message::SubmitForm
            } else {
                Message::SaveForm
            });
        }
        if self.confirm_exit {
            return self.handle_confirm(key);
        }
        match self.mode {
            Mode::Normal | Mode::Visual { .. } => {
                self.clamp_cursor();
                let msg = if let Mode::Visual { anchor } = self.mode {
                    self.handle_visual(key, anchor);
                    None
                } else {
                    self.handle_normal(key)
                };
                if self.mode != Mode::Insert {
                    self.clamp_cursor();
                }
                msg
            }
            Mode::Insert => self.handle_insert(key),
        }
    }

    fn handle_confirm(&mut self, key: KeyEvent) -> Option<Message> {
        let msg = match key.code {
            KeyCode::Char('w' | 'W') | KeyCode::Enter => Some(Message::SubmitForm),
            KeyCode::Char('q' | 'Q') => Some(Message::CancelForm),
            KeyCode::Esc => None,
            _ => return None,
        };
        // Если сохранить не удастся, форма останется открытой для исправления.
        self.confirm_exit = false;
        msg
    }

    fn handle_normal(&mut self, key: KeyEvent) -> Option<Message> {
        let pending = self.pending.take();
        let c = match key.code {
            KeyCode::Char(_) if key.modifiers.contains(KeyModifiers::CONTROL) => return None,
            KeyCode::Char(c) => c,
            KeyCode::Tab | KeyCode::Down => 'j',
            KeyCode::BackTab | KeyCode::Up => 'k',
            KeyCode::Left | KeyCode::Backspace => 'h',
            KeyCode::Right => 'l',
            KeyCode::Home => '0',
            KeyCode::End => '$',
            KeyCode::Delete => 'x',
            KeyCode::Enter => return Some(Message::SubmitForm),
            // Esc сначала сбрасывает незавершённую команду.
            KeyCode::Esc if pending.is_none() => return self.request_exit(),
            _ => return None,
        };
        match (pending, c) {
            (Some(Pending::Key('g')), 'g') => self.focus = Field::Name,
            (Some(Pending::Key('Z')), 'Z') => return Some(Message::SubmitForm),
            (Some(Pending::Key('Z')), 'Q') => return Some(Message::CancelForm),
            (Some(Pending::Key(op @ ('d' | 'c'))), 'i' | 'a') => {
                self.pending = Some(Pending::Object {
                    op: Some(op),
                    around: c == 'a',
                    sub: false,
                });
            }
            (Some(Pending::Key(op @ ('d' | 'c'))), motion) => {
                if let Some(input) = self.input_mut(self.focus)
                    && vim::operate(input, op, motion)
                    && op == 'c'
                {
                    self.mode = Mode::Insert;
                }
            }
            (Some(Pending::Object { op, around, sub }), _) => {
                self.handle_object(op, around, sub, c);
            }
            (Some(_), _) => {}
            (None, 'g' | 'Z' | 'd' | 'c') => self.pending = Some(Pending::Key(c)),
            (None, 'j') => self.move_focus(true),
            (None, 'k') => self.move_focus(false),
            (None, 'G') => self.focus = Field::Notes,
            (None, 'q') => return self.request_exit(),
            (None, 'w') => return Some(Message::SaveForm),
            (None, 'h') if self.focus == Field::Auth => self.auth = self.auth.cycle(false),
            (None, 'l' | ' ') if self.focus == Field::Auth => self.auth = self.auth.cycle(true),
            (None, 'v') => {
                if let Some(input) = self.input_mut(self.focus) {
                    let anchor = input.cursor();
                    self.mode = Mode::Visual { anchor };
                }
            }
            (None, _) => {
                if let Some(input) = self.input_mut(self.focus) {
                    self.mode = vim::normal(input, c);
                }
            }
        }
        None
    }

    /// Последние клавиши объекта: `w`, `W` или `<Space>w`. Без `op` объект выделяется.
    fn handle_object(&mut self, op: Option<char>, around: bool, sub: bool, c: char) {
        let object = match (sub, c) {
            (false, ' ') => {
                self.pending = Some(Pending::Object {
                    op,
                    around,
                    sub: true,
                });
                return;
            }
            (false, 'w') => Object::Word,
            (false, 'W') => Object::BigWord,
            (true, 'w') => Object::Subword,
            _ => return,
        };
        let Some(input) = self.input_mut(self.focus) else {
            return;
        };
        let range = vim::object_range(input, object, around);
        self.mode = match op {
            None => vim::select(input, range),
            Some(op) => {
                vim::delete(input, range);
                if op == 'c' {
                    Mode::Insert
                } else {
                    Mode::Normal
                }
            }
        };
    }

    fn handle_visual(&mut self, key: KeyEvent, anchor: usize) {
        let pending = self.pending.take();
        let c = match key.code {
            KeyCode::Char(_) if key.modifiers.contains(KeyModifiers::CONTROL) => return,
            KeyCode::Char(c) => c,
            KeyCode::Tab | KeyCode::Down => 'j',
            KeyCode::BackTab | KeyCode::Up => 'k',
            KeyCode::Left | KeyCode::Backspace => 'h',
            KeyCode::Right => 'l',
            KeyCode::Home => '0',
            KeyCode::End => '$',
            KeyCode::Delete => 'x',
            KeyCode::Esc => {
                if pending.is_none() {
                    self.mode = Mode::Normal;
                }
                return;
            }
            _ => return,
        };
        if let Some(Pending::Object { op, around, sub }) = pending {
            self.handle_object(op, around, sub, c);
            return;
        }
        // Выделение живёт в пределах одного поля.
        if let 'j' | 'k' = c {
            self.mode = Mode::Normal;
            self.move_focus(c == 'j');
            return;
        }
        let Some(input) = self.input_mut(self.focus) else {
            return;
        };
        match c {
            'v' => self.mode = Mode::Normal,
            'i' | 'a' => {
                self.pending = Some(Pending::Object {
                    op: None,
                    around: c == 'a',
                    sub: false,
                });
            }
            'o' => {
                let range = anchor..anchor + 1;
                let anchor = input.cursor();
                vim::select(input, range);
                self.mode = Mode::Visual { anchor };
            }
            'c' | 's' | 'd' | 'x' => {
                let range = vim::selection(input, anchor);
                vim::delete(input, range);
                self.mode = if matches!(c, 'c' | 's') {
                    Mode::Insert
                } else {
                    Mode::Normal
                };
            }
            _ => vim::move_cursor(input, c),
        }
    }

    fn handle_insert(&mut self, key: KeyEvent) -> Option<Message> {
        match key.code {
            KeyCode::Tab | KeyCode::Down => self.move_focus(true),
            KeyCode::BackTab | KeyCode::Up => self.move_focus(false),
            KeyCode::Enter => return Some(Message::SubmitForm),
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                // Как в vim, при выходе из INSERT курсор отступает на символ.
                if let Some(input) = self.input_mut(self.focus) {
                    vim::normal(input, 'h');
                }
            }
            KeyCode::Left | KeyCode::Char('h') if self.focus == Field::Auth => {
                self.auth = self.auth.cycle(false);
            }
            KeyCode::Right | KeyCode::Char('l' | ' ') if self.focus == Field::Auth => {
                self.auth = self.auth.cycle(true);
            }
            _ => {
                if let Some(input) = self.input_mut(self.focus) {
                    feed(input, key);
                }
            }
        }
        None
    }

    /// Проверяет поля и собирает мету и секрет. Секреты забираются из полей через
    /// `mem::take` только при успешной проверке, а при `keep` копируются: форма остаётся открытой.
    pub fn take(
        &mut self,
        keep: bool,
    ) -> Result<(ConnectionMeta, Option<ConnectionSecret>), String> {
        let name = self.name.value().trim().to_owned();
        if name.is_empty() {
            self.focus = Field::Name;
            return Err("введите имя подключения".into());
        }
        let port_text = self.port.value().trim();
        let port = if port_text.is_empty() {
            22
        } else {
            match port_text.parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => {
                    self.focus = Field::Port;
                    return Err("порт должен быть числом от 1 до 65535".into());
                }
            }
        };
        let auth = match self.auth {
            AuthChoice::Password => AuthKind::Password,
            AuthChoice::KeyFile => {
                let path = self.key_path.value().trim().to_owned();
                if path.is_empty() {
                    self.focus = Field::KeyPath;
                    return Err("укажите путь к ключу".into());
                }
                AuthKind::KeyFile { path }
            }
            AuthChoice::Agent => AuthKind::Agent,
        };
        let meta = ConnectionMeta {
            name,
            host: self.host.value().trim().to_owned(),
            port,
            username: self.user.value().trim().to_owned(),
            auth,
            tags: self
                .tags
                .value()
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .collect(),
            notes: self.notes.value().trim().to_owned(),
        };

        ssh::validate(&meta).map_err(|e| e.to_string())?;

        let secret_value = |input: &mut Input| {
            let value = if keep {
                input.value().to_owned()
            } else {
                input.value_and_reset()
            };
            (!value.is_empty()).then_some(value)
        };
        let secret = match self.auth {
            AuthChoice::Password => ConnectionSecret {
                password: secret_value(&mut self.password),
                key_passphrase: None,
            },
            AuthChoice::KeyFile => ConnectionSecret {
                password: None,
                key_passphrase: secret_value(&mut self.passphrase),
            },
            AuthChoice::Agent => ConnectionSecret::default(),
        };
        Ok((meta, (!secret.is_empty()).then_some(secret)))
    }

    pub fn view(&self, frame: &mut Frame, area: Rect) {
        let fields = self.fields();
        let height = fields.len() as u16 + 4;
        let area = centered(area, 72, height);
        let title = if self.is_new() {
            " Новое подключение "
        } else {
            " Изменить подключение "
        };
        let block = Block::bordered()
            .title(title.bold())
            .title_bottom(match self.mode {
                Mode::Normal => " NORMAL ".black().on_cyan().bold(),
                Mode::Insert => " INSERT ".black().on_green().bold(),
                Mode::Visual { .. } => " VISUAL ".black().on_magenta().bold(),
            })
            .border_style(Style::new().fg(Color::Cyan));
        let inner = block.inner(area).inner(Margin::new(1, 1));
        frame.render_widget(block, area);

        let rows = Layout::vertical(vec![Constraint::Length(1); fields.len()]).split(inner);
        for (field, row) in fields.iter().zip(rows.iter()) {
            let focused = *field == self.focus && !self.confirm_exit;
            let (label, input, masked) = match field {
                Field::Name => ("Имя", &self.name, false),
                Field::Host => ("Хост", &self.host, false),
                Field::Port => ("Порт", &self.port, false),
                Field::User => ("Пользователь", &self.user, false),
                Field::Auth => {
                    self.render_auth(frame, *row, focused);
                    continue;
                }
                Field::Password => ("Пароль", &self.password, true),
                Field::KeyPath => ("Путь к ключу", &self.key_path, false),
                Field::Passphrase => ("Passphrase", &self.passphrase, true),
                Field::Tags => ("Теги", &self.tags, false),
                Field::Notes => ("Заметки", &self.notes, false),
            };
            let selection = match self.mode {
                Mode::Visual { anchor } if focused => vim::selection(input, anchor),
                _ => 0..0,
            };
            render_field_selected(frame, *row, label, input, focused, masked, selection);
        }
        if self.confirm_exit {
            Self::render_confirm(frame, area);
        }
    }

    fn render_confirm(frame: &mut Frame, area: Rect) {
        let area = centered(area, 56, 5);
        frame.render_widget(Clear, area);
        let text = vec![
            Line::from("Сохранить изменения?"),
            Line::default(),
            Line::from("w — сохранить   q — не сохранять   Esc — отмена".dark_gray()),
        ];
        let paragraph = Paragraph::new(text).centered().block(
            Block::bordered()
                .title(" Выход ".bold())
                .border_style(Style::new().fg(Color::Yellow)),
        );
        frame.render_widget(paragraph, area);
    }

    fn render_auth(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let [label_area, value_area] =
            Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(1)]).areas(area);
        let label_style = if focused {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(Color::Gray)
        };
        frame.render_widget(
            Paragraph::new(Span::styled("Вход", label_style)),
            label_area,
        );

        let mut spans = Vec::new();
        for choice in AuthChoice::ALL {
            let style = if choice == self.auth {
                Style::new()
                    .fg(Color::Black)
                    .bg(if focused { Color::Cyan } else { Color::Gray })
            } else {
                Style::new().fg(Color::DarkGray)
            };
            spans.push(Span::styled(format!(" {} ", choice.label()), style));
            spans.push(Span::raw(" "));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), value_area);
    }
}
