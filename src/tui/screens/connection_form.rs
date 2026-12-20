use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use tui_input::Input;

use super::{centered, feed};
use crate::{
    model::{AuthKind, ConnectionMeta, ConnectionSecret},
    tui::{
        app::Message,
        widgets::password_input::{LABEL_WIDTH, render_field},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        Self {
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
        }
    }

    pub fn edit(id: String, meta: &ConnectionMeta, secret: Option<&ConnectionSecret>) -> Self {
        let mut form = Self::new();
        form.id = Some(id);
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
        form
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

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Message> {
        match key.code {
            KeyCode::Tab | KeyCode::Down => self.move_focus(true),
            KeyCode::BackTab | KeyCode::Up => self.move_focus(false),
            KeyCode::Enter => return Some(Message::SubmitForm),
            KeyCode::Esc => return Some(Message::CancelForm),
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
    /// `mem::take` только при успешной проверке.
    pub fn take(&mut self) -> Result<(ConnectionMeta, Option<ConnectionSecret>), &'static str> {
        let name = self.name.value().trim().to_owned();
        if name.is_empty() {
            self.focus = Field::Name;
            return Err("введите имя подключения");
        }
        let port_text = self.port.value().trim();
        let port = if port_text.is_empty() {
            22
        } else {
            match port_text.parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => {
                    self.focus = Field::Port;
                    return Err("порт должен быть числом от 1 до 65535");
                }
            }
        };
        let auth = match self.auth {
            AuthChoice::Password => AuthKind::Password,
            AuthChoice::KeyFile => {
                let path = self.key_path.value().trim().to_owned();
                if path.is_empty() {
                    self.focus = Field::KeyPath;
                    return Err("укажите путь к ключу");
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

        let non_empty = |s: String| (!s.is_empty()).then_some(s);
        let secret = match self.auth {
            AuthChoice::Password => ConnectionSecret {
                password: non_empty(self.password.value_and_reset()),
                key_passphrase: None,
            },
            AuthChoice::KeyFile => ConnectionSecret {
                password: None,
                key_passphrase: non_empty(self.passphrase.value_and_reset()),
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
            .border_style(Style::new().fg(Color::Cyan));
        let inner = block.inner(area).inner(Margin::new(1, 1));
        frame.render_widget(block, area);

        let rows = Layout::vertical(vec![Constraint::Length(1); fields.len()]).split(inner);
        for (field, row) in fields.iter().zip(rows.iter()) {
            let focused = *field == self.focus;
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
            render_field(frame, *row, label, input, focused, masked);
        }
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
