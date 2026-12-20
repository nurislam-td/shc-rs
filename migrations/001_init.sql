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
