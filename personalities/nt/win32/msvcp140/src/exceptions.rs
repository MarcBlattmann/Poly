//! Throw helpers (`?_X*`, `?_Throw_Cpp_error`, `?_Throw_C_error`, `?_XGetLastError`),
//! error maps and messages (`?_Syserror_map`, `?_Winerror_map`, `?_Winerror_message`),
//! standard `std::error_category` singletons (generic=3, iostream=5, system=7),
//! `std::uncaught_exception(s)`, and the FH3 `try_catch` trampoline for stream buffers.

use poly_msvcp::classes::SYSTEM_ERROR_SIZE;
use poly_msvcp::errc;
use poly_msvcp::ios;

/// `__std_exception_data` (`vcruntime_exception.h`).
#[repr(C)]
struct Data {
    what: *const u8,
    do_free: bool,
}

const NO_DATA: Data = Data { what: core::ptr::null(), do_free: false };

/// A `std::exception` (and every class here except `system_error` / `ios_base::failure`).
#[repr(C)]
struct Exception {
    vptr: *const u8,
    data: Data,
}

/// `std::error_code` and `std::error_condition` (16 bytes: `int` value at 0, category ptr at 8).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ErrorCode {
    pub value: i32,
    pub category: *const ErrorCategory,
}

/// A `std::system_error` (and `std::ios_base::failure`): `runtime_error` + `error_code` (40 bytes).
#[repr(C)]
struct SystemError {
    base: Exception,
    code: ErrorCode,
}

const _: () = assert!(core::mem::size_of::<Exception>() == 24);
const _: () = assert!(core::mem::size_of::<ErrorCode>() == ios::sizes::ERROR_CODE);
const _: () = assert!(core::mem::size_of::<SystemError>() == SYSTEM_ERROR_SIZE as usize);

/// MSVC x64 `std::string` (`basic_string<char>`, 32 bytes: 16-byte SSO/ptr union, size, capacity).
#[repr(C)]
pub struct StdString {
    pub buf: [u8; 16],
    pub size: usize,
    pub cap: usize,
}

const _: () = assert!(core::mem::size_of::<StdString>() == ios::sizes::STD_STRING);

impl StdString {
    /// Initialise `out` as a valid `std::string` holding `bytes` (SSO for `<= 15`, else heap).
    ///
    /// # Safety
    /// `out` points to 32 bytes of uninitialised writable storage.
    pub unsafe fn init_from_bytes(out: *mut StdString, bytes: &[u8]) -> *mut StdString {
        let len = bytes.len();
        if len <= 15 {
            let mut buf = [0u8; 16];
            buf[..len].copy_from_slice(bytes);
            // SAFETY: caller's sret storage.
            unsafe {
                out.write(StdString { buf, size: len, cap: 15 });
            }
        } else {
            let cap = len.max(31);
            // SAFETY: CRT heap allocation compatible with `operator delete`.
            let ptr = unsafe { malloc(cap + 1) };
            if ptr.is_null() {
                // SAFETY: caller's sret storage; fallback to empty SSO string.
                unsafe {
                    out.write(StdString { buf: [0; 16], size: 0, cap: 15 });
                }
            } else {
                // SAFETY: `ptr` has `cap + 1 >= len + 1` bytes.
                unsafe {
                    core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, len);
                    *ptr.add(len) = 0;
                    let mut buf = [0u8; 16];
                    buf[..8].copy_from_slice(&(ptr as usize).to_ne_bytes());
                    out.write(StdString { buf, size: len, cap });
                }
            }
        }
        out
    }

    /// Borrow the bytes currently held by this `StdString`.
    pub fn as_bytes(&self) -> &[u8] {
        if self.cap <= 15 {
            let n = self.size.min(15);
            &self.buf[..n]
        } else {
            let ptr = usize::from_ne_bytes([
                self.buf[0],
                self.buf[1],
                self.buf[2],
                self.buf[3],
                self.buf[4],
                self.buf[5],
                self.buf[6],
                self.buf[7],
            ]) as *const u8;
            if ptr.is_null() {
                &[]
            } else {
                // SAFETY: valid heap `std::string` buffer of `self.size` bytes.
                unsafe { core::slice::from_raw_parts(ptr, self.size) }
            }
        }
    }

    /// Free the heap buffer if this string is not in SSO mode.
    pub unsafe fn drop_in_place(&mut self) {
        if self.cap > 15 {
            let ptr = usize::from_ne_bytes([
                self.buf[0],
                self.buf[1],
                self.buf[2],
                self.buf[3],
                self.buf[4],
                self.buf[5],
                self.buf[6],
                self.buf[7],
            ]) as *mut u8;
            if !ptr.is_null() {
                // SAFETY: heap buffer allocated via `malloc` / `operator new`.
                unsafe { free(ptr) };
            }
            self.buf = [0; 16];
            self.size = 0;
            self.cap = 15;
        }
    }
}

#[cfg_attr(target_arch = "x86", link(name = "vcruntime140", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "vcruntime140", kind = "raw-dylib"))]
unsafe extern "C" {
    fn _CxxThrowException(object: *mut u8, throw_info: *const u8) -> !;
    fn __CxxFrameHandler3(record: *mut u8, frame: *mut u8, context: *mut u8, dispatcher: *mut u8) -> u32;
    fn __uncaught_exceptions() -> i32;
    fn __std_exception_copy(from: *const Data, to: *mut Data);
    fn __std_exception_destroy(data: *mut Data);
}

#[cfg_attr(target_arch = "x86", link(name = "ucrtbase", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ucrtbase", kind = "raw-dylib"))]
unsafe extern "C" {
    pub(crate) fn malloc(size: usize) -> *mut u8;
    pub(crate) fn calloc(count: usize, size: usize) -> *mut u8;
    pub(crate) fn free(p: *mut u8);
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetLastError() -> u32;
    fn FormatMessageA(
        flags: u32,
        source: *const u8,
        id: u32,
        lang: u32,
        buffer: *mut u8,
        size: u32,
        args: *const usize,
    ) -> u32;
}

/// `FORMAT_MESSAGE_IGNORE_INSERTS | FORMAT_MESSAGE_FROM_SYSTEM` (`winbase.h`).
const FORMAT_MESSAGE_IGNORE_INSERTS: u32 = 0x0000_0200;
const FORMAT_MESSAGE_FROM_SYSTEM: u32 = 0x0000_1000;

// The records of `poly_msvcp::classes::records_asm`.
core::arch::global_asm!(include_str!(concat!(env!("OUT_DIR"), "/records.s")));

unsafe extern "C" {
    static poly_msvcp_vt_exception: u8;
    static poly_msvcp_vt_bad_alloc: u8;
    static poly_msvcp_vt_bad_cast: u8;
    static poly_msvcp_vt_bad_function_call: u8;
    static poly_msvcp_vt_logic_error: u8;
    static poly_msvcp_vt_length_error: u8;
    static poly_msvcp_vt_out_of_range: u8;
    static poly_msvcp_vt_invalid_argument: u8;
    static poly_msvcp_vt_runtime_error: u8;
    static poly_msvcp_vt_overflow_error: u8;
    static poly_msvcp_vt_system_error: u8;
    static poly_msvcp_vt_ios_base_failure: u8;
    static poly_msvcp_ti_bad_alloc: u8;
    static poly_msvcp_ti_bad_function_call: u8;
    static poly_msvcp_ti_length_error: u8;
    static poly_msvcp_ti_out_of_range: u8;
    static poly_msvcp_ti_invalid_argument: u8;
    static poly_msvcp_ti_runtime_error: u8;
    static poly_msvcp_ti_overflow_error: u8;
    static poly_msvcp_ti_system_error: u8;
    static poly_msvcp_ti_ios_base_failure: u8;
}

// ----- the functions the records name ------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn poly_msvcp_exception_dtor(this: *mut u8, flags: u32) -> *mut u8 {
    // SAFETY: an exception object of this DLL's classes.
    unsafe {
        poly_msvcp_exception_destroy(this);
        if flags & 1 != 0 {
            free(this);
        }
    }
    this
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn poly_msvcp_exception_what(this: *const u8) -> *const u8 {
    // SAFETY: an exception object of this DLL's classes.
    let what = unsafe { (*this.cast::<Exception>()).data.what };
    if what.is_null() { c"Unknown exception".as_ptr().cast() } else { what }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn poly_msvcp_exception_destroy(this: *mut u8) {
    // SAFETY: an exception object of this DLL's classes.
    unsafe { __std_exception_destroy(&raw mut (*this.cast::<Exception>()).data) }
}

unsafe fn copy(dst: *mut u8, src: *const u8, vtable: *const u8, size: usize) -> *mut u8 {
    // SAFETY: the caller's objects.
    unsafe {
        let (d, s) = (dst.cast::<Exception>(), src.cast::<Exception>());
        (*d).vptr = vtable;
        (*d).data = NO_DATA;
        __std_exception_copy(&raw const (*s).data, &raw mut (*d).data);
        let head = core::mem::size_of::<Exception>();
        if size > head {
            core::ptr::copy_nonoverlapping(src.add(head), dst.add(head), size - head);
        }
    }
    dst
}

macro_rules! copies {
    ($($copy:ident $vtable:ident $size:expr;)*) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $copy(dst: *mut u8, src: *const u8) -> *mut u8 {
            // SAFETY: the catch machinery's destination and the thrown object.
            unsafe { copy(dst, src, &raw const $vtable, $size) }
        }
    )*};
}

copies! {
    poly_msvcp_copy_exception poly_msvcp_vt_exception 24;
    poly_msvcp_copy_bad_alloc poly_msvcp_vt_bad_alloc 24;
    poly_msvcp_copy_bad_cast poly_msvcp_vt_bad_cast 24;
    poly_msvcp_copy_bad_function_call poly_msvcp_vt_bad_function_call 24;
    poly_msvcp_copy_logic_error poly_msvcp_vt_logic_error 24;
    poly_msvcp_copy_length_error poly_msvcp_vt_length_error 24;
    poly_msvcp_copy_out_of_range poly_msvcp_vt_out_of_range 24;
    poly_msvcp_copy_invalid_argument poly_msvcp_vt_invalid_argument 24;
    poly_msvcp_copy_runtime_error poly_msvcp_vt_runtime_error 24;
    poly_msvcp_copy_overflow_error poly_msvcp_vt_overflow_error 24;
    poly_msvcp_copy_system_error poly_msvcp_vt_system_error SYSTEM_ERROR_SIZE as usize;
    poly_msvcp_copy_ios_base_failure poly_msvcp_vt_ios_base_failure SYSTEM_ERROR_SIZE as usize;
}

// ----- throwing ------------------------------------------------------------------------------

unsafe fn throw(vtable: *const u8, throw_info: *const u8, what: *const u8, copied: bool) -> ! {
    let mut object = Exception { vptr: vtable, data: NO_DATA };
    if copied {
        let text = Data { what, do_free: true };
        // SAFETY: the caller's text; the object's data is empty.
        unsafe { __std_exception_copy(&text, &mut object.data) };
    } else {
        object.data.what = what;
    }
    // SAFETY: the object lives in this frame while the exception is dispatched.
    unsafe { _CxxThrowException((&raw mut object).cast(), throw_info) }
}

/// Rethrow the currently handled C++ exception (`throw;`).
pub(crate) unsafe fn rethrow_current() -> ! {
    // SAFETY: `_CxxThrowException(null, null)` rethrows the active exception in `vcruntime140`.
    unsafe { _CxxThrowException(core::ptr::null_mut(), core::ptr::null()) }
}

/// Throw `std::runtime_error("bad locale name")`.
pub(crate) unsafe fn throw_bad_locale_name() -> ! {
    // SAFETY: static records and literal.
    unsafe {
        throw(
            &raw const poly_msvcp_vt_runtime_error,
            &raw const poly_msvcp_ti_runtime_error,
            ios::locinfo::BAD_LOCALE_NAME.as_ptr(),
            true,
        )
    }
}

/// Throw `std::ios_base::failure` for the triggered state bits (`state & except`).
pub(crate) unsafe fn throw_ios_failure(triggered: i32) -> ! {
    let what = ios::failure_what(triggered);
    let mut object = SystemError {
        base: Exception {
            vptr: &raw const poly_msvcp_vt_ios_base_failure,
            data: Data { what: what.as_ptr(), do_free: false },
        },
        code: ErrorCode { value: ios::IO_ERRC_STREAM, category: &IOSTREAM_CATEGORY },
    };
    // SAFETY: frame-resident exception object thrown via `vcruntime140`.
    unsafe { _CxxThrowException((&raw mut object).cast(), &raw const poly_msvcp_ti_ios_base_failure) }
}

#[unsafe(export_name = "?_Xbad_alloc@std@@YAXXZ")]
pub extern "C" fn x_bad_alloc() -> ! {
    // SAFETY: the class's records and a literal.
    unsafe {
        throw(
            &raw const poly_msvcp_vt_bad_alloc,
            &raw const poly_msvcp_ti_bad_alloc,
            c"bad allocation".as_ptr().cast(),
            false,
        )
    }
}

#[unsafe(export_name = "?_Xbad_function_call@std@@YAXXZ")]
pub extern "C" fn x_bad_function_call() -> ! {
    // SAFETY: the class's records and a literal.
    unsafe {
        throw(
            &raw const poly_msvcp_vt_bad_function_call,
            &raw const poly_msvcp_ti_bad_function_call,
            c"bad function call".as_ptr().cast(),
            false,
        )
    }
}

macro_rules! text_throwers {
    ($($export:literal $fn:ident $vtable:ident $ti:ident;)*) => {$(
        #[unsafe(export_name = $export)]
        pub unsafe extern "C" fn $fn(what: *const u8) -> ! {
            // SAFETY: the class's records and the caller's text.
            unsafe { throw(&raw const $vtable, &raw const $ti, what, true) }
        }
    )*};
}

text_throwers! {
    "?_Xlength_error@std@@YAXPEBD@Z" x_length_error poly_msvcp_vt_length_error poly_msvcp_ti_length_error;
    "?_Xout_of_range@std@@YAXPEBD@Z" x_out_of_range poly_msvcp_vt_out_of_range poly_msvcp_ti_out_of_range;
    "?_Xinvalid_argument@std@@YAXPEBD@Z" x_invalid_argument poly_msvcp_vt_invalid_argument poly_msvcp_ti_invalid_argument;
    "?_Xruntime_error@std@@YAXPEBD@Z" x_runtime_error poly_msvcp_vt_runtime_error poly_msvcp_ti_runtime_error;
    "?_Xoverflow_error@std@@YAXPEBD@Z" x_overflow_error poly_msvcp_vt_overflow_error poly_msvcp_ti_overflow_error;
}

// ----- std::error_category (generic=3, iostream=5, system=7) -------------------------------

/// 6-slot vtable of `std::error_category` (`?_Syserror_map@std@@YAPEBDH@Z.yaml`):
/// 0 dtor, 1 name, 2 message, 3 default_error_condition,
/// 4 equivalent(const error_code&, int), 5 equivalent(int, const error_condition&).
#[repr(C)]
struct CategoryVtable {
    dtor: unsafe extern "C" fn(*mut ErrorCategory, u32) -> *mut ErrorCategory,
    name: unsafe extern "C" fn(*const ErrorCategory) -> *const u8,
    message: unsafe extern "C" fn(*const ErrorCategory, *mut StdString, i32) -> *mut StdString,
    default_error_condition: unsafe extern "C" fn(*const ErrorCategory, *mut ErrorCode, i32) -> *mut ErrorCode,
    equivalent_code_int: unsafe extern "C" fn(*const ErrorCategory, *const ErrorCode, i32) -> bool,
    equivalent_int_cond: unsafe extern "C" fn(*const ErrorCategory, i32, *const ErrorCode) -> bool,
}

// SAFETY: read-only function pointer table.
unsafe impl Sync for CategoryVtable {}

/// `std::error_category` (16 bytes: vptr at 0, 64-bit identity word `_Addr` at 8).
#[repr(C)]
pub struct ErrorCategory {
    vptr: *const CategoryVtable,
    pub identity: u64,
}

const _: () = assert!(core::mem::size_of::<ErrorCategory>() == ios::sizes::ERROR_CATEGORY);

// SAFETY: static read-only singletons.
unsafe impl Sync for ErrorCategory {}

unsafe extern "C" fn cat_dtor(this: *mut ErrorCategory, _flags: u32) -> *mut ErrorCategory {
    this
}

unsafe extern "C" fn cat_equivalent_code_int(this: *const ErrorCategory, code: *const ErrorCode, val: i32) -> bool {
    // SAFETY: valid category and error_code references from the caller.
    unsafe { (*(*code).category).identity == (*this).identity && (*code).value == val }
}

unsafe extern "C" fn cat_equivalent_int_cond(this: *const ErrorCategory, val: i32, cond: *const ErrorCode) -> bool {
    let mut def = ErrorCode { value: 0, category: core::ptr::null() };
    // SAFETY: invoke slot 3 (`default_error_condition`) on `this`.
    unsafe {
        ((*(*this).vptr).default_error_condition)(this, &raw mut def, val);
        def.value == (*cond).value && (*def.category).identity == (*(*cond).category).identity
    }
}

// Generic category (identity 3)
unsafe extern "C" fn generic_name(_this: *const ErrorCategory) -> *const u8 {
    c"generic".as_ptr().cast()
}

unsafe extern "C" fn generic_message(_this: *const ErrorCategory, out: *mut StdString, val: i32) -> *mut StdString {
    let text = errc::syserror_text(val);
    let bytes = &text.as_bytes()[..text.len() - 1];
    // SAFETY: caller's sret buffer.
    unsafe { StdString::init_from_bytes(out, bytes) }
}

unsafe extern "C" fn generic_default_cond(this: *const ErrorCategory, out: *mut ErrorCode, val: i32) -> *mut ErrorCode {
    // SAFETY: caller's sret buffer.
    unsafe { out.write(ErrorCode { value: val, category: this }) };
    out
}

static GENERIC_VTABLE: CategoryVtable = CategoryVtable {
    dtor: cat_dtor,
    name: generic_name,
    message: generic_message,
    default_error_condition: generic_default_cond,
    equivalent_code_int: cat_equivalent_code_int,
    equivalent_int_cond: cat_equivalent_int_cond,
};

pub static GENERIC_CATEGORY: ErrorCategory = ErrorCategory { vptr: &GENERIC_VTABLE, identity: errc::IDENTITY_GENERIC };

// Iostream category (identity 5)
unsafe extern "C" fn iostream_name(_this: *const ErrorCategory) -> *const u8 {
    c"iostream".as_ptr().cast()
}

unsafe extern "C" fn iostream_message(_this: *const ErrorCategory, out: *mut StdString, val: i32) -> *mut StdString {
    let bytes: &[u8] = if val == ios::IO_ERRC_STREAM {
        b"iostream stream error"
    } else {
        let t = errc::syserror_text(val);
        &t.as_bytes()[..t.len() - 1]
    };
    // SAFETY: caller's sret buffer.
    unsafe { StdString::init_from_bytes(out, bytes) }
}

unsafe extern "C" fn iostream_default_cond(
    this: *const ErrorCategory,
    out: *mut ErrorCode,
    val: i32,
) -> *mut ErrorCode {
    // SAFETY: caller's sret buffer.
    unsafe { out.write(ErrorCode { value: val, category: this }) };
    out
}

static IOSTREAM_VTABLE: CategoryVtable = CategoryVtable {
    dtor: cat_dtor,
    name: iostream_name,
    message: iostream_message,
    default_error_condition: iostream_default_cond,
    equivalent_code_int: cat_equivalent_code_int,
    equivalent_int_cond: cat_equivalent_int_cond,
};

pub static IOSTREAM_CATEGORY: ErrorCategory =
    ErrorCategory { vptr: &IOSTREAM_VTABLE, identity: errc::IDENTITY_IOSTREAM };

// System category (identity 7)
unsafe extern "C" fn system_name(_this: *const ErrorCategory) -> *const u8 {
    c"system".as_ptr().cast()
}

unsafe extern "C" fn system_message(_this: *const ErrorCategory, out: *mut StdString, val: i32) -> *mut StdString {
    let mut buf = [0u8; 512];
    // SAFETY: stack buffer of 512 bytes.
    let n = unsafe { winerror_message(val as u32, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let bytes = if n > 0 { &buf[..n] } else { b"unknown error" };
    // SAFETY: caller's sret buffer.
    unsafe { StdString::init_from_bytes(out, bytes) }
}

unsafe extern "C" fn system_default_cond(this: *const ErrorCategory, out: *mut ErrorCode, val: i32) -> *mut ErrorCode {
    let cond = if val == 0 {
        ErrorCode { value: 0, category: &GENERIC_CATEGORY }
    } else {
        let mapped = errc::winerror_map(val);
        if mapped != 0 {
            ErrorCode { value: mapped, category: &GENERIC_CATEGORY }
        } else {
            ErrorCode { value: val, category: this }
        }
    };
    // SAFETY: caller's sret buffer.
    unsafe { out.write(cond) };
    out
}

static SYSTEM_VTABLE: CategoryVtable = CategoryVtable {
    dtor: cat_dtor,
    name: system_name,
    message: system_message,
    default_error_condition: system_default_cond,
    equivalent_code_int: cat_equivalent_code_int,
    equivalent_int_cond: cat_equivalent_int_cond,
};

pub static SYSTEM_CATEGORY: ErrorCategory = ErrorCategory { vptr: &SYSTEM_VTABLE, identity: errc::IDENTITY_SYSTEM };

// ----- error maps, messages, and system_error throwers -------------------------------------

#[unsafe(export_name = "?_Syserror_map@std@@YAPEBDH@Z")]
pub extern "C" fn syserror_map(value: i32) -> *const u8 {
    errc::syserror_text(value).as_ptr()
}

#[unsafe(export_name = "?_Winerror_map@std@@YAHH@Z")]
pub extern "C" fn winerror_map(code: i32) -> i32 {
    errc::winerror_map(code)
}

/// `unsigned long std::_Winerror_message(unsigned long code, char* buf, unsigned long size)`.
#[unsafe(export_name = "?_Winerror_message@std@@YAKKPEADK@Z")]
pub unsafe extern "C" fn winerror_message(code: u32, buf: *mut u8, size: u32) -> u32 {
    if buf.is_null() || size == 0 {
        return 0;
    }
    // SAFETY: caller's buffer of `size` bytes.
    let n = unsafe {
        FormatMessageA(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            core::ptr::null(),
            code,
            0,
            buf,
            size,
            core::ptr::null(),
        )
    } as usize;
    if n == 0 || n > size as usize {
        return 0;
    }
    // SAFETY: `FormatMessageA` wrote `n` bytes into `buf`.
    let slice = unsafe { core::slice::from_raw_parts(buf, n) };
    errc::trim_winerror_message(slice) as u32
}

fn throw_generic_system_error(value: i32) -> ! {
    let what = errc::text(value).map_or(errc::UNKNOWN, |t| t.what);
    let mut object = SystemError {
        base: Exception {
            vptr: &raw const poly_msvcp_vt_system_error,
            data: Data { what: what.as_ptr(), do_free: false },
        },
        code: ErrorCode { value, category: &GENERIC_CATEGORY },
    };
    // SAFETY: frame-resident exception object thrown via `vcruntime140`.
    unsafe { _CxxThrowException((&raw mut object).cast(), &raw const poly_msvcp_ti_system_error) }
}

#[unsafe(export_name = "?_Throw_Cpp_error@std@@YAXH@Z")]
pub extern "C" fn throw_cpp_error(code: i32) -> ! {
    let value = errc::cpp_error_value(code).unwrap_or_else(|| {
        poly_win32_rt::unimplemented_export("msvcp140: _Throw_Cpp_error of an unknown code", false, 0);
        22
    });
    throw_generic_system_error(value)
}

#[unsafe(export_name = "?_Throw_C_error@std@@YAXH@Z")]
pub extern "C" fn throw_c_error(code: i32) -> ! {
    let value = errc::c_error_value(code).unwrap_or(22);
    throw_generic_system_error(value)
}

#[unsafe(export_name = "?_XGetLastError@std@@YAXXZ")]
pub extern "C" fn x_get_last_error() -> ! {
    // SAFETY: `GetLastError` takes no arguments.
    let code = unsafe { GetLastError() };
    let mut buf = [0u8; 512];
    // SAFETY: stack buffer of 512 bytes.
    let n = unsafe { winerror_message(code, buf.as_mut_ptr(), (buf.len() - 1) as u32) } as usize;
    let mut data = NO_DATA;
    if n > 0 {
        buf[n] = 0;
        let src = Data { what: buf.as_ptr(), do_free: true };
        // SAFETY: NUL-terminated buffer copied via `vcruntime140`.
        unsafe { __std_exception_copy(&src, &mut data) };
    } else {
        data.what = errc::UNKNOWN.as_ptr();
    }
    let mut object = SystemError {
        base: Exception { vptr: &raw const poly_msvcp_vt_system_error, data },
        code: ErrorCode { value: code as i32, category: &SYSTEM_CATEGORY },
    };
    // SAFETY: frame-resident exception object thrown via `vcruntime140`.
    unsafe { _CxxThrowException((&raw mut object).cast(), &raw const poly_msvcp_ti_system_error) }
}

// ----- uncaught exceptions ------------------------------------------------------------------

#[unsafe(export_name = "?uncaught_exceptions@std@@YAHXZ")]
pub extern "C" fn uncaught_exceptions() -> i32 {
    // SAFETY: takes nothing.
    unsafe { __uncaught_exceptions() }
}

#[unsafe(export_name = "?uncaught_exception@std@@YA_NXZ")]
pub extern "C" fn uncaught_exception() -> bool {
    uncaught_exceptions() > 0
}

// ----- FH3 C++ try/catch(...) trampoline for stream buffer calls ---------------------------

/// Local thunk to `vcruntime140!__CxxFrameHandler3` for `.seh_handler`.
#[unsafe(no_mangle)]
unsafe extern "C" fn poly_msvcp_fh3_thunk(
    record: *mut u8,
    frame: *mut u8,
    context: *mut u8,
    dispatcher: *mut u8,
) -> u32 {
    // SAFETY: forwarded directly to `vcruntime140!__CxxFrameHandler3`.
    unsafe { __CxxFrameHandler3(record, frame, context, dispatcher) }
}

core::arch::global_asm!(
    r#"
    .section .rdata,"dr"
    .p2align 2
poly_msvcp_tc_unwind:
    .long -1, 0
    .long -1, 0
poly_msvcp_tc_handler:
    .long 0x40
    .long 0
    .long 0
    .rva poly_msvcp_try_catch_funclet
    .long 0
poly_msvcp_tc_tryblock:
    .long 0
    .long 0
    .long 1
    .long 1
    .rva poly_msvcp_tc_handler
poly_msvcp_tc_ipmap:
    .rva poly_msvcp_try_catch
    .long -1
    .rva .Lpoly_tc_try_begin
    .long 0
    .rva .Lpoly_tc_try_end
    .long -1
    .rva poly_msvcp_try_catch_funclet
    .long 1
poly_msvcp_tc_funcinfo:
    .long 0x19930522
    .long 2
    .rva poly_msvcp_tc_unwind
    .long 1
    .rva poly_msvcp_tc_tryblock
    .long 4
    .rva poly_msvcp_tc_ipmap
    .long 0x20
    .long 0
    .long 1

    .text
    .globl poly_msvcp_try_catch
    .p2align 4
    .seh_proc poly_msvcp_try_catch
poly_msvcp_try_catch:
    .seh_handler {fh3}, @unwind, @except
    sub rsp, 0x48
    .seh_stackalloc 0x48
    .seh_endprologue
    mov qword ptr [rsp + 0x20], -2
    mov qword ptr [rsp + 0x28], rdx
    mov qword ptr [rsp + 0x30], r8
.Lpoly_tc_try_begin:
    mov rax, rcx
    mov rcx, rdx
    call rax
    nop
.Lpoly_tc_try_end:
    add rsp, 0x48
    ret
    .seh_handlerdata
    .rva poly_msvcp_tc_funcinfo
    .text
    .seh_endproc

    .p2align 4
    .seh_proc poly_msvcp_try_catch_funclet
poly_msvcp_try_catch_funclet:
    .seh_handler {fh3}, @unwind, @except
    sub rsp, 0x28
    .seh_stackalloc 0x28
    .seh_endprologue
    mov rax, qword ptr [rdx + 0x30]
    mov rcx, qword ptr [rdx + 0x28]
    call rax
    nop
    lea rax, [rip + .Lpoly_tc_try_end]
    add rsp, 0x28
    ret
    .seh_handlerdata
    .rva poly_msvcp_tc_funcinfo
    .text
    .seh_endproc
"#,
    fh3 = sym poly_msvcp_fh3_thunk,
);

unsafe extern "C" {
    /// Run `body(ctx)` inside a C++ `try { ... } catch (...) { on_catch(ctx); }`.
    pub(crate) fn poly_msvcp_try_catch(
        body: unsafe extern "C" fn(*mut u8),
        ctx: *mut u8,
        on_catch: unsafe extern "C" fn(*mut u8),
    );
}
