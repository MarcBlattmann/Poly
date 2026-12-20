//! Our `dcomp.dll` (ADR 0155, ADR 0211): DirectComposition devices (`v1`, `DesktopDevice`/`v2`,
//! `v3`..`v5`), surface handles, targets, visuals (`Visual`..`Visual3`, `VisualDebug`), surfaces,
//! virtual surfaces, surface factories, clips, transforms, effects and animations.
//!
//! At `Commit`, every `d3d11.dll` swap chain that is the content of a visual attached to a target
//! is bound to the target's window (`PolyD3D11BindSwapChain`), and from then on its `Present` draws
//! into that window. All validation rules live in `poly_d3d::dcomp`; interface identifiers and
//! vtable orders come from `dcomp.h` (overloaded methods occupy slots in reverse declaration order,
//! as observed in `specs/windows/dcomp.dll/*.yaml`).

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

mod objects;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use poly_d3d::dcomp::{self as rules, DeviceIid, DeviceVersion};
use poly_win32_rt as _;

poly_win32_rt::process_heap_allocator!();

pub type HRESULT = i32;
pub const S_OK: HRESULT = 0;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;
pub const E_INVALIDARG: HRESULT = 0x8007_0057u32 as i32;
const DXGI_ERROR_DEVICE_REMOVED: HRESULT = 0x887A_0005u32 as i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

pub const fn guid(d1: u32, d2: u16, d3: u16, a: u16, b: u64) -> Guid {
    let a = a.to_be_bytes();
    let b = b.to_be_bytes();
    Guid { d1, d2, d3, d4: [a[0], a[1], b[2], b[3], b[4], b[5], b[6], b[7]] }
}

pub const IID_IUNKNOWN: Guid = guid(0, 0, 0, 0xC000, 0x46);
pub const IID_IDXGIDEVICE: Guid = guid(0x54ec77fa, 0x1377, 0x44e6, 0x8c32, 0x88fd5f44c84c);
pub const IID_ID3D11DEVICE: Guid = guid(0xdb6f6ddb, 0xac77, 0x4e88, 0x8253, 0x819df9bbf140);
pub const IID_ID3D11TEXTURE2D: Guid = guid(0x6f15aaf2, 0xd208, 0x4e89, 0x9ab4, 0x489535d34f9c);
pub const IID_IDXGISURFACE: Guid = guid(0xcafcb56c, 0x6ac3, 0x4889, 0xbf47, 0x9e23bbd260ec);

const IID_DEVICE: Guid = guid(0xC37EA93A, 0xE7AA, 0x450D, 0xB16F, 0x9746CB0407F3);
const IID_DEVICE2: Guid = guid(0x75F6468D, 0x1B8E, 0x447C, 0x9BC6, 0x75FEA80B5B25);
const IID_DESKTOP_DEVICE: Guid = guid(0x5F4633FE, 0x1E08, 0x4CB8, 0x8C75, 0xCE24333F5602);
const IID_DEVICE3: Guid = guid(0x0987CB06, 0xF916, 0x48BF, 0x8D35, 0xCE7641781BD9);
const IID_DEVICE4: Guid = guid(0x85FC5CCA, 0x2DA6, 0x494C, 0x86B6, 0x4A775C049B8A);
const IID_DEVICE5: Guid = guid(0x2C6BEBFE, 0xA603, 0x472F, 0xAF34, 0xD2443356E61B);
const IID_DEVICE_DEBUG: Guid = guid(0xA1A3C64A, 0x224F, 0x4A81, 0x9773, 0x4F03A89D3C6C);

const IID_TARGET: Guid = guid(0xeacdd04c, 0x117e, 0x4e17, 0x88f4, 0xd1b12b0e3d89);
const IID_VISUAL: Guid = guid(0x4d93059d, 0x097b, 0x4651, 0x9a60, 0xf0f25116e2f3);
const IID_VISUAL2: Guid = guid(0xE8DE1639, 0x4331, 0x4B26, 0xBC5F, 0x6A321D347A85);
const IID_VISUAL3: Guid = guid(0x2775F462, 0xB6C1, 0x4015, 0xB0BE, 0xB3E7D6A4976D);
const IID_VISUAL_DEBUG: Guid = guid(0xFED2B808, 0x5EB4, 0x43A0, 0xAEA3, 0x35F65280F91B);

#[cfg_attr(target_arch = "x86", link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ntdll", kind = "raw-dylib"))]
unsafe extern "system" {
    fn PolyDebugPrint(text: *const u8, length: usize) -> u32;
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> usize;
    fn GetProcAddress(module: usize, name: *const u8) -> usize;
    fn CreateEventW(attrs: *const c_void, manual: i32, initial: i32, name: *const u16) -> usize;
    fn GetHandleInformation(h: usize, flags: *mut u32) -> i32;
    fn QueryPerformanceCounter(v: *mut i64) -> i32;
    fn QueryPerformanceFrequency(v: *mut i64) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn IsWindow(hwnd: usize) -> i32;
    fn GetDesktopWindow() -> usize;
}

pub fn log(text: &str) {
    // SAFETY: the service reads `text.len()` bytes.
    unsafe { PolyDebugPrint(text.as_ptr(), text.len()) };
}

pub fn log_iid(what: &str, iid: &Guid) {
    let d = iid.d4;
    log(&alloc::format!(
        "stub: dcomp: {what} has no interface {{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
        iid.d1,
        iid.d2,
        iid.d3,
        d[0],
        d[1],
        d[2],
        d[3],
        d[4],
        d[5],
        d[6],
        d[7]
    ));
}

fn d3d11_export(name: &core::ffi::CStr) -> usize {
    let dll: [u16; 10] = [100, 51, 100, 49, 49, 46, 100, 108, 108, 0];
    // SAFETY: NUL-terminated names.
    unsafe {
        let m = LoadLibraryW(dll.as_ptr());
        if m == 0 {
            return 0;
        }
        GetProcAddress(m, name.as_ptr() as *const u8)
    }
}

fn bind_swap_chain(content: *mut c_void, hwnd: usize) -> bool {
    let f = d3d11_export(c"PolyD3D11BindSwapChain");
    if f == 0 {
        return false;
    }
    type Bind = unsafe extern "system" fn(*mut c_void, usize) -> i32;
    // SAFETY: d3d11.dll's export of that signature.
    unsafe { core::mem::transmute::<usize, Bind>(f)(content, hwnd) != 0 }
}

fn is_d3d11_swap_chain(content: *mut c_void) -> bool {
    let f = d3d11_export(c"PolyD3D11IsSwapChain");
    if f == 0 {
        return false;
    }
    type Check = unsafe extern "system" fn(*mut c_void) -> i32;
    // SAFETY: d3d11.dll's export of that signature.
    unsafe { core::mem::transmute::<usize, Check>(f)(content) != 0 }
}

// ----- spin lock

pub struct Lock<T> {
    busy: AtomicBool,
    val: UnsafeCell<T>,
}
// SAFETY: `val` is accessed only while `busy` is held.
unsafe impl<T: Send> Sync for Lock<T> {}

impl<T> Lock<T> {
    pub const fn new(val: T) -> Self {
        Lock { busy: AtomicBool::new(false), val: UnsafeCell::new(val) }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.busy.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: lock held.
        let r = f(unsafe { &mut *self.val.get() });
        self.busy.store(false, Ordering::Release);
        r
    }
}

// ----- surface handles & active window targets

static SURFACE_HANDLES: Lock<Vec<usize>> = Lock::new(Vec::new());
/// `(hwnd, topmost, committed)` entries for active window targets.
static ACTIVE_TARGETS: Lock<Vec<(usize, bool, bool)>> = Lock::new(Vec::new());
/// Total successful `Commit()` calls across this process (for `dwmapi` timing info).
static COMMIT_COUNT: AtomicU64 = AtomicU64::new(0);

fn handle_is_open(h: usize) -> bool {
    let mut flags = 0u32;
    // SAFETY: any handle value may be queried; `flags` is ours.
    unsafe { GetHandleInformation(h, &mut flags) != 0 }
}

/// For `dxgi.dll`: whether `handle` was created by `DCompositionCreateSurfaceHandle` and is open.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PolyDCompIsSurfaceHandle(handle: usize) -> i32 {
    if handle == 0 || !handle_is_open(handle) {
        return 0;
    }
    let found = SURFACE_HANDLES.with(|v| {
        v.retain(|&h| handle_is_open(h));
        v.contains(&handle)
    });
    i32::from(found)
}

/// For `dwmapi.dll`: whether `hwnd` (or any window if `hwnd == 0`) has a committed DirectComposition
/// target in this process.
#[unsafe(no_mangle)]
pub extern "system" fn PolyDCompHasActiveTarget(hwnd: usize) -> i32 {
    let active = ACTIVE_TARGETS.with(|v| v.iter().any(|&(h, _, committed)| committed && (hwnd == 0 || h == hwnd)));
    i32::from(active)
}

/// For `dwmapi.dll`: monotonic count of committed DirectComposition frames in this process.
#[unsafe(no_mangle)]
pub extern "system" fn PolyDCompGetCommitCount() -> u64 {
    COMMIT_COUNT.load(Ordering::Acquire)
}

// ----- base COM object header (with hidden reference count in upper bits)

const HIDDEN_SHIFT: u32 = 20;
const HIDDEN: u32 = 1 << HIDDEN_SHIFT;
const PUBLIC_MASK: u32 = HIDDEN - 1;

type MoreFn = unsafe fn(*mut c_void, &Guid) -> *mut c_void;

#[repr(C)]
pub struct Obj {
    vtbl: *const c_void,
    refs: AtomicU32,
    iids: &'static [Guid],
    more: Option<MoreFn>,
    dtor: unsafe fn(*mut c_void),
    name: &'static str,
}

impl Obj {
    pub fn new(vtbl: *const c_void, iids: &'static [Guid], dtor: unsafe fn(*mut c_void), name: &'static str) -> Self {
        Obj { vtbl, refs: AtomicU32::new(1), iids, more: None, dtor, name }
    }
}

#[repr(C)]
struct Part {
    vtbl: *const c_void,
    owner: *mut c_void,
}

#[repr(transparent)]
pub struct Vt<const N: usize>(pub [*const c_void; N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Vt<N> {}

impl<const N: usize> Vt<N> {
    pub fn ptr(&'static self) -> *const c_void {
        self.0.as_ptr() as *const c_void
    }
}

pub fn into_raw<T>(v: T) -> *mut c_void {
    Box::into_raw(Box::new(v)) as *mut c_void
}

pub unsafe fn drop_box<T>(p: *mut c_void) {
    // SAFETY: allocated with `Box::into_raw` of a `T`.
    drop(unsafe { Box::from_raw(p as *mut T) });
}

unsafe fn obj<'a>(p: *mut c_void) -> &'a Obj {
    // SAFETY: every object of this DLL begins with an `Obj`.
    unsafe { &*(p as *const Obj) }
}

pub unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: an object of this DLL.
    (unsafe { obj(this) }.refs.fetch_add(1, Ordering::Relaxed) + 1) & PUBLIC_MASK
}

pub unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: an object of this DLL.
    let o = unsafe { obj(this) };
    let n = o.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if n == 0 {
        // SAFETY: last reference released.
        unsafe { (o.dtor)(this) };
    }
    n & PUBLIC_MASK
}

unsafe fn hold(p: *mut c_void) {
    // SAFETY: an object of this DLL.
    unsafe { obj(p) }.refs.fetch_add(HIDDEN, Ordering::Relaxed);
}

unsafe fn unhold(p: *mut c_void) {
    // SAFETY: an object of this DLL.
    let o = unsafe { obj(p) };
    let n = o.refs.fetch_sub(HIDDEN, Ordering::AcqRel) - HIDDEN;
    if n == 0 {
        // SAFETY: last reference released.
        unsafe { (o.dtor)(p) };
    }
}

pub unsafe extern "system" fn query_interface(this: *mut c_void, riid: *const Guid, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's GUID; an object of this DLL.
    let (iid, o) = unsafe { (*riid, obj(this)) };
    if iid == IID_IUNKNOWN && o.more.is_some() {
        // SAFETY: object provides tear-off IUnknown identity.
        let p = unsafe { o.more.unwrap_unchecked()(this, &iid) };
        if !p.is_null() {
            // SAFETY: caller's output pointer.
            unsafe { *out = p };
            return S_OK;
        }
    }
    if iid == IID_IUNKNOWN || o.iids.contains(&iid) {
        // SAFETY: live object.
        unsafe {
            add_ref(this);
            *out = this;
        }
        return S_OK;
    }
    if let Some(more) = o.more {
        // SAFETY: object's tear-off lookup.
        let p = unsafe { more(this, &iid) };
        if !p.is_null() {
            // SAFETY: caller's output pointer.
            unsafe { *out = p };
            return S_OK;
        }
    }
    log_iid(o.name, &iid);
    E_NOINTERFACE
}

unsafe extern "system" fn part_qi(this: *mut c_void, riid: *const Guid, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: a `Part` of a live object.
    unsafe { query_interface((*(this as *const Part)).owner, riid, out) }
}

unsafe extern "system" fn part_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: a `Part` of a live object.
    unsafe { add_ref((*(this as *const Part)).owner) }
}

unsafe extern "system" fn part_release(this: *mut c_void) -> u32 {
    // SAFETY: a `Part` of a live object.
    unsafe { release((*(this as *const Part)).owner) }
}

pub unsafe fn com_qi(p: *mut c_void, riid: &Guid) -> (HRESULT, *mut c_void) {
    let mut out = core::ptr::null_mut();
    if p.is_null() {
        return (E_NOINTERFACE, out);
    }
    // SAFETY: COM object slot 0 is QueryInterface.
    let hr = unsafe {
        let vt = *(p as *const *const usize);
        let f: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HRESULT =
            core::mem::transmute(*vt);
        f(p, riid, &mut out)
    };
    (hr, out)
}

pub unsafe fn com_add_ref(p: *mut c_void) {
    if !p.is_null() {
        // SAFETY: COM object slot 1 is AddRef.
        unsafe {
            let vt = *(p as *const *const usize);
            let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(*vt.add(1));
            f(p);
        }
    }
}

pub unsafe fn com_release(p: *mut c_void) {
    if !p.is_null() {
        // SAFETY: COM object slot 2 is Release.
        unsafe {
            let vt = *(p as *const *const usize);
            let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(*vt.add(2));
            f(p);
        }
    }
}

// ----- device

#[repr(C)]
struct Device {
    obj: Obj,
    v1_part: Part,
    v3_part: Part,
    debug_part: Part,
    unknown_part: Part,
    version: DeviceVersion,
    dxgi_device: *mut c_void,
    d3d11_device: *mut c_void,
    poisoned: AtomicBool,
    removed: AtomicBool,
    targets: Lock<Vec<*mut c_void>>,
    scene: Lock<rules::DCompDevice>,
}

// SAFETY: `targets` is protected by `Lock`.
unsafe impl Send for Device {}

static DEVICE_V1_IIDS: [Guid; 1] = [IID_DEVICE];
static DEVICE_DESKTOP_IIDS: [Guid; 2] = [IID_DEVICE2, IID_DESKTOP_DEVICE];

/// `IDCompositionDevice` (27 slots).
static DEVICE_V1_VTBL: Vt<27> = Vt([
    part_qi as *const c_void,
    part_add_ref as *const c_void,
    part_release as *const c_void,
    commit as *const c_void,
    wait_for_commit_completion as *const c_void,
    get_frame_statistics as *const c_void,
    create_target_for_hwnd as *const c_void,
    create_visual as *const c_void,
    create_surface as *const c_void,
    create_virtual_surface as *const c_void,
    create_surface_from_handle as *const c_void,
    create_surface_from_hwnd as *const c_void,
    create_translate_transform as *const c_void,
    create_scale_transform as *const c_void,
    create_rotate_transform as *const c_void,
    create_skew_transform as *const c_void,
    create_matrix_transform as *const c_void,
    create_transform_group as *const c_void,
    create_translate_transform_3d as *const c_void,
    create_scale_transform_3d as *const c_void,
    create_rotate_transform_3d as *const c_void,
    create_matrix_transform_3d as *const c_void,
    create_transform_3d_group as *const c_void,
    create_effect_group as *const c_void,
    create_rectangle_clip as *const c_void,
    create_animation as *const c_void,
    check_device_state as *const c_void,
]);

/// `IDCompositionDevice` direct primary vtable (for v1 objects only: same pointer as IUnknown).
static DEVICE_V1_PRIMARY_VTBL: Vt<27> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    commit as *const c_void,
    wait_for_commit_completion as *const c_void,
    get_frame_statistics as *const c_void,
    create_target_for_hwnd as *const c_void,
    create_visual as *const c_void,
    create_surface as *const c_void,
    create_virtual_surface as *const c_void,
    create_surface_from_handle as *const c_void,
    create_surface_from_hwnd as *const c_void,
    create_translate_transform as *const c_void,
    create_scale_transform as *const c_void,
    create_rotate_transform as *const c_void,
    create_skew_transform as *const c_void,
    create_matrix_transform as *const c_void,
    create_transform_group as *const c_void,
    create_translate_transform_3d as *const c_void,
    create_scale_transform_3d as *const c_void,
    create_rotate_transform_3d as *const c_void,
    create_matrix_transform_3d as *const c_void,
    create_transform_3d_group as *const c_void,
    create_effect_group as *const c_void,
    create_rectangle_clip as *const c_void,
    create_animation as *const c_void,
    check_device_state as *const c_void,
]);

/// `IDCompositionDesktopDevice` (`IDCompositionDevice2` + 3 methods, 27 slots).
static DESKTOP_DEVICE_VTBL: Vt<27> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    commit as *const c_void,
    wait_for_commit_completion as *const c_void,
    get_frame_statistics as *const c_void,
    create_visual as *const c_void,
    create_surface_factory as *const c_void,
    create_surface as *const c_void,
    create_virtual_surface as *const c_void,
    create_translate_transform as *const c_void,
    create_scale_transform as *const c_void,
    create_rotate_transform as *const c_void,
    create_skew_transform as *const c_void,
    create_matrix_transform as *const c_void,
    create_transform_group as *const c_void,
    create_translate_transform_3d as *const c_void,
    create_scale_transform_3d as *const c_void,
    create_rotate_transform_3d as *const c_void,
    create_matrix_transform_3d as *const c_void,
    create_transform_3d_group as *const c_void,
    create_effect_group as *const c_void,
    create_rectangle_clip as *const c_void,
    create_animation as *const c_void,
    create_target_for_hwnd as *const c_void,
    create_surface_from_handle as *const c_void,
    create_surface_from_hwnd as *const c_void,
]);

/// `IDCompositionDevice3` / `4` / `5` (37 slots: Device2 + 13 effect factories).
static DEVICE_V3_VTBL: Vt<37> = Vt([
    part_qi as *const c_void,
    part_add_ref as *const c_void,
    part_release as *const c_void,
    commit as *const c_void,
    wait_for_commit_completion as *const c_void,
    get_frame_statistics as *const c_void,
    create_visual as *const c_void,
    create_surface_factory as *const c_void,
    create_surface as *const c_void,
    create_virtual_surface as *const c_void,
    create_translate_transform as *const c_void,
    create_scale_transform as *const c_void,
    create_rotate_transform as *const c_void,
    create_skew_transform as *const c_void,
    create_matrix_transform as *const c_void,
    create_transform_group as *const c_void,
    create_translate_transform_3d as *const c_void,
    create_scale_transform_3d as *const c_void,
    create_rotate_transform_3d as *const c_void,
    create_matrix_transform_3d as *const c_void,
    create_transform_3d_group as *const c_void,
    create_effect_group as *const c_void,
    create_rectangle_clip as *const c_void,
    create_animation as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
    create_effect as *const c_void,
]);

static DEBUG_VTBL: Vt<5> = Vt([
    part_qi as *const c_void,
    part_add_ref as *const c_void,
    part_release as *const c_void,
    accept as *const c_void,
    accept as *const c_void,
]);

static UNKNOWN_VTBL: Vt<3> =
    Vt([part_qi as *const c_void, part_add_ref as *const c_void, part_release as *const c_void]);

/// Resolve a `Device` pointer from either the primary device pointer or one of its tear-offs.
unsafe fn dev_ptr(this: *mut c_void) -> *mut c_void {
    // SAFETY: a COM object's first word is its vtable.
    let vt = unsafe { *(this as *const *const c_void) };
    if vt == DEVICE_V1_PRIMARY_VTBL.ptr() || vt == DESKTOP_DEVICE_VTBL.ptr() {
        this
    } else {
        // SAFETY: `v1_part`, `v3_part`, `debug_part`, `unknown_part` are `Part` structs.
        unsafe { (*(this as *const Part)).owner }
    }
}

unsafe fn dev_ref<'a>(this: *mut c_void) -> &'a Device {
    // SAFETY: live device of this DLL.
    unsafe { &*(dev_ptr(this) as *const Device) }
}

pub fn device_d3d11(dev: *mut c_void) -> *mut c_void {
    if dev.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: live device of this DLL.
    unsafe { (*(dev as *const Device)).d3d11_device }
}

pub fn mark_device_poisoned(dev: *mut c_void) {
    if !dev.is_null() {
        // SAFETY: live device of this DLL.
        unsafe {
            let d = &*(dev as *const Device);
            d.poisoned.store(true, Ordering::Release);
            d.scene.with(|s| s.mark_poisoned());
        }
    }
}

pub fn with_device_scene<R>(dev: *mut c_void, f: impl FnOnce(&mut rules::DCompDevice) -> R) -> Option<R> {
    if dev.is_null() {
        return None;
    }
    // SAFETY: live device of this DLL.
    Some(unsafe { (*(dev as *const Device)).scene.with(f) })
}

unsafe fn device_more(p: *mut c_void, iid: &Guid) -> *mut c_void {
    // SAFETY: live v2/v3 `Device`.
    let d = unsafe { &mut *(p as *mut Device) };
    let part = if *iid == IID_DEVICE {
        &mut d.v1_part as *mut Part
    } else if *iid == IID_DEVICE_DEBUG {
        &mut d.debug_part as *mut Part
    } else if *iid == IID_IUNKNOWN {
        &mut d.unknown_part as *mut Part
    } else if d.version == DeviceVersion::V3 && matches!(*iid, IID_DEVICE3 | IID_DEVICE4 | IID_DEVICE5) {
        &mut d.v3_part as *mut Part
    } else {
        return core::ptr::null_mut();
    };
    // SAFETY: live device.
    unsafe { add_ref(p) };
    part as *mut c_void
}

unsafe fn drop_device(p: *mut c_void) {
    // SAFETY: made by `new_device`.
    let d = unsafe { Box::from_raw(p as *mut Device) };
    for t in d.targets.with(core::mem::take) {
        // SAFETY: references taken in `create_target_for_hwnd`.
        unsafe { release(t) };
    }
    // SAFETY: references taken in `new_device`.
    unsafe {
        com_release(d.d3d11_device);
        com_release(d.dxgi_device);
    }
}

fn new_device(version: DeviceVersion, dxgi_device: *mut c_void, d3d11_device: *mut c_void) -> *mut c_void {
    let (vtbl, iids, more): (_, &'static [Guid], Option<MoreFn>) = match version {
        DeviceVersion::V1 => (DEVICE_V1_PRIMARY_VTBL.ptr(), &DEVICE_V1_IIDS, None),
        DeviceVersion::V2 | DeviceVersion::V3 => (DESKTOP_DEVICE_VTBL.ptr(), &DEVICE_DESKTOP_IIDS, Some(device_more)),
    };
    let mut obj = Obj::new(vtbl, iids, drop_device, "IDCompositionDevice");
    obj.more = more;
    let p = into_raw(Device {
        obj,
        v1_part: Part { vtbl: DEVICE_V1_VTBL.ptr(), owner: core::ptr::null_mut() },
        v3_part: Part { vtbl: DEVICE_V3_VTBL.ptr(), owner: core::ptr::null_mut() },
        debug_part: Part { vtbl: DEBUG_VTBL.ptr(), owner: core::ptr::null_mut() },
        unknown_part: Part { vtbl: UNKNOWN_VTBL.ptr(), owner: core::ptr::null_mut() },
        version,
        dxgi_device,
        d3d11_device,
        poisoned: AtomicBool::new(false),
        removed: AtomicBool::new(false),
        targets: Lock::new(Vec::new()),
        scene: Lock::new(rules::DCompDevice::new()),
    });
    // SAFETY: newly allocated `Device`.
    unsafe {
        let d = &mut *(p as *mut Device);
        d.v1_part.owner = p;
        d.v3_part.owner = p;
        d.debug_part.owner = p;
        d.unknown_part.owner = p;
    }
    p
}

fn classify_device_iid(iid: &Guid) -> DeviceIid {
    if *iid == IID_DEVICE {
        DeviceIid::Device
    } else if *iid == IID_DEVICE2 {
        DeviceIid::Device2
    } else if *iid == IID_DESKTOP_DEVICE {
        DeviceIid::DesktopDevice
    } else if *iid == IID_DEVICE3 {
        DeviceIid::Device3
    } else if *iid == IID_DEVICE4 {
        DeviceIid::Device4
    } else if *iid == IID_DEVICE5 {
        DeviceIid::Device5
    } else if *iid == IID_DEVICE_DEBUG {
        DeviceIid::DeviceDebug
    } else if *iid == IID_IUNKNOWN {
        DeviceIid::Unknown
    } else {
        DeviceIid::Other
    }
}

/// `Commit`: commits the `poly_d3d::dcomp::DCompDevice` scene graph and binds every swap chain in
/// every target's visual tree to its window (guarding against visual cycles).
unsafe extern "system" fn commit(this: *mut c_void) -> HRESULT {
    // SAFETY: live device.
    let d = unsafe { dev_ref(this) };
    if d.poisoned.load(Ordering::Acquire) {
        d.removed.store(true, Ordering::Release);
        return DXGI_ERROR_DEVICE_REMOVED;
    }
    let commit_res = d.scene.with(|scene| scene.commit());
    if let Err(hr) = commit_res {
        if hr == DXGI_ERROR_DEVICE_REMOVED {
            d.removed.store(true, Ordering::Release);
        }
        return hr;
    }
    COMMIT_COUNT.fetch_add(1, Ordering::Release);
    let targets = d.targets.with(|v| v.clone());
    let mut visited = Vec::new();
    for t in targets {
        // SAFETY: live target held by the device.
        let (root, hwnd, topmost) = unsafe {
            let tr = &*(t as *const Target);
            (tr.root.with(|r| *r), tr.hwnd, tr.topmost)
        };
        let has_root = !root.is_null();
        ACTIVE_TARGETS.with(|v| {
            if let Some(entry) = v.iter_mut().find(|e| e.0 == hwnd && e.1 == topmost) {
                entry.2 = has_root;
            }
        });
        if has_root {
            visited.clear();
            // SAFETY: live visual of this DLL.
            unsafe { bind_tree(root, hwnd, &mut visited) };
        }
    }
    S_OK
}

unsafe fn bind_tree(v: *mut c_void, hwnd: usize, visited: &mut Vec<usize>) {
    if visited.contains(&(v as usize)) {
        return;
    }
    visited.push(v as usize);
    // SAFETY: live visual.
    let vis = unsafe { &*(v as *const Visual) };
    let (content, children) = vis.state.with(|s| (s.content, s.children.clone()));
    // SAFETY: check whether content is one of our surfaces first; otherwise try swap chain bind.
    if !content.is_null() && !unsafe { objects::is_surface(content) } && !bind_swap_chain(content, hwnd) {
        log("stub: dcomp: a visual's content is not a swap chain of d3d11.dll");
    }
    for c in children {
        // SAFETY: live child visual (held via hidden reference).
        unsafe { bind_tree(c, hwnd, visited) };
    }
}

unsafe extern "system" fn wait_for_commit_completion(this: *mut c_void) -> HRESULT {
    // SAFETY: live device.
    let d = unsafe { dev_ref(this) };
    d.scene.with(|scene| {
        scene.wait_for_commit_completion();
    });
    S_OK
}

/// `GetFrameStatistics`: 40-byte `DCOMPOSITION_FRAME_STATISTICS` with real QPF/QPC and a monotonic
/// `currentTime` (`IDCompositionDevice.Commit.yaml` `frame_statistics`).
unsafe extern "system" fn get_frame_statistics(this: *mut c_void, out: *mut u8) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let mut freq = 0i64;
    let mut now = 0i64;
    // SAFETY: outputs are ours.
    unsafe {
        QueryPerformanceFrequency(&mut freq);
        QueryPerformanceCounter(&mut now);
    }
    static LAST_TIME: AtomicI64 = AtomicI64::new(0);
    let prev = LAST_TIME.fetch_max(now, Ordering::Relaxed).max(now);
    // SAFETY: live device.
    let stats = unsafe { dev_ref(this) }.scene.with(|scene| scene.frame_statistics(prev, freq));
    let bytes = stats.to_bytes();
    // SAFETY: caller's DCOMPOSITION_FRAME_STATISTICS (40 bytes).
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
    }
    S_OK
}

unsafe extern "system" fn check_device_state(this: *mut c_void, valid: *mut i32) -> HRESULT {
    if valid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: live device; caller's output.
    let removed = unsafe { dev_ref(this) }.removed.load(Ordering::Acquire);
    // SAFETY: caller's output.
    unsafe { *valid = i32::from(!removed) };
    S_OK
}

unsafe extern "system" fn create_target_for_hwnd(
    this: *mut c_void,
    hwnd: usize,
    topmost: i32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    // SAFETY: system calls validating the window handle.
    if hwnd == 0 || unsafe { IsWindow(hwnd) } == 0 || hwnd == unsafe { GetDesktopWindow() } {
        return E_INVALIDARG;
    }
    let top = topmost != 0;
    let duplicate = ACTIVE_TARGETS.with(|v| {
        if v.iter().any(|&(h, tp, _)| h == hwnd && tp == top) {
            true
        } else {
            v.push((hwnd, top, false));
            false
        }
    });
    if duplicate {
        return rules::DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED;
    }
    // SAFETY: live device.
    let dev = unsafe { dev_ptr(this) };
    // SAFETY: live device.
    let target_id = match unsafe { dev_ref(dev) }.scene.with(|s| s.create_target(hwnd, top)) {
        Ok(id) => id,
        Err(hr) => {
            ACTIVE_TARGETS.with(|v| v.retain(|&(h, tp, _)| !(h == hwnd && tp == top)));
            return hr;
        }
    };
    // SAFETY: live device.
    unsafe { add_ref(dev) };
    let t = into_raw(Target {
        obj: Obj::new(TARGET_VTBL.ptr(), &TARGET_IIDS, drop_target, "IDCompositionTarget"),
        hwnd,
        topmost: top,
        target_id,
        root: Lock::new(core::ptr::null_mut()),
        device: dev,
    });
    // SAFETY: live device; device keeps a reference to its target.
    unsafe {
        add_ref(t);
        dev_ref(dev).targets.with(|v| v.push(t));
        *out = t;
    }
    S_OK
}

unsafe extern "system" fn create_visual(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: live device.
    let dev = unsafe { dev_ptr(this) };
    let is_v1 = unsafe { dev_ref(dev) }.version == DeviceVersion::V1;
    let visual_id = unsafe { dev_ref(dev) }.scene.with(|s| s.create_visual());
    // SAFETY: live device.
    unsafe { add_ref(dev) };
    let iids: &'static [Guid] = if is_v1 { &VISUAL1_IIDS } else { &VISUAL3_IIDS };
    let v = into_raw(Visual {
        obj: Obj::new(VISUAL_VTBL.ptr(), iids, drop_visual, "IDCompositionVisual"),
        device: dev,
        visual_id,
        is_v1,
        parent: core::sync::atomic::AtomicUsize::new(0),
        state: Lock::new(VisualState { content: core::ptr::null_mut(), children: Vec::new() }),
    });
    // SAFETY: caller's output.
    unsafe { *out = v };
    S_OK
}

unsafe fn make_surface(
    this: *mut c_void,
    w: u32,
    h: u32,
    format: u32,
    alpha: u32,
    virt: bool,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    // SAFETY: live device.
    let dev = unsafe { dev_ptr(this) };
    let desktop = unsafe { dev_ref(dev) }.version != DeviceVersion::V1;
    let huge = match rules::check_surface(w, h, format, alpha, desktop, virt) {
        Ok(h) => h,
        Err(hr) => return hr,
    };
    let surface_id = match unsafe { dev_ref(dev) }.scene.with(|s| s.create_surface(w, h, format, alpha, desktop, virt))
    {
        Ok(id) => id,
        Err(hr) => return hr,
    };
    // SAFETY: caller's output.
    unsafe { *out = objects::new_surface(dev, surface_id, w, h, format, virt, huge) };
    S_OK
}

unsafe extern "system" fn create_surface(
    this: *mut c_void,
    w: u32,
    h: u32,
    format: u32,
    alpha: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: live device and caller's arguments.
    unsafe { make_surface(this, w, h, format, alpha, false, out) }
}

unsafe extern "system" fn create_virtual_surface(
    this: *mut c_void,
    w: u32,
    h: u32,
    format: u32,
    alpha: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: live device and caller's arguments.
    unsafe { make_surface(this, w, h, format, alpha, true, out) }
}

unsafe extern "system" fn create_surface_from_handle(
    this: *mut c_void,
    handle: usize,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    if handle != 0 {
        if handle == usize::MAX || !handle_is_open(handle) {
            return rules::HRESULT_INVALID_HANDLE;
        }
        let ok = SURFACE_HANDLES.with(|v| {
            v.retain(|&h| handle_is_open(h));
            v.contains(&handle)
        });
        if !ok {
            return rules::HRESULT_INVALID_HANDLE;
        }
    }
    // SAFETY: live device; caller's output.
    let dev = unsafe { dev_ptr(this) };
    unsafe { *out = objects::new_handle_surface(dev) };
    S_OK
}

unsafe extern "system" fn create_surface_from_hwnd(this: *mut c_void, hwnd: usize, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    // SAFETY: system call validating window handle.
    if hwnd == 0 || unsafe { IsWindow(hwnd) } == 0 {
        return E_INVALIDARG;
    }
    // SAFETY: live device; caller's output.
    let dev = unsafe { dev_ptr(this) };
    unsafe { *out = objects::new_handle_surface(dev) };
    S_OK
}

unsafe extern "system" fn create_surface_factory(
    this: *mut c_void,
    rendering: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    if rendering.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: probe caller's rendering device for IDXGIDevice.
    let (hr, dxgi) = unsafe { com_qi(rendering, &IID_IDXGIDEVICE) };
    if hr != S_OK || dxgi.is_null() {
        return if hr < 0 { hr } else { E_NOINTERFACE };
    }
    // SAFETY: release probe ref after `new_surface_factory` takes its own.
    let dev = unsafe { dev_ptr(this) };
    // SAFETY: caller's output.
    unsafe {
        *out = objects::new_surface_factory(dev, dxgi);
        com_release(dxgi);
    }
    S_OK
}

macro_rules! simple_factory {
    ($name:ident, $ctor:expr) => {
        unsafe extern "system" fn $name(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
            if out.is_null() {
                return E_INVALIDARG;
            }
            // SAFETY: live device; caller's output.
            let dev = unsafe { dev_ptr(this) };
            // SAFETY: caller's output.
            unsafe { *out = ($ctor)(dev) };
            S_OK
        }
    };
}

simple_factory!(create_translate_transform, |d| objects::new_transform_2d(d, false));
simple_factory!(create_scale_transform, |d| objects::new_transform_2d(d, false));
simple_factory!(create_rotate_transform, |d| objects::new_transform_2d(d, false));
simple_factory!(create_skew_transform, |d| objects::new_transform_2d(d, true));
simple_factory!(create_matrix_transform, objects::new_matrix_transform);
simple_factory!(create_translate_transform_3d, objects::new_transform_3d);
simple_factory!(create_scale_transform_3d, objects::new_transform_3d);
simple_factory!(create_rotate_transform_3d, objects::new_transform_3d);
simple_factory!(create_matrix_transform_3d, objects::new_transform_3d);
simple_factory!(create_effect_group, objects::new_effect);
simple_factory!(create_rectangle_clip, objects::new_rectangle_clip);
simple_factory!(create_animation, objects::new_animation);
simple_factory!(create_effect, objects::new_effect);

unsafe extern "system" fn create_transform_group(
    this: *mut c_void,
    transforms: *const *mut c_void,
    count: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    if transforms.is_null() {
        return E_INVALIDARG;
    }
    for i in 0..count as usize {
        // SAFETY: caller's array of `count` pointers.
        let p = unsafe { *transforms.add(i) };
        if !unsafe { objects::is_transform(p) } {
            return E_INVALIDARG;
        }
    }
    // SAFETY: live device; caller's output.
    let dev = unsafe { dev_ptr(this) };
    // SAFETY: caller's output.
    unsafe { *out = objects::new_transform_group(dev, false) };
    S_OK
}

unsafe extern "system" fn create_transform_3d_group(
    this: *mut c_void,
    transforms: *const *mut c_void,
    count: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    if transforms.is_null() {
        return E_INVALIDARG;
    }
    for i in 0..count as usize {
        // SAFETY: caller's array of `count` pointers.
        let p = unsafe { *transforms.add(i) };
        if !unsafe { objects::is_transform_3d(p) } {
            return E_INVALIDARG;
        }
    }
    // SAFETY: live device; caller's output.
    let dev = unsafe { dev_ptr(this) };
    // SAFETY: caller's output.
    unsafe { *out = objects::new_transform_group(dev, true) };
    S_OK
}

// ----- targets

#[repr(C)]
struct Target {
    obj: Obj,
    hwnd: usize,
    topmost: bool,
    target_id: rules::TargetId,
    root: Lock<*mut c_void>,
    device: *mut c_void,
}

// SAFETY: `root` is protected by `Lock`.
unsafe impl Send for Target {}

static TARGET_IIDS: [Guid; 1] = [IID_TARGET];
static TARGET_VTBL: Vt<4> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    set_root as *const c_void,
]);

unsafe fn drop_target(p: *mut c_void) {
    // SAFETY: made by `create_target_for_hwnd`.
    let t = unsafe { Box::from_raw(p as *mut Target) };
    ACTIVE_TARGETS.with(|v| v.retain(|&(h, tp, _)| !(h == t.hwnd && tp == t.topmost)));
    if !t.device.is_null() {
        with_device_scene(t.device, |s| s.drop_target(t.target_id));
    }
    let root = t.root.with(|r| core::mem::replace(r, core::ptr::null_mut()));
    if !root.is_null() {
        // SAFETY: reference taken by `set_root`.
        unsafe { release(root) };
    }
    if !t.device.is_null() {
        // SAFETY: reference taken by `create_target_for_hwnd`.
        unsafe { release(t.device) };
    }
}

unsafe extern "system" fn set_root(this: *mut c_void, visual: *mut c_void) -> HRESULT {
    // SAFETY: live target.
    let t = unsafe { &*(this as *const Target) };
    let root_id = if !visual.is_null() {
        // SAFETY: caller's visual of this DLL.
        unsafe {
            add_ref(visual);
            Some((*(visual as *const Visual)).visual_id)
        }
    } else {
        None
    };
    with_device_scene(t.device, |s| {
        let _ = s.set_root(t.target_id, root_id);
    });
    let old = t.root.with(|r| core::mem::replace(r, visual));
    if !old.is_null() {
        // SAFETY: previous root's reference.
        unsafe { release(old) };
    }
    S_OK
}

// ----- visuals (34 slots: Visual + Visual2 + VisualDebug + Visual3, reversed overload order)

struct VisualState {
    content: *mut c_void,
    children: Vec<*mut c_void>,
}

// SAFETY: pointers accessed only under `Visual::state` lock.
unsafe impl Send for VisualState {}

#[repr(C)]
struct Visual {
    obj: Obj,
    device: *mut c_void,
    visual_id: rules::VisualId,
    is_v1: bool,
    parent: core::sync::atomic::AtomicUsize,
    state: Lock<VisualState>,
}

static VISUAL1_IIDS: [Guid; 1] = [IID_VISUAL];
static VISUAL3_IIDS: [Guid; 4] = [IID_VISUAL, IID_VISUAL2, IID_VISUAL3, IID_VISUAL_DEBUG];

static VISUAL_VTBL: Vt<34> = Vt([
    query_interface as *const c_void,
    add_ref as *const c_void,
    release as *const c_void,
    // IDCompositionVisual (reversed overload order per dcomp.h)
    anim_nonnull as *const c_void,         // 3: SetOffsetX(animation)
    set_offset_x as *const c_void,         // 4: SetOffsetX(float)
    anim_nonnull as *const c_void,         // 5: SetOffsetY(animation)
    set_offset_y as *const c_void,         // 6: SetOffsetY(float)
    set_transform_obj as *const c_void,    // 7: SetTransform(IDCompositionTransform*)
    set_transform_mat as *const c_void,    // 8: SetTransform(D2D_MATRIX_3X2_F&)
    set_transform_parent as *const c_void, // 9: SetTransformParent
    set_effect as *const c_void,           // 10: SetEffect
    set_interp_mode as *const c_void,      // 11: SetBitmapInterpolationMode
    set_border_mode as *const c_void,      // 12: SetBorderMode
    set_clip_obj as *const c_void,         // 13: SetClip(IDCompositionClip*)
    set_clip_rect as *const c_void,        // 14: SetClip(D2D_RECT_F&)
    set_content as *const c_void,          // 15: SetContent
    add_visual as *const c_void,           // 16: AddVisual
    remove_visual as *const c_void,        // 17: RemoveVisual
    remove_all_visuals as *const c_void,   // 18: RemoveAllVisuals
    set_composite_mode as *const c_void,   // 19: SetCompositeMode
    // IDCompositionVisual2
    set_opacity_mode as *const c_void, // 20: SetOpacityMode
    set_backface as *const c_void,     // 21: SetBackFaceVisibility
    // IDCompositionVisualDebug
    accept as *const c_void, // 22: EnableHeatMap
    accept as *const c_void, // 23: DisableHeatMap
    accept as *const c_void, // 24: EnableRedrawRegions
    accept as *const c_void, // 25: DisableRedrawRegions
    // IDCompositionVisual3
    set_depth_mode as *const c_void,       // 26: SetDepthMode
    anim_nonnull as *const c_void,         // 27: SetOffsetZ(animation)
    set_offset_z as *const c_void,         // 28: SetOffsetZ(float)
    anim_nonnull as *const c_void,         // 29: SetOpacity(animation)
    set_opacity as *const c_void,          // 30: SetOpacity(float)
    set_transform_3d_obj as *const c_void, // 31: SetTransform(IDCompositionTransform3D*)
    accept as *const c_void,               // 32: SetTransform(D2D_MATRIX_4X4_F&)
    set_visible as *const c_void,          // 33: SetVisible
]);

unsafe fn is_visual(p: *mut c_void) -> bool {
    // SAFETY: a COM object's first word is its vtable.
    !p.is_null() && unsafe { *(p as *const *const c_void) } == VISUAL_VTBL.ptr()
}

unsafe fn drop_visual(p: *mut c_void) {
    // SAFETY: made by `create_visual`.
    let v = unsafe { Box::from_raw(p as *mut Visual) };
    if !v.device.is_null() {
        with_device_scene(v.device, |s| s.drop_visual(v.visual_id));
    }
    let (content, children) = v.state.with(|s| {
        let c = core::mem::replace(&mut s.content, core::ptr::null_mut());
        (c, core::mem::take(&mut s.children))
    });
    // SAFETY: drop content reference and child hidden references.
    unsafe {
        com_release(content);
        for c in children {
            (*(c as *const Visual)).parent.store(0, Ordering::Release);
            unhold(c);
        }
        if !v.device.is_null() {
            release(v.device);
        }
    }
}

unsafe extern "system" fn accept(_: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn anim_nonnull(_: *mut c_void, anim: *mut c_void) -> HRESULT {
    if anim.is_null() { E_INVALIDARG } else { S_OK }
}

unsafe extern "system" fn set_offset_x(this: *mut c_void, val: f32) -> HRESULT {
    if let Err(hr) = rules::check_finite(val) {
        return hr;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    with_device_scene(v.device, |s| {
        let _ = s.set_offset_x(v.visual_id, val);
    });
    S_OK
}

unsafe extern "system" fn set_offset_y(this: *mut c_void, val: f32) -> HRESULT {
    if let Err(hr) = rules::check_finite(val) {
        return hr;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    with_device_scene(v.device, |s| {
        let _ = s.set_offset_y(v.visual_id, val);
    });
    S_OK
}

unsafe extern "system" fn set_offset_z(this: *mut c_void, val: f32) -> HRESULT {
    if let Err(hr) = rules::check_finite(val) {
        return hr;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    with_device_scene(v.device, |s| {
        let _ = s.set_offset_z(v.visual_id, val);
    });
    S_OK
}

unsafe extern "system" fn set_opacity(this: *mut c_void, val: f32) -> HRESULT {
    if let Err(hr) = rules::check_finite(val) {
        return hr;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    with_device_scene(v.device, |s| {
        let _ = s.set_opacity(v.visual_id, val);
    });
    S_OK
}

unsafe extern "system" fn set_visible(this: *mut c_void, visible: i32) -> HRESULT {
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    with_device_scene(v.device, |s| {
        let _ = s.set_visible(v.visual_id, visible != 0);
    });
    S_OK
}

unsafe extern "system" fn set_interp_mode(this: *mut c_void, mode: i32) -> HRESULT {
    if let Err(hr) = rules::check_interp_mode(mode) {
        return hr;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    if let Some(m) = rules::InterpMode::from_i32(mode) {
        with_device_scene(v.device, |s| {
            let _ = s.set_interp_mode(v.visual_id, m);
        });
    }
    S_OK
}

unsafe extern "system" fn set_border_mode(_: *mut c_void, mode: i32) -> HRESULT {
    rules::check_border_mode(mode).map_or_else(|hr| hr, |()| S_OK)
}

unsafe extern "system" fn set_composite_mode(this: *mut c_void, mode: i32) -> HRESULT {
    if let Err(hr) = rules::check_composite_mode(mode) {
        return hr;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    if let Some(m) = rules::CompositeMode::from_i32(mode) {
        with_device_scene(v.device, |s| {
            let _ = s.set_composite_mode(v.visual_id, m);
        });
    }
    S_OK
}

unsafe extern "system" fn set_opacity_mode(_: *mut c_void, mode: i32) -> HRESULT {
    rules::check_opacity_mode(mode).map_or_else(|hr| hr, |()| S_OK)
}

unsafe extern "system" fn set_backface(_: *mut c_void, mode: i32) -> HRESULT {
    rules::check_backface_visibility(mode).map_or_else(|hr| hr, |()| S_OK)
}

unsafe extern "system" fn set_depth_mode(_: *mut c_void, mode: i32) -> HRESULT {
    rules::check_depth_mode(mode).map_or_else(|hr| hr, |()| S_OK)
}

unsafe extern "system" fn set_transform_obj(this: *mut c_void, tr: *mut c_void) -> HRESULT {
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    if tr.is_null() {
        with_device_scene(v.device, |s| {
            let _ = s.set_transform(v.visual_id, rules::Matrix3x2::IDENTITY);
        });
        return S_OK;
    }
    // SAFETY: probe caller's transform object.
    if !unsafe { objects::is_transform(tr) } || unsafe { objects::child_device(tr) } != v.device {
        return E_INVALIDARG;
    }
    // SAFETY: verified transform object of this DLL.
    let m = unsafe { objects::transform_matrix(tr) };
    with_device_scene(v.device, |s| {
        let _ = s.set_transform(v.visual_id, m);
    });
    S_OK
}

unsafe extern "system" fn set_transform_mat(this: *mut c_void, matrix: *const [f32; 6]) -> HRESULT {
    if !matrix.is_null() {
        // SAFETY: live visual and caller's D2D_MATRIX_3X2_F pointer.
        let (v, m) = unsafe { (&*(this as *const Visual), rules::Matrix3x2::from_array(*matrix)) };
        with_device_scene(v.device, |s| {
            let _ = s.set_transform(v.visual_id, m);
        });
    }
    S_OK
}

unsafe extern "system" fn set_transform_3d_obj(this: *mut c_void, tr: *mut c_void) -> HRESULT {
    if tr.is_null() {
        return S_OK;
    }
    // SAFETY: live visual; probe caller's transform3D object.
    let v = unsafe { &*(this as *const Visual) };
    if !unsafe { objects::is_transform_3d(tr) } || unsafe { objects::child_device(tr) } != v.device {
        return E_INVALIDARG;
    }
    S_OK
}

unsafe extern "system" fn set_transform_parent(this: *mut c_void, parent: *mut c_void) -> HRESULT {
    if parent.is_null() {
        return S_OK;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    if !unsafe { is_visual(parent) } || unsafe { (*(parent as *const Visual)).device } != v.device {
        return E_INVALIDARG;
    }
    S_OK
}

unsafe extern "system" fn set_effect(this: *mut c_void, eff: *mut c_void) -> HRESULT {
    if eff.is_null() {
        return S_OK;
    }
    // SAFETY: live visual; probe caller's effect object.
    let v = unsafe { &*(this as *const Visual) };
    if !unsafe { objects::is_effect(eff) } || unsafe { objects::child_device(eff) } != v.device {
        return E_INVALIDARG;
    }
    S_OK
}

unsafe extern "system" fn set_clip_obj(this: *mut c_void, clip: *mut c_void) -> HRESULT {
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    if clip.is_null() {
        with_device_scene(v.device, |s| {
            let _ = s.set_clip(v.visual_id, None);
        });
        return S_OK;
    }
    // SAFETY: probe caller's clip object.
    if !unsafe { objects::is_clip(clip) } || unsafe { objects::child_device(clip) } != v.device {
        return E_INVALIDARG;
    }
    // SAFETY: verified clip object of this DLL.
    let r = unsafe { objects::clip_rect(clip) };
    with_device_scene(v.device, |s| {
        let _ = s.set_clip(v.visual_id, r);
    });
    S_OK
}

unsafe extern "system" fn set_clip_rect(this: *mut c_void, rect: *const [f32; 4]) -> HRESULT {
    if !rect.is_null() {
        // SAFETY: live visual and caller's D2D_RECT_F pointer.
        let (v, r) = unsafe { (&*(this as *const Visual), rules::RectF::from_array(*rect)) };
        with_device_scene(v.device, |s| {
            let _ = s.set_clip(v.visual_id, Some(r));
        });
    }
    S_OK
}

/// `SetContent(content)`: accepts NULL, a `d3d11.dll` swap chain, or a composition surface.
unsafe extern "system" fn set_content(this: *mut c_void, content: *mut c_void) -> HRESULT {
    let scene_content = if !content.is_null() {
        // SAFETY: probe whether `content` is a composition surface or swap chain.
        let is_surf = unsafe { objects::is_surface(content) };
        if !is_surf && !is_d3d11_swap_chain(content) {
            return E_INVALIDARG;
        }
        // SAFETY: caller's live COM object.
        unsafe { com_add_ref(content) };
        if is_surf {
            // SAFETY: verified surface pointer above.
            unsafe { objects::surface_id(content) }.map_or(rules::DCompContent::None, rules::DCompContent::Surface)
        } else {
            rules::DCompContent::SwapChain(rules::SwapChainId(content as usize as u64))
        }
    } else {
        rules::DCompContent::None
    };
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    with_device_scene(v.device, |s| {
        let _ = s.set_content(v.visual_id, scene_content);
    });
    let old = v.state.with(|s| core::mem::replace(&mut s.content, content));
    // SAFETY: previous content reference.
    unsafe { com_release(old) };
    S_OK
}

/// `AddVisual(child, insertAbove, referenceVisual)`: enforces single-parent rule and
/// `referenceVisual` membership; allows cycles and other-device visuals; does NOT change `child`'s
/// public reference count (`IDCompositionVisual.AddVisual.yaml`).
unsafe extern "system" fn add_visual(
    this: *mut c_void,
    child: *mut c_void,
    insert_above: i32,
    ref_vis: *mut c_void,
) -> HRESULT {
    // SAFETY: `child` is checked non-null before probing its vtable pointer.
    if child.is_null() || !unsafe { is_visual(child) } {
        return E_INVALIDARG;
    }
    // SAFETY: live child visual.
    let c = unsafe { &*(child as *const Visual) };
    if c.parent.load(Ordering::Acquire) != 0 {
        return E_INVALIDARG;
    }
    // SAFETY: live parent visual.
    let v = unsafe { &*(this as *const Visual) };
    let above = insert_above != 0;
    let ok = v.state.with(|s| {
        let insert_at = if !ref_vis.is_null() {
            let Some(pos) = s.children.iter().position(|&x| x == ref_vis) else {
                return false;
            };
            if above { pos + 1 } else { pos }
        } else if above {
            s.children.len()
        } else {
            0
        };
        // SAFETY: live child visual; hidden ref does not show in public AddRef/Release counts.
        unsafe { hold(child) };
        c.parent.store(this as usize, Ordering::Release);
        s.children.insert(insert_at, child);
        true
    });
    if !ok {
        return E_INVALIDARG;
    }
    if c.device == v.device {
        let ref_id = if !ref_vis.is_null() && unsafe { is_visual(ref_vis) } {
            // SAFETY: checked `is_visual(ref_vis)`.
            Some(unsafe { (*(ref_vis as *const Visual)).visual_id })
        } else {
            None
        };
        with_device_scene(v.device, |s| {
            let _ = s.add_visual(v.visual_id, c.visual_id, above, ref_id);
        });
    }
    S_OK
}

unsafe extern "system" fn remove_visual(this: *mut c_void, child: *mut c_void) -> HRESULT {
    if child.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    let removed = v.state.with(|s| {
        if let Some(i) = s.children.iter().position(|&c| c == child) {
            s.children.remove(i);
            true
        } else {
            false
        }
    });
    if !removed {
        return E_INVALIDARG;
    }
    // SAFETY: live child visual removed above.
    unsafe {
        let c = &*(child as *const Visual);
        if c.device == v.device {
            with_device_scene(v.device, |s| {
                let _ = s.remove_visual(v.visual_id, c.visual_id);
            });
        }
        c.parent.store(0, Ordering::Release);
        unhold(child);
    }
    S_OK
}

unsafe extern "system" fn remove_all_visuals(this: *mut c_void) -> HRESULT {
    // SAFETY: live visual.
    let v = unsafe { &*(this as *const Visual) };
    let children = v.state.with(|s| core::mem::take(&mut s.children));
    with_device_scene(v.device, |s| {
        let _ = s.remove_all_visuals(v.visual_id);
    });
    for c in children {
        // SAFETY: live child visual removed above.
        unsafe {
            (*(c as *const Visual)).parent.store(0, Ordering::Release);
            unhold(c);
        }
    }
    S_OK
}

// ----- exports

unsafe fn create(
    version: DeviceVersion,
    rendering: *mut c_void,
    riid: *const c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = core::ptr::null_mut() };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's GUID.
    let iid = unsafe { *(riid as *const Guid) };
    if let Err(hr) = rules::check_create_device_iid(version, classify_device_iid(&iid)) {
        return hr;
    }
    let mut dxgi_dev = core::ptr::null_mut();
    let mut d3d_dev = core::ptr::null_mut();
    if !rendering.is_null() {
        // SAFETY: caller's rendering device probed for IDXGIDevice (DCompositionCreateDevice.yaml).
        let (hr, x) = unsafe { com_qi(rendering, &IID_IDXGIDEVICE) };
        if hr != S_OK || x.is_null() {
            return E_NOINTERFACE;
        }
        dxgi_dev = x;
        // SAFETY: optional ID3D11Device ref used by `BeginDraw`.
        let (hr_d, d) = unsafe { com_qi(rendering, &IID_ID3D11DEVICE) };
        if hr_d == S_OK {
            d3d_dev = d;
        }
    }
    let dev = new_device(version, dxgi_dev, d3d_dev);
    // SAFETY: new device; caller's GUID and output.
    let hr = unsafe { query_interface(dev, &iid, out) };
    // SAFETY: creation reference.
    unsafe { release(dev) };
    hr
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DCompositionCreateDevice(
    dxgi: *mut c_void,
    riid: *const c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: caller's arguments.
    unsafe { create(DeviceVersion::V1, dxgi, riid, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DCompositionCreateDevice2(
    device: *mut c_void,
    riid: *const c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: caller's arguments.
    unsafe { create(DeviceVersion::V2, device, riid, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DCompositionCreateDevice3(
    device: *mut c_void,
    riid: *const c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: caller's arguments.
    unsafe { create(DeviceVersion::V3, device, riid, out) }
}

/// `DCompositionCreateSurfaceHandle(desiredAccess, securityAttributes, surfaceHandle)`
/// (`DCompositionCreateSurfaceHandle.yaml`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DCompositionCreateSurfaceHandle(
    access: u32,
    attrs: *const c_void,
    out: *mut usize,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's output.
    unsafe { *out = 0 };
    if let Err(hr) = rules::check_surface_handle_access(access) {
        return hr;
    }
    // SAFETY: caller's optional SECURITY_ATTRIBUTES; creates a kernel event handle.
    let h = unsafe { CreateEventW(attrs, 1, 0, core::ptr::null()) };
    if h == 0 {
        return E_INVALIDARG;
    }
    SURFACE_HANDLES.with(|v| {
        v.retain(|&old| handle_is_open(old));
        v.push(h);
    });
    // SAFETY: caller's output.
    unsafe { *out = h };
    S_OK
}

poly_win32_rt::fail_exports!(
    "dcomp",
    hresult,
    [
        ord_1038,
        ord_1040,
        CompileEffectDescription,
        CreateEffectDescription,
        DCompositionAttachMouseDragToHwnd,
        DCompositionAttachMouseWheelToHwnd,
        DeserializeEffectDescription,
        DllGetActivationFactory,
        DwmEnableMMCSS,
        DwmFlush,
        DwmpEnableDDASupport,
        SerializeEffectDescription,
    ]
);

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn dcomp_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}
