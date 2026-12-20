//! Cryptographic key model (`SecKey`) and `kSecKeyAlgorithm*` support table
//! backed by [`poly_crypto::ec`], [`poly_crypto::rsa`], and [`poly_x509::der`].

use crate::error::{ERR_SEC_INTERNAL_ERROR, ERR_SEC_PARAM, ERR_SEC_UNIMPLEMENTED};
use crate::rng::SecRng;
use alloc::string::String;
use alloc::vec::Vec;
use poly_crypto::bignum::BigUint;
use poly_crypto::ec::{self, Curve};
use poly_crypto::hash::{HashAlg, digest};
use poly_crypto::rsa::{self, RsaPrivateKey, RsaPublicKey};
use poly_x509::der;

/// Key type (`kSecAttrKeyType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyType {
    /// `kSecAttrKeyTypeECSECPrimeRandom` (NIST P-256 / P-384).
    EcSecPrimeRandom,
    /// `kSecAttrKeyTypeRSA`.
    Rsa,
}

/// Key class (`kSecAttrKeyClass`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyClass {
    /// Public key.
    Public,
    /// Private key.
    Private,
}

/// Algorithms imported by Chrome from `Security.framework` (`kSecKeyAlgorithm*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAlgorithm {
    EcdsaDigestX962Sha1,
    EcdsaDigestX962Sha256,
    EcdsaDigestX962Sha384,
    EcdsaDigestX962Sha512,
    EcdsaMessageX962Sha256,
    RsaDigestPkcs1v15Sha1,
    RsaDigestPkcs1v15Sha256,
    RsaDigestPkcs1v15Sha384,
    RsaDigestPkcs1v15Sha512,
    RsaDigestPssSha256,
    RsaDigestPssSha384,
    RsaDigestPssSha512,
    RsaRaw,
}

impl KeyAlgorithm {
    /// Match an algorithm name string (the CFString value of `kSecKeyAlgorithm*`).
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "algid:sign:ECDSA:digest-X962:SHA1" => Self::EcdsaDigestX962Sha1,
            "algid:sign:ECDSA:digest-X962:SHA256" => Self::EcdsaDigestX962Sha256,
            "algid:sign:ECDSA:digest-X962:SHA384" => Self::EcdsaDigestX962Sha384,
            "algid:sign:ECDSA:digest-X962:SHA512" => Self::EcdsaDigestX962Sha512,
            "algid:sign:ECDSA:message-X962:SHA256" => Self::EcdsaMessageX962Sha256,
            "algid:sign:RSA:digest-PKCS1v15:SHA1" => Self::RsaDigestPkcs1v15Sha1,
            "algid:sign:RSA:digest-PKCS1v15:SHA256" => Self::RsaDigestPkcs1v15Sha256,
            "algid:sign:RSA:digest-PKCS1v15:SHA384" => Self::RsaDigestPkcs1v15Sha384,
            "algid:sign:RSA:digest-PKCS1v15:SHA512" => Self::RsaDigestPkcs1v15Sha512,
            "algid:sign:RSA:digest-PSS:SHA256" => Self::RsaDigestPssSha256,
            "algid:sign:RSA:digest-PSS:SHA384" => Self::RsaDigestPssSha384,
            "algid:sign:RSA:digest-PSS:SHA512" => Self::RsaDigestPssSha512,
            "algid:sign:RSA:raw" => Self::RsaRaw,
            _ => return None,
        })
    }

    /// Whether this algorithm uses ECDSA.
    pub fn is_ecdsa(self) -> bool {
        matches!(
            self,
            Self::EcdsaDigestX962Sha1
                | Self::EcdsaDigestX962Sha256
                | Self::EcdsaDigestX962Sha384
                | Self::EcdsaDigestX962Sha512
                | Self::EcdsaMessageX962Sha256
        )
    }

    /// Whether this algorithm uses RSA.
    pub fn is_rsa(self) -> bool {
        !self.is_ecdsa()
    }
}

/// Key material held by a [`SecKey`].
#[derive(Clone, Debug)]
pub enum KeyMaterial {
    EcPublic { curve: Curve, x: Vec<u8>, y: Vec<u8> },
    EcPrivate { curve: Curve, d: Vec<u8>, x: Vec<u8>, y: Vec<u8> },
    RsaPublic { key: RsaPublicKey },
    RsaPrivate { key: RsaPrivateKey },
}

/// A cryptographic key (`SecKey`).
#[derive(Clone, Debug)]
pub struct SecKey {
    pub key_type: KeyType,
    pub key_class: KeyClass,
    pub bits: u32,
    pub label: Option<String>,
    pub application_label: Option<Vec<u8>>,
    pub application_tag: Option<Vec<u8>>,
    pub is_permanent: bool,
    pub can_sign: bool,
    pub material: KeyMaterial,
}

impl SecKey {
    /// Generate a fresh EC P-256 or P-384 private key using `rng`.
    pub fn generate_ec(curve: Curve, rng: &mut SecRng) -> Option<Self> {
        let fl = curve.field_len();
        let n = BigUint::from_be_bytes(&curve.order_be());
        let one = BigUint::from_u64(1);
        let n_minus_1 = n.sub(&one)?;

        // Sample uniformly into [1, n - 1] via (r mod (n - 1)) + 1.
        let mut buf = alloc::vec![0u8; fl];
        let d_big = loop {
            rng.fill_bytes(&mut buf);
            let candidate = BigUint::from_be_bytes(&buf);
            let rem = candidate.rem(&n_minus_1)?;
            let d = rem.add(&one);
            if !d.is_zero() && d < n {
                break d;
            }
        };
        let d = d_big.to_be_bytes_padded(fl)?;
        let (x, y) = ec::public_key(curve, &d)?;
        let bits = (fl * 8) as u32;
        Some(Self {
            key_type: KeyType::EcSecPrimeRandom,
            key_class: KeyClass::Private,
            bits,
            label: None,
            application_label: None,
            application_tag: None,
            is_permanent: false,
            can_sign: true,
            material: KeyMaterial::EcPrivate { curve, d, x, y },
        })
    }

    /// Wrap an existing RSA private key.
    pub fn from_rsa_private(key: RsaPrivateKey) -> Self {
        let bits = key.public.bits() as u32;
        Self {
            key_type: KeyType::Rsa,
            key_class: KeyClass::Private,
            bits,
            label: None,
            application_label: None,
            application_tag: None,
            is_permanent: false,
            can_sign: true,
            material: KeyMaterial::RsaPrivate { key },
        }
    }

    /// Wrap an existing RSA public key.
    pub fn from_rsa_public(key: RsaPublicKey) -> Self {
        let bits = key.bits() as u32;
        Self {
            key_type: KeyType::Rsa,
            key_class: KeyClass::Public,
            bits,
            label: None,
            application_label: None,
            application_tag: None,
            is_permanent: false,
            can_sign: false,
            material: KeyMaterial::RsaPublic { key },
        }
    }

    /// Derive the corresponding public key (`SecKeyCopyPublicKey`).
    pub fn public_key(&self) -> Option<Self> {
        let material = match &self.material {
            KeyMaterial::EcPrivate { curve, x, y, .. } | KeyMaterial::EcPublic { curve, x, y } => {
                KeyMaterial::EcPublic { curve: *curve, x: x.clone(), y: y.clone() }
            }
            KeyMaterial::RsaPrivate { key } => KeyMaterial::RsaPublic { key: key.public.clone() },
            KeyMaterial::RsaPublic { key } => KeyMaterial::RsaPublic { key: key.clone() },
        };
        Some(Self {
            key_type: self.key_type,
            key_class: KeyClass::Public,
            bits: self.bits,
            label: self.label.clone(),
            application_label: self.application_label.clone(),
            application_tag: self.application_tag.clone(),
            is_permanent: false,
            can_sign: false,
            material,
        })
    }

    /// Export the key in Apple's `SecKeyCopyExternalRepresentation` format:
    /// - EC public: ANSI X9.63 uncompressed point `04 || X || Y`.
    /// - EC private: ANSI X9.63 `04 || X || Y || d`.
    /// - RSA public: PKCS#1 `RSAPublicKey` DER `SEQUENCE { n, e }`.
    /// - RSA private: PKCS#1 `RSAPrivateKey` DER `SEQUENCE { 0, n, e, d, p, q, dp, dq, qinv }`.
    pub fn external_representation(&self) -> Option<Vec<u8>> {
        match &self.material {
            KeyMaterial::EcPublic { x, y, .. } => {
                let mut out = Vec::with_capacity(1 + x.len() + y.len());
                out.push(0x04);
                out.extend_from_slice(x);
                out.extend_from_slice(y);
                Some(out)
            }
            KeyMaterial::EcPrivate { x, y, d, .. } => {
                let mut out = Vec::with_capacity(1 + x.len() + y.len() + d.len());
                out.push(0x04);
                out.extend_from_slice(x);
                out.extend_from_slice(y);
                out.extend_from_slice(d);
                Some(out)
            }
            KeyMaterial::RsaPublic { key } => {
                let n = der::encode_unsigned(&key.n.to_be_bytes());
                let e = der::encode_unsigned(&key.e.to_be_bytes());
                Some(der::encode_sequence(&[&n, &e]))
            }
            KeyMaterial::RsaPrivate { key } => {
                let ver = der::encode_unsigned(&[]);
                let n = der::encode_unsigned(&key.public.n.to_be_bytes());
                let e = der::encode_unsigned(&key.public.e.to_be_bytes());
                let d = der::encode_unsigned(&key.d.to_be_bytes());
                let p = der::encode_unsigned(&key.p.to_be_bytes());
                let q = der::encode_unsigned(&key.q.to_be_bytes());
                let dp = der::encode_unsigned(&key.dp.to_be_bytes());
                let dq = der::encode_unsigned(&key.dq.to_be_bytes());
                let qinv = der::encode_unsigned(&key.qinv.to_be_bytes());
                Some(der::encode_sequence(&[&ver, &n, &e, &d, &p, &q, &dp, &dq, &qinv]))
            }
        }
    }

    /// Whether this key supports `alg` for signing (`SecKeyIsAlgorithmSupported`).
    pub fn is_algorithm_supported(&self, alg: KeyAlgorithm) -> bool {
        if self.key_class != KeyClass::Private || !self.can_sign {
            return false;
        }
        match self.key_type {
            KeyType::EcSecPrimeRandom => alg.is_ecdsa(),
            KeyType::Rsa => alg.is_rsa(),
        }
    }

    /// Sign `data` using `alg` (`SecKeyCreateSignature`).
    ///
    /// For ECDSA, returns the ASN.1 DER `Ecdsa-Sig-Value ::= SEQUENCE { r INTEGER, s INTEGER }`.
    pub fn sign(&self, alg: KeyAlgorithm, data: &[u8]) -> Result<Vec<u8>, i32> {
        if !self.is_algorithm_supported(alg) {
            return Err(ERR_SEC_UNIMPLEMENTED);
        }
        match (&self.material, alg) {
            (KeyMaterial::EcPrivate { curve, d, .. }, KeyAlgorithm::EcdsaMessageX962Sha256) => {
                let hash = digest(HashAlg::Sha256, data);
                sign_ecdsa_der(*curve, d, &hash)
            }
            (KeyMaterial::EcPrivate { curve, d, .. }, KeyAlgorithm::EcdsaDigestX962Sha1) => {
                sign_ecdsa_der(*curve, d, data)
            }
            (KeyMaterial::EcPrivate { curve, d, .. }, KeyAlgorithm::EcdsaDigestX962Sha256) => {
                sign_ecdsa_der(*curve, d, data)
            }
            (KeyMaterial::EcPrivate { curve, d, .. }, KeyAlgorithm::EcdsaDigestX962Sha384) => {
                sign_ecdsa_der(*curve, d, data)
            }
            (KeyMaterial::EcPrivate { curve, d, .. }, KeyAlgorithm::EcdsaDigestX962Sha512) => {
                sign_ecdsa_der(*curve, d, data)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPkcs1v15Sha1) => {
                rsa::sign_pkcs1v15(key, Some(HashAlg::Sha1), data).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPkcs1v15Sha256) => {
                rsa::sign_pkcs1v15(key, Some(HashAlg::Sha256), data).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPkcs1v15Sha384) => {
                rsa::sign_pkcs1v15(key, Some(HashAlg::Sha384), data).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPkcs1v15Sha512) => {
                rsa::sign_pkcs1v15(key, Some(HashAlg::Sha512), data).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPssSha256) => {
                let salt = [0u8; 32];
                rsa::sign_pss(key, HashAlg::Sha256, data, &salt).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPssSha384) => {
                let salt = [0u8; 48];
                rsa::sign_pss(key, HashAlg::Sha384, data, &salt).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaDigestPssSha512) => {
                let salt = [0u8; 64];
                rsa::sign_pss(key, HashAlg::Sha512, data, &salt).ok_or(ERR_SEC_PARAM)
            }
            (KeyMaterial::RsaPrivate { key }, KeyAlgorithm::RsaRaw) => rsa::private_op(key, data).ok_or(ERR_SEC_PARAM),
            _ => Err(ERR_SEC_UNIMPLEMENTED),
        }
    }
}

fn sign_ecdsa_der(curve: Curve, d: &[u8], hash: &[u8]) -> Result<Vec<u8>, i32> {
    let (r, s) = ec::ecdsa_sign(curve, d, hash, &[]).ok_or(ERR_SEC_INTERNAL_ERROR)?;
    let r_der = der::encode_unsigned(&r);
    let s_der = der::encode_unsigned(&s);
    Ok(der::encode_sequence(&[&r_der, &s_der]))
}
