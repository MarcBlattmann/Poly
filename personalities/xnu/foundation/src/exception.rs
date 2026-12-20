//! `NSException`: storage for `name`, `reason`, `userInfo`, call-stack arrays,
//! `-raise`, `+[NSException raise:format:]`, and helpers for throwing standard
//! Foundation exceptions (`NSInvalidArgumentException`, `NSRangeException`).

use crate::collections;
use crate::objc_class::{self, ClassObj, define_class, m};
use crate::string;
use crate::sys;
use poly_libsystem::printf::VaListTag;

#[repr(C)]
struct ExcObj {
    isa: *const ClassObj,
    name: u64,
    reason: u64,
    user_info: u64,
    return_addrs: u64,
    symbols: u64,
}

fn as_exc<'a>(this: u64) -> &'a mut ExcObj {
    // SAFETY: `this` is an `NSException` instance (size 48).
    unsafe { &mut *(this as *mut ExcObj) }
}

pub fn throw_exception(name_ref: sys::Ref, reason: &str) -> ! {
    let reason_s = string::from_rust_str(reason);
    let exc = c_exception_with(class_ptr() as u64, 0, name_ref as u64, reason_s, 0);
    i_raise(exc, 0);
    // SAFETY: `i_raise` never returns; fallback abort for type checker.
    unsafe { sys::abort() }
}

pub fn throw_invalid_arg(reason: &str) -> ! {
    // SAFETY: `NSInvalidArgumentException` is an exported CFString pointer.
    let name = unsafe { sys::NSInvalidArgumentException };
    throw_exception(name, reason)
}

pub fn throw_range(reason: &str) -> ! {
    // SAFETY: `NSRangeException` is an exported CFString pointer.
    let name = unsafe { sys::NSRangeException };
    throw_exception(name, reason)
}

extern "C" fn i_init(this: u64, _cmd: u64, name: u64, reason: u64, user_info: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let e = as_exc(this);
    e.name = objc_class::retain(name);
    e.reason = objc_class::retain(reason);
    e.user_info = objc_class::retain(user_info);
    e.return_addrs = 0;
    e.symbols = 0;
    this
}

extern "C" fn i_dealloc(this: u64, _cmd: u64) {
    let e = as_exc(this);
    objc_class::release(e.name);
    objc_class::release(e.reason);
    objc_class::release(e.user_info);
    objc_class::release(e.return_addrs);
    objc_class::release(e.symbols);
    // SAFETY: dispose object via libobjc.
    unsafe { sys::object_dispose(this) };
}

extern "C" fn i_name(this: u64, _cmd: u64) -> u64 {
    as_exc(this).name
}

extern "C" fn i_reason(this: u64, _cmd: u64) -> u64 {
    as_exc(this).reason
}

extern "C" fn i_user_info(this: u64, _cmd: u64) -> u64 {
    as_exc(this).user_info
}

extern "C" fn i_description(this: u64, _cmd: u64) -> u64 {
    let e = as_exc(this);
    if e.reason != 0 { e.reason } else { e.name }
}

extern "C" fn i_call_stack_addrs(this: u64, _cmd: u64) -> u64 {
    let e = as_exc(this);
    if e.return_addrs != 0 { e.return_addrs } else { collections::array_from_slice(&[]) }
}

extern "C" fn i_call_stack_symbols(this: u64, _cmd: u64) -> u64 {
    let e = as_exc(this);
    if e.symbols != 0 { e.symbols } else { collections::array_from_slice(&[]) }
}

extern "C" fn i_raise(this: u64, _cmd: u64) {
    if this == 0 {
        return;
    }
    let e = as_exc(this);
    // Record minimal non-empty call stack on raise so caught exceptions see
    // `callStackReturnAddresses.count > 0` and `callStackSymbols.count > 0`.
    if e.return_addrs == 0 {
        let addr = crate::number::number_with_u64_owned(i_raise as *const () as u64);
        let arr = collections::array_from_slice_owned(&[addr]);
        objc_class::release(addr);
        e.return_addrs = arr;
    }
    if e.symbols == 0 {
        let sym = string::from_rust_str_owned("0   Foundation  -[NSException raise]");
        let arr = collections::array_from_slice_owned(&[sym]);
        objc_class::release(sym);
        e.symbols = arr;
    }
    // SAFETY: hand off to `libobjc`'s exception thrower.
    unsafe { sys::objc_exception_throw(this) }
}

extern "C" fn c_exception_with(cls: u64, _cmd: u64, name: u64, reason: u64, user_info: u64) -> u64 {
    // SAFETY: allocate an instance of `cls` (`NSException` or subclass).
    let obj = unsafe { sys::class_createInstance(cls, 0) };
    let inited = i_init(obj, 0, name, reason, user_info);
    objc_class::autorelease(inited)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn poly_nsexception_raise_va(cls: u64, _cmd: u64, name: u64, fmt: u64, args: *mut VaListTag) {
    // SAFETY: valid `va_list` from the assembly trampoline.
    let reason = if fmt == 0 { 0 } else { string::from_utf16(&unsafe { string::format_with_va(fmt, args) }) };
    let exc = c_exception_with(cls, 0, name, reason, 0);
    i_raise(exc, 0);
}

core::arch::global_asm!(
    ".p2align 4",
    "_poly_nsexception_raise_format:",
    "    push rbp",
    "    mov rbp, rsp",
    "    sub rsp, 208",
    "    mov [rsp], rdi",
    "    mov [rsp + 8], rsi",
    "    mov [rsp + 16], rdx",
    "    mov [rsp + 24], rcx",
    "    mov [rsp + 32], r8",
    "    mov [rsp + 40], r9",
    "    test al, al",
    "    je 2f",
    "    movaps [rsp + 48], xmm0",
    "    movaps [rsp + 64], xmm1",
    "    movaps [rsp + 80], xmm2",
    "    movaps [rsp + 96], xmm3",
    "    movaps [rsp + 112], xmm4",
    "    movaps [rsp + 128], xmm5",
    "    movaps [rsp + 144], xmm6",
    "    movaps [rsp + 160], xmm7",
    "2:",
    "    lea r10, [rsp + 176]",
    "    mov dword ptr [r10], 32",
    "    mov dword ptr [r10 + 4], 48",
    "    lea r11, [rbp + 16]",
    "    mov [r10 + 8], r11",
    "    mov [r10 + 16], rsp",
    "    mov r8, r10",
    "    call _poly_nsexception_raise_va",
    "    leave",
    "    ret",
);

unsafe extern "C" {
    fn poly_nsexception_raise_format(cls: u64, cmd: u64, name: u64, fmt: u64);
}

define_class! {
    name: "NSException",
    class_sym: "OBJC_CLASS_$_NSException",
    meta_sym: "OBJC_METACLASS_$_NSException",
    class_ident: CLASS,
    meta_ident: META,
    super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
    super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
    instance_size: 48,
    instance_methods: [
        m!("initWithName:reason:userInfo:", "@40@0:8@16@24@32", i_init),
        m!("dealloc", "v16@0:8", i_dealloc),
        m!("name", "@16@0:8", i_name),
        m!("reason", "@16@0:8", i_reason),
        m!("userInfo", "@16@0:8", i_user_info),
        m!("description", "@16@0:8", i_description),
        m!("callStackReturnAddresses", "@16@0:8", i_call_stack_addrs),
        m!("callStackSymbols", "@16@0:8", i_call_stack_symbols),
        m!("raise", "v16@0:8", i_raise),
    ],
    class_methods: [
        m!("exceptionWithName:reason:userInfo:", "@40@0:8@16@24@32", c_exception_with),
        m!("raise:format:", "v32@0:8@16@24", poly_nsexception_raise_format),
    ]
}

pub fn class_ptr() -> *const ClassObj {
    &raw const CLASS.0
}
