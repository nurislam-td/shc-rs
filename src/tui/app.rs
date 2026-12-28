//! Состояние приложения и `update()` в стиле Elm: `handle_key` превращает клавишу
//! в `Message`, `update` меняет состояние и обращается к vault, `view` только рисует.

use std::{
    process::ExitStatus,
    time::{Duration, Instant},
};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use secrecy::SecretString;
use tui_input::Input;

use super::{
    layout,
    screens::{
        confirm_delete::ConfirmDeleteState, connection_form::ConnectionFormState,
        connection_list::ConnectionListState, create_profile::CreateProfileState, feed,
        profile_select::ProfileSelectState, unlock::UnlockState,
    },
    vim::Mode,
    widgets::status_bar::{Status, StatusKind},
};
use crate::{
    crypto::KdfParams,
    model::{ConnectionMeta, ConnectionSecret},
    ssh::{self, SshError},
    storage::Db,
    vault::{self, ConnectionEntry, Session, VaultError},
};

pub const AUTO_LOCK: Duration = Duration::from_secs(10 * 60);

#[derive(Debug)]
pub enum Screen {
    ProfileSelect(ProfileSelectState),
    CreateProfile(CreateProfileState),
    Unlock(UnlockState),
    ConnectionList,
    ConnectionForm(Box<ConnectionFormState>),
    ConfirmDelete(ConfirmDeleteState),
}

pub enum Message {
    Quit,
    OpenProfile(String),
    NewProfile,
    BackToProfiles,
    SubmitCreateProfile,
    /// Тяжёлый шаг (Argon2): выполняется после перерисовки.
    CreateProfile {
        name: String,
        password: SecretString,
    },
    SubmitUnlock,
    /// Тяжёлый шаг (Argon2): выполняется после перерисовки.
    Unlock(SecretString),
    Lock,
    Connect(String),
    AddConnection,
    EditConnection(String),
    /// Сохранить и закрыть форму.
    SubmitForm,
    /// Сохранить и остаться в форме.
    SaveForm,
    CancelForm,
    AskDelete(String),
    ConfirmDelete,
    CancelDelete,
}

/// Что главный цикл должен сделать после `update`.
pub enum Action {
    /// Перерисовать экран (например, «Открываю…») и затем обработать сообщение.
    Defer(Message),
    /// Вернуть терминал и запустить ssh.
    Connect(Box<ConnectRequest>),
}

pub struct ConnectRequest {
    pub meta: ConnectionMeta,
    pub secret: Option<ConnectionSecret>,
}

pub struct App {
    pub db: Db,
    pub session: Option<Session>,
    pub screen: Screen,
    pub connections: Vec<ConnectionEntry>,
    pub list: ConnectionListState,
    pub status: Option<Status>,
    /// Открытая командная строка `:`.
    pub command: Option<Input>,
    pub busy: bool,
    pub should_quit: bool,
    pub kdf: KdfParams,
    pub auto_lock: Duration,
    last_activity: Instant,
}

impl App {
    pub fn new(db: Db) -> Result<Self, VaultError> {
        let profiles = db.list_profile_names()?;
        let screen = if profiles.is_empty() {
            Screen::CreateProfile(CreateProfileState::default())
        } else {
            Screen::ProfileSelect(ProfileSelectState::new(profiles))
        };
        Ok(Self {
            db,
            session: None,
            screen,
            connections: Vec::new(),
            list: ConnectionListState::default(),
            status: None,
            command: None,
            busy: false,
            should_quit: false,
            kdf: KdfParams::default(),
            auto_lock: AUTO_LOCK,
            last_activity: Instant::now(),
        })
    }

    fn set_status(&mut self, kind: StatusKind, text: impl Into<String>) {
        self.status = Some(Status {
            kind,
            text: text.into(),
        });
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Info, text);
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Warn, text);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Error, text);
    }

    pub fn touch(&mut self, now: Instant) {
        self.last_activity = now;
    }

    /// Автоблокировка по бездействию.
    pub fn tick(&mut self, now: Instant) {
        if self.session.is_some() && now.duration_since(self.last_activity) >= self.auto_lock {
            self.lock();
            self.warn("хранилище заблокировано из-за бездействия");
        }
    }

    pub fn handle_key(&mut self, mut key: KeyEvent) -> Option<Message> {
        // Ctrl+Alt — это AltGr, им набирают символы.
        let shortcut = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if shortcut || !self.is_typing() {
            key = layout::to_latin(key);
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Some(Message::Quit);
        }
        if self.busy {
            return None;
        }
        self.status = None;
        if self.command.is_some() {
            return self.handle_command_key(key);
        }
        if key.code == KeyCode::Char(':') && self.accepts_command() {
            self.command = Some(Input::default());
            return None;
        }
        match &mut self.screen {
            Screen::ProfileSelect(s) => s.handle_key(key),
            Screen::CreateProfile(s) => s.handle_key(key),
            Screen::Unlock(s) => s.handle_key(key),
            Screen::ConnectionList => self.list.handle_key(key, &self.connections),
            Screen::ConnectionForm(s) => s.handle_key(key),
            Screen::ConfirmDelete(s) => s.handle_key(key),
        }
    }

    /// Клавиши идут в поле ввода, и русские буквы нужно оставить как есть.
    /// Командная строка сюда не входит: все команды латинские.
    fn is_typing(&self) -> bool {
        if self.command.is_some() {
            return false;
        }
        match &self.screen {
            Screen::CreateProfile(_) | Screen::Unlock(_) => true,
            Screen::ConnectionList => self.list.searching,
            Screen::ConnectionForm(s) => s.mode == Mode::Insert && !s.confirm_exit,
            Screen::ProfileSelect(_) | Screen::ConfirmDelete(_) => false,
        }
    }

    /// `:` открывает командную строку только там, где клавиши не идут в поле ввода.
    fn accepts_command(&self) -> bool {
        match &self.screen {
            Screen::ProfileSelect(_) => true,
            Screen::ConnectionList => !self.list.searching,
            Screen::ConnectionForm(s) => {
                s.mode == Mode::Normal && s.pending.is_none() && !s.confirm_exit
            }
            Screen::CreateProfile(_) | Screen::Unlock(_) | Screen::ConfirmDelete(_) => false,
        }
    }

    fn handle_command_key(&mut self, key: KeyEvent) -> Option<Message> {
        let input = self.command.as_mut()?;
        match key.code {
            KeyCode::Enter => {
                let command = self.command.take()?;
                self.run_command(command.value().trim())
            }
            KeyCode::Esc => {
                self.command = None;
                None
            }
            KeyCode::Backspace if input.value().is_empty() => {
                self.command = None;
                None
            }
            _ => {
                feed(input, key);
                None
            }
        }
    }

    fn run_command(&mut self, command: &str) -> Option<Message> {
        if command == "q"
            && let Screen::ConnectionForm(form) = &mut self.screen
        {
            return form.request_exit();
        }
        let in_form = matches!(self.screen, Screen::ConnectionForm(_));
        match command {
            "" => None,
            "w" if in_form => Some(Message::SaveForm),
            "wq" | "x" if in_form => Some(Message::SubmitForm),
            "q!" if in_form => Some(Message::CancelForm),
            "q" | "q!" | "wq" | "x" | "qa" | "qa!" => Some(Message::Quit),
            _ => {
                self.error(format!("неизвестная команда: {command}"));
                None
            }
        }
    }

    pub fn update(&mut self, msg: Message) -> Option<Action> {
        match msg {
            Message::Quit => self.should_quit = true,
            Message::OpenProfile(name) => self.screen = Screen::Unlock(UnlockState::new(name)),
            Message::NewProfile => {
                self.screen = Screen::CreateProfile(CreateProfileState::default());
            }
            Message::BackToProfiles => {
                self.session = None;
                self.connections.clear();
                self.goto_profiles();
            }
            Message::SubmitCreateProfile => {
                let Screen::CreateProfile(form) = &mut self.screen else {
                    return None;
                };
                match form.take() {
                    Ok(new) => {
                        self.busy = true;
                        return Some(Action::Defer(Message::CreateProfile {
                            name: new.name,
                            password: new.password,
                        }));
                    }
                    Err(e) => self.error(e),
                }
            }
            Message::CreateProfile { name, password } => {
                self.busy = false;
                match vault::create_profile(&self.db, &name, &password, &self.kdf) {
                    Ok(session) => {
                        self.open_session(session);
                        self.info(format!("профиль «{name}» создан"));
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            Message::SubmitUnlock => {
                let Screen::Unlock(state) = &mut self.screen else {
                    return None;
                };
                match state.take_password() {
                    Some(password) => {
                        self.busy = true;
                        return Some(Action::Defer(Message::Unlock(password)));
                    }
                    None => self.error("введите мастер-пароль"),
                }
            }
            Message::Unlock(password) => {
                self.busy = false;
                let Screen::Unlock(state) = &self.screen else {
                    return None;
                };
                match vault::unlock(&self.db, &state.profile, &password) {
                    Ok(session) => self.open_session(session),
                    Err(e) => self.error(e.to_string()),
                }
            }
            Message::Lock => {
                self.lock();
                self.info("хранилище заблокировано");
            }
            Message::Connect(id) => return self.connect(&id),
            Message::AddConnection => {
                self.screen = Screen::ConnectionForm(Box::new(ConnectionFormState::new()));
            }
            Message::EditConnection(id) => self.edit(id),
            Message::SubmitForm => self.save_form(true),
            Message::SaveForm => self.save_form(false),
            Message::CancelForm | Message::CancelDelete => self.screen = Screen::ConnectionList,
            Message::AskDelete(id) => {
                if let Some(entry) = self.find(&id) {
                    let name = entry.meta.name.clone();
                    self.screen = Screen::ConfirmDelete(ConfirmDeleteState { id, name });
                }
            }
            Message::ConfirmDelete => self.delete(),
        }
        None
    }

    /// Вызывается главным циклом после возврата из ssh.
    pub fn after_connect(&mut self, result: Result<ExitStatus, SshError>, now: Instant) {
        self.touch(now);
        match result {
            Ok(status) if status.success() => self.info("сеанс ssh завершён"),
            // Соединение к этому моменту обычно уже закрыто, но код выхода ssh потерян.
            Ok(status) if ssh::is_crashed(status) => {
                self.info("сеанс ssh завершён (ssh.exe упал при выходе)");
            }
            Ok(status) if ssh::is_interrupted(status) => self.info("подключение отменено"),
            Ok(status) => match status.code() {
                Some(code) => self.warn(format!("ssh завершился с кодом {code}")),
                None => self.warn("ssh прерван сигналом"),
            },
            Err(e) => self.error(e.to_string()),
        }
    }

    fn goto_profiles(&mut self) {
        match self.db.list_profile_names() {
            Ok(profiles) => {
                self.screen = Screen::ProfileSelect(ProfileSelectState::new(profiles));
            }
            Err(e) => {
                self.screen = Screen::ProfileSelect(ProfileSelectState::default());
                self.error(e.to_string());
            }
        }
    }

    fn open_session(&mut self, session: Session) {
        self.session = Some(session);
        self.list = ConnectionListState::default();
        self.screen = Screen::ConnectionList;
        self.reload();
    }

    fn lock(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let profile = session.profile_name().to_owned();
        drop(session);
        self.connections.clear();
        self.list = ConnectionListState::default();
        self.command = None;
        self.busy = false;
        self.screen = Screen::Unlock(UnlockState::new(profile));
    }

    fn reload(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        match session.list_connections(&self.db) {
            Ok(list) => self.connections = list,
            Err(e) => self.error(format!("не удалось прочитать подключения: {e}")),
        }
        self.list.clamp(&self.connections);
    }

    fn find(&self, id: &str) -> Option<&ConnectionEntry> {
        self.connections.iter().find(|e| e.id == id)
    }

    fn load_secret(&mut self, id: &str) -> Result<Option<ConnectionSecret>, ()> {
        let Some(session) = &self.session else {
            return Err(());
        };
        session.load_secret(&self.db, id).map_err(|e| {
            self.error(format!("не удалось прочитать секрет: {e}"));
        })
    }

    fn connect(&mut self, id: &str) -> Option<Action> {
        let meta = self.find(id)?.meta.clone();
        if let Err(e) = ssh::validate(&meta) {
            self.error(e.to_string());
            return None;
        }
        let secret = self.load_secret(id).ok()?;
        Some(Action::Connect(Box::new(ConnectRequest { meta, secret })))
    }

    fn edit(&mut self, id: String) {
        let Some(meta) = self.find(&id).map(|e| e.meta.clone()) else {
            return;
        };
        let Ok(secret) = self.load_secret(&id) else {
            return;
        };
        self.screen = Screen::ConnectionForm(Box::new(ConnectionFormState::edit(
            id,
            &meta,
            secret.as_ref(),
        )));
    }

    fn save_form(&mut self, close: bool) {
        let Screen::ConnectionForm(form) = &mut self.screen else {
            return;
        };
        let (meta, secret) = match form.take(!close) {
            Ok(v) => v,
            Err(e) => return self.error(e),
        };
        let id = form.id.clone().unwrap_or_else(vault::new_connection_id);
        let Some(session) = &self.session else {
            return;
        };
        if let Err(e) = session.save_connection(&self.db, &id, &meta, secret.as_ref()) {
            return self.error(e.to_string());
        }
        drop(secret);
        if close {
            self.screen = Screen::ConnectionList;
        } else {
            form.mark_saved(id.clone());
        }
        self.reload();
        self.list.select_id(&self.connections, &id);
        self.info(format!("подключение «{}» сохранено", meta.name));
    }

    fn delete(&mut self) {
        let Screen::ConfirmDelete(state) = &self.screen else {
            return;
        };
        let (id, name) = (state.id.clone(), state.name.clone());
        self.screen = Screen::ConnectionList;
        let Some(session) = &self.session else {
            return;
        };
        match session.delete_connection(&self.db, &id) {
            Ok(()) => {
                self.reload();
                self.info(format!("подключение «{name}» удалено"));
            }
            Err(e) => self.error(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{crypto::TEST_KDF, model::AuthKind};

    fn app() -> App {
        let mut app = App::new(Db::open_in_memory().unwrap()).unwrap();
        app.kdf = TEST_KDF;
        app
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Нажимает клавишу и прогоняет все получившиеся сообщения, как главный цикл.
    fn press(app: &mut App, code: KeyCode) -> Option<ConnectRequest> {
        let msg = app.handle_key(key(code))?;
        let mut action = app.update(msg);
        while let Some(a) = action {
            action = match a {
                Action::Defer(m) => app.update(m),
                Action::Connect(req) => return Some(*req),
            };
        }
        None
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn clear_field(app: &mut App) {
        for _ in 0..64 {
            press(app, KeyCode::Backspace);
        }
    }

    fn create_profile(app: &mut App, name: &str, password: &str) {
        assert!(matches!(app.screen, Screen::CreateProfile(_)));
        type_str(app, name);
        press(app, KeyCode::Tab);
        type_str(app, password);
        press(app, KeyCode::Tab);
        type_str(app, password);
        press(app, KeyCode::Enter);
    }

    fn add_connection(app: &mut App, name: &str, host: &str, password: &str) {
        press(app, KeyCode::Char('a'));
        type_str(app, name);
        press(app, KeyCode::Tab);
        type_str(app, host);
        press(app, KeyCode::Tab); // порт
        press(app, KeyCode::Tab); // пользователь
        clear_field(app);
        type_str(app, "root");
        press(app, KeyCode::Tab); // тип входа: ssh-agent → пароль
        press(app, KeyCode::Right);
        press(app, KeyCode::Tab);
        type_str(app, password);
        press(app, KeyCode::Tab); // теги
        type_str(app, "prod, db");
        press(app, KeyCode::Enter);
    }

    fn unlocked() -> App {
        let mut app = app();
        create_profile(&mut app, "work", "pw");
        assert!(matches!(app.screen, Screen::ConnectionList));
        app
    }

    #[test]
    fn first_run_creates_profile() {
        let app = unlocked();
        assert!(app.session.is_some());
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Info));
    }

    #[test]
    fn create_profile_rejects_mismatch() {
        let mut app = app();
        type_str(&mut app, "work");
        press(&mut app, KeyCode::Tab);
        type_str(&mut app, "a");
        press(&mut app, KeyCode::Tab);
        type_str(&mut app, "b");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen, Screen::CreateProfile(_)));
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        assert!(app.session.is_none());
    }

    #[test]
    fn add_edit_delete_connection() {
        let mut app = unlocked();
        add_connection(&mut app, "db", "db.example.com", "s3cr3t");
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert_eq!(app.connections.len(), 1);
        let entry = app.connections[0].clone();
        assert_eq!(entry.meta.host, "db.example.com");
        assert_eq!(entry.meta.username, "root");
        assert_eq!(entry.meta.auth, AuthKind::Password);
        assert_eq!(entry.meta.tags, ["prod", "db"]);

        // Редактирование сохраняет секрет, если поле пароля не трогали.
        press(&mut app, KeyCode::Char('i'));
        assert!(matches!(app.screen, Screen::ConnectionForm(_)));
        type_str(&mut app, "A-main");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.connections[0].meta.name, "db-main");
        let secret = app.load_secret(&entry.id).unwrap().unwrap();
        assert_eq!(secret.password.as_deref(), Some("s3cr3t"));

        type_str(&mut app, "dd");
        assert!(matches!(app.screen, Screen::ConfirmDelete(_)));
        for cancel in [KeyCode::Char('q'), KeyCode::Esc] {
            press(&mut app, cancel);
            assert!(matches!(app.screen, Screen::ConnectionList));
            assert_eq!(app.connections.len(), 1);
            type_str(&mut app, "dd");
            assert!(matches!(app.screen, Screen::ConfirmDelete(_)));
        }
        // Лишнее `d` не должно подтверждать удаление.
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.screen, Screen::ConfirmDelete(_)));
        assert_eq!(app.connections.len(), 1);
        press(&mut app, KeyCode::Enter);
        assert!(app.connections.is_empty());
    }

    #[test]
    fn form_rejects_invalid_host() {
        let mut app = unlocked();
        add_connection(&mut app, "evil", "-oProxyCommand=x", "pw");
        assert!(matches!(app.screen, Screen::ConnectionForm(_)));
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::ConnectionForm(_)));
        // Сохранение из вопроса о выходе с ошибкой возвращает в форму.
        type_str(&mut app, "qw");
        assert!(matches!(
            &app.screen,
            Screen::ConnectionForm(s) if !s.confirm_exit && s.password.value() == "pw"
        ));
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        type_str(&mut app, "qq");
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert!(app.connections.is_empty());
    }

    #[test]
    fn form_exit_and_save_keys() {
        fn confirming(app: &App) -> bool {
            matches!(&app.screen, Screen::ConnectionForm(s) if s.confirm_exit)
        }
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        let mut app = unlocked();
        add_connection(&mut app, "db", "db.example.com", "s3cr3t");

        // Без изменений Esc и q закрывают форму сразу.
        for code in [KeyCode::Esc, KeyCode::Char('q')] {
            press(&mut app, KeyCode::Char('i'));
            press(&mut app, code);
            assert!(matches!(app.screen, Screen::ConnectionList));
        }

        // Esc сбрасывает незавершённую команду, а не закрывает форму.
        type_str(&mut app, "id");
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::ConnectionForm(_)));

        // С изменениями — вопрос; Esc в нём возвращает к редактированию.
        type_str(&mut app, "x");
        press(&mut app, KeyCode::Esc);
        assert!(confirming(&app));
        type_str(&mut app, ":");
        assert!(app.command.is_none());
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::ConnectionForm(_)) && !confirming(&app));
        type_str(&mut app, "qq");
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert_eq!(app.connections[0].meta.name, "db");

        type_str(&mut app, "iA1");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "qw");
        assert_eq!(app.connections[0].meta.name, "db1");

        // `w` сохраняет, `dw` остаётся оператором.
        type_str(&mut app, "i0dwinew");
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::ConnectionForm(_)));
        type_str(&mut app, "w");
        assert!(matches!(app.screen, Screen::ConnectionForm(_)));
        assert_eq!(app.connections[0].meta.name, "new");
        // После `w` несохранённых изменений нет: `q` закрывает форму без вопроса.
        type_str(&mut app, "q");
        assert!(matches!(app.screen, Screen::ConnectionList));

        // Ctrl+S работает и в INSERT.
        type_str(&mut app, "iA2");
        let msg = app.handle_key(ctrl_s).unwrap();
        app.update(msg);
        assert!(matches!(&app.screen, Screen::ConnectionForm(s) if s.mode == Mode::Insert));
        assert_eq!(app.connections[0].meta.name, "new2");
        // Повторное сохранение не теряет пароль.
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "wq");
        assert!(matches!(app.screen, Screen::ConnectionList));
        let id = app.connections[0].id.clone();
        let secret = app.load_secret(&id).unwrap().unwrap();
        assert_eq!(secret.password.as_deref(), Some("s3cr3t"));

        // Новое подключение при повторном сохранении не дублируется.
        type_str(&mut app, "afresh");
        press(&mut app, KeyCode::Tab);
        type_str(&mut app, "h.example.com");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "wxwq");
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert_eq!(app.connections.len(), 2);
    }

    #[test]
    fn form_vim_modes_and_commands() {
        let mut app = unlocked();
        // `a` открывает форму сразу в INSERT.
        type_str(&mut app, "adb old");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "bcwnew");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "jihost:1");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "hD:wq");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert_eq!(app.connections[0].meta.name, "db new");
        assert_eq!(app.connections[0].meta.host, "host");

        // `:q!` закрывает форму без сохранения, а в списке выходит из программы.
        type_str(&mut app, "iddix:q");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, ":q");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(&app.screen, Screen::ConnectionForm(s) if s.confirm_exit));
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, ":q!");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert_eq!(app.connections[0].meta.name, "db new");
        type_str(&mut app, ":nope");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        type_str(&mut app, ":q");
        press(&mut app, KeyCode::Enter);
        assert!(app.should_quit);
    }

    #[test]
    fn form_text_objects_and_visual() {
        fn name(app: &App) -> &str {
            match &app.screen {
                Screen::ConnectionForm(s) => s.name.value(),
                _ => panic!("форма закрыта"),
            }
        }
        fn mode(app: &App) -> Mode {
            match &app.screen {
                Screen::ConnectionForm(s) => s.mode,
                _ => panic!("форма закрыта"),
            }
        }
        let mut app = unlocked();
        add_connection(&mut app, "foo barBaz", "h.example.com", "x");
        type_str(&mut app, "i0");

        // `ciw` меняет слово и не сохраняет форму.
        type_str(&mut app, "ciwnew");
        assert_eq!(name(&app), "new barBaz");
        assert_eq!(app.connections[0].meta.name, "foo barBaz");
        press(&mut app, KeyCode::Esc);

        // `ci<Space>w` меняет только часть camelCase.
        type_str(&mut app, "$ci wQux");
        assert_eq!(name(&app), "new barQux");
        press(&mut app, KeyCode::Esc);

        // Неизвестный объект и Esc сбрасывают команду целиком.
        type_str(&mut app, "ciz");
        type_str(&mut app, "di ");
        press(&mut app, KeyCode::Esc);
        assert_eq!(name(&app), "new barQux");
        assert_eq!(mode(&app), Mode::Normal);

        // В VISUAL `w` — движение, а не сохранение.
        type_str(&mut app, "0vwhc");
        assert_eq!(mode(&app), Mode::Insert);
        assert_eq!(name(&app), "barQux");
        assert_eq!(app.connections[0].meta.name, "foo barBaz");
        press(&mut app, KeyCode::Esc);

        type_str(&mut app, "vi wd");
        assert_eq!(name(&app), "Qux");
        type_str(&mut app, "0lvlohd");
        assert_eq!(name(&app), "");
        type_str(&mut app, "viwd");
        assert_eq!(name(&app), "");

        // Esc выходит из VISUAL, форма остаётся открытой.
        type_str(&mut app, "v");
        press(&mut app, KeyCode::Esc);
        assert_eq!(mode(&app), Mode::Normal);
        // Переход на другое поле тоже снимает выделение.
        type_str(&mut app, "vj");
        assert_eq!(mode(&app), Mode::Normal);
    }

    #[test]
    fn list_vim_motions() {
        let mut app = unlocked();
        for name in ["a", "b", "c"] {
            add_connection(&mut app, name, "h.example.com", "x");
        }
        type_str(&mut app, "gg");
        assert_eq!(app.list.selected, 0);
        type_str(&mut app, "G");
        assert_eq!(app.list.selected, 2);
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.list.selected, 0);
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(app.list.selected, 2);
        assert!(matches!(app.screen, Screen::ConnectionList));
    }

    #[test]
    fn connect_returns_request_with_secret() {
        let mut app = unlocked();
        add_connection(&mut app, "db", "db.example.com", "s3cr3t");
        let req = press(&mut app, KeyCode::Enter).unwrap();
        assert_eq!(req.meta.host, "db.example.com");
        assert_eq!(
            req.secret.as_ref().and_then(|s| s.password.as_deref()),
            Some("s3cr3t")
        );
    }

    #[test]
    fn c_connects_in_both_layouts() {
        let mut app = unlocked();
        assert!(press(&mut app, KeyCode::Char('c')).is_none());
        add_connection(&mut app, "db", "db.example.com", "x");
        for c in ['c', 'с'] {
            let req = press(&mut app, KeyCode::Char(c)).unwrap();
            assert_eq!(req.meta.host, "db.example.com");
        }
        // В поиске это обычные буквы.
        press(&mut app, KeyCode::Char('/'));
        type_str(&mut app, "cс.");
        assert_eq!(app.list.filter.value(), "cс.");
    }

    #[test]
    fn commands_work_in_russian_layout() {
        let mut app = unlocked();
        type_str(&mut app, "ф"); // a: новое подключение
        type_str(&mut app, "Сервер");
        press(&mut app, KeyCode::Tab);
        type_str(&mut app, "db.example.com");
        app.handle_key(KeyEvent::new(KeyCode::Char('ы'), KeyModifiers::CONTROL))
            .map(|msg| app.update(msg))
            .unwrap();
        assert_eq!(app.connections.len(), 1);
        assert_eq!(app.connections[0].meta.name, "Сервер");

        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "ппвв"); // gg, dd: очистить имя
        type_str(&mut app, "шБаза"); // i и текст
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "Жцй"); // :wq
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen, Screen::ConnectionList));
        assert_eq!(app.connections[0].meta.name, "База");

        press(&mut app, KeyCode::Char('.')); // поиск
        type_str(&mut app, "баз");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.list.visible(&app.connections).len(), 1);

        type_str(&mut app, "вв"); // dd
        assert!(matches!(app.screen, Screen::ConfirmDelete(_)));
        type_str(&mut app, "й"); // q
        assert!(matches!(app.screen, Screen::ConnectionList));

        type_str(&mut app, "Д"); // L
        assert!(matches!(app.screen, Screen::Unlock(_)));
        type_str(&mut app, "пароль");
        let Screen::Unlock(state) = &app.screen else {
            unreachable!()
        };
        assert_eq!(state.password.value(), "пароль");
        press(&mut app, KeyCode::Esc);
        type_str(&mut app, "й"); // q
        assert!(app.should_quit);
    }

    #[test]
    fn search_filters_list() {
        let mut app = unlocked();
        add_connection(&mut app, "alpha", "a.example.com", "x");
        add_connection(&mut app, "beta", "b.example.com", "x");
        press(&mut app, KeyCode::Char('/'));
        type_str(&mut app, "bet");
        press(&mut app, KeyCode::Enter);
        let visible = app.list.visible(&app.connections);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].meta.name, "beta");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.list.visible(&app.connections).len(), 2);
    }

    #[test]
    fn lock_and_unlock() {
        let mut app = unlocked();
        add_connection(&mut app, "db", "db.example.com", "x");
        press(&mut app, KeyCode::Char('L'));
        assert!(app.session.is_none());
        assert!(app.connections.is_empty());
        assert!(matches!(&app.screen, Screen::Unlock(s) if s.profile == "work"));

        type_str(&mut app, "wrong");
        press(&mut app, KeyCode::Enter);
        assert!(app.session.is_none());
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));

        type_str(&mut app, "pw");
        press(&mut app, KeyCode::Enter);
        assert!(app.session.is_some());
        assert_eq!(app.connections.len(), 1);
    }

    #[test]
    fn profile_select_flow() {
        let db = Db::open_in_memory().unwrap();
        vault::create_profile(&db, "home", &SecretString::from("pw"), &TEST_KDF).unwrap();
        vault::create_profile(&db, "work", &SecretString::from("pw2"), &TEST_KDF).unwrap();
        let mut app = App::new(db).unwrap();
        assert!(matches!(&app.screen, Screen::ProfileSelect(s) if s.profiles == ["home", "work"]));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(&app.screen, Screen::Unlock(s) if s.profile == "work"));
        type_str(&mut app, "pw2");
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.session.as_ref().map(Session::profile_name),
            Some("work")
        );
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn auto_lock_after_idle() {
        let mut app = unlocked();
        let start = Instant::now();
        app.touch(start);
        app.tick(start + AUTO_LOCK - Duration::from_secs(1));
        assert!(app.session.is_some());
        app.tick(start + AUTO_LOCK);
        assert!(app.session.is_none());
        assert!(matches!(app.screen, Screen::Unlock(_)));
    }

    #[test]
    fn unlock_defers_heavy_work() {
        let db = Db::open_in_memory().unwrap();
        vault::create_profile(&db, "work", &SecretString::from("pw"), &TEST_KDF).unwrap();
        let mut app = App::new(db).unwrap();
        press(&mut app, KeyCode::Enter);
        type_str(&mut app, "pw");
        let msg = app.handle_key(key(KeyCode::Enter)).unwrap();
        let action = app.update(msg);
        assert!(matches!(action, Some(Action::Defer(Message::Unlock(_)))));
        assert!(app.busy);
        // Пока идёт Argon2, клавиши игнорируются.
        assert!(app.handle_key(key(KeyCode::Char('x'))).is_none());
    }
}
