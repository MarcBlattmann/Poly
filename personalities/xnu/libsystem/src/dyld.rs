//! libdyld: what a program asks Poly's dyld about itself (`_dyld_*`,
//! `_NSGetExecutablePath`), dynamic loader APIs (`dlopen`, `dlsym`, `dladdr`,
//! `dlclose`, `dlerror`), and thread-local destructors (`_tlv_atexit`).
//!
//! dyld calls this library's initializer with its start block as the fifth
//! argument (ADR 0258), whose image table (`poly_dyld::start`) answers
//! `_dyld_image_count` and `_dyld_get_image_*`; `apple[0]`
//! (`executable_path=`) answers `_NSGetExecutablePath`.

use core::ffi::{c_char, c_void};
use poly_libsystem::cstr;
use poly_libsystem::dyld_rt::{self, DlInfo, ErrorBuf, RTLD_DEFAULT, RTLD_MAIN_ONLY, RTLD_NEXT, RTLD_SELF};

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut NXArgc: i32 = 0;
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut NXArgv: *const *const c_char = core::ptr::null();
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut environ: *const *const c_char = core::ptr::null();
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut __progname: *const c_char = core::ptr::null();

/// One loaded image entry (initial or dynamically loaded via `dlopen`).
#[derive(Clone, Copy)]
struct ImageEntry {
    header: u64,
    slide: u64,
    name: *const c_char,
}

const MAX_IMAGES: usize = 1024;
static mut IMAGE_LIST: [ImageEntry; MAX_IMAGES] =
    [ImageEntry { header: 0, slide: 0, name: core::ptr::null() }; MAX_IMAGES];
static mut IMAGE_COUNT: u32 = 0;
static mut BLOCK: *const u8 = core::ptr::null();
static mut APPLE: *const *const u8 = core::ptr::null();
static mut EXECUTABLE_PATH: *const u8 = core::ptr::null();

static DL_ERROR: crate::Global<ErrorBuf> = crate::Global::new(ErrorBuf::new());

/// Handle value returned by `dlopen(NULL, ...)` (searches all loaded images).
const GLOBAL_HANDLE: usize = 0x1;
/// Base handle value for per-image handles (`HANDLE_BASE + index`).
const HANDLE_BASE: usize = 0x1000;

/// Thread-local destructor registrations (single-threaded v0).
const MAX_TLV_ATEXIT: usize = 256;
#[allow(dead_code)]
struct TlvDtor {
    dtor: Option<unsafe extern "C" fn(*mut c_void)>,
    arg: *mut c_void,
}
static TLV_DTORS: crate::Global<[TlvDtor; MAX_TLV_ATEXIT]> =
    crate::Global::new([const { TlvDtor { dtor: None, arg: core::ptr::null_mut() } }; MAX_TLV_ATEXIT]);
static TLV_DTOR_COUNT: crate::Global<usize> = crate::Global::new(0);

const MAX_ADD_IMAGE_HOOKS: usize = 32;
type AddImageFn = unsafe extern "C" fn(*const c_void, isize);
static ADD_IMAGE_HOOKS: crate::Global<[Option<AddImageFn>; MAX_ADD_IMAGE_HOOKS]> =
    crate::Global::new([None; MAX_ADD_IMAGE_HOOKS]);
static ADD_IMAGE_HOOK_COUNT: crate::Global<usize> = crate::Global::new(0);

/// "PolyImgs" (`poly_dyld::start::IMAGES_MAGIC`).
const IMAGES_MAGIC: u64 = u64::from_le_bytes(*b"PolyImgs");
/// "PolyDlOp" (`poly_dyld::start::DLOPEN_MAGIC`).
const DLOPEN_MAGIC: u64 = u64::from_le_bytes(*b"PolyDlOp");
const EXECUTABLE_PATH_KEY: &[u8] = b"executable_path=";

extern "C" fn init(
    argc: i32,
    argv: *const *const c_char,
    envp: *const *const c_char,
    apple: *const *const u8,
    block: *const u8,
) {
    // SAFETY: dyld's contract (ADR 0237, 0258): argv, envp and apple are
    // null-terminated arrays of strings and `block` is the start block;
    // initializers run on the main thread before anything else.
    unsafe {
        NXArgc = argc;
        NXArgv = argv;
        environ = envp;
        APPLE = apple;
        if argc > 0 && !(*argv).is_null() {
            let a0 = *argv as *const u8;
            let slash = cstr::strrchr(a0, i32::from(b'/'));
            __progname = (if slash.is_null() { a0 } else { slash.add(1) }) as *const c_char;
        }
        if !apple.is_null() && !(*apple).is_null() {
            let a = *apple;
            let n = EXECUTABLE_PATH_KEY.len();
            if cstr::strncmp(a, EXECUTABLE_PATH_KEY.as_ptr(), n) == 0 {
                EXECUTABLE_PATH = a.add(n);
            }
        }
        if !block.is_null() {
            let words = block as *const u64;
            let inits = *words.add(3) as usize;
            let table = words.add(4 + inits);
            if *table == IMAGES_MAGIC {
                let count = (*table.add(1) as usize).min(MAX_IMAGES);
                let entries = table.add(2) as *const [u64; 3];
                let dst = (&raw mut IMAGE_LIST).cast::<ImageEntry>();
                for i in 0..count {
                    let e = *entries.add(i);
                    dst.add(i).write(ImageEntry {
                        header: e[0],
                        slide: e[1],
                        name: block.add(e[2] as usize) as *const c_char,
                    });
                }
                IMAGE_COUNT = count as u32;
                BLOCK = block;
            }
        }
    }
}

#[used]
#[unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")]
static INIT: extern "C" fn(i32, *const *const c_char, *const *const c_char, *const *const u8, *const u8) = init;

fn dl_err() -> &'static mut ErrorBuf {
    // SAFETY: single-threaded v0.
    unsafe { DL_ERROR.get() }
}

fn image(i: u32) -> Option<ImageEntry> {
    // SAFETY: entries `< IMAGE_COUNT` are initialized before `IMAGE_COUNT` is raised.
    unsafe { (i < IMAGE_COUNT).then(|| IMAGE_LIST[i as usize]) }
}

fn image_count() -> u32 {
    // SAFETY: updated sequentially by `init` and `dlopen`.
    unsafe { IMAGE_COUNT }
}

unsafe fn cstr_as_str<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    // SAFETY: caller passes a NUL-terminated C string.
    let bytes = unsafe { core::slice::from_raw_parts(p as *const u8, cstr::strlen(p as *const u8)) };
    core::str::from_utf8(bytes).unwrap_or("")
}

#[unsafe(no_mangle)]
extern "C" fn _dyld_image_count() -> u32 {
    image_count()
}

#[unsafe(no_mangle)]
extern "C" fn _dyld_get_image_header(i: u32) -> *const c_void {
    image(i).map_or(core::ptr::null(), |im| im.header as *const c_void)
}

#[unsafe(no_mangle)]
extern "C" fn _dyld_get_image_vmaddr_slide(i: u32) -> isize {
    image(i).map_or(0, |im| im.slide as isize)
}

#[unsafe(no_mangle)]
extern "C" fn _dyld_get_image_name(i: u32) -> *const c_char {
    image(i).map_or(core::ptr::null(), |im| im.name)
}

#[unsafe(no_mangle)]
extern "C" fn _dyld_get_prog_image_header() -> *const c_void {
    _dyld_get_image_header(0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _dyld_register_func_for_add_image(func: Option<AddImageFn>) {
    let Some(f) = func else {
        return;
    };
    // SAFETY: single-threaded hook registration at startup/dlopen.
    unsafe {
        let count = ADD_IMAGE_HOOK_COUNT.get();
        if *count < MAX_ADD_IMAGE_HOOKS {
            ADD_IMAGE_HOOKS.get()[*count] = Some(f);
            *count += 1;
        }
    }
    let n = image_count();
    for i in 0..n {
        if let Some(im) = image(i)
            && im.header != 0
        {
            // SAFETY: caller registered `f` for every loaded image.
            unsafe { f(im.header as *const c_void, im.slide as isize) };
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _NSGetExecutablePath(buf: *mut c_char, size: *mut u32) -> i32 {
    // SAFETY: set once by `init`; the caller's buffer holds `*size` bytes.
    unsafe {
        let mut path = EXECUTABLE_PATH;
        if path.is_null() {
            path = _dyld_get_image_name(0) as *const u8;
        }
        if path.is_null() {
            path = c"".as_ptr() as *const u8;
        }
        let need = cstr::strlen(path) + 1;
        if (*size as usize) < need {
            *size = need as u32;
            return -1;
        }
        core::ptr::copy_nonoverlapping(path, buf as *mut u8, need);
        0
    }
}

/// Find a loaded image index whose name matches `path` (exact match, or
/// basename match for bare names).
fn find_loaded_image(path: &str) -> Option<u32> {
    let n = image_count();
    for i in 0..n {
        // SAFETY: `i < image_count()`.
        let name = unsafe { cstr_as_str(_dyld_get_image_name(i)) };
        if name == path {
            return Some(i);
        }
    }
    None
}

/// Find `symbol` in image `idx` or (for `follow_reexports`) in any library
/// it re-exports via `LC_REEXPORT_DYLIB`.
fn search_image(idx: u32, symbol: &str, follow_reexports: bool, depth: u8) -> Option<usize> {
    if depth > 4 {
        return None;
    }
    let im = image(idx)?;
    let header = im.header as *const u8;
    let slide = im.slide as isize;
    // SAFETY: `header` and `slide` come from dyld's verified image table.
    if let Some(addr) = unsafe { dyld_rt::lookup_export(header, slide, symbol) } {
        return Some(addr);
    }
    if follow_reexports {
        // SAFETY: `header` is a loaded Mach-O 64-bit image.
        for reexp in unsafe { dyld_rt::reexports(header) } {
            if let Ok(reexp_str) = core::str::from_utf8(reexp)
                && let Some(ridx) = find_loaded_image(reexp_str)
                && let Some(addr) = search_image(ridx, symbol, true, depth + 1)
            {
                return Some(addr);
            }
        }
    }
    None
}

#[cfg(target_arch = "x86_64")]
unsafe fn poly_dlopen_raw(path: &str, out_block: &mut u64) -> Result<u32, u64> {
    const SYS_POLY_DLOPEN: u64 = 0x5000_0001;
    let ret: u64;
    let cf: u8;
    // SAFETY: Poly-private XNU syscall `SYS_POLY_DLOPEN`; `path` and `out_block` are valid memory.
    unsafe {
        core::arch::asm!(
            "syscall",
            "setc {cf}",
            inlateout("rax") SYS_POLY_DLOPEN => ret,
            in("rdi") path.as_ptr(),
            in("rsi") path.len(),
            in("rdx") out_block as *mut u64,
            cf = out(reg_byte) cf,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    if cf != 0 { Err(ret) } else { Ok(ret as u32) }
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn poly_dlopen_raw(_path: &str, _out_block: &mut u64) -> Result<u32, u64> {
    Err(2)
}

unsafe fn apply_dlopen_block(block_addr: u64) {
    if block_addr == 0 {
        return;
    }
    // SAFETY: `block_addr` is a read-only `DlopenData` block mapped by the kernel.
    unsafe {
        let block = block_addr as *const u8;
        let words = block as *const u64;
        if *words != DLOPEN_MAGIC {
            return;
        }
        let first_index = *words.add(1) as usize;
        let new_count = *words.add(2) as usize;
        let init_count = *words.add(3) as usize;
        let inits = words.add(4);
        let entries = words.add(4 + init_count) as *const [u64; 3];
        // Register all newly loaded images BEFORE running any initializer so
        // `libobjc` and `_dyld_image_count()` see every new image immediately.
        for k in 0..new_count {
            let slot = first_index + k;
            if slot < MAX_IMAGES {
                let e = *entries.add(k);
                IMAGE_LIST[slot] =
                    ImageEntry { header: e[0], slide: e[1], name: block.add(e[2] as usize) as *const c_char };
            }
        }
        let new_total = (first_index + new_count).min(MAX_IMAGES) as u32;
        if new_total > IMAGE_COUNT {
            IMAGE_COUNT = new_total;
        }
        // Notify `_dyld_register_func_for_add_image` hooks (such as `libobjc`)
        // in reverse load order (dependencies before root) before running
        // `__mod_init_func` initializers.
        let hook_count = *ADD_IMAGE_HOOK_COUNT.get();
        for h in 0..hook_count {
            if let Some(f) = ADD_IMAGE_HOOKS.get()[h] {
                for k in (0..new_count).rev() {
                    let slot = first_index + k;
                    if slot < MAX_IMAGES {
                        let im = IMAGE_LIST[slot];
                        if im.header != 0 {
                            f(im.header as *const c_void, im.slide as isize);
                        }
                    }
                }
            }
        }
        for k in 0..init_count {
            let addr = *inits.add(k);
            if addr != 0 {
                let f: extern "C" fn(i32, *const *const c_char, *const *const c_char, *const *const u8, *const u8) =
                    core::mem::transmute(addr as usize);
                f(NXArgc, NXArgv, environ, APPLE, BLOCK);
            }
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dlopen(path: *const c_char, mode: i32) -> *mut c_void {
    if path.is_null() {
        dl_err().clear();
        return GLOBAL_HANDLE as *mut c_void;
    }
    // SAFETY: caller provides a NUL-terminated string.
    let p = unsafe { cstr_as_str(path) };
    if let Some(idx) = find_loaded_image(p) {
        dl_err().clear();
        return (HANDLE_BASE + idx as usize) as *mut c_void;
    }
    let mut block_addr = 0u64;
    // SAFETY: `p` is a valid UTF-8 slice and `block_addr` is a valid stack slot.
    if let Ok(root_idx) = unsafe { poly_dlopen_raw(p, &mut block_addr) } {
        // SAFETY: `block_addr` was returned by `poly_dlopen_raw`.
        unsafe { apply_dlopen_block(block_addr) };
        dl_err().clear();
        return (HANDLE_BASE + root_idx as usize) as *mut c_void;
    }
    if p.starts_with("@rpath/") {
        dyld_rt::format_dlopen_no_rpath(dl_err(), p, mode);
        return core::ptr::null_mut();
    }
    if p.starts_with("@executable_path/") {
        // SAFETY: read once from `init`.
        let exe = unsafe { cstr_as_str(EXECUTABLE_PATH as *const c_char) };
        let exe_dir = exe.rfind('/').map_or("", |i| &exe[..i]);
        dyld_rt::format_dlopen_executable_path(dl_err(), p, mode, exe_dir, "no such file");
        return core::ptr::null_mut();
    }
    dyld_rt::format_dlopen_not_found(dl_err(), p, mode, None, None, cfg!(target_arch = "x86_64"), "no such file");
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void {
    if symbol.is_null() {
        dyld_rt::format_dlsym_not_found(dl_err(), handle as usize, "");
        return core::ptr::null_mut();
    }
    // SAFETY: caller provides a NUL-terminated string.
    let name = unsafe { cstr_as_str(symbol) };
    let h = handle as usize;
    let found = match h {
        GLOBAL_HANDLE | RTLD_DEFAULT | RTLD_SELF | RTLD_NEXT => {
            let n = image_count();
            let start = if h == RTLD_NEXT { 1 } else { 0 };
            let mut hit = None;
            for i in start..n {
                if let Some(a) = search_image(i, name, false, 0) {
                    hit = Some(a);
                    break;
                }
            }
            hit
        }
        RTLD_MAIN_ONLY => search_image(0, name, false, 0),
        x if x >= HANDLE_BASE && x < HANDLE_BASE + image_count() as usize => {
            search_image((x - HANDLE_BASE) as u32, name, true, 0)
        }
        _ => {
            dyld_rt::format_dlsym_invalid_handle(dl_err(), h, name);
            return core::ptr::null_mut();
        }
    };
    match found {
        Some(addr) => {
            crate::flight::record(b"libdyld\0", b"dlsym\0", h as u64, symbol as u64, 0, addr as u64);
            dl_err().clear();
            addr as *mut c_void
        }
        None => {
            crate::flight::record(b"libdyld\0", b"dlsym:MISS\0", h as u64, symbol as u64, 0, 0);
            dyld_rt::format_dlsym_not_found(dl_err(), h, name);
            core::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn dlclose(handle: *mut c_void) -> i32 {
    let h = handle as usize;
    if h == GLOBAL_HANDLE || (h >= HANDLE_BASE && h < HANDLE_BASE + image_count() as usize) {
        dl_err().clear();
        0
    } else {
        -1
    }
}

#[unsafe(no_mangle)]
extern "C" fn dlerror() -> *mut c_char {
    dl_err().take() as *mut c_char
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dladdr(addr: *const c_void, info: *mut DlInfo) -> i32 {
    let target = addr as usize;
    let n = image_count();
    for i in 0..n {
        let Some(im) = image(i) else { continue };
        let header = im.header as *const u8;
        let slide = im.slide as isize;
        // SAFETY: loaded image from dyld's verified table.
        if !unsafe { dyld_rt::image_contains(header, slide, target) } {
            continue;
        }
        // SAFETY: caller provides writable `Dl_info` when returning nonzero.
        unsafe {
            if !info.is_null() {
                let mut out = DlInfo::empty();
                out.dli_fname = _dyld_get_image_name(i) as *const u8;
                out.dli_fbase = header as *const c_void;
                if let Some(hit) = dyld_rt::find_address(header, slide, target) {
                    out.dli_sname = hit.name;
                    out.dli_saddr = hit.addr as *const c_void;
                }
                info.write(out);
            }
        }
        return 1;
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn _tlv_atexit(dtor: Option<unsafe extern "C" fn(*mut c_void)>, arg: *mut c_void) {
    // SAFETY: single-threaded v0.
    unsafe {
        let count = TLV_DTOR_COUNT.get();
        if *count < MAX_TLV_ATEXIT {
            TLV_DTORS.get()[*count] = TlvDtor { dtor, arg };
            *count += 1;
        }
    }
}

/// Lazy binding: Poly's dyld binds every lazy pointer at load.
#[unsafe(export_name = "\u{1}dyld_stub_binder")]
extern "C" fn dyld_stub_binder() {
    crate::die(b"poly libSystem: dyld_stub_binder called (lazy pointers are bound at load)\n")
}

/// Thread-local variables: Poly's dyld gives every descriptor its own thunk.
#[unsafe(no_mangle)]
extern "C" fn _tlv_bootstrap() {
    crate::die(b"poly libSystem: _tlv_bootstrap called (dyld sets every thread-local thunk)\n")
}
