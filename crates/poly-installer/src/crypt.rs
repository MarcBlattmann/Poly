//! Pure-Rust SHA-512 `$6$` Unix crypt — re-exported from [`poly_session::crypt`]
//! so the installer, session manager, and greeter share a single implementation.

pub use poly_session::crypt::{
    CryptError, DEFAULT_ROUNDS, MAX_ROUNDS, MAX_SALT_LEN, MIN_ROUNDS, sha512_crypt, verify_sha512_crypt,
};
