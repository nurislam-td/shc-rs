//! Криптография: вывод ключа из мастер-пароля (Argon2id) и AEAD-шифрование блобов
//! (XChaCha20-Poly1305). Модуль ничего не знает о БД.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use secrecy::{ExposeSecret, ExposeSecretMut, SecretBox, SecretString};
use zeroize::Zeroizing;

pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16;

const BLOB_VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
/// `[version][nonce][tag]` — минимальная длина блоба с пустым plaintext.
pub const MIN_BLOB_LEN: usize = 1 + NONCE_LEN + TAG_LEN;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("ошибка вывода ключа: {0}")]
    Kdf(String),
    #[error("ошибка шифрования")]
    Encrypt,
    #[error("ошибка расшифровки")]
    Decrypt,
    #[error("повреждённый блоб")]
    Malformed,
    #[error("неподдерживаемая версия блоба: {0}")]
    UnsupportedVersion(u8),
    #[error("генератор случайных чисел недоступен")]
    Rng,
}

pub type Result<T> = std::result::Result<T, CryptoError>;

/// 32-байтовый симметричный ключ; затирается при drop и не печатается в `Debug`.
#[derive(Debug)]
pub struct Key(SecretBox<[u8; KEY_LEN]>);

impl Key {
    fn zeroed() -> Self {
        Self(SecretBox::new(Box::new([0u8; KEY_LEN])))
    }

    pub fn generate() -> Result<Self> {
        let mut key = Self::zeroed();
        fill_random(key.0.expose_secret_mut())?;
        Ok(key)
    }

    fn from_slice(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != KEY_LEN {
            return Err(CryptoError::Malformed);
        }
        let mut key = Self::zeroed();
        key.0.expose_secret_mut().copy_from_slice(bytes);
        Ok(key)
    }

    fn expose(&self) -> &[u8; KEY_LEN] {
        self.0.expose_secret()
    }
}

/// Параметры Argon2id. Хранятся в БД для каждого профиля.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_cost: 65536,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|_| CryptoError::Rng)
}

pub fn generate_salt() -> Result<[u8; SALT_LEN]> {
    let mut salt = [0u8; SALT_LEN];
    fill_random(&mut salt)?;
    Ok(salt)
}

/// Мастер-пароль + salt → KEK (Argon2id v0x13).
pub fn derive_kek(password: &SecretString, salt: &[u8], params: &KdfParams) -> Result<Key> {
    let argon_params = Params::new(params.m_cost, params.t_cost, params.p_cost, Some(KEY_LEN))
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
    let mut key = Key::zeroed();
    argon
        .hash_password_into(
            password.expose_secret().as_bytes(),
            salt,
            key.0.expose_secret_mut(),
        )
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    Ok(key)
}

fn cipher(key: &Key) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key.expose()).map_err(|_| CryptoError::Malformed)
}

/// Шифрует `plaintext`, привязывая его к `aad`. Формат: `[1][nonce 24][ciphertext+tag]`.
pub fn seal(key: &Key, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE_LEN];
    fill_random(&mut nonce)?;
    let ciphertext = cipher(key)?
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::Encrypt)?;

    let mut blob = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
    blob.push(BLOB_VERSION);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

pub fn open(key: &Key, blob: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if blob.len() < MIN_BLOB_LEN {
        return Err(CryptoError::Malformed);
    }
    let version = blob[0];
    if version != BLOB_VERSION {
        return Err(CryptoError::UnsupportedVersion(version));
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&blob[1..1 + NONCE_LEN]);
    let plaintext = cipher(key)?
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &blob[1 + NONCE_LEN..],
                aad,
            },
        )
        .map_err(|_| CryptoError::Decrypt)?;
    Ok(Zeroizing::new(plaintext))
}

pub fn dek_aad(profile_id: &str) -> String {
    format!("shc/v1/profile/{profile_id}/dek")
}

pub fn meta_aad(connection_id: &str) -> String {
    format!("shc/v1/connection/{connection_id}/meta")
}

pub fn secret_aad(connection_id: &str) -> String {
    format!("shc/v1/connection/{connection_id}/secret")
}

pub fn wrap_dek(kek: &Key, dek: &Key, profile_id: &str) -> Result<Vec<u8>> {
    seal(kek, dek.expose(), dek_aad(profile_id).as_bytes())
}

pub fn unwrap_dek(kek: &Key, wrapped: &[u8], profile_id: &str) -> Result<Key> {
    let raw = open(kek, wrapped, dek_aad(profile_id).as_bytes())?;
    Key::from_slice(&raw)
}

#[cfg(test)]
pub(crate) const TEST_KDF: KdfParams = KdfParams {
    m_cost: 8,
    t_cost: 1,
    p_cost: 1,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn pw(s: &str) -> SecretString {
        SecretString::from(s)
    }

    #[test]
    fn seal_open_roundtrip() {
        let key = Key::generate().unwrap();
        let blob = seal(&key, b"hello", b"aad").unwrap();
        assert_eq!(&*open(&key, &blob, b"aad").unwrap(), b"hello");
    }

    #[test]
    fn empty_plaintext_roundtrip() {
        let key = Key::generate().unwrap();
        let blob = seal(&key, b"", b"aad").unwrap();
        assert_eq!(blob.len(), MIN_BLOB_LEN);
        assert!(open(&key, &blob, b"aad").unwrap().is_empty());
    }

    #[test]
    fn seal_uses_fresh_nonce() {
        let key = Key::generate().unwrap();
        let a = seal(&key, b"same", b"aad").unwrap();
        let b = seal(&key, b"same", b"aad").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn wrong_key_fails() {
        let key = Key::generate().unwrap();
        let other = Key::generate().unwrap();
        let blob = seal(&key, b"data", b"aad").unwrap();
        assert!(matches!(
            open(&other, &blob, b"aad"),
            Err(CryptoError::Decrypt)
        ));
    }

    #[test]
    fn wrong_aad_fails() {
        let key = Key::generate().unwrap();
        let blob = seal(&key, b"data", b"aad-1").unwrap();
        assert!(matches!(
            open(&key, &blob, b"aad-2"),
            Err(CryptoError::Decrypt)
        ));
    }

    #[test]
    fn tampered_blob_fails() {
        let key = Key::generate().unwrap();
        let blob = seal(&key, b"data", b"aad").unwrap();
        for i in 1..blob.len() {
            let mut bad = blob.clone();
            bad[i] ^= 0x01;
            assert!(
                matches!(open(&key, &bad, b"aad"), Err(CryptoError::Decrypt)),
                "byte {i}"
            );
        }
    }

    #[test]
    fn short_blob_is_malformed() {
        let key = Key::generate().unwrap();
        assert!(matches!(open(&key, &[], b""), Err(CryptoError::Malformed)));
        assert!(matches!(
            open(&key, &[1u8; MIN_BLOB_LEN - 1], b""),
            Err(CryptoError::Malformed)
        ));
    }

    #[test]
    fn unknown_version_is_rejected() {
        let key = Key::generate().unwrap();
        let mut blob = seal(&key, b"data", b"aad").unwrap();
        blob[0] = 7;
        assert!(matches!(
            open(&key, &blob, b"aad"),
            Err(CryptoError::UnsupportedVersion(7))
        ));
    }

    #[test]
    fn derive_kek_is_deterministic() {
        let salt = generate_salt().unwrap();
        let a = derive_kek(&pw("secret"), &salt, &TEST_KDF).unwrap();
        let b = derive_kek(&pw("secret"), &salt, &TEST_KDF).unwrap();
        let c = derive_kek(&pw("other"), &salt, &TEST_KDF).unwrap();
        assert_eq!(a.expose(), b.expose());
        assert_ne!(a.expose(), c.expose());
    }

    #[test]
    fn wrap_unwrap_dek() {
        let salt = generate_salt().unwrap();
        let kek = derive_kek(&pw("secret"), &salt, &TEST_KDF).unwrap();
        let dek = Key::generate().unwrap();
        let wrapped = wrap_dek(&kek, &dek, "p1").unwrap();
        let unwrapped = unwrap_dek(&kek, &wrapped, "p1").unwrap();
        assert_eq!(dek.expose(), unwrapped.expose());

        let wrong = derive_kek(&pw("wrong"), &salt, &TEST_KDF).unwrap();
        assert!(matches!(
            unwrap_dek(&wrong, &wrapped, "p1"),
            Err(CryptoError::Decrypt)
        ));
        assert!(matches!(
            unwrap_dek(&kek, &wrapped, "p2"),
            Err(CryptoError::Decrypt)
        ));
    }
}
