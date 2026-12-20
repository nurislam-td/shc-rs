//! Содержимое зашифрованных блобов подключения.

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionMeta {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthKind,
    pub tags: Vec<String>,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthKind {
    /// Пароль хранится в `secret_blob`.
    Password,
    /// Ключ на диске; passphrase (если есть) хранится в `secret_blob`.
    KeyFile { path: String },
    /// ssh-agent, `secret_blob = NULL`.
    Agent,
}

impl AuthKind {
    pub fn label(&self) -> &'static str {
        match self {
            AuthKind::Password => "пароль",
            AuthKind::KeyFile { .. } => "ключ",
            AuthKind::Agent => "агент",
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ConnectionSecret {
    pub password: Option<String>,
    pub key_passphrase: Option<String>,
}

impl ConnectionSecret {
    pub fn is_empty(&self) -> bool {
        self.password.is_none() && self.key_passphrase.is_none()
    }
}

impl std::fmt::Debug for ConnectionSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectionSecret { .. }")
    }
}
