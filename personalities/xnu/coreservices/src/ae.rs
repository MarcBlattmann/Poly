//! AppleEvent (`AE.framework`) C API shims.

use alloc::boxed::Box;
use core::ffi::c_void;
use poly_coreservices::ae::{self, AeDesc, AeHandlerRegistry};

/// `AEDesc` ABI on 64-bit macOS (16 bytes with alignment padding).
#[repr(C)]
pub struct AEDesc {
    pub descriptor_type: u32,
    pub data_handle: *mut c_void,
}

type AeEventHandlerFn = extern "C" fn(*const AEDesc, *mut AEDesc, isize) -> i16;

static HANDLERS: crate::Global<AeHandlerRegistry> = crate::Global::new(AeHandlerRegistry::new());

fn handlers() -> &'static mut AeHandlerRegistry {
    // SAFETY: Single-threaded execution in v0.
    unsafe { HANDLERS.get() }
}

fn box_desc(desc: AeDesc) -> *mut c_void {
    Box::into_raw(Box::new(desc)) as *mut c_void
}

/// # Safety
/// `result` must be a valid writable pointer to an [`AEDesc`], and `data_ptr`
/// must be valid for `data_size` bytes when non-null and `data_size > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AECreateDesc(
    type_code: u32,
    data_ptr: *const c_void,
    data_size: isize,
    result: *mut AEDesc,
) -> i16 {
    if result.is_null() || data_size < 0 {
        return ae::PARAM_ERR;
    }
    let bytes = if data_ptr.is_null() || data_size == 0 {
        &[]
    } else {
        // SAFETY: Caller guarantees `data_ptr` is readable for `data_size` bytes.
        unsafe { core::slice::from_raw_parts(data_ptr as *const u8, data_size as usize) }
    };
    let desc = AeDesc::create(type_code, bytes);
    // SAFETY: `result` is non-null and writable per the contract.
    unsafe {
        (*result).descriptor_type = type_code;
        (*result).data_handle = box_desc(desc);
    }
    ae::NO_ERR
}

/// # Safety
/// `the_ae_desc` must be a valid writable pointer to an [`AEDesc`] initialized
/// by `AECreateDesc` / `AECreateAppleEvent` or zeroed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AEDisposeDesc(the_ae_desc: *mut AEDesc) -> i16 {
    if the_ae_desc.is_null() {
        return ae::NO_ERR;
    }
    // SAFETY: `the_ae_desc` is non-null and uniquely owned for disposal.
    unsafe {
        let handle = (*the_ae_desc).data_handle;
        if !handle.is_null() {
            drop(Box::from_raw(handle as *mut AeDesc));
        }
        (*the_ae_desc).descriptor_type = ae::TYPE_NULL;
        (*the_ae_desc).data_handle = core::ptr::null_mut();
    }
    ae::NO_ERR
}

/// # Safety
/// `result` must be a valid writable pointer to an [`AEDesc`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AECreateAppleEvent(
    the_ae_event_class: u32,
    the_ae_event_id: u32,
    _target: *const AEDesc,
    _return_id: i16,
    _transaction_id: i32,
    result: *mut AEDesc,
) -> i16 {
    if result.is_null() {
        return ae::PARAM_ERR;
    }
    let evt = AeDesc::create_apple_event(the_ae_event_class, the_ae_event_id);
    // SAFETY: `result` is non-null and writable per the contract.
    unsafe {
        (*result).descriptor_type = ae::TYPE_APPLE_EVENT;
        (*result).data_handle = box_desc(evt);
    }
    ae::NO_ERR
}

/// # Safety
/// `the_ae_record` and `the_ae_desc` must be valid pointers to initialized [`AEDesc`] values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AEPutParamDesc(
    the_ae_record: *mut AEDesc,
    the_ae_keyword: u32,
    the_ae_desc: *const AEDesc,
) -> i16 {
    if the_ae_record.is_null() || the_ae_desc.is_null() {
        return ae::PARAM_ERR;
    }
    // SAFETY: Both pointers are non-null and point to initialized descriptors.
    unsafe {
        let rec_handle = (*the_ae_record).data_handle;
        let param_handle = (*the_ae_desc).data_handle;
        if rec_handle.is_null() {
            return ae::PARAM_ERR;
        }
        let param = if param_handle.is_null() {
            AeDesc::create((*the_ae_desc).descriptor_type, &[])
        } else {
            (*(param_handle as *const AeDesc)).clone()
        };
        let rec = &mut *(rec_handle as *mut AeDesc);
        rec.put_param(the_ae_keyword, param)
    }
}

/// # Safety
/// `the_apple_event` must be a valid [`AEDesc`] pointer, and `result` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AEGetParamDesc(
    the_apple_event: *const AEDesc,
    the_ae_keyword: u32,
    _desired_type: u32,
    result: *mut AEDesc,
) -> i16 {
    if the_apple_event.is_null() || result.is_null() {
        return ae::PARAM_ERR;
    }
    // SAFETY: Both pointers are non-null per the contract.
    unsafe {
        let handle = (*the_apple_event).data_handle;
        if handle.is_null() {
            return ae::ERR_AE_DESC_NOT_FOUND;
        }
        let rec = &*(handle as *const AeDesc);
        match rec.get_param(the_ae_keyword) {
            Some(param) => {
                let cloned = param.clone();
                (*result).descriptor_type = cloned.descriptor_type;
                (*result).data_handle = box_desc(cloned);
                ae::NO_ERR
            }
            None => ae::ERR_AE_DESC_NOT_FOUND,
        }
    }
}

/// Installs an AppleEvent handler in the process-wide handler registry.
#[unsafe(no_mangle)]
pub extern "C" fn AEInstallEventHandler(
    the_ae_event_class: u32,
    the_ae_event_id: u32,
    handler: *const c_void,
    handler_refcon: isize,
    is_sys_handler: u8,
) -> i16 {
    handlers().install(
        the_ae_event_class,
        the_ae_event_id,
        handler as usize,
        handler_refcon as usize,
        is_sys_handler != 0,
    )
}

/// Removes an AppleEvent handler from the process-wide handler registry.
#[unsafe(no_mangle)]
pub extern "C" fn AERemoveEventHandler(
    the_ae_event_class: u32,
    the_ae_event_id: u32,
    handler: *const c_void,
    is_sys_handler: u8,
) -> i16 {
    handlers().remove(the_ae_event_class, the_ae_event_id, handler as usize, is_sys_handler != 0)
}

/// # Safety
/// `apple_event` must be a valid [`AEDesc`] pointer; `reply` may be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AESendMessage(
    apple_event: *const AEDesc,
    reply: *mut AEDesc,
    _send_mode: i32,
    _time_out_in_ticks: isize,
) -> i32 {
    if apple_event.is_null() {
        return i32::from(ae::PARAM_ERR);
    }
    // SAFETY: `apple_event` is non-null per the contract.
    let handle = unsafe { (*apple_event).data_handle };
    if handle.is_null() {
        return i32::from(ae::ERR_AE_EVENT_NOT_HANDLED);
    }
    // SAFETY: `handle` points to a valid `AeDesc` owned by `apple_event`.
    let event = unsafe { &*(handle as *const AeDesc) };
    let status = handlers().send_message(event, |entry| {
        // SAFETY: `entry.handler` was registered via `AEInstallEventHandler` as a valid `AeEventHandlerFn`.
        let cb: AeEventHandlerFn = unsafe { core::mem::transmute(entry.handler) };
        cb(apple_event, reply, entry.refcon as isize)
    });
    i32::from(status)
}
