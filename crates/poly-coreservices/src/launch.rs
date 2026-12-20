//! LaunchServices and `LSSharedFileList` in-memory model.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// `noErr` (0).
pub const NO_ERR: i32 = 0;
/// `paramErr` (-50).
pub const PARAM_ERR: i32 = -50;
/// `fnfErr` (-43).
pub const FNF_ERR: i32 = -43;

/// Item stored inside a [`SharedFileList`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFileListItem {
    /// Stable monotonic item identifier within its list.
    pub id: u64,
    /// Resolved item URL string.
    pub url: String,
    /// Optional display name.
    pub display_name: Option<String>,
    /// Arbitrary string properties (e.g., `com.apple.loginitem.HideOnLaunch`).
    pub properties: BTreeMap<String, String>,
}

/// In-memory model of an `LSSharedFileList`.
#[derive(Clone, Debug)]
pub struct SharedFileList {
    list_type: String,
    next_id: u64,
    items: Vec<SharedFileListItem>,
}

impl SharedFileList {
    /// Creates an empty shared file list for `list_type`.
    #[must_use]
    pub fn new(list_type: impl Into<String>) -> Self {
        Self { list_type: list_type.into(), next_id: 1, items: Vec::new() }
    }

    /// Returns the list type identifier.
    #[must_use]
    pub fn list_type(&self) -> &str {
        &self.list_type
    }

    /// Appends a new item URL to the list (`LSSharedFileListInsertItemURL`).
    pub fn insert_item_url(
        &mut self,
        url: impl Into<String>,
        display_name: Option<String>,
        properties: BTreeMap<String, String>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(SharedFileListItem { id, url: url.into(), display_name, properties });
        id
    }

    /// Returns a cloned snapshot of all items (`LSSharedFileListCopySnapshot`).
    #[must_use]
    pub fn snapshot(&self) -> Vec<SharedFileListItem> {
        self.items.clone()
    }

    /// Finds an item by ID.
    #[must_use]
    pub fn item(&self, id: u64) -> Option<&SharedFileListItem> {
        self.items.iter().find(|it| it.id == id)
    }

    /// Copies a string property value for `id` (`LSSharedFileListItemCopyProperty`).
    #[must_use]
    pub fn copy_property(&self, id: u64, key: &str) -> Option<&str> {
        self.item(id)?.properties.get(key).map(String::as_str)
    }

    /// Resolves the URL of item `id` (`LSSharedFileListItemCopyResolvedURL`).
    #[must_use]
    pub fn resolve_url(&self, id: u64) -> Option<&str> {
        self.item(id).map(|it| it.url.as_str())
    }

    /// Removes item `id` from the list (`LSSharedFileListItemRemove`).
    pub fn remove_item(&mut self, id: u64) -> bool {
        if let Some(pos) = self.items.iter().position(|it| it.id == id) {
            self.items.remove(pos);
            true
        } else {
            false
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Registers an application bundle URL with LaunchServices (`LSRegisterURL`).
///
/// Always succeeds (`0` / `noErr`) for non-empty URLs in this in-memory model.
#[must_use]
pub fn register_url(url: &str) -> i32 {
    if url.is_empty() { PARAM_ERR } else { NO_ERR }
}

/// Opens a URL via LaunchServices (`LSOpenCFURLRef`).
///
/// Succeeds (`0` / `noErr`) for non-empty URLs and returns `paramErr` otherwise.
#[must_use]
pub fn open_url(url: &str) -> i32 {
    if url.is_empty() { PARAM_ERR } else { NO_ERR }
}

/// Returns the default application bundle identifier for a URL scheme
/// (`LSCopyDefaultHandlerForURLScheme`).
///
/// Matches schemes case-insensitively. Returns `None` for empty or unknown
/// schemes.
#[must_use]
pub fn default_handler_for_url_scheme(scheme: &str) -> Option<&'static str> {
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        Some("com.apple.Safari")
    } else if scheme.eq_ignore_ascii_case("mailto") {
        Some("com.apple.mail")
    } else if scheme.eq_ignore_ascii_case("file") {
        Some("com.apple.finder")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_file_list_lifecycle() {
        let mut list = SharedFileList::new("com.apple.LSSharedFileList.SessionLoginItems");
        assert!(list.is_empty());

        let mut props = BTreeMap::new();
        props.insert(String::from("com.apple.loginitem.HideOnLaunch"), String::from("1"));
        let id1 = list.insert_item_url("file:///Applications/Foo.app", Some(String::from("Foo")), props);
        let id2 = list.insert_item_url("file:///Applications/Bar.app", None, BTreeMap::new());

        assert_eq!(list.len(), 2);
        assert_eq!(list.snapshot().len(), 2);
        assert_eq!(list.resolve_url(id1), Some("file:///Applications/Foo.app"));
        assert_eq!(list.copy_property(id1, "com.apple.loginitem.HideOnLaunch"), Some("1"));
        assert_eq!(list.copy_property(id2, "missing"), None);

        assert!(list.remove_item(id1));
        assert!(!list.remove_item(id1));
        assert_eq!(list.len(), 1);
        assert_eq!(list.resolve_url(id1), None);
        assert_eq!(list.resolve_url(id2), Some("file:///Applications/Bar.app"));
    }

    #[test]
    fn register_and_open_url() {
        assert_eq!(register_url("file:///Applications/Poly.app"), NO_ERR);
        assert_eq!(register_url(""), PARAM_ERR);
        assert_eq!(open_url("https://example.com"), NO_ERR);
        assert_eq!(open_url(""), PARAM_ERR);
    }

    #[test]
    fn default_handler_for_url_schemes() {
        assert_eq!(default_handler_for_url_scheme("http"), Some("com.apple.Safari"));
        assert_eq!(default_handler_for_url_scheme("HTTPS"), Some("com.apple.Safari"));
        assert_eq!(default_handler_for_url_scheme("mailto"), Some("com.apple.mail"));
        assert_eq!(default_handler_for_url_scheme("File"), Some("com.apple.finder"));
        assert_eq!(default_handler_for_url_scheme(""), None);
        assert_eq!(default_handler_for_url_scheme("unknown-scheme"), None);
    }
}
