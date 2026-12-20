//! Spotlight `MDItem` attribute store keyed by path/URL and attribute name.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// Attribute value stored on an `MDItem`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdValue {
    String(String),
    StringArray(Vec<String>),
    Int(i64),
    Bool(bool),
}

/// Handle describing a Spotlight metadata item at `path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdItem {
    path: String,
    attributes: BTreeMap<String, MdValue>,
}

impl MdItem {
    /// Creates an `MDItem` for `path`.
    #[must_use]
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into(), attributes: BTreeMap::new() }
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Sets an attribute on this item (`MDItemSetAttribute`).
    pub fn set_attribute(&mut self, name: impl Into<String>, value: MdValue) {
        self.attributes.insert(name.into(), value);
    }

    /// Reads an attribute from this item.
    #[must_use]
    pub fn get_attribute(&self, name: &str) -> Option<&MdValue> {
        self.attributes.get(name)
    }

    /// Removes an attribute from this item.
    pub fn remove_attribute(&mut self, name: &str) -> Option<MdValue> {
        self.attributes.remove(name)
    }

    /// Lists all attribute names currently set on this item.
    #[must_use]
    pub fn attribute_names(&self) -> Vec<&str> {
        self.attributes.keys().map(String::as_str).collect()
    }
}

/// In-memory store mapping file paths/URLs to their metadata attributes.
#[derive(Clone, Debug, Default)]
pub struct MdStore {
    items: BTreeMap<String, BTreeMap<String, MdValue>>,
}

impl MdStore {
    #[must_use]
    pub const fn new() -> Self {
        Self { items: BTreeMap::new() }
    }

    pub fn set_attribute(&mut self, path: &str, name: impl Into<String>, value: MdValue) {
        self.items.entry(String::from(path)).or_default().insert(name.into(), value);
    }

    #[must_use]
    pub fn get_attribute(&self, path: &str, name: &str) -> Option<&MdValue> {
        self.items.get(path)?.get(name)
    }

    pub fn remove_attribute(&mut self, path: &str, name: &str) -> Option<MdValue> {
        self.items.get_mut(path)?.remove(name)
    }

    #[must_use]
    pub fn attribute_names(&self, path: &str) -> Vec<&str> {
        self.items.get(path).map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn mditem_attributes() {
        let mut item = MdItem::new("/tmp/download.zip");
        item.set_attribute(
            "kMDItemWhereFroms",
            MdValue::StringArray(vec![String::from("https://example.com/download.zip")]),
        );
        assert_eq!(
            item.get_attribute("kMDItemWhereFroms"),
            Some(&MdValue::StringArray(vec![String::from("https://example.com/download.zip")]))
        );
        assert_eq!(item.attribute_names(), vec!["kMDItemWhereFroms"]);
        assert!(item.remove_attribute("kMDItemWhereFroms").is_some());
        assert_eq!(item.get_attribute("kMDItemWhereFroms"), None);
    }

    #[test]
    fn mdstore_roundtrip() {
        let mut store = MdStore::new();
        store.set_attribute("/a", "kMDItemDisplayName", MdValue::String(String::from("a")));
        store.set_attribute("/a", "kMDItemFSSize", MdValue::Int(1234));
        assert_eq!(store.get_attribute("/a", "kMDItemFSSize"), Some(&MdValue::Int(1234)));
        assert_eq!(store.get_attribute("/b", "kMDItemFSSize"), None);
        assert_eq!(store.attribute_names("/a").len(), 2);
    }
}
