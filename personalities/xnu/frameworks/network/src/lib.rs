//! Poly's own `Network.framework`: thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`.
//!
//! Exports all 22 symbols Chrome for macOS (x86_64) imports from
//! `/System/Library/Frameworks/Network.framework/Versions/A/Network`, plus
//! `nw_path_monitor_create_with_type`, `nw_path_uses_interface_type`,
//! `nw_path_is_expensive`, `nw_path_is_constrained`, `nw_retain`, and
//! `nw_release`.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{CStr, c_char, c_void};
use core::sync::atomic::{AtomicUsize, Ordering};
use poly_mac_network::{
    NwBrowseDescriptor, NwEndpoint, NwInterfaceType, NwMonitorState, NwParametersState, NwPathState, NwPathStatus,
    browse_result_changes,
};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;

    static _NSConcreteGlobalBlock: u8;
    fn _Block_copy(block: *const c_void) -> *mut c_void;
    fn _Block_release(block: *const c_void);
    fn dispatch_async_f(queue: *mut c_void, ctx: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_retain(obj: *mut c_void);
    fn dispatch_release(obj: *mut c_void);
}

struct Malloc;

// SAFETY: libSystem's malloc/realloc/free satisfy GlobalAlloc for alignments <= 16.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(layout.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { free(ptr.cast()) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"network[poly]: internal error\n";
    // SAFETY: static buffer written to stderr before aborting.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

/// Clang Block ABI literal header (`<Block.h>`).
#[repr(C)]
pub struct BlockLiteral {
    isa: *const u8,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
    descriptor: *const c_void,
}
// SAFETY: global blocks are immutable.
unsafe impl Sync for BlockLiteral {}

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata initialized by linker/dyld.
unsafe impl<T> Sync for Shared<T> {}

const BLOCK_IS_GLOBAL: i32 = 1 << 28;

static EMPTY_BLOCK_DESC: BlockDescriptor = BlockDescriptor { reserved: 0, size: core::mem::size_of::<BlockLiteral>() };

extern "C" fn noop_configure_protocol(_block: *const BlockLiteral, _options: *mut c_void) {}

static DEFAULT_CFG_BLOCK: BlockLiteral = BlockLiteral {
    isa: &raw const _NSConcreteGlobalBlock,
    flags: BLOCK_IS_GLOBAL,
    reserved: 0,
    invoke: noop_configure_protocol as *const c_void,
    descriptor: (&raw const EMPTY_BLOCK_DESC).cast(),
};

static DISABLE_CFG_BLOCK: BlockLiteral = BlockLiteral {
    isa: &raw const _NSConcreteGlobalBlock,
    flags: BLOCK_IS_GLOBAL,
    reserved: 0,
    invoke: noop_configure_protocol as *const c_void,
    descriptor: (&raw const EMPTY_BLOCK_DESC).cast(),
};

/// `NW_PARAMETERS_DEFAULT_CONFIGURATION` (`Network/parameters.h`).
#[unsafe(no_mangle)]
pub static _nw_parameters_configure_protocol_default_configuration: Shared<*const BlockLiteral> =
    Shared(&raw const DEFAULT_CFG_BLOCK);

/// `NW_PARAMETERS_DISABLE_PROTOCOL` (`Network/parameters.h`).
#[unsafe(no_mangle)]
pub static _nw_parameters_configure_protocol_disable: Shared<*const BlockLiteral> =
    Shared(&raw const DISABLE_CFG_BLOCK);

// ---------------------------------------------------------------------------
// Reference-counted `nw_object_t`
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct NwObject {
    refcount: AtomicUsize,
    kind: NwKind,
}

#[allow(dead_code)]
enum NwKind {
    Path(NwPathState),
    Interface(NwInterfaceType),
    Monitor {
        state: NwMonitorState,
        queue: *mut c_void,
        handler: *mut c_void,
    },
    Parameters(NwParametersState),
    BrowseDescriptor(NwBrowseDescriptor),
    Browser {
        queue: *mut c_void,
        results_handler: *mut c_void,
        state_handler: *mut c_void,
        started: bool,
        cancelled: bool,
    },
    BrowseResult {
        endpoint: *mut NwObject,
    },
    Endpoint(NwEndpoint),
    Error(i32),
}

fn alloc_obj(kind: NwKind) -> *mut NwObject {
    Box::into_raw(Box::new(NwObject { refcount: AtomicUsize::new(1), kind }))
}

fn release_block(p: *mut c_void) {
    if !p.is_null() {
        // SAFETY: `p` was obtained from `_Block_copy`.
        unsafe { _Block_release(p) };
    }
}

fn release_queue(q: *mut c_void) {
    if !q.is_null() {
        // SAFETY: `q` was retained via `dispatch_retain`.
        unsafe { dispatch_release(q) };
    }
}

/// `_nw_retain(obj)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_retain(obj: *mut NwObject) -> *mut NwObject {
    if !obj.is_null() {
        // SAFETY: caller holds a live reference to `obj`.
        unsafe { (*obj).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    obj
}

/// `_nw_release(obj)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_release(obj: *mut NwObject) {
    if obj.is_null() {
        return;
    }
    // SAFETY: caller transfers ownership of one reference to `obj`.
    let prev = unsafe { (*obj).refcount.fetch_sub(1, Ordering::Release) };
    if prev != 1 {
        return;
    }
    core::sync::atomic::fence(Ordering::Acquire);
    // SAFETY: last reference dropped; reclaim box and nested owned handles.
    let boxed = unsafe { Box::from_raw(obj) };
    match boxed.kind {
        NwKind::Monitor { queue, handler, .. } => {
            release_block(handler);
            release_queue(queue);
        }
        NwKind::Browser { queue, results_handler, state_handler, .. } => {
            release_block(results_handler);
            release_block(state_handler);
            release_queue(queue);
        }
        NwKind::BrowseResult { endpoint } => {
            nw_release(endpoint);
        }
        NwKind::Path(_)
        | NwKind::Interface(_)
        | NwKind::Parameters(_)
        | NwKind::BrowseDescriptor(_)
        | NwKind::Endpoint(_)
        | NwKind::Error(_) => {}
    }
}

// ---------------------------------------------------------------------------
// Path and Path Monitor
// ---------------------------------------------------------------------------

struct PathUpdateCtx {
    handler: *mut c_void,
    path: *mut NwObject,
}

extern "C" fn invoke_path_update(ctx: *mut c_void) {
    // SAFETY: `ctx` was allocated with `Box::into_raw` in `nw_path_monitor_start`.
    let ctx = unsafe { Box::from_raw(ctx.cast::<PathUpdateCtx>()) };
    if !ctx.handler.is_null() {
        // SAFETY: `ctx.handler` is a copied Clang Block with signature `void (^)(nw_path_t)`.
        let blk = unsafe { &*(ctx.handler.cast::<BlockLiteral>()) };
        let invoke: extern "C" fn(*const BlockLiteral, *mut NwObject) =
            // SAFETY: block ABI guarantees `invoke` matches the handler signature.
            unsafe { core::mem::transmute(blk.invoke) };
        invoke(blk, ctx.path);
    }
    release_block(ctx.handler);
    nw_release(ctx.path);
}

/// `_nw_path_monitor_create()`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_monitor_create() -> *mut NwObject {
    alloc_obj(NwKind::Monitor {
        state: NwMonitorState::new(None),
        queue: core::ptr::null_mut(),
        handler: core::ptr::null_mut(),
    })
}

/// `_nw_path_monitor_create_with_type(required_interface_type)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_monitor_create_with_type(required_interface_type: u32) -> *mut NwObject {
    alloc_obj(NwKind::Monitor {
        state: NwMonitorState::new(Some(NwInterfaceType::from_raw(required_interface_type))),
        queue: core::ptr::null_mut(),
        handler: core::ptr::null_mut(),
    })
}

/// `_nw_path_monitor_set_queue(monitor, queue)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_monitor_set_queue(monitor: *mut NwObject, queue: *mut c_void) {
    if monitor.is_null() {
        return;
    }
    // SAFETY: caller passes a valid `nw_path_monitor_t`.
    if let NwKind::Monitor { queue: slot, .. } = unsafe { &mut (*monitor).kind } {
        if !queue.is_null() {
            // SAFETY: retain caller's dispatch queue.
            unsafe { dispatch_retain(queue) };
        }
        release_queue(*slot);
        *slot = queue;
    }
}

/// `_nw_path_monitor_set_update_handler(monitor, update_handler)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_monitor_set_update_handler(monitor: *mut NwObject, update_handler: *const c_void) {
    if monitor.is_null() {
        return;
    }
    // SAFETY: caller passes a valid `nw_path_monitor_t`.
    if let NwKind::Monitor { handler: slot, .. } = unsafe { &mut (*monitor).kind } {
        let copied = if update_handler.is_null() {
            core::ptr::null_mut()
        } else {
            // SAFETY: `_Block_copy` promotes stack blocks to heap and retains heap/global blocks.
            unsafe { _Block_copy(update_handler) }
        };
        release_block(*slot);
        *slot = copied;
    }
}

/// `_nw_path_monitor_start(monitor)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_monitor_start(monitor: *mut NwObject) {
    if monitor.is_null() {
        return;
    }
    // SAFETY: caller passes a valid `nw_path_monitor_t`.
    let NwKind::Monitor { state, queue, handler } = (unsafe { &mut (*monitor).kind }) else {
        return;
    };
    let Some(path_state) = state.start() else {
        return;
    };
    if queue.is_null() || handler.is_null() {
        return;
    }
    let path_obj = alloc_obj(NwKind::Path(path_state));
    // SAFETY: duplicate the copied block for asynchronous delivery.
    let blk = unsafe { _Block_copy(*handler) };
    let ctx = Box::into_raw(Box::new(PathUpdateCtx { handler: blk, path: path_obj })).cast::<c_void>();
    // SAFETY: `*queue` is a retained dispatch queue; `invoke_path_update` frees `ctx`.
    unsafe { dispatch_async_f(*queue, ctx, invoke_path_update) };
}

/// `_nw_path_monitor_cancel(monitor)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_monitor_cancel(monitor: *mut NwObject) {
    if monitor.is_null() {
        return;
    }
    // SAFETY: caller passes a valid `nw_path_monitor_t`.
    if let NwKind::Monitor { state, handler, .. } = unsafe { &mut (*monitor).kind } {
        state.cancel();
        release_block(*handler);
        *handler = core::ptr::null_mut();
    }
}

/// `_nw_path_get_status(path)`: returns `nw_path_status_satisfied` (1) for
/// online paths and `nw_path_status_invalid` (0) for null.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_get_status(path: *mut NwObject) -> u32 {
    if path.is_null() {
        return NwPathStatus::Invalid as u32;
    }
    // SAFETY: caller passes a live `nw_path_t`.
    match unsafe { &(*path).kind } {
        NwKind::Path(state) => state.status as u32,
        _ => NwPathStatus::Invalid as u32,
    }
}

/// `_nw_path_uses_interface_type(path, interface_type)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_uses_interface_type(path: *mut NwObject, interface_type: u32) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: caller passes a live `nw_path_t`.
    match unsafe { &(*path).kind } {
        NwKind::Path(state) => state.uses_interface_type(NwInterfaceType::from_raw(interface_type)),
        _ => false,
    }
}

/// `_nw_path_is_expensive(path)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_is_expensive(path: *mut NwObject) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: caller passes a live `nw_path_t`.
    match unsafe { &(*path).kind } {
        NwKind::Path(state) => state.expensive,
        _ => false,
    }
}

/// `_nw_path_is_constrained(path)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_is_constrained(path: *mut NwObject) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: caller passes a live `nw_path_t`.
    match unsafe { &(*path).kind } {
        NwKind::Path(state) => state.constrained,
        _ => false,
    }
}

/// `_nw_path_enumerate_interfaces(path, enumerate_block)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_path_enumerate_interfaces(path: *mut NwObject, enumerate_block: *const c_void) {
    if path.is_null() || enumerate_block.is_null() {
        return;
    }
    // SAFETY: caller passes a live `nw_path_t`.
    let NwKind::Path(state) = (unsafe { &(*path).kind }) else {
        return;
    };
    if state.status != NwPathStatus::Satisfied {
        return;
    }
    let iface = alloc_obj(NwKind::Interface(state.primary_interface));
    // SAFETY: caller provides a Clang Block `bool (^)(nw_interface_t)`.
    let blk = unsafe { &*(enumerate_block.cast::<BlockLiteral>()) };
    let invoke: extern "C" fn(*const BlockLiteral, *mut NwObject) -> bool =
        // SAFETY: block ABI guarantees `invoke` matches the enumerator signature.
        unsafe { core::mem::transmute(blk.invoke) };
    let _ = invoke(blk, iface);
    nw_release(iface);
}

/// `_nw_interface_get_type(interface)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_interface_get_type(interface: *mut NwObject) -> u32 {
    if interface.is_null() {
        return NwInterfaceType::Other as u32;
    }
    // SAFETY: caller passes a live `nw_interface_t`.
    match unsafe { &(*interface).kind } {
        NwKind::Interface(t) => *t as u32,
        _ => NwInterfaceType::Other as u32,
    }
}

// ---------------------------------------------------------------------------
// Parameters, Browser, Endpoint, and Error
// ---------------------------------------------------------------------------

/// `_nw_parameters_create_secure_tcp(configure_tls, configure_tcp)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_parameters_create_secure_tcp(
    configure_tls: *const c_void,
    configure_tcp: *const c_void,
) -> *mut NwObject {
    let disable_ptr = (&raw const DISABLE_CFG_BLOCK).cast::<c_void>();
    alloc_obj(NwKind::Parameters(NwParametersState {
        tls_enabled: configure_tls != disable_ptr,
        tcp_enabled: configure_tcp != disable_ptr,
    }))
}

/// `_nw_browse_descriptor_create_bonjour_service(type, domain)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browse_descriptor_create_bonjour_service(
    service_type: *const c_char,
    domain: *const c_char,
) -> *mut NwObject {
    let st = if service_type.is_null() {
        String::new()
    } else {
        // SAFETY: caller passes a valid NUL-terminated C string.
        unsafe { CStr::from_ptr(service_type) }.to_string_lossy().into_owned()
    };
    let dom = if domain.is_null() {
        None
    } else {
        // SAFETY: caller passes a valid NUL-terminated C string.
        Some(unsafe { CStr::from_ptr(domain) }.to_string_lossy().into_owned())
    };
    alloc_obj(NwKind::BrowseDescriptor(NwBrowseDescriptor { service_type: st, domain: dom }))
}

/// `_nw_browser_create(descriptor, parameters)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browser_create(_descriptor: *mut NwObject, _parameters: *mut NwObject) -> *mut NwObject {
    alloc_obj(NwKind::Browser {
        queue: core::ptr::null_mut(),
        results_handler: core::ptr::null_mut(),
        state_handler: core::ptr::null_mut(),
        started: false,
        cancelled: false,
    })
}

/// `_nw_browser_set_queue(browser, queue)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browser_set_queue(browser: *mut NwObject, queue: *mut c_void) {
    if browser.is_null() {
        return;
    }
    // SAFETY: caller passes a live `nw_browser_t`.
    if let NwKind::Browser { queue: slot, .. } = unsafe { &mut (*browser).kind } {
        if !queue.is_null() {
            // SAFETY: retain caller's dispatch queue.
            unsafe { dispatch_retain(queue) };
        }
        release_queue(*slot);
        *slot = queue;
    }
}

/// `_nw_browser_set_browse_results_changed_handler(browser, handler)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browser_set_browse_results_changed_handler(browser: *mut NwObject, handler: *const c_void) {
    if browser.is_null() {
        return;
    }
    // SAFETY: caller passes a live `nw_browser_t`.
    if let NwKind::Browser { results_handler: slot, .. } = unsafe { &mut (*browser).kind } {
        let copied = if handler.is_null() {
            core::ptr::null_mut()
        } else {
            // SAFETY: copies/retains caller's Clang Block.
            unsafe { _Block_copy(handler) }
        };
        release_block(*slot);
        *slot = copied;
    }
}

/// `_nw_browser_set_state_changed_handler(browser, handler)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browser_set_state_changed_handler(browser: *mut NwObject, handler: *const c_void) {
    if browser.is_null() {
        return;
    }
    // SAFETY: caller passes a live `nw_browser_t`.
    if let NwKind::Browser { state_handler: slot, .. } = unsafe { &mut (*browser).kind } {
        let copied = if handler.is_null() {
            core::ptr::null_mut()
        } else {
            // SAFETY: copies/retains caller's Clang Block.
            unsafe { _Block_copy(handler) }
        };
        release_block(*slot);
        *slot = copied;
    }
}

/// `_nw_browser_start(browser)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browser_start(browser: *mut NwObject) {
    if browser.is_null() {
        return;
    }
    // SAFETY: caller passes a live `nw_browser_t`.
    if let NwKind::Browser { started, cancelled, .. } = unsafe { &mut (*browser).kind }
        && !*cancelled
    {
        *started = true;
    }
}

/// `_nw_browser_cancel(browser)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browser_cancel(browser: *mut NwObject) {
    if browser.is_null() {
        return;
    }
    // SAFETY: caller passes a live `nw_browser_t`.
    if let NwKind::Browser { started, cancelled, results_handler, state_handler, .. } = unsafe { &mut (*browser).kind }
    {
        *cancelled = true;
        *started = false;
        release_block(*results_handler);
        release_block(*state_handler);
        *results_handler = core::ptr::null_mut();
        *state_handler = core::ptr::null_mut();
    }
}

/// `_nw_browse_result_copy_endpoint(result)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browse_result_copy_endpoint(result: *mut NwObject) -> *mut NwObject {
    if result.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller passes a live `nw_browse_result_t`.
    match unsafe { &(*result).kind } {
        NwKind::BrowseResult { endpoint } => nw_retain(*endpoint),
        _ => core::ptr::null_mut(),
    }
}

/// `_nw_browse_result_get_changes(old_result, new_result)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_browse_result_get_changes(old_result: *mut NwObject, new_result: *mut NwObject) -> u64 {
    browse_result_changes(!old_result.is_null(), !new_result.is_null(), old_result == new_result)
}

/// `_nw_endpoint_get_bonjour_service_name(endpoint)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_endpoint_get_bonjour_service_name(endpoint: *mut NwObject) -> *const c_char {
    if endpoint.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `nw_endpoint_t`.
    match unsafe { &(*endpoint).kind } {
        NwKind::Endpoint(ep) => ep.service_name.as_ptr(),
        _ => core::ptr::null(),
    }
}

/// `_nw_error_get_error_code(error)`.
#[unsafe(no_mangle)]
pub extern "C" fn nw_error_get_error_code(error: *mut NwObject) -> i32 {
    if error.is_null() {
        return 0;
    }
    // SAFETY: caller passes a live `nw_error_t`.
    match unsafe { &(*error).kind } {
        NwKind::Error(code) => *code,
        _ => 0,
    }
}
