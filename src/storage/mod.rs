//! Хранение в SQLite. Модуль работает только с байтами и строками и ничего не знает
//! о шифровании.

mod connection;
mod profile;

use std::path::Path;

use rusqlite::Connection;
use rusqlite_migration::{M, Migrations};

pub use profile::{ProfileKey, ProfileRow};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("ошибка БД: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("ошибка миграции: {0}")]
    Migration(#[from] rusqlite_migration::Error),
    #[error("ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),
    #[error("не удалось определить папку данных")]
    NoDataDir,
    #[error("профиль «{0}» уже существует")]
    ProfileExists(String),
    #[error("подключение не найдено")]
    ConnectionNotFound,
}

pub type Result<T> = std::result::Result<T, StorageError>;

pub struct Db {
    conn: Connection,
}

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![M::up(include_str!("../../migrations/001_init.sql"))])
}

impl Db {
    /// Открывает БД в стандартной папке данных ОС.
    pub fn open_default() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("", "", "shc").ok_or(StorageError::NoDataDir)?;
        let dir = dirs.data_dir();
        std::fs::create_dir_all(dir)?;
        Self::open(&dir.join("shc.db"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        create_private_file(path)?;
        let conn = Connection::open(path)?;
        restrict_permissions(path)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        migrations().to_latest(&mut conn)?;
        Ok(Self { conn })
    }

    #[cfg(test)]
    pub fn raw(&self) -> &Connection {
        &self.conn
    }
}

/// Создаёт файл БД с правами 0600 до того, как его создаст SQLite.
#[cfg(unix)]
fn create_private_file(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if !path.exists() {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_private_file(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn profile(id: &str, name: &str) -> ProfileRow {
        ProfileRow {
            id: id.into(),
            name: name.into(),
            key: ProfileKey {
                kdf_salt: vec![1; 16],
                kdf_m_cost: 8,
                kdf_t_cost: 1,
                kdf_p_cost: 1,
                wrapped_dek: vec![2; 72],
            },
            created_at: 1,
        }
    }

    #[test]
    fn migrations_are_valid() {
        migrations().validate().unwrap();
    }

    #[test]
    fn profile_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        db.insert_profile(&profile("p1", "work")).unwrap();
        db.insert_profile(&profile("p2", "home")).unwrap();
        assert_eq!(db.list_profile_names().unwrap(), vec!["home", "work"]);
        let row = db.get_profile_by_name("work").unwrap().unwrap();
        assert_eq!(row, profile("p1", "work"));
        assert!(db.get_profile_by_name("nope").unwrap().is_none());

        let new_key = ProfileKey {
            kdf_salt: vec![9; 16],
            ..row.key.clone()
        };
        db.update_profile_key("p1", &new_key).unwrap();
        let row = db.get_profile_by_name("work").unwrap().unwrap();
        assert_eq!(row.key, new_key);
    }

    #[test]
    fn duplicate_profile_name_fails() {
        let db = Db::open_in_memory().unwrap();
        db.insert_profile(&profile("p1", "work")).unwrap();
        let err = db.insert_profile(&profile("p2", "work")).unwrap_err();
        assert!(matches!(err, StorageError::ProfileExists(name) if name == "work"));
    }

    #[test]
    fn connection_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        db.insert_profile(&profile("p1", "work")).unwrap();
        db.upsert_connection("p1", "c1", b"meta", Some(b"secret"), 10)
            .unwrap();
        db.upsert_connection("p1", "c2", b"meta2", None, 11)
            .unwrap();

        let metas = db.list_connection_metas("p1").unwrap();
        assert_eq!(metas.len(), 2);
        assert_eq!(metas[0].id, "c1");
        assert_eq!(metas[0].meta_blob, b"meta");
        assert_eq!(
            db.get_secret_blob("c1", "p1").unwrap().as_deref(),
            Some(&b"secret"[..])
        );
        assert_eq!(db.get_secret_blob("c2", "p1").unwrap(), None);

        db.upsert_connection("p1", "c1", b"meta-new", None, 12)
            .unwrap();
        let metas = db.list_connection_metas("p1").unwrap();
        assert_eq!(metas[0].meta_blob, b"meta-new");
        assert_eq!(db.get_secret_blob("c1", "p1").unwrap(), None);

        assert!(db.delete_connection("c1", "p1").unwrap());
        assert!(!db.delete_connection("c1", "p1").unwrap());
        assert_eq!(db.list_connection_metas("p1").unwrap().len(), 1);
    }

    #[test]
    fn deleting_profile_cascades() {
        let db = Db::open_in_memory().unwrap();
        db.insert_profile(&profile("p1", "work")).unwrap();
        db.upsert_connection("p1", "c1", b"meta", None, 10).unwrap();
        assert!(db.delete_profile("p1").unwrap());
        let count: i64 = db
            .raw()
            .query_row("SELECT COUNT(*) FROM connection", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn foreign_profile_cannot_touch_connections() {
        let db = Db::open_in_memory().unwrap();
        db.insert_profile(&profile("p1", "work")).unwrap();
        db.insert_profile(&profile("p2", "home")).unwrap();
        db.upsert_connection("p1", "c1", b"meta", Some(b"s"), 10)
            .unwrap();

        assert!(db.list_connection_metas("p2").unwrap().is_empty());
        assert!(matches!(
            db.get_secret_blob("c1", "p2"),
            Err(StorageError::ConnectionNotFound)
        ));
        assert!(!db.delete_connection("c1", "p2").unwrap());
        assert!(matches!(
            db.upsert_connection("p2", "c1", b"evil", None, 11),
            Err(StorageError::ConnectionNotFound)
        ));
        assert_eq!(
            db.list_connection_metas("p1").unwrap()[0].meta_blob,
            b"meta"
        );
    }

    #[test]
    fn file_db_has_private_permissions() {
        let dir = std::env::temp_dir().join(format!("shc-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shc.db");
        let db = Db::open(&path).unwrap();
        db.insert_profile(&profile("p1", "work")).unwrap();
        drop(db);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_profile_names().unwrap(), vec!["work"]);
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
