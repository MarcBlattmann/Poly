//! API sets: Poly's mapping from API-set contract names to the DLLs that
//! host them (ADR 0071).
//!
//! Learn ("Windows API sets", "API set loader operation"): a name starting
//! with `api-` or `ext-` names a contract, not a file; the loader resolves
//! it to a host DLL before searching for files. `ext-` contracts are
//! optional extensions that may be missing (`ApiSetQueryApiSetPresence`).
//! Which DLL hosts which contract is the system's business; the host DLLs
//! here are Poly's own (ADR 0055), so the table is ours. A name is matched
//! without its `.dll` and without its last hyphenated number (the version's
//! last part: `api-ms-win-core-file-l1-2-4` → `api-ms-win-core-file-l1-2`),
//! ignoring case, against the longest matching prefix below.

/// Contract prefixes and their host DLLs; the first (longest) match wins.
/// `None`: the contract family is not hosted (absent).
pub const TABLE: &[(&str, Option<&str>)] = &[
    ("api-ms-win-core-rtlsupport-", Some("ntdll.dll")),
    ("api-ms-win-crt-", Some("ucrtbase.dll")),
    ("api-ms-win-security-base-", Some("kernelbase.dll")),
    ("api-ms-win-eventing-provider-", Some("kernelbase.dll")),
    // COM and the Windows Runtime live in combase.dll on Windows; ours are in ole32.dll (ADR 0155).
    ("api-ms-win-core-winrt-", Some("ole32.dll")),
    ("api-ms-win-core-com-", Some("ole32.dll")),
    // The per-monitor DPI functions (shcore.dll on Windows) are user32's here.
    ("api-ms-win-shcore-scaling-", Some("user32.dll")),
    // `CommandLineToArgvW` by contract (shcore.dll on Windows: Chrome's processes load
    // `api-ms-win-downlevel-shell32-l1-1-0.dll` for it before they fall back to shell32).
    ("api-ms-win-downlevel-shell32-", Some("shell32.dll")),
    // `CallNtPowerInformation` and the power-setting functions by contract (powrprof.dll on
    // Windows too; ADR 0155, step 9).
    ("api-ms-win-power-", Some("powrprof.dll")),
    // The contracts the Windows applications import (ADR 0155, step 10): the user-interface, shell, app-model and
    // Windows Runtime ones are hosted by the DLL of ours that has the functions; the `ext-` ones stay absent
    // (programs probe them and fall back).
    ("api-ms-win-ntuser-", Some("user32.dll")),
    ("api-ms-win-rtcore-ntuser-", Some("user32.dll")),
    ("api-ms-win-shcore-", Some("shcore.dll")),
    ("api-ms-win-shell-", Some("shell32.dll")),
    ("api-ms-win-appmodel-", Some("kernelbase.dll")),
    ("api-ms-win-ro-", Some("ole32.dll")),
    ("api-ms-win-core-", Some("kernelbase.dll")),
    ("api-ms-win-security-", Some("advapi32.dll")),
    ("api-ms-win-eventing-", Some("advapi32.dll")),
    ("ext-ms-", None),
];

/// What an API-set name resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiSet {
    /// Not an API-set name: a file name to search for.
    NotApiSet,
    /// A contract hosted by this DLL.
    Host(&'static str),
    /// A contract Poly does not host.
    Absent,
}

#[inline]
fn lower(c: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c }
}

/// Case-insensitive comparison of a UTF-16 slice against a lowercase ASCII string (zero allocations).
#[inline]
fn eq_ascii_lower(name: &[u16], ascii_lower: &str) -> bool {
    let b = ascii_lower.as_bytes();
    name.len() == b.len() && name.iter().zip(b).all(|(&c, &a)| lower(c) == u16::from(a))
}

/// Whether `name` starts with `prefix` (a lowercase ASCII string), ignoring ASCII case.
#[inline]
fn starts_ascii_lower(name: &[u16], prefix: &str) -> bool {
    let b = prefix.as_bytes();
    name.len() >= b.len() && name.iter().zip(b).all(|(&c, &a)| lower(c) == u16::from(a))
}

/// Whether `name` ends with `suffix` (a lowercase ASCII string), ignoring ASCII case.
#[inline]
fn ends_ascii_lower(name: &[u16], suffix: &str) -> bool {
    let b = suffix.as_bytes();
    name.len() >= b.len() && name[name.len() - b.len()..].iter().zip(b).all(|(&c, &a)| lower(c) == u16::from(a))
}

/// The contract name slice to match: without `.dll`, without the last `-<number>`.
fn contract_slice(mut name: &[u16]) -> &[u16] {
    if ends_ascii_lower(name, ".dll") {
        name = &name[..name.len() - 4];
    }
    if let Some(dash) = name.iter().rposition(|&c| c == u16::from(b'-'))
        && dash + 1 < name.len()
        && name[dash + 1..].iter().all(|&c| (b'0' as u16..=b'9' as u16).contains(&c))
    {
        name = &name[..dash];
    }
    name
}

/// Resolve a module name (a base name, no path) that may be an API set.
pub fn resolve(name: &[u16]) -> ApiSet {
    // `shfolder.dll` is the redistributable that gave old systems `SHGetFolderPath` (Learn, "SHGetFolderPathW":
    // "Minimum supported client: ... Shfolder.dll"); a system that has the function in `shell32.dll` has
    // `shfolder.dll` forward to it. Programs import it by name, so it is an alias of `shell32.dll` here.
    if eq_ascii_lower(name, "shfolder.dll") {
        return ApiSet::Host("shell32.dll");
    }
    if !starts_ascii_lower(name, "api-") && !starts_ascii_lower(name, "ext-") {
        return ApiSet::NotApiSet;
    }
    let c = contract_slice(name);
    for &(prefix, host) in TABLE {
        if starts_ascii_lower(c, prefix) {
            return host.map_or(ApiSet::Absent, ApiSet::Host);
        }
    }
    ApiSet::Absent
}

/// `ApiSetQueryApiSetPresence`: whether a contract is hosted.
pub fn present(name: &[u16]) -> bool {
    matches!(resolve(name), ApiSet::Host(_))
}

#[cfg(test)]
extern crate alloc;

#[cfg(test)]
fn contract(name: &[u16]) -> alloc::vec::Vec<u16> {
    contract_slice(name).iter().map(|&c| lower(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> alloc::vec::Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn contracts_resolve_to_their_hosts() {
        assert_eq!(resolve(&w("api-ms-win-crt-runtime-l1-1-0.dll")), ApiSet::Host("ucrtbase.dll"));
        assert_eq!(resolve(&w("API-MS-WIN-CRT-STDIO-L1-1-0")), ApiSet::Host("ucrtbase.dll"));
        assert_eq!(resolve(&w("SHFOLDER.DLL")), ApiSet::Host("shell32.dll"));
        assert_eq!(resolve(&w("shfolder.dll.bak")), ApiSet::NotApiSet);
        assert_eq!(resolve(&w("api-ms-win-core-file-l1-2-4.dll")), ApiSet::Host("kernelbase.dll"));
        assert_eq!(resolve(&w("api-ms-win-core-rtlsupport-l1-1-0.dll")), ApiSet::Host("ntdll.dll"));
        assert_eq!(resolve(&w("api-ms-win-security-base-l1-2-0.dll")), ApiSet::Host("kernelbase.dll"));
        assert_eq!(resolve(&w("api-ms-win-security-lsalookup-l1-1-0.dll")), ApiSet::Host("advapi32.dll"));
        assert_eq!(resolve(&w("api-ms-win-core-winrt-l1-1-0.dll")), ApiSet::Host("ole32.dll"));
        assert_eq!(resolve(&w("api-ms-win-core-winrt-string-l1-1-0.dll")), ApiSet::Host("ole32.dll"));
        assert_eq!(resolve(&w("api-ms-win-core-com-l1-1-3.dll")), ApiSet::Host("ole32.dll"));
        assert_eq!(resolve(&w("api-ms-win-shcore-scaling-l1-1-1.dll")), ApiSet::Host("user32.dll"));
        assert_eq!(resolve(&w("api-ms-win-downlevel-shell32-l1-1-0.dll")), ApiSet::Host("shell32.dll"));
        assert_eq!(resolve(&w("api-ms-win-power-base-l1-1-0.dll")), ApiSet::Host("powrprof.dll"));
        assert_eq!(resolve(&w("api-ms-win-power-setting-l1-1-0.dll")), ApiSet::Host("powrprof.dll"));
        assert_eq!(resolve(&w("api-ms-win-core-realtime-l1-1-1.dll")), ApiSet::Host("kernelbase.dll"));
        assert_eq!(resolve(&w("api-ms-win-ntuser-sysparams-l1-1-0.dll")), ApiSet::Host("user32.dll"));
        assert_eq!(resolve(&w("api-ms-win-shcore-obsolete-l1-1-0.dll")), ApiSet::Host("shcore.dll"));
        assert_eq!(resolve(&w("api-ms-win-shell-namespace-l1-1-0.dll")), ApiSet::Host("shell32.dll"));
        assert_eq!(resolve(&w("api-ms-win-appmodel-runtime-l1-1-1.dll")), ApiSet::Host("kernelbase.dll"));
        assert_eq!(resolve(&w("api-ms-win-ro-typeresolution-l1-1-0.dll")), ApiSet::Host("ole32.dll"));
        assert_eq!(resolve(&w("ext-ms-win-ntuser-window-l1-1-0.dll")), ApiSet::Absent);
        assert_eq!(resolve(&w("api-ms-win-unknown-l1-1-0.dll")), ApiSet::Absent);
        assert_eq!(resolve(&w("kernel32.dll")), ApiSet::NotApiSet);
        assert_eq!(resolve(&w("apiary.dll")), ApiSet::NotApiSet);
        assert!(present(&w("api-ms-win-crt-math-l1-1-0")));
        assert!(!present(&w("ext-ms-win-foo-l1-1-0")));
    }

    #[test]
    fn the_last_version_number_is_ignored() {
        assert_eq!(contract(&w("api-ms-win-core-file-l1-2-4.dll")), w("api-ms-win-core-file-l1-2"));
        assert_eq!(contract(&w("api-ms-win-core-file-l1-2-x")), w("api-ms-win-core-file-l1-2-x"));
        assert_eq!(contract(&w("api-")), w("api-"));
    }

    #[test]
    fn longest_prefixes_come_first() {
        for (i, (a, _)) in TABLE.iter().enumerate() {
            for (b, _) in &TABLE[i + 1..] {
                assert!(!b.starts_with(a), "{b} is shadowed by {a}");
            }
        }
    }
}
