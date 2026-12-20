//! Certificate wrapper around [`poly_x509::Certificate`].

use crate::error::ERR_SEC_DECODE;
use alloc::string::String;
use alloc::vec::Vec;
use poly_x509::Certificate;
use poly_x509::cert::PublicKey;
use poly_x509::name::{NameForm, NameStrOptions};
use poly_x509::oid;

/// Unix epoch (1970-01-01 00:00:00 UTC) as a Windows `FILETIME` (100 ns ticks
/// since 1601-01-01 00:00:00 UTC).
pub const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;

/// Convert a Unix timestamp in seconds to a `FILETIME` (clamping dates before
/// 1601 to 0).
pub fn unix_to_filetime(unix_secs: i64) -> u64 {
    let ticks = i128::from(unix_secs) * i128::from(poly_x509::time::TICKS_PER_SECOND);
    let ft = i128::from(UNIX_EPOCH_FILETIME) + ticks;
    if ft < 0 { 0 } else { ft.min(i128::from(u64::MAX)) as u64 }
}

/// Wrapper around a parsed X.509 certificate (`SecCertificate`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecCert {
    inner: Certificate,
}

impl SecCert {
    /// Parse a DER-encoded X.509 certificate.
    pub fn parse(der: &[u8]) -> Result<Self, i32> {
        let inner = Certificate::parse(der).map_err(|_| ERR_SEC_DECODE)?;
        Ok(Self { inner })
    }

    /// Access the underlying [`Certificate`].
    pub fn inner(&self) -> &Certificate {
        &self.inner
    }

    /// Copy the raw DER bytes (`SecCertificateCopyData`).
    pub fn der(&self) -> &[u8] {
        &self.inner.encoded
    }

    /// Copy the raw DER bytes into a new `Vec<u8>`.
    pub fn copy_data(&self) -> Vec<u8> {
        self.inner.encoded.clone()
    }

    /// Format the certificate subject as an X.500 string.
    pub fn subject_string(&self) -> String {
        self.inner.subject.to_str(&NameStrOptions::new(NameForm::X500))
    }

    /// Format the certificate issuer as an X.500 string.
    pub fn issuer_string(&self) -> String {
        self.inner.issuer.to_str(&NameStrOptions::new(NameForm::X500))
    }

    /// Extract the subject's common name (CN), if present.
    pub fn common_name(&self) -> Option<String> {
        self.inner.subject.attributes().find(|a| a.oid == oid::COMMON_NAME).and_then(|a| a.text())
    }

    /// Whether the certificate is valid at `filetime` (100 ns ticks since 1601).
    pub fn is_time_valid_filetime(&self, filetime: u64) -> bool {
        self.inner.is_time_valid(filetime)
    }

    /// Whether the certificate is valid at `unix_secs` (seconds since 1970).
    pub fn is_time_valid(&self, unix_secs: i64) -> bool {
        self.inner.is_time_valid(unix_to_filetime(unix_secs))
    }

    /// Extract the public key if Poly understands its algorithm/curve.
    pub fn public_key(&self) -> Option<PublicKey> {
        self.inner.public_key()
    }

    /// Whether the issuer and subject names match.
    pub fn is_self_issued(&self) -> bool {
        self.inner.is_self_issued()
    }
}
