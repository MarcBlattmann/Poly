//! Clean-room logic for Poly's macOS `Security.framework`:
//!
//! - [`error`]: `OSStatus` constants and messages from `SecBase.h` / `Authorization.h`.
//! - [`rng`]: [`poly_random::Csprng`]-backed random bytes helper.
//! - [`keychain`]: in-memory Keychain Services store (`SecItem*`, `SecKeychain*`).
//! - [`cert`]: [`poly_x509::Certificate`] wrapper (`SecCertificate`).
//! - [`trust`]: `SecPolicy` and `SecTrust` evaluation over `poly_x509::chain`.
//! - [`key`]: `SecKey` EC/RSA key model, X9.63 export, ECDSA/RSA signing, and algorithm table.
//! - [`code`]: `SecTask`, `SecCode`, `SecStaticCode`, `SecRequirement`, `Authorization`,
//!   `SecAccessControl`, `SecAccess`, and `SecACL` models.

#![no_std]

extern crate alloc;

pub mod cert;
pub mod code;
pub mod error;
pub mod key;
pub mod keychain;
pub mod rng;
pub mod trust;

pub use cert::SecCert;
pub use code::{Authorization, SecAccess, SecAccessControl, SecAcl, SecCode, SecRequirement, SecStaticCode, SecTask};
pub use key::{KeyAlgorithm, KeyClass, KeyMaterial, KeyType, SecKey};
pub use keychain::{Attributes, ItemClass, Keychain, KeychainItem, MatchLimit, Query};
pub use rng::SecRng;
pub use trust::{Policy, Trust, TrustEvaluation, TrustResult};

#[cfg(test)]
mod tests;
