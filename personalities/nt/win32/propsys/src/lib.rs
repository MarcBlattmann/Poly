//! Our `propsys.dll` (ADR 0155, step 12): in-memory `IPropertyStore`, property key/description
//! lookups (`System.AppUserModel.*` for Chrome/Electron/VS Code taskbar identity and jump lists),
//! and `PROPVARIANT` helpers (`propvarutil.h`).
//!
//! Sources (clean-room, `CLEAN_ROOM.md`): Microsoft Learn public documentation and public SDK
//! headers (`propsys.h`, `propkey.h`, `propvarutil.h`, `wtypes.h`, `winerror.h`).

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

poly_win32_rt::process_heap_allocator!();

#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CoTaskMemAlloc(bytes: usize) -> *mut u8;
}

// `HRESULT` codes (`winerror.h`).
const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
const E_OUTOFMEMORY: i32 = 0x8007_000E_u32 as i32;
const TYPE_E_ELEMENTNOTFOUND: i32 = 0x8002_802B_u32 as i32;

// `VARTYPE` constants (`wtypes.h`).
const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_I1: u16 = 16;
const VT_UI1: u16 = 17;
const VT_UI2: u16 = 18;
const VT_UI4: u16 = 19;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;
const VT_INT: u16 = 22;
const VT_UINT: u16 = 23;
const VT_LPSTR: u16 = 30;
const VT_LPWSTR: u16 = 31;
const VT_FILETIME: u16 = 64;
const VT_CLSID: u16 = 72;

/// Little-endian RFC 4122 GUID bytes from standard Windows SDK notation.
const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

// COM interface IDs (`unknwn.h`, `propsys.h`).
const IID_IUNKNOWN: [u8; 16] = guid(0x0000_0000, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
const IID_IPROPERTYSTORE: [u8; 16] =
    guid(0x886D_8EEB, 0x8CF2, 0x4446, [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99]);
const IID_IPROPERTYDESCRIPTION: [u8; 16] =
    guid(0x6F79_D558, 0x3E96, 0x4549, [0xA1, 0xD1, 0x7D, 0x75, 0xD2, 0x28, 0x88, 0x14]);

// `PROPERTYKEY` (`wtypes.h`): 16-byte `fmtid` + 4-byte `pid`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PropertyKey {
    fmtid: [u8; 16],
    pid: u32,
}

// Well-known property keys (`propkey.h`).
const FMTID_APP_USER_MODEL: [u8; 16] =
    guid(0x9F4C_2855, 0x9F79, 0x4B39, [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3]);
const FMTID_SUMMARY_INFO: [u8; 16] =
    guid(0xF29F_85E0, 0x4FF9, 0x1068, [0xAB, 0x91, 0x08, 0x00, 0x2B, 0x27, 0xB3, 0xD9]);
const FMTID_STORAGE: [u8; 16] = guid(0xB725_F130, 0x47EF, 0x101A, [0xA5, 0xF1, 0x02, 0x60, 0x8C, 0x9E, 0xEB, 0xAC]);
const FMTID_LINK: [u8; 16] = guid(0xB9B4_B3FC, 0x2B51, 0x4A42, [0xB5, 0xD8, 0x32, 0x41, 0x46, 0xAF, 0xCF, 0x25]);

struct KnownProperty {
    name: &'static str,
    key: PropertyKey,
    vartype: u16,
}

const KNOWN_PROPERTIES: &[KnownProperty] = &[
    KnownProperty {
        name: "System.AppUserModel.ID",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 5 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.AppUserModel.RelaunchCommand",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 2 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.AppUserModel.RelaunchIconResource",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 3 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.AppUserModel.RelaunchDisplayNameResource",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 4 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.AppUserModel.IsDestListSeparator",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 6 },
        vartype: VT_BOOL,
    },
    KnownProperty {
        name: "System.AppUserModel.ExcludeFromShowInNewInstall",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 8 },
        vartype: VT_BOOL,
    },
    KnownProperty {
        name: "System.AppUserModel.PreventPinning",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 9 },
        vartype: VT_BOOL,
    },
    KnownProperty {
        name: "System.AppUserModel.StartPinOption",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 12 },
        vartype: VT_UI4,
    },
    KnownProperty {
        name: "System.AppUserModel.ToastActivatorCLSID",
        key: PropertyKey { fmtid: FMTID_APP_USER_MODEL, pid: 26 },
        vartype: VT_CLSID,
    },
    KnownProperty { name: "System.Title", key: PropertyKey { fmtid: FMTID_SUMMARY_INFO, pid: 2 }, vartype: VT_LPWSTR },
    KnownProperty { name: "System.Author", key: PropertyKey { fmtid: FMTID_SUMMARY_INFO, pid: 4 }, vartype: VT_LPWSTR },
    KnownProperty {
        name: "System.Keywords",
        key: PropertyKey { fmtid: FMTID_SUMMARY_INFO, pid: 5 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.Comment",
        key: PropertyKey { fmtid: FMTID_SUMMARY_INFO, pid: 6 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.ApplicationName",
        key: PropertyKey { fmtid: FMTID_SUMMARY_INFO, pid: 18 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.ItemNameDisplay",
        key: PropertyKey { fmtid: FMTID_STORAGE, pid: 10 },
        vartype: VT_LPWSTR,
    },
    KnownProperty {
        name: "System.Link.TargetParsingPath",
        key: PropertyKey { fmtid: FMTID_LINK, pid: 2 },
        vartype: VT_LPWSTR,
    },
];

/// Read a NUL-terminated UTF-16 string pointer (empty slice if NULL).
unsafe fn wide<'a>(p: *const u16) -> &'a [u16] {
    if p.is_null() {
        return &[];
    }
    let mut n = 0usize;
    // SAFETY: caller guarantees NUL-terminated UTF-16 string.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(p, n)
    }
}

fn eq_ascii_icase(units: &[u16], ascii: &str) -> bool {
    let b = ascii.as_bytes();
    units.len() == b.len()
        && units.iter().zip(b.iter()).all(|(&u, &c)| {
            if u > 0x7F {
                return false;
            }
            (u as u8).to_ascii_lowercase() == c.to_ascii_lowercase()
        })
}

fn find_property_by_name(name: &[u16]) -> Option<&'static KnownProperty> {
    KNOWN_PROPERTIES.iter().find(|p| eq_ascii_icase(name, p.name))
}

/// Allocate a NUL-terminated UTF-16LE string via `CoTaskMemAlloc`.
unsafe fn alloc_cotask_wide(units: &[u16]) -> *mut u16 {
    let bytes = (units.len() + 1).saturating_mul(2);
    // SAFETY: `CoTaskMemAlloc` returns a writable block of `bytes` bytes or null.
    unsafe {
        let p = CoTaskMemAlloc(bytes) as *mut u16;
        if p.is_null() {
            return core::ptr::null_mut();
        }
        if !units.is_empty() {
            core::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
        }
        p.add(units.len()).write(0);
        p
    }
}

/// Format a 16-byte little-endian GUID as `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` (UTF-16).
fn format_guid_wide(g: &[u8; 16]) -> Vec<u16> {
    let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let d2 = u16::from_le_bytes([g[4], g[5]]);
    let d3 = u16::from_le_bytes([g[6], g[7]]);
    let s = alloc::format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g[8],
        g[9],
        g[10],
        g[11],
        g[12],
        g[13],
        g[14],
        g[15]
    );
    s.encode_utf16().collect()
}

// ----- Owned PROPVARIANT representation ---------------------------------------------------------

#[derive(Clone, Debug)]
enum PropValue {
    Empty,
    Scalar(u16, u64),
    WideStr(Vec<u16>),
    AnsiStr(Vec<u8>),
    Clsid([u8; 16]),
}

impl PropValue {
    /// Snapshot a caller-supplied `PROPVARIANT` (24 bytes on x64, 16 on x86; `vt` at 0, value at 8).
    unsafe fn from_raw(pv: *const u8) -> Self {
        if pv.is_null() {
            return PropValue::Empty;
        }
        // SAFETY: `PROPVARIANT` has `vt: u16` at offset 0 and payload union at offset 8.
        unsafe {
            let vt = pv.cast::<u16>().read_unaligned();
            let val_ptr = pv.add(8);
            match vt {
                VT_EMPTY | VT_NULL => PropValue::Empty,
                VT_I2 | VT_UI2 | VT_BOOL => PropValue::Scalar(vt, u64::from(val_ptr.cast::<u16>().read_unaligned())),
                VT_I1 | VT_UI1 => PropValue::Scalar(vt, u64::from(val_ptr.read())),
                VT_I4 | VT_UI4 | VT_R4 | VT_INT | VT_UINT => {
                    PropValue::Scalar(vt, u64::from(val_ptr.cast::<u32>().read_unaligned()))
                }
                VT_I8 | VT_UI8 | VT_R8 | VT_FILETIME => PropValue::Scalar(vt, val_ptr.cast::<u64>().read_unaligned()),
                VT_LPWSTR | VT_BSTR => {
                    let s = val_ptr.cast::<*const u16>().read_unaligned();
                    if s.is_null() { PropValue::WideStr(Vec::new()) } else { PropValue::WideStr(wide(s).to_vec()) }
                }
                VT_LPSTR => {
                    let s = val_ptr.cast::<*const u8>().read_unaligned();
                    if s.is_null() {
                        PropValue::AnsiStr(Vec::new())
                    } else {
                        let mut n = 0usize;
                        while *s.add(n) != 0 {
                            n += 1;
                        }
                        PropValue::AnsiStr(core::slice::from_raw_parts(s, n).to_vec())
                    }
                }
                VT_CLSID => {
                    let p = val_ptr.cast::<*const [u8; 16]>().read_unaligned();
                    if p.is_null() { PropValue::Empty } else { PropValue::Clsid(p.read_unaligned()) }
                }
                _ => PropValue::Scalar(vt, val_ptr.cast::<u64>().read_unaligned()),
            }
        }
    }

    /// Write a fresh copy into a caller-supplied `PROPVARIANT`.
    unsafe fn write_to(&self, pv: *mut u8) -> i32 {
        // SAFETY: `PROPVARIANT` is at least 16 bytes (24 on x64).
        unsafe {
            core::ptr::write_bytes(pv, 0, core::mem::size_of::<usize>() * 2 + 8);
            match self {
                PropValue::Empty => {
                    pv.cast::<u16>().write_unaligned(VT_EMPTY);
                }
                PropValue::Scalar(vt, bits) => {
                    pv.cast::<u16>().write_unaligned(*vt);
                    pv.add(8).cast::<u64>().write_unaligned(*bits);
                }
                PropValue::WideStr(units) => {
                    let p = alloc_cotask_wide(units);
                    if p.is_null() {
                        return E_OUTOFMEMORY;
                    }
                    pv.cast::<u16>().write_unaligned(VT_LPWSTR);
                    pv.add(8).cast::<*mut u16>().write_unaligned(p);
                }
                PropValue::AnsiStr(bytes) => {
                    let p = CoTaskMemAlloc(bytes.len() + 1);
                    if p.is_null() {
                        return E_OUTOFMEMORY;
                    }
                    if !bytes.is_empty() {
                        core::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                    }
                    p.add(bytes.len()).write(0);
                    pv.cast::<u16>().write_unaligned(VT_LPSTR);
                    pv.add(8).cast::<*mut u8>().write_unaligned(p);
                }
                PropValue::Clsid(g) => {
                    let p = CoTaskMemAlloc(16);
                    if p.is_null() {
                        return E_OUTOFMEMORY;
                    }
                    core::ptr::copy_nonoverlapping(g.as_ptr(), p, 16);
                    pv.cast::<u16>().write_unaligned(VT_CLSID);
                    pv.add(8).cast::<*mut u8>().write_unaligned(p);
                }
            }
        }
        S_OK
    }

    fn to_wide_string(&self) -> Option<Vec<u16>> {
        match self {
            PropValue::Empty => Some(Vec::new()),
            PropValue::WideStr(u) => Some(u.clone()),
            PropValue::AnsiStr(b) => Some(b.iter().map(|&c| u16::from(c)).collect()),
            PropValue::Clsid(g) => Some(format_guid_wide(g)),
            PropValue::Scalar(VT_BOOL, bits) => {
                let s = if (*bits as u16) != 0 { "-1" } else { "0" };
                Some(s.encode_utf16().collect())
            }
            PropValue::Scalar(VT_I2, bits) => Some(alloc::format!("{}", *bits as i16).encode_utf16().collect()),
            PropValue::Scalar(VT_I4 | VT_INT, bits) => {
                Some(alloc::format!("{}", *bits as i32).encode_utf16().collect())
            }
            PropValue::Scalar(VT_UI4 | VT_UINT, bits) => {
                Some(alloc::format!("{}", *bits as u32).encode_utf16().collect())
            }
            PropValue::Scalar(VT_I8, bits) => Some(alloc::format!("{}", *bits as i64).encode_utf16().collect()),
            PropValue::Scalar(VT_UI8, bits) => Some(alloc::format!("{bits}").encode_utf16().collect()),
            _ => None,
        }
    }
}

// ----- Simple spinlock for COM object inner state -----------------------------------------------

struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: interior mutability is strictly serialized by `locked`.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    fn new(val: T) -> Self {
        Self { locked: AtomicBool::new(false), data: UnsafeCell::new(val) }
    }
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        // SAFETY: lock is exclusively held for the duration of `f`.
        let r = f(unsafe { &mut *self.data.get() });
        self.locked.store(false, Ordering::Release);
        r
    }
}

// ----- COM `IPropertyStore` implementation ------------------------------------------------------

#[repr(C)]
struct PropertyStoreVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_at: unsafe extern "system" fn(*mut c_void, u32, *mut PropertyKey) -> i32,
    get_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut u8) -> i32,
    set_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *const u8) -> i32,
    commit: unsafe extern "system" fn(*mut c_void) -> i32,
}

#[repr(C)]
struct MemoryPropertyStore {
    vtbl: *const PropertyStoreVtbl,
    refs: AtomicU32,
    entries: SpinLock<Vec<(PropertyKey, PropValue)>>,
}

static MEMORY_PROPERTY_STORE_VTBL: PropertyStoreVtbl = PropertyStoreVtbl {
    query_interface: ps_query_interface,
    add_ref: ps_add_ref,
    release: ps_release,
    get_count: ps_get_count,
    get_at: ps_get_at,
    get_value: ps_get_value,
    set_value: ps_set_value,
    commit: ps_commit,
};

unsafe extern "system" fn ps_query_interface(this: *mut c_void, riid: *const [u8; 16], ppv: *mut *mut c_void) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is valid for write.
    unsafe { ppv.write(core::ptr::null_mut()) };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `riid` points to a 16-byte IID.
    let iid = unsafe { riid.read_unaligned() };
    if iid == IID_IUNKNOWN || iid == IID_IPROPERTYSTORE {
        // SAFETY: `this` is a valid `MemoryPropertyStore`.
        unsafe {
            ps_add_ref(this);
            ppv.write(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn ps_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MemoryPropertyStore`.
    let obj = unsafe { &*this.cast::<MemoryPropertyStore>() };
    obj.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn ps_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MemoryPropertyStore` allocated via `Box::into_raw`.
    unsafe {
        let obj = &*this.cast::<MemoryPropertyStore>();
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            core::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this.cast::<MemoryPropertyStore>()));
        }
        prev - 1
    }
}

unsafe extern "system" fn ps_get_count(this: *mut c_void, count: *mut u32) -> i32 {
    if count.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MemoryPropertyStore`; `count` is writable.
    let obj = unsafe { &*this.cast::<MemoryPropertyStore>() };
    let n = obj.entries.with(|e| e.len() as u32);
    // SAFETY: `count` checked non-null.
    unsafe { count.write_unaligned(n) };
    S_OK
}

unsafe extern "system" fn ps_get_at(this: *mut c_void, index: u32, key: *mut PropertyKey) -> i32 {
    if key.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MemoryPropertyStore`.
    let obj = unsafe { &*this.cast::<MemoryPropertyStore>() };
    match obj.entries.with(|e| e.get(index as usize).map(|(k, _)| *k)) {
        Some(k) => {
            // SAFETY: `key` checked non-null.
            unsafe { key.write_unaligned(k) };
            S_OK
        }
        None => E_INVALIDARG,
    }
}

unsafe extern "system" fn ps_get_value(this: *mut c_void, key: *const PropertyKey, pv: *mut u8) -> i32 {
    if key.is_null() || pv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MemoryPropertyStore`; `key` is readable.
    let (obj, k) = unsafe { (&*this.cast::<MemoryPropertyStore>(), key.read_unaligned()) };
    let val = obj.entries.with(|e| e.iter().find(|(ek, _)| *ek == k).map(|(_, v)| v.clone()));
    match val {
        // SAFETY: `pv` points to a caller-supplied `PROPVARIANT`.
        Some(v) => unsafe { v.write_to(pv) },
        None => unsafe { PropValue::Empty.write_to(pv) },
    }
}

unsafe extern "system" fn ps_set_value(this: *mut c_void, key: *const PropertyKey, pv: *const u8) -> i32 {
    if key.is_null() || pv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MemoryPropertyStore`; `key` and `pv` are readable.
    let (obj, k, val) =
        unsafe { (&*this.cast::<MemoryPropertyStore>(), key.read_unaligned(), PropValue::from_raw(pv)) };
    obj.entries.with(|e| {
        if let Some((_, existing)) = e.iter_mut().find(|(ek, _)| *ek == k) {
            *existing = val;
        } else {
            e.push((k, val));
        }
    });
    S_OK
}

unsafe extern "system" fn ps_commit(_this: *mut c_void) -> i32 {
    S_OK
}

// ----- Minimal COM `IPropertyDescription` implementation ----------------------------------------

#[repr(C)]
struct PropertyDescriptionVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_property_key: unsafe extern "system" fn(*mut c_void, *mut PropertyKey) -> i32,
    get_canonical_name: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32,
    get_property_type: unsafe extern "system" fn(*mut c_void, *mut u16) -> i32,
    get_display_name: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32,
    get_edit_invitation: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32,
    get_type_flags: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32,
    get_view_flags: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_default_column_width: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_display_type: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_column_state: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_grouping_range: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_relative_description_type: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_relative_description:
        unsafe extern "system" fn(*mut c_void, *const u8, *const u8, *mut *mut u16, *mut *mut u16) -> i32,
    get_sort_description: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_sort_description_label: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> i32,
    get_aggregation_type: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
    get_condition_type: unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32) -> i32,
    get_enum_type_list: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    coerce_to_canonical_value: unsafe extern "system" fn(*mut c_void, *mut u8) -> i32,
    format_for_display: unsafe extern "system" fn(*mut c_void, *const u8, u32, *mut *mut u16) -> i32,
    is_value_canonical: unsafe extern "system" fn(*mut c_void, *const u8) -> i32,
}

#[repr(C)]
struct PropertyDescription {
    vtbl: *const PropertyDescriptionVtbl,
    refs: AtomicU32,
    prop: &'static KnownProperty,
}

static PROPERTY_DESCRIPTION_VTBL: PropertyDescriptionVtbl = PropertyDescriptionVtbl {
    query_interface: pd_query_interface,
    add_ref: pd_add_ref,
    release: pd_release,
    get_property_key: pd_get_property_key,
    get_canonical_name: pd_get_canonical_name,
    get_property_type: pd_get_property_type,
    get_display_name: pd_get_canonical_name,
    get_edit_invitation: pd_not_impl_ptr,
    get_type_flags: pd_zero_u32_with_mask,
    get_view_flags: pd_zero_u32,
    get_default_column_width: pd_default_width,
    get_display_type: pd_zero_u32,
    get_column_state: pd_zero_u32,
    get_grouping_range: pd_zero_u32,
    get_relative_description_type: pd_zero_u32,
    get_relative_description: pd_rel_desc,
    get_sort_description: pd_zero_u32,
    get_sort_description_label: pd_sort_label,
    get_aggregation_type: pd_zero_u32,
    get_condition_type: pd_cond_type,
    get_enum_type_list: pd_enum_list,
    coerce_to_canonical_value: pd_noop_pv,
    format_for_display: pd_format_display,
    is_value_canonical: pd_is_canonical,
};

unsafe extern "system" fn pd_query_interface(this: *mut c_void, riid: *const [u8; 16], ppv: *mut *mut c_void) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is valid for write.
    unsafe { ppv.write(core::ptr::null_mut()) };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `riid` points to a 16-byte IID.
    let iid = unsafe { riid.read_unaligned() };
    if iid == IID_IUNKNOWN || iid == IID_IPROPERTYDESCRIPTION {
        // SAFETY: `this` is a valid `PropertyDescription`.
        unsafe {
            pd_add_ref(this);
            ppv.write(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn pd_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `PropertyDescription`.
    unsafe { &*this.cast::<PropertyDescription>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn pd_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `PropertyDescription` allocated via `Box::into_raw`.
    unsafe {
        let obj = &*this.cast::<PropertyDescription>();
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            core::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this.cast::<PropertyDescription>()));
        }
        prev - 1
    }
}

unsafe extern "system" fn pd_get_property_key(this: *mut c_void, key: *mut PropertyKey) -> i32 {
    if key.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is live; `key` is writable.
    unsafe {
        key.write_unaligned((*this.cast::<PropertyDescription>()).prop.key);
    }
    S_OK
}

unsafe extern "system" fn pd_get_canonical_name(this: *mut c_void, out: *mut *mut u16) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is live; `out` is writable.
    let units: Vec<u16> = unsafe { (*this.cast::<PropertyDescription>()).prop.name }.encode_utf16().collect();
    // SAFETY: `out` checked non-null.
    let p = unsafe { alloc_cotask_wide(&units) };
    if p.is_null() {
        return E_OUTOFMEMORY;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write(p) };
    S_OK
}

unsafe extern "system" fn pd_get_property_type(this: *mut c_void, vt: *mut u16) -> i32 {
    if vt.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is live; `vt` is writable.
    unsafe { vt.write_unaligned((*this.cast::<PropertyDescription>()).prop.vartype) };
    S_OK
}

unsafe extern "system" fn pd_not_impl_ptr(_this: *mut c_void, out: *mut *mut u16) -> i32 {
    if !out.is_null() {
        // SAFETY: `out` checked non-null.
        unsafe { out.write(core::ptr::null_mut()) };
    }
    E_NOTIMPL
}

unsafe extern "system" fn pd_zero_u32_with_mask(_this: *mut c_void, _mask: u32, out: *mut u32) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(0) };
    S_OK
}

unsafe extern "system" fn pd_zero_u32(_this: *mut c_void, out: *mut u32) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(0) };
    S_OK
}

unsafe extern "system" fn pd_default_width(_this: *mut c_void, out: *mut u32) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(20) };
    S_OK
}

unsafe extern "system" fn pd_rel_desc(
    _this: *mut c_void,
    _v1: *const u8,
    _v2: *const u8,
    d1: *mut *mut u16,
    d2: *mut *mut u16,
) -> i32 {
    if !d1.is_null() {
        // SAFETY: `d1` checked non-null.
        unsafe { d1.write(core::ptr::null_mut()) };
    }
    if !d2.is_null() {
        // SAFETY: `d2` checked non-null.
        unsafe { d2.write(core::ptr::null_mut()) };
    }
    E_NOTIMPL
}

unsafe extern "system" fn pd_sort_label(_this: *mut c_void, _desc: i32, out: *mut *mut u16) -> i32 {
    // SAFETY: delegates NULL check and zero-write to `pd_not_impl_ptr`.
    unsafe { pd_not_impl_ptr(_this, out) }
}

unsafe extern "system" fn pd_cond_type(_this: *mut c_void, ct: *mut u32, cop: *mut u32) -> i32 {
    if ct.is_null() || cop.is_null() {
        return E_POINTER;
    }
    // SAFETY: both pointers checked non-null.
    unsafe {
        ct.write_unaligned(0);
        cop.write_unaligned(0);
    }
    S_OK
}

unsafe extern "system" fn pd_enum_list(_this: *mut c_void, _riid: *const [u8; 16], ppv: *mut *mut c_void) -> i32 {
    if !ppv.is_null() {
        // SAFETY: `ppv` checked non-null.
        unsafe { ppv.write(core::ptr::null_mut()) };
    }
    E_NOTIMPL
}

unsafe extern "system" fn pd_noop_pv(_this: *mut c_void, _pv: *mut u8) -> i32 {
    S_OK
}

unsafe extern "system" fn pd_format_display(_this: *mut c_void, pv: *const u8, _flags: u32, out: *mut *mut u16) -> i32 {
    // SAFETY: delegate to `PropVariantToStringAlloc`.
    unsafe { PropVariantToStringAlloc(pv, out) }
}

unsafe extern "system" fn pd_is_canonical(_this: *mut c_void, _pv: *const u8) -> i32 {
    S_OK
}

// ----- Public exports (`propsys.h`, `propvarutil.h`) --------------------------------------------

/// `PSCreateMemoryPropertyStore(riid, ppv)`: creates an in-memory COM `IPropertyStore`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PSCreateMemoryPropertyStore(riid: *const [u8; 16], ppv: *mut *mut c_void) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` checked non-null.
    unsafe { ppv.write(core::ptr::null_mut()) };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    let obj = Box::into_raw(Box::new(MemoryPropertyStore {
        vtbl: &MEMORY_PROPERTY_STORE_VTBL,
        refs: AtomicU32::new(1),
        entries: SpinLock::new(Vec::new()),
    }))
    .cast::<c_void>();
    // SAFETY: `obj` is valid with refcount 1; release our initial ref after QI.
    unsafe {
        let hr = ps_query_interface(obj, riid, ppv);
        ps_release(obj);
        hr
    }
}

/// `PSGetPropertyKeyFromName(pszName, ppropkey)`: resolves a canonical property name (case-insensitive).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PSGetPropertyKeyFromName(name: *const u16, key: *mut u8) -> i32 {
    if name.is_null() || key.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `name` is a NUL-terminated UTF-16 string; `key` holds 20 bytes (`PROPERTYKEY`).
    let units = unsafe { wide(name) };
    let Some(prop) = find_property_by_name(units) else {
        return TYPE_E_ELEMENTNOTFOUND;
    };
    // SAFETY: `key` is a writable `PROPERTYKEY`.
    unsafe { key.cast::<PropertyKey>().write_unaligned(prop.key) };
    S_OK
}

/// `PSGetPropertyDescriptionByName(pszCanonicalName, riid, ppv)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PSGetPropertyDescriptionByName(
    name: *const u16,
    riid: *const [u8; 16],
    ppv: *mut *mut c_void,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` checked non-null.
    unsafe { ppv.write(core::ptr::null_mut()) };
    if name.is_null() || riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `name` is NUL-terminated UTF-16.
    let units = unsafe { wide(name) };
    let Some(prop) = find_property_by_name(units) else {
        return TYPE_E_ELEMENTNOTFOUND;
    };
    let obj = Box::into_raw(Box::new(PropertyDescription {
        vtbl: &PROPERTY_DESCRIPTION_VTBL,
        refs: AtomicU32::new(1),
        prop,
    }))
    .cast::<c_void>();
    // SAFETY: `obj` is valid with refcount 1; release our initial ref after QI.
    unsafe {
        let hr = pd_query_interface(obj, riid, ppv);
        pd_release(obj);
        hr
    }
}

/// `InitPropVariantFromString(psz, ppropvar)`: writes a `VT_LPWSTR` owning a `CoTaskMemAlloc` copy.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InitPropVariantFromString(s: *const u16, variant: *mut u8) -> i32 {
    if s.is_null() || variant.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `s` is NUL-terminated UTF-16; `variant` is a writable `PROPVARIANT`.
    let units = unsafe { wide(s) };
    unsafe {
        let p = alloc_cotask_wide(units);
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        variant.cast::<u16>().write_unaligned(VT_LPWSTR);
        variant.add(8).cast::<*mut u16>().write_unaligned(p);
    }
    S_OK
}

/// `InitPropVariantFromCLSID(clsid, ppropvar)` (`propvarutil.h`; sheet
/// `specs/windows/propsys.dll/InitPropVariantFromCLSID.yaml`): a `VT_CLSID` variant owning a copy
/// of the GUID in a 16-byte `CoTaskMemAlloc` block. Only the type and the pointer are written (the
/// reserved words and the rest of the variant stay as they were). Windows crashes on NULL
/// pointers; Poly answers `E_INVALIDARG`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InitPropVariantFromCLSID(clsid: *const u8, variant: *mut u8) -> i32 {
    if clsid.is_null() || variant.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a fresh 16-byte block; the caller's GUID and PROPVARIANT (the type at 0, the value at 8).
    unsafe {
        let p = CoTaskMemAlloc(16);
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        core::ptr::copy_nonoverlapping(clsid, p, 16);
        variant.cast::<u16>().write_unaligned(VT_CLSID);
        variant.add(8).cast::<*mut u8>().write_unaligned(p);
    }
    S_OK
}

/// `PropVariantToStringAlloc(propvar, ppszOut)`: allocates a UTF-16 string copy via `CoTaskMemAlloc`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PropVariantToStringAlloc(pv: *const u8, out: *mut *mut u16) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write(core::ptr::null_mut()) };
    if pv.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `pv` is a caller-supplied `PROPVARIANT`.
    let val = unsafe { PropValue::from_raw(pv) };
    let Some(units) = val.to_wide_string() else {
        return E_INVALIDARG;
    };
    // SAFETY: `out` checked non-null.
    let p = unsafe { alloc_cotask_wide(&units) };
    if p.is_null() {
        return E_OUTOFMEMORY;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write(p) };
    if matches!(val, PropValue::Empty) { S_FALSE } else { S_OK }
}

/// `PropVariantToString(propvar, psz, cch)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PropVariantToString(pv: *const u8, buf: *mut u16, cch: u32) -> i32 {
    if pv.is_null() || buf.is_null() || cch == 0 {
        return E_INVALIDARG;
    }
    // SAFETY: `pv` is readable; `buf` holds `cch` writable UTF-16 units.
    let val = unsafe { PropValue::from_raw(pv) };
    let Some(units) = val.to_wide_string() else {
        // SAFETY: `cch > 0`.
        unsafe { buf.write(0) };
        return E_INVALIDARG;
    };
    let n = units.len().min(cch as usize - 1);
    // SAFETY: `n < cch`.
    unsafe {
        if n > 0 {
            core::ptr::copy_nonoverlapping(units.as_ptr(), buf, n);
        }
        buf.add(n).write(0);
    }
    if n < units.len() {
        0x8007_007A_u32 as i32 /* HRESULT_FROM_WIN32(ERROR_INSUFFICIENT_BUFFER) */
    } else {
        S_OK
    }
}

/// `PropVariantToStringWithDefault(propvar, pszDefault)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PropVariantToStringWithDefault(pv: *const u8, default: *const u16) -> *const u16 {
    if !pv.is_null() {
        // SAFETY: `pv` is a caller-supplied `PROPVARIANT`.
        unsafe {
            let vt = pv.cast::<u16>().read_unaligned();
            if vt == VT_LPWSTR || vt == VT_BSTR {
                let p = pv.add(8).cast::<*const u16>().read_unaligned();
                if !p.is_null() {
                    return p;
                }
            }
        }
    }
    default
}

/// `PropVariantToBoolean(propvar, pfRet)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PropVariantToBoolean(pv: *const u8, out: *mut i32) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(0) };
    if pv.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `pv` is a caller-supplied `PROPVARIANT`.
    let b = match unsafe { PropValue::from_raw(pv) } {
        PropValue::Empty => return S_FALSE,
        PropValue::Scalar(VT_BOOL, bits) => (bits as i16) != 0,
        PropValue::Scalar(VT_I2 | VT_I4 | VT_UI4 | VT_I8 | VT_UI8 | VT_I1 | VT_UI1 | VT_UI2, bits) => bits != 0,
        _ => return E_INVALIDARG,
    };
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(i32::from(b)) };
    S_OK
}

/// `PropVariantToUInt32(propvar, pulRet)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PropVariantToUInt32(pv: *const u8, out: *mut u32) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(0) };
    if pv.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `pv` is a caller-supplied `PROPVARIANT`.
    let v = match unsafe { PropValue::from_raw(pv) } {
        PropValue::Empty => return S_FALSE,
        PropValue::Scalar(VT_UI4 | VT_UINT | VT_I4 | VT_INT, bits) => bits as u32,
        PropValue::Scalar(VT_UI2 | VT_I2 | VT_UI1 | VT_I1, bits) => bits as u32,
        PropValue::Scalar(VT_BOOL, bits) => u32::from((bits as i16) != 0),
        PropValue::Scalar(VT_UI8 | VT_I8, bits) => bits as u32,
        _ => return E_INVALIDARG,
    };
    // SAFETY: `out` checked non-null.
    unsafe { out.write_unaligned(v) };
    S_OK
}

poly_win32_rt::fail_exports!("propsys", value(0), [VariantCompare,]);

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn propsys_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod apps;
