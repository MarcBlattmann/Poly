//! `std::basic_streambuf<char>` (104 bytes, 15-slot virtual table) and the C-stdio-backed
//! `StdioStreambuf` used by `std::cin`, `std::cout`, `std::cerr`, and `std::clog`
//! (`??0?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAA@XZ.yaml`,
//! `?cout@std@@3V?$basic_ostream@DU?$char_traits@D@std@@@1@A.yaml`).

use crate::exceptions::free;
use crate::locale::{Locale, assign_locale, copy_locale_into, delete_heap_locale, new_heap_global_locale};
use core::cell::UnsafeCell;
use poly_msvcp::ios;

#[cfg_attr(target_arch = "x86", link(name = "ucrtbase", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ucrtbase", kind = "raw-dylib"))]
unsafe extern "C" {
    fn __acrt_iob_func(index: u32) -> *mut u8;
    fn fputc(c: i32, stream: *mut u8) -> i32;
    fn fgetc(stream: *mut u8) -> i32;
    fn ungetc(c: i32, stream: *mut u8) -> i32;
    fn fwrite(ptr: *const u8, size: usize, count: usize, stream: *mut u8) -> usize;
    fn fflush(stream: *mut u8) -> i32;
}

/// `std::fpos<_Mbstatet>` / `std::streampos` (24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fpos {
    pub myoff: i64,
    pub fpos: i64,
    pub mystate: u64,
}

const _: () = assert!(core::mem::size_of::<Fpos>() == ios::sizes::FPOS);

impl Fpos {
    pub const INVALID: Fpos = Fpos { myoff: -1, fpos: 0, mystate: 0 };

    pub fn is_invalid(&self) -> bool {
        self.myoff == -1 && self.fpos == 0
    }
}

/// 15-slot virtual table of `std::basic_streambuf<char>`.
#[repr(C)]
pub struct StreambufVtable {
    pub dtor: unsafe extern "C" fn(*mut BasicStreambuf, u32) -> *mut BasicStreambuf,
    pub lock: unsafe extern "C" fn(*mut BasicStreambuf),
    pub unlock: unsafe extern "C" fn(*mut BasicStreambuf),
    pub overflow: unsafe extern "C" fn(*mut BasicStreambuf, i32) -> i32,
    pub pbackfail: unsafe extern "C" fn(*mut BasicStreambuf, i32) -> i32,
    pub showmanyc: unsafe extern "C" fn(*mut BasicStreambuf) -> i64,
    pub underflow: unsafe extern "C" fn(*mut BasicStreambuf) -> i32,
    pub uflow: unsafe extern "C" fn(*mut BasicStreambuf) -> i32,
    pub xsgetn: unsafe extern "C" fn(*mut BasicStreambuf, *mut u8, i64) -> i64,
    pub xsputn: unsafe extern "C" fn(*mut BasicStreambuf, *const u8, i64) -> i64,
    pub seekoff: unsafe extern "C" fn(*mut BasicStreambuf, *mut Fpos, i64, i32, i32) -> *mut Fpos,
    pub seekpos: unsafe extern "C" fn(*mut BasicStreambuf, *mut Fpos, *const Fpos, i32) -> *mut Fpos,
    pub setbuf: unsafe extern "C" fn(*mut BasicStreambuf, *mut u8, i64) -> *mut BasicStreambuf,
    pub sync: unsafe extern "C" fn(*mut BasicStreambuf) -> i32,
    pub imbue: unsafe extern "C" fn(*mut BasicStreambuf, *const Locale),
}

// SAFETY: read-only function pointer table.
unsafe impl Sync for StreambufVtable {}

/// `std::basic_streambuf<char>` (104 bytes, exact x64 layout).
#[repr(C)]
pub struct BasicStreambuf {
    pub vptr: *const StreambufVtable,
    pub gfirst: *mut u8,
    pub pfirst: *mut u8,
    pub igfirst: *mut *mut u8,
    pub ipfirst: *mut *mut u8,
    pub gnext: *mut u8,
    pub pnext: *mut u8,
    pub ignext: *mut *mut u8,
    pub ipnext: *mut *mut u8,
    pub gcount: i32,
    pub pcount: i32,
    pub igcount: *mut i32,
    pub ipcount: *mut i32,
    pub plocale: *mut Locale,
}

const _: () = assert!(core::mem::size_of::<BasicStreambuf>() == ios::sizes::BASIC_STREAMBUF);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, gfirst) == 8);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, pfirst) == 16);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, igfirst) == 24);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, ipfirst) == 32);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, gnext) == 40);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, pnext) == 48);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, ignext) == 56);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, ipnext) == 64);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, gcount) == 72);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, pcount) == 76);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, igcount) == 80);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, ipcount) == 88);
const _: () = assert!(core::mem::offset_of!(BasicStreambuf, plocale) == 96);

// ----- virtual defaults & vtable -----------------------------------------------------------

unsafe extern "C" fn streambuf_deleting_dtor(this: *mut BasicStreambuf, flags: u32) -> *mut BasicStreambuf {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        streambuf_dtor(this);
        if flags & 1 != 0 {
            free(this.cast());
        }
    }
    this
}

#[unsafe(export_name = "?_Lock@?$basic_streambuf@DU?$char_traits@D@std@@@std@@UEAAXXZ")]
pub extern "C" fn streambuf_v_lock(_this: *mut BasicStreambuf) {}

#[unsafe(export_name = "?_Unlock@?$basic_streambuf@DU?$char_traits@D@std@@@std@@UEAAXXZ")]
pub extern "C" fn streambuf_v_unlock(_this: *mut BasicStreambuf) {}

#[unsafe(export_name = "?overflow@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAHH@Z")]
pub extern "C" fn streambuf_v_overflow(_this: *mut BasicStreambuf, _ch: i32) -> i32 {
    -1
}

#[unsafe(export_name = "?pbackfail@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAHH@Z")]
pub extern "C" fn streambuf_v_pbackfail(_this: *mut BasicStreambuf, _ch: i32) -> i32 {
    -1
}

#[unsafe(export_name = "?showmanyc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAA_JXZ")]
pub extern "C" fn streambuf_v_showmanyc(_this: *mut BasicStreambuf) -> i64 {
    0
}

#[unsafe(export_name = "?underflow@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAHXZ")]
pub extern "C" fn streambuf_v_underflow(_this: *mut BasicStreambuf) -> i32 {
    -1
}

#[unsafe(export_name = "?uflow@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAHXZ")]
pub unsafe extern "C" fn streambuf_v_uflow(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: virtual dispatch to `underflow`, then advance get area if non-EOF.
    unsafe {
        let c = ((*(*this).vptr).underflow)(this);
        if c == -1 {
            return -1;
        }
        let p = streambuf_gninc(this);
        if p.is_null() { c } else { i32::from(*p) }
    }
}

#[unsafe(export_name = "?xsgetn@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAA_JPEAD_J@Z")]
pub unsafe extern "C" fn streambuf_v_xsgetn(this: *mut BasicStreambuf, mut dst: *mut u8, count: i64) -> i64 {
    if count <= 0 || dst.is_null() {
        return 0;
    }
    let mut copied: i64 = 0;
    // SAFETY: valid `BasicStreambuf` and caller buffer of `count` bytes.
    unsafe {
        while copied < count {
            let avail = streambuf_gnavail(this);
            if avail > 0 {
                let take = avail.min(count - copied);
                let src = *(*this).ignext;
                core::ptr::copy_nonoverlapping(src, dst, take as usize);
                dst = dst.add(take as usize);
                copied += take;
                streambuf_gbump(this, take as i32);
            } else {
                let c = ((*(*this).vptr).uflow)(this);
                if c == -1 {
                    break;
                }
                *dst = c as u8;
                dst = dst.add(1);
                copied += 1;
            }
        }
    }
    copied
}

#[unsafe(export_name = "?xsputn@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAA_JPEBD_J@Z")]
pub unsafe extern "C" fn streambuf_v_xsputn(this: *mut BasicStreambuf, mut src: *const u8, count: i64) -> i64 {
    if count <= 0 || src.is_null() {
        return 0;
    }
    let mut written: i64 = 0;
    // SAFETY: valid `BasicStreambuf` and caller buffer of `count` bytes.
    unsafe {
        while written < count {
            let avail = streambuf_pnavail(this);
            if avail > 0 {
                let take = avail.min(count - written);
                let dst = *(*this).ipnext;
                core::ptr::copy_nonoverlapping(src, dst, take as usize);
                src = src.add(take as usize);
                written += take;
                streambuf_pbump(this, take as i32);
            } else {
                let c = i32::from(*src);
                if ((*(*this).vptr).overflow)(this, c) == -1 {
                    break;
                }
                src = src.add(1);
                written += 1;
            }
        }
    }
    written
}

#[unsafe(export_name = "?seekoff@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAA?AV?$fpos@U_Mbstatet@@@2@_JHH@Z")]
pub unsafe extern "C" fn streambuf_v_seekoff(
    _this: *mut BasicStreambuf,
    out: *mut Fpos,
    _off: i64,
    _dir: i32,
    _mode: i32,
) -> *mut Fpos {
    // SAFETY: caller's sret buffer.
    unsafe { out.write(Fpos::INVALID) };
    out
}

#[unsafe(export_name = "?seekpos@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAA?AV?$fpos@U_Mbstatet@@@2@V32@H@Z")]
pub unsafe extern "C" fn streambuf_v_seekpos(
    _this: *mut BasicStreambuf,
    out: *mut Fpos,
    _pos: *const Fpos,
    _mode: i32,
) -> *mut Fpos {
    // SAFETY: caller's sret buffer.
    unsafe { out.write(Fpos::INVALID) };
    out
}

#[unsafe(export_name = "?setbuf@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAPEAV12@PEAD_J@Z")]
pub extern "C" fn streambuf_v_setbuf(this: *mut BasicStreambuf, _buf: *mut u8, _n: i64) -> *mut BasicStreambuf {
    this
}

#[unsafe(export_name = "?sync@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAHXZ")]
pub extern "C" fn streambuf_v_sync(_this: *mut BasicStreambuf) -> i32 {
    0
}

#[unsafe(export_name = "?imbue@?$basic_streambuf@DU?$char_traits@D@std@@@std@@MEAAXAEBVlocale@2@@Z")]
pub extern "C" fn streambuf_v_imbue(_this: *mut BasicStreambuf, _loc: *const Locale) {}

#[unsafe(export_name = "??_7?$basic_streambuf@DU?$char_traits@D@std@@@std@@6B@")]
pub static STREAMBUF_VTABLE: StreambufVtable = StreambufVtable {
    dtor: streambuf_deleting_dtor,
    lock: streambuf_v_lock,
    unlock: streambuf_v_unlock,
    overflow: streambuf_v_overflow,
    pbackfail: streambuf_v_pbackfail,
    showmanyc: streambuf_v_showmanyc,
    underflow: streambuf_v_underflow,
    uflow: streambuf_v_uflow,
    xsgetn: streambuf_v_xsgetn,
    xsputn: streambuf_v_xsputn,
    seekoff: streambuf_v_seekoff,
    seekpos: streambuf_v_seekpos,
    setbuf: streambuf_v_setbuf,
    sync: streambuf_v_sync,
    imbue: streambuf_v_imbue,
};

// ----- constructors, destructor, assignment, swap, _Init -----------------------------------

#[unsafe(export_name = "?_Init@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXXZ")]
pub unsafe extern "C" fn streambuf_init_default(this: *mut BasicStreambuf) {
    // SAFETY: point all 6 I-pointers at this object's own fields and zero them.
    unsafe {
        (*this).igfirst = &raw mut (*this).gfirst;
        (*this).ipfirst = &raw mut (*this).pfirst;
        (*this).ignext = &raw mut (*this).gnext;
        (*this).ipnext = &raw mut (*this).pnext;
        (*this).igcount = &raw mut (*this).gcount;
        (*this).ipcount = &raw mut (*this).pcount;
        streambuf_setg(this, core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut());
        streambuf_setp2(this, core::ptr::null_mut(), core::ptr::null_mut());
    }
}

#[unsafe(export_name = "?_Init@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXPEAPEAD0PEAH001@Z")]
pub unsafe extern "C" fn streambuf_init_ptrs(
    this: *mut BasicStreambuf,
    gf: *mut *mut u8,
    gn: *mut *mut u8,
    gc: *mut i32,
    pf: *mut *mut u8,
    pn: *mut *mut u8,
    pc: *mut i32,
) {
    // SAFETY: redirect the 6 indirection pointers to caller's storage.
    unsafe {
        (*this).igfirst = gf;
        (*this).ignext = gn;
        (*this).igcount = gc;
        (*this).ipfirst = pf;
        (*this).ipnext = pn;
        (*this).ipcount = pc;
    }
}

#[unsafe(export_name = "??0?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAA@XZ")]
pub unsafe extern "C" fn streambuf_ctor(this: *mut BasicStreambuf) -> *mut BasicStreambuf {
    // SAFETY: caller's 104-byte `BasicStreambuf`.
    unsafe {
        (*this).vptr = &STREAMBUF_VTABLE;
        (*this).plocale = new_heap_global_locale();
        streambuf_init_default(this);
    }
    this
}

#[unsafe(export_name = "??0?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAA@W4_Uninitialized@1@@Z")]
pub unsafe extern "C" fn streambuf_ctor_uninit(this: *mut BasicStreambuf, _uninit: i32) -> *mut BasicStreambuf {
    // SAFETY: sets vtable only.
    unsafe { (*this).vptr = &STREAMBUF_VTABLE };
    this
}

#[unsafe(export_name = "??0?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAA@AEBV01@@Z")]
pub unsafe extern "C" fn streambuf_ctor_copy(
    this: *mut BasicStreambuf,
    other: *const BasicStreambuf,
) -> *mut BasicStreambuf {
    // SAFETY: initialise `this` then copy area pointers and locale.
    unsafe {
        streambuf_ctor(this);
        streambuf_assign(this, other);
    }
    this
}

#[unsafe(export_name = "??1?$basic_streambuf@DU?$char_traits@D@std@@@std@@UEAA@XZ")]
pub unsafe extern "C" fn streambuf_dtor(this: *mut BasicStreambuf) {
    // SAFETY: delete owned heap `Locale`.
    unsafe {
        delete_heap_locale((*this).plocale);
        (*this).plocale = core::ptr::null_mut();
    }
}

#[unsafe(export_name = "??4?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAAEAV01@AEBV01@@Z")]
pub unsafe extern "C" fn streambuf_assign(
    this: *mut BasicStreambuf,
    other: *const BasicStreambuf,
) -> *mut BasicStreambuf {
    if core::ptr::eq(this, other) {
        return this;
    }
    // SAFETY: copy get/put area pointers and locale from `other`.
    unsafe {
        streambuf_setg(this, streambuf_eback(other), streambuf_gptr(other), streambuf_egptr(other));
        streambuf_setp3(this, streambuf_pbase(other), streambuf_pptr(other), streambuf_epptr(other));
        if !(*this).plocale.is_null() && !(*other).plocale.is_null() {
            assign_locale((*this).plocale, (*other).plocale);
        }
    }
    this
}

#[unsafe(export_name = "?swap@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXAEAV12@@Z")]
pub unsafe extern "C" fn streambuf_swap(this: *mut BasicStreambuf, other: *mut BasicStreambuf) {
    if core::ptr::eq(this, other) {
        return;
    }
    // SAFETY: exchange area triples and locale pointers.
    unsafe {
        let (a_eb, a_gp, a_eg) = (streambuf_eback(this), streambuf_gptr(this), streambuf_egptr(this));
        let (a_pb, a_pp, a_ep) = (streambuf_pbase(this), streambuf_pptr(this), streambuf_epptr(this));
        let (b_eb, b_gp, b_eg) = (streambuf_eback(other), streambuf_gptr(other), streambuf_egptr(other));
        let (b_pb, b_pp, b_ep) = (streambuf_pbase(other), streambuf_pptr(other), streambuf_epptr(other));
        streambuf_setg(this, b_eb, b_gp, b_eg);
        streambuf_setp3(this, b_pb, b_pp, b_ep);
        streambuf_setg(other, a_eb, a_gp, a_eg);
        streambuf_setp3(other, a_pb, a_pp, a_ep);
        core::mem::swap(&mut (*this).plocale, &mut (*other).plocale);
    }
}

// ----- protected area accessors ------------------------------------------------------------

#[unsafe(export_name = "?eback@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBAPEADXZ")]
pub unsafe extern "C" fn streambuf_eback(this: *const BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { *(*this).igfirst }
}

#[unsafe(export_name = "?gptr@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBAPEADXZ")]
pub unsafe extern "C" fn streambuf_gptr(this: *const BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { *(*this).ignext }
}

#[unsafe(export_name = "?egptr@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBAPEADXZ")]
pub unsafe extern "C" fn streambuf_egptr(this: *const BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let p = *(*this).ignext;
        if p.is_null() { core::ptr::null_mut() } else { p.offset(*(*this).igcount as isize) }
    }
}

#[unsafe(export_name = "?pbase@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBAPEADXZ")]
pub unsafe extern "C" fn streambuf_pbase(this: *const BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { *(*this).ipfirst }
}

#[unsafe(export_name = "?pptr@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBAPEADXZ")]
pub unsafe extern "C" fn streambuf_pptr(this: *const BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { *(*this).ipnext }
}

#[unsafe(export_name = "?epptr@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBAPEADXZ")]
pub unsafe extern "C" fn streambuf_epptr(this: *const BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let p = *(*this).ipnext;
        if p.is_null() { core::ptr::null_mut() } else { p.offset(*(*this).ipcount as isize) }
    }
}

#[unsafe(export_name = "?setg@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXPEAD00@Z")]
pub unsafe extern "C" fn streambuf_setg(this: *mut BasicStreambuf, first: *mut u8, next: *mut u8, last: *mut u8) {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        *(*this).igfirst = first;
        *(*this).ignext = next;
        *(*this).igcount = if next.is_null() || last.is_null() { 0 } else { last.offset_from(next) as i32 };
    }
}

#[unsafe(export_name = "?setp@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXPEAD0@Z")]
pub unsafe extern "C" fn streambuf_setp2(this: *mut BasicStreambuf, first: *mut u8, last: *mut u8) {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { streambuf_setp3(this, first, first, last) };
}

#[unsafe(export_name = "?setp@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXPEAD00@Z")]
pub unsafe extern "C" fn streambuf_setp3(this: *mut BasicStreambuf, first: *mut u8, next: *mut u8, last: *mut u8) {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        *(*this).ipfirst = first;
        *(*this).ipnext = next;
        *(*this).ipcount = if next.is_null() || last.is_null() { 0 } else { last.offset_from(next) as i32 };
    }
}

#[unsafe(export_name = "?gbump@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXH@Z")]
pub unsafe extern "C" fn streambuf_gbump(this: *mut BasicStreambuf, off: i32) {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        *(*this).igcount -= off;
        *(*this).ignext = (*(*this).ignext).offset(off as isize);
    }
}

#[unsafe(export_name = "?pbump@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAXH@Z")]
pub unsafe extern "C" fn streambuf_pbump(this: *mut BasicStreambuf, off: i32) {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        *(*this).ipcount -= off;
        *(*this).ipnext = (*(*this).ipnext).offset(off as isize);
    }
}

#[unsafe(export_name = "?_Gnavail@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBA_JXZ")]
pub unsafe extern "C" fn streambuf_gnavail(this: *const BasicStreambuf) -> i64 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { if (*(*this).ignext).is_null() { 0 } else { i64::from(*(*this).igcount) } }
}

#[unsafe(export_name = "?_Pnavail@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEBA_JXZ")]
pub unsafe extern "C" fn streambuf_pnavail(this: *const BasicStreambuf) -> i64 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { if (*(*this).ipnext).is_null() { 0 } else { i64::from(*(*this).ipcount) } }
}

#[unsafe(export_name = "?_Gninc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAPEADXZ")]
pub unsafe extern "C" fn streambuf_gninc(this: *mut BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let old = *(*this).ignext;
        if !old.is_null() {
            *(*this).igcount -= 1;
            *(*this).ignext = old.add(1);
        }
        old
    }
}

#[unsafe(export_name = "?_Gnpreinc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAPEADXZ")]
pub unsafe extern "C" fn streambuf_gnpreinc(this: *mut BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        *(*this).igcount -= 1;
        let next = (*(*this).ignext).add(1);
        *(*this).ignext = next;
        next
    }
}

#[unsafe(export_name = "?_Gndec@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAPEADXZ")]
pub unsafe extern "C" fn streambuf_gndec(this: *mut BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        *(*this).igcount += 1;
        let prev = (*(*this).ignext).sub(1);
        *(*this).ignext = prev;
        prev
    }
}

#[unsafe(export_name = "?_Pninc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@IEAAPEADXZ")]
pub unsafe extern "C" fn streambuf_pninc(this: *mut BasicStreambuf) -> *mut u8 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let old = *(*this).ipnext;
        if !old.is_null() {
            *(*this).ipcount -= 1;
            *(*this).ipnext = old.add(1);
        }
        old
    }
}

// ----- public members ----------------------------------------------------------------------

#[unsafe(export_name = "?getloc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEBA?AVlocale@2@XZ")]
pub unsafe extern "C" fn streambuf_getloc(this: *const BasicStreambuf, out: *mut Locale) -> *mut Locale {
    // SAFETY: valid `BasicStreambuf` and sret `out`.
    unsafe { copy_locale_into(out, (*this).plocale) }
}

#[unsafe(export_name = "?pubimbue@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA?AVlocale@2@AEBV32@@Z")]
pub unsafe extern "C" fn streambuf_pubimbue(
    this: *mut BasicStreambuf,
    out: *mut Locale,
    new_loc: *const Locale,
) -> *mut Locale {
    // SAFETY: save old locale, call virtual `imbue`, store new locale.
    unsafe {
        copy_locale_into(out, (*this).plocale);
        ((*(*this).vptr).imbue)(this, new_loc);
        assign_locale((*this).plocale, new_loc);
    }
    out
}

#[unsafe(export_name = "?pubsetbuf@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAPEAV12@PEAD_J@Z")]
pub unsafe extern "C" fn streambuf_pubsetbuf(this: *mut BasicStreambuf, buf: *mut u8, n: i64) -> *mut BasicStreambuf {
    // SAFETY: virtual dispatch to `setbuf`.
    unsafe { ((*(*this).vptr).setbuf)(this, buf, n) }
}

#[unsafe(export_name = "?pubseekoff@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@_JHH@Z")]
pub unsafe extern "C" fn streambuf_pubseekoff(
    this: *mut BasicStreambuf,
    out: *mut Fpos,
    off: i64,
    dir: i32,
    mode: i32,
) -> *mut Fpos {
    // SAFETY: virtual dispatch to `seekoff`.
    unsafe { ((*(*this).vptr).seekoff)(this, out, off, dir, mode) }
}

#[unsafe(export_name = "?pubseekoff@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@_JII@Z")]
pub unsafe extern "C" fn streambuf_pubseekoff_u(
    this: *mut BasicStreambuf,
    out: *mut Fpos,
    off: i64,
    dir: u32,
    mode: u32,
) -> *mut Fpos {
    // SAFETY: delegates to `pubseekoff`.
    unsafe { streambuf_pubseekoff(this, out, off, dir as i32, mode as i32) }
}

#[unsafe(export_name = "?pubseekpos@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@V32@H@Z")]
pub unsafe extern "C" fn streambuf_pubseekpos(
    this: *mut BasicStreambuf,
    out: *mut Fpos,
    pos: *const Fpos,
    mode: i32,
) -> *mut Fpos {
    // SAFETY: virtual dispatch to `seekpos`.
    unsafe { ((*(*this).vptr).seekpos)(this, out, pos, mode) }
}

#[unsafe(export_name = "?pubseekpos@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA?AV?$fpos@U_Mbstatet@@@2@V32@I@Z")]
pub unsafe extern "C" fn streambuf_pubseekpos_u(
    this: *mut BasicStreambuf,
    out: *mut Fpos,
    pos: *const Fpos,
    mode: u32,
) -> *mut Fpos {
    // SAFETY: delegates to `pubseekpos`.
    unsafe { streambuf_pubseekpos(this, out, pos, mode as i32) }
}

#[unsafe(export_name = "?pubsync@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn streambuf_pubsync(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: virtual dispatch to `sync`.
    unsafe { ((*(*this).vptr).sync)(this) }
}

#[unsafe(export_name = "?in_avail@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA_JXZ")]
pub unsafe extern "C" fn streambuf_in_avail(this: *mut BasicStreambuf) -> i64 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let avail = streambuf_gnavail(this);
        if avail > 0 { avail } else { ((*(*this).vptr).showmanyc)(this) }
    }
}

#[unsafe(export_name = "?sgetc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn streambuf_sgetc(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe { if streambuf_gnavail(this) > 0 { i32::from(**(*this).ignext) } else { ((*(*this).vptr).underflow)(this) } }
}

#[unsafe(export_name = "?sbumpc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn streambuf_sbumpc(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        if streambuf_gnavail(this) > 0 { i32::from(*streambuf_gninc(this)) } else { ((*(*this).vptr).uflow)(this) }
    }
}

#[unsafe(export_name = "?snextc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn streambuf_snextc(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        if streambuf_gnavail(this) > 1 {
            i32::from(*streambuf_gnpreinc(this))
        } else if streambuf_sbumpc(this) == -1 {
            -1
        } else {
            streambuf_sgetc(this)
        }
    }
}

#[unsafe(export_name = "?stossc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn streambuf_stossc(this: *mut BasicStreambuf) {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        if streambuf_gnavail(this) > 0 {
            streambuf_gninc(this);
        } else {
            ((*(*this).vptr).uflow)(this);
        }
    }
}

#[unsafe(export_name = "?sungetc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHXZ")]
pub unsafe extern "C" fn streambuf_sungetc(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let gp = streambuf_gptr(this);
        let eb = streambuf_eback(this);
        if !gp.is_null() && eb < gp { i32::from(*streambuf_gndec(this)) } else { ((*(*this).vptr).pbackfail)(this, -1) }
    }
}

#[unsafe(export_name = "?sputbackc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHD@Z")]
pub unsafe extern "C" fn streambuf_sputbackc(this: *mut BasicStreambuf, ch: u8) -> i32 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        let gp = streambuf_gptr(this);
        let eb = streambuf_eback(this);
        if !gp.is_null() && eb < gp && *gp.sub(1) == ch {
            i32::from(*streambuf_gndec(this))
        } else {
            ((*(*this).vptr).pbackfail)(this, i32::from(ch))
        }
    }
}

#[unsafe(export_name = "?sgetn@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA_JPEAD_J@Z")]
pub unsafe extern "C" fn streambuf_sgetn(this: *mut BasicStreambuf, dst: *mut u8, count: i64) -> i64 {
    // SAFETY: virtual dispatch to `xsgetn`.
    unsafe { ((*(*this).vptr).xsgetn)(this, dst, count) }
}

#[unsafe(export_name = "?sputc@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAAHD@Z")]
pub unsafe extern "C" fn streambuf_sputc(this: *mut BasicStreambuf, ch: u8) -> i32 {
    // SAFETY: valid `BasicStreambuf`.
    unsafe {
        if streambuf_pnavail(this) > 0 {
            let p = streambuf_pninc(this);
            *p = ch;
            i32::from(ch)
        } else {
            ((*(*this).vptr).overflow)(this, i32::from(ch))
        }
    }
}

#[unsafe(export_name = "?sputn@?$basic_streambuf@DU?$char_traits@D@std@@@std@@QEAA_JPEBD_J@Z")]
pub unsafe extern "C" fn streambuf_sputn(this: *mut BasicStreambuf, src: *const u8, count: i64) -> i64 {
    // SAFETY: virtual dispatch to `xsputn`.
    unsafe { ((*(*this).vptr).xsputn)(this, src, count) }
}

// ----- C-stdio-backed streambuf for std::cin / cout / cerr / clog --------------------------

/// A `BasicStreambuf` subclass backed directly by `ucrtbase` `FILE*` (`__acrt_iob_func(idx)`).
#[repr(C)]
pub struct StdioStreambuf {
    pub base: BasicStreambuf,
    pub iob_index: u32,
}

/// Static wrapper for global `StdioStreambuf` instances.
#[repr(C)]
pub struct StaticStdioBuf(UnsafeCell<StdioStreambuf>);

// SAFETY: accessed only under `ios_base::Init` or normal stream I/O.
unsafe impl Sync for StaticStdioBuf {}

impl StaticStdioBuf {
    pub const fn new(iob_index: u32) -> Self {
        Self(UnsafeCell::new(StdioStreambuf {
            base: BasicStreambuf {
                vptr: &STDIO_STREAMBUF_VTABLE,
                gfirst: core::ptr::null_mut(),
                pfirst: core::ptr::null_mut(),
                igfirst: core::ptr::null_mut(),
                ipfirst: core::ptr::null_mut(),
                gnext: core::ptr::null_mut(),
                pnext: core::ptr::null_mut(),
                ignext: core::ptr::null_mut(),
                ipnext: core::ptr::null_mut(),
                gcount: 0,
                pcount: 0,
                igcount: core::ptr::null_mut(),
                ipcount: core::ptr::null_mut(),
                plocale: core::ptr::null_mut(),
            },
            iob_index,
        }))
    }

    pub unsafe fn init(&self) -> *mut BasicStreambuf {
        let p = self.0.get();
        // SAFETY: initialises the `BasicStreambuf` header once on first `ios_base::Init`.
        unsafe {
            let base = &raw mut (*p).base;
            (*base).vptr = &STDIO_STREAMBUF_VTABLE;
            if (*base).plocale.is_null() {
                (*base).plocale = new_heap_global_locale();
            }
            streambuf_init_default(base);
            base
        }
    }
}

unsafe fn stdio_file(this: *mut BasicStreambuf) -> *mut u8 {
    // SAFETY: `this` is a `StdioStreambuf`.
    let idx = unsafe { (*this.cast::<StdioStreambuf>()).iob_index };
    // SAFETY: `ucrtbase::__acrt_iob_func(0/1/2)` returns stdin/stdout/stderr `FILE*`.
    unsafe { __acrt_iob_func(idx) }
}

unsafe extern "C" fn stdio_dtor(this: *mut BasicStreambuf, _flags: u32) -> *mut BasicStreambuf {
    this
}

unsafe extern "C" fn stdio_overflow(this: *mut BasicStreambuf, ch: i32) -> i32 {
    if ch == -1 {
        return 0;
    }
    // SAFETY: writes directly to `ucrtbase` `FILE*` so C stdio and C++ streams stay in order.
    unsafe { fputc(ch & 0xFF, stdio_file(this)) }
}

unsafe extern "C" fn stdio_xsputn(this: *mut BasicStreambuf, src: *const u8, count: i64) -> i64 {
    if count <= 0 || src.is_null() {
        return 0;
    }
    // SAFETY: `fwrite` directly to `ucrtbase` `FILE*`.
    unsafe { fwrite(src, 1, count as usize, stdio_file(this)) as i64 }
}

unsafe extern "C" fn stdio_underflow(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: peek via `fgetc` + `ungetc` on `ucrtbase` `FILE*`.
    unsafe {
        let f = stdio_file(this);
        let c = fgetc(f);
        if c != -1 {
            ungetc(c, f);
        }
        c
    }
}

unsafe extern "C" fn stdio_uflow(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: read one byte from `ucrtbase` `FILE*`.
    unsafe { fgetc(stdio_file(this)) }
}

unsafe extern "C" fn stdio_pbackfail(this: *mut BasicStreambuf, ch: i32) -> i32 {
    if ch == -1 {
        return -1;
    }
    // SAFETY: push back one byte to `ucrtbase` `FILE*`.
    unsafe { ungetc(ch & 0xFF, stdio_file(this)) }
}

unsafe extern "C" fn stdio_sync(this: *mut BasicStreambuf) -> i32 {
    // SAFETY: flush `ucrtbase` `FILE*`.
    unsafe { fflush(stdio_file(this)) }
}

static STDIO_STREAMBUF_VTABLE: StreambufVtable = StreambufVtable {
    dtor: stdio_dtor,
    lock: streambuf_v_lock,
    unlock: streambuf_v_unlock,
    overflow: stdio_overflow,
    pbackfail: stdio_pbackfail,
    showmanyc: streambuf_v_showmanyc,
    underflow: stdio_underflow,
    uflow: stdio_uflow,
    xsgetn: streambuf_v_xsgetn,
    xsputn: stdio_xsputn,
    seekoff: streambuf_v_seekoff,
    seekpos: streambuf_v_seekpos,
    setbuf: streambuf_v_setbuf,
    sync: stdio_sync,
    imbue: streambuf_v_imbue,
};
