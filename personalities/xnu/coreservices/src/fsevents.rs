//! `FSEvents.framework` C API shims backed by `poly_coreservices::fsevents`.

use alloc::boxed::Box;
use core::ffi::c_void;
use poly_coreservices::fsevents::{self, FSEventStream};

/// `FSEventStreamContext` layout (`<CoreServices/FSEvents.h>`).
#[repr(C)]
pub struct FSEventStreamContext {
    pub version: isize,
    pub info: *mut c_void,
    pub retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    pub release: Option<extern "C" fn(*const c_void)>,
    pub copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
}

/// # Safety
/// `context` may be null or point to a valid [`FSEventStreamContext`].
/// `paths_to_watch` must be a valid `CFArrayRef` of `CFStringRef`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamCreate(
    _allocator: crate::cf::Ref,
    callback: *const c_void,
    context: *const FSEventStreamContext,
    paths_to_watch: crate::cf::Ref,
    since_when: u64,
    latency: f64,
    flags: u32,
) -> *mut c_void {
    let paths = crate::cf::read_string_array(paths_to_watch);
    // SAFETY: If non-null, `context` points to a valid `FSEventStreamContext`.
    let info = if context.is_null() { 0 } else { unsafe { (*context).info as usize } };
    let stream = FSEventStream::new(paths, since_when, latency, flags, callback as usize, info);
    Box::into_raw(Box::new(stream)) as *mut c_void
}

/// # Safety
/// `stream_ref` must be null or a valid pointer returned by `FSEventStreamCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamSetDispatchQueue(stream_ref: *mut c_void, q: *const c_void) {
    if stream_ref.is_null() {
        return;
    }
    // SAFETY: `stream_ref` is a valid `FSEventStream` pointer per the contract.
    unsafe { (*(stream_ref as *mut FSEventStream)).set_dispatch_queue(!q.is_null()) };
}

/// # Safety
/// `stream_ref` must be null or a valid pointer returned by `FSEventStreamCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamStart(stream_ref: *mut c_void) -> u8 {
    if stream_ref.is_null() {
        return 0;
    }
    // SAFETY: `stream_ref` is a valid `FSEventStream` pointer per the contract.
    u8::from(unsafe { (*(stream_ref as *mut FSEventStream)).start() })
}

/// # Safety
/// `stream_ref` must be null or a valid pointer returned by `FSEventStreamCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamStop(stream_ref: *mut c_void) {
    if stream_ref.is_null() {
        return;
    }
    // SAFETY: `stream_ref` is a valid `FSEventStream` pointer per the contract.
    unsafe { (*(stream_ref as *mut FSEventStream)).stop() };
}

/// # Safety
/// `stream_ref` must be null or a valid pointer returned by `FSEventStreamCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamInvalidate(stream_ref: *mut c_void) {
    if stream_ref.is_null() {
        return;
    }
    // SAFETY: `stream_ref` is a valid `FSEventStream` pointer per the contract.
    unsafe { (*(stream_ref as *mut FSEventStream)).invalidate() };
}

/// # Safety
/// `stream_ref` must be null or a valid pointer returned by `FSEventStreamCreate`
/// and must not be used after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamRelease(stream_ref: *mut c_void) {
    if stream_ref.is_null() {
        return;
    }
    // SAFETY: Caller transfers ownership of `stream_ref` for deallocation.
    unsafe { drop(Box::from_raw(stream_ref as *mut FSEventStream)) };
}

/// # Safety
/// `stream_ref` must be null or a valid pointer returned by `FSEventStreamCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn FSEventStreamGetLatestEventId(stream_ref: *const c_void) -> u64 {
    if stream_ref.is_null() {
        return 0;
    }
    // SAFETY: `stream_ref` is a valid `FSEventStream` pointer per the contract.
    unsafe { (*(stream_ref as *const FSEventStream)).latest_event_id() }
}

/// Returns the current global monotonic `FSEvents` event ID.
#[unsafe(no_mangle)]
pub extern "C" fn FSEventsGetCurrentEventId() -> u64 {
    fsevents::current_event_id()
}
