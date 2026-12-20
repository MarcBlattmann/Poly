//! `NSFileManager` Cocoa error code mapping (`<Foundation/FoundationErrors.h>`)
//! and intermediate directory enumeration.

use alloc::string::String;
use alloc::vec::Vec;

/// `NSFileNoSuchFileError` (4).
pub const NS_FILE_NO_SUCH_FILE_ERROR: isize = 4;
/// `NSFileReadUnknownError` (256).
pub const NS_FILE_READ_UNKNOWN_ERROR: isize = 256;
/// `NSFileReadNoPermissionError` (257).
pub const NS_FILE_READ_NO_PERMISSION_ERROR: isize = 257;
/// `NSFileReadNoSuchFileError` (260).
pub const NS_FILE_READ_NO_SUCH_FILE_ERROR: isize = 260;
/// `NSFileWriteUnknownError` (512).
pub const NS_FILE_WRITE_UNKNOWN_ERROR: isize = 512;
/// `NSFileWriteNoPermissionError` (513).
pub const NS_FILE_WRITE_NO_PERMISSION_ERROR: isize = 513;
/// `NSFileWriteFileExistsError` (516).
pub const NS_FILE_WRITE_FILE_EXISTS_ERROR: isize = 516;

const EPERM: i32 = 1;
const ENOENT: i32 = 2;
const EACCES: i32 = 13;
const EEXIST: i32 = 17;
const ENOTDIR: i32 = 20;

/// Maps a Darwin/POSIX `errno` from directory creation to an `NSCocoaErrorDomain` code.
#[must_use]
pub const fn errno_to_cocoa_create_dir(errno: i32) -> isize {
    match errno {
        ENOENT | ENOTDIR => NS_FILE_NO_SUCH_FILE_ERROR,
        EEXIST => NS_FILE_WRITE_FILE_EXISTS_ERROR,
        EACCES | EPERM => NS_FILE_WRITE_NO_PERMISSION_ERROR,
        _ => NS_FILE_WRITE_UNKNOWN_ERROR,
    }
}

/// Maps a Darwin/POSIX `errno` from item removal to an `NSCocoaErrorDomain` code.
#[must_use]
pub const fn errno_to_cocoa_remove(errno: i32) -> isize {
    match errno {
        ENOENT => NS_FILE_NO_SUCH_FILE_ERROR,
        EACCES | EPERM => NS_FILE_WRITE_NO_PERMISSION_ERROR,
        _ => NS_FILE_WRITE_UNKNOWN_ERROR,
    }
}

/// Returns every intermediate directory prefix (inclusive of `path`) in
/// top-down creation order for `createDirectoryAtPath:withIntermediateDirectories:`.
///
/// Duplicate and trailing slashes are collapsed. Returns an empty vector for
/// `""` and root-only paths (`"/"`, `"///"`).
#[must_use]
pub fn intermediate_dirs(path: &str) -> Vec<String> {
    let is_abs = path.starts_with('/');
    let mut out = Vec::new();
    let mut acc = String::new();
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        if is_abs || !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        out.push(acc.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn create_dir_errno_mapping() {
        assert_eq!(errno_to_cocoa_create_dir(ENOENT), NS_FILE_NO_SUCH_FILE_ERROR);
        assert_eq!(errno_to_cocoa_create_dir(ENOTDIR), NS_FILE_NO_SUCH_FILE_ERROR);
        assert_eq!(errno_to_cocoa_create_dir(EEXIST), NS_FILE_WRITE_FILE_EXISTS_ERROR);
        assert_eq!(errno_to_cocoa_create_dir(EACCES), NS_FILE_WRITE_NO_PERMISSION_ERROR);
        assert_eq!(errno_to_cocoa_create_dir(EPERM), NS_FILE_WRITE_NO_PERMISSION_ERROR);
        assert_eq!(errno_to_cocoa_create_dir(28), NS_FILE_WRITE_UNKNOWN_ERROR);
    }

    #[test]
    fn remove_errno_mapping() {
        assert_eq!(errno_to_cocoa_remove(ENOENT), NS_FILE_NO_SUCH_FILE_ERROR);
        assert_eq!(errno_to_cocoa_remove(EACCES), NS_FILE_WRITE_NO_PERMISSION_ERROR);
        assert_eq!(errno_to_cocoa_remove(EPERM), NS_FILE_WRITE_NO_PERMISSION_ERROR);
        assert_eq!(errno_to_cocoa_remove(66), NS_FILE_WRITE_UNKNOWN_ERROR);
    }

    #[test]
    fn intermediate_dirs_cases() {
        assert_eq!(intermediate_dirs("/a/b/c"), vec!["/a", "/a/b", "/a/b/c"]);
        assert_eq!(intermediate_dirs("a/b/c"), vec!["a", "a/b", "a/b/c"]);
        assert_eq!(intermediate_dirs("/a//b///c/"), vec!["/a", "/a/b", "/a/b/c"]);
        assert_eq!(intermediate_dirs("a//b/c//"), vec!["a", "a/b", "a/b/c"]);
        assert_eq!(intermediate_dirs("/a"), vec!["/a"]);
        assert_eq!(intermediate_dirs("a"), vec!["a"]);
        assert!(intermediate_dirs("/").is_empty());
        assert!(intermediate_dirs("///").is_empty());
        assert!(intermediate_dirs("").is_empty());
    }
}
