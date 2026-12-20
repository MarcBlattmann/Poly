//! Error codes (`OSStatus`, `i32`) and human-readable messages from
//! `Security/SecBase.h` and `Security/Authorization.h`.

/// No error.
pub const ERR_SEC_SUCCESS: i32 = 0;
/// Function or operation not implemented.
pub const ERR_SEC_UNIMPLEMENTED: i32 = -4;
/// One or more parameters passed to a function were not valid.
pub const ERR_SEC_PARAM: i32 = -50;
/// Failed to allocate memory.
pub const ERR_SEC_ALLOCATE: i32 = -108;
/// Authorization/trust is not available.
pub const ERR_SEC_NOT_AVAILABLE: i32 = -25291;
/// Authorization/authentication failed.
pub const ERR_SEC_AUTH_FAILED: i32 = -25293;
/// The specified item already exists in the keychain.
pub const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
/// The specified item could not be found in the keychain.
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
/// User interaction is not allowed.
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
/// Unable to create a certificate chain.
pub const ERR_SEC_CREATE_CHAIN_FAILED: i32 = -25318;
/// Buffer too small.
pub const ERR_SEC_BUFFER_TOO_SMALL: i32 = -25301;
/// Unable to decode the provided data.
pub const ERR_SEC_DECODE: i32 = -26275;
/// Missing entitlement.
pub const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;
/// The trust evaluation resulted in a recoverable failure.
pub const ERR_SEC_INVALID_TRUST_SETTING: i32 = -25263;
/// Internal error.
pub const ERR_SEC_INTERNAL_ERROR: i32 = -26276;
/// Certificate expired.
pub const ERR_SEC_CERTIFICATE_EXPIRED: i32 = -67818;
/// Certificate not yet valid.
pub const ERR_SEC_CERTIFICATE_NOT_VALID_YET: i32 = -67819;
/// Host name mismatch during TLS evaluation.
pub const ERR_SEC_HOSTNAME_MISMATCH: i32 = -67602;
/// Not trusted (e.g. self-signed or unknown root).
pub const ERR_SEC_NOT_TRUSTED: i32 = -67843;
/// Code object is not signed at all.
pub const ERR_SEC_CS_UNSIGNED: i32 = -67062;
/// Code failed to satisfy specified code requirement(s).
pub const ERR_SEC_CS_REQ_FAILED: i32 = -67050;
/// Code signature format invalid.
pub const ERR_SEC_CS_BAD_SIGNATURE: i32 = -67061;
/// Code resource missing.
pub const ERR_SEC_CS_BAD_RESOURCE: i32 = -67054;
/// Unimplemented code signing operation.
pub const ERR_SEC_CS_UNIMPLEMENTED: i32 = -67072;

/// Authorization succeeded.
pub const ERR_AUTHORIZATION_SUCCESS: i32 = 0;
/// Invalid authorization set.
pub const ERR_AUTHORIZATION_INVALID_SET: i32 = -60001;
/// Invalid authorization reference.
pub const ERR_AUTHORIZATION_INVALID_REF: i32 = -60002;
/// Invalid authorization tag.
pub const ERR_AUTHORIZATION_INVALID_TAG: i32 = -60003;
/// Invalid authorization pointer.
pub const ERR_AUTHORIZATION_INVALID_POINTER: i32 = -60004;
/// Authorization denied.
pub const ERR_AUTHORIZATION_DENIED: i32 = -60005;
/// Authorization canceled by user.
pub const ERR_AUTHORIZATION_CANCELED: i32 = -60006;
/// Interaction not allowed for authorization.
pub const ERR_AUTHORIZATION_INTERACTION_NOT_ALLOWED: i32 = -60007;
/// Internal authorization error.
pub const ERR_AUTHORIZATION_INTERNAL: i32 = -60008;
/// Externalized authorization data invalid.
pub const ERR_AUTHORIZATION_EXTERNALIZE_NOT_ALLOWED: i32 = -60009;
/// Internalize not allowed.
pub const ERR_AUTHORIZATION_INTERNALIZE_NOT_ALLOWED: i32 = -60010;
/// Invalid authorization flags.
pub const ERR_AUTHORIZATION_INVALID_FLAGS: i32 = -60011;
/// Authorization tool execute failure.
pub const ERR_AUTHORIZATION_TOOL_EXECUTE_FAILURE: i32 = -60031;
/// Authorization tool environment error.
pub const ERR_AUTHORIZATION_TOOL_ENVIRONMENT_ERROR: i32 = -60032;

/// Return a static human-readable message for a known `OSStatus` code.
pub fn error_message(status: i32) -> Option<&'static str> {
    Some(match status {
        ERR_SEC_SUCCESS => "No error.",
        ERR_SEC_UNIMPLEMENTED => "Function or operation not implemented.",
        ERR_SEC_PARAM => "One or more parameters passed to a function were not valid.",
        ERR_SEC_ALLOCATE => "Failed to allocate memory.",
        ERR_SEC_NOT_AVAILABLE => "No trust results are available.",
        ERR_SEC_AUTH_FAILED => "The user name or passphrase you entered is not correct.",
        ERR_SEC_DUPLICATE_ITEM => "The specified item already exists in the keychain.",
        ERR_SEC_ITEM_NOT_FOUND => "The specified item could not be found in the keychain.",
        ERR_SEC_BUFFER_TOO_SMALL => "There is not enough memory available to use the specified item.",
        ERR_SEC_INTERACTION_NOT_ALLOWED => "User interaction is not allowed.",
        ERR_SEC_CREATE_CHAIN_FAILED => "The certificate chain could not be created.",
        ERR_SEC_DECODE => "Unable to decode the provided data.",
        ERR_SEC_INTERNAL_ERROR => "An internal error occurred.",
        ERR_SEC_INVALID_TRUST_SETTING => "The trust settings record was invalid.",
        ERR_SEC_MISSING_ENTITLEMENT => "A required entitlement isn't present.",
        ERR_SEC_CERTIFICATE_EXPIRED => "The certificate has expired.",
        ERR_SEC_CERTIFICATE_NOT_VALID_YET => "The certificate is not yet valid.",
        ERR_SEC_HOSTNAME_MISMATCH => "Host name mismatch.",
        ERR_SEC_NOT_TRUSTED => "The certificate is not trusted.",
        ERR_SEC_CS_UNSIGNED => "code object is not signed at all",
        ERR_SEC_CS_REQ_FAILED => "code failed to satisfy specified code requirement(s)",
        ERR_SEC_CS_BAD_SIGNATURE => "invalid signature (code or signature have been modified)",
        ERR_SEC_CS_BAD_RESOURCE => "a sealed resource is missing or invalid",
        ERR_SEC_CS_UNIMPLEMENTED => "unimplemented code signing feature",
        ERR_AUTHORIZATION_INVALID_SET => "The authorization rights set is invalid.",
        ERR_AUTHORIZATION_INVALID_REF => "The authorization reference is invalid.",
        ERR_AUTHORIZATION_INVALID_TAG => "The authorization tag is invalid.",
        ERR_AUTHORIZATION_INVALID_POINTER => "The authorization pointer is invalid.",
        ERR_AUTHORIZATION_DENIED => "The authorization was denied.",
        ERR_AUTHORIZATION_CANCELED => "The authorization was canceled by the user.",
        ERR_AUTHORIZATION_INTERACTION_NOT_ALLOWED => "The authorization interaction is not allowed.",
        ERR_AUTHORIZATION_INTERNAL => "An internal authorization error occurred.",
        ERR_AUTHORIZATION_INVALID_FLAGS => "The authorization flags are invalid.",
        ERR_AUTHORIZATION_TOOL_EXECUTE_FAILURE => "The authorization tool failed to execute.",
        ERR_AUTHORIZATION_TOOL_ENVIRONMENT_ERROR => "The authorization tool encountered an environment error.",
        _ => return None,
    })
}
