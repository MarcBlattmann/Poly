//! `liblaunch.dylib` constants, error strings, `launch_data_t`, and an
//! in-process bootstrap service registry.
//!
//! Inputs: `<servers/bootstrap_defs.h>`, `<launch.h>`, and the spec sheets
//! in `specs/macos/liblaunch.dylib/`. No part of Apple's libraries was read
//! or disassembled.

use core::ptr;

/// Success return code for bootstrap calls (`KERN_SUCCESS`).
pub const BOOTSTRAP_SUCCESS: i32 = 0;
/// Caller is not privileged to perform the operation (another process holds the name).
pub const BOOTSTRAP_NOT_PRIVILEGED: i32 = 1100;
/// Service name is already registered or checked in by this process.
pub const BOOTSTRAP_NAME_IN_USE: i32 = 1101;
/// No process holds the requested service name.
pub const BOOTSTRAP_UNKNOWN_SERVICE: i32 = 1102;
/// Service name is already checked in by this process.
pub const BOOTSTRAP_SERVICE_ACTIVE: i32 = 1103;
/// Too many lookups were requested in one request.
pub const BOOTSTRAP_BAD_COUNT: i32 = 1104;
/// Out of memory.
pub const BOOTSTRAP_NO_MEMORY: i32 = 1105;

/// Mach `KERN_SUCCESS`.
pub const KERN_SUCCESS: i32 = 0;
/// Mach `KERN_FAILURE`.
pub const KERN_FAILURE: i32 = 5;
/// Mach `KERN_INVALID_NAME`.
pub const KERN_INVALID_NAME: i32 = 15;
/// Mach `KERN_INVALID_RIGHT`.
pub const KERN_INVALID_RIGHT: i32 = 17;
/// Mach `KERN_INVALID_VALUE`.
pub const KERN_INVALID_VALUE: i32 = 18;
/// Mach `MACH_SEND_INVALID_DEST`.
pub const MACH_SEND_INVALID_DEST: i32 = 0x1000_0003;
/// Mach `MACH_RCV_TIMED_OUT`.
pub const MACH_RCV_TIMED_OUT: i32 = 0x1000_4003;
/// Mach `MIG_TYPE_ERROR`.
pub const MIG_TYPE_ERROR: i32 = -300;

/// Null Mach port name.
pub const MACH_PORT_NULL: u32 = 0;
/// Dead Mach port name.
pub const MACH_PORT_DEAD: u32 = u32::MAX;
/// Queue limit of a receive right created by `bootstrap_check_in`.
pub const BOOTSTRAP_CHECK_IN_QLIMIT: u32 = 2;

/// Static NUL-terminated error strings matching `bootstrap_strerror.yaml`.
const STR_SUCCESS: &[u8] = b"Success\0";
const STR_NOT_PRIVILEGED: &[u8] = b"Permission denied\0";
const STR_NAME_IN_USE: &[u8] = b"Service name already exists\0";
const STR_UNKNOWN_SERVICE: &[u8] = b"Unknown service name\0";
const STR_SERVICE_ACTIVE: &[u8] = b"Service is already active\0";
const STR_BAD_COUNT: &[u8] = b"Too many lookups were requested in one request\0";
const STR_NO_MEMORY: &[u8] = b"Out of memory\0";
const STR_UNKNOWN: &[u8] = b"unknown error code\0";

const STR_KERN_FAILURE: &[u8] = b"(os/kern) failure\0";
const STR_KERN_INVALID_NAME: &[u8] = b"(os/kern) invalid name\0";
const STR_KERN_INVALID_RIGHT: &[u8] = b"(os/kern) invalid right\0";
const STR_KERN_INVALID_VALUE: &[u8] = b"(os/kern) invalid value\0";
const STR_MACH_SEND_INVALID_DEST: &[u8] = b"(ipc/send) invalid destination port\0";
const STR_MACH_RCV_TIMED_OUT: &[u8] = b"(ipc/rcv) timed out\0";
const STR_MIG_TYPE_ERROR: &[u8] = b"(ipc/mig) client type check failure\0";

/// Returns the static `mach_error_string` text for known Mach error codes
/// referenced by `bootstrap_strerror.yaml`.
pub fn mach_error_string(code: i32) -> Option<*const u8> {
    let s: &'static [u8] = match code {
        KERN_FAILURE => STR_KERN_FAILURE,
        KERN_INVALID_NAME => STR_KERN_INVALID_NAME,
        KERN_INVALID_RIGHT => STR_KERN_INVALID_RIGHT,
        KERN_INVALID_VALUE => STR_KERN_INVALID_VALUE,
        MACH_SEND_INVALID_DEST => STR_MACH_SEND_INVALID_DEST,
        MACH_RCV_TIMED_OUT => STR_MACH_RCV_TIMED_OUT,
        MIG_TYPE_ERROR => STR_MIG_TYPE_ERROR,
        _ => return None,
    };
    Some(s.as_ptr())
}

/// `bootstrap_strerror(code)`: returns a static NUL-terminated C string for
/// `code`, or NULL for `-1`.
pub fn bootstrap_strerror(code: i32) -> *const u8 {
    match code {
        BOOTSTRAP_SUCCESS => STR_SUCCESS.as_ptr(),
        BOOTSTRAP_NOT_PRIVILEGED => STR_NOT_PRIVILEGED.as_ptr(),
        BOOTSTRAP_NAME_IN_USE => STR_NAME_IN_USE.as_ptr(),
        BOOTSTRAP_UNKNOWN_SERVICE => STR_UNKNOWN_SERVICE.as_ptr(),
        BOOTSTRAP_SERVICE_ACTIVE => STR_SERVICE_ACTIVE.as_ptr(),
        BOOTSTRAP_BAD_COUNT => STR_BAD_COUNT.as_ptr(),
        BOOTSTRAP_NO_MEMORY => STR_NO_MEMORY.as_ptr(),
        -1 => ptr::null(),
        other => match mach_error_string(other) {
            Some(p) => p,
            None => STR_UNKNOWN.as_ptr(),
        },
    }
}

/// Minimal byte allocator abstraction used by `launch` and `xpc` so the crate
/// stays `#![no_std]` with zero dependencies while working with both `malloc`
/// in the dylib and host allocators in unit tests.
pub trait Alloc {
    /// Allocates at least `size` bytes, properly aligned for pointers/u64.
    /// Returns NULL on failure.
    fn alloc(&mut self, size: usize) -> *mut u8;
    /// Frees a pointer previously returned by `alloc`. NULL must be a no-op.
    fn free(&mut self, ptr: *mut u8);
}

/// `launch_data_type_t` values from `<launch.h>`.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchDataType {
    Data = 1,
    Dictionary = 2,
    Array = 3,
    Fd = 4,
    Integer = 5,
    Real = 6,
    Bool = 7,
    String = 8,
    Opaque = 9,
    Errno = 10,
}

impl LaunchDataType {
    /// Converts a raw `<launch.h>` integer tag into a `LaunchDataType`.
    pub fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::Data),
            2 => Some(Self::Dictionary),
            3 => Some(Self::Array),
            4 => Some(Self::Fd),
            5 => Some(Self::Integer),
            6 => Some(Self::Real),
            7 => Some(Self::Bool),
            8 => Some(Self::String),
            9 => Some(Self::Opaque),
            10 => Some(Self::Errno),
            _ => None,
        }
    }
}

/// An owned key-value pair inside a `LaunchData` dictionary.
#[repr(C)]
#[derive(Debug)]
struct DictEntry {
    key_ptr: *mut u8,
    key_len: usize,
    value: *mut LaunchData,
}

/// Allocator-backed `launch_data_t` node.
#[repr(C)]
#[derive(Debug)]
pub struct LaunchData {
    kind: LaunchDataType,
    integer: i64,
    string_ptr: *mut u8,
    string_len: usize,
    entries: *mut DictEntry,
    entries_len: usize,
    entries_cap: usize,
}

/// Copies `bytes` into a freshly allocated NUL-terminated buffer.
fn dup_cstr(alloc: &mut impl Alloc, bytes: &[u8]) -> Option<*mut u8> {
    let size = bytes.len().checked_add(1)?;
    let dst = alloc.alloc(size);
    if dst.is_null() {
        return None;
    }
    if !bytes.is_empty() {
        // SAFETY: `dst` was just allocated with at least `bytes.len() + 1` bytes
        // and does not overlap `bytes`.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
    }
    // SAFETY: `dst` has room for the trailing NUL at index `bytes.len()`.
    unsafe { *dst.add(bytes.len()) = 0 };
    Some(dst)
}

/// Reads a NUL-terminated byte slice from a raw C string pointer.
///
/// # Safety
/// `s` must be NULL or point to a valid NUL-terminated byte string.
unsafe fn cstr_bytes<'a>(s: *const u8) -> Option<&'a [u8]> {
    if s.is_null() {
        return None;
    }
    // SAFETY: caller guarantees `s` is NUL-terminated.
    let len = unsafe { crate::cstr::strlen(s) };
    // SAFETY: `s` is valid for `len` bytes.
    Some(unsafe { core::slice::from_raw_parts(s, len) })
}

/// `launch_data_alloc(kind)`: allocates a zero-initialized `LaunchData` node
/// of the given type.
pub fn launch_data_alloc(alloc: &mut impl Alloc, kind: LaunchDataType) -> *mut LaunchData {
    let raw = alloc.alloc(core::mem::size_of::<LaunchData>());
    if raw.is_null() {
        return ptr::null_mut();
    }
    let node = raw.cast::<LaunchData>();
    // SAFETY: `raw` is a freshly allocated, aligned block of size `size_of::<LaunchData>()`.
    unsafe {
        node.write(LaunchData {
            kind,
            integer: 0,
            string_ptr: ptr::null_mut(),
            string_len: 0,
            entries: ptr::null_mut(),
            entries_len: 0,
            entries_cap: 0,
        });
    }
    node
}

/// Allocates a `LaunchData` string node holding a copy of `bytes`.
pub fn launch_data_new_string_bytes(alloc: &mut impl Alloc, bytes: &[u8]) -> *mut LaunchData {
    let buf = match dup_cstr(alloc, bytes) {
        Some(p) => p,
        None => return ptr::null_mut(),
    };
    let node = launch_data_alloc(alloc, LaunchDataType::String);
    if node.is_null() {
        alloc.free(buf);
        return ptr::null_mut();
    }
    // SAFETY: `node` was just allocated by `launch_data_alloc`.
    unsafe {
        (*node).string_ptr = buf;
        (*node).string_len = bytes.len();
    }
    node
}

/// `launch_data_new_string(s)`: allocates a `LaunchData` string node holding a
/// copy of the C string `s`.
///
/// # Safety
/// `s` must be NULL or a valid NUL-terminated C string.
pub unsafe fn launch_data_new_string(alloc: &mut impl Alloc, s: *const u8) -> *mut LaunchData {
    // SAFETY: forwarded from caller contract.
    let bytes = match unsafe { cstr_bytes(s) } {
        Some(b) => b,
        None => return ptr::null_mut(),
    };
    launch_data_new_string_bytes(alloc, bytes)
}

/// Allocates a `LaunchData` integer node.
pub fn launch_data_new_integer(alloc: &mut impl Alloc, val: i64) -> *mut LaunchData {
    let node = launch_data_alloc(alloc, LaunchDataType::Integer);
    if node.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `node` was just allocated by `launch_data_alloc`.
    unsafe { (*node).integer = val };
    node
}

/// Allocates a `LaunchData` errno node.
pub fn launch_data_new_errno(alloc: &mut impl Alloc, err: i32) -> *mut LaunchData {
    let node = launch_data_alloc(alloc, LaunchDataType::Errno);
    if node.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `node` was just allocated by `launch_data_alloc`.
    unsafe { (*node).integer = i64::from(err) };
    node
}

/// `launch_data_get_type(data)`: returns the type tag of `data`.
///
/// # Safety
/// `data` must point to a valid, live `LaunchData` node.
pub unsafe fn launch_data_get_type(data: *const LaunchData) -> LaunchDataType {
    // SAFETY: caller guarantees `data` is valid and live.
    unsafe { (*data).kind }
}

/// `launch_data_get_integer(data)`: returns the integer value, or `0` if `data`
/// is NULL or not an `Integer`.
///
/// # Safety
/// `data` must be NULL or point to a valid, live `LaunchData` node.
pub unsafe fn launch_data_get_integer(data: *const LaunchData) -> i64 {
    if data.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `data` is valid and live.
    let node = unsafe { &*data };
    if node.kind == LaunchDataType::Integer { node.integer } else { 0 }
}

/// `launch_data_get_errno(data)`: returns the errno value, or `0` if `data` is
/// NULL or not an `Errno`.
///
/// # Safety
/// `data` must be NULL or point to a valid, live `LaunchData` node.
pub unsafe fn launch_data_get_errno(data: *const LaunchData) -> i32 {
    if data.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `data` is valid and live.
    let node = unsafe { &*data };
    if node.kind == LaunchDataType::Errno { node.integer as i32 } else { 0 }
}

/// `launch_data_get_string(data)`: returns a borrowed pointer to the string
/// buffer, or NULL if `data` is NULL or not a `String`.
///
/// # Safety
/// `data` must be NULL or point to a valid, live `LaunchData` node.
pub unsafe fn launch_data_get_string(data: *const LaunchData) -> *const u8 {
    if data.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `data` is valid and live.
    let node = unsafe { &*data };
    if node.kind == LaunchDataType::String { node.string_ptr } else { ptr::null() }
}

/// Checks whether a stored entry key equals `key_bytes`.
///
/// # Safety
/// `entry.key_ptr` must be valid for `entry.key_len` bytes.
unsafe fn entry_key_eq(entry: &DictEntry, key_bytes: &[u8]) -> bool {
    if entry.key_len != key_bytes.len() {
        return false;
    }
    if key_bytes.is_empty() {
        return true;
    }
    // SAFETY: `entry.key_ptr` is valid for `entry.key_len` bytes per invariant.
    let stored = unsafe { core::slice::from_raw_parts(entry.key_ptr, entry.key_len) };
    stored == key_bytes
}

/// `launch_data_dict_insert(dict, val, key)`: inserts `val` under a copy of
/// `key` into `dict`. If `key` already exists, the previous value is freed and
/// replaced. Returns `true` on success, `false` on invalid arguments or OOM.
///
/// # Safety
/// `dict` must be NULL or a valid live `LaunchData` node. `val` must be NULL
/// or a valid live `LaunchData` node owned by the caller. `key` must be NULL
/// or a valid NUL-terminated C string.
pub unsafe fn launch_data_dict_insert(
    alloc: &mut impl Alloc,
    dict: *mut LaunchData,
    val: *mut LaunchData,
    key: *const u8,
) -> bool {
    if dict.is_null() || val.is_null() {
        return false;
    }
    // SAFETY: caller contract for `key`.
    let key_bytes = match unsafe { cstr_bytes(key) } {
        Some(b) => b,
        None => return false,
    };
    // SAFETY: caller contract for `dict`.
    let node = unsafe { &mut *dict };
    if node.kind != LaunchDataType::Dictionary {
        return false;
    }

    for i in 0..node.entries_len {
        // SAFETY: `i < node.entries_len <= node.entries_cap`.
        let entry = unsafe { &mut *node.entries.add(i) };
        // SAFETY: stored entry keys are always valid.
        if unsafe { entry_key_eq(entry, key_bytes) } {
            if entry.value != val {
                // SAFETY: `entry.value` is owned by this dictionary.
                unsafe { launch_data_free(alloc, entry.value) };
                entry.value = val;
            }
            return true;
        }
    }

    if node.entries_len == node.entries_cap {
        let new_cap = if node.entries_cap == 0 {
            4
        } else {
            match node.entries_cap.checked_mul(2) {
                Some(c) => c,
                None => return false,
            }
        };
        let bytes = match new_cap.checked_mul(core::mem::size_of::<DictEntry>()) {
            Some(b) => b,
            None => return false,
        };
        let new_buf = alloc.alloc(bytes).cast::<DictEntry>();
        if new_buf.is_null() {
            return false;
        }
        if !node.entries.is_null() {
            if node.entries_len > 0 {
                // SAFETY: `new_buf` holds `new_cap > node.entries_len` entries
                // and does not overlap `node.entries`.
                unsafe { ptr::copy_nonoverlapping(node.entries, new_buf, node.entries_len) };
            }
            alloc.free(node.entries.cast::<u8>());
        }
        node.entries = new_buf;
        node.entries_cap = new_cap;
    }

    let key_copy = match dup_cstr(alloc, key_bytes) {
        Some(p) => p,
        None => return false,
    };

    // SAFETY: `node.entries_len < node.entries_cap`.
    unsafe {
        node.entries.add(node.entries_len).write(DictEntry { key_ptr: key_copy, key_len: key_bytes.len(), value: val });
    }
    node.entries_len += 1;
    true
}

/// `launch_data_dict_lookup(dict, key)`: looks up `key` in `dict` and returns
/// the borrowed value pointer, or NULL if not found or `dict` is not a
/// dictionary.
///
/// # Safety
/// `dict` must be NULL or a valid live `LaunchData` node. `key` must be NULL
/// or a valid NUL-terminated C string.
pub unsafe fn launch_data_dict_lookup(dict: *const LaunchData, key: *const u8) -> *mut LaunchData {
    if dict.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: caller contract for `key`.
    let key_bytes = match unsafe { cstr_bytes(key) } {
        Some(b) => b,
        None => return ptr::null_mut(),
    };
    // SAFETY: caller contract for `dict`.
    let node = unsafe { &*dict };
    if node.kind != LaunchDataType::Dictionary {
        return ptr::null_mut();
    }

    for i in 0..node.entries_len {
        // SAFETY: `i < node.entries_len <= node.entries_cap`.
        let entry = unsafe { &*node.entries.add(i) };
        // SAFETY: stored entry keys are always valid.
        if unsafe { entry_key_eq(entry, key_bytes) } {
            return entry.value;
        }
    }
    ptr::null_mut()
}

/// `launch_data_free(data)`: recursively frees `data` and all owned buffers
/// and dictionary entries. Passing NULL is a no-op.
///
/// # Safety
/// `data` must be NULL or a valid, unaliased `LaunchData` node previously
/// allocated with `alloc`.
pub unsafe fn launch_data_free(alloc: &mut impl Alloc, data: *mut LaunchData) {
    if data.is_null() {
        return;
    }
    // SAFETY: caller transfers unique ownership of `data`.
    let node = unsafe { &mut *data };
    match node.kind {
        LaunchDataType::String => {
            if !node.string_ptr.is_null() {
                alloc.free(node.string_ptr);
                node.string_ptr = ptr::null_mut();
                node.string_len = 0;
            }
        }
        LaunchDataType::Dictionary if !node.entries.is_null() => {
            for i in 0..node.entries_len {
                // SAFETY: `i < node.entries_len <= node.entries_cap`.
                let entry = unsafe { &mut *node.entries.add(i) };
                if !entry.key_ptr.is_null() {
                    alloc.free(entry.key_ptr);
                }
                if !entry.value.is_null() {
                    // SAFETY: each entry owns its value.
                    unsafe { launch_data_free(alloc, entry.value) };
                }
            }
            alloc.free(node.entries.cast::<u8>());
            node.entries = ptr::null_mut();
            node.entries_len = 0;
            node.entries_cap = 0;
        }
        _ => {}
    }
    alloc.free(data.cast::<u8>());
}

/// One slot in [`BootstrapRegistry`].
#[derive(Clone, Copy, Debug)]
struct ServiceEntry<const M: usize> {
    in_use: bool,
    owner_pid: u32,
    port: u32,
    name_len: usize,
    name: [u8; M],
}

impl<const M: usize> ServiceEntry<M> {
    const fn empty() -> Self {
        Self { in_use: false, owner_pid: 0, port: MACH_PORT_NULL, name_len: 0, name: [0; M] }
    }

    fn matches(&self, name: &[u8]) -> bool {
        self.in_use && self.name_len == name.len() && &self.name[..self.name_len] == name
    }
}

/// In-process table mapping service names to `(owner_pid, mach_port)`,
/// matching the error semantics of `bootstrap_check_in`, `bootstrap_look_up`,
/// and `bootstrap_register`.
///
/// Uses fixed inline storage so it works in `#![no_std]` without heap
/// allocation. Names are compared whole (up to `M` bytes).
#[derive(Debug)]
pub struct BootstrapRegistry<const N: usize = 64, const M: usize = 256> {
    entries: [ServiceEntry<M>; N],
}

impl<const N: usize, const M: usize> Default for BootstrapRegistry<N, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, const M: usize> BootstrapRegistry<N, M> {
    /// Creates an empty registry.
    pub const fn new() -> Self {
        Self { entries: [ServiceEntry::empty(); N] }
    }

    /// Returns the number of currently registered services.
    pub fn len(&self) -> usize {
        self.entries.iter().filter(|e| e.in_use).count()
    }

    /// Returns `true` if no services are registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn check_bp(bp: u32) -> Result<(), i32> {
        if bp == MACH_PORT_NULL || bp == MACH_PORT_DEAD { Err(MACH_SEND_INVALID_DEST) } else { Ok(()) }
    }

    fn find(&self, name: &[u8]) -> Option<usize> {
        self.entries.iter().position(|e| e.matches(name))
    }

    fn insert(&mut self, owner_pid: u32, port: u32, name: &[u8]) -> Result<(), i32> {
        if name.len() > M {
            return Err(BOOTSTRAP_NO_MEMORY);
        }
        let slot = self.entries.iter_mut().find(|e| !e.in_use).ok_or(BOOTSTRAP_NO_MEMORY)?;
        slot.in_use = true;
        slot.owner_pid = owner_pid;
        slot.port = port;
        slot.name_len = name.len();
        slot.name[..name.len()].copy_from_slice(name);
        Ok(())
    }

    /// Claims `name` for `caller_pid`, returning `port` on success.
    ///
    /// Matches `bootstrap_check_in.yaml`:
    /// - bad `bp` -> `MACH_SEND_INVALID_DEST`
    /// - held by `caller_pid` -> `BOOTSTRAP_SERVICE_ACTIVE` (1103)
    /// - held by another pid -> `BOOTSTRAP_NOT_PRIVILEGED` (1100)
    pub fn check_in(&mut self, bp: u32, caller_pid: u32, name: &[u8], port: u32) -> Result<u32, i32> {
        Self::check_bp(bp)?;
        if let Some(idx) = self.find(name) {
            return if self.entries[idx].owner_pid == caller_pid {
                Err(BOOTSTRAP_SERVICE_ACTIVE)
            } else {
                Err(BOOTSTRAP_NOT_PRIVILEGED)
            };
        }
        self.insert(caller_pid, port, name)?;
        Ok(port)
    }

    /// Looks up `name`, returning `(owner_pid, port)` on success.
    ///
    /// Matches `bootstrap_look_up.yaml`:
    /// - bad `bp` -> `MACH_SEND_INVALID_DEST`
    /// - missing -> `BOOTSTRAP_UNKNOWN_SERVICE` (1102)
    pub fn look_up(&self, bp: u32, name: &[u8]) -> Result<(u32, u32), i32> {
        Self::check_bp(bp)?;
        let idx = self.find(name).ok_or(BOOTSTRAP_UNKNOWN_SERVICE)?;
        let entry = &self.entries[idx];
        Ok((entry.owner_pid, entry.port))
    }

    /// Registers `port` under `name` for `caller_pid`.
    ///
    /// Matches `bootstrap_register.yaml`:
    /// - bad `bp` -> `MACH_SEND_INVALID_DEST`
    /// - held by `caller_pid` -> `BOOTSTRAP_NAME_IN_USE` (1101) (even if `port` is dead)
    /// - held by another pid -> `BOOTSTRAP_NOT_PRIVILEGED` (1100)
    /// - `port == MACH_PORT_DEAD` on a free name -> `KERN_INVALID_RIGHT` (17)
    pub fn register(&mut self, bp: u32, caller_pid: u32, name: &[u8], port: u32) -> Result<(), i32> {
        Self::check_bp(bp)?;
        if let Some(idx) = self.find(name) {
            return if self.entries[idx].owner_pid == caller_pid {
                Err(BOOTSTRAP_NAME_IN_USE)
            } else {
                Err(BOOTSTRAP_NOT_PRIVILEGED)
            };
        }
        if port == MACH_PORT_DEAD {
            return Err(KERN_INVALID_RIGHT);
        }
        self.insert(caller_pid, port, name)
    }

    /// Removes all registrations pointing at `port` (e.g. receive right destroyed).
    pub fn remove_port(&mut self, port: u32) -> usize {
        let mut removed = 0;
        for entry in &mut self.entries {
            if entry.in_use && entry.port == port {
                *entry = ServiceEntry::empty();
                removed += 1;
            }
        }
        removed
    }

    /// Removes all registrations owned by `pid` (e.g. owner process exited).
    pub fn remove_pid(&mut self, pid: u32) -> usize {
        let mut removed = 0;
        for entry in &mut self.entries {
            if entry.in_use && entry.owner_pid == pid {
                *entry = ServiceEntry::empty();
                removed += 1;
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::alloc::{Layout, alloc, dealloc};
    use alloc::vec::Vec;
    use core::ffi::CStr;

    struct TestAlloc {
        live: usize,
        sizes: Vec<(usize, usize)>,
    }

    impl TestAlloc {
        fn new() -> Self {
            Self { live: 0, sizes: Vec::new() }
        }
    }

    impl Alloc for TestAlloc {
        fn alloc(&mut self, size: usize) -> *mut u8 {
            let n = size.max(1);
            let layout = Layout::from_size_align(n, 16).unwrap();
            // SAFETY: `n >= 1` and alignment 16 is a power of two.
            let p = unsafe { alloc(layout) };
            assert!(!p.is_null());
            self.live += 1;
            self.sizes.push((p as usize, n));
            p
        }

        fn free(&mut self, ptr: *mut u8) {
            if ptr.is_null() {
                return;
            }
            let pos =
                self.sizes.iter().position(|&(addr, _)| addr == ptr as usize).expect("double free or unknown pointer");
            let (_, n) = self.sizes.swap_remove(pos);
            let layout = Layout::from_size_align(n, 16).unwrap();
            // SAFETY: `ptr` was allocated with this exact layout.
            unsafe { dealloc(ptr, layout) };
            self.live -= 1;
        }
    }

    fn cstr_to_str(p: *const u8) -> &'static str {
        assert!(!p.is_null());
        // SAFETY: all strings from `bootstrap_strerror` are static NUL-terminated UTF-8.
        unsafe { CStr::from_ptr(p.cast()).to_str().unwrap() }
    }

    #[test]
    fn strerror_exact_messages() {
        assert_eq!(cstr_to_str(bootstrap_strerror(BOOTSTRAP_SUCCESS)), "Success");
        assert_eq!(cstr_to_str(bootstrap_strerror(BOOTSTRAP_NOT_PRIVILEGED)), "Permission denied");
        assert_eq!(cstr_to_str(bootstrap_strerror(BOOTSTRAP_NAME_IN_USE)), "Service name already exists");
        assert_eq!(cstr_to_str(bootstrap_strerror(BOOTSTRAP_UNKNOWN_SERVICE)), "Unknown service name");
        assert_eq!(cstr_to_str(bootstrap_strerror(BOOTSTRAP_SERVICE_ACTIVE)), "Service is already active");
        assert_eq!(
            cstr_to_str(bootstrap_strerror(BOOTSTRAP_BAD_COUNT)),
            "Too many lookups were requested in one request"
        );
        assert_eq!(cstr_to_str(bootstrap_strerror(BOOTSTRAP_NO_MEMORY)), "Out of memory");
        assert!(bootstrap_strerror(-1).is_null());

        assert_eq!(cstr_to_str(bootstrap_strerror(5)), "(os/kern) failure");
        assert_eq!(cstr_to_str(bootstrap_strerror(15)), "(os/kern) invalid name");
        assert_eq!(cstr_to_str(bootstrap_strerror(17)), "(os/kern) invalid right");
        assert_eq!(cstr_to_str(bootstrap_strerror(18)), "(os/kern) invalid value");
        assert_eq!(cstr_to_str(bootstrap_strerror(0x1000_0003)), "(ipc/send) invalid destination port");
        assert_eq!(cstr_to_str(bootstrap_strerror(0x1000_4003)), "(ipc/rcv) timed out");
        assert_eq!(cstr_to_str(bootstrap_strerror(-300)), "(ipc/mig) client type check failure");

        for code in [1099, 1106, 1107, 1108, 1109, 1110, 2000] {
            assert_eq!(cstr_to_str(bootstrap_strerror(code)), "unknown error code");
        }

        // Same pointer for the same code.
        assert_eq!(bootstrap_strerror(1102), bootstrap_strerror(1102));
        assert_eq!(bootstrap_strerror(0x1000_0003), bootstrap_strerror(0x1000_0003));
    }

    #[test]
    fn launch_data_roundtrip_and_no_leaks() {
        let mut a = TestAlloc::new();
        // SAFETY: all pointers are created and freed via `TestAlloc`.
        unsafe {
            let dict = launch_data_alloc(&mut a, LaunchDataType::Dictionary);
            assert_eq!(launch_data_get_type(dict), LaunchDataType::Dictionary);

            let s = launch_data_new_string(&mut a, c"hello".as_ptr().cast());
            let i = launch_data_new_integer(&mut a, -42);
            let e = launch_data_new_errno(&mut a, 2);
            assert_eq!(launch_data_get_type(s), LaunchDataType::String);
            assert_eq!(launch_data_get_integer(i), -42);
            assert_eq!(launch_data_get_errno(e), 2);
            assert_eq!(launch_data_get_integer(s), 0);
            assert_eq!(launch_data_get_errno(i), 0);

            assert!(launch_data_dict_insert(&mut a, dict, s, c"k_str".as_ptr().cast()));
            assert!(launch_data_dict_insert(&mut a, dict, i, c"k_int".as_ptr().cast()));
            assert!(launch_data_dict_insert(&mut a, dict, e, c"k_err".as_ptr().cast()));

            // Trigger dictionary growth past initial cap of 4.
            for idx in 0..8 {
                let extra = launch_data_new_integer(&mut a, idx);
                let mut key = [b'x', b'0' + idx as u8, 0];
                assert!(launch_data_dict_insert(&mut a, dict, extra, key.as_mut_ptr()));
            }

            // Replace existing key.
            let replacement = launch_data_new_integer(&mut a, 99);
            assert!(launch_data_dict_insert(&mut a, dict, replacement, c"k_int".as_ptr().cast()));

            let got_s = launch_data_dict_lookup(dict, c"k_str".as_ptr().cast());
            assert_eq!(cstr_to_str(launch_data_get_string(got_s)), "hello");

            let got_i = launch_data_dict_lookup(dict, c"k_int".as_ptr().cast());
            assert_eq!(launch_data_get_integer(got_i), 99);

            let got_e = launch_data_dict_lookup(dict, c"k_err".as_ptr().cast());
            assert_eq!(launch_data_get_errno(got_e), 2);

            assert!(launch_data_dict_lookup(dict, c"missing".as_ptr().cast()).is_null());

            launch_data_free(&mut a, dict);
        }
        assert_eq!(a.live, 0, "leaked allocations");
    }

    #[test]
    fn bootstrap_registry_semantics() {
        let mut reg: BootstrapRegistry = BootstrapRegistry::new();
        let bp = 0x103;

        // Bad bootstrap port.
        assert_eq!(reg.look_up(MACH_PORT_NULL, b"a"), Err(MACH_SEND_INVALID_DEST));
        assert_eq!(reg.check_in(MACH_PORT_NULL, 1, b"a", 10), Err(MACH_SEND_INVALID_DEST));
        assert_eq!(reg.register(MACH_PORT_DEAD, 1, b"a", 10), Err(MACH_SEND_INVALID_DEST));

        // Unknown service.
        assert_eq!(reg.look_up(bp, b"nope"), Err(BOOTSTRAP_UNKNOWN_SERVICE));

        // Check in & duplicate check in semantics.
        assert_eq!(reg.check_in(bp, 100, b"com.test.svc", 0x201), Ok(0x201));
        assert_eq!(reg.check_in(bp, 100, b"com.test.svc", 0x202), Err(BOOTSTRAP_SERVICE_ACTIVE));
        assert_eq!(reg.check_in(bp, 200, b"com.test.svc", 0x203), Err(BOOTSTRAP_NOT_PRIVILEGED));
        assert_eq!(reg.look_up(bp, b"com.test.svc"), Ok((100, 0x201)));

        // Register semantics.
        assert_eq!(reg.register(bp, 100, b"com.test.svc", 0x301), Err(BOOTSTRAP_NAME_IN_USE));
        assert_eq!(reg.register(bp, 100, b"com.test.svc", MACH_PORT_DEAD), Err(BOOTSTRAP_NAME_IN_USE));
        assert_eq!(reg.register(bp, 200, b"com.test.svc", 0x301), Err(BOOTSTRAP_NOT_PRIVILEGED));
        assert_eq!(reg.register(bp, 100, b"com.test.dead", MACH_PORT_DEAD), Err(KERN_INVALID_RIGHT));
        assert_eq!(reg.register(bp, 100, b"com.test.reg", 0x302), Ok(()));
        assert_eq!(reg.look_up(bp, b"com.test.reg"), Ok((100, 0x302)));

        // Empty name and names differing only past byte 128.
        assert_eq!(reg.check_in(bp, 100, b"", 0x400), Ok(0x400));
        assert_eq!(reg.look_up(bp, b""), Ok((100, 0x400)));

        let mut long_a = [b'a'; 140];
        let mut long_b = [b'a'; 140];
        long_b[135] = b'b';
        assert_eq!(reg.check_in(bp, 100, &long_a, 0x401), Ok(0x401));
        assert_eq!(reg.check_in(bp, 100, &long_b, 0x402), Ok(0x402));
        assert_eq!(reg.look_up(bp, &long_a), Ok((100, 0x401)));
        assert_eq!(reg.look_up(bp, &long_b), Ok((100, 0x402)));
        long_a[139] = b'z';
        assert_eq!(reg.look_up(bp, &long_a), Err(BOOTSTRAP_UNKNOWN_SERVICE));

        // Port destruction / PID exit frees names.
        assert_eq!(reg.remove_port(0x302), 1);
        assert_eq!(reg.look_up(bp, b"com.test.reg"), Err(BOOTSTRAP_UNKNOWN_SERVICE));
        assert!(reg.remove_pid(100) >= 3);
        assert!(reg.is_empty());
    }
}
