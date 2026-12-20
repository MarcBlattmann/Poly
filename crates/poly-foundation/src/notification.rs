//! `NSNotificationCenter` observer registration, filtering, and safe re-entrant
//! dispatch table (`<Foundation/NSNotification.h>`).

use alloc::string::String;
use alloc::vec::Vec;

/// A registered notification observer entry (either selector-based or block-based).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObserverEntry {
    pub id: u64,
    pub observer: u64,
    pub selector: u64,
    pub name: Option<String>,
    pub object: u64,
    pub block: u64,
    pub queue: u64,
}

/// Dispatch table backing an `NSNotificationCenter`.
///
/// Snapshot-by-ID dispatch (`matching_ids` followed by per-entry `get_live`
/// checks) guarantees that observers removed during notification delivery are
/// not invoked and newly added observers are not delivered the in-flight post.
#[derive(Clone, Debug, Default)]
pub struct NotificationTable {
    next_id: u64,
    entries: Vec<ObserverEntry>,
}

impl NotificationTable {
    /// Creates an empty notification table.
    #[must_use]
    pub const fn new() -> Self {
        Self { next_id: 0, entries: Vec::new() }
    }

    /// Returns the number of live observer registrations.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no observers are currently registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.checked_add(1).expect("notification observer id overflow");
        self.next_id
    }

    /// Registers a selector observer and returns its unique entry ID.
    pub fn add_selector(&mut self, observer: u64, selector: u64, name: Option<String>, object: u64) -> u64 {
        let id = self.alloc_id();
        self.entries.push(ObserverEntry { id, observer, selector, name, object, block: 0, queue: 0 });
        id
    }

    /// Registers a block observer and returns an opaque token ID.
    pub fn add_block(&mut self, name: Option<String>, object: u64, queue: u64, block: u64) -> u64 {
        let id = self.alloc_id();
        self.entries.push(ObserverEntry { id, observer: 0, selector: 0, name, object, block, queue });
        id
    }

    /// Removes all selector registrations belonging to `observer`.
    ///
    /// Passing `observer == 0` (`nil`) is a no-op.
    pub fn remove_observer(&mut self, observer: u64) {
        if observer == 0 {
            return;
        }
        self.entries.retain(|entry| entry.observer != observer);
    }

    /// Removes registrations belonging to `observer` matching the optional
    /// `name` and `object` criteria (`-[NSNotificationCenter removeObserver:name:object:]`).
    ///
    /// Passing `observer == 0` is a no-op. `name == None` matches any
    /// registered name; `object == 0` matches any registered sender object.
    pub fn remove_observer_filtered(&mut self, observer: u64, name: Option<&str>, object: u64) {
        if observer == 0 {
            return;
        }
        self.entries.retain(|entry| {
            if entry.observer != observer {
                return true;
            }
            let name_matches = match name {
                None => true,
                Some(n) => entry.name.as_deref() == Some(n),
            };
            let object_matches = object == 0 || entry.object == object;
            !(name_matches && object_matches)
        });
    }

    /// Removes the block registration identified by `token`, returning its
    /// stored `block` pointer so the caller can release it.
    pub fn remove_token(&mut self, token: u64) -> Option<u64> {
        let pos = self.entries.iter().position(|entry| entry.id == token)?;
        let removed = self.entries.remove(pos);
        Some(removed.block)
    }

    /// Returns the IDs of all entries matching a notification posted with
    /// `(name, object)`, preserving registration order.
    ///
    /// Matching rules:
    /// - If posted `name` is `None`, only observers registered with `name == None` match.
    /// - If posted `name` is `Some(n)`, observers with `name == None` or `name == Some(n)` match.
    /// - Object identity: `entry.object == 0 || entry.object == object`.
    #[must_use]
    pub fn matching_ids(&self, name: Option<&str>, object: u64) -> Vec<u64> {
        self.entries
            .iter()
            .filter(|entry| {
                let name_ok = match name {
                    None => entry.name.is_none(),
                    Some(n) => entry.name.is_none() || entry.name.as_deref() == Some(n),
                };
                let object_ok = entry.object == 0 || entry.object == object;
                name_ok && object_ok
            })
            .map(|entry| entry.id)
            .collect()
    }

    /// Looks up a live observer entry by `id`.
    ///
    /// Returns `None` if the entry was removed (for example, by an earlier
    /// observer during the same notification dispatch).
    #[must_use]
    pub fn get_live(&self, id: u64) -> Option<&ObserverEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn registration_order_and_matching() {
        let mut table = NotificationTable::new();
        let id_any = table.add_selector(0x10, 0xA1, None, 0);
        let id_foo = table.add_selector(0x20, 0xA2, Some(String::from("Foo")), 0);
        let id_foo_obj = table.add_selector(0x30, 0xA3, Some(String::from("Foo")), 0x999);
        let id_bar = table.add_block(Some(String::from("Bar")), 0, 0x500, 0xB1);

        assert_eq!(table.len(), 4);
        assert_eq!(table.matching_ids(Some("Foo"), 0), vec![id_any, id_foo]);
        assert_eq!(table.matching_ids(Some("Foo"), 0x999), vec![id_any, id_foo, id_foo_obj]);
        assert_eq!(table.matching_ids(Some("Foo"), 0x888), vec![id_any, id_foo]);
        assert_eq!(table.matching_ids(Some("Bar"), 0x123), vec![id_any, id_bar]);
        assert_eq!(table.matching_ids(Some("Baz"), 0), vec![id_any]);
    }

    #[test]
    fn nil_name_post_reaches_only_nil_name_observers() {
        let mut table = NotificationTable::new();
        let id_wild = table.add_selector(0x10, 0xA1, None, 0);
        let id_wild_obj = table.add_selector(0x11, 0xA2, None, 0x42);
        let _id_named = table.add_selector(0x12, 0xA3, Some(String::from("Named")), 0);

        assert_eq!(table.matching_ids(None, 0), vec![id_wild]);
        assert_eq!(table.matching_ids(None, 0x42), vec![id_wild, id_wild_obj]);
    }

    #[test]
    fn remove_observer_and_filtered_removal() {
        let mut table = NotificationTable::new();
        let id1 = table.add_selector(0x10, 0xA1, Some(String::from("A")), 0x1);
        let id2 = table.add_selector(0x10, 0xA2, Some(String::from("A")), 0x2);
        let id3 = table.add_selector(0x10, 0xA3, Some(String::from("B")), 0x1);
        let id4 = table.add_selector(0x20, 0xA4, Some(String::from("A")), 0x1);

        // Removing observer 0 is a no-op.
        table.remove_observer(0);
        table.remove_observer_filtered(0, Some("A"), 0x1);
        assert_eq!(table.len(), 4);

        // Remove only (observer=0x10, name="A", object=0x1).
        table.remove_observer_filtered(0x10, Some("A"), 0x1);
        assert!(table.get_live(id1).is_none());
        assert!(table.get_live(id2).is_some());
        assert!(table.get_live(id3).is_some());
        assert!(table.get_live(id4).is_some());

        // Remove all remaining entries for observer 0x10 with object 0x1 (any name).
        table.remove_observer_filtered(0x10, None, 0x1);
        assert!(table.get_live(id3).is_none());
        assert!(table.get_live(id2).is_some());

        // Remove all remaining entries for observer 0x10.
        table.remove_observer(0x10);
        assert!(table.get_live(id2).is_none());
        assert!(table.get_live(id4).is_some());
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn block_token_lifecycle_and_reentrant_removal() {
        let mut table = NotificationTable::new();
        let first = table.add_selector(0x10, 0xA1, Some(String::from("Evt")), 0);
        let victim = table.add_selector(0x20, 0xA2, Some(String::from("Evt")), 0);
        let token = table.add_block(Some(String::from("Evt")), 0, 0x700, 0xDEAD_BEEF);

        let snapshot = table.matching_ids(Some("Evt"), 0);
        assert_eq!(snapshot, vec![first, victim, token]);

        // Simulate `first` removing `victim` during dispatch.
        assert_eq!(table.get_live(first).map(|e| e.observer), Some(0x10));
        table.remove_observer(0x20);
        assert!(table.get_live(victim).is_none());
        assert_eq!(table.get_live(token).map(|e| e.block), Some(0xDEAD_BEEF));

        // Removing block token returns its block pointer once.
        assert_eq!(table.remove_token(token), Some(0xDEAD_BEEF));
        assert_eq!(table.remove_token(token), None);
        assert!(table.get_live(token).is_none());
    }
}
