use rusqlite::{OptionalExtension, Row, params};

use super::{Db, Result, StorageError};

/// Параметры KDF и обёрнутый DEK профиля.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileKey {
    pub kdf_salt: Vec<u8>,
    pub kdf_m_cost: u32,
    pub kdf_t_cost: u32,
    pub kdf_p_cost: u32,
    pub wrapped_dek: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRow {
    pub id: String,
    pub name: String,
    pub key: ProfileKey,
    pub created_at: i64,
}

impl ProfileRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            name: row.get("name")?,
            key: ProfileKey {
                kdf_salt: row.get("kdf_salt")?,
                kdf_m_cost: row.get("kdf_m_cost")?,
                kdf_t_cost: row.get("kdf_t_cost")?,
                kdf_p_cost: row.get("kdf_p_cost")?,
                wrapped_dek: row.get("wrapped_dek")?,
            },
            created_at: row.get("created_at")?,
        })
    }
}

fn is_unique_violation(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(e, _)
            if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    )
}

impl Db {
    pub fn insert_profile(&self, profile: &ProfileRow) -> Result<()> {
        let k = &profile.key;
        self.conn
            .execute(
                "INSERT INTO profile
                 (id, name, kdf_salt, kdf_m_cost, kdf_t_cost, kdf_p_cost, wrapped_dek, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    profile.id,
                    profile.name,
                    k.kdf_salt,
                    k.kdf_m_cost,
                    k.kdf_t_cost,
                    k.kdf_p_cost,
                    k.wrapped_dek,
                    profile.created_at,
                ],
            )
            .map_err(|e| {
                if is_unique_violation(&e) {
                    StorageError::ProfileExists(profile.name.clone())
                } else {
                    e.into()
                }
            })?;
        Ok(())
    }

    pub fn list_profile_names(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM profile ORDER BY name COLLATE NOCASE")?;
        let names = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(names)
    }

    pub fn get_profile_by_name(&self, name: &str) -> Result<Option<ProfileRow>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, name, kdf_salt, kdf_m_cost, kdf_t_cost, kdf_p_cost, wrapped_dek, created_at
                 FROM profile WHERE name = ?1",
                params![name],
                ProfileRow::from_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn update_profile_key(&self, id: &str, key: &ProfileKey) -> Result<()> {
        self.conn.execute(
            "UPDATE profile
             SET kdf_salt = ?2, kdf_m_cost = ?3, kdf_t_cost = ?4, kdf_p_cost = ?5, wrapped_dek = ?6
             WHERE id = ?1",
            params![
                id,
                key.kdf_salt,
                key.kdf_m_cost,
                key.kdf_t_cost,
                key.kdf_p_cost,
                key.wrapped_dek,
            ],
        )?;
        Ok(())
    }

    #[allow(dead_code)] // экран удаления профиля — следующий этап
    pub fn delete_profile(&self, id: &str) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM profile WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }
}
