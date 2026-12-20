//! Virtual machine I/O Registry tree, property lookup, class inheritance, and
//! service matching.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::error::{
    IO_NAME_MAX, IOReturn, IoOptionBits, MACH_SEND_INVALID_DEST, kIODeviceTreePlane, kIOPowerPlane,
    kIORegistryIterateParents, kIORegistryIterateRecursively, kIOReturnInvalid, kIOReturnNotFound, kIOServicePlane,
    kIOUSBPlane,
};

/// A property value stored on an I/O Registry entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyValue {
    /// UTF-8 string property (`CFString`).
    String(String),
    /// Raw byte buffer property (`CFData`).
    Bytes(Vec<u8>),
    /// Signed 64-bit integer property (`CFNumber`).
    Integer(i64),
    /// Unsigned 64-bit integer property (`CFNumber`).
    Unsigned(u64),
    /// Boolean property (`CFBoolean`).
    Bool(bool),
}

/// A single node in the virtual I/O Registry tree.
#[derive(Debug, Clone)]
pub struct RegistryEntry {
    pub id: u64,
    pub name: String,
    pub class: String,
    /// Inheritance chain from immediate superclass up to `IORegistryEntry`.
    pub superclasses: Vec<&'static str>,
    pub parent: u64,
    pub children: Vec<u64>,
    pub properties: BTreeMap<String, PropertyValue>,
}

impl RegistryEntry {
    fn new(id: u64, name: &str, class: &str, superclasses: &[&'static str], parent: u64) -> Self {
        Self {
            id,
            name: String::from(name),
            class: String::from(class),
            superclasses: superclasses.to_vec(),
            parent,
            children: Vec::new(),
            properties: BTreeMap::new(),
        }
    }

    fn with_str(mut self, key: &str, value: &str) -> Self {
        self.properties.insert(String::from(key), PropertyValue::String(String::from(value)));
        self
    }

    fn with_bytes(mut self, key: &str, value: &[u8]) -> Self {
        self.properties.insert(String::from(key), PropertyValue::Bytes(value.to_vec()));
        self
    }

    fn with_i64(mut self, key: &str, value: i64) -> Self {
        self.properties.insert(String::from(key), PropertyValue::Integer(value));
        self
    }

    /// Returns `true` if this entry is an instance of `class_name` or inherits
    /// from it.
    pub fn conforms_to(&self, class_name: &str) -> bool {
        if class_name.is_empty() {
            return false;
        }
        self.class == class_name || self.superclasses.contains(&class_name)
    }
}

/// In-memory virtual I/O Registry tree.
#[derive(Debug, Clone)]
pub struct Registry {
    entries: Vec<RegistryEntry>,
}

impl Registry {
    /// Constructs a sane virtual machine I/O Registry tree.
    pub fn default_vm() -> Self {
        let mut reg = Self { entries: Vec::new() };

        // 1: Root entry
        reg.add(RegistryEntry::new(1, "Root", "IORegistryEntry", &[], 0));

        // 2: IOPlatformExpertDevice
        let platform =
            RegistryEntry::new(2, "PolyMac1,1", "IOPlatformExpertDevice", &["IOService", "IORegistryEntry"], 1)
                .with_str("IOPlatformUUID", "504F4C59-4D41-4331-2C31-000000000001")
                .with_str("IOPlatformSerialNumber", "POLY00000001")
                .with_bytes("model", b"PolyMac1,1\0")
                .with_bytes("manufacturer", b"Poly Virtual\0")
                .with_bytes("board-id", b"Poly-Board1\0")
                .with_str("IOClass", "IOPlatformExpertDevice")
                .with_str("IOProviderClass", "IORegistryEntry")
                .with_bytes("compatible", b"PolyMac1,1\0")
                .with_bytes("version", b"1.0\0")
                .with_str("product-name", "PolyMac1,1")
                .with_bytes("serial-number", b"POLY00000001\0")
                .with_bytes("system-type", &[1, 0, 0, 0]);
        reg.add(platform);

        // 3: IOSurfaceRoot
        reg.add(
            RegistryEntry::new(3, "IOSurfaceRoot", "IOSurfaceRoot", &["IOService", "IORegistryEntry"], 2)
                .with_str("IOClass", "IOSurfaceRoot")
                .with_str("IOProviderClass", "IOPlatformExpertDevice"),
        );

        // 4: IOAccelerator (virtual GPU)
        reg.add(
            RegistryEntry::new(4, "PolyGPU", "IOAccelerator", &["IOService", "IORegistryEntry"], 2)
                .with_str("model", "Poly Virtual GPU")
                .with_i64("gpu-core-count", 4)
                .with_bytes("vendor-id", &[0x12, 0x34, 0x00, 0x00])
                .with_bytes("device-id", &[0x11, 0x11, 0x00, 0x00])
                .with_str("IOClass", "IOAccelerator")
                .with_str("IOProviderClass", "IOPCIDevice"),
        );

        // 5: IOPMrootDomain
        reg.add(
            RegistryEntry::new(5, "IOPMrootDomain", "IOPMrootDomain", &["IOService", "IORegistryEntry"], 2)
                .with_str("IOClass", "IOPMrootDomain")
                .with_str("IOProviderClass", "IOPlatformExpertDevice"),
        );

        // 6: IOHIDSystem
        reg.add(
            RegistryEntry::new(6, "IOHIDSystem", "IOHIDSystem", &["IOService", "IORegistryEntry"], 2)
                .with_str("IOClass", "IOHIDSystem")
                .with_str("IOProviderClass", "IOPlatformExpertDevice"),
        );

        // 7: IOPCIDevice (root PCI bus)
        reg.add(
            RegistryEntry::new(7, "pci0", "IOPCIDevice", &["IOService", "IORegistryEntry"], 2)
                .with_str("IOClass", "IOPCIDevice")
                .with_str("IOProviderClass", "IOPlatformExpertDevice"),
        );

        // 8: IOEthernetController
        reg.add(
            RegistryEntry::new(
                8,
                "en0-controller",
                "IOEthernetController",
                &["IONetworkController", "IOService", "IORegistryEntry"],
                7,
            )
            .with_str("IOClass", "IOEthernetController")
            .with_str("IOProviderClass", "IOPCIDevice"),
        );

        // 9: IOEthernetInterface (en0)
        reg.add(
            RegistryEntry::new(
                9,
                "en0",
                "IOEthernetInterface",
                &["IONetworkInterface", "IOService", "IORegistryEntry"],
                8,
            )
            .with_str("BSD Name", "en0")
            .with_str("IOBSDName", "en0")
            .with_str("IOClass", "IOEthernetInterface")
            .with_str("IOProviderClass", "IOEthernetController"),
        );

        // 10: IOBlockStorageDriver
        reg.add(
            RegistryEntry::new(10, "disk0-driver", "IOBlockStorageDriver", &["IOService", "IORegistryEntry"], 7)
                .with_str("IOClass", "IOBlockStorageDriver")
                .with_str("IOProviderClass", "IOPCIDevice"),
        );

        // 11: IOMedia (disk0)
        reg.add(
            RegistryEntry::new(11, "disk0", "IOMedia", &["IOStorage", "IOService", "IORegistryEntry"], 10)
                .with_str("BSD Name", "disk0")
                .with_str("IOBSDName", "disk0")
                .with_i64("Size", 64 * 1024 * 1024 * 1024)
                .with_str("IOClass", "IOMedia")
                .with_str("IOProviderClass", "IOBlockStorageDriver"),
        );

        // 12..19: Additional virtual platform children so recursive iteration is natural
        let extras: &[(u64, &str, &str, u64)] = &[
            (12, "display0", "IODisplayConnect", 4),
            (13, "hid-keyboard", "IOHIDDevice", 6),
            (14, "hid-mouse", "IOHIDDevice", 6),
            (15, "audio0", "IOAudioDevice", 7),
            (16, "usb0", "IOUSBHostController", 7),
            (17, "rtc0", "PolyRTC", 2),
            (18, "clock0", "PolyClock", 2),
            (19, "nvram0", "PolyNVRAM", 2),
        ];
        for &(id, name, class, parent) in extras {
            reg.add(
                RegistryEntry::new(id, name, class, &["IOService", "IORegistryEntry"], parent)
                    .with_str("IOClass", class),
            );
        }

        reg
    }

    fn add(&mut self, entry: RegistryEntry) {
        let parent_id = entry.parent;
        let id = entry.id;
        if parent_id != 0
            && let Some(parent) = self.entries.iter_mut().find(|e| e.id == parent_id)
        {
            parent.children.push(id);
        }
        self.entries.push(entry);
    }

    /// Returns `true` if `plane` is a recognized I/O Registry plane name.
    pub fn is_valid_plane(plane: &str) -> bool {
        matches!(plane, kIOServicePlane | kIODeviceTreePlane | kIOPowerPlane | kIOUSBPlane)
    }

    /// Looks up an entry by its 64-bit registry entry ID.
    pub fn entry(&self, id: u64) -> Option<&RegistryEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Returns `true` if `id` exists and conforms to `class_name`.
    pub fn conforms_to(&self, id: u64, class_name: &str) -> bool {
        self.entry(id).is_some_and(|e| e.conforms_to(class_name))
    }

    /// Matches all entries conforming to `class_name`. Empty name matches none.
    pub fn match_class(&self, class_name: &str) -> Vec<u64> {
        if class_name.is_empty() {
            return Vec::new();
        }
        self.entries.iter().filter(|e| e.conforms_to(class_name)).map(|e| e.id).collect()
    }

    /// Matches the entry with the exact 64-bit registry entry ID.
    pub fn match_entry_id(&self, entry_id: u64) -> Vec<u64> {
        if self.entry(entry_id).is_some() { vec![entry_id] } else { Vec::new() }
    }

    /// Matches entries whose `"BSD Name"` or `"IOBSDName"` equals `bsd_name`.
    pub fn match_bsd_name(&self, bsd_name: &str) -> Vec<u64> {
        if bsd_name.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .filter(|e| {
                matches!(e.properties.get("BSD Name"), Some(PropertyValue::String(s)) if s == bsd_name)
                    || matches!(e.properties.get("IOBSDName"), Some(PropertyValue::String(s)) if s == bsd_name)
            })
            .map(|e| e.id)
            .collect()
    }

    /// Reads a single property from `id`.
    pub fn property(&self, id: u64, key: &str) -> Option<&PropertyValue> {
        self.entry(id)?.properties.get(key)
    }

    /// Searches for `key` starting at `id` in `plane` with `options`.
    /// Returns `Err(kIOReturnInvalid)` if `plane` is invalid.
    pub fn search_property(
        &self,
        id: u64,
        plane: &str,
        key: &str,
        options: IoOptionBits,
    ) -> Result<Option<&PropertyValue>, IOReturn> {
        if !Self::is_valid_plane(plane) {
            return Err(kIOReturnInvalid);
        }
        let Some(start) = self.entry(id) else {
            return Ok(None);
        };
        if let Some(v) = start.properties.get(key) {
            return Ok(Some(v));
        }
        let recursive = (options & kIORegistryIterateRecursively) != 0;
        let parents = (options & kIORegistryIterateParents) != 0;
        if !recursive {
            return Ok(None);
        }
        if parents {
            let mut cur = start.parent;
            while cur != 0 {
                let Some(e) = self.entry(cur) else {
                    break;
                };
                if let Some(v) = e.properties.get(key) {
                    return Ok(Some(v));
                }
                cur = e.parent;
            }
            return Ok(None);
        }
        let mut stack: Vec<u64> = start.children.iter().rev().copied().collect();
        while let Some(cid) = stack.pop() {
            let Some(e) = self.entry(cid) else {
                continue;
            };
            if let Some(v) = e.properties.get(key) {
                return Ok(Some(v));
            }
            stack.extend(e.children.iter().rev().copied());
        }
        Ok(None)
    }

    /// Returns the parent entry ID of `id` in `plane`.
    pub fn parent_entry(&self, id: u64, plane: &str) -> Result<u64, IOReturn> {
        if !Self::is_valid_plane(plane) {
            return Err(kIOReturnInvalid);
        }
        let Some(e) = self.entry(id) else {
            return Err(MACH_SEND_INVALID_DEST);
        };
        if e.parent == 0 { Err(kIOReturnNotFound) } else { Ok(e.parent) }
    }

    /// Returns child entry IDs of `id` in `plane`, optionally recursively.
    pub fn child_entries(&self, id: u64, plane: &str, recursive: bool) -> Result<Vec<u64>, IOReturn> {
        if !Self::is_valid_plane(plane) {
            return Err(kIOReturnInvalid);
        }
        let Some(start) = self.entry(id) else {
            return Err(MACH_SEND_INVALID_DEST);
        };
        if !recursive {
            return Ok(start.children.clone());
        }
        let mut out = Vec::new();
        let mut stack: Vec<u64> = start.children.iter().rev().copied().collect();
        while let Some(cid) = stack.pop() {
            out.push(cid);
            if let Some(e) = self.entry(cid) {
                stack.extend(e.children.iter().rev().copied());
            }
        }
        Ok(out)
    }

    /// Returns entries starting from the registry root in `plane`.
    pub fn root_entries(&self, plane: &str, recursive: bool) -> Result<Vec<u64>, IOReturn> {
        if !Self::is_valid_plane(plane) {
            return Err(kIOReturnInvalid);
        }
        if recursive { self.child_entries(1, plane, true) } else { self.child_entries(1, plane, false) }
    }

    /// Formats an entry or class name into a NUL-terminated 128-byte `io_name_t`.
    pub fn format_io_name(name: &str) -> [u8; IO_NAME_MAX] {
        let mut buf = [0u8; IO_NAME_MAX];
        let bytes = name.as_bytes();
        let len = bytes.len().min(IO_NAME_MAX - 1);
        buf[..len].copy_from_slice(&bytes[..len]);
        buf[len] = 0;
        buf
    }
}
