//! `NSOperatingSystemVersion` and `NSProcessInfo` OS version helpers
//! (`<Foundation/NSProcessInfo.h>`).

use alloc::format;
use alloc::string::String;

/// ABI-compatible `NSOperatingSystemVersion` (`majorVersion`, `minorVersion`,
/// `patchVersion` as `NSInteger`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperatingSystemVersion {
    pub major: isize,
    pub minor: isize,
    pub patch: isize,
}

/// Default macOS version reported by Poly's Foundation (`15.0.0`).
pub const DEFAULT_OS_VERSION: OperatingSystemVersion = OperatingSystemVersion { major: 15, minor: 0, patch: 0 };

/// Default macOS build string paired with [`DEFAULT_OS_VERSION`].
pub const DEFAULT_OS_BUILD: &str = "24A335";

/// Returns `true` if `current` is lexicographically greater than or equal to
/// `min` (`-[NSProcessInfo isOperatingSystemAtLeastVersion:]`).
#[must_use]
pub const fn is_at_least(current: OperatingSystemVersion, min: OperatingSystemVersion) -> bool {
    if current.major != min.major {
        return current.major > min.major;
    }
    if current.minor != min.minor {
        return current.minor > min.minor;
    }
    current.patch >= min.patch
}

/// Formats `-[NSProcessInfo operatingSystemVersionString]`.
///
/// Renders `"Version major.minor (Build <build>)"` when `patch == 0`, or
/// `"Version major.minor.patch (Build <build>)"` when `patch > 0`.
/// If `build` is empty, the `" (Build ...)"` suffix is omitted.
#[must_use]
pub fn version_string(v: OperatingSystemVersion, build: &str) -> String {
    if v.patch > 0 {
        if build.is_empty() {
            format!("Version {}.{}.{}", v.major, v.minor, v.patch)
        } else {
            format!("Version {}.{}.{} (Build {build})", v.major, v.minor, v.patch)
        }
    } else if build.is_empty() {
        format!("Version {}.{}", v.major, v.minor)
    } else {
        format!("Version {}.{} (Build {build})", v.major, v.minor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_version_and_comparison() {
        let v = DEFAULT_OS_VERSION;
        assert_eq!(v, OperatingSystemVersion { major: 15, minor: 0, patch: 0 });
        assert!(is_at_least(v, OperatingSystemVersion { major: 13, minor: 0, patch: 0 }));
        assert!(is_at_least(v, OperatingSystemVersion { major: 15, minor: 0, patch: 0 }));
        assert!(!is_at_least(v, OperatingSystemVersion { major: 15, minor: 0, patch: 1 }));
        assert!(!is_at_least(v, OperatingSystemVersion { major: 15, minor: 1, patch: 0 }));
        assert!(!is_at_least(v, OperatingSystemVersion { major: 16, minor: 0, patch: 0 }));

        let v2 = OperatingSystemVersion { major: 14, minor: 5, patch: 2 };
        assert!(is_at_least(v2, OperatingSystemVersion { major: 14, minor: 5, patch: 1 }));
        assert!(is_at_least(v2, OperatingSystemVersion { major: 14, minor: 4, patch: 99 }));
        assert!(!is_at_least(v2, OperatingSystemVersion { major: 14, minor: 5, patch: 3 }));
        assert!(!is_at_least(v2, OperatingSystemVersion { major: 14, minor: 6, patch: 0 }));
    }

    #[test]
    fn version_string_formatting() {
        assert_eq!(version_string(DEFAULT_OS_VERSION, DEFAULT_OS_BUILD), "Version 15.0 (Build 24A335)");
        assert_eq!(
            version_string(OperatingSystemVersion { major: 15, minor: 2, patch: 1 }, "24C101"),
            "Version 15.2.1 (Build 24C101)"
        );
        assert_eq!(version_string(DEFAULT_OS_VERSION, ""), "Version 15.0");
        assert_eq!(version_string(OperatingSystemVersion { major: 14, minor: 7, patch: 3 }, ""), "Version 14.7.3");
    }
}
