# shc — план разработки

Терминальное кросс-платформенное (Linux / macOS / Windows) приложение для хранения SSH-подключений.
Данные подключений хранятся локально в SQLite в зашифрованном виде и открываются мастер-паролем профиля.

Проект пишется **с нуля**: старый код (diesel, `src/*`, `migrations/`) удаляется на этапе 0.
Все архитектурные решения ниже уже приняты, их не нужно пересматривать без причины.

---

## 1. Принятые решения

| Слой | Выбор | Почему |
|---|---|---|
| Мастер-пароль → ключ | **Argon2id** (`argon2`, функция `hash_password_into`) | Медленный и требует много памяти, что делает перебор паролей дорогим. Стандарт RFC 9106 |
| Шифрование | **XChaCha20-Poly1305** (`chacha20poly1305`) | AEAD; 24-байтовый nonce, который безопасно генерировать случайно; работает на любом CPU без аппаратной поддержки |
| Секреты в памяти | `secrecy` + `zeroize` | Затирание при drop, секреты не попадают в `Debug` и логи |
| БД | `rusqlite` с фичей `bundled` + `rusqlite_migration` | SQLite вшит в бинарник, CLI для миграций не нужен, ORM для двух таблиц избыточен |
| Путь к БД | `directories` (`ProjectDirs::from("", "", "shc").data_dir()`) | Правильная папка данных на каждой ОС |
| Сериализация | `serde` + `serde_json` | Содержимое зашифрованных блобов |
| ID | `uuid` v4 | Генерируется до вставки, потому что нужен для AAD |
| TUI | `ratatui` + `crossterm` **через реэкспорт `ratatui::crossterm`** + `tui-input` | Отдельная зависимость `crossterm` может разойтись по версии |
| SSH | **Системный `ssh`**, пароль передаётся через `SSH_ASKPASS` | Не переписываем OpenSSH; `~/.ssh/config`, агент и known_hosts работают сразу |
| Ошибки | `thiserror` в модулях, `color-eyre` в `main` | — |

Зависимости добавлять через `cargo add`, чтобы получить актуальные версии. API `secrecy` менялся
между версиями (`SecretBox`, `SecretString`), поэтому сверяться с docs.rs той версии, которая установится.

---

## 2. Криптографическая схема

### Ключи (envelope encryption)

```
мастер-пароль + salt ──Argon2id──▶ KEK (32 байта, нигде не хранится)
                                    │
                                    ▼ open()
                     wrapped_dek ──▶ DEK (32 случайных байта, создаётся один раз на профиль)
                                    │
                                    ▼ seal() / open()
                         meta_blob / secret_blob подключений
```

- **DEK** генерируется при создании профиля и хранится в БД только в зашифрованном через KEK виде (`wrapped_dek`).
- **KEK** вычисляется из мастер-пароля при каждом входе и сразу затирается.
- **Проверка пароля:** если `wrapped_dek` не расшифровался (не сошёлся тег Poly1305), значит пароль неверный. Отдельный верификатор не нужен.
- **Смена мастер-пароля:** новый salt, новый KEK, перезапись одного `wrapped_dek`. Строки подключений не трогаются.
- **Параметры Argon2id по умолчанию:** `m_cost = 65536` (64 MiB), `t_cost = 3`, `p_cost = 1`, длина вывода 32. Параметры хранятся в БД для каждого профиля.

### Формат зашифрованного блоба (один на все случаи)

```
[version: u8 = 1][nonce: 24 байта][ciphertext + tag 16 байт]
```

- Минимальная длина 41 байт. Более короткий блоб даёт ошибку `Malformed`, а не панику.
- Неизвестная версия даёт ошибку `UnsupportedVersion`.
- Nonce новый случайный (`OsRng`) **на каждый вызов `seal`**, включая перезапись той же записи.

### AAD (привязка блоба к месту хранения)

| Блоб | AAD |
|---|---|
| `profile.wrapped_dek` | `shc/v1/profile/{profile_id}/dek` |
| `connection.meta_blob` | `shc/v1/connection/{connection_id}/meta` |
| `connection.secret_blob` | `shc/v1/connection/{connection_id}/secret` |

### Что открыто, а что зашифровано

- **Открыто:** имя профиля, параметры KDF, количество подключений, timestamps.
- **Зашифровано:** всё содержимое подключений, включая name, host, port и username.

---

## 3. Данные

### Схема БД (`migrations/001_init.sql`)

```sql
CREATE TABLE profile (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    kdf_salt    BLOB NOT NULL,
    kdf_m_cost  INTEGER NOT NULL,
    kdf_t_cost  INTEGER NOT NULL,
    kdf_p_cost  INTEGER NOT NULL,
    wrapped_dek BLOB NOT NULL,
    created_at  INTEGER NOT NULL
);

CREATE TABLE connection (
    id          TEXT PRIMARY KEY,
    profile_id  TEXT NOT NULL REFERENCES profile(id) ON DELETE CASCADE,
    meta_blob   BLOB NOT NULL,
    secret_blob BLOB,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE INDEX connection_profile_idx ON connection(profile_id);
```

PRAGMA при открытии: `foreign_keys = ON`, `journal_mode = WAL`, `secure_delete = ON`.
На Unix права на файл БД `0600`.

### Содержимое блобов

```rust
#[derive(Serialize, Deserialize, Clone)]
pub struct ConnectionMeta {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthKind,
    pub tags: Vec<String>,
    pub notes: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub enum AuthKind {
    Password,                  // пароль в secret_blob
    KeyFile { path: String },  // ключ на диске, passphrase (если есть) в secret_blob
    Agent,                     // ssh-agent, secret_blob = NULL
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ConnectionSecret {
    pub password: Option<String>,
    pub key_passphrase: Option<String>,
}
```

Хранение самого приватного ключа в БД (`StoredKey`) в MVP **не входит** (см. бэклог).

---

## 4. Структура проекта

```
src/
├── main.rs              # askpass-режим → иначе запуск TUI; color-eyre
├── crypto.rs            # Key, KdfParams, derive_kek, seal, open, wrap_dek, unwrap_dek
├── model.rs             # ConnectionMeta, ConnectionSecret, AuthKind
├── storage/             # только SQL, байты и строки; про шифрование не знает
│   ├── mod.rs           #   Db, open_default, open, open_in_memory (cfg(test)), миграции
│   ├── profile.rs
│   └── connection.rs
├── vault.rs             # Session { profile_id, dek } и операции над профилями и подключениями
├── ssh.rs               # connect(), askpass_main(), проверка версии ssh
└── tui/
    ├── mod.rs           # главный цикл
    ├── app.rs           # App, Screen, Message, update()
    ├── screens/         # у каждого экрана: State, handle_key() -> Option<Message>, view()
    └── widgets/         # password_input, status_bar
migrations/
└── 001_init.sql
```

**Правила слоёв:**
- `crypto` не знает про БД, `storage` не знает про шифрование, `vault` их связывает.
- TUI работает только через `vault` и никогда не видит блобов.
- Каждый SQL-запрос к `connection` фильтрует по `profile_id`.
- В не-тестовом коде нет `unwrap()` и `expect()`: везде `Result`.
- SQL только с параметрами (`?1`), никакого `format!` в запросах.

---

## 5. Этапы

Каждый этап заканчивается зелёными `cargo build`, `cargo clippy -- -D warnings` и `cargo test`.

### Этап 0. Расчистка

- [x] Удалить `src/*`, `migrations/*`, `diesel.toml`, локальную `shc.db`, diesel-цели в `makefile`.
- [x] В `Cargo.toml` удалить `diesel`, `aes-gcm`, отдельный `crossterm`, `serde_derive`.
- [x] Добавить зависимости из раздела 1 через `cargo add` (`serde` с фичей `derive`, `uuid` с `v4`, `rusqlite` с `bundled`).
- [x] Минимальный `main.rs`, который компилируется.

### Этап 1. `crypto.rs`

- [x] `Key` (обёртка над `SecretBox<[u8; 32]>`), `Key::generate()`.
- [x] `KdfParams` + `Default`, `generate_salt() -> [u8; 16]`.
- [x] `derive_kek(&SecretString, &[u8], &KdfParams) -> Result<Key>` (Argon2id v0x13).
- [x] `seal(&Key, plaintext, aad) -> Result<Vec<u8>>`, `open(&Key, blob, aad) -> Result<Zeroizing<Vec<u8>>>`.
- [x] `wrap_dek` / `unwrap_dek` с AAD из раздела 2.
- [x] `CryptoError` (thiserror): `Kdf`, `Encrypt`, `Decrypt`, `Malformed`, `UnsupportedVersion(u8)`.

**Тесты** (в тестах можно использовать лёгкие параметры KDF, например `m_cost = 8`, `t_cost = 1`, чтобы не тормозили):
- [x] seal → open возвращает исходные данные.
- [x] Два seal одних данных дают разные блобы (разные nonce).
- [x] open неверным ключом даёт `Decrypt`.
- [x] open с чужим AAD даёт `Decrypt`.
- [x] Изменённый байт в блобе даёт `Decrypt`.
- [x] Блоб короче 41 байта даёт `Malformed`, неизвестная версия даёт `UnsupportedVersion`.
- [x] derive_kek детерминирован при одинаковых пароле, salt и параметрах.
- [x] wrap → unwrap возвращает тот же DEK; unwrap с KEK от другого пароля даёт ошибку.

### Этап 2. `storage`

- [x] `Db::open_default()`, `Db::open(path)`, `Db::open_in_memory()` (тесты).
- [x] Миграции через `rusqlite_migration` + `include_str!`, PRAGMA, права `0600`.
- [x] Профили: `insert_profile`, `list_profile_names`, `get_profile_by_name`, `update_profile_key`, `delete_profile`.
- [x] Подключения: `upsert_connection`, `list_connection_metas(profile_id)`, `get_secret_blob(id, profile_id)`, `delete_connection(id, profile_id)`.
- [x] `StorageError` (thiserror).

**Тесты:**
- [x] `migrations().validate()`.
- [x] Вставка и чтение профиля и подключения.
- [x] Повторное имя профиля даёт ошибку.
- [x] Удаление профиля каскадно удаляет его подключения.
- [x] Чужой `profile_id` не видит и не удаляет чужие подключения.

### Этап 3. `vault.rs`

- [x] `create_profile(db, name, password) -> Result<Session>`.
- [x] `unlock(db, name, password) -> Result<Session>` (неверный пароль даёт `VaultError::WrongPassword`).
- [x] `Session::list_connections`, `save_connection(id, meta, secret)`, `load_secret(id)`, `delete_connection(id)`.
- [x] `Session::change_password(new_password)`.
- [x] `VaultError` (thiserror), оборачивает `CryptoError` и `StorageError`.

**Тесты:**
- [x] create → unlock тем же паролем проходит; другим паролем даёт `WrongPassword`.
- [x] save → list возвращает ту же мету; load_secret возвращает тот же секрет.
- [x] change_password: вход со старым паролем не проходит, с новым проходит, подключения читаются.
- [x] Перестановка `meta_blob` между двумя строками прямым SQL приводит к ошибке расшифровки (проверка AAD).
- [x] Два профиля не видят подключений друг друга.

### Этап 4. `ssh.rs`

- [x] `askpass_main()`: если env `SHC_ASKPASS` задан, отвечает **только** на prompt, содержащий `password` или `passphrase`, печатая `SHC_ASKPASS_SECRET`; на всё остальное `exit(1)`.
- [x] `main.rs` проверяет askpass-режим **первым делом**, до TUI и БД.
- [x] `connect(&ConnectionMeta, Option<&ConnectionSecret>) -> Result<ExitStatus>`:
  - `ssh -p <port> -l <user> [-i <path>] -o StrictHostKeyChecking=accept-new [-o NumberOfPasswordPrompts=1] -- <host>`;
  - если есть пароль или passphrase: env `SSH_ASKPASS=<current_exe>`, `SSH_ASKPASS_REQUIRE=force`, `SHC_ASKPASS=1`, `SHC_ASKPASS_SECRET=<секрет>`.
- [x] `check_ssh_version()`: разбор `ssh -V` (печатает в stderr), предупреждение при версии < 8.4.
- [x] Валидация в форме: host и username не начинаются с `-`.

**Тесты:** юнит-тесты на сборку аргументов `Command` и на разбор вывода `ssh -V`.
**Ручная проверка:** вход по паролю, по ключу с passphrase и через агент на реальном сервере
(например, локальном `sshd` в Docker). **Отдельно проверить на Windows**, что askpass работает со встроенным OpenSSH.

### Этап 5. TUI

Архитектура Elm: `handle_key` превращает клавишу в `Message`, `update` меняет состояние и вызывает vault, `view` только рисует.

- [x] Главный цикл: `event::poll(250ms)`, обрабатывать только `KeyEventKind::Press` (на Windows приходит и Release).
- [x] Экраны:
  - [x] **ProfileSelect**: список профилей; `j/k ↑↓`, `Enter`, `n` — новый, `q` — выход.
  - [x] **CreateProfile**: имя, пароль, повтор пароля; `Tab` между полями.
  - [x] **Unlock**: поле пароля с маской `•`; перед Argon2 отрисовать «Открываю…».
  - [x] **ConnectionList**: таблица name / user@host:port / теги; `/` — поиск; `Enter` / `c` — подключиться; `a` / `e` / `d`; `L` — заблокировать.
  - [x] **ConnectionForm**: поля меты, выбор `AuthKind`, пароль или путь к ключу; `Tab` / `Shift+Tab`, `Enter` — сохранить, `Esc` — отмена.
  - [x] **ConfirmDelete**: `Enter` — удалить, `q` / `Esc` — отмена.
- [x] Статус-строка с подсказками клавиш и сообщениями об ошибках.
- [x] Подключение: `ratatui::restore()` → `ssh::connect` → drop секрета → `ratatui::init()`. На Windows режимы консоли сохраняются до `ssh` и восстанавливаются после.
- [x] Автоблокировка по таймауту бездействия (например, 10 минут): `session = None` → экран Unlock.
- [x] Содержимое полей пароля после отправки забирать через `std::mem::take` в `SecretString`.

**Тесты:** `update()` на последовательностях `Message` без терминала; при желании снапшоты экранов через `TestBackend` + `insta`.

### Этап 6. Полировка

- [ ] Оценка силы пароля при создании профиля (`zxcvbn`), предупреждение для слабых.
- [ ] Экран смены мастер-пароля.
- [ ] CI (GitHub Actions): build + clippy + test на `ubuntu-latest`, `macos-latest`, `windows-latest`.
- [ ] README: установка, где лежит БД, предупреждение «забытый мастер-пароль не восстановить».

---

## 6. Бэклог (не в MVP)

- Хранение приватных ключей в БД (`AuthKind::StoredKey`) через временный ssh-agent или russh.
- Передача пароля в askpass через одноразовый локальный сокет вместо переменной окружения.
- Вопрос о новом host key через `/dev/tty` / `CONIN$` вместо `accept-new`.
- Импорт из `~/.ssh/config`; экспорт и импорт зашифрованного бэкапа.
- CLI без TUI: `shc list`, `shc connect <name>`.
- Встроенный клиент на `russh` (вкладки, несколько сессий в одном окне).

---

## 7. Модель угроз (кратко)

- **Защищаемся от:** кражи файла БД (бэкап, потерянный ноутбук, синхронизация в облако).
- **Не защищаемся от:** вредоносного кода под тем же пользователем ОС, пока хранилище открыто (он может читать память процесса и переменные окружения дочернего `ssh`).
- **Главное слабое место:** слабый мастер-пароль. Забытый мастер-пароль восстановить невозможно, и это by design.
