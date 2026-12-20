//! Code signing, task entitlements, access control, and authorization models
//! (`SecTask`, `SecCode`, `SecStaticCode`, `SecRequirement`, `Authorization`,
//! `SecAccessControl`, `SecAccess`, `SecACL`).

use crate::error::{ERR_AUTHORIZATION_SUCCESS, ERR_SEC_CS_UNSIGNED, ERR_SEC_SUCCESS};
use alloc::string::String;
use alloc::vec::Vec;

/// Code signing status flag `CS_VALID` from `kern/cs_blobs.h`.
pub const CS_VALID: u32 = 0x0000_0001;

/// Model for `SecTaskRef`.
#[derive(Clone, Debug, Default)]
pub struct SecTask {
    pub signing_identifier: Option<String>,
    pub entitlements: Vec<(String, String)>,
    pub code_sign_status: u32,
}

impl SecTask {
    /// Create a default task representing the current process.
    pub fn from_self() -> Self {
        Self { signing_identifier: None, entitlements: Vec::new(), code_sign_status: 0 }
    }

    /// Look up a string entitlement value by key.
    pub fn entitlement(&self, key: &str) -> Option<&str> {
        self.entitlements.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// Model for `SecRequirementRef`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecRequirement {
    pub text: String,
}

impl SecRequirement {
    /// Create a requirement from its text representation.
    pub fn new(text: &str) -> Self {
        Self { text: String::from(text) }
    }

    /// Return the text representation.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

/// Model for `SecCodeRef` (running code).
#[derive(Clone, Debug, Default)]
pub struct SecCode {
    pub path: Option<String>,
    pub signing_id: Option<String>,
    pub flags: u32,
    pub signed: bool,
    pub designated_requirement: Option<SecRequirement>,
}

impl SecCode {
    /// Create a `SecCode` for the current process.
    pub fn copy_self() -> Self {
        Self { path: None, signing_id: None, flags: 0, signed: false, designated_requirement: None }
    }

    /// Check validity (`SecCodeCheckValidity`).
    pub fn check_validity(&self) -> i32 {
        if self.signed { ERR_SEC_SUCCESS } else { ERR_SEC_CS_UNSIGNED }
    }
}

/// Model for `SecStaticCodeRef` (on-disk code).
#[derive(Clone, Debug, Default)]
pub struct SecStaticCode {
    pub path: String,
    pub flags: u32,
    pub signed: bool,
}

impl SecStaticCode {
    /// Create a `SecStaticCode` for a filesystem path.
    pub fn with_path(path: &str) -> Self {
        Self { path: String::from(path), flags: 0, signed: false }
    }

    /// Check validity (`SecStaticCodeCheckValidity`).
    pub fn check_validity(&self) -> i32 {
        if self.signed { ERR_SEC_SUCCESS } else { ERR_SEC_CS_UNSIGNED }
    }
}

/// Model for `SecAccessControlRef`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecAccessControl {
    pub protection: String,
    pub flags: u64,
}

/// Model for `SecACLRef`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecAcl {
    pub description: String,
    pub prompt_selector: u32,
}

/// Model for `SecAccessRef`.
#[derive(Clone, Debug, Default)]
pub struct SecAccess {
    pub descriptor: String,
    pub acls: Vec<SecAcl>,
}

/// Model for `AuthorizationRef`.
#[derive(Clone, Debug, Default)]
pub struct Authorization {
    pub rights: Vec<(String, Vec<u8>)>,
}

impl Authorization {
    /// Create a new authorization context.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record an authorization right.
    pub fn set_right(&mut self, name: &str, value: Vec<u8>) -> i32 {
        if let Some(entry) = self.rights.iter_mut().find(|(k, _)| k == name) {
            entry.1 = value;
        } else {
            self.rights.push((String::from(name), value));
        }
        ERR_AUTHORIZATION_SUCCESS
    }

    /// Retrieve an authorization right.
    pub fn get_right(&self, name: &str) -> Option<&[u8]> {
        self.rights.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_slice())
    }
}
