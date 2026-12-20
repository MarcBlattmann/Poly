//! `NSSearchPathForDirectoriesInDomains` logic (`<Foundation/NSPathUtilities.h>`).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// `NSSearchPathDirectory` directory identifiers (`<Foundation/NSPathUtilities.h>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NSSearchPathDirectory;

impl NSSearchPathDirectory {
    pub const APPLICATION: usize = 1;
    pub const DEVELOPER_APPLICATION: usize = 3;
    pub const ADMIN_APPLICATION: usize = 4;
    pub const LIBRARY: usize = 5;
    pub const USER: usize = 7;
    pub const DOCUMENT: usize = 9;
    pub const DESKTOP: usize = 12;
    pub const CACHES: usize = 13;
    pub const APPLICATION_SUPPORT: usize = 14;
    pub const DOWNLOADS: usize = 15;
    pub const MOVIES: usize = 17;
    pub const MUSIC: usize = 18;
    pub const PICTURES: usize = 19;
}

/// `NSSearchPathDomainMask` domain bitflags (`<Foundation/NSPathUtilities.h>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NSSearchPathDomainMask;

impl NSSearchPathDomainMask {
    pub const USER: usize = 1;
    pub const LOCAL: usize = 2;
    pub const NETWORK: usize = 4;
    pub const SYSTEM: usize = 8;
    pub const ALL: usize = 0x0ffff;
}

fn prefixed(prefix: &str, suffix: &str) -> String {
    let p = prefix.trim_end_matches('/');
    if p.is_empty() { format!("/{suffix}") } else { format!("{p}/{suffix}") }
}

/// Computes `NSSearchPathForDirectoriesInDomains(directory, domain_mask, expand_tilde)`
/// using `home` as the current user's home directory.
///
/// Domains are ordered: User (`1`), Local (`2`), Network (`4`), System (`8`).
/// Returns an empty vector if `domain_mask == 0` or if `directory` has no
/// entries in any requested domain.
#[must_use]
pub fn search_paths(directory: usize, domain_mask: usize, expand_tilde: bool, home: &str) -> Vec<String> {
    if domain_mask == 0 {
        return Vec::new();
    }

    let mut out = Vec::new();

    if domain_mask & NSSearchPathDomainMask::USER != 0 {
        let prefix = if expand_tilde { home } else { "~" };
        let suffix = match directory {
            NSSearchPathDirectory::APPLICATION => Some("Applications"),
            NSSearchPathDirectory::DEVELOPER_APPLICATION => Some("Developer/Applications"),
            NSSearchPathDirectory::ADMIN_APPLICATION => Some("Applications/Utilities"),
            NSSearchPathDirectory::LIBRARY => Some("Library"),
            NSSearchPathDirectory::DOCUMENT => Some("Documents"),
            NSSearchPathDirectory::DESKTOP => Some("Desktop"),
            NSSearchPathDirectory::CACHES => Some("Library/Caches"),
            NSSearchPathDirectory::APPLICATION_SUPPORT => Some("Library/Application Support"),
            NSSearchPathDirectory::DOWNLOADS => Some("Downloads"),
            NSSearchPathDirectory::MOVIES => Some("Movies"),
            NSSearchPathDirectory::MUSIC => Some("Music"),
            NSSearchPathDirectory::PICTURES => Some("Pictures"),
            _ => None,
        };
        if let Some(s) = suffix {
            out.push(prefixed(prefix, s));
        }
    }

    if domain_mask & NSSearchPathDomainMask::LOCAL != 0 {
        let path = match directory {
            NSSearchPathDirectory::APPLICATION => Some("/Applications"),
            NSSearchPathDirectory::DEVELOPER_APPLICATION => Some("/Developer/Applications"),
            NSSearchPathDirectory::ADMIN_APPLICATION => Some("/Applications/Utilities"),
            NSSearchPathDirectory::LIBRARY => Some("/Library"),
            NSSearchPathDirectory::USER => Some("/Users"),
            NSSearchPathDirectory::CACHES => Some("/Library/Caches"),
            NSSearchPathDirectory::APPLICATION_SUPPORT => Some("/Library/Application Support"),
            _ => None,
        };
        if let Some(p) = path {
            out.push(String::from(p));
        }
    }

    if domain_mask & NSSearchPathDomainMask::NETWORK != 0 {
        let path = match directory {
            NSSearchPathDirectory::APPLICATION => Some("/Network/Applications"),
            NSSearchPathDirectory::DEVELOPER_APPLICATION => Some("/Network/Developer/Applications"),
            NSSearchPathDirectory::ADMIN_APPLICATION => Some("/Network/Applications/Utilities"),
            NSSearchPathDirectory::LIBRARY => Some("/Network/Library"),
            NSSearchPathDirectory::USER => Some("/Network/Users"),
            _ => None,
        };
        if let Some(p) = path {
            out.push(String::from(p));
        }
    }

    if domain_mask & NSSearchPathDomainMask::SYSTEM != 0 {
        let path = match directory {
            NSSearchPathDirectory::APPLICATION => Some("/System/Applications"),
            NSSearchPathDirectory::LIBRARY => Some("/System/Library"),
            NSSearchPathDirectory::CACHES => Some("/System/Library/Caches"),
            _ => None,
        };
        if let Some(p) = path {
            out.push(String::from(p));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn empty_domain_returns_empty() {
        assert!(search_paths(NSSearchPathDirectory::LIBRARY, 0, true, "/Users/u").is_empty());
    }

    #[test]
    fn library_all_domains_order_and_tilde() {
        assert_eq!(
            search_paths(NSSearchPathDirectory::LIBRARY, NSSearchPathDomainMask::ALL, true, "/Users/alice",),
            vec!["/Users/alice/Library", "/Library", "/Network/Library", "/System/Library",]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::LIBRARY, NSSearchPathDomainMask::ALL, false, "/Users/alice",),
            vec!["~/Library", "/Library", "/Network/Library", "/System/Library"]
        );
    }

    #[test]
    fn user_only_directories() {
        let h = "/Users/bob";
        assert_eq!(
            search_paths(NSSearchPathDirectory::DOCUMENT, NSSearchPathDomainMask::ALL, true, h),
            vec!["/Users/bob/Documents"]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::DESKTOP, NSSearchPathDomainMask::ALL, true, h),
            vec!["/Users/bob/Desktop"]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::DOWNLOADS, NSSearchPathDomainMask::ALL, true, h),
            vec!["/Users/bob/Downloads"]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::MOVIES, NSSearchPathDomainMask::USER, true, h),
            vec!["/Users/bob/Movies"]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::MUSIC, NSSearchPathDomainMask::USER, true, h),
            vec!["/Users/bob/Music"]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::PICTURES, NSSearchPathDomainMask::USER, false, h),
            vec!["~/Pictures"]
        );
    }

    #[test]
    fn caches_and_application_support() {
        assert_eq!(
            search_paths(NSSearchPathDirectory::CACHES, NSSearchPathDomainMask::ALL, true, "/Users/u",),
            vec!["/Users/u/Library/Caches", "/Library/Caches", "/System/Library/Caches"]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::APPLICATION_SUPPORT, NSSearchPathDomainMask::ALL, true, "/Users/u",),
            vec!["/Users/u/Library/Application Support", "/Library/Application Support"]
        );
    }

    #[test]
    fn application_and_user_directories() {
        assert_eq!(
            search_paths(NSSearchPathDirectory::APPLICATION, NSSearchPathDomainMask::ALL, true, "/Users/u/",),
            vec!["/Users/u/Applications", "/Applications", "/Network/Applications", "/System/Applications",]
        );
        assert_eq!(
            search_paths(NSSearchPathDirectory::USER, NSSearchPathDomainMask::ALL, true, "/Users/u",),
            vec!["/Users", "/Network/Users"]
        );
        assert_eq!(
            search_paths(
                NSSearchPathDirectory::LIBRARY,
                NSSearchPathDomainMask::SYSTEM | NSSearchPathDomainMask::LOCAL,
                true,
                "/Users/u",
            ),
            vec!["/Library", "/System/Library"]
        );
    }
}
