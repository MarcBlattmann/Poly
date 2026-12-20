//! `NSString` POSIX path manipulation matching Apple Foundation semantics
//! (`<Foundation/NSPathUtilities.h>`).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Returns the last path component of `path` (`-[NSString lastPathComponent]`).
///
/// Trailing slashes are ignored unless the entire path consists solely of
/// slashes, in which case `"/"` is returned. An empty string yields `""`.
#[must_use]
pub fn last_path_component(path: &str) -> &str {
    if path.is_empty() {
        return "";
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    match trimmed.rfind('/') {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Returns the path extension of `path` (`-[NSString pathExtension]`).
///
/// Inspects only [`last_path_component`]. Leading dots (e.g. `".hidden"`),
/// trailing dots (e.g. `"a."`), and dots in parent directories (e.g.
/// `"/d.x/f"`) yield `""`.
#[must_use]
pub fn path_extension(path: &str) -> &str {
    let comp = last_path_component(path);
    if comp.is_empty() || comp == "/" {
        return "";
    }
    match comp.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < comp.len() => &comp[dot + 1..],
        _ => "",
    }
}

/// Deletes the last path component (`-[NSString stringByDeletingLastPathComponent]`).
#[must_use]
pub fn string_by_deleting_last_path_component(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::from("/");
    }
    match trimmed.rfind('/') {
        None => String::new(),
        Some(idx) => {
            let parent = trimmed[..idx].trim_end_matches('/');
            if parent.is_empty() { String::from("/") } else { String::from(parent) }
        }
    }
}

/// Deletes the path extension from the last path component
/// (`-[NSString stringByDeletingPathExtension]`).
#[must_use]
pub fn string_by_deleting_path_extension(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::from("/");
    }
    let comp_start = trimmed.rfind('/').map_or(0, |i| i + 1);
    let comp = &trimmed[comp_start..];
    if let Some(dot) = comp.rfind('.')
        && dot > 0
        && dot + 1 < comp.len()
    {
        return String::from(&trimmed[..comp_start + dot]);
    }
    String::from(trimmed)
}

/// Appends a path component to `base` (`-[NSString stringByAppendingPathComponent:]`).
///
/// Normalizes boundary slashes without resolving `.` or `..` segments.
#[must_use]
pub fn string_by_appending_path_component(base: &str, comp: &str) -> String {
    if base.is_empty() {
        if comp.is_empty() {
            return String::new();
        }
        let trimmed = comp.trim_end_matches('/');
        return if trimmed.is_empty() { String::from("/") } else { String::from(trimmed) };
    }

    let base_trimmed = base.trim_end_matches('/');
    let base_is_root = base_trimmed.is_empty();
    let comp_trimmed = comp.trim_matches('/');

    if comp_trimmed.is_empty() {
        return if base_is_root { String::from("/") } else { String::from(base_trimmed) };
    }

    if base_is_root {
        let mut out = String::with_capacity(1 + comp_trimmed.len());
        out.push('/');
        out.push_str(comp_trimmed);
        out
    } else {
        let mut out = String::with_capacity(base_trimmed.len() + 1 + comp_trimmed.len());
        out.push_str(base_trimmed);
        out.push('/');
        out.push_str(comp_trimmed);
        out
    }
}

/// Appends a path extension to `base` (`-[NSString stringByAppendingPathExtension:]`).
///
/// Returns `base` unchanged if `ext` is empty or if `base` is empty or root.
#[must_use]
pub fn string_by_appending_path_extension(base: &str, ext: &str) -> String {
    if ext.is_empty() {
        return String::from(base);
    }
    let trimmed = base.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::from(base);
    }
    let mut out = String::with_capacity(trimmed.len() + 1 + ext.len());
    out.push_str(trimmed);
    out.push('.');
    out.push_str(ext);
    out
}

/// Splits `path` into Foundation-style path components (`-[NSString pathComponents]`).
///
/// A leading slash produces an initial `"/"` element; a trailing slash on a
/// non-root path produces a trailing `"/"` element.
#[must_use]
pub fn path_components(path: &str) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if path.starts_with('/') {
        out.push(String::from("/"));
    }
    let mut has_segment = false;
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        has_segment = true;
        out.push(String::from(seg));
    }
    if has_segment && path.ends_with('/') {
        out.push(String::from("/"));
    }
    out
}

/// Joins path components into a path (`+[NSString pathWithComponents:]`).
#[must_use]
pub fn path_with_components(components: &[&str]) -> String {
    if components.is_empty() {
        return String::new();
    }
    let is_abs = components[0].starts_with('/');
    let mut out = String::new();
    let mut any = false;
    for &comp in components {
        let trimmed = comp.trim_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        if any || is_abs {
            out.push('/');
        }
        out.push_str(trimmed);
        any = true;
    }
    if !any && is_abs {
        out.push('/');
    }
    out
}

/// Returns whether `path` is an absolute POSIX path (`-[NSString isAbsolutePath]`).
#[must_use]
pub fn is_absolute_path(path: &str) -> bool {
    path.starts_with('/')
}

/// Expands a leading `~` or `~/` using `home` (`-[NSString stringByExpandingTildeInPath]`).
#[must_use]
pub fn expand_tilde(path: &str, home: &str) -> String {
    if path == "~" {
        return String::from(home);
    }
    if let Some(rest) = path.strip_prefix("~/") {
        let h = home.trim_end_matches('/');
        if h.is_empty() {
            return format!("/{rest}");
        }
        return format!("{h}/{rest}");
    }
    String::from(path)
}

/// Abbreviates a leading `home` prefix to `~` (`-[NSString stringByAbbreviatingWithTildeInPath]`).
#[must_use]
pub fn abbreviate_with_tilde(path: &str, home: &str) -> String {
    if home.is_empty() {
        return String::from(path);
    }
    let home_clean = home.trim_end_matches('/');
    if home_clean.is_empty() {
        if path == "/" {
            return String::from("~");
        }
        if let Some(rest) = path.strip_prefix('/') {
            return format!("~/{rest}");
        }
        return String::from(path);
    }
    if path == home || path == home_clean {
        return String::from("~");
    }
    if let Some(rest) = path.strip_prefix(home_clean)
        && rest.starts_with('/')
    {
        return format!("~{rest}");
    }
    String::from(path)
}

/// Standardizes `path` by expanding a leading `~`, collapsing redundant
/// slashes, and resolving `.` and `..` segments
/// (`-[NSString stringByStandardizingPath]`).
#[must_use]
pub fn string_by_standardizing_path(path: &str, home: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let expanded = expand_tilde(path, home);
    if expanded.is_empty() {
        return String::new();
    }
    let is_abs = expanded.starts_with('/');
    let mut stack: Vec<&str> = Vec::new();
    for seg in expanded.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if stack.last().is_some_and(|&top| top != "..") {
                    stack.pop();
                } else if !is_abs {
                    stack.push("..");
                }
            }
            _ => stack.push(seg),
        }
    }
    if is_abs {
        if stack.is_empty() {
            return String::from("/");
        }
        let mut out = String::new();
        for seg in stack {
            out.push('/');
            out.push_str(seg);
        }
        out
    } else if stack.is_empty() {
        String::from(".")
    } else {
        stack.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn last_component_cases() {
        assert_eq!(last_path_component("/a/b/c.txt"), "c.txt");
        assert_eq!(last_path_component("/a/b/"), "b");
        assert_eq!(last_path_component("//a//"), "a");
        assert_eq!(last_path_component("a/b"), "b");
        assert_eq!(last_path_component("/a"), "a");
        assert_eq!(last_path_component("file"), "file");
        assert_eq!(last_path_component("/"), "/");
        assert_eq!(last_path_component("///"), "/");
        assert_eq!(last_path_component(""), "");
        assert_eq!(last_path_component("a/"), "a");
    }

    #[test]
    fn extension_cases() {
        assert_eq!(path_extension("a.txt"), "txt");
        assert_eq!(path_extension("a.tar.gz"), "gz");
        assert_eq!(path_extension(".hidden"), "");
        assert_eq!(path_extension("/.hidden"), "");
        assert_eq!(path_extension(".hidden.txt"), "txt");
        assert_eq!(path_extension("a."), "");
        assert_eq!(path_extension("/d.x/f"), "");
        assert_eq!(path_extension("/a/b.txt/"), "txt");
        assert_eq!(path_extension("."), "");
        assert_eq!(path_extension(".."), "");
        assert_eq!(path_extension("/"), "");
        assert_eq!(path_extension(""), "");
    }

    #[test]
    fn deleting_last_component_cases() {
        assert_eq!(string_by_deleting_last_path_component("/a/b/c"), "/a/b");
        assert_eq!(string_by_deleting_last_path_component("/a"), "/");
        assert_eq!(string_by_deleting_last_path_component("a"), "");
        assert_eq!(string_by_deleting_last_path_component("/"), "/");
        assert_eq!(string_by_deleting_last_path_component("///"), "/");
        assert_eq!(string_by_deleting_last_path_component("/a/b/"), "/a");
        assert_eq!(string_by_deleting_last_path_component(""), "");
        assert_eq!(string_by_deleting_last_path_component("//a//"), "/");
        assert_eq!(string_by_deleting_last_path_component("/a//b/"), "/a");
        assert_eq!(string_by_deleting_last_path_component("a/b"), "a");
        assert_eq!(string_by_deleting_last_path_component("a/"), "");
    }

    #[test]
    fn deleting_extension_cases() {
        assert_eq!(string_by_deleting_path_extension("a.txt"), "a");
        assert_eq!(string_by_deleting_path_extension("a.tar.gz"), "a.tar");
        assert_eq!(string_by_deleting_path_extension(".hidden"), ".hidden");
        assert_eq!(string_by_deleting_path_extension("/d.x/f"), "/d.x/f");
        assert_eq!(string_by_deleting_path_extension("a."), "a.");
        assert_eq!(string_by_deleting_path_extension("/a/b.txt/"), "/a/b");
        assert_eq!(string_by_deleting_path_extension("/a/.hidden.txt/"), "/a/.hidden");
        assert_eq!(string_by_deleting_path_extension("/"), "/");
        assert_eq!(string_by_deleting_path_extension(""), "");
    }

    #[test]
    fn appending_component_cases() {
        assert_eq!(string_by_appending_path_component("/usr/local", "bin"), "/usr/local/bin");
        assert_eq!(string_by_appending_path_component("/usr/local/", "bin"), "/usr/local/bin");
        assert_eq!(string_by_appending_path_component("/usr/local", "/bin"), "/usr/local/bin");
        assert_eq!(string_by_appending_path_component("/a//", "b"), "/a/b");
        assert_eq!(string_by_appending_path_component("/", "x"), "/x");
        assert_eq!(string_by_appending_path_component("rel", "x"), "rel/x");
        assert_eq!(string_by_appending_path_component("/usr/local", ""), "/usr/local");
        assert_eq!(string_by_appending_path_component("/usr/local/", ""), "/usr/local");
        assert_eq!(string_by_appending_path_component("", "bin"), "bin");
        assert_eq!(string_by_appending_path_component("/usr/local", "a/b"), "/usr/local/a/b");
        assert_eq!(string_by_appending_path_component("/usr/local", "../x"), "/usr/local/../x");
        assert_eq!(string_by_appending_path_component("/", ""), "/");
        assert_eq!(string_by_appending_path_component("", ""), "");
        assert_eq!(string_by_appending_path_component("", "/bin"), "/bin");
        assert_eq!(string_by_appending_path_component("/", "/x/"), "/x");
    }

    #[test]
    fn appending_extension_cases() {
        assert_eq!(string_by_appending_path_extension("a", "txt"), "a.txt");
        assert_eq!(string_by_appending_path_extension("/a/b/", "txt"), "/a/b.txt");
        assert_eq!(string_by_appending_path_extension("", ""), "");
        assert_eq!(string_by_appending_path_extension("/", ""), "/");
        assert_eq!(string_by_appending_path_extension("", "txt"), "");
        assert_eq!(string_by_appending_path_extension("/", "txt"), "/");
        assert_eq!(string_by_appending_path_extension("a", ""), "a");
    }

    #[test]
    fn components_and_join() {
        assert_eq!(path_components("/a/b/c"), vec!["/", "a", "b", "c"]);
        assert_eq!(path_components("a/b//c/"), vec!["a", "b", "c", "/"]);
        assert_eq!(path_components("/"), vec!["/"]);
        assert_eq!(path_components("///"), vec!["/"]);
        assert!(path_components("").is_empty());
        assert_eq!(path_components("/a/"), vec!["/", "a", "/"]);

        assert_eq!(path_with_components(&["/", "a", "b"]), "/a/b");
        assert_eq!(path_with_components(&["a", "b"]), "a/b");
        assert_eq!(path_with_components(&["/"]), "/");
        assert_eq!(path_with_components(&[]), "");
        assert_eq!(path_with_components(&["/", "a", "b", "/"]), "/a/b");
        assert_eq!(path_with_components(&["a", "b", "/"]), "a/b");
    }

    #[test]
    fn absolute_and_tilde() {
        assert!(is_absolute_path("/"));
        assert!(is_absolute_path("/usr/bin"));
        assert!(!is_absolute_path("usr/bin"));
        assert!(!is_absolute_path(""));
        assert!(!is_absolute_path("~/docs"));

        assert_eq!(expand_tilde("~", "/Users/alice"), "/Users/alice");
        assert_eq!(expand_tilde("~/x", "/Users/alice"), "/Users/alice/x");
        assert_eq!(expand_tilde("~/x", "/Users/alice/"), "/Users/alice/x");
        assert_eq!(expand_tilde("~bob/x", "/Users/alice"), "~bob/x");
        assert_eq!(expand_tilde("/tmp/x", "/Users/alice"), "/tmp/x");

        assert_eq!(abbreviate_with_tilde("/Users/alice", "/Users/alice"), "~");
        assert_eq!(abbreviate_with_tilde("/Users/alice/x", "/Users/alice"), "~/x");
        assert_eq!(abbreviate_with_tilde("/Users/alice2/x", "/Users/alice"), "/Users/alice2/x");
        assert_eq!(abbreviate_with_tilde("/tmp/x", "/Users/alice"), "/tmp/x");
        assert_eq!(abbreviate_with_tilde("/tmp/x", ""), "/tmp/x");
    }

    #[test]
    fn standardizing_cases() {
        assert_eq!(string_by_standardizing_path("/a/./b/../c//d", "/Users/u"), "/a/c/d");
        assert_eq!(string_by_standardizing_path("~/./docs/../notes", "/Users/u"), "/Users/u/notes");
        assert_eq!(string_by_standardizing_path("/a/../../b", "/Users/u"), "/b");
        assert_eq!(string_by_standardizing_path("///", "/Users/u"), "/");
        assert_eq!(string_by_standardizing_path("", "/Users/u"), "");
        assert_eq!(string_by_standardizing_path(".", "/Users/u"), ".");
        assert_eq!(string_by_standardizing_path("a/..", "/Users/u"), ".");
        assert_eq!(string_by_standardizing_path("a/../../b", "/Users/u"), "../b");
        assert_eq!(string_by_standardizing_path("a/./b/../c", "/Users/u"), "a/c");
    }
}
