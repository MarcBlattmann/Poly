//! Thin shim for `/usr/lib/libcups.2.dylib` (51 Chrome x86_64 imports).
//!
//! No CUPS daemon runs in Poly v0: destination enumeration returns 0 printers
//! cleanly, HTTP connections return null, and IPP request/attribute builders
//! operate safely in memory via `poly_mac_extra::cups`.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ffi::c_void;
use poly_mac_extra::cups::{
    CUPS_DEFAULT_SERVER, CUPS_DEFAULT_USER, CUPS_DEFAULT_USER_AGENT, CupsDest, CupsOption,
    CupsState, DEFAULT_IPP_PORT, IPP_TAG_ZERO, IppAttribute, IppMessage, PwgMedia, find_pwg_media,
};

use crate::Global;

static CUPS: Global<CupsState> = Global::new(CupsState::new());

/// Reads a NUL-terminated C string into a byte slice (empty if null).
fn cstr<'a>(p: *const u8) -> &'a [u8] {
    if p.is_null() {
        return &[];
    }
    let mut len = 0usize;
    // SAFETY: caller provides a NUL-terminated C string.
    while unsafe { *p.add(len) } != 0 {
        len += 1;
        if len >= 4096 {
            break;
        }
    }
    // SAFETY: verified readable up to `len` bytes.
    unsafe { core::slice::from_raw_parts(p, len) }
}

fn msg_mut<'a>(ipp: *mut c_void) -> Option<&'a mut IppMessage> {
    if ipp.is_null() {
        None
    } else {
        // SAFETY: `ipp` was allocated by `ippNew` / `ippNewRequest`.
        Some(unsafe { &mut *ipp.cast::<IppMessage>() })
    }
}

fn msg_ref<'a>(ipp: *const c_void) -> Option<&'a IppMessage> {
    if ipp.is_null() {
        None
    } else {
        // SAFETY: `ipp` was allocated by `ippNew` / `ippNewRequest`.
        Some(unsafe { &*ipp.cast::<IppMessage>() })
    }
}

fn attr_ref<'a>(attr: *const c_void) -> Option<&'a IppAttribute> {
    if attr.is_null() {
        None
    } else {
        // SAFETY: `attr` points into a live `IppMessage::attributes` vector.
        Some(unsafe { &*attr.cast::<IppAttribute>() })
    }
}

fn attr_ptr(msg: &IppMessage, idx: usize) -> *mut c_void {
    match msg.attributes.get(idx) {
        Some(a) => (a as *const IppAttribute).cast_mut().cast(),
        None => core::ptr::null_mut(),
    }
}

// Note: `ippAdd*` return a borrowed pointer into `msg.attributes`. To keep
// pointers stable across subsequent pushes on the same `IppMessage`, we box
// each `IppAttribute`? Wait: simpler & zero-UB: store `Box<IppAttribute>` or
// return pointer into `msg.attributes` only if safe — actually Chrome calls
// `ippAdd*` sequentially before reading attributes, so returning the pointer
// immediately can dangle if the Vec reallocs. Instead, wrap attributes in a
// tiny heap-allocated `Vec<Box<IppAttribute>>`? Even cleaner: don't hold
// cross-mutation borrows — store `Box<IppAttribute>`? Let's keep it simple in
// the shim by storing a sidecar `Box<IppAttribute>` pointer list per message!
// Actually a `MsgBox { msg: IppMessage, stable_ptrs: ... }` guarantees every
// `ipp_attribute_t *` returned by `ippAdd*`/`ippFind*`/`ippFirst*`/`ippNext*`
// stays valid until `ippDelete`!

struct MsgHandle {
    msg: IppMessage,
    /// Stable heap allocations mirroring `msg.attributes` indices.
    attrs: Vec<Box<IppAttribute>>,
}

impl MsgHandle {
    fn from_msg(msg: IppMessage) -> *mut c_void {
        let attrs = msg.attributes.iter().cloned().map(Box::new).collect();
        Box::into_raw(Box::new(Self { msg, attrs })).cast()
    }

    fn sync_tail(&mut self, idx: usize) -> *mut c_void {
        if let Some(a) = self.msg.attributes.get(idx) {
            if idx == self.attrs.len() {
                self.attrs.push(Box::new(a.clone()));
            } else if idx < self.attrs.len() {
                *self.attrs[idx] = a.clone();
            }
            return (&*self.attrs[idx] as *const IppAttribute).cast_mut().cast();
        }
        core::ptr::null_mut()
    }

    fn attr_at(&self, idx: usize) -> *mut c_void {
        match self.attrs.get(idx) {
            Some(a) => (&**a as *const IppAttribute).cast_mut().cast(),
            None => core::ptr::null_mut(),
        }
    }
}

fn handle_mut<'a>(ipp: *mut c_void) -> Option<&'a mut MsgHandle> {
    if ipp.is_null() {
        None
    } else {
        // SAFETY: `ipp` was allocated by `MsgHandle::from_msg`.
        Some(unsafe { &mut *ipp.cast::<MsgHandle>() })
    }
}

fn handle_ref<'a>(ipp: *const c_void) -> Option<&'a MsgHandle> {
    if ipp.is_null() {
        None
    } else {
        // SAFETY: `ipp` was allocated by `MsgHandle::from_msg`.
        Some(unsafe { &*ipp.cast::<MsgHandle>() })
    }
}

// Keep unused helper reference silence clean.
#[allow(dead_code)]
fn _unused_helpers() {
    let _ = (msg_mut, msg_ref, attr_ptr);
}

// ----- CUPS destination / HTTP / option functions -----

#[unsafe(no_mangle)]
pub extern "C" fn cupsCancelJob2(
    _http: *mut c_void,
    _name: *const u8,
    _job_id: i32,
    _purge: i32,
) -> i32 {
    CUPS.get().set_unavailable();
    poly_mac_extra::cups::IPP_STATUS_ERROR_SERVICE_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsCheckDestSupported(
    _http: *mut c_void,
    _dest: *const CupsDest,
    _dinfo: *const c_void,
    _option: *const u8,
    _value: *const u8,
) -> i32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsCopyDest(
    _dest: *const CupsDest,
    _num_dests: i32,
    _dests: *mut *mut CupsDest,
) -> i32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsCopyDestInfo(
    _http: *mut c_void,
    _dest: *const CupsDest,
) -> *mut c_void {
    CUPS.get().set_unavailable();
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsDoRequest(
    _http: *mut c_void,
    request: *mut c_void,
    _resource: *const u8,
) -> *mut c_void {
    if !request.is_null() {
        ippDelete(request);
    }
    CUPS.get().set_unavailable();
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsEnumDests(
    _flags: u32,
    _msec: i32,
    _cancel: *mut i32,
    _ptype: u32,
    _mask: u32,
    _cb: *const c_void,
    _user_data: *mut c_void,
) -> i32 {
    // Cleanly report 0 printers and success.
    CUPS.get().set_ok();
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsFindDestDefault(
    _http: *mut c_void,
    _dest: *const CupsDest,
    _dinfo: *const c_void,
    _option: *const u8,
) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsFindDestSupported(
    _http: *mut c_void,
    _dest: *const CupsDest,
    _dinfo: *const c_void,
    _option: *const u8,
) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsFreeDestInfo(_dinfo: *mut c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn cupsFreeDests(_num_dests: i32, _dests: *mut CupsDest) {}

#[unsafe(no_mangle)]
pub extern "C" fn cupsGetNamedDest(
    _http: *mut c_void,
    _name: *const u8,
    _instance: *const u8,
) -> *mut CupsDest {
    CUPS.get().set_ok();
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsGetOption(
    name: *const u8,
    num_options: i32,
    options: *const CupsOption,
) -> *const u8 {
    if name.is_null() || options.is_null() || num_options <= 0 {
        return core::ptr::null();
    }
    let want = cstr(name);
    for i in 0..num_options as usize {
        // SAFETY: caller states `options` has `num_options` elements.
        let opt = unsafe { *options.add(i) };
        if !opt.name.is_null() && cstr(opt.name) == want {
            return opt.value;
        }
    }
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsGetResponse(_http: *mut c_void, _resource: *const u8) -> *mut c_void {
    CUPS.get().set_unavailable();
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsLastError() -> i32 {
    CUPS.get().last_error
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsLastErrorString() -> *const u8 {
    CUPS.get().last_error_cstr().as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsLocalizeDestValue(
    _http: *mut c_void,
    _dest: *const CupsDest,
    _dinfo: *const c_void,
    _option: *const u8,
    value: *const u8,
) -> *const u8 {
    value
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsSendRequest(
    _http: *mut c_void,
    _request: *mut c_void,
    _resource: *const u8,
    _length: usize,
) -> i32 {
    CUPS.get().set_unavailable();
    poly_mac_extra::cups::IPP_STATUS_ERROR_SERVICE_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsServer() -> *const u8 {
    CUPS_DEFAULT_SERVER.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsUser() -> *const u8 {
    CUPS_DEFAULT_USER.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsUserAgent() -> *const u8 {
    CUPS_DEFAULT_USER_AGENT.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn cupsWriteRequestData(
    _http: *mut c_void,
    _buffer: *const u8,
    _length: usize,
) -> i32 {
    CUPS.get().set_unavailable();
    poly_mac_extra::cups::IPP_STATUS_ERROR_SERVICE_UNAVAILABLE
}

#[unsafe(no_mangle)]
pub extern "C" fn httpClose(_http: *mut c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn httpConnect2(
    _host: *const u8,
    _port: i32,
    _addrlist: *const c_void,
    _family: i32,
    _encryption: i32,
    _blocking: i32,
    _msec: i32,
    _cancel: *mut i32,
) -> *mut c_void {
    // No CUPS daemon listening in v0.
    CUPS.get().set_unavailable();
    core::ptr::null_mut()
}

// ----- IPP message and attribute functions -----

#[unsafe(no_mangle)]
pub extern "C" fn ippNew() -> *mut c_void {
    MsgHandle::from_msg(IppMessage::new())
}

#[unsafe(no_mangle)]
pub extern "C" fn ippNewRequest(op: i32) -> *mut c_void {
    MsgHandle::from_msg(IppMessage::new_request(op))
}

#[unsafe(no_mangle)]
pub extern "C" fn ippDelete(ipp: *mut c_void) {
    if !ipp.is_null() {
        // SAFETY: `ipp` was created by `MsgHandle::from_msg`.
        unsafe { drop(Box::from_raw(ipp.cast::<MsgHandle>())) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ippSetVersion(ipp: *mut c_void, major: i32, minor: i32) -> i32 {
    let Some(h) = handle_mut(ipp) else {
        return 0;
    };
    i32::from(h.msg.set_version(major, minor))
}

#[unsafe(no_mangle)]
pub extern "C" fn ippPort() -> i32 {
    DEFAULT_IPP_PORT
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetStatusCode(ipp: *const c_void) -> i32 {
    handle_ref(ipp).map_or(0, |h| h.msg.status_code())
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddBoolean(
    ipp: *mut c_void,
    group: i32,
    name: *const u8,
    value: u8,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let idx = h.msg.add_boolean(group, cstr(name), value != 0);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddCollection(
    ipp: *mut c_void,
    group: i32,
    name: *const u8,
    value: *const c_void,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let idx = h.msg.add_collection(group, cstr(name), value as usize);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddCollections(
    ipp: *mut c_void,
    group: i32,
    name: *const u8,
    num_values: i32,
    values: *const *const c_void,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let mut vals = Vec::new();
    if !values.is_null() && num_values > 0 {
        for i in 0..num_values as usize {
            // SAFETY: caller provides `num_values` pointers.
            vals.push(unsafe { *values.add(i) } as usize);
        }
    }
    let idx = h.msg.add_collections(group, cstr(name), &vals);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddInteger(
    ipp: *mut c_void,
    group: i32,
    value_tag: i32,
    name: *const u8,
    value: i32,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let idx = h.msg.add_integer(group, value_tag, cstr(name), value);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddRange(
    ipp: *mut c_void,
    group: i32,
    name: *const u8,
    lower: i32,
    upper: i32,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let idx = h.msg.add_range(group, cstr(name), lower, upper);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddString(
    ipp: *mut c_void,
    group: i32,
    value_tag: i32,
    name: *const u8,
    _language: *const u8,
    value: *const u8,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let idx = h.msg.add_string(group, value_tag, cstr(name), cstr(value));
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippAddStrings(
    ipp: *mut c_void,
    group: i32,
    value_tag: i32,
    name: *const u8,
    num_values: i32,
    _language: *const u8,
    values: *const *const u8,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    let mut vals = Vec::new();
    if !values.is_null() && num_values > 0 {
        for i in 0..num_values as usize {
            // SAFETY: caller provides `num_values` C string pointers.
            vals.push(cstr(unsafe { *values.add(i) }));
        }
    }
    let idx = h.msg.add_strings(group, value_tag, cstr(name), &vals);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippCopyAttribute(
    dst: *mut c_void,
    src_attr: *const c_void,
    _quickcopy: i32,
) -> *mut c_void {
    let (Some(h), Some(a)) = (handle_mut(dst), attr_ref(src_attr)) else {
        return core::ptr::null_mut();
    };
    let idx = h.msg.copy_attribute(a);
    h.sync_tail(idx)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippDeleteAttribute(ipp: *mut c_void, attr: *mut c_void) {
    let Some(h) = handle_mut(ipp) else {
        return;
    };
    if attr.is_null() {
        return;
    }
    if let Some(pos) =
        h.attrs.iter().position(|b| (&**b as *const IppAttribute).cast_mut().cast() == attr)
    {
        h.msg.delete_attribute(pos);
        h.attrs.remove(pos);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ippFindAttribute(
    ipp: *mut c_void,
    name: *const u8,
    value_tag: i32,
) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    h.msg.find_attribute(cstr(name), value_tag).map_or(core::ptr::null_mut(), |i| h.attr_at(i))
}

#[unsafe(no_mangle)]
pub extern "C" fn ippFirstAttribute(ipp: *mut c_void) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    h.msg.first_attribute().map_or(core::ptr::null_mut(), |i| h.attr_at(i))
}

#[unsafe(no_mangle)]
pub extern "C" fn ippNextAttribute(ipp: *mut c_void) -> *mut c_void {
    let Some(h) = handle_mut(ipp) else {
        return core::ptr::null_mut();
    };
    h.msg.next_attribute().map_or(core::ptr::null_mut(), |i| h.attr_at(i))
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetCollection(attr: *const c_void, element: i32) -> *mut c_void {
    if element < 0 {
        return core::ptr::null_mut();
    }
    attr_ref(attr).map_or(core::ptr::null_mut(), |a| a.get_collection(element as usize) as *mut c_void)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetCount(attr: *const c_void) -> i32 {
    attr_ref(attr).map_or(0, IppAttribute::count)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetGroupTag(attr: *const c_void) -> i32 {
    attr_ref(attr).map_or(IPP_TAG_ZERO, |a| a.group_tag)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetInteger(attr: *const c_void, element: i32) -> i32 {
    if element < 0 {
        return 0;
    }
    attr_ref(attr).map_or(0, |a| a.get_integer(element as usize))
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetName(attr: *const c_void) -> *const u8 {
    attr_ref(attr).map_or(core::ptr::null(), |a| a.name.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetRange(attr: *const c_void, element: i32, upper: *mut i32) -> i32 {
    if element < 0 {
        return 0;
    }
    let Some(r) = attr_ref(attr).and_then(|a| a.get_range(element as usize)) else {
        return 0;
    };
    if !upper.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *upper = r.upper };
    }
    r.lower
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetResolution(
    attr: *const c_void,
    element: i32,
    yres: *mut i32,
    units: *mut i32,
) -> i32 {
    if element < 0 {
        return 0;
    }
    let Some(r) = attr_ref(attr).and_then(|a| a.get_resolution(element as usize)) else {
        return 0;
    };
    if !yres.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *yres = r.yres };
    }
    if !units.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *units = r.units };
    }
    r.xres
}

#[unsafe(no_mangle)]
pub extern "C" fn ippGetString(
    attr: *const c_void,
    element: i32,
    language: *mut *const u8,
) -> *const u8 {
    if !language.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *language = core::ptr::null() };
    }
    if element < 0 {
        return core::ptr::null();
    }
    attr_ref(attr)
        .and_then(|a| a.get_string(element as usize))
        .map_or(core::ptr::null(), <[u8]>::as_ptr)
}

#[unsafe(no_mangle)]
pub extern "C" fn ippValidateAttributes(ipp: *mut c_void) -> i32 {
    handle_ref(ipp).map_or(0, |h| i32::from(h.msg.validate_attributes()))
}

static PWG_BUF: Global<PwgMedia> = Global::new(PwgMedia {
    pwg: core::ptr::null(),
    legacy: core::ptr::null(),
    ppd: core::ptr::null(),
    width: 0,
    length: 0,
});

#[unsafe(no_mangle)]
pub extern "C" fn pwgMediaForSize(width: i32, length: i32) -> *mut PwgMedia {
    let Some(m) = find_pwg_media(width, length) else {
        return core::ptr::null_mut();
    };
    let slot = PWG_BUF.get();
    *slot = PwgMedia {
        pwg: m.pwg.as_ptr(),
        legacy: m.legacy.as_ptr(),
        ppd: m.ppd.as_ptr(),
        width: m.width,
        length: m.length,
    };
    slot as *mut PwgMedia
}
