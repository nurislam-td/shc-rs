//! Связывает `crypto` и `storage`: профили, сессии и зашифрованные подключения.

use std::time::{SystemTime, UNIX_EPOCH};

use secrecy::SecretString;
use zeroize::Zeroizing;

use crate::{
    crypto::{self, CryptoError, KdfParams, Key},
    model::{ConnectionMeta, ConnectionSecret},
    storage::{Db, ProfileKey, ProfileRow, StorageError},
};

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("ошибка сериализации: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("неверный мастер-пароль")]
    WrongPassword,
    #[error("профиль не найден")]
    ProfileNotFound,
    #[error("имя профиля не может быть пустым")]
    EmptyProfileName,
    #[error("мастер-пароль не может быть пустым")]
    EmptyPassword,
    #[error("некорректные параметры KDF в БД")]
    BadKdfParams,
}

pub type Result<T> = std::result::Result<T, VaultError>;

/// Открытое хранилище профиля. DEK затирается при drop.
#[derive(Debug)]
pub struct Session {
    profile_id: String,
    profile_name: String,
    kdf: KdfParams,
    dek: Key,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionEntry {
    pub id: String,
    pub meta: ConnectionMeta,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn new_connection_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn is_empty_password(password: &SecretString) -> bool {
    use secrecy::ExposeSecret;
    password.expose_secret().is_empty()
}

fn make_profile_key(
    password: &SecretString,
    kdf: &KdfParams,
    dek: &Key,
    profile_id: &str,
) -> Result<ProfileKey> {
    let salt = crypto::generate_salt()?;
    let kek = crypto::derive_kek(password, &salt, kdf)?;
    let wrapped_dek = crypto::wrap_dek(&kek, dek, profile_id)?;
    Ok(ProfileKey {
        kdf_salt: salt.to_vec(),
        kdf_m_cost: kdf.m_cost,
        kdf_t_cost: kdf.t_cost,
        kdf_p_cost: kdf.p_cost,
        wrapped_dek,
    })
}

pub fn create_profile(
    db: &Db,
    name: &str,
    password: &SecretString,
    kdf: &KdfParams,
) -> Result<Session> {
    let name = name.trim();
    if name.is_empty() {
        return Err(VaultError::EmptyProfileName);
    }
    if is_empty_password(password) {
        return Err(VaultError::EmptyPassword);
    }
    let profile_id = uuid::Uuid::new_v4().to_string();
    let dek = Key::generate()?;
    let key = make_profile_key(password, kdf, &dek, &profile_id)?;
    db.insert_profile(&ProfileRow {
        id: profile_id.clone(),
        name: name.to_owned(),
        key,
        created_at: now(),
    })?;
    Ok(Session {
        profile_id,
        profile_name: name.to_owned(),
        kdf: *kdf,
        dek,
    })
}

pub fn unlock(db: &Db, name: &str, password: &SecretString) -> Result<Session> {
    let row = db
        .get_profile_by_name(name)?
        .ok_or(VaultError::ProfileNotFound)?;
    let kdf = KdfParams {
        m_cost: row.key.kdf_m_cost,
        t_cost: row.key.kdf_t_cost,
        p_cost: row.key.kdf_p_cost,
    };
    let kek = crypto::derive_kek(password, &row.key.kdf_salt, &kdf).map_err(|e| match e {
        CryptoError::Kdf(_) => VaultError::BadKdfParams,
        other => other.into(),
    })?;
    let dek = crypto::unwrap_dek(&kek, &row.key.wrapped_dek, &row.id).map_err(|e| match e {
        CryptoError::Decrypt => VaultError::WrongPassword,
        other => other.into(),
    })?;
    Ok(Session {
        profile_id: row.id,
        profile_name: row.name,
        kdf,
        dek,
    })
}

impl Session {
    pub fn profile_name(&self) -> &str {
        &self.profile_name
    }

    pub fn list_connections(&self, db: &Db) -> Result<Vec<ConnectionEntry>> {
        db.list_connection_metas(&self.profile_id)?
            .into_iter()
            .map(|stored| {
                let plain = crypto::open(
                    &self.dek,
                    &stored.meta_blob,
                    crypto::meta_aad(&stored.id).as_bytes(),
                )?;
                let meta: ConnectionMeta = serde_json::from_slice(&plain)?;
                Ok(ConnectionEntry {
                    id: stored.id,
                    meta,
                })
            })
            .collect()
    }

    /// Сохраняет подключение. Пустой секрет хранится как `NULL`.
    pub fn save_connection(
        &self,
        db: &Db,
        id: &str,
        meta: &ConnectionMeta,
        secret: Option<&ConnectionSecret>,
    ) -> Result<()> {
        let meta_json = Zeroizing::new(serde_json::to_vec(meta)?);
        let meta_blob = crypto::seal(&self.dek, &meta_json, crypto::meta_aad(id).as_bytes())?;
        let secret_blob = match secret.filter(|s| !s.is_empty()) {
            Some(secret) => {
                let json = Zeroizing::new(serde_json::to_vec(secret)?);
                Some(crypto::seal(
                    &self.dek,
                    &json,
                    crypto::secret_aad(id).as_bytes(),
                )?)
            }
            None => None,
        };
        db.upsert_connection(
            &self.profile_id,
            id,
            &meta_blob,
            secret_blob.as_deref(),
            now(),
        )?;
        Ok(())
    }

    pub fn load_secret(&self, db: &Db, id: &str) -> Result<Option<ConnectionSecret>> {
        let Some(blob) = db.get_secret_blob(id, &self.profile_id)? else {
            return Ok(None);
        };
        let plain = crypto::open(&self.dek, &blob, crypto::secret_aad(id).as_bytes())?;
        Ok(Some(serde_json::from_slice(&plain)?))
    }

    pub fn delete_connection(&self, db: &Db, id: &str) -> Result<()> {
        if db.delete_connection(id, &self.profile_id)? {
            Ok(())
        } else {
            Err(StorageError::ConnectionNotFound.into())
        }
    }

    /// Новый salt и KEK, перезапись только `wrapped_dek`.
    #[allow(dead_code)] // экран смены пароля — этап 6
    pub fn change_password(&self, db: &Db, new_password: &SecretString) -> Result<()> {
        if is_empty_password(new_password) {
            return Err(VaultError::EmptyPassword);
        }
        let key = make_profile_key(new_password, &self.kdf, &self.dek, &self.profile_id)?;
        db.update_profile_key(&self.profile_id, &key)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{crypto::TEST_KDF, model::AuthKind};

    fn pw(s: &str) -> SecretString {
        SecretString::from(s)
    }

    fn meta(name: &str) -> ConnectionMeta {
        ConnectionMeta {
            name: name.into(),
            host: format!("{name}.example.com"),
            port: 22,
            username: "root".into(),
            auth: AuthKind::Password,
            tags: vec!["prod".into()],
            notes: String::new(),
        }
    }

    fn secret(p: &str) -> ConnectionSecret {
        ConnectionSecret {
            password: Some(p.into()),
            key_passphrase: None,
        }
    }

    #[test]
    fn create_then_unlock() {
        let db = Db::open_in_memory().unwrap();
        create_profile(&db, "work", &pw("hunter2"), &TEST_KDF).unwrap();
        let s = unlock(&db, "work", &pw("hunter2")).unwrap();
        assert_eq!(s.profile_name(), "work");
        assert!(matches!(
            unlock(&db, "work", &pw("wrong")),
            Err(VaultError::WrongPassword)
        ));
        assert!(matches!(
            unlock(&db, "nope", &pw("hunter2")),
            Err(VaultError::ProfileNotFound)
        ));
    }

    #[test]
    fn create_validates_input() {
        let db = Db::open_in_memory().unwrap();
        assert!(matches!(
            create_profile(&db, "  ", &pw("x"), &TEST_KDF),
            Err(VaultError::EmptyProfileName)
        ));
        assert!(matches!(
            create_profile(&db, "work", &pw(""), &TEST_KDF),
            Err(VaultError::EmptyPassword)
        ));
        create_profile(&db, "work", &pw("x"), &TEST_KDF).unwrap();
        assert!(matches!(
            create_profile(&db, "work", &pw("x"), &TEST_KDF),
            Err(VaultError::Storage(StorageError::ProfileExists(_)))
        ));
    }

    #[test]
    fn save_list_load() {
        let db = Db::open_in_memory().unwrap();
        let s = create_profile(&db, "work", &pw("pw"), &TEST_KDF).unwrap();
        s.save_connection(&db, "c1", &meta("a"), Some(&secret("s3cr3t")))
            .unwrap();
        s.save_connection(&db, "c2", &meta("b"), None).unwrap();

        let list = s.list_connections(&db).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].meta, meta("a"));
        assert_eq!(s.load_secret(&db, "c1").unwrap(), Some(secret("s3cr3t")));
        assert_eq!(s.load_secret(&db, "c2").unwrap(), None);

        let s2 = unlock(&db, "work", &pw("pw")).unwrap();
        assert_eq!(s2.list_connections(&db).unwrap(), list);

        s.delete_connection(&db, "c1").unwrap();
        assert_eq!(s.list_connections(&db).unwrap().len(), 1);
    }

    #[test]
    fn change_password() {
        let db = Db::open_in_memory().unwrap();
        let s = create_profile(&db, "work", &pw("old"), &TEST_KDF).unwrap();
        s.save_connection(&db, "c1", &meta("a"), Some(&secret("x")))
            .unwrap();
        s.change_password(&db, &pw("new")).unwrap();

        assert!(matches!(
            unlock(&db, "work", &pw("old")),
            Err(VaultError::WrongPassword)
        ));
        let s = unlock(&db, "work", &pw("new")).unwrap();
        assert_eq!(s.list_connections(&db).unwrap()[0].meta, meta("a"));
        assert_eq!(s.load_secret(&db, "c1").unwrap(), Some(secret("x")));
    }

    #[test]
    fn swapped_meta_blobs_fail_aad_check() {
        let db = Db::open_in_memory().unwrap();
        let s = create_profile(&db, "work", &pw("pw"), &TEST_KDF).unwrap();
        s.save_connection(&db, "c1", &meta("a"), None).unwrap();
        s.save_connection(&db, "c2", &meta("b"), None).unwrap();

        db.raw()
            .execute_batch(
                "UPDATE connection SET meta_blob = (
                     SELECT meta_blob FROM connection AS o WHERE o.id != connection.id
                 )",
            )
            .unwrap();
        assert!(matches!(
            s.list_connections(&db),
            Err(VaultError::Crypto(CryptoError::Decrypt))
        ));
    }

    #[test]
    fn profiles_are_isolated() {
        let db = Db::open_in_memory().unwrap();
        let a = create_profile(&db, "a", &pw("pw"), &TEST_KDF).unwrap();
        let b = create_profile(&db, "b", &pw("pw"), &TEST_KDF).unwrap();
        a.save_connection(&db, "c1", &meta("a"), Some(&secret("x")))
            .unwrap();

        assert!(b.list_connections(&db).unwrap().is_empty());
        assert!(b.load_secret(&db, "c1").is_err());
        assert!(b.delete_connection(&db, "c1").is_err());
        assert!(b.save_connection(&db, "c1", &meta("evil"), None).is_err());
        assert_eq!(a.list_connections(&db).unwrap()[0].meta, meta("a"));
    }
}
