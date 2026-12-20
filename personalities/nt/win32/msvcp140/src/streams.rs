//! `std::ios_base`, `std::basic_ios<char>`, `std::basic_ostream<char>`,
//! `std::basic_istream<char>`, `std::basic_iostream<char>`, `std::ios_base::Init`,
//! `std::_Init_locks`, `std::cin`/`cout`/`cerr`/`clog`, `std::setw`, and `std::setprecision`
//! (`??0ios_base@std@@IEAA@XZ.yaml`, `??0?$basic_ios@DU...@Z.yaml`,
//! `??0?$basic_ostream@DU...@Z.yaml`, `??0?$basic_istream@DU...@Z.yaml`,
//! `?cout@std@@3V?$basic_ostream@DU...@1@A.yaml`).

use crate::exceptions::{free, malloc, poly_msvcp_try_catch, rethrow_current, throw_ios_failure, uncaught_exceptions};
use crate::facets::{
    self, IstreambufIterator, OstreambufIterator, ctype_is_char, ctype_narrow_char, ctype_widen_char, resolve_ctype,
    resolve_num_get, resolve_num_put,
};
use crate::locale::{Locale, assign_locale, copy_locale_into, delete_heap_locale, new_heap_global_locale};
use crate::streambuf::{
    BasicStreambuf, Fpos, StaticStdioBuf, streambuf_in_avail, streambuf_pubimbue, streambuf_pubseekoff,
    streambuf_pubseekpos, streambuf_pubsync, streambuf_sbumpc, streambuf_sgetc, streambuf_sgetn, streambuf_sputbackc,
    streambuf_sputc, streambuf_sputn, streambuf_sungetc,
};
use crate::threads;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use poly_msvcp::ctype;
use poly_msvcp::ios::{self, event, fmtflags, iostate, openmode, seekdir};

// ----- iword/pword & callback nodes --------------------------------------------------------

/// `ios_base::_Iosarray` node (24 bytes: next 0, index 8, lo 12, vp 16).
#[repr(C)]
pub struct IosArray {
    pub next: *mut IosArray,
    pub index: i32,
    pub lo: i32,
    pub vp: *mut u8,
}

/// `ios_base::event_callback` (`void (*)(event, ios_base&, int)`).
pub type EventCallback = unsafe extern "C" fn(i32, *mut IosBase, i32);

/// `ios_base::_Fnarray` node (24 bytes: next 0, index 8, func 16).
#[repr(C)]
pub struct FnArray {
    pub next: *mut FnArray,
    pub index: i32,
    pub func: Option<EventCallback>,
}

/// 1-slot virtual table of `std::ios_base` and `std::basic_ios<char>`.
#[repr(C)]
pub struct IosBaseVtable {
    pub dtor: unsafe extern "C" fn(*mut IosBase, u32) -> *mut IosBase,
}

// SAFETY: read-only function pointer table.
unsafe impl Sync for IosBaseVtable {}

// ----- std::ios_base (72 bytes) ------------------------------------------------------------

/// `std::ios_base` (72 bytes, exact x64 layout from `??0ios_base@std@@IEAA@XZ.yaml`).
#[repr(C)]
pub struct IosBase {
    pub vptr: *const IosBaseVtable,
    pub stdstr: usize,
    pub mystate: i32,
    pub except: i32,
    pub fmtfl: i32,
    pub _pad: i32,
    pub prec: i64,
    pub wide: i64,
    pub arr: *mut IosArray,
    pub calls: *mut FnArray,
    pub ploc: *mut Locale,
}

const _: () = assert!(core::mem::size_of::<IosBase>() == ios::sizes::IOS_BASE);
const _: () = assert!(core::mem::offset_of!(IosBase, stdstr) == 8);
const _: () = assert!(core::mem::offset_of!(IosBase, mystate) == 16);
const _: () = assert!(core::mem::offset_of!(IosBase, except) == 20);
const _: () = assert!(core::mem::offset_of!(IosBase, fmtfl) == 24);
const _: () = assert!(core::mem::offset_of!(IosBase, prec) == 32);
const _: () = assert!(core::mem::offset_of!(IosBase, wide) == 40);
const _: () = assert!(core::mem::offset_of!(IosBase, arr) == 48);
const _: () = assert!(core::mem::offset_of!(IosBase, calls) == 56);
const _: () = assert!(core::mem::offset_of!(IosBase, ploc) == 64);

#[unsafe(export_name = "?_Index@ios_base@std@@0HA")]
pub static IOS_INDEX: AtomicI32 = AtomicI32::new(0);

#[unsafe(export_name = "?_Sync@ios_base@std@@0_NA")]
pub static IOS_SYNC: AtomicBool = AtomicBool::new(true);

static STDSTR_NEXT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn ios_base_deleting_dtor(this: *mut IosBase, flags: u32) -> *mut IosBase {
    // SAFETY: valid `IosBase`.
    unsafe {
        ios_base_dtor(this);
        if flags & 1 != 0 {
            free(this.cast());
        }
    }
    this
}

#[unsafe(export_name = "??_7ios_base@std@@6B@")]
pub static IOS_BASE_VTABLE: IosBaseVtable = IosBaseVtable { dtor: ios_base_deleting_dtor };

#[unsafe(export_name = "??0ios_base@std@@IEAA@XZ")]
pub unsafe extern "C" fn ios_base_ctor(this: *mut IosBase) -> *mut IosBase {
    // SAFETY: caller's 72-byte `IosBase` storage.
    unsafe {
        this.write(IosBase {
            vptr: &IOS_BASE_VTABLE,
            stdstr: 0,
            mystate: 0,
            except: 0,
            fmtfl: 0,
            _pad: 0,
            prec: 0,
            wide: 0,
            arr: core::ptr::null_mut(),
            calls: core::ptr::null_mut(),
            ploc: core::ptr::null_mut(),
        });
    }
    this
}

#[unsafe(export_name = "?_Init@ios_base@std@@IEAAXXZ")]
pub unsafe extern "C" fn ios_base_init(this: *mut IosBase) {
    // SAFETY: valid `IosBase`.
    unsafe {
        (*this).ploc = new_heap_global_locale();
        (*this).stdstr = 0;
        (*this).except = 0;
        (*this).fmtfl = fmtflags::DEFAULT;
        (*this).prec = 6;
        (*this).wide = 0;
        (*this).arr = core::ptr::null_mut();
        (*this).calls = core::ptr::null_mut();
        ios_base_clear_reraise(this, iostate::GOODBIT, false);
    }
}

#[unsafe(export_name = "?_Callfns@ios_base@std@@AEAAXW4event@12@@Z")]
pub unsafe extern "C" fn ios_base_callfns(this: *mut IosBase, ev: i32) {
    // SAFETY: walk `_Calls` linked list from the front.
    unsafe {
        let mut cur = (*this).calls;
        while !cur.is_null() {
            let next = (*cur).next;
            if let Some(f) = (*cur).func {
                f(ev, this, (*cur).index);
            }
            cur = next;
        }
    }
}

#[unsafe(export_name = "?_Tidy@ios_base@std@@AEAAXXZ")]
pub unsafe extern "C" fn ios_base_tidy(this: *mut IosBase) {
    // SAFETY: fire `erase_event` callbacks, free `_Arr` and `_Calls` lists.
    unsafe {
        ios_base_callfns(this, event::ERASE_EVENT);
        let mut a = (*this).arr;
        while !a.is_null() {
            let next = (*a).next;
            free(a.cast());
            a = next;
        }
        (*this).arr = core::ptr::null_mut();
        let mut c = (*this).calls;
        while !c.is_null() {
            let next = (*c).next;
            free(c.cast());
            c = next;
        }
        (*this).calls = core::ptr::null_mut();
    }
}

#[unsafe(export_name = "?_Ios_base_dtor@ios_base@std@@CAXPEAV12@@Z")]
pub unsafe extern "C" fn ios_base_static_dtor(this: *mut IosBase) {
    // SAFETY: tidy callbacks/arrays and delete `_Ploc`.
    unsafe {
        ios_base_tidy(this);
        delete_heap_locale((*this).ploc);
        (*this).ploc = core::ptr::null_mut();
    }
}

#[unsafe(export_name = "??1ios_base@std@@UEAA@XZ")]
pub unsafe extern "C" fn ios_base_dtor(this: *mut IosBase) {
    // SAFETY: delegates to `_Ios_base_dtor`.
    unsafe { ios_base_static_dtor(this) };
}

#[unsafe(export_name = "?_Addstd@ios_base@std@@SAXPEAV12@@Z")]
pub unsafe extern "C" fn ios_base_addstd(this: *mut IosBase) {
    if !this.is_null() {
        let idx = STDSTR_NEXT.fetch_add(1, Ordering::AcqRel) + 1;
        // SAFETY: valid `IosBase`.
        unsafe { (*this).stdstr = idx };
    }
}

#[unsafe(export_name = "?rdstate@ios_base@std@@QEBAHXZ")]
pub unsafe extern "C" fn ios_base_rdstate(this: *const IosBase) -> i32 {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).mystate }
}

#[unsafe(export_name = "?good@ios_base@std@@QEBA_NXZ")]
pub unsafe extern "C" fn ios_base_good(this: *const IosBase) -> bool {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).mystate == iostate::GOODBIT }
}

#[unsafe(export_name = "?eof@ios_base@std@@QEBA_NXZ")]
pub unsafe extern "C" fn ios_base_eof(this: *const IosBase) -> bool {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).mystate & iostate::EOFBIT != 0 }
}

#[unsafe(export_name = "?fail@ios_base@std@@QEBA_NXZ")]
pub unsafe extern "C" fn ios_base_fail(this: *const IosBase) -> bool {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).mystate & (iostate::FAILBIT | iostate::BADBIT) != 0 }
}

#[unsafe(export_name = "?bad@ios_base@std@@QEBA_NXZ")]
pub unsafe extern "C" fn ios_base_bad(this: *const IosBase) -> bool {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).mystate & iostate::BADBIT != 0 }
}

#[unsafe(export_name = "??Bios_base@std@@QEBA_NXZ")]
pub unsafe extern "C" fn ios_base_op_bool(this: *const IosBase) -> bool {
    // SAFETY: valid `IosBase`.
    !unsafe { ios_base_fail(this) }
}

#[unsafe(export_name = "??7ios_base@std@@QEBA_NXZ")]
pub unsafe extern "C" fn ios_base_op_not(this: *const IosBase) -> bool {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_fail(this) }
}

#[unsafe(export_name = "?clear@ios_base@std@@QEAAXH_N@Z")]
pub unsafe extern "C" fn ios_base_clear_reraise(this: *mut IosBase, state: i32, reraise: bool) {
    // SAFETY: valid `IosBase`.
    let (masked, triggered) = unsafe {
        let m = state & iostate::MASK;
        (*this).mystate = m;
        (m, m & (*this).except)
    };
    let _ = masked;
    if triggered != 0 {
        if reraise {
            // SAFETY: rethrows the active exception in `vcruntime140`.
            unsafe { rethrow_current() };
        }
        // SAFETY: throws `std::ios_base::failure`.
        unsafe { throw_ios_failure(triggered) };
    }
}

#[unsafe(export_name = "?clear@ios_base@std@@QEAAXH@Z")]
pub unsafe extern "C" fn ios_base_clear_i(this: *mut IosBase, state: i32) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_clear_reraise(this, state, false) };
}

#[unsafe(export_name = "?clear@ios_base@std@@QEAAXI@Z")]
pub unsafe extern "C" fn ios_base_clear_u(this: *mut IosBase, state: u32) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_clear_reraise(this, state as i32, false) };
}

#[unsafe(export_name = "?setstate@ios_base@std@@QEAAXH_N@Z")]
pub unsafe extern "C" fn ios_base_setstate_reraise(this: *mut IosBase, state: i32, reraise: bool) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_clear_reraise(this, (*this).mystate | state, reraise) };
}

#[unsafe(export_name = "?setstate@ios_base@std@@QEAAXH@Z")]
pub unsafe extern "C" fn ios_base_setstate_i(this: *mut IosBase, state: i32) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_setstate_reraise(this, state, false) };
}

#[unsafe(export_name = "?setstate@ios_base@std@@QEAAXI@Z")]
pub unsafe extern "C" fn ios_base_setstate_u(this: *mut IosBase, state: u32) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_setstate_reraise(this, state as i32, false) };
}

#[unsafe(export_name = "?exceptions@ios_base@std@@QEBAHXZ")]
pub unsafe extern "C" fn ios_base_exceptions_get(this: *const IosBase) -> i32 {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).except }
}

#[unsafe(export_name = "?exceptions@ios_base@std@@QEAAXH@Z")]
pub unsafe extern "C" fn ios_base_exceptions_set_i(this: *mut IosBase, mask: i32) {
    // SAFETY: store masked exception mask, then re-evaluate current state.
    unsafe {
        (*this).except = mask & iostate::MASK;
        ios_base_clear_reraise(this, (*this).mystate, false);
    }
}

#[unsafe(export_name = "?exceptions@ios_base@std@@QEAAXI@Z")]
pub unsafe extern "C" fn ios_base_exceptions_set_u(this: *mut IosBase, mask: u32) {
    // SAFETY: delegates to `ios_base_exceptions_set_i`.
    unsafe { ios_base_exceptions_set_i(this, mask as i32) };
}

#[unsafe(export_name = "?flags@ios_base@std@@QEBAHXZ")]
pub unsafe extern "C" fn ios_base_flags_get(this: *const IosBase) -> i32 {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).fmtfl }
}

#[unsafe(export_name = "?flags@ios_base@std@@QEAAHH@Z")]
pub unsafe extern "C" fn ios_base_flags_set(this: *mut IosBase, f: i32) -> i32 {
    // SAFETY: valid `IosBase`.
    unsafe {
        let old = (*this).fmtfl;
        (*this).fmtfl = f & fmtflags::MASK;
        old
    }
}

#[unsafe(export_name = "?setf@ios_base@std@@QEAAHH@Z")]
pub unsafe extern "C" fn ios_base_setf1(this: *mut IosBase, f: i32) -> i32 {
    // SAFETY: valid `IosBase`.
    unsafe {
        let old = (*this).fmtfl;
        (*this).fmtfl = (old | f) & fmtflags::MASK;
        old
    }
}

#[unsafe(export_name = "?setf@ios_base@std@@QEAAHHH@Z")]
pub unsafe extern "C" fn ios_base_setf2(this: *mut IosBase, f: i32, mask: i32) -> i32 {
    // SAFETY: valid `IosBase`.
    unsafe {
        let old = (*this).fmtfl;
        (*this).fmtfl = ((old & !mask) | (f & mask)) & fmtflags::MASK;
        old
    }
}

#[unsafe(export_name = "?unsetf@ios_base@std@@QEAAXH@Z")]
pub unsafe extern "C" fn ios_base_unsetf(this: *mut IosBase, mask: i32) {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).fmtfl &= !mask };
}

#[unsafe(export_name = "?precision@ios_base@std@@QEBA_JXZ")]
pub unsafe extern "C" fn ios_base_precision_get(this: *const IosBase) -> i64 {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).prec }
}

#[unsafe(export_name = "?precision@ios_base@std@@QEAA_J_J@Z")]
pub unsafe extern "C" fn ios_base_precision_set(this: *mut IosBase, p: i64) -> i64 {
    // SAFETY: valid `IosBase`.
    unsafe {
        let old = (*this).prec;
        (*this).prec = p;
        old
    }
}

#[unsafe(export_name = "?width@ios_base@std@@QEBA_JXZ")]
pub unsafe extern "C" fn ios_base_width_get(this: *const IosBase) -> i64 {
    // SAFETY: valid `IosBase`.
    unsafe { (*this).wide }
}

#[unsafe(export_name = "?width@ios_base@std@@QEAA_J_J@Z")]
pub unsafe extern "C" fn ios_base_width_set(this: *mut IosBase, w: i64) -> i64 {
    // SAFETY: valid `IosBase`.
    unsafe {
        let old = (*this).wide;
        (*this).wide = w;
        old
    }
}

#[unsafe(export_name = "?getloc@ios_base@std@@QEBA?AVlocale@2@XZ")]
pub unsafe extern "C" fn ios_base_getloc(this: *const IosBase, out: *mut Locale) -> *mut Locale {
    // SAFETY: valid `IosBase` and sret `out`.
    unsafe { copy_locale_into(out, (*this).ploc) }
}

#[unsafe(export_name = "?imbue@ios_base@std@@QEAA?AVlocale@2@AEBV32@@Z")]
pub unsafe extern "C" fn ios_base_imbue(this: *mut IosBase, out: *mut Locale, new_loc: *const Locale) -> *mut Locale {
    // SAFETY: save old locale, store new locale, invoke `imbue_event` callbacks.
    unsafe {
        copy_locale_into(out, (*this).ploc);
        assign_locale((*this).ploc, new_loc);
        ios_base_callfns(this, event::IMBUE_EVENT);
    }
    out
}

#[unsafe(export_name = "?xalloc@ios_base@std@@SAHXZ")]
pub extern "C" fn ios_base_xalloc() -> i32 {
    threads::lockit_ctor_kind(0);
    let idx = IOS_INDEX.fetch_add(1, Ordering::AcqRel);
    threads::lockit_dtor_kind(0);
    idx
}

#[unsafe(export_name = "?_Findarr@ios_base@std@@AEAAAEAU_Iosarray@12@H@Z")]
pub unsafe extern "C" fn ios_base_findarr(this: *mut IosBase, idx: i32) -> *mut IosArray {
    // SAFETY: walk `_Arr` list; reuse an empty node or allocate a new one at the front.
    unsafe {
        let mut free_node: *mut IosArray = core::ptr::null_mut();
        let mut cur = (*this).arr;
        while !cur.is_null() {
            if (*cur).index == idx {
                return cur;
            }
            if free_node.is_null() && (*cur).lo == 0 && (*cur).vp.is_null() {
                free_node = cur;
            }
            cur = (*cur).next;
        }
        if !free_node.is_null() {
            (*free_node).index = idx;
            return free_node;
        }
        let node = malloc(core::mem::size_of::<IosArray>()).cast::<IosArray>();
        if !node.is_null() {
            node.write(IosArray { next: (*this).arr, index: idx, lo: 0, vp: core::ptr::null_mut() });
            (*this).arr = node;
        }
        node
    }
}

#[unsafe(export_name = "?iword@ios_base@std@@QEAAAEAJH@Z")]
pub unsafe extern "C" fn ios_base_iword(this: *mut IosBase, idx: i32) -> *mut i32 {
    // SAFETY: valid `IosArray` node.
    unsafe { &raw mut (*ios_base_findarr(this, idx)).lo }
}

#[unsafe(export_name = "?pword@ios_base@std@@QEAAAEAPEAXH@Z")]
pub unsafe extern "C" fn ios_base_pword(this: *mut IosBase, idx: i32) -> *mut *mut u8 {
    // SAFETY: valid `IosArray` node.
    unsafe { &raw mut (*ios_base_findarr(this, idx)).vp }
}

#[unsafe(export_name = "?register_callback@ios_base@std@@QEAAXP6AXW4event@12@AEAV12@H@ZH@Z")]
pub unsafe extern "C" fn ios_base_register_callback(this: *mut IosBase, func: Option<EventCallback>, idx: i32) {
    // SAFETY: prepend callback node to `_Calls`.
    unsafe {
        let node = malloc(core::mem::size_of::<FnArray>()).cast::<FnArray>();
        if !node.is_null() {
            node.write(FnArray { next: (*this).calls, index: idx, func });
            (*this).calls = node;
        }
    }
}

#[unsafe(export_name = "?copyfmt@ios_base@std@@QEAAAEAV12@AEBV12@@Z")]
pub unsafe extern "C" fn ios_base_copyfmt(this: *mut IosBase, other: *const IosBase) -> *mut IosBase {
    if core::ptr::eq(this, other) {
        return this;
    }
    // SAFETY: valid `IosBase` objects; follows `??0ios_base@std@@IEAA@XZ.yaml` `callbacks` rule.
    unsafe {
        ios_base_tidy(this);
        (*this).fmtfl = (*other).fmtfl;
        (*this).prec = (*other).prec;
        (*this).wide = (*other).wide;
        if !(*this).ploc.is_null() && !(*other).ploc.is_null() {
            assign_locale((*this).ploc, (*other).ploc);
        }
        // Copy non-zero iword/pword entries.
        let mut a = (*other).arr;
        while !a.is_null() {
            if (*a).lo != 0 || !(*a).vp.is_null() {
                let dst = ios_base_findarr(this, (*a).index);
                if !dst.is_null() {
                    (*dst).lo = (*a).lo;
                    (*dst).vp = (*a).vp;
                }
            }
            a = (*a).next;
        }
        // Re-register source callbacks from front (reverses order as observed).
        let mut c = (*other).calls;
        while !c.is_null() {
            ios_base_register_callback(this, (*c).func, (*c).index);
            c = (*c).next;
        }
        ios_base_callfns(this, event::COPYFMT_EVENT);
        ios_base_exceptions_set_i(this, (*other).except);
    }
    this
}

#[unsafe(export_name = "?swap@ios_base@std@@QEAAXAEAV12@@Z")]
pub unsafe extern "C" fn ios_base_swap(this: *mut IosBase, other: *mut IosBase) {
    if core::ptr::eq(this, other) {
        return;
    }
    // SAFETY: exchange all fields except `vptr` and `_Stdstr`.
    unsafe {
        core::mem::swap(&mut (*this).mystate, &mut (*other).mystate);
        core::mem::swap(&mut (*this).except, &mut (*other).except);
        core::mem::swap(&mut (*this).fmtfl, &mut (*other).fmtfl);
        core::mem::swap(&mut (*this).prec, &mut (*other).prec);
        core::mem::swap(&mut (*this).wide, &mut (*other).wide);
        core::mem::swap(&mut (*this).arr, &mut (*other).arr);
        core::mem::swap(&mut (*this).calls, &mut (*other).calls);
        core::mem::swap(&mut (*this).ploc, &mut (*other).ploc);
    }
}

#[unsafe(export_name = "?sync_with_stdio@ios_base@std@@SA_N_N@Z")]
pub extern "C" fn ios_base_sync_with_stdio(sync: bool) -> bool {
    IOS_SYNC.swap(sync, Ordering::AcqRel)
}

// ----- std::basic_ios<char> (96 bytes) -----------------------------------------------------

/// `std::basic_ios<char>` (96 bytes: `ios_base` 72B at 0, `_Mystrbuf` 72, `_Tiestr` 80, `_Fillch` 88).
#[repr(C)]
pub struct BasicIos {
    pub base: IosBase,
    pub mystrbuf: *mut BasicStreambuf,
    pub tiestr: *mut BasicOstream,
    pub fillch: u8,
}

const _: () = assert!(core::mem::size_of::<BasicIos>() == ios::sizes::BASIC_IOS);
const _: () = assert!(core::mem::offset_of!(BasicIos, mystrbuf) == 72);
const _: () = assert!(core::mem::offset_of!(BasicIos, tiestr) == 80);
const _: () = assert!(core::mem::offset_of!(BasicIos, fillch) == 88);

unsafe extern "C" fn basic_ios_deleting_dtor(this: *mut IosBase, flags: u32) -> *mut IosBase {
    // SAFETY: valid `BasicIos`.
    unsafe {
        basic_ios_dtor(this.cast());
        if flags & 1 != 0 {
            free(this.cast());
        }
    }
    this
}

#[unsafe(export_name = "??_7?$basic_ios@DU?$char_traits@D@std@@@std@@6B@")]
pub static BASIC_IOS_VTABLE: IosBaseVtable = IosBaseVtable { dtor: basic_ios_deleting_dtor };

#[unsafe(export_name = "??0?$basic_ios@DU?$char_traits@D@std@@@std@@IEAA@XZ")]
pub unsafe extern "C" fn basic_ios_ctor_default(this: *mut BasicIos) -> *mut BasicIos {
    // SAFETY: caller's 96-byte `BasicIos`.
    unsafe {
        ios_base_ctor(&raw mut (*this).base);
        (*this).base.vptr = &BASIC_IOS_VTABLE;
        (*this).mystrbuf = core::ptr::null_mut();
        (*this).tiestr = core::ptr::null_mut();
        (*this).fillch = 0;
    }
    this
}

#[unsafe(export_name = "??0?$basic_ios@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@@Z")]
pub unsafe extern "C" fn basic_ios_ctor_sb(this: *mut BasicIos, sb: *mut BasicStreambuf) -> *mut BasicIos {
    // SAFETY: caller's 96-byte `BasicIos`.
    unsafe {
        basic_ios_ctor_default(this);
        basic_ios_init(this, sb, false);
    }
    this
}

#[unsafe(export_name = "??1?$basic_ios@DU?$char_traits@D@std@@@std@@UEAA@XZ")]
pub unsafe extern "C" fn basic_ios_dtor(this: *mut BasicIos) {
    // SAFETY: valid `BasicIos`.
    unsafe { ios_base_dtor(&raw mut (*this).base) };
}

#[unsafe(export_name = "?init@?$basic_ios@DU?$char_traits@D@std@@@std@@IEAAXPEAV?$basic_streambuf@DU?$char_traits@D@std@@@2@_N@Z")]
pub unsafe extern "C" fn basic_ios_init(this: *mut BasicIos, sb: *mut BasicStreambuf, isstd: bool) {
    // SAFETY: valid `BasicIos`.
    unsafe {
        ios_base_init(&raw mut (*this).base);
        (*this).mystrbuf = sb;
        (*this).tiestr = core::ptr::null_mut();
        (*this).fillch = basic_ios_widen(this, b' ');
        if sb.is_null() {
            ios_base_setstate_reraise(&raw mut (*this).base, iostate::BADBIT, false);
        }
        if isstd {
            ios_base_addstd(&raw mut (*this).base);
        }
    }
}

#[unsafe(export_name = "?clear@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXH_N@Z")]
pub unsafe extern "C" fn basic_ios_clear_reraise(this: *mut BasicIos, state: i32, reraise: bool) {
    // SAFETY: valid `BasicIos`; missing buffer always forces `badbit`.
    unsafe {
        let s = if (*this).mystrbuf.is_null() { state | iostate::BADBIT } else { state };
        ios_base_clear_reraise(&raw mut (*this).base, s, reraise);
    }
}

#[unsafe(export_name = "?clear@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXI@Z")]
pub unsafe extern "C" fn basic_ios_clear_u(this: *mut BasicIos, state: u32) {
    // SAFETY: valid `BasicIos`.
    unsafe { basic_ios_clear_reraise(this, state as i32, false) };
}

#[unsafe(export_name = "?setstate@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXH_N@Z")]
pub unsafe extern "C" fn basic_ios_setstate_reraise(this: *mut BasicIos, state: i32, reraise: bool) {
    // SAFETY: valid `BasicIos`.
    unsafe { basic_ios_clear_reraise(this, (*this).base.mystate | state, reraise) };
}

#[unsafe(export_name = "?setstate@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXI@Z")]
pub unsafe extern "C" fn basic_ios_setstate_u(this: *mut BasicIos, state: u32) {
    // SAFETY: valid `BasicIos`.
    unsafe { basic_ios_setstate_reraise(this, state as i32, false) };
}

#[unsafe(export_name = "?rdbuf@?$basic_ios@DU?$char_traits@D@std@@@std@@QEBAPEAV?$basic_streambuf@DU?$char_traits@D@std@@@2@XZ")]
pub unsafe extern "C" fn basic_ios_rdbuf_get(this: *const BasicIos) -> *mut BasicStreambuf {
    // SAFETY: valid `BasicIos`.
    unsafe { (*this).mystrbuf }
}

#[unsafe(export_name = "?rdbuf@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAPEAV?$basic_streambuf@DU?$char_traits@D@std@@@2@PEAV32@@Z")]
pub unsafe extern "C" fn basic_ios_rdbuf_set(this: *mut BasicIos, sb: *mut BasicStreambuf) -> *mut BasicStreambuf {
    // SAFETY: store new buffer, call `clear(goodbit)` (sets `badbit` if null), return old buffer.
    unsafe {
        let old = (*this).mystrbuf;
        (*this).mystrbuf = sb;
        basic_ios_clear_reraise(this, iostate::GOODBIT, false);
        old
    }
}

#[unsafe(export_name = "?set_rdbuf@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXPEAV?$basic_streambuf@DU?$char_traits@D@std@@@2@@Z")]
pub unsafe extern "C" fn basic_ios_set_rdbuf(this: *mut BasicIos, sb: *mut BasicStreambuf) {
    // SAFETY: stores pointer without changing `rdstate`.
    unsafe { (*this).mystrbuf = sb };
}

#[unsafe(export_name = "?tie@?$basic_ios@DU?$char_traits@D@std@@@std@@QEBAPEAV?$basic_ostream@DU?$char_traits@D@std@@@2@XZ")]
pub unsafe extern "C" fn basic_ios_tie_get(this: *const BasicIos) -> *mut BasicOstream {
    // SAFETY: valid `BasicIos`.
    unsafe { (*this).tiestr }
}

#[unsafe(export_name = "?tie@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAPEAV?$basic_ostream@DU?$char_traits@D@std@@@2@PEAV32@@Z")]
pub unsafe extern "C" fn basic_ios_tie_set(this: *mut BasicIos, tie: *mut BasicOstream) -> *mut BasicOstream {
    // SAFETY: valid `BasicIos`.
    unsafe {
        let old = (*this).tiestr;
        (*this).tiestr = tie;
        old
    }
}

#[unsafe(export_name = "?fill@?$basic_ios@DU?$char_traits@D@std@@@std@@QEBADXZ")]
pub unsafe extern "C" fn basic_ios_fill_get(this: *const BasicIos) -> u8 {
    // SAFETY: valid `BasicIos`.
    unsafe { (*this).fillch }
}

#[unsafe(export_name = "?fill@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAADD@Z")]
pub unsafe extern "C" fn basic_ios_fill_set(this: *mut BasicIos, ch: u8) -> u8 {
    // SAFETY: valid `BasicIos`.
    unsafe {
        let old = (*this).fillch;
        (*this).fillch = ch;
        old
    }
}

#[unsafe(export_name = "?widen@?$basic_ios@DU?$char_traits@D@std@@@std@@QEBADD@Z")]
pub unsafe extern "C" fn basic_ios_widen(this: *const BasicIos, ch: u8) -> u8 {
    // SAFETY: resolve `ctype<char>` from `this`'s locale and call `widen`.
    unsafe {
        let ct = resolve_ctype((*this).base.ploc);
        ctype_widen_char(ct, ch)
    }
}

#[unsafe(export_name = "?narrow@?$basic_ios@DU?$char_traits@D@std@@@std@@QEBADDD@Z")]
pub unsafe extern "C" fn basic_ios_narrow(this: *const BasicIos, ch: u8, dflt: u8) -> u8 {
    // SAFETY: resolve `ctype<char>` from `this`'s locale and call `narrow`.
    unsafe {
        let ct = resolve_ctype((*this).base.ploc);
        ctype_narrow_char(ct, ch, dflt)
    }
}

#[unsafe(export_name = "?imbue@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAA?AVlocale@2@AEBV32@@Z")]
pub unsafe extern "C" fn basic_ios_imbue(this: *mut BasicIos, out: *mut Locale, new_loc: *const Locale) -> *mut Locale {
    // SAFETY: `ios_base::imbue` + `rdbuf()->pubimbue(new_loc)` if buffer present.
    unsafe {
        ios_base_imbue(&raw mut (*this).base, out, new_loc);
        let sb = (*this).mystrbuf;
        if !sb.is_null() {
            let mut old_sb_loc = Locale { _pad: 0, ptr: core::ptr::null_mut() };
            streambuf_pubimbue(sb, &raw mut old_sb_loc, new_loc);
            if !old_sb_loc.ptr.is_null() {
                crate::locale::facet_v_decref_and_delete(old_sb_loc.ptr.cast());
            }
        }
    }
    out
}

#[unsafe(export_name = "?copyfmt@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAAEAV12@AEBV12@@Z")]
pub unsafe extern "C" fn basic_ios_copyfmt(this: *mut BasicIos, other: *const BasicIos) -> *mut BasicIos {
    if core::ptr::eq(this, other) {
        return this;
    }
    // SAFETY: copy tie and fill, then `ios_base::copyfmt`.
    unsafe {
        (*this).tiestr = (*other).tiestr;
        (*this).fillch = (*other).fillch;
        ios_base_copyfmt(&raw mut (*this).base, &raw const (*other).base);
    }
    this
}

#[unsafe(export_name = "?swap@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXAEAV12@@Z")]
pub unsafe extern "C" fn basic_ios_swap(this: *mut BasicIos, other: *mut BasicIos) {
    if core::ptr::eq(this, other) {
        return;
    }
    // SAFETY: swap `ios_base`, `fillch`, `tiestr` (never `mystrbuf`).
    unsafe {
        ios_base_swap(&raw mut (*this).base, &raw mut (*other).base);
        core::mem::swap(&mut (*this).fillch, &mut (*other).fillch);
        core::mem::swap(&mut (*this).tiestr, &mut (*other).tiestr);
    }
}

#[unsafe(export_name = "?move@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAXAEAV12@@Z")]
pub unsafe extern "C" fn basic_ios_move_lval(this: *mut BasicIos, other: *mut BasicIos) {
    if core::ptr::eq(this, other) {
        return;
    }
    // SAFETY: clear `mystrbuf` and `tiestr`, then swap with `other`.
    unsafe {
        (*this).mystrbuf = core::ptr::null_mut();
        (*this).tiestr = core::ptr::null_mut();
        basic_ios_swap(this, other);
    }
}

#[unsafe(export_name = "?move@?$basic_ios@DU?$char_traits@D@std@@@std@@QEAAX$$QEAV12@@Z")]
pub unsafe extern "C" fn basic_ios_move_rval(this: *mut BasicIos, other: *mut BasicIos) {
    // SAFETY: delegates to `basic_ios_move_lval`.
    unsafe { basic_ios_move_lval(this, other) };
}

// ----- std::basic_ostream<char> (112 bytes) ------------------------------------------------

/// `std::basic_ostream<char>` (112 bytes: vbptr 0, pad 8, vtordisp 12, `BasicIos` 16).
#[repr(C)]
pub struct BasicOstream {
    pub vbptr: *const [i32; 2],
    pub _pad: i32,
    pub vtordisp: i32,
    pub ios: BasicIos,
}

const _: () = assert!(core::mem::size_of::<BasicOstream>() == ios::sizes::BASIC_OSTREAM);
const _: () = assert!(core::mem::offset_of!(BasicOstream, ios) == 16);

static OSTREAM_VBTABLE: [i32; 2] = [0, 16];

/// Locate the `BasicIos` virtual base of any `BasicOstream` (including derived classes).
#[inline]
unsafe fn ostream_ios(this: *mut BasicOstream) -> *mut BasicIos {
    // SAFETY: read `vbtable[1]` offset to virtual base `basic_ios<char>`.
    unsafe {
        let off = (*(*this).vbptr)[1] as isize;
        this.cast::<u8>().offset(off).cast::<BasicIos>()
    }
}

unsafe extern "C" fn ostream_ios_deleting_dtor(ios_this: *mut IosBase, flags: u32) -> *mut IosBase {
    // SAFETY: `ios_this` is at `+16` inside a `BasicOstream`.
    unsafe {
        let whole = ios_this.cast::<u8>().sub(16).cast::<BasicOstream>();
        ostream_vbase_dtor(whole);
        if flags & 1 != 0 {
            free(whole.cast());
        }
    }
    ios_this
}

static OSTREAM_IOS_VTABLE: IosBaseVtable = IosBaseVtable { dtor: ostream_ios_deleting_dtor };

#[unsafe(export_name = "??0?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@_N@Z")]
pub unsafe extern "C" fn ostream_ctor_sb(
    this: *mut BasicOstream,
    sb: *mut BasicStreambuf,
    isstd: bool,
    init_vbase: i32,
) -> *mut BasicOstream {
    // SAFETY: caller's `BasicOstream` (or derived) storage.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &OSTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = ostream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &OSTREAM_IOS_VTABLE;
        }
        let ios = ostream_ios(this);
        basic_ios_init(ios, sb, isstd);
    }
    this
}

#[unsafe(export_name = "??0?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAA@W4_Uninitialized@1@_N@Z")]
pub unsafe extern "C" fn ostream_ctor_uninit(
    this: *mut BasicOstream,
    _uninit: i32,
    addstd: bool,
    init_vbase: i32,
) -> *mut BasicOstream {
    // SAFETY: caller's `BasicOstream` storage.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &OSTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = ostream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &OSTREAM_IOS_VTABLE;
        }
        if addstd {
            ios_base_addstd(ostream_ios(this).cast());
        }
    }
    this
}

#[unsafe(export_name = "??0?$basic_ostream@DU?$char_traits@D@std@@@std@@IEAA@$$QEAV01@@Z")]
pub unsafe extern "C" fn ostream_ctor_move(
    this: *mut BasicOstream,
    other: *mut BasicOstream,
    init_vbase: i32,
) -> *mut BasicOstream {
    // SAFETY: move-construct `basic_ostream`.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &OSTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = ostream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &OSTREAM_IOS_VTABLE;
        }
        let ios = ostream_ios(this);
        basic_ios_init(ios, core::ptr::null_mut(), false);
        basic_ios_move_rval(ios, ostream_ios(other));
    }
    this
}

#[unsafe(export_name = "??1?$basic_ostream@DU?$char_traits@D@std@@@std@@UEAA@XZ")]
pub extern "C" fn ostream_dtor(_this: *mut BasicOstream) {}

#[unsafe(export_name = "??_D?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn ostream_vbase_dtor(this: *mut BasicOstream) {
    // SAFETY: destroys stream part then virtual base `basic_ios`.
    unsafe {
        ostream_dtor(this);
        basic_ios_dtor(ostream_ios(this));
    }
}

#[unsafe(export_name = "??4?$basic_ostream@DU?$char_traits@D@std@@@std@@IEAAAEAV01@$$QEAV01@@Z")]
pub unsafe extern "C" fn ostream_assign_move(this: *mut BasicOstream, other: *mut BasicOstream) -> *mut BasicOstream {
    // SAFETY: swaps `basic_ios`.
    unsafe { ostream_swap(this, other) };
    this
}

#[unsafe(export_name = "?swap@?$basic_ostream@DU?$char_traits@D@std@@@std@@IEAAXAEAV12@@Z")]
pub unsafe extern "C" fn ostream_swap(this: *mut BasicOstream, other: *mut BasicOstream) {
    // SAFETY: swaps `basic_ios`.
    unsafe { basic_ios_swap(ostream_ios(this), ostream_ios(other)) };
}

/// Sentry helper for `basic_ostream`: locks buffer, flushes tie if good, returns `ok`.
unsafe fn ostream_sentry_enter(this: *mut BasicOstream) -> (*mut BasicIos, *mut BasicStreambuf, bool) {
    // SAFETY: valid `BasicOstream`.
    unsafe {
        let ios = ostream_ios(this);
        let sb = (*ios).mystrbuf;
        if !sb.is_null() {
            ((*(*sb).vptr).lock)(sb);
        }
        if ios_base_good(&raw const (*ios).base) {
            let tie = (*ios).tiestr;
            if !tie.is_null() && !core::ptr::eq(tie, this) {
                ostream_flush(tie);
            }
        }
        let ok = ios_base_good(&raw const (*ios).base);
        (ios, sb, ok)
    }
}

unsafe fn ostream_sentry_exit(this: *mut BasicOstream, sb: *mut BasicStreambuf) {
    // SAFETY: call `_Osfx` when no exception is active, then unlock buffer.
    unsafe {
        if uncaught_exceptions() == 0 {
            ostream_osfx(this);
        }
        if !sb.is_null() {
            ((*(*sb).vptr).unlock)(sb);
        }
    }
}

/// Run a closure inside `poly_msvcp_try_catch`; on any C++ exception from the buffer, sets
/// `badbit` (and rethrows original exception if `badbit` is in the exception mask).
unsafe fn run_catching_badbit<F: FnOnce()>(ios: *mut BasicIos, f: F) {
    struct Ctx<F> {
        ios: *mut BasicIos,
        f: Option<F>,
    }
    unsafe extern "C" fn body<F: FnOnce()>(raw: *mut u8) {
        // SAFETY: `raw` is `&mut Ctx<F>`.
        let ctx = unsafe { &mut *raw.cast::<Ctx<F>>() };
        if let Some(f) = ctx.f.take() {
            f();
        }
    }
    unsafe extern "C" fn on_catch<F>(raw: *mut u8) {
        // SAFETY: `raw` is `&mut Ctx<F>`; `clear(..., true)` rethrows original exception if masked.
        unsafe {
            let ios = (*raw.cast::<Ctx<F>>()).ios;
            basic_ios_setstate_reraise(ios, iostate::BADBIT, true);
        }
    }
    let mut ctx = Ctx { ios, f: Some(f) };
    // SAFETY: FH3 try/catch trampoline.
    unsafe { poly_msvcp_try_catch(body::<F>, (&raw mut ctx).cast(), on_catch::<F>) };
}

/// Run a closure swallowing any C++ exception (`_Osfx`).
unsafe fn run_swallowing<F: FnOnce()>(f: F) {
    struct Ctx<F> {
        f: Option<F>,
    }
    unsafe extern "C" fn body<F: FnOnce()>(raw: *mut u8) {
        // SAFETY: `raw` is `&mut Ctx<F>`.
        let ctx = unsafe { &mut *raw.cast::<Ctx<F>>() };
        if let Some(f) = ctx.f.take() {
            f();
        }
    }
    unsafe extern "C" fn swallow(_raw: *mut u8) {}
    let mut ctx = Ctx { f: Some(f) };
    // SAFETY: FH3 try/catch trampoline.
    unsafe { poly_msvcp_try_catch(body::<F>, (&raw mut ctx).cast(), swallow) };
}

#[unsafe(export_name = "?_Osfx@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn ostream_osfx(this: *mut BasicOstream) {
    // SAFETY: if good & unitbuf, sync and swallow any exception.
    unsafe {
        let ios = ostream_ios(this);
        if ios_base_good(&raw const (*ios).base) && ((*ios).base.fmtfl & fmtflags::UNITBUF != 0) {
            let sb = (*ios).mystrbuf;
            if !sb.is_null() {
                run_swallowing(|| {
                    if streambuf_pubsync(sb) == -1 {
                        basic_ios_setstate_reraise(ios, iostate::BADBIT, false);
                    }
                });
            }
        }
    }
}

#[unsafe(export_name = "?osfx@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn ostream_osfx_compat(this: *mut BasicOstream) {
    // SAFETY: alias for `_Osfx`.
    unsafe { ostream_osfx(this) };
}

#[unsafe(export_name = "?opfx@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAA_NXZ")]
pub unsafe extern "C" fn ostream_opfx(this: *mut BasicOstream) -> bool {
    // SAFETY: flush tie if good, return `good()`.
    unsafe {
        let ios = ostream_ios(this);
        if ios_base_good(&raw const (*ios).base) {
            let tie = (*ios).tiestr;
            if !tie.is_null() && !core::ptr::eq(tie, this) {
                ostream_flush(tie);
            }
        }
        ios_base_good(&raw const (*ios).base)
    }
}

#[unsafe(export_name = "?flush@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@XZ")]
pub unsafe extern "C" fn ostream_flush(this: *mut BasicOstream) -> *mut BasicOstream {
    // SAFETY: if buffer present and stream good, call `pubsync()`; `-1` sets `badbit`.
    unsafe {
        let ios = ostream_ios(this);
        let sb = (*ios).mystrbuf;
        if !sb.is_null() && ios_base_good(&raw const (*ios).base) {
            let mut failed = false;
            run_catching_badbit(ios, || {
                if streambuf_pubsync(sb) == -1 {
                    failed = true;
                }
            });
            if failed {
                basic_ios_setstate_reraise(ios, iostate::BADBIT, false);
            }
        }
    }
    this
}

#[unsafe(export_name = "?put@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@D@Z")]
pub unsafe extern "C" fn ostream_put(this: *mut BasicOstream, ch: u8) -> *mut BasicOstream {
    // SAFETY: sentry + `sputc` + error handling.
    unsafe {
        let (ios, sb, ok) = ostream_sentry_enter(this);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            run_catching_badbit(ios, || {
                if streambuf_sputc(sb, ch) == -1 {
                    state |= iostate::BADBIT;
                }
            });
        } else {
            state |= iostate::BADBIT;
        }
        ostream_sentry_exit(this, sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?write@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEBD_J@Z")]
pub unsafe extern "C" fn ostream_write(this: *mut BasicOstream, s: *const u8, count: i64) -> *mut BasicOstream {
    // SAFETY: sentry + `sputn` (only when `count > 0`, matching `ostream_unformatted.cpp`).
    unsafe {
        let (ios, sb, ok) = ostream_sentry_enter(this);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            if count > 0 {
                run_catching_badbit(ios, || {
                    if streambuf_sputn(sb, s, count) != count {
                        state |= iostate::BADBIT;
                    }
                });
            }
        } else {
            state |= iostate::BADBIT;
        }
        ostream_sentry_exit(this, sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?tellp@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@XZ")]
pub unsafe extern "C" fn ostream_tellp(this: *mut BasicOstream, out: *mut Fpos) -> *mut Fpos {
    // SAFETY: valid `BasicOstream` and sret `out`.
    unsafe {
        let ios = ostream_ios(this);
        if ios_base_fail(&raw const (*ios).base) || (*ios).mystrbuf.is_null() {
            out.write(Fpos::INVALID);
        } else {
            streambuf_pubseekoff((*ios).mystrbuf, out, 0, seekdir::CUR, openmode::OUT);
        }
    }
    out
}

#[unsafe(export_name = "?seekp@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@V?$fpos@U_Mbstatet@@@2@@Z")]
pub unsafe extern "C" fn ostream_seekp_pos(this: *mut BasicOstream, pos: *const Fpos) -> *mut BasicOstream {
    // SAFETY: valid `BasicOstream` and `pos`.
    unsafe {
        let ios = ostream_ios(this);
        if !ios_base_fail(&raw const (*ios).base) && !(*ios).mystrbuf.is_null() {
            let mut res = Fpos::INVALID;
            streambuf_pubseekpos((*ios).mystrbuf, &raw mut res, pos, openmode::OUT);
            if res.is_invalid() {
                basic_ios_setstate_reraise(ios, iostate::FAILBIT, false);
            }
        }
    }
    this
}

#[unsafe(export_name = "?seekp@?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@_JH@Z")]
pub unsafe extern "C" fn ostream_seekp_off(this: *mut BasicOstream, off: i64, dir: i32) -> *mut BasicOstream {
    // SAFETY: valid `BasicOstream`.
    unsafe {
        let ios = ostream_ios(this);
        if !ios_base_fail(&raw const (*ios).base) && !(*ios).mystrbuf.is_null() {
            let mut res = Fpos::INVALID;
            streambuf_pubseekoff((*ios).mystrbuf, &raw mut res, off, dir, openmode::OUT);
            if res.is_invalid() {
                basic_ios_setstate_reraise(ios, iostate::FAILBIT, false);
            }
        }
    }
    this
}

/// Common formatted insertion driver through `num_put<char>`.
unsafe fn ostream_insert_with<F>(this: *mut BasicOstream, emit: F) -> *mut BasicOstream
where
    F: FnOnce(*const facets::NumPut, *mut OstreambufIterator, *const OstreambufIterator, *mut IosBase, u8),
{
    // SAFETY: sentry + `num_put` dispatch + exception/badbit handling.
    unsafe {
        let (ios, sb, ok) = ostream_sentry_enter(this);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            let np = resolve_num_put((*ios).base.ploc);
            let it = OstreambufIterator { failed: false, strbuf: sb };
            let mut res = it;
            let fill = (*ios).fillch;
            run_catching_badbit(ios, || {
                emit(np, &raw mut res, &raw const it, &raw mut (*ios).base, fill);
                if res.failed {
                    state |= iostate::BADBIT;
                }
            });
        }
        ostream_sentry_exit(this, sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@_N@Z")]
pub unsafe extern "C" fn ostream_shl_bool(this: *mut BasicOstream, val: bool) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., bool)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_bool(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@F@Z")]
pub unsafe extern "C" fn ostream_shl_short(this: *mut BasicOstream, val: i16) -> *mut BasicOstream {
    // SAFETY: in oct/hex, `short` converts to `unsigned short` then `long` (`ostream_insert_integers.cpp`).
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            let base = (*ios).fmtfl & fmtflags::BASEFIELD;
            let v = if base == fmtflags::OCT || base == fmtflags::HEX { i32::from(val as u16) } else { i32::from(val) };
            facets::num_put_put_long(np, out, it, ios, fill, v);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@G@Z")]
pub unsafe extern "C" fn ostream_shl_ushort(this: *mut BasicOstream, val: u16) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., unsigned long)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_ulong(np, out, it, ios, fill, u32::from(val));
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@H@Z")]
pub unsafe extern "C" fn ostream_shl_int(this: *mut BasicOstream, val: i32) -> *mut BasicOstream {
    // SAFETY: `int` and `long` are both 32-bit on Windows x64.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_long(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@I@Z")]
pub unsafe extern "C" fn ostream_shl_uint(this: *mut BasicOstream, val: u32) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., unsigned long)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_ulong(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@J@Z")]
pub unsafe extern "C" fn ostream_shl_long(this: *mut BasicOstream, val: i32) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., long)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_long(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@K@Z")]
pub unsafe extern "C" fn ostream_shl_ulong(this: *mut BasicOstream, val: u32) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., unsigned long)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_ulong(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@_J@Z")]
pub unsafe extern "C" fn ostream_shl_llong(this: *mut BasicOstream, val: i64) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., long long)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_llong(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@_K@Z")]
pub unsafe extern "C" fn ostream_shl_ullong(this: *mut BasicOstream, val: u64) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., unsigned long long)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_ullong(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@M@Z")]
pub unsafe extern "C" fn ostream_shl_float(this: *mut BasicOstream, val: f32) -> *mut BasicOstream {
    // SAFETY: `float` promotes to `double` for `num_put::put`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_double(np, out, it, ios, fill, f64::from(val));
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@N@Z")]
pub unsafe extern "C" fn ostream_shl_double(this: *mut BasicOstream, val: f64) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., double)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_double(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@O@Z")]
pub unsafe extern "C" fn ostream_shl_ldouble(this: *mut BasicOstream, val: f64) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., long double)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_ldouble(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@PEBX@Z")]
pub unsafe extern "C" fn ostream_shl_ptr(this: *mut BasicOstream, val: *const u8) -> *mut BasicOstream {
    // SAFETY: formatted insertion via `num_put::put(..., const void*)`.
    unsafe {
        ostream_insert_with(this, |np, out, it, ios, fill| {
            facets::num_put_put_ptr(np, out, it, ios, fill, val);
        })
    }
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@@Z")]
pub unsafe extern "C" fn ostream_shl_streambuf(this: *mut BasicOstream, src: *mut BasicStreambuf) -> *mut BasicOstream {
    // SAFETY: copies all chars from `src` to `this.rdbuf()`; empty sets `failbit`, null sets `badbit`.
    unsafe {
        let (ios, dst, ok) = ostream_sentry_enter(this);
        let mut state = iostate::GOODBIT;
        let mut copied = false;
        if src.is_null() {
            state |= iostate::BADBIT;
        } else if ok && !dst.is_null() {
            run_catching_badbit(ios, || {
                loop {
                    let c = streambuf_sgetc(src);
                    if c == -1 {
                        break;
                    }
                    if streambuf_sputc(dst, c as u8) == -1 {
                        state |= iostate::BADBIT;
                        break;
                    }
                    copied = true;
                    streambuf_sbumpc(src);
                }
            });
            if !copied && state == 0 {
                state |= iostate::FAILBIT;
            }
        }
        ostream_sentry_exit(this, dst);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@P6AAEAV01@AEAV01@@Z@Z")]
pub unsafe extern "C" fn ostream_shl_manip_os(
    this: *mut BasicOstream,
    pf: Option<unsafe extern "C" fn(*mut BasicOstream) -> *mut BasicOstream>,
) -> *mut BasicOstream {
    if let Some(f) = pf {
        // SAFETY: caller's manipulator function pointer.
        return unsafe { f(this) };
    }
    this
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@P6AAEAV?$basic_ios@DU?$char_traits@D@std@@@1@AEAV21@@Z@Z")]
pub unsafe extern "C" fn ostream_shl_manip_ios(
    this: *mut BasicOstream,
    pf: Option<unsafe extern "C" fn(*mut BasicIos) -> *mut BasicIos>,
) -> *mut BasicOstream {
    if let Some(f) = pf {
        // SAFETY: caller's manipulator function pointer.
        unsafe { f(ostream_ios(this)) };
    }
    this
}

#[unsafe(export_name = "??6?$basic_ostream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@P6AAEAVios_base@1@AEAV21@@Z@Z")]
pub unsafe extern "C" fn ostream_shl_manip_ios_base(
    this: *mut BasicOstream,
    pf: Option<unsafe extern "C" fn(*mut IosBase) -> *mut IosBase>,
) -> *mut BasicOstream {
    if let Some(f) = pf {
        // SAFETY: caller's manipulator function pointer.
        unsafe { f(ostream_ios(this).cast()) };
    }
    this
}

// ----- std::basic_istream<char> (120 bytes) ------------------------------------------------

/// `std::basic_istream<char>` (120 bytes: vbptr 0, `_Chcount` 8, pad 16, vtordisp 20, `BasicIos` 24).
#[repr(C)]
pub struct BasicIstream {
    pub vbptr: *const [i32; 2],
    pub chcount: i64,
    pub _pad: i32,
    pub vtordisp: i32,
    pub ios: BasicIos,
}

const _: () = assert!(core::mem::size_of::<BasicIstream>() == ios::sizes::BASIC_ISTREAM);
const _: () = assert!(core::mem::offset_of!(BasicIstream, chcount) == 8);
const _: () = assert!(core::mem::offset_of!(BasicIstream, ios) == 24);

static ISTREAM_VBTABLE: [i32; 2] = [0, 24];

#[inline]
unsafe fn istream_ios(this: *mut BasicIstream) -> *mut BasicIos {
    // SAFETY: read `vbtable[1]` offset to virtual base `basic_ios<char>`.
    unsafe {
        let off = (*(*this).vbptr)[1] as isize;
        this.cast::<u8>().offset(off).cast::<BasicIos>()
    }
}

unsafe extern "C" fn istream_ios_deleting_dtor(ios_this: *mut IosBase, flags: u32) -> *mut IosBase {
    // SAFETY: `ios_this` is at `+24` inside a `BasicIstream`.
    unsafe {
        let whole = ios_this.cast::<u8>().sub(24).cast::<BasicIstream>();
        istream_vbase_dtor(whole);
        if flags & 1 != 0 {
            free(whole.cast());
        }
    }
    ios_this
}

static ISTREAM_IOS_VTABLE: IosBaseVtable = IosBaseVtable { dtor: istream_ios_deleting_dtor };

#[unsafe(export_name = "??0?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@_N@Z")]
pub unsafe extern "C" fn istream_ctor_sb(
    this: *mut BasicIstream,
    sb: *mut BasicStreambuf,
    isstd: bool,
    init_vbase: i32,
) -> *mut BasicIstream {
    // SAFETY: caller's `BasicIstream` storage.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &ISTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = istream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &ISTREAM_IOS_VTABLE;
        }
        (*this).chcount = 0;
        basic_ios_init(istream_ios(this), sb, isstd);
    }
    this
}

#[unsafe(export_name = "??0?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@_N1@Z")]
pub unsafe extern "C" fn istream_ctor_sb_noinit(
    this: *mut BasicIstream,
    sb: *mut BasicStreambuf,
    isstd: bool,
    noinit: bool,
    init_vbase: i32,
) -> *mut BasicIstream {
    // SAFETY: caller's `BasicIstream` storage; `noinit` skips `basic_ios::init`.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &ISTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = istream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &ISTREAM_IOS_VTABLE;
        }
        (*this).chcount = 0;
        if !noinit {
            basic_ios_init(istream_ios(this), sb, isstd);
        }
    }
    this
}

#[unsafe(export_name = "??0?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA@W4_Uninitialized@1@@Z")]
pub unsafe extern "C" fn istream_ctor_uninit(
    this: *mut BasicIstream,
    _uninit: i32,
    init_vbase: i32,
) -> *mut BasicIstream {
    // SAFETY: caller's `BasicIstream` storage.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &ISTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = istream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &ISTREAM_IOS_VTABLE;
        }
        (*this).chcount = 0;
    }
    this
}

#[unsafe(export_name = "??0?$basic_istream@DU?$char_traits@D@std@@@std@@IEAA@$$QEAV01@@Z")]
pub unsafe extern "C" fn istream_ctor_move(
    this: *mut BasicIstream,
    other: *mut BasicIstream,
    init_vbase: i32,
) -> *mut BasicIstream {
    // SAFETY: move-construct `BasicIstream`.
    unsafe {
        if init_vbase != 0 {
            (*this).vbptr = &ISTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = istream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &ISTREAM_IOS_VTABLE;
        }
        (*this).chcount = (*other).chcount;
        (*other).chcount = 0;
        let ios = istream_ios(this);
        basic_ios_init(ios, core::ptr::null_mut(), false);
        basic_ios_move_rval(ios, istream_ios(other));
    }
    this
}

#[unsafe(export_name = "??1?$basic_istream@DU?$char_traits@D@std@@@std@@UEAA@XZ")]
pub extern "C" fn istream_dtor(_this: *mut BasicIstream) {}

#[unsafe(export_name = "??_D?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn istream_vbase_dtor(this: *mut BasicIstream) {
    // SAFETY: destroys stream part then virtual base `basic_ios`.
    unsafe {
        istream_dtor(this);
        basic_ios_dtor(istream_ios(this));
    }
}

#[unsafe(export_name = "??4?$basic_istream@DU?$char_traits@D@std@@@std@@IEAAAEAV01@$$QEAV01@@Z")]
pub unsafe extern "C" fn istream_assign_move(this: *mut BasicIstream, other: *mut BasicIstream) -> *mut BasicIstream {
    // SAFETY: swaps `basic_istream`.
    unsafe { istream_swap(this, other) };
    this
}

#[unsafe(export_name = "?swap@?$basic_istream@DU?$char_traits@D@std@@@std@@IEAAXAEAV12@@Z")]
pub unsafe extern "C" fn istream_swap(this: *mut BasicIstream, other: *mut BasicIstream) {
    // SAFETY: swap `chcount` and `basic_ios`.
    unsafe {
        core::mem::swap(&mut (*this).chcount, &mut (*other).chcount);
        basic_ios_swap(istream_ios(this), istream_ios(other));
    }
}

#[unsafe(export_name = "?gcount@?$basic_istream@DU?$char_traits@D@std@@@std@@QEBA_JXZ")]
pub unsafe extern "C" fn istream_gcount(this: *const BasicIstream) -> i64 {
    // SAFETY: valid `BasicIstream`.
    unsafe { (*this).chcount }
}

#[unsafe(export_name = "?_Ipfx@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA_N_N@Z")]
pub unsafe extern "C" fn istream_ipfx(this: *mut BasicIstream, noskip: bool) -> bool {
    // SAFETY: flush tie if good, skip whitespace if `!noskip && skipws`, add `failbit` if not good.
    unsafe {
        let ios = istream_ios(this);
        if ios_base_good(&raw const (*ios).base) {
            let tie = (*ios).tiestr;
            if !tie.is_null() {
                ostream_flush(tie);
            }
            if !noskip && ((*ios).base.fmtfl & fmtflags::SKIPWS != 0) {
                let sb = (*ios).mystrbuf;
                if !sb.is_null() {
                    let ct = resolve_ctype((*ios).base.ploc);
                    let mut state = iostate::GOODBIT;
                    run_catching_badbit(ios, || {
                        loop {
                            let c = streambuf_sgetc(sb);
                            if c == -1 {
                                state |= iostate::EOFBIT;
                                break;
                            }
                            if !ctype_is_char(ct, ctype::SPACE, c as u8) {
                                break;
                            }
                            streambuf_sbumpc(sb);
                        }
                    });
                    if state != 0 {
                        basic_ios_setstate_reraise(ios, state | iostate::FAILBIT, false);
                    }
                }
            }
            if ios_base_good(&raw const (*ios).base) {
                return true;
            }
        }
        basic_ios_setstate_reraise(ios, iostate::FAILBIT, false);
        false
    }
}

#[unsafe(export_name = "?ipfx@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA_N_N@Z")]
pub unsafe extern "C" fn istream_ipfx_compat(this: *mut BasicIstream, noskip: bool) -> bool {
    // SAFETY: alias for `_Ipfx`.
    unsafe { istream_ipfx(this, noskip) }
}

#[unsafe(export_name = "?isfx@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub extern "C" fn istream_isfx(_this: *mut BasicIstream) {}

unsafe fn istream_sentry_enter(this: *mut BasicIstream, noskip: bool) -> (*mut BasicIos, *mut BasicStreambuf, bool) {
    // SAFETY: lock buffer, run `_Ipfx(noskip)`.
    unsafe {
        let ios = istream_ios(this);
        let sb = (*ios).mystrbuf;
        if !sb.is_null() {
            ((*(*sb).vptr).lock)(sb);
        }
        let ok = istream_ipfx(this, noskip);
        (ios, sb, ok)
    }
}

unsafe fn istream_sentry_exit(sb: *mut BasicStreambuf) {
    if !sb.is_null() {
        // SAFETY: unlock buffer.
        unsafe { ((*(*sb).vptr).unlock)(sb) };
    }
}

// ----- unformatted istream members ---------------------------------------------------------

#[unsafe(export_name = "?get@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn istream_get_int(this: *mut BasicIstream) -> i32 {
    // SAFETY: unformatted `get()`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut res = -1;
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            run_catching_badbit(ios, || {
                res = streambuf_sbumpc(sb);
                if res == -1 {
                    state |= iostate::EOFBIT | iostate::FAILBIT;
                } else {
                    (*this).chcount = 1;
                }
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
        res
    }
}

#[unsafe(export_name = "?get@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@AEAD@Z")]
pub unsafe extern "C" fn istream_get_char(this: *mut BasicIstream, ch: *mut u8) -> *mut BasicIstream {
    // SAFETY: `get(char&)`: leaves `ch` unchanged on EOF.
    let c = unsafe { istream_get_int(this) };
    if c != -1 && !ch.is_null() {
        // SAFETY: valid caller char ref.
        unsafe { *ch = c as u8 };
    }
    this
}

#[unsafe(export_name = "?get@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEAD_JD@Z")]
pub unsafe extern "C" fn istream_get_buf_delim(
    this: *mut BasicIstream,
    buf: *mut u8,
    count: i64,
    delim: u8,
) -> *mut BasicIstream {
    // SAFETY: unformatted `get(buf, count, delim)`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if count <= 0 {
            state |= iostate::FAILBIT;
        } else if ok && !sb.is_null() && !buf.is_null() {
            let max_chars = count - 1;
            let mut n = 0i64;
            run_catching_badbit(ios, || {
                while n < max_chars {
                    let c = streambuf_sgetc(sb);
                    if c == -1 {
                        state |= iostate::EOFBIT;
                        break;
                    }
                    if c as u8 == delim {
                        break;
                    }
                    *buf.add(n as usize) = c as u8;
                    n += 1;
                    streambuf_sbumpc(sb);
                }
                *buf.add(n as usize) = 0;
                (*this).chcount = n;
                if n == 0 {
                    state |= iostate::FAILBIT;
                }
            });
        } else if !buf.is_null() && count > 0 {
            *buf = 0;
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?get@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEAD_J@Z")]
pub unsafe extern "C" fn istream_get_buf(this: *mut BasicIstream, buf: *mut u8, count: i64) -> *mut BasicIstream {
    // SAFETY: default delimiter is `widen('\n')`.
    unsafe {
        let delim = basic_ios_widen(istream_ios(this), b'\n');
        istream_get_buf_delim(this, buf, count, delim)
    }
}

#[unsafe(export_name = "?get@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@AEAV?$basic_streambuf@DU?$char_traits@D@std@@@2@D@Z")]
pub unsafe extern "C" fn istream_get_sb_delim(
    this: *mut BasicIstream,
    dst: *mut BasicStreambuf,
    delim: u8,
) -> *mut BasicIstream {
    // SAFETY: copies to `dst` until `delim` (not extracted) or EOF.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() && !dst.is_null() {
            let mut n = 0i64;
            run_catching_badbit(ios, || {
                loop {
                    let c = streambuf_sgetc(sb);
                    if c == -1 {
                        state |= iostate::EOFBIT;
                        break;
                    }
                    if c as u8 == delim {
                        break;
                    }
                    if streambuf_sputc(dst, c as u8) == -1 {
                        break;
                    }
                    n += 1;
                    streambuf_sbumpc(sb);
                }
                (*this).chcount = n;
                if n == 0 {
                    state |= iostate::FAILBIT;
                }
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?get@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@AEAV?$basic_streambuf@DU?$char_traits@D@std@@@2@@Z")]
pub unsafe extern "C" fn istream_get_sb(this: *mut BasicIstream, dst: *mut BasicStreambuf) -> *mut BasicIstream {
    // SAFETY: default delimiter is `widen('\n')`.
    unsafe {
        let delim = basic_ios_widen(istream_ios(this), b'\n');
        istream_get_sb_delim(this, dst, delim)
    }
}

#[unsafe(export_name = "?getline@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEAD_JD@Z")]
pub unsafe extern "C" fn istream_getline_delim(
    this: *mut BasicIstream,
    buf: *mut u8,
    count: i64,
    delim: u8,
) -> *mut BasicIstream {
    // SAFETY: unformatted `getline(buf, count, delim)`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if count <= 0 {
            state |= iostate::FAILBIT;
        } else if ok && !sb.is_null() && !buf.is_null() {
            let max_chars = count - 1;
            let mut stored = 0i64;
            let mut extracted = 0i64;
            let mut hit_delim = false;
            run_catching_badbit(ios, || {
                while stored < max_chars {
                    let c = streambuf_sbumpc(sb);
                    if c == -1 {
                        state |= iostate::EOFBIT;
                        break;
                    }
                    extracted += 1;
                    if c as u8 == delim {
                        hit_delim = true;
                        break;
                    }
                    *buf.add(stored as usize) = c as u8;
                    stored += 1;
                }
                *buf.add(stored as usize) = 0;
                (*this).chcount = extracted;
                if extracted == 0 || (!hit_delim && stored == max_chars && state & iostate::EOFBIT == 0) {
                    state |= iostate::FAILBIT;
                }
            });
        } else if !buf.is_null() && count > 0 {
            *buf = 0;
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?getline@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEAD_J@Z")]
pub unsafe extern "C" fn istream_getline(this: *mut BasicIstream, buf: *mut u8, count: i64) -> *mut BasicIstream {
    // SAFETY: default delimiter is `widen('\n')`.
    unsafe {
        let delim = basic_ios_widen(istream_ios(this), b'\n');
        istream_getline_delim(this, buf, count, delim)
    }
}

#[unsafe(export_name = "?ignore@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@_JH@Z")]
pub unsafe extern "C" fn istream_ignore(this: *mut BasicIstream, count: i64, delim: i32) -> *mut BasicIstream {
    // SAFETY: skips up to `count` characters, stopping after extracting `delim` if `delim != -1`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() && count > 0 {
            let unlimited = count == i64::MAX;
            let mut n = 0i64;
            run_catching_badbit(ios, || {
                while unlimited || n < count {
                    let c = streambuf_sbumpc(sb);
                    if c == -1 {
                        state |= iostate::EOFBIT;
                        break;
                    }
                    n += 1;
                    if delim != -1 && c == (delim & 0xFF) {
                        break;
                    }
                }
                (*this).chcount = n;
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?peek@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn istream_peek(this: *mut BasicIstream) -> i32 {
    // SAFETY: unformatted `peek()`; sets `eofbit` only on EOF and `gcount = 0`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut res = -1;
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            run_catching_badbit(ios, || {
                res = streambuf_sgetc(sb);
                if res == -1 {
                    state |= iostate::EOFBIT;
                }
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
        res
    }
}

#[unsafe(export_name = "?read@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@PEAD_J@Z")]
pub unsafe extern "C" fn istream_read(this: *mut BasicIstream, buf: *mut u8, count: i64) -> *mut BasicIstream {
    // SAFETY: unformatted `read(buf, count)`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() && count > 0 {
            run_catching_badbit(ios, || {
                let n = streambuf_sgetn(sb, buf, count);
                (*this).chcount = n;
                if n != count {
                    state |= iostate::EOFBIT | iostate::FAILBIT;
                }
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?readsome@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA_JPEAD_J@Z")]
pub unsafe extern "C" fn istream_readsome(this: *mut BasicIstream, buf: *mut u8, count: i64) -> i64 {
    // SAFETY: reads `min(count, in_avail())`; `in_avail() < 0` sets `eofbit`.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        let mut n = 0i64;
        if ok && !sb.is_null() {
            run_catching_badbit(ios, || {
                let avail = streambuf_in_avail(sb);
                if avail < 0 {
                    state |= iostate::EOFBIT;
                } else if avail > 0 && count > 0 {
                    let take = avail.min(count);
                    n = streambuf_sgetn(sb, buf, take);
                    (*this).chcount = n;
                }
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
        n
    }
}

#[unsafe(export_name = "?putback@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@D@Z")]
pub unsafe extern "C" fn istream_putback(this: *mut BasicIstream, ch: u8) -> *mut BasicIstream {
    // SAFETY: clears `eofbit`, then calls `sputbackc`; failure sets `badbit`.
    unsafe {
        (*this).chcount = 0;
        let ios = istream_ios(this);
        let old = (*ios).base.mystate & !iostate::EOFBIT;
        basic_ios_clear_reraise(ios, old, false);
        let (_, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            run_catching_badbit(ios, || {
                if streambuf_sputbackc(sb, ch) == -1 {
                    state |= iostate::BADBIT;
                }
            });
        } else if sb.is_null() {
            state |= iostate::BADBIT;
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?unget@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@XZ")]
pub unsafe extern "C" fn istream_unget(this: *mut BasicIstream) -> *mut BasicIstream {
    // SAFETY: clears `eofbit`, then calls `sungetc`; failure sets `badbit`.
    unsafe {
        (*this).chcount = 0;
        let ios = istream_ios(this);
        let old = (*ios).base.mystate & !iostate::EOFBIT;
        basic_ios_clear_reraise(ios, old, false);
        let (_, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            run_catching_badbit(ios, || {
                if streambuf_sungetc(sb) == -1 {
                    state |= iostate::BADBIT;
                }
            });
        } else if sb.is_null() {
            state |= iostate::BADBIT;
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "?sync@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn istream_sync(this: *mut BasicIstream) -> i32 {
    // SAFETY: calls `pubsync()` on buffer; returns `-1` if null or sync returns `-1` (sets `badbit`).
    unsafe {
        let ios = istream_ios(this);
        let sb = (*ios).mystrbuf;
        if sb.is_null() {
            return -1;
        }
        let mut res = 0;
        run_catching_badbit(ios, || {
            if streambuf_pubsync(sb) == -1 {
                res = -1;
            }
        });
        if res == -1 {
            basic_ios_setstate_reraise(ios, iostate::BADBIT, false);
        }
        res
    }
}

#[unsafe(export_name = "?tellg@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@XZ")]
pub unsafe extern "C" fn istream_tellg(this: *mut BasicIstream, out: *mut Fpos) -> *mut Fpos {
    // SAFETY: valid `BasicIstream` and sret `out`.
    unsafe {
        let ios = istream_ios(this);
        if ios_base_fail(&raw const (*ios).base) || (*ios).mystrbuf.is_null() {
            out.write(Fpos::INVALID);
        } else {
            streambuf_pubseekoff((*ios).mystrbuf, out, 0, seekdir::CUR, openmode::IN);
        }
    }
    out
}

#[unsafe(export_name = "?seekg@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@V?$fpos@U_Mbstatet@@@2@@Z")]
pub unsafe extern "C" fn istream_seekg_pos(this: *mut BasicIstream, pos: *const Fpos) -> *mut BasicIstream {
    // SAFETY: clears `eofbit`, then calls `pubseekpos(..., in)`; invalid sets `failbit`.
    unsafe {
        let ios = istream_ios(this);
        if !ios_base_fail(&raw const (*ios).base) && !(*ios).mystrbuf.is_null() {
            (*ios).base.mystate &= !iostate::EOFBIT;
            let mut res = Fpos::INVALID;
            streambuf_pubseekpos((*ios).mystrbuf, &raw mut res, pos, openmode::IN);
            if res.is_invalid() {
                basic_ios_setstate_reraise(ios, iostate::FAILBIT, false);
            }
        }
    }
    this
}

#[unsafe(export_name = "?seekg@?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV12@_JH@Z")]
pub unsafe extern "C" fn istream_seekg_off(this: *mut BasicIstream, off: i64, dir: i32) -> *mut BasicIstream {
    // SAFETY: clears `eofbit`, then calls `pubseekoff(..., in)`; invalid sets `failbit`.
    unsafe {
        let ios = istream_ios(this);
        if !ios_base_fail(&raw const (*ios).base) && !(*ios).mystrbuf.is_null() {
            (*ios).base.mystate &= !iostate::EOFBIT;
            let mut res = Fpos::INVALID;
            streambuf_pubseekoff((*ios).mystrbuf, &raw mut res, off, dir, openmode::IN);
            if res.is_invalid() {
                basic_ios_setstate_reraise(ios, iostate::FAILBIT, false);
            }
        }
    }
    this
}

// ----- formatted istream extractors (operator>>) -------------------------------------------

unsafe fn istream_extract_with<F>(this: *mut BasicIstream, parse: F) -> *mut BasicIstream
where
    F: FnOnce(
        *const facets::NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
    ),
{
    // SAFETY: sentry (`noskip = false`) + `num_get` dispatch + state update.
    unsafe {
        let (ios, sb, ok) = istream_sentry_enter(this, false);
        let mut state = iostate::GOODBIT;
        if ok && !sb.is_null() {
            let ng = resolve_num_get((*ios).base.ploc);
            let first = IstreambufIterator { strbuf: sb, got: false, val: 0 };
            let last = IstreambufIterator { strbuf: core::ptr::null_mut(), got: true, val: 0 };
            let mut out = first;
            run_catching_badbit(ios, || {
                parse(ng, &raw mut out, &raw const first, &raw const last, &raw mut (*ios).base, &raw mut state);
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEA_N@Z")]
pub unsafe extern "C" fn istream_shr_bool(this: *mut BasicIstream, val: *mut bool) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., bool&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_bool(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAF@Z")]
pub unsafe extern "C" fn istream_shr_short(this: *mut BasicIstream, val: *mut i16) -> *mut BasicIstream {
    // SAFETY: extracts as `long` then clamps to `[i16::MIN, i16::MAX]`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            let mut tmp: i32 = 0;
            facets::num_get_get_long(ng, out, b, e, ios, st, &raw mut tmp);
            if tmp < i32::from(i16::MIN) {
                *st |= iostate::FAILBIT;
                *val = i16::MIN;
            } else if tmp > i32::from(i16::MAX) {
                *st |= iostate::FAILBIT;
                *val = i16::MAX;
            } else {
                *val = tmp as i16;
            }
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAG@Z")]
pub unsafe extern "C" fn istream_shr_ushort(this: *mut BasicIstream, val: *mut u16) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., unsigned short&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_ushort(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAH@Z")]
pub unsafe extern "C" fn istream_shr_int(this: *mut BasicIstream, val: *mut i32) -> *mut BasicIstream {
    // SAFETY: `int` and `long` are both 32-bit on Windows x64.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_long(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAI@Z")]
pub unsafe extern "C" fn istream_shr_uint(this: *mut BasicIstream, val: *mut u32) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., unsigned int&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_uint(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAJ@Z")]
pub unsafe extern "C" fn istream_shr_long(this: *mut BasicIstream, val: *mut i32) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., long&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_long(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAK@Z")]
pub unsafe extern "C" fn istream_shr_ulong(this: *mut BasicIstream, val: *mut u32) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., unsigned long&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_ulong(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEA_J@Z")]
pub unsafe extern "C" fn istream_shr_llong(this: *mut BasicIstream, val: *mut i64) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., long long&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_llong(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEA_K@Z")]
pub unsafe extern "C" fn istream_shr_ullong(this: *mut BasicIstream, val: *mut u64) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., unsigned long long&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_ullong(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAM@Z")]
pub unsafe extern "C" fn istream_shr_float(this: *mut BasicIstream, val: *mut f32) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., float&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_float(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAN@Z")]
pub unsafe extern "C" fn istream_shr_double(this: *mut BasicIstream, val: *mut f64) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., double&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_double(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAO@Z")]
pub unsafe extern "C" fn istream_shr_ldouble(this: *mut BasicIstream, val: *mut f64) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., long double&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_ldouble(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@AEAPEAX@Z")]
pub unsafe extern "C" fn istream_shr_ptr(this: *mut BasicIstream, val: *mut *mut u8) -> *mut BasicIstream {
    // SAFETY: formatted extraction via `num_get::get(..., void*&)`.
    unsafe {
        istream_extract_with(this, |ng, out, b, e, ios, st| {
            facets::num_get_get_ptr(ng, out, b, e, ios, st, val);
        })
    }
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@@Z")]
pub unsafe extern "C" fn istream_shr_streambuf(this: *mut BasicIstream, dst: *mut BasicStreambuf) -> *mut BasicIstream {
    // SAFETY: copies all chars to `dst`, setting `eofbit` at end and `failbit` if none copied.
    unsafe {
        (*this).chcount = 0;
        let (ios, sb, ok) = istream_sentry_enter(this, true);
        let mut state = iostate::GOODBIT;
        if dst.is_null() {
            state |= iostate::FAILBIT;
        } else if ok && !sb.is_null() {
            let mut n = 0i64;
            run_catching_badbit(ios, || {
                loop {
                    let c = streambuf_sgetc(sb);
                    if c == -1 {
                        state |= iostate::EOFBIT;
                        break;
                    }
                    if streambuf_sputc(dst, c as u8) == -1 {
                        break;
                    }
                    n += 1;
                    streambuf_sbumpc(sb);
                }
                (*this).chcount = n;
                if n == 0 {
                    state |= iostate::FAILBIT;
                }
            });
        }
        istream_sentry_exit(sb);
        if state != 0 {
            basic_ios_setstate_reraise(ios, state, false);
        }
    }
    this
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@P6AAEAV01@AEAV01@@Z@Z")]
pub unsafe extern "C" fn istream_shr_manip_is(
    this: *mut BasicIstream,
    pf: Option<unsafe extern "C" fn(*mut BasicIstream) -> *mut BasicIstream>,
) -> *mut BasicIstream {
    if let Some(f) = pf {
        // SAFETY: caller's manipulator function pointer.
        return unsafe { f(this) };
    }
    this
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@P6AAEAV?$basic_ios@DU?$char_traits@D@std@@@1@AEAV21@@Z@Z")]
pub unsafe extern "C" fn istream_shr_manip_ios(
    this: *mut BasicIstream,
    pf: Option<unsafe extern "C" fn(*mut BasicIos) -> *mut BasicIos>,
) -> *mut BasicIstream {
    if let Some(f) = pf {
        // SAFETY: caller's manipulator function pointer.
        unsafe { f(istream_ios(this)) };
    }
    this
}

#[unsafe(export_name = "??5?$basic_istream@DU?$char_traits@D@std@@@std@@QEAAAEAV01@P6AAEAVios_base@1@AEAV21@@Z@Z")]
pub unsafe extern "C" fn istream_shr_manip_ios_base(
    this: *mut BasicIstream,
    pf: Option<unsafe extern "C" fn(*mut IosBase) -> *mut IosBase>,
) -> *mut BasicIstream {
    if let Some(f) = pf {
        // SAFETY: caller's manipulator function pointer.
        unsafe { f(istream_ios(this).cast()) };
    }
    this
}

// ----- std::basic_iostream<char> (128 bytes) -----------------------------------------------

/// `std::basic_iostream<char>` (128 bytes: istream vbptr 0, chcount 8, ostream vbptr 16,
/// pad 24, vtordisp 28, shared `BasicIos` 32).
#[repr(C)]
pub struct BasicIostream {
    pub istream_vbptr: *const [i32; 2],
    pub chcount: i64,
    pub ostream_vbptr: *const [i32; 2],
    pub _pad: i32,
    pub vtordisp: i32,
    pub ios: BasicIos,
}

const _: () = assert!(core::mem::size_of::<BasicIostream>() == ios::sizes::BASIC_IOSTREAM);
const _: () = assert!(core::mem::offset_of!(BasicIostream, ostream_vbptr) == 16);
const _: () = assert!(core::mem::offset_of!(BasicIostream, ios) == 32);

static IOSTREAM_ISTREAM_VBTABLE: [i32; 2] = [0, 32];
static IOSTREAM_OSTREAM_VBTABLE: [i32; 2] = [0, 16];

#[inline]
unsafe fn iostream_ios(this: *mut BasicIostream) -> *mut BasicIos {
    // SAFETY: read `istream_vbptr[1]` offset to shared virtual base `basic_ios<char>`.
    unsafe {
        let off = (*(*this).istream_vbptr)[1] as isize;
        this.cast::<u8>().offset(off).cast::<BasicIos>()
    }
}

unsafe extern "C" fn iostream_ios_deleting_dtor(ios_this: *mut IosBase, flags: u32) -> *mut IosBase {
    // SAFETY: `ios_this` is at `+32` inside a `BasicIostream`.
    unsafe {
        let whole = ios_this.cast::<u8>().sub(32).cast::<BasicIostream>();
        iostream_vbase_dtor(whole);
        if flags & 1 != 0 {
            free(whole.cast());
        }
    }
    ios_this
}

static IOSTREAM_IOS_VTABLE: IosBaseVtable = IosBaseVtable { dtor: iostream_ios_deleting_dtor };

#[unsafe(export_name = "??0?$basic_iostream@DU?$char_traits@D@std@@@std@@QEAA@PEAV?$basic_streambuf@DU?$char_traits@D@std@@@1@@Z")]
pub unsafe extern "C" fn iostream_ctor_sb(
    this: *mut BasicIostream,
    sb: *mut BasicStreambuf,
    init_vbase: i32,
) -> *mut BasicIostream {
    // SAFETY: caller's `BasicIostream` storage.
    unsafe {
        if init_vbase != 0 {
            (*this).istream_vbptr = &IOSTREAM_ISTREAM_VBTABLE;
            (*this).ostream_vbptr = &IOSTREAM_OSTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = iostream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &IOSTREAM_IOS_VTABLE;
        }
        (*this).chcount = 0;
        basic_ios_init(iostream_ios(this), sb, false);
    }
    this
}

#[unsafe(export_name = "??0?$basic_iostream@DU?$char_traits@D@std@@@std@@IEAA@$$QEAV01@@Z")]
pub unsafe extern "C" fn iostream_ctor_move(
    this: *mut BasicIostream,
    other: *mut BasicIostream,
    init_vbase: i32,
) -> *mut BasicIostream {
    // SAFETY: move-construct `BasicIostream`.
    unsafe {
        if init_vbase != 0 {
            (*this).istream_vbptr = &IOSTREAM_ISTREAM_VBTABLE;
            (*this).ostream_vbptr = &IOSTREAM_OSTREAM_VBTABLE;
            (*this)._pad = 0;
            (*this).vtordisp = 0;
            let ios = iostream_ios(this);
            basic_ios_ctor_default(ios);
            (*ios).base.vptr = &IOSTREAM_IOS_VTABLE;
        }
        (*this).chcount = (*other).chcount;
        (*other).chcount = 0;
        let ios = iostream_ios(this);
        basic_ios_init(ios, core::ptr::null_mut(), false);
        basic_ios_move_rval(ios, iostream_ios(other));
    }
    this
}

#[unsafe(export_name = "??1?$basic_iostream@DU?$char_traits@D@std@@@std@@UEAA@XZ")]
pub extern "C" fn iostream_dtor(_this: *mut BasicIostream) {}

#[unsafe(export_name = "??_D?$basic_iostream@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn iostream_vbase_dtor(this: *mut BasicIostream) {
    // SAFETY: destroys stream parts then shared virtual base `basic_ios`.
    unsafe {
        iostream_dtor(this);
        basic_ios_dtor(iostream_ios(this));
    }
}

#[unsafe(export_name = "??4?$basic_iostream@DU?$char_traits@D@std@@@std@@IEAAAEAV01@$$QEAV01@@Z")]
pub unsafe extern "C" fn iostream_assign_move(
    this: *mut BasicIostream,
    other: *mut BasicIostream,
) -> *mut BasicIostream {
    // SAFETY: swaps `BasicIostream`.
    unsafe { iostream_swap(this, other) };
    this
}

#[unsafe(export_name = "?swap@?$basic_iostream@DU?$char_traits@D@std@@@std@@IEAAXAEAV12@@Z")]
pub unsafe extern "C" fn iostream_swap(this: *mut BasicIostream, other: *mut BasicIostream) {
    // SAFETY: swap `chcount` and shared `basic_ios`.
    unsafe {
        core::mem::swap(&mut (*this).chcount, &mut (*other).chcount);
        basic_ios_swap(iostream_ios(this), iostream_ios(other));
    }
}

// ----- standard streams: cin, cout, cerr, clog, _Ptr_*, ios_base::Init, _Init_locks --------

#[repr(C)]
pub struct StaticOstream(UnsafeCell<BasicOstream>);
// SAFETY: global standard stream object, initialised under `ios_base::Init`.
unsafe impl Sync for StaticOstream {}

#[repr(C)]
pub struct StaticIstream(UnsafeCell<BasicIstream>);
// SAFETY: global standard stream object, initialised under `ios_base::Init`.
unsafe impl Sync for StaticIstream {}

const fn uninit_ios_base(vptr: &'static IosBaseVtable) -> IosBase {
    IosBase {
        vptr,
        stdstr: 0,
        mystate: 0,
        except: 0,
        fmtfl: 0,
        _pad: 0,
        prec: 0,
        wide: 0,
        arr: core::ptr::null_mut(),
        calls: core::ptr::null_mut(),
        ploc: core::ptr::null_mut(),
    }
}

const fn uninit_basic_ios(vptr: &'static IosBaseVtable) -> BasicIos {
    BasicIos { base: uninit_ios_base(vptr), mystrbuf: core::ptr::null_mut(), tiestr: core::ptr::null_mut(), fillch: 0 }
}

const fn uninit_ostream() -> StaticOstream {
    StaticOstream(UnsafeCell::new(BasicOstream {
        vbptr: &OSTREAM_VBTABLE,
        _pad: 0,
        vtordisp: 0,
        ios: uninit_basic_ios(&OSTREAM_IOS_VTABLE),
    }))
}

const fn uninit_istream() -> StaticIstream {
    StaticIstream(UnsafeCell::new(BasicIstream {
        vbptr: &ISTREAM_VBTABLE,
        chcount: 0,
        _pad: 0,
        vtordisp: 0,
        ios: uninit_basic_ios(&ISTREAM_IOS_VTABLE),
    }))
}

#[unsafe(export_name = "?cin@std@@3V?$basic_istream@DU?$char_traits@D@std@@@1@A")]
pub static STD_CIN: StaticIstream = uninit_istream();
#[unsafe(export_name = "?cout@std@@3V?$basic_ostream@DU?$char_traits@D@std@@@1@A")]
pub static STD_COUT: StaticOstream = uninit_ostream();
#[unsafe(export_name = "?cerr@std@@3V?$basic_ostream@DU?$char_traits@D@std@@@1@A")]
pub static STD_CERR: StaticOstream = uninit_ostream();
#[unsafe(export_name = "?clog@std@@3V?$basic_ostream@DU?$char_traits@D@std@@@1@A")]
pub static STD_CLOG: StaticOstream = uninit_ostream();

#[repr(C)]
pub struct StaticPtr<T>(UnsafeCell<*mut T>);
// SAFETY: initialised to the static standard stream objects.
unsafe impl<T> Sync for StaticPtr<T> {}

#[unsafe(export_name = "?_Ptr_cin@std@@3PEAV?$basic_istream@DU?$char_traits@D@std@@@1@EA")]
pub static PTR_CIN: StaticPtr<BasicIstream> = StaticPtr(UnsafeCell::new(STD_CIN.0.get()));
#[unsafe(export_name = "?_Ptr_cout@std@@3PEAV?$basic_ostream@DU?$char_traits@D@std@@@1@EA")]
pub static PTR_COUT: StaticPtr<BasicOstream> = StaticPtr(UnsafeCell::new(STD_COUT.0.get()));
#[unsafe(export_name = "?_Ptr_cerr@std@@3PEAV?$basic_ostream@DU?$char_traits@D@std@@@1@EA")]
pub static PTR_CERR: StaticPtr<BasicOstream> = StaticPtr(UnsafeCell::new(STD_CERR.0.get()));
#[unsafe(export_name = "?_Ptr_clog@std@@3PEAV?$basic_ostream@DU?$char_traits@D@std@@@1@EA")]
pub static PTR_CLOG: StaticPtr<BasicOstream> = StaticPtr(UnsafeCell::new(STD_CLOG.0.get()));

// Four distinct C-stdio-backed streambufs (cerr and clog have distinct objects).
static CIN_BUF: StaticStdioBuf = StaticStdioBuf::new(0);
static COUT_BUF: StaticStdioBuf = StaticStdioBuf::new(1);
static CERR_BUF: StaticStdioBuf = StaticStdioBuf::new(2);
static CLOG_BUF: StaticStdioBuf = StaticStdioBuf::new(2);

#[unsafe(export_name = "?_Init_cnt@Init@ios_base@std@@0HA")]
pub static INIT_CNT: AtomicI32 = AtomicI32::new(-1);

#[unsafe(export_name = "?_Init_cnt_func@Init@ios_base@std@@CAAEAHXZ")]
pub extern "C" fn init_cnt_func() -> *mut i32 {
    INIT_CNT.as_ptr()
}

unsafe fn setup_standard_streams() {
    // SAFETY: initialise the four standard streams once on first `ios_base::Init`.
    unsafe {
        let cin_sb = CIN_BUF.init();
        let cout_sb = COUT_BUF.init();
        let cerr_sb = CERR_BUF.init();
        let clog_sb = CLOG_BUF.init();

        let cin = STD_CIN.0.get();
        let cout = STD_COUT.0.get();
        let cerr = STD_CERR.0.get();
        let clog = STD_CLOG.0.get();

        basic_ios_init(&raw mut (*cout).ios, cout_sb, false);
        basic_ios_init(&raw mut (*cin).ios, cin_sb, false);
        basic_ios_init(&raw mut (*cerr).ios, cerr_sb, false);
        basic_ios_init(&raw mut (*clog).ios, clog_sb, false);

        (*cin).ios.tiestr = cout;
        (*cerr).ios.tiestr = cout;
        (*cerr).ios.base.fmtfl |= fmtflags::UNITBUF;
    }
}

#[unsafe(export_name = "?_Init_ctor@Init@ios_base@std@@CAXPEAV123@@Z")]
pub extern "C" fn ios_init_static_ctor(_this: *mut u8) {
    threads::lockit_ctor_kind(0);
    let cur = INIT_CNT.load(Ordering::Acquire);
    if cur < 0 {
        INIT_CNT.store(1, Ordering::Release);
        // SAFETY: under locale lock, first `Init` sets up standard streams.
        unsafe { setup_standard_streams() };
    } else {
        INIT_CNT.store(cur + 1, Ordering::Release);
    }
    threads::lockit_dtor_kind(0);
}

#[unsafe(export_name = "?_Init_dtor@Init@ios_base@std@@CAXPEAV123@@Z")]
pub extern "C" fn ios_init_static_dtor(_this: *mut u8) {
    threads::lockit_ctor_kind(0);
    let cur = INIT_CNT.load(Ordering::Acquire);
    if cur > 0 {
        let next = cur - 1;
        INIT_CNT.store(next, Ordering::Release);
        if next == 0 {
            // SAFETY: flush standard output streams when the last `Init` goes.
            unsafe {
                ostream_flush(STD_COUT.0.get());
                ostream_flush(STD_CERR.0.get());
                ostream_flush(STD_CLOG.0.get());
            }
        }
    }
    threads::lockit_dtor_kind(0);
}

#[unsafe(export_name = "??0Init@ios_base@std@@QEAA@XZ")]
pub extern "C" fn ios_init_ctor(this: *mut u8) -> *mut u8 {
    ios_init_static_ctor(this);
    this
}

#[unsafe(export_name = "??1Init@ios_base@std@@QEAA@XZ")]
pub extern "C" fn ios_init_dtor(this: *mut u8) {
    ios_init_static_dtor(this);
}

#[unsafe(export_name = "??4Init@ios_base@std@@QEAAAEAV012@AEBV012@@Z")]
pub extern "C" fn ios_init_assign(this: *mut u8, _other: *const u8) -> *mut u8 {
    this
}

// `std::_Init_locks`: locks are static in `threads.rs`, so these are clean reference-counted no-ops.
#[unsafe(export_name = "?_Init_locks_ctor@_Init_locks@std@@CAXPEAV12@@Z")]
pub extern "C" fn init_locks_static_ctor(_this: *mut u8) {}

#[unsafe(export_name = "?_Init_locks_dtor@_Init_locks@std@@CAXPEAV12@@Z")]
pub extern "C" fn init_locks_static_dtor(_this: *mut u8) {}

#[unsafe(export_name = "??0_Init_locks@std@@QEAA@XZ")]
pub extern "C" fn init_locks_ctor(this: *mut u8) -> *mut u8 {
    this
}

#[unsafe(export_name = "??1_Init_locks@std@@QEAA@XZ")]
pub extern "C" fn init_locks_dtor(_this: *mut u8) {}

#[unsafe(export_name = "??4_Init_locks@std@@QEAAAEAV01@AEBV01@@Z")]
pub extern "C" fn init_locks_assign(this: *mut u8, _other: *const u8) -> *mut u8 {
    this
}

// ----- <iomanip> manipulators: std::setw, std::setprecision --------------------------------

/// `std::_Smanip<__int64>` (16 bytes: function pointer at 0, `i64` argument at 8).
#[repr(C)]
pub struct SmanipI64 {
    pub pfun: unsafe extern "C" fn(*mut IosBase, i64),
    pub manarg: i64,
}

const _: () = assert!(core::mem::size_of::<SmanipI64>() == 16);

unsafe extern "C" fn smanip_set_width(ios: *mut IosBase, w: i64) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_width_set(ios, w) };
}

unsafe extern "C" fn smanip_set_precision(ios: *mut IosBase, p: i64) {
    // SAFETY: valid `IosBase`.
    unsafe { ios_base_precision_set(ios, p) };
}

#[unsafe(export_name = "?setw@std@@YA?AU?$_Smanip@_J@1@_J@Z")]
pub unsafe extern "C" fn manip_setw(out: *mut SmanipI64, wide: i64) -> *mut SmanipI64 {
    // SAFETY: caller's sret buffer.
    unsafe { out.write(SmanipI64 { pfun: smanip_set_width, manarg: wide }) };
    out
}

#[unsafe(export_name = "?setprecision@std@@YA?AU?$_Smanip@_J@1@_J@Z")]
pub unsafe extern "C" fn manip_setprecision(out: *mut SmanipI64, prec: i64) -> *mut SmanipI64 {
    // SAFETY: caller's sret buffer.
    unsafe { out.write(SmanipI64 { pfun: smanip_set_precision, manarg: prec }) };
    out
}
