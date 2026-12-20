use rusqlite::{OptionalExtension, params};

use super::{Db, Result, StorageError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMeta {
    pub id: String,
    pub meta_blob: Vec<u8>,
}

impl Db {
    /// Вставляет подключение или обновляет существующее того же профиля.
    /// Строка другого профиля с тем же id не изменяется: возвращается `ConnectionNotFound`.
    pub fn upsert_connection(
        &self,
        profile_id: &str,
        id: &str,
        meta_blob: &[u8],
        secret_blob: Option<&[u8]>,
        now: i64,
    ) -> Result<()> {
        let changed = self.conn.execute(
            "INSERT INTO connection (id, profile_id, meta_blob, secret_blob, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET
                 meta_blob = excluded.meta_blob,
                 secret_blob = excluded.secret_blob,
                 updated_at = excluded.updated_at
             WHERE connection.profile_id = excluded.profile_id",
            params![id, profile_id, meta_blob, secret_blob, now],
        )?;
        if changed == 0 {
            return Err(StorageError::ConnectionNotFound);
        }
        Ok(())
    }

    pub fn list_connection_metas(&self, profile_id: &str) -> Result<Vec<StoredMeta>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, meta_blob FROM connection
             WHERE profile_id = ?1
             ORDER BY created_at, id",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |row| {
                Ok(StoredMeta {
                    id: row.get(0)?,
                    meta_blob: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// `Ok(None)` — у подключения нет секрета; `ConnectionNotFound` — нет такой строки.
    pub fn get_secret_blob(&self, id: &str, profile_id: &str) -> Result<Option<Vec<u8>>> {
        self.conn
            .query_row(
                "SELECT secret_blob FROM connection WHERE id = ?1 AND profile_id = ?2",
                params![id, profile_id],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .ok_or(StorageError::ConnectionNotFound)
    }

    pub fn delete_connection(&self, id: &str, profile_id: &str) -> Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM connection WHERE id = ?1 AND profile_id = ?2",
            params![id, profile_id],
        )?;
        Ok(n > 0)
    }
}
