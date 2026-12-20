//! Pure-Rust `/etc/shadow` parser and SHA-512 `$6$` password verifier.
//!
//! Delegates cryptographic verification directly to
//! [`poly_installer::crypt::verify_sha512_crypt`].

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_installer::crypt::verify_sha512_crypt;

/// One parsed entry from `/etc/shadow`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowEntry {
    pub user: String,
    pub password_hash: String,
}

impl ShadowEntry {
    /// Whether the account is locked or has no usable password hash.
    pub fn is_locked(&self) -> bool {
        let h = self.password_hash.trim();
        h.is_empty() || h == "*" || h.starts_with('!') || h == "x"
    }

    /// Verify a plaintext password against this entry's stored hash.
    ///
    /// Currently supports POSIX SHA-512 `$6$` hashes (with or without `rounds=`).
    /// Locked, empty, or unsupported hash formats always return `false`.
    pub fn verify_password(&self, password: &str) -> bool {
        if self.is_locked() || !self.password_hash.starts_with("$6$") {
            return false;
        }
        verify_sha512_crypt(password.as_bytes(), &self.password_hash)
    }
}

/// Parse all well-formed user records from `/etc/shadow` text.
pub fn parse_shadow(text: &str) -> Vec<ShadowEntry> {
    let mut entries = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let (Some(user), Some(hash)) = (fields.next(), fields.next()) else {
            continue;
        };
        if user.is_empty() {
            continue;
        }
        entries.push(ShadowEntry { user: user.to_string(), password_hash: hash.to_string() });
    }
    entries
}

/// Verify `password` for `user` against the contents of `/etc/shadow`.
///
/// Returns `false` if the user is missing, locked, or the password does not match.
pub fn verify_user_password(shadow_text: &str, user: &str, password: &str) -> bool {
    parse_shadow(shadow_text)
        .into_iter()
        .find(|entry| entry.user == user)
        .is_some_and(|entry| entry.verify_password(password))
}
