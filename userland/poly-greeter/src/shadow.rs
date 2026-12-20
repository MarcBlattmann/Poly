//! Pure-Rust `/etc/shadow` parser and SHA-512 `$6$` password verifier.
//!
//! Delegates directly to [`poly_session::users::ShadowRecord`] and
//! [`poly_session::crypt::verify_sha512_crypt`].

use alloc::string::String;
use alloc::vec::Vec;
use poly_session::crypt::verify_sha512_crypt;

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
    pub fn verify_password(&self, password: &str) -> bool {
        if self.is_locked() || !self.password_hash.starts_with("$6$") {
            return false;
        }
        verify_sha512_crypt(password.as_bytes(), &self.password_hash)
    }
}

/// Parse all well-formed user records from `/etc/shadow` text.
pub fn parse_shadow(text: &str) -> Vec<ShadowEntry> {
    poly_session::users::parse_shadow(text)
        .into_iter()
        .map(|rec| ShadowEntry { user: rec.user, password_hash: rec.password_hash })
        .collect()
}

/// Verify `password` for `user` against the contents of `/etc/shadow`.
///
/// Returns `false` if the user is missing, locked, or the password does not match.
pub fn verify_user_password(shadow_text: &str, user: &str, password: &str) -> bool {
    poly_session::users::parse_shadow(shadow_text)
        .into_iter()
        .find(|entry| entry.user == user)
        .is_some_and(|entry| entry.verify_password(password))
}
