//! Запуск системного `ssh` и askpass-режим, через который ему передаётся пароль.

use std::{
    io::Write,
    path::Path,
    process::{Child, Command, ExitCode, ExitStatus},
};

use crate::model::{AuthKind, ConnectionMeta, ConnectionSecret};

const ENV_ASKPASS: &str = "SHC_ASKPASS";
const ENV_SECRET: &str = "SHC_ASKPASS_SECRET";
const MIN_RECOMMENDED: (u32, u32) = (8, 4);

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("не удалось запустить ssh: {0}")]
    Io(#[from] std::io::Error),
}

pub fn is_askpass_mode() -> bool {
    std::env::var_os(ENV_ASKPASS).is_some()
}

/// Точка входа, когда `ssh` вызывает этот же бинарник как `SSH_ASKPASS`.
/// Отвечает только на запрос пароля или passphrase; на всё остальное — код 1.
pub fn askpass_main() -> ExitCode {
    let prompt = std::env::args().nth(1).unwrap_or_default();
    if !is_secret_prompt(&prompt) {
        return ExitCode::FAILURE;
    }
    let Some(secret) = std::env::var_os(ENV_SECRET) else {
        return ExitCode::FAILURE;
    };
    let mut out = std::io::stdout().lock();
    let written = out
        .write_all(secret.as_encoded_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn is_secret_prompt(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    p.contains("password") || p.contains("passphrase")
}

/// Проверяет поля, которые попадут в аргументы `ssh`.
pub fn validate(meta: &ConnectionMeta) -> Result<(), SshError> {
    if meta.host.trim().is_empty() {
        return Err(SshError::Invalid("хост не может быть пустым"));
    }
    if meta.host.starts_with('-') {
        return Err(SshError::Invalid("хост не может начинаться с «-»"));
    }
    if meta.host.chars().any(char::is_whitespace) {
        return Err(SshError::Invalid("хост не может содержать пробелы"));
    }
    if meta.username.trim().is_empty() {
        return Err(SshError::Invalid("пользователь не может быть пустым"));
    }
    if meta.username.starts_with('-') {
        return Err(SshError::Invalid("пользователь не может начинаться с «-»"));
    }
    if meta.port == 0 {
        return Err(SshError::Invalid("порт должен быть от 1 до 65535"));
    }
    if let AuthKind::KeyFile { path } = &meta.auth
        && path.trim().is_empty()
    {
        return Err(SshError::Invalid("укажите путь к ключу"));
    }
    Ok(())
}

/// Секрет, который нужно отдать через askpass для данного типа аутентификации.
fn askpass_secret<'a>(
    meta: &ConnectionMeta,
    secret: Option<&'a ConnectionSecret>,
) -> Option<&'a str> {
    let secret = secret?;
    let value = match meta.auth {
        AuthKind::Password => secret.password.as_deref(),
        AuthKind::KeyFile { .. } => secret.key_passphrase.as_deref(),
        AuthKind::Agent => None,
    };
    value.filter(|v| !v.is_empty())
}

pub fn build_command(meta: &ConnectionMeta, secret: Option<&str>, askpass_exe: &Path) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.arg("-p")
        .arg(meta.port.to_string())
        .arg("-l")
        .arg(&meta.username);
    if let AuthKind::KeyFile { path } = &meta.auth {
        cmd.arg("-i").arg(path);
    }
    cmd.arg("-o").arg("StrictHostKeyChecking=accept-new");
    // При обрыве связи ssh завершится сам примерно через 45 секунд, а не зависнет.
    cmd.arg("-o").arg("ServerAliveInterval=15");
    cmd.arg("-o").arg("ServerAliveCountMax=3");
    if let Some(secret) = secret {
        cmd.arg("-o").arg("NumberOfPasswordPrompts=1");
        cmd.env("SSH_ASKPASS", askpass_exe)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(ENV_ASKPASS, "1")
            .env(ENV_SECRET, secret);
    }
    cmd.arg("--").arg(&meta.host);
    cmd
}

/// Запускает `ssh` в текущем терминале и ждёт его завершения.
pub fn connect(
    meta: &ConnectionMeta,
    secret: Option<&ConnectionSecret>,
) -> Result<ExitStatus, SshError> {
    validate(meta)?;
    let exe = std::env::current_exe()?;
    let mut cmd = build_command(meta, askpass_secret(meta, secret), &exe);
    Ok(spawn(&mut cmd)?.wait()?)
}

#[cfg(not(windows))]
fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    cmd.spawn()
}

/// Запускает процесс, для которого Windows не создаёт отчёт о падении.
///
/// `ssh.exe` часто падает уже после закрытия соединения
/// (<https://github.com/PowerShell/Win32-OpenSSH/issues/1899>). Пока `WerFault.exe` снимает
/// дамп, процесс не завершается, и shc десятки секунд не может вернуться к списку.
#[cfg(windows)]
fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        GetErrorMode, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    // SAFETY: функции только читают и меняют флаги текущего процесса.
    let previous = unsafe { SetErrorMode(GetErrorMode() | SEM_NOGPFAULTERRORBOX) };
    // Режим наследуется при создании процесса, поэтому после запуска его можно вернуть.
    let child = cmd.spawn();
    // SAFETY: см. выше.
    unsafe { SetErrorMode(previous) };
    child
}

/// `ssh.exe` упал с ошибкой доступа к памяти, см. `spawn`.
pub fn is_crashed(status: ExitStatus) -> bool {
    #[cfg(windows)]
    {
        const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
        status.code() == Some(STATUS_ACCESS_VIOLATION as i32)
    }
    #[cfg(not(windows))]
    {
        let _ = status;
        false
    }
}

/// `ssh` завершён через Ctrl+C. После входа Ctrl+C уходит на сервер, поэтому это
/// отмена ещё не установленного подключения.
pub fn is_interrupted(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        const SIGINT: i32 = 2;
        status.signal() == Some(SIGINT)
    }
    #[cfg(windows)]
    {
        const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;
        status.code() == Some(STATUS_CONTROL_C_EXIT as i32)
    }
}

/// Разбирает вывод `ssh -V`, например `OpenSSH_9.6p1, OpenSSL 3.0` или
/// `OpenSSH_for_Windows_8.6p1, LibreSSL 3.4.3`.
pub fn parse_ssh_version(output: &str) -> Option<(u32, u32)> {
    let rest = &output[output.find("OpenSSH")?..];
    let start = rest.find(|c: char| c.is_ascii_digit())?;
    let mut parts = rest[start..].split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Возвращает предупреждение, если `ssh` не найден или слишком старый.
pub fn check_ssh_version() -> Option<String> {
    let output = match Command::new("ssh").arg("-V").output() {
        Ok(o) => o,
        Err(_) => return Some("ssh не найден в PATH".into()),
    };
    // `ssh -V` печатает версию в stderr.
    let text = String::from_utf8_lossy(&output.stderr);
    match parse_ssh_version(&text) {
        Some(v) if v < MIN_RECOMMENDED => Some(format!(
            "OpenSSH {}.{} старше 8.4: вход по паролю может не работать",
            v.0, v.1
        )),
        Some(_) => None,
        None => Some("не удалось определить версию ssh".into()),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    fn meta(auth: AuthKind) -> ConnectionMeta {
        ConnectionMeta {
            name: "srv".into(),
            host: "example.com".into(),
            port: 2222,
            username: "alice".into(),
            auth,
            tags: vec![],
            notes: String::new(),
        }
    }

    fn args(cmd: &Command) -> Vec<&str> {
        cmd.get_args().filter_map(OsStr::to_str).collect()
    }

    fn env<'a>(cmd: &'a Command, key: &str) -> Option<&'a str> {
        cmd.get_envs()
            .find(|(k, _)| *k == OsStr::new(key))
            .and_then(|(_, v)| v)
            .and_then(OsStr::to_str)
    }

    #[test]
    fn agent_command() {
        let cmd = build_command(&meta(AuthKind::Agent), None, Path::new("/bin/shc"));
        assert_eq!(cmd.get_program(), "ssh");
        assert_eq!(
            args(&cmd),
            [
                "-p",
                "2222",
                "-l",
                "alice",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "--",
                "example.com"
            ]
        );
        assert_eq!(cmd.get_envs().count(), 0);
    }

    #[test]
    fn password_command_uses_askpass() {
        let cmd = build_command(&meta(AuthKind::Password), Some("pw"), Path::new("/bin/shc"));
        let a = args(&cmd);
        assert!(
            a.windows(2)
                .any(|w| w == ["-o", "NumberOfPasswordPrompts=1"])
        );
        assert_eq!(a.last(), Some(&"example.com"));
        assert_eq!(env(&cmd, "SSH_ASKPASS"), Some("/bin/shc"));
        assert_eq!(env(&cmd, "SSH_ASKPASS_REQUIRE"), Some("force"));
        assert_eq!(env(&cmd, ENV_ASKPASS), Some("1"));
        assert_eq!(env(&cmd, ENV_SECRET), Some("pw"));
    }

    #[test]
    fn key_file_command() {
        let m = meta(AuthKind::KeyFile {
            path: "~/.ssh/id_ed25519".into(),
        });
        let cmd = build_command(&m, None, Path::new("/bin/shc"));
        assert!(
            args(&cmd)
                .windows(2)
                .any(|w| w == ["-i", "~/.ssh/id_ed25519"])
        );
        assert!(env(&cmd, "SSH_ASKPASS").is_none());
    }

    #[test]
    fn picks_secret_by_auth_kind() {
        let s = ConnectionSecret {
            password: Some("pw".into()),
            key_passphrase: Some("pp".into()),
        };
        assert_eq!(
            askpass_secret(&meta(AuthKind::Password), Some(&s)),
            Some("pw")
        );
        let key = meta(AuthKind::KeyFile { path: "k".into() });
        assert_eq!(askpass_secret(&key, Some(&s)), Some("pp"));
        assert_eq!(askpass_secret(&meta(AuthKind::Agent), Some(&s)), None);
        assert_eq!(askpass_secret(&meta(AuthKind::Password), None), None);
    }

    #[test]
    fn validation_rejects_option_injection() {
        let mut m = meta(AuthKind::Agent);
        assert!(validate(&m).is_ok());
        m.host = "-oProxyCommand=evil".into();
        assert!(validate(&m).is_err());
        m.host = "example.com".into();
        m.username = "-oProxyCommand=evil".into();
        assert!(validate(&m).is_err());
    }

    #[test]
    fn askpass_prompt_filter() {
        assert!(is_secret_prompt("alice@example.com's password: "));
        assert!(is_secret_prompt(
            "Enter passphrase for key '/home/a/.ssh/id':"
        ));
        assert!(!is_secret_prompt(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn detects_interrupt() {
        use std::os::unix::process::ExitStatusExt;
        assert!(is_interrupted(ExitStatus::from_raw(2)));
        assert!(!is_interrupted(ExitStatus::from_raw(15)));
        // Обычный выход с кодом 2.
        assert!(!is_interrupted(ExitStatus::from_raw(2 << 8)));
    }

    /// Не тест: падающий процесс для `crash_does_not_wait_for_report`.
    #[cfg(windows)]
    #[test]
    #[ignore = "намеренно падает"]
    fn crash_helper() {
        if std::env::var_os("SHC_TEST_CRASH").is_some() {
            // SAFETY: намеренное чтение по недоступному адресу.
            unsafe { std::ptr::without_provenance::<u8>(16).read_volatile() };
        }
    }

    #[cfg(windows)]
    #[test]
    fn crash_does_not_wait_for_report() {
        use windows_sys::Win32::System::Diagnostics::Debug::GetErrorMode;
        // SAFETY: функция только читает флаги процесса.
        let mode = || unsafe { GetErrorMode() };
        let before = mode();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--ignored", "--exact", "ssh::tests::crash_helper"])
            .env("SHC_TEST_CRASH", "1");
        let start = std::time::Instant::now();
        let status = spawn(&mut cmd).unwrap().wait().unwrap();
        println!("завершился за {:?}", start.elapsed());
        assert!(is_crashed(status), "{status}");
        assert_eq!(mode(), before);
    }

    #[test]
    fn parses_versions() {
        assert_eq!(
            parse_ssh_version("OpenSSH_9.6p1 Ubuntu-3ubuntu13, OpenSSL 3.0.13 30 Jan 2024"),
            Some((9, 6))
        );
        assert_eq!(
            parse_ssh_version("OpenSSH_for_Windows_8.6p1, LibreSSL 3.4.3"),
            Some((8, 6))
        );
        assert_eq!(
            parse_ssh_version("OpenSSH_10.0p2, OpenSSL 3.5"),
            Some((10, 0))
        );
        assert_eq!(parse_ssh_version("garbage"), None);
    }
}
