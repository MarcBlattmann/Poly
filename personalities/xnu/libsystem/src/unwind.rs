//! libunwind: Itanium ABI unwinding entry points (`<unwind.h>`).

use core::ffi::c_void;

/// `_URC_END_OF_STACK` = 5, `_URC_FATAL_PHASE1_ERROR` = 3,
/// `_URC_CONTINUE_UNWIND` = 8.
const URC_FATAL_PHASE1_ERROR: i32 = 3;
const URC_END_OF_STACK: i32 = 5;

#[unsafe(no_mangle)]
extern "C" fn _Unwind_Backtrace(
    trace: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32>,
    arg: *mut c_void,
) -> i32 {
    let Some(cb) = trace else { return URC_END_OF_STACK };
    // Walk x86-64 frame pointers (`rbp`), stopping cleanly on null or misalignment.
    let mut fp: usize;
    // SAFETY: reading the current frame pointer register is always valid on x86-64.
    unsafe {
        core::arch::asm!("mov {}, rbp", out(reg) fp, options(nomem, nostack, preserves_flags));
    }
    let mut depth = 0usize;
    while fp != 0 && fp.is_multiple_of(8) && depth < 64 {
        // SAFETY: caller provides `cb`; frame pointer walk stops at null/limit.
        if unsafe { cb(fp as *mut c_void, arg) } != 0 {
            return URC_END_OF_STACK;
        }
        // SAFETY: x86-64 frame layout `[fp]` holds saved caller `rbp`.
        let next = unsafe { *(fp as *const usize) };
        if next <= fp {
            break;
        }
        fp = next;
        depth += 1;
    }
    URC_END_OF_STACK
}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_DeleteException(_exc: *mut c_void) {}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_GetCFA(ctx: *mut c_void) -> usize {
    ctx as usize
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Unwind_GetIP(ctx: *mut c_void) -> usize {
    if ctx.is_null() {
        return 0;
    }
    // SAFETY: frame pointer layout `[fp + 8]` holds the return address.
    unsafe { *((ctx as usize + 8) as *const usize) }
}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_GetLanguageSpecificData(_ctx: *mut c_void) -> usize {
    0
}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_GetRegionStart(_ctx: *mut c_void) -> usize {
    0
}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_RaiseException(_exc: *mut c_void) -> i32 {
    URC_FATAL_PHASE1_ERROR
}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_Resume(_exc: *mut c_void) -> ! {
    crate::die(b"poly libSystem: _Unwind_Resume called\n")
}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_SetGR(_ctx: *mut c_void, _index: i32, _value: usize) {}

#[unsafe(no_mangle)]
extern "C" fn _Unwind_SetIP(_ctx: *mut c_void, _value: usize) {}
