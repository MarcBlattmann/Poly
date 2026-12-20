//! Trust policies and evaluation (`SecPolicy`, `SecTrust`) built on
//! [`poly_x509::chain::build`] and [`poly_x509::chain::certificate_matches_host`].

use crate::cert::{SecCert, unix_to_filetime};
use crate::error::{
    ERR_SEC_CERTIFICATE_EXPIRED, ERR_SEC_CREATE_CHAIN_FAILED, ERR_SEC_HOSTNAME_MISMATCH, ERR_SEC_NOT_TRUSTED,
    ERR_SEC_SUCCESS,
};
use alloc::string::String;
use alloc::vec::Vec;
use poly_x509::Certificate;
use poly_x509::chain;
use poly_x509::oid;

/// Evaluation policy (`SecPolicy`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Apple SSL/TLS policy (`kSecPolicyAppleSSL`).
    Ssl { hostname: Option<String>, server: bool },
    /// Basic X.509 certificate validation (`kSecPolicyAppleX509Basic`).
    BasicX509,
}

impl Policy {
    /// The policy OID string (`kSecPolicyOid`).
    pub fn oid(&self) -> &'static str {
        match self {
            Policy::Ssl { .. } => "1.2.840.113635.100.1.3",
            Policy::BasicX509 => "1.2.840.113635.100.1.2",
        }
    }
}

/// `SecTrustResultType` values from `Security/SecTrust.h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum TrustResult {
    Invalid = 0,
    Proceed = 1,
    Confirm = 2,
    Deny = 3,
    Unspecified = 4,
    RecoverableTrustFailure = 5,
    FatalTrustFailure = 6,
    OtherError = 7,
}

/// Result of evaluating a [`Trust`] object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustEvaluation {
    /// The overall trust result.
    pub result: TrustResult,
    /// Raw `CERT_TRUST_*` error bitmask from `poly_x509::chain::build`.
    pub chain_error: u32,
    /// Whether the leaf certificate matched the SSL hostname (or no hostname was requested).
    pub hostname_matched: bool,
    /// Corresponding `OSStatus` error code (`0` on success).
    pub status: i32,
    /// Short failure description, if evaluation failed.
    pub description: Option<&'static str>,
}

/// A certificate trust evaluation request (`SecTrust`).
#[derive(Clone, Debug)]
pub struct Trust {
    /// Certificate chain supplied by the caller (leaf first).
    pub certs: Vec<SecCert>,
    /// Caller-provided trust anchors (root certificates).
    pub anchors: Vec<SecCert>,
    /// Policies to evaluate against.
    pub policies: Vec<Policy>,
}

impl Trust {
    /// Create a trust object with the given certificates and policies.
    pub fn new(certs: Vec<SecCert>, policies: Vec<Policy>) -> Self {
        Self { certs, anchors: Vec::new(), policies }
    }

    /// Replace the trust anchor store with caller-provided certificates.
    pub fn set_anchors(&mut self, anchors: Vec<SecCert>) {
        self.anchors = anchors;
    }

    /// Evaluate the trust object at the given Unix timestamp (seconds since 1970).
    pub fn evaluate(&self, now_unix: i64) -> TrustEvaluation {
        self.evaluate_filetime(unix_to_filetime(now_unix))
    }

    /// Evaluate the trust object at the given Windows `FILETIME` (100 ns ticks since 1601).
    pub fn evaluate_filetime(&self, now_ft: u64) -> TrustEvaluation {
        let Some(leaf) = self.certs.first() else {
            return TrustEvaluation {
                result: TrustResult::Invalid,
                chain_error: 0,
                hostname_matched: false,
                status: ERR_SEC_CREATE_CHAIN_FAILED,
                description: Some("no certificates provided"),
            };
        };

        // Build candidate pool: intermediates from `self.certs[1..]` plus anchors.
        let mut pool: Vec<&Certificate> = Vec::new();
        let mut trusted: Vec<bool> = Vec::new();

        for cert in &self.certs[1..] {
            let is_anchor = self.anchors.iter().any(|a| a.der() == cert.der());
            pool.push(cert.inner());
            trusted.push(is_anchor);
        }
        for anchor in &self.anchors {
            // Avoid duplicating an anchor already present in the submitted chain.
            if !self.certs.iter().any(|c| c.der() == anchor.der()) {
                pool.push(anchor.inner());
                trusted.push(true);
            }
        }
        // If the leaf itself is explicitly in the anchor store, include it as trusted.
        let leaf_is_anchor = self.anchors.iter().any(|a| a.der() == leaf.der());
        if leaf_is_anchor {
            pool.push(leaf.inner());
            trusted.push(true);
        }

        // Collect required EKUs from policies.
        let mut usages: Vec<String> = Vec::new();
        let mut ssl_hostname: Option<&str> = None;
        for policy in &self.policies {
            if let Policy::Ssl { hostname, server } = policy {
                let eku = if *server { oid::KP_SERVER_AUTH } else { oid::KP_CLIENT_AUTH };
                let eku_str = String::from(eku);
                if !usages.contains(&eku_str) {
                    usages.push(eku_str);
                }
                if let Some(h) = hostname.as_deref() {
                    ssl_hostname = Some(h);
                }
            }
        }

        let req = chain::Request { end: leaf.inner(), pool: &pool, trusted: &trusted, time: now_ft, usages: &usages };
        let built = chain::build(&req);

        let hostname_matched = match ssl_hostname {
            Some(host) => chain::certificate_matches_host(leaf.inner(), host),
            None => true,
        };

        // Direct self-signed anchor check: if the leaf is in the anchor store
        // and the only error was IS_UNTRUSTED_ROOT (because chain::build checks
        // `trusted(pool_index)` and stopped at `self_signed(leaf)` with
        // `pool_index == None`), treat it as trusted.
        let mut err = built.error;
        if leaf_is_anchor && built.elements.len() == 1 {
            err &= !chain::error::IS_UNTRUSTED_ROOT;
        }

        if err == 0 && hostname_matched {
            return TrustEvaluation {
                result: TrustResult::Unspecified,
                chain_error: 0,
                hostname_matched: true,
                status: ERR_SEC_SUCCESS,
                description: None,
            };
        }

        let (result, status, desc) = if err & chain::error::IS_NOT_SIGNATURE_VALID != 0 {
            (TrustResult::FatalTrustFailure, ERR_SEC_NOT_TRUSTED, "certificate signature is invalid")
        } else if err & chain::error::IS_NOT_TIME_VALID != 0 {
            (TrustResult::RecoverableTrustFailure, ERR_SEC_CERTIFICATE_EXPIRED, "certificate is expired or not valid")
        } else if !hostname_matched {
            (TrustResult::RecoverableTrustFailure, ERR_SEC_HOSTNAME_MISMATCH, "certificate hostname mismatch")
        } else if err & (chain::error::IS_UNTRUSTED_ROOT | chain::error::IS_PARTIAL_CHAIN) != 0 {
            (TrustResult::RecoverableTrustFailure, ERR_SEC_NOT_TRUSTED, "certificate is not trusted")
        } else {
            (TrustResult::RecoverableTrustFailure, ERR_SEC_NOT_TRUSTED, "certificate chain validation failed")
        };

        TrustEvaluation { result, chain_error: err, hostname_matched, status, description: Some(desc) }
    }
}
