//! SystemConfiguration status codes and error strings.
//!
//! Numeric values follow Apple's public `<SystemConfiguration/SystemConfiguration.h>`
//! `kSCStatus*` constants.

use core::ffi::CStr;
use core::sync::atomic::{AtomicI32, Ordering};

/// Operation succeeded.
pub const kSCStatusOK: i32 = 0;

// Generic error codes.
pub const kSCStatusFailed: i32 = 1001;
pub const kSCStatusInvalidArgument: i32 = 1002;
pub const kSCStatusAccessError: i32 = 1003;
pub const kSCStatusNoKey: i32 = 1004;
pub const kSCStatusKeyExists: i32 = 1005;
pub const kSCStatusLocked: i32 = 1006;
pub const kSCStatusNeedLock: i32 = 1007;

// SCDynamicStore error codes.
pub const kSCStatusNoStoreSession: i32 = 2001;
pub const kSCStatusNoStoreServer: i32 = 2002;
pub const kSCStatusNotifierActive: i32 = 2003;

// SCPreferences error codes.
pub const kSCStatusNoPrefsSession: i32 = 3001;
pub const kSCStatusPrefsBusy: i32 = 3002;
pub const kSCStatusNoConfigFile: i32 = 3003;
pub const kSCStatusNoLink: i32 = 3004;
pub const kSCStatusStale: i32 = 3005;
pub const kSCStatusMaxLink: i32 = 3006;

// SCNetworkReachability error codes.
pub const kSCStatusReachabilityUnknown: i32 = 4001;

// SCNetworkConnection error codes.
pub const kSCStatusConnectionNoService: i32 = 5001;
pub const kSCStatusConnectionIgnore: i32 = 5002;

static LAST_ERROR: AtomicI32 = AtomicI32::new(kSCStatusOK);

/// Records the most recent `SystemConfiguration` status code.
pub fn set_last_error(code: i32) {
    LAST_ERROR.store(code, Ordering::Relaxed);
}

/// Returns the most recent `SystemConfiguration` status code.
pub fn last_error() -> i32 {
    LAST_ERROR.load(Ordering::Relaxed)
}

/// Returns a human-readable description for a `kSCStatus*` code.
pub const fn error_string(code: i32) -> &'static str {
    match code {
        kSCStatusOK => "Success!",
        kSCStatusFailed => "Failed!",
        kSCStatusInvalidArgument => "Invalid argument",
        kSCStatusAccessError => "Permission denied",
        kSCStatusNoKey => "No such key",
        kSCStatusKeyExists => "Data associated with key already defined",
        kSCStatusLocked => "Lock already held",
        kSCStatusNeedLock => "Lock required for this operation",
        kSCStatusNoStoreSession => "Configuration daemon session not active",
        kSCStatusNoStoreServer => "Configuration daemon not (no longer) available",
        kSCStatusNotifierActive => "Notifier is currently active",
        kSCStatusNoPrefsSession => "Preference session not active",
        kSCStatusPrefsBusy => "Preferences update currently in progress",
        kSCStatusNoConfigFile => "Configuration file not found",
        kSCStatusNoLink => "No such link",
        kSCStatusStale => "Write attempted on stale version of object",
        kSCStatusMaxLink => "Maximum link count exceeded",
        kSCStatusReachabilityUnknown => "Network reachability cannot be determined",
        kSCStatusConnectionNoService => "Network service not available",
        kSCStatusConnectionIgnore => "Network connection ignored",
        _ => "Unknown status",
    }
}

/// Returns a NUL-terminated static C string for a `kSCStatus*` code.
pub const fn error_cstr(code: i32) -> &'static CStr {
    match code {
        kSCStatusOK => c"Success!",
        kSCStatusFailed => c"Failed!",
        kSCStatusInvalidArgument => c"Invalid argument",
        kSCStatusAccessError => c"Permission denied",
        kSCStatusNoKey => c"No such key",
        kSCStatusKeyExists => c"Data associated with key already defined",
        kSCStatusLocked => c"Lock already held",
        kSCStatusNeedLock => c"Lock required for this operation",
        kSCStatusNoStoreSession => c"Configuration daemon session not active",
        kSCStatusNoStoreServer => c"Configuration daemon not (no longer) available",
        kSCStatusNotifierActive => c"Notifier is currently active",
        kSCStatusNoPrefsSession => c"Preference session not active",
        kSCStatusPrefsBusy => c"Preferences update currently in progress",
        kSCStatusNoConfigFile => c"Configuration file not found",
        kSCStatusNoLink => c"No such link",
        kSCStatusStale => c"Write attempted on stale version of object",
        kSCStatusMaxLink => c"Maximum link count exceeded",
        kSCStatusReachabilityUnknown => c"Network reachability cannot be determined",
        kSCStatusConnectionNoService => c"Network service not available",
        kSCStatusConnectionIgnore => c"Network connection ignored",
        _ => c"Unknown status",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_values_match_sdk() {
        assert_eq!(kSCStatusOK, 0);
        assert_eq!(kSCStatusFailed, 1001);
        assert_eq!(kSCStatusInvalidArgument, 1002);
        assert_eq!(kSCStatusAccessError, 1003);
        assert_eq!(kSCStatusNoKey, 1004);
        assert_eq!(kSCStatusKeyExists, 1005);
        assert_eq!(kSCStatusLocked, 1006);
        assert_eq!(kSCStatusNeedLock, 1007);
        assert_eq!(kSCStatusNoStoreSession, 2001);
        assert_eq!(kSCStatusNoStoreServer, 2002);
        assert_eq!(kSCStatusNotifierActive, 2003);
        assert_eq!(kSCStatusNoPrefsSession, 3001);
        assert_eq!(kSCStatusPrefsBusy, 3002);
        assert_eq!(kSCStatusNoConfigFile, 3003);
        assert_eq!(kSCStatusNoLink, 3004);
        assert_eq!(kSCStatusStale, 3005);
        assert_eq!(kSCStatusMaxLink, 3006);
        assert_eq!(kSCStatusReachabilityUnknown, 4001);
        assert_eq!(kSCStatusConnectionNoService, 5001);
        assert_eq!(kSCStatusConnectionIgnore, 5002);
    }

    #[test]
    fn error_string_and_cstr_match() {
        let codes = [
            kSCStatusOK,
            kSCStatusFailed,
            kSCStatusInvalidArgument,
            kSCStatusAccessError,
            kSCStatusNoKey,
            kSCStatusKeyExists,
            kSCStatusLocked,
            kSCStatusNeedLock,
            kSCStatusNoStoreSession,
            kSCStatusNoStoreServer,
            kSCStatusNotifierActive,
            kSCStatusNoPrefsSession,
            kSCStatusPrefsBusy,
            kSCStatusNoConfigFile,
            kSCStatusNoLink,
            kSCStatusStale,
            kSCStatusMaxLink,
            kSCStatusReachabilityUnknown,
            kSCStatusConnectionNoService,
            kSCStatusConnectionIgnore,
            9999,
        ];
        for code in codes {
            let s = error_string(code);
            let cs = error_cstr(code).to_str().unwrap();
            assert!(!s.is_empty());
            assert_eq!(s, cs);
        }
        assert_eq!(error_string(kSCStatusOK), "Success!");
        assert_eq!(error_string(9999), "Unknown status");
    }

    #[test]
    fn last_error_tracking() {
        set_last_error(kSCStatusNoKey);
        assert_eq!(last_error(), kSCStatusNoKey);
        set_last_error(kSCStatusOK);
        assert_eq!(last_error(), kSCStatusOK);
    }
}
