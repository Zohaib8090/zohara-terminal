//! Encrypting a file with a passphrase (Section 18 "Optional encrypted
//! history", "Optional encrypted workspace storage").
//!
//! The key is stretched from the passphrase with PBKDF2 (HMAC-SHA-256,
//! 600,000 rounds, a random salt per file) and the content sealed with
//! ChaCha20-Poly1305, which also notices any change to the file. All of it
//! comes from `ring`; nothing here is home-made cryptography. A forgotten
//! passphrase can't be recovered.
//!
//! File layout: `ZTV1`, 16 bytes of salt, 12 bytes of nonce, sealed content.

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::rand::{SecureRandom, SystemRandom};
use std::num::NonZeroU32;

const MAGIC: &[u8; 4] = b"ZTV1";
const SALT: usize = 16;
const NONCE: usize = 12;
const ROUNDS: u32 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    /// The passphrase is wrong, or the file was changed or damaged.
    WrongPassphrase,
    NotAVault,
    /// The system gave no random numbers.
    NoRandomness,
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            VaultError::WrongPassphrase => "wrong passphrase, or the file is damaged",
            VaultError::NotAVault => "the file isn't encrypted by Zohara Terminal",
            VaultError::NoRandomness => "the system gave no random numbers",
        })
    }
}

impl std::error::Error for VaultError {}

/// An unlocked key for one file. Holding it saves stretching the
/// passphrase again for every write.
pub struct Vault {
    key: LessSafeKey,
    salt: [u8; SALT],
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Vault(unlocked)")
    }
}

fn derive(passphrase: &str, salt: &[u8; SALT]) -> LessSafeKey {
    let mut raw = [0u8; 32];
    let rounds = NonZeroU32::new(ROUNDS).unwrap_or(NonZeroU32::MIN);
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt, passphrase.as_bytes(), &mut raw);
    let key = UnboundKey::new(&CHACHA20_POLY1305, &raw).expect("the key has the algorithm's length");
    LessSafeKey::new(key)
}

pub fn is_vault(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

impl Vault {
    /// A new vault with its own salt.
    pub fn create(passphrase: &str) -> Result<Vault, VaultError> {
        let mut salt = [0u8; SALT];
        SystemRandom::new().fill(&mut salt).map_err(|_| VaultError::NoRandomness)?;
        Ok(Vault { key: derive(passphrase, &salt), salt })
    }

    /// Unlock `data`, giving the vault (to write it again) and its content.
    pub fn open(passphrase: &str, data: &[u8]) -> Result<(Vault, Vec<u8>), VaultError> {
        let salt: [u8; SALT] = data.get(MAGIC.len()..MAGIC.len() + SALT).and_then(|s| s.try_into().ok()).filter(|_| is_vault(data)).ok_or(VaultError::NotAVault)?;
        let vault = Vault { key: derive(passphrase, &salt), salt };
        let content = vault.unseal(data)?;
        Ok((vault, content))
    }

    /// Read a file this vault's key belongs to.
    pub fn unseal(&self, data: &[u8]) -> Result<Vec<u8>, VaultError> {
        let head = MAGIC.len() + SALT;
        if !is_vault(data) || data.len() < head + NONCE {
            return Err(VaultError::NotAVault);
        }
        let nonce = Nonce::try_assume_unique_for_key(&data[head..head + NONCE]).map_err(|_| VaultError::NotAVault)?;
        let mut sealed = data[head + NONCE..].to_vec();
        let plain = self.key.open_in_place(nonce, Aad::from(&data[..head]), &mut sealed).map_err(|_| VaultError::WrongPassphrase)?;
        Ok(plain.to_vec())
    }

    pub fn seal(&self, content: &[u8]) -> Result<Vec<u8>, VaultError> {
        let mut nonce = [0u8; NONCE];
        SystemRandom::new().fill(&mut nonce).map_err(|_| VaultError::NoRandomness)?;
        let mut out = Vec::with_capacity(content.len() + 64);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.salt);
        let head = out.clone();
        out.extend_from_slice(&nonce);
        let mut body = content.to_vec();
        self.key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&head[..]), &mut body)
            .map_err(|_| VaultError::NoRandomness)?;
        out.extend_from_slice(&body);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_passphrase_opens_it() {
        let vault = Vault::create("correct horse").unwrap();
        let data = vault.seal(b"ls -la").unwrap();
        assert!(!data.windows(6).any(|w| w == b"ls -la"));
        assert_eq!(Vault::open("correct horse", &data).unwrap().1, b"ls -la");
        assert_eq!(Vault::open("wrong", &data).unwrap_err(), VaultError::WrongPassphrase);
    }

    #[test]
    fn a_changed_file_is_noticed() {
        let vault = Vault::create("p").unwrap();
        let mut data = vault.seal(b"content").unwrap();
        *data.last_mut().unwrap() ^= 1;
        assert_eq!(vault.unseal(&data).unwrap_err(), VaultError::WrongPassphrase);
        assert_eq!(vault.unseal(b"plain text").unwrap_err(), VaultError::NotAVault);
    }

    #[test]
    fn the_same_content_never_looks_the_same_twice() {
        let vault = Vault::create("p").unwrap();
        assert_ne!(vault.seal(b"x").unwrap(), vault.seal(b"x").unwrap());
    }
}
