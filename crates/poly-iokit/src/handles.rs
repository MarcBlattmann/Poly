//! Reference-counted IOKit object, iterator, connection, and main-port handle
//! table.
//!
//! Matches the observed semantics in `IOObjectRelease.yaml`:
//! - Searching twice for the same registry entry returns the same handle name.
//! - `retain` increments the reference count (0 on valid, `MACH_SEND_INVALID_DEST`
//!   on invalid).
//! - `release(0)` returns 0.
//! - Releasing to 0 invalidates the handle and returns its name for reuse.
//! - Releasing an invalid name returns `KERN_INVALID_NAME` (15).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::error::{
    IO_OBJECT_NULL, IOReturn, IoConnect, IoIterator, IoObject, KERN_INVALID_NAME, KernReturn, MACH_SEND_INVALID_DEST,
    MachPort, kIOMainPortDefault, kIOReturnSuccess,
};

/// Underlying kind stored for a live handle.
#[derive(Debug, Clone)]
pub enum IoObjectKind {
    /// A registry entry / service object referencing a 64-bit entry ID.
    Entry(u64),
    /// An iterator over a snapshot of registry entry IDs.
    Iterator { entries: Vec<u64>, cursor: usize, valid: bool },
    /// A user-client connection opened via `IOServiceOpen`.
    Connect { service: u64, connect_type: u32 },
    /// A Mach send right obtained from `IOMainPort`.
    MainPort,
}

#[derive(Debug, Clone)]
struct HandleSlot {
    kind: IoObjectKind,
    refcount: u32,
}

/// Manages non-zero `u32` handle names with reference counting and reuse.
#[derive(Debug, Default)]
pub struct HandleTable {
    next_name: u32,
    free_names: Vec<u32>,
    slots: BTreeMap<IoObject, HandleSlot>,
    entry_to_handle: BTreeMap<u64, IoObject>,
}

impl HandleTable {
    /// Creates an empty handle table.
    pub fn new() -> Self {
        Self { next_name: 0x1003, free_names: Vec::new(), slots: BTreeMap::new(), entry_to_handle: BTreeMap::new() }
    }

    fn alloc_name(&mut self) -> IoObject {
        if let Some(name) = self.free_names.pop() {
            return name;
        }
        let name = self.next_name;
        self.next_name = self.next_name.wrapping_add(1).max(1);
        name
    }

    /// Returns a handle for `entry_id`, reusing the existing handle name (and
    /// incrementing its refcount) if one is already live.
    pub fn acquire_entry(&mut self, entry_id: u64) -> IoObject {
        if let Some(&existing) = self.entry_to_handle.get(&entry_id)
            && let Some(slot) = self.slots.get_mut(&existing)
        {
            slot.refcount = slot.refcount.saturating_add(1);
            return existing;
        }
        let name = self.alloc_name();
        self.slots.insert(name, HandleSlot { kind: IoObjectKind::Entry(entry_id), refcount: 1 });
        self.entry_to_handle.insert(entry_id, name);
        name
    }

    /// Creates a new iterator handle over `entries`.
    pub fn create_iterator(&mut self, entries: Vec<u64>) -> IoIterator {
        let name = self.alloc_name();
        self.slots
            .insert(name, HandleSlot { kind: IoObjectKind::Iterator { entries, cursor: 0, valid: true }, refcount: 1 });
        name
    }

    /// Creates a new connection handle for `service`.
    pub fn create_connect(&mut self, service: u64, connect_type: u32) -> IoConnect {
        let name = self.alloc_name();
        self.slots.insert(name, HandleSlot { kind: IoObjectKind::Connect { service, connect_type }, refcount: 1 });
        name
    }

    /// Allocates a handle representing the IOKit main port.
    pub fn create_main_port(&mut self) -> MachPort {
        let name = self.alloc_name();
        self.slots.insert(name, HandleSlot { kind: IoObjectKind::MainPort, refcount: 1 });
        name
    }

    /// Returns `true` if `port` is `kIOMainPortDefault` or a live `MainPort`.
    pub fn is_valid_main_port(&self, port: MachPort) -> bool {
        if port == kIOMainPortDefault {
            return true;
        }
        matches!(self.slots.get(&port).map(|s| &s.kind), Some(IoObjectKind::MainPort))
    }

    /// Increments the refcount of `handle`.
    pub fn retain(&mut self, handle: IoObject) -> KernReturn {
        if let Some(slot) = self.slots.get_mut(&handle) {
            slot.refcount = slot.refcount.saturating_add(1);
            kIOReturnSuccess
        } else {
            MACH_SEND_INVALID_DEST
        }
    }

    /// Decrements the refcount of `handle`, freeing it at 0.
    /// `release(0)` returns 0; invalid handles return `KERN_INVALID_NAME` (15).
    pub fn release(&mut self, handle: IoObject) -> KernReturn {
        if handle == IO_OBJECT_NULL {
            return kIOReturnSuccess;
        }
        let Some(slot) = self.slots.get_mut(&handle) else {
            return KERN_INVALID_NAME;
        };
        if slot.refcount > 1 {
            slot.refcount -= 1;
            return kIOReturnSuccess;
        }
        let removed = self.slots.remove(&handle);
        if let Some(HandleSlot { kind: IoObjectKind::Entry(entry_id), .. }) = removed {
            self.entry_to_handle.remove(&entry_id);
        }
        self.free_names.push(handle);
        kIOReturnSuccess
    }

    /// Closes a user-client connection handle.
    pub fn close_connect(&mut self, connect: IoConnect) -> IOReturn {
        if matches!(self.slots.get(&connect).map(|s| &s.kind), Some(IoObjectKind::Connect { .. })) {
            self.release(connect)
        } else {
            MACH_SEND_INVALID_DEST
        }
    }

    /// Returns the registry entry ID for an `Entry` handle.
    pub fn entry_id(&self, handle: IoObject) -> Option<u64> {
        match self.slots.get(&handle).map(|s| &s.kind) {
            Some(IoObjectKind::Entry(id)) => Some(*id),
            _ => None,
        }
    }

    /// Returns the backing service entry ID for a `Connect` handle.
    pub fn connect_service(&self, handle: IoConnect) -> Option<u64> {
        match self.slots.get(&handle).map(|s| &s.kind) {
            Some(IoObjectKind::Connect { service, .. }) => Some(*service),
            _ => None,
        }
    }

    /// Advances `iter` and returns the next entry handle, or `IO_OBJECT_NULL`.
    pub fn iterator_next(&mut self, iter: IoIterator) -> IoObject {
        let next_id = match self.slots.get_mut(&iter).map(|s| &mut s.kind) {
            Some(IoObjectKind::Iterator { entries, cursor, valid }) if *valid && *cursor < entries.len() => {
                let id = entries[*cursor];
                *cursor += 1;
                Some(id)
            }
            _ => None,
        };
        match next_id {
            Some(id) => self.acquire_entry(id),
            None => IO_OBJECT_NULL,
        }
    }

    /// Resets `iter` back to the beginning of its snapshot.
    pub fn iterator_reset(&mut self, iter: IoIterator) {
        if let Some(IoObjectKind::Iterator { cursor, valid, .. }) = self.slots.get_mut(&iter).map(|s| &mut s.kind) {
            *cursor = 0;
            *valid = true;
        }
    }

    /// Returns `true` if `iter` is a live, valid iterator handle.
    pub fn iterator_is_valid(&self, iter: IoIterator) -> bool {
        matches!(self.slots.get(&iter).map(|s| &s.kind), Some(IoObjectKind::Iterator { valid: true, .. }))
    }

    /// Returns `true` if two live handles refer to the same registry entry or
    /// are the same non-null object handle.
    pub fn is_equal(&self, a: IoObject, b: IoObject) -> bool {
        if a == IO_OBJECT_NULL || b == IO_OBJECT_NULL {
            return false;
        }
        if let (Some(id_a), Some(id_b)) = (self.entry_id(a), self.entry_id(b)) {
            return id_a == id_b;
        }
        a == b && self.slots.contains_key(&a)
    }

    /// Returns the number of currently live handles (useful for leak tests).
    pub fn live_count(&self) -> usize {
        self.slots.len()
    }
}
